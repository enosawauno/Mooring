#!/usr/bin/env python3
"""Mooring 门禁。

为什么是 Python 而不是 cargo xtask：门禁必须先能跑。项目还没有 workspace，
而"装完工具链才有门禁"等于门禁不存在。macOS 自带 python3，Windows 装了
Python 3.x，两端同一份代码、同一批规则，不需要额外依赖。

为什么不是 perl / PowerShell：实测这台 Windows 的 Git 是精简构建，没有 perl，
也没有 sh；macOS 有 perl 但 PowerShell 时有时无。Python 是两端唯一都稳的。

xtask 到位后逐个子命令换成 Rust，规则表（hooks/lib/*.tsv）不变，钩子只换一行调用。

子命令：
    comment   [--staged|--all|FILES...]           注释卫生
    naming    [--all|FILES...]                    文件名 yyyymmdd-主体.md
    privacy   [--staged|--all|--message-file F]   密钥与隐私
    repo      [--staged|--all|FILES...]           仓库卫生与清理
    testlock  [--staged|--all|--message-file F]   行为改动必须被测试锁住
    oracleack [--staged]                          改测试断言必须先登记
    commitmsg --message-file F                    提交信息格式与 fix 证据
    push      [--updates F|-]                     推送范围守卫（非快进/尾注/私有面）
    cross     [--sha S|--updates F] [--targets F] 双端全量：本机与远端跑同一棵树
    allow-push --sha S --reason TEXT [--ttl 秒]   写推送授权（只在用户明确同意后执行）
    revoke-push                                   撤销推送授权
    pre-commit                                    repo→privacy→naming→comment→oracleack
    pre-push                                      同上（全仓）+ testlock 覆盖巡检
    rules                                         打印规则条数（自检用）

退出码：0 通过（可能有 warning），1 有 error，2 环境/规则错误。
"""

from __future__ import annotations

import fnmatch
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

# ── 输出 ─────────────────────────────────────────────────────────────

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:  # 老版本 Python 没有 reconfigure
    pass


class Report:
    def __init__(self, title: str) -> None:
        self.title = title
        self.hits: list[tuple[str, int, str, str, str]] = []
        self.errors = 0
        self.warns = 0

    def add(self, path: str, line: int, rule: str, note: str, snippet: str = "") -> None:
        self.hits.append((path, line, rule, note, snippet))
        self.errors += 1

    def finish(self) -> int:
        for path, line, rule, note, snippet in sorted(
            self.hits, key=lambda h: (h[0], h[1], h[2])
        ):
            loc = f"{path}:{line}" if line else path
            print(f"[error] {loc}  {rule}  {note}")
            flat = re.sub(r"\s+", " ", snippet or "").strip()
            if flat:
                print(f"        {flat[:100]}")
        if self.errors:
            extra = f"，{self.warns} 处 warn" if self.warns else ""
            print(f"\n[{self.title}] 失败：{self.errors} 处 error{extra}")
            return 1
        if self.warns:
            print(f"[{self.title}] 通过（{self.warns} 处 warn）")
        else:
            print(f"[{self.title}] 通过")
        return 0


# ── 仓库与文件 ───────────────────────────────────────────────────────


def repo_root() -> Path:
    try:
        out = subprocess.run(
            ["git", "rev-parse", "--show-toplevel"],
            capture_output=True,
            check=False,
        )
        if out.returncode == 0 and out.stdout.strip():
            return Path(out.stdout.decode("utf-8", "replace").strip())
    except FileNotFoundError:
        pass
    return Path(".")


def _git(root: Path, args: list[str]) -> list[str]:
    try:
        out = subprocess.run(
            ["git", "-C", str(root), *args], capture_output=True, check=False
        )
    except FileNotFoundError:
        return []
    if out.returncode != 0:
        return []
    raw = out.stdout.decode("utf-8", "replace")
    return [p for p in raw.split("\0") if p]


C_SKIP_DIRS = {".git", "target", "node_modules", ".vs", "files", "spikes",
               "build", "dist", "__pycache__"}


def norm(path: str) -> str:
    """统一成 / 分隔。

    规则表全部按 / 写，而 Windows 传来的路径是 \\。不规范化的话，
    所有路径类规则（repo 的禁止目录、naming 的 docs/ 前缀、privacy 的公开面判断）
    在 Windows 上会集体失效，而且是静默失效。
    """
    return path.replace("\\", "/")


def work_path(root: Path, path: str) -> Path:
    p = Path(path)
    if p.is_absolute():
        return p
    return root / path.replace("/", os.sep)


def walk_files(root: Path, include_private: bool = False) -> list[str]:
    """遍历工作区。

    门禁静默扫 0 个文件比报错危险得多——它会给出虚假的安全感。
    所以这里走文件系统而不是 git ls-files：`docs/` 已列入 .gitignore
    （内部文档不推送），但它照样要过命名与内容检查。

    include_private 供 naming 使用：`files/` 里的文档也要守命名规则，
    但内容类门禁不扫它（私人面本来就允许记内网地址）。
    """
    skip = set(C_SKIP_DIRS)
    if include_private:
        skip -= {"files", "spikes"}

    out: list[str] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in skip]
        for name in filenames:
            full = Path(dirpath) / name
            try:
                out.append(norm(str(full.relative_to(root))))
            except ValueError:
                continue
    return sorted(out)


def file_list(root: Path, mode: str, paths: list[str]) -> list[str]:
    if paths:
        return [norm(p) for p in paths]
    if mode == "all":
        return [p for p in walk_files(root) if not is_fixture(p)]
    return [norm(p) for p in
            _git(root, ["diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z"])
            if not is_fixture(norm(p))]


def read_blob(root: Path, path: str) -> str:
    try:
        out = subprocess.run(
            ["git", "-C", str(root), "show", f":{path}"], capture_output=True, check=False
        )
    except FileNotFoundError:
        return ""
    if out.returncode != 0:
        return ""
    return out.stdout.decode("utf-8", "replace")


def read_work(root: Path, path: str) -> str:
    try:
        return work_path(root, path).read_bytes().decode("utf-8", "replace")
    except OSError:
        return ""


def slurp(root: Path, mode: str, path: str) -> str:
    return read_blob(root, path) if mode == "staged" else read_work(root, path)


# ── 词法：剥字符串 ───────────────────────────────────────────────────


def blank_strings(src: str) -> str:
    """把字符串/字符字面量替换成等长空白，保留换行。

    这样残留的 // 一定是真注释，行号也不变。不是完整的 Rust 词法分析，
    但足以区分「注释里写了什么」和「字符串里恰好有那几个字」。
    """
    out = list(src)
    i, n = 0, len(src)
    while i < n:
        c = src[i]

        # raw string: r"..." / r#"..."# / br#"..."# / rb#"..."#
        if c in "rb" and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            j = i
            if src[j] in "rb" and j + 1 < n and src[j + 1] in "rb":
                j += 2
            else:
                j += 1
            h = j
            while h < n and src[h] == "#":
                h += 1
            if h < n and src[h] == '"':
                term = '"' + src[j:h]
                k = src.find(term, h + 1)
                if k != -1:
                    end = k + len(term)
                    for p in range(i, end):
                        if out[p] != "\n":
                            out[p] = " "
                    i = end
                    continue

        if c == '"':
            j = i + 1
            while j < n:
                if src[j] == "\\":
                    j += 2
                    continue
                if src[j] == '"':
                    j += 1
                    break
                j += 1
            for p in range(i, min(j, n)):
                if out[p] != "\n":
                    out[p] = " "
            i = j
            continue

        # 字符字面量：只认单字符或转义，避免把生命周期 &'a 当成字符
        if c == "'":
            if i + 3 < n and src[i + 1] == "\\" and src[i + 3] == "'":
                for p in range(i, i + 4):
                    if out[p] != "\n":
                        out[p] = " "
                i += 4
                continue
            if i + 2 < n and src[i + 2] == "'" and src[i + 1] != "'":
                for p in range(i, i + 3):
                    if out[p] != "\n":
                        out[p] = " "
                i += 3
                continue

        i += 1
    return "".join(out)


def c_comments(src: str) -> list[tuple[int, str]]:
    src = blank_strings(src)
    res: list[tuple[int, str]] = []

    for m in re.finditer(r"/\*([\s\S]*?)\*/", src):
        start_line = src.count("\n", 0, m.start()) + 1
        for k, text in enumerate(m.group(1).split("\n")):
            res.append((start_line + k, text))

    for idx, line in enumerate(src.split("\n"), start=1):
        pos = line.find("//")
        if pos >= 0:
            res.append((idx, line[pos + 2:]))

    return res


def hash_comments(src: str) -> list[tuple[int, str]]:
    src = blank_strings(src)
    res: list[tuple[int, str]] = []
    for idx, line in enumerate(src.split("\n"), start=1):
        m = re.search(r"(?:^|\s)#\s?(.*)$", line)
        if m:
            res.append((idx, m.group(1)))
    return res


C_STYLE = {".rs", ".ts", ".tsx", ".js", ".jsx", ".c", ".h", ".cc", ".cpp",
           ".css", ".scss", ".html", ".swift", ".kt", ".java"}
HASH_STYLE = {".sh", ".bash", ".zsh", ".toml", ".yml", ".yaml", ".ps1",
              ".py", ".pl", ".pm", ".conf", ".cfg", ".ini"}

TEXT_EXT = C_STYLE | HASH_STYLE | {".md", ".txt", ".json",
                                   ".gitignore", ".gitattributes", ".editorconfig"}


def ext_of(path: str) -> str:
    return Path(path).suffix.lower()


def is_hook(path: str) -> bool:
    return "/.githooks/" in f"/{path}" or path.startswith(".githooks/")


def is_code(path: str) -> bool:
    return is_hook(path) or ext_of(path) in C_STYLE | HASH_STYLE


def is_text(path: str) -> bool:
    return is_hook(path) or ext_of(path) in TEXT_EXT


def is_public(path: str) -> bool:
    """是否会随代码公开。

    注意「会公开」不等于「现在推送」：`docs/` 已列入 .gitignore，是内部文档，
    但它是最容易夹带内网地址和本机路径的地方，内容标准不因此放松。
    真正豁免的只有 `files/` 与 `spikes/`——私人面本来就要记具体机器。
    """
    return not re.search(r"(?:^|/)(?:files|spikes)/", path)


def is_fixture(path: str) -> bool:
    """用例夹具天生含违规样本，自动枚举时跳过。

    显式传路径时不跳，否则自测永远通过。
    """
    return bool(re.search(r"(?:^|/)hooks/selftest/", path))


def strip_comments(path: str, text: str) -> list[tuple[int, str]]:
    ext = ext_of(path)
    if is_hook(path):
        ext = ".sh"
    if ext in C_STYLE:
        return c_comments(text)
    if ext in HASH_STYLE:
        return hash_comments(text)
    return []


# ── 规则表 ───────────────────────────────────────────────────────────


def load_rules(path: Path) -> tuple[list[tuple[str, re.Pattern, str, str]], list[re.Pattern]]:
    deny: list[tuple[str, re.Pattern, str, str]] = []
    allow: list[re.Pattern] = []
    with path.open(encoding="utf-8-sig") as fh:
        for lineno, line in enumerate(fh, start=1):
            line = line.rstrip("\n").rstrip("\r")
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 3:
                raise SystemExit(f"[rules] {path.name}:{lineno} 列数不足（需要 类型/TAB/ID/TAB/正则）")
            kind, rule_id, pattern = cols[0], cols[1], cols[2]
            note = cols[3] if len(cols) > 3 else ""
            scope = cols[4] if len(cols) > 4 else "any"
            try:
                rx = re.compile(pattern)
            except re.error as exc:
                raise SystemExit(f"[rules] {path.name}:{lineno} 正则无效: {pattern}\n  {exc}")
            if kind == "D":
                deny.append((rule_id, rx, note, scope))
            elif kind == "A":
                allow.append(rx)
            else:
                raise SystemExit(f"[rules] {path.name}:{lineno} 未知类型 {kind!r}（只允许 D / A）")
    return deny, allow


# ── comment ──────────────────────────────────────────────────────────


def gate_comment(root: Path, mode: str, paths: list[str]) -> int:
    deny, allow = load_rules(root / "hooks/lib/comment-rules.tsv")
    files = file_list(root, mode, paths)
    if LOG.debug:
        print(f"[debug] comment root={root} mode={mode} files={len(files)} deny={len(deny)}",
              file=sys.stderr)

    report = Report("comment")
    seen: set[tuple[str, int, str]] = set()

    for path in files:
        if not is_code(path):
            continue
        text = slurp(root, mode, path)
        if not text:
            continue
        for lineno, snippet in strip_comments(path, text):
            if not snippet.strip():
                continue
            probe = snippet
            for rx in allow:
                probe = rx.sub(" ", probe)
            for rule_id, rx, note, scope in deny:
                if scope == "public" and not is_public(path):
                    continue
                if rx.search(probe):
                    key = (path, lineno, rule_id)
                    if key in seen:
                        continue
                    seen.add(key)
                    report.add(path, lineno, rule_id, note, snippet)
    return report.finish()


# ── naming ───────────────────────────────────────────────────────────

NAME_RE = re.compile(r"^(\d{8})-([a-z0-9]+(?:-[a-z0-9]+)*)\.md$")


def check_date(ymd: str) -> str:
    import datetime

    try:
        when = datetime.date(int(ymd[0:4]), int(ymd[4:6]), int(ymd[6:8]))
    except ValueError:
        return "日期不是合法日历日（如 2 月 31 日、13 月）"
    if when > datetime.date.today():
        return "日期晚于今天"
    return ""


def gate_naming(root: Path, mode: str, paths: list[str]) -> int:
    allow_file = root / "hooks/lib/naming-allowlist.txt"
    allow: set[str] = set()
    if allow_file.is_file():
        with allow_file.open(encoding="utf-8-sig") as fh:
            for line in fh:
                line = line.strip()
                if line and not line.startswith("#"):
                    allow.add(line)

    # 命名规则针对「磁盘上的文档」，与是否入库无关：docs/ 不推送，
    # 但文件名照样要有序。所以这里不看 git，也不受 .gitignore 影响。
    files = [norm(p) for p in paths] if paths else walk_files(root, include_private=True)
    report = Report("naming")

    for path in sorted(files):
        if not re.search(r"(?:^|/)(?:docs|files)/", path) or not path.lower().endswith(".md"):
            continue
        name = path.rsplit("/", 1)[-1]
        if path in allow or name in allow:
            continue
        m = NAME_RE.match(name)
        if not m:
            report.add(path, 0, "naming-format",
                       "文件名必须是 yyyymmdd-主体.md（全小写 ASCII，连字符分词）", name)
            continue
        ymd, stem = m.group(1), m.group(2)
        err = check_date(ymd)
        if err:
            report.add(path, 0, "naming-date", err, name)
        if len(stem) < 3:
            report.add(path, 0, "naming-stem", "主体至少 3 个字符，避免 a.md 这类无意义命名", name)
    return report.finish()


# ── privacy ──────────────────────────────────────────────────────────

MAX_SCAN = 2 * 1024 * 1024
VERSION_LINE = re.compile(r"version|semver|assembly|manifest|FILEVERSION|PRODUCTVERSION", re.I)


def scan_lines(deny, text: str, label: str, public: bool, report: Report) -> None:
    for lineno, line in enumerate(text.split("\n"), start=1):
        if VERSION_LINE.search(line):
            continue
        for rule_id, rx, note, scope in deny:
            if scope == "public" and not public:
                continue
            if rx.search(line):
                report.add(label, lineno, rule_id, note, line)


def gate_privacy(root: Path, mode: str, paths: list[str], message_file: str | None) -> int:
    deny, allow = load_rules(root / "hooks/lib/privacy-rules.tsv")

    if message_file:
        path = Path(message_file)
        if not path.is_file():
            print(f"[gate] 找不到提交信息文件: {message_file}", file=sys.stderr)
            return 2
        report = Report("privacy/msg")
        text = path.read_bytes().decode("utf-8", "replace")
        # 白名单必须和文件模式一致：提交信息里同样允许写 /Volumes/media
        # 这类示例、占位符和保留段地址，否则会出现「代码能过、提交信息过不了」。
        probe = text
        for rx in allow:
            probe = rx.sub(" ", probe)
        scan_lines(deny, probe, "<commit-msg>", True, report)
        return report.finish()

    report = Report("privacy")
    for path in file_list(root, mode, paths):
        if not is_text(path):
            continue
        text = slurp(root, mode, path)
        if not text or len(text) > MAX_SCAN:
            continue
        probe = text
        for rx in allow:
            probe = rx.sub(" ", probe)
        scan_lines(deny, probe, path, is_public(path), report)
    return report.finish()


# ── repo ─────────────────────────────────────────────────────────────


def gate_repo(root: Path, mode: str, paths: list[str]) -> int:
    deny, _ = load_rules(root / "hooks/lib/repo-forbidden.tsv")
    if LOG.debug:
        print(f"[debug] repo 规则 {len(deny)} 条", file=sys.stderr)

    report = Report("repo")
    legal = re.compile(r"(?:^|/)(LICENSE|THIRD-PARTY-NOTICES)")

    for path in file_list(root, mode, paths):
        if not path:
            continue
        for rule_id, rx, note, _scope in deny:
            if rx.search(path):
                report.add(path, 0, rule_id, note, path)

        if not is_text(path):
            continue
        text = slurp(root, mode, path)
        if text == "" and mode != "staged" and not work_path(root, path).exists():
            continue

        if text == "":
            if re.search(r"\.(?:rs|toml|md)$", path):
                report.add(path, 0, "repo-empty", "空文件多半是误建，删掉或补内容", path)
            continue

        if text.startswith("\ufeff") and re.search(r"\.(?:rs|md|toml|yml|sh)$", path):
            report.add(path, 1, "repo-bom", "必须以 UTF-8 无 BOM 保存")

        crlf = len(re.findall(r"\r\n", text))
        lf = len(re.findall(r"(?<!\r)\n", text))
        if crlf and lf:
            report.add(path, 0, "repo-eol", f"混合换行（CRLF {crlf} 行 / LF {lf} 行），统一为 LF")

        for lineno, line in enumerate(text.split("\n"), start=1):
            line = line.rstrip("\r")
            if not legal.search(path) and re.match(r"^(?:<{7}|={7}|>{7})", line):
                report.add(path, lineno, "repo-conflict", "冲突标记未解决", line)
            if re.search(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]", line):
                report.add(path, lineno, "repo-control", "含控制字符")
            if re.search(r"[ \t]+$", line):
                report.add(path, lineno, "repo-trailing", "行尾空白", line)
    return report.finish()


# ── testlock：行为改动必须被测试锁住 ──────────────────────────────────

TL_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]{2,}")
TL_PUNCT_ONLY = re.compile(r"^[\s{}()\[\];,.:=+*&|<>!?/\\-]*$")
TL_COMMENT_HEADS = ("//", "#", "/*", "*", "*/", "--")
TL_STOP = {
    "fn", "let", "mut", "pub", "impl", "self", "super", "crate", "use", "mod",
    "const", "static", "struct", "enum", "trait", "type", "match", "where",
    "def", "class", "import", "from", "lambda", "pass", "raise", "yield",
    "return", "true", "false", "none", "null", "nil", "void", "int", "str",
    "bool", "float", "bytes", "list", "dict", "set", "tuple",
    "and", "or", "not", "in", "is", "for", "while", "if", "else", "elif",
    "try", "except", "finally", "with", "as", "async", "await", "break",
    "continue", "new", "this", "that", "the", "for", "var", "val", "let",
    "none", "self", "args", "kwargs", "print", "assert",
}
TL_INLINE_TEST = ("#[cfg(test)]", "#[test]", "def test_", "describe(", "it(", "assert_eq!", "assert!")


def load_testlock_rules(root: Path) -> tuple[set[str], list[str], list[str], str]:
    """返回 (源扩展名, 测试 glob, 跳过前缀, 错误信息)。规则表缺失必须报错，不能静默通过。"""
    path = root / "hooks/lib/testlock-rules.tsv"
    if not path.is_file():
        return set(), [], [], "hooks/lib/testlock-rules.tsv 缺失"
    src: set[str] = set()
    tests: list[str] = []
    skips: list[str] = []
    text = path.read_bytes().decode("utf-8-sig", "replace")
    for lineno, line in enumerate(text.splitlines(), start=1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            return set(), [], [], f"{path.name}:{lineno} 缺少 TAB 分隔"
        kind, value = parts[0].strip(), parts[1].strip()
        if kind == "SOURCE":
            src.add(value if value.startswith(".") else "." + value)
        elif kind == "TEST":
            tests.append(value)
        elif kind == "SKIP":
            skips.append(value)
        else:
            return set(), [], [], f"{path.name}:{lineno} 未知类型 {kind}"
    if not src or not tests:
        return set(), [], [], "规则表里 SOURCE 或 TEST 为空"
    return src, tests, skips, ""


def tl_is_source(path: str, src: set[str]) -> bool:
    return ext_of(path) in src


def tl_is_test(path: str, tests: list[str]) -> bool:
    name = path.rsplit("/", 1)[-1]
    for pat in tests:
        if fnmatch.fnmatch(path, pat) or fnmatch.fnmatch(name, pat):
            return True
    return False


def tl_is_skip(path: str, skips: list[str]) -> bool:
    return any(path == s.rstrip("/") or path.startswith(s) for s in skips)


def tl_logic_lines(lines: list[str]) -> list[str]:
    """剔除空行、纯符号行、纯注释行——这些改动不是行为改动。"""
    out = []
    for raw in lines:
        line = raw.strip()
        if not line or TL_PUNCT_ONLY.match(line):
            continue
        if line.startswith(TL_COMMENT_HEADS):
            continue
        out.append(line)
    return out


def tl_idents(lines: list[str]) -> set[str]:
    out: set[str] = set()
    for line in lines:
        for token in TL_IDENT.findall(line):
            if token.lower() in TL_STOP:
                continue
            out.add(token)
    return out


def parse_unified_diff(text: str) -> dict[str, dict[str, list[str]]]:
    """把 git diff -U0 的文本解析成 {文件: {added, removed}}。"""
    files: dict[str, dict[str, list[str]]] = {}
    cur: dict[str, list[str]] | None = None
    for line in text.splitlines():
        if line.startswith("diff --git "):
            cur = None
            continue
        if line.startswith("+++ "):
            target = line[4:].strip()
            if target == "/dev/null":
                continue
            path = target[2:] if target.startswith("b/") else target
            cur = files.setdefault(path, {"added": [], "removed": []})
            continue
        if cur is None:
            continue
        if line.startswith("+") and not line.startswith("+++"):
            cur["added"].append(line[1:])
        elif line.startswith("-") and not line.startswith("---"):
            cur["removed"].append(line[1:])
    return files


def tl_git_diff(root: Path, mode: str) -> str:
    args = ["diff", "--no-color", "--no-ext-diff", "-U0"]
    if mode == "staged":
        args.append("--cached")
    try:
        out = subprocess.run(["git", "-C", str(root), *args], capture_output=True, check=False)
    except FileNotFoundError:
        return ""
    if out.returncode != 0:
        return ""
    return out.stdout.decode("utf-8", "replace")


def tl_exempt_reason(message_file: str | None) -> str:
    if not message_file:
        return ""
    p = Path(message_file)
    if not p.is_file():
        return ""
    for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
        m = re.match(r"^Test-Exempt:\s*(.+?)\s*$", line, re.I)
        if m:
            reason = m.group(1).strip()
            if len(reason) >= 8 and reason.lower() not in {"无", "略", "todo", "n/a", "skip"}:
                return reason
            return ""
    return ""


def tl_allowed_untested(root: Path) -> dict[str, str]:
    """人工豁免清单：路径 -> 理由。没有理由的条目不算。"""
    p = root / "hooks/lib/testlock-uncovered.txt"
    out: dict[str, str] = {}
    if not p.is_file():
        return out
    for line in p.read_bytes().decode("utf-8-sig", "replace").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) == 2 and len(parts[1].strip()) >= 6:
            out[parts[0].strip()] = parts[1].strip()
    return out


def tl_exempt_problems(reason: str, files: list[str]) -> list[str]:
    """豁免必须精确到文件。

    一次豁免盖住三个文件，相当于"这三个我都没测"，而后来的人只会看到一句理由。
    所以受影响文件多于一个时，理由里必须逐个点名路径；"全部/所有/批量"一律不认。
    """
    if len(files) <= 1:
        return []
    vague = [word for word in ("全部", "所有", "批量", "若干", "*") if word in reason]
    if vague:
        return ["含糊豁免：一次豁免覆盖多个文件时必须逐个点名路径，不许用「%s」" % vague[0]]
    return [f"未点名：{path}" for path in sorted(files) if path not in reason]


def gate_testlock(root: Path, mode: str, paths: list[str], message_file: str | None = None) -> int:
    src, tests, skips, err = load_testlock_rules(root)
    report = Report("testlock")
    if err:
        report.add("hooks/lib/testlock-rules.tsv", 0, "rules", err)
        return report.finish()

    # 全仓巡检：每个行为文件都要被某个测试引用，或带内联测试，或列入人工豁免
    if mode == "all":
        allowed = tl_allowed_untested(root)
        all_files = walk_files(root)
        test_blob = "\n".join(
            slurp(root, "all", p) for p in all_files if tl_is_test(p, tests)
        )
        for path in all_files:
            if tl_is_skip(path, skips) or tl_is_test(path, tests):
                continue
            if not tl_is_source(path, src):
                continue
            if path in allowed:
                continue
            body = slurp(root, "all", path)
            if any(marker in body for marker in TL_INLINE_TEST):
                continue
            stem = path.rsplit("/", 1)[-1].rsplit(".", 1)[0]
            if stem and stem in test_blob:
                continue
            report.add(path, 0, "uncovered", "没有任何测试引用这个文件（加测试或写入 testlock-uncovered.txt 并给理由）")
        return report.finish()

    diff = tl_git_diff(root, mode)
    parsed = parse_unified_diff(diff)
    if not parsed:
        if LOG.debug:
            print("[debug] testlock：diff 为空，视为无改动", file=sys.stderr)
        return report.finish()

    src_logic: dict[str, list[str]] = {}
    test_idents: set[str] = set()
    for path, hunks in parsed.items():
        if tl_is_skip(path, skips):
            continue
        changed = hunks["added"] + hunks["removed"]
        if tl_is_test(path, tests):
            test_idents |= tl_idents(changed)
            continue
        if not tl_is_source(path, src):
            continue
        logic = tl_logic_lines(changed)
        if logic:
            src_logic[path] = logic

    if not src_logic:
        return report.finish()

    missing_by_file: dict[str, set[str]] = {}
    covered = False
    for path, logic in src_logic.items():
        own = tl_idents(logic)
        if not own:
            # 改的是字面量（true→false、15→30），diff 里没有可比的符号。
            # 退化为文件级符号匹配：只要测试碰到了这个文件里的任一符号就算锁住。
            own = tl_idents(slurp(root, mode, path).splitlines())
        hit = own & test_idents
        if hit:
            covered = True
        missing_by_file[path] = own - test_idents

    if covered:
        return report.finish()

    reason = tl_exempt_reason(message_file)
    if reason:
        problems = tl_exempt_problems(reason, list(missing_by_file))
        if not problems:
            print(f"[testlock] 放行：提交信息声明了 Test-Exempt: {reason}")
            return 0
        for detail in problems:
            target = detail.split("：", 1)[1] if "：" in detail else "(提交信息)"
            report.add(target, 0, "exempt-imprecise", detail, "")
        return report.finish()

    for path in sorted(missing_by_file):
        missing = sorted(missing_by_file[path])
        detail = "、".join(missing[:4]) if missing else "结构性改动"
        report.add(
            path, 0, "no-test",
            f"行为改动没有对应测试（涉及 {detail}）；补测试，或在提交信息写 Test-Exempt: 理由",
        )
    return report.finish()


# ── oracleack：改测试断言必须先登记 ──────────────────────────────────

ORACLE_ACK = "test-oracle-ack.md"


def tl_staged_name_status(root: Path) -> list[tuple[str, str]]:
    """暂存区的 (状态, 路径) 列表。状态首字母：A/M/D/R。"""
    raw = _git(root, ["diff", "--cached", "--name-status", "-z"])
    out: list[tuple[str, str]] = []
    for i in range(0, len(raw) - 1, 2):
        out.append((raw[i], raw[i + 1]))
    return out


def parse_ack_entries(text: str) -> tuple[list[dict[str, str]], list[str]]:
    """登记表格式：每行 `路径 | 改前 | 改后 | 依据`。

    说明性文字（markdown 标题、列表、段落）不能被当成条目，否则每次有人给登记表
    补一句注释，门禁就报格式错误——那种门禁会被关掉，而不是被遵守。
    """
    entries: list[dict[str, str]] = []
    invalid: list[str] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or line.startswith(">"):
            continue
        if line.startswith(("- ", "* ", "+ ")):
            continue
        if "|" not in line:
            continue
        parts = [p.strip() for p in line.split("|")]
        if len(parts) < 4 or not parts[0]:
            invalid.append(line)
            continue
        entries.append({
            "path": parts[0].strip("`"),
            "before": parts[1],
            "after": parts[2],
            "basis": parts[3],
        })
    return entries, invalid


def gate_oracleack(root: Path, mode: str, paths: list[str], message_file: str | None = None) -> int:
    report = Report("oracleack")
    if mode != "staged":
        print("[oracleack] 只对暂存区生效，跳过")
        return 0

    src, tests, skips, err = load_testlock_rules(root)
    if err:
        report.add("hooks/lib/testlock-rules.tsv", 0, "rules", err)
        return report.finish()

    ns = tl_staged_name_status(root)
    changed = [
        (st, p) for st, p in ns
        if st[:1] in ("M", "D") and tl_is_test(p, tests) and not tl_is_skip(p, skips)
    ]
    if not changed:
        return report.finish()

    ack_file = root / ORACLE_ACK
    if not ack_file.is_file():
        for st, p in changed:
            report.add(p, 0, "no-ack", f"测试文件被改（{st}），但 {ORACLE_ACK} 不存在")
        return report.finish()

    entries, invalid = parse_ack_entries(
        ack_file.read_bytes().decode("utf-8", "replace")
    )
    declared = {e["path"] for e in entries}
    weak = {e["path"] for e in entries if len(e["basis"]) < 4 or not e["after"]}

    # 本次提交必须自己动过登记表：否则旧条目会一直替新改动背书
    if ORACLE_ACK not in {p for _st, p in ns}:
        report.add(ORACLE_ACK, 0, "stale-ack",
                   "登记表没有随本次提交修改，旧条目不能替新改动背书")

    for st, p in changed:
        if p not in declared:
            report.add(p, 0, "no-ack", f"测试文件被改（{st}），登记表里没有这一行")
        elif p in weak:
            report.add(p, 0, "weak-ack", "登记条目的「改后断言」或「依据」为空，视为没写")

    for line in invalid:
        report.add(ORACLE_ACK, 0, "bad-ack",
                   f"格式不合规（要 路径 | 改前 | 改后 | 依据）：{line[:50]}")

    return report.finish()


# ── 调度 ─────────────────────────────────────────────────────────────


class LOG:
    debug = bool(os.environ.get("MOORING_GATE_DEBUG"))


GATES = [
    ("repo", lambda r, m, p: gate_repo(r, m, p)),
    ("privacy", None),
    ("naming", None),
    ("comment", None),
]


# ── 提交规范（commitmsg） ─────────────────────────────────────────────

ZERO_SHA_RE = re.compile(r"^0+$")
EVIDENCE_EXEMPT_RE = re.compile(r"^Evidence-Exempt:\s*(\S.*)$", re.MULTILINE)
STAMP_RE = re.compile(r"^Mooring-Gate:\s*(passed|skipped)\b.*$", re.MULTILINE)


def load_commit_rules(root: Path) -> tuple[list[str], list[str], list[str]]:
    """返回 (types, skips, evidence_labels)。缺表时三者皆空，等同不校验。"""
    types: list[str] = []
    skips: list[str] = []
    evidence: list[str] = []
    path = root / "hooks" / "lib" / "commit-rules.tsv"
    if not path.is_file():
        return types, skips, evidence
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        kind, value = parts[0].strip(), parts[1].strip()
        if kind == "type":
            types.append(value)
        elif kind == "skip":
            skips.append(value)
        elif kind == "evidence":
            evidence.append(value)
    return types, skips, evidence


def _msg_subject(text: str) -> str:
    for line in text.splitlines():
        if line.startswith("#"):
            continue
        if line.strip():
            return line.strip()
    return ""


def gate_commitmsg(root: Path, message_file: str | None) -> int:
    """提交信息是第一份公开文档：格式、证据、尾注都在这里管。

    尾注（`Mooring-Gate: passed`）不是装饰。它是「钩子确实跑过」的唯一凭证——
    `--no-verify` 会同时跳过 pre-commit 与 commit-msg，提交照样产生，
    只有尾注能留下缺口，让 pre-push 有机会拦住。
    """
    report = Report("commitmsg")
    if not message_file:
        print("[gate] commitmsg 需要 --message-file", file=sys.stderr)
        return 2
    path = Path(message_file)
    if not path.is_file():
        print(f"[gate] 找不到提交信息文件: {message_file}", file=sys.stderr)
        return 2
    text = path.read_bytes().decode("utf-8", "replace")
    subject = _msg_subject(text)
    if not subject:
        report.add("<commit-msg>", 0, "empty", "提交信息为空")
        return report.finish()

    types, skips, evidence = load_commit_rules(root)
    if any(subject.startswith(s) for s in skips):
        return 0

    if types:
        pattern = re.compile(
            r"^(?:%s)(?:\([a-z0-9._/-]+\))?: .+$" % "|".join(re.escape(t) for t in types)
        )
        if not pattern.match(subject):
            report.add(
                "<commit-msg>", 0, "format",
                "主题须为 `type(scope): 描述`，type 见 hooks/lib/commit-rules.tsv",
            )
        elif len(subject) > 100:
            report.add("<commit-msg>", 0, "too-long", f"主题 {len(subject)} 字符，上限 100")

    if subject.startswith("fix") and evidence:
        if not EVIDENCE_EXEMPT_RE.search(text):
            has_block = re.search(r"^Evidence[:：]\s*$", text, re.MULTILINE) is not None
            missing = [
                label for label in evidence
                if not re.search(rf"^\s*{re.escape(label)}\s*[:：]", text, re.MULTILINE)
            ]
            if not has_block or missing:
                lack = "、".join(missing) if missing else "Evidence: 标题行"
                report.add(
                    "<commit-msg>", 0, "evidence",
                    f"fix: 提交须在正文给出证据，缺：{lack}"
                    "（确无证据时写 `Evidence-Exempt: 理由`，理由不得少于 8 字）",
                )
    return report.finish()


# ── 推送守卫（push） ─────────────────────────────────────────────────

# 私有面：一旦进入要推送的历史，抹不掉。
PRIVATE_PUSH_PATHS = ("files/", "spikes/", "AGENTS.md")

# 推送授权：绑定具体提交、有有效期、需要写明授权理由。
# 它不是安全边界（本地文件谁都能改），而是把「谁同意推这一版」变成可查的事实。
PUSH_ALLOW_NAME = "mooring-push-allow.json"
PUSH_ALLOW_TTL = 15 * 60
PUSH_ALLOW_MIN_REASON = 4


def push_allow_path(root: Path) -> Path:
    return root / ".git" / PUSH_ALLOW_NAME


def read_push_allow(root: Path) -> dict:
    path = push_allow_path(root)
    if not path.is_file():
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def write_push_allow(root: Path, shas: list[str], reason: str, ttl: int) -> Path:
    now = time.time()
    data = {
        "shas": shas,
        "reason": reason,
        "at": now,
        "expires_at": now + ttl,
    }
    path = push_allow_path(root)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
    return path


def parse_push_updates(text: str) -> list[dict[str, str]]:
    """git 通过 stdin 传来的推送清单：`<local ref> <local sha> <remote ref> <remote sha>`。"""
    out: list[dict[str, str]] = []
    for line in text.splitlines():
        parts = line.strip().split()
        if len(parts) != 4:
            continue
        local_ref, local_sha, remote_ref, remote_sha = parts
        out.append({
            "local_ref": local_ref,
            "local_sha": local_sha,
            "remote_ref": remote_ref,
            "remote_sha": remote_sha,
            "deletion": ZERO_SHA_RE.match(local_sha) is not None,
        })
    return out


def _git_text(root: Path, args: list[str]) -> str:
    try:
        out = subprocess.run(
            ["git", "-C", str(root), *args], capture_output=True, check=False
        )
    except FileNotFoundError:
        return ""
    if out.returncode != 0:
        return ""
    return out.stdout.decode("utf-8", "replace")


def load_stamp_ack(root: Path) -> list[str]:
    """历史提交的尾注豁免（引入尾注机制之前产生的提交）。"""
    path = root / "hooks" / "lib" / "mooring-gate-ack.txt"
    if not path.is_file():
        return []
    out = []
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        out.append(line.split()[0])
    return out


def gate_push(root: Path, updates_text: str, allow_force: bool = False) -> int:
    """推送前按「真正要发出去的范围」判定，不是按工作区。

    三条守卫，各拦一类事故：
    1. 非快进 —— 远端有本地不知道的提交，推上去会覆盖别人的工作。
    2. 缺尾注 —— 提交绕过了钩子（`--no-verify`），没跑过任何门禁。
    3. 私有面 —— `files/` 与 `AGENTS.md` 进了历史，等于永久泄露。
    """
    report = Report("push")
    updates = parse_push_updates(updates_text)
    if not updates:
        return 0
    ack = load_stamp_ack(root)

    # 授权先查：没有「用户明确说可以推」的凭据，其余什么都不必谈。
    heads = [u["local_sha"] for u in updates
             if not u["deletion"] and u["local_ref"].startswith("refs/heads/")]
    if heads:
        allow = read_push_allow(root)
        shas = allow.get("shas") or []
        reason = str(allow.get("reason") or "").strip()
        expires = float(allow.get("expires_at") or 0)
        missing = [h for h in heads if h not in shas]
        if not allow:
            report.add(
                "<push>", 0, "no-auth",
                "没有推送授权。用户明确同意后才能授权："
                f"`mooring_gate.py allow-push --sha <提交> --reason \"<用户原话>\"`",
            )
        elif missing:
            report.add(
                "<push>", 0, "auth-mismatch",
                "授权令牌绑定的不是这次要推的提交："
                + ", ".join(m[:9] for m in missing),
            )
        elif len(reason) < PUSH_ALLOW_MIN_REASON:
            report.add("<push>", 0, "auth-reason", "授权理由太短，需要写明用户是怎么同意的")
        elif time.time() > expires:
            report.add("<push>", 0, "auth-expired", "推送授权已过期，需要重新征得同意")
        else:
            left = int(expires - time.time())
            print(f"[push] 已授权：{reason}（{left} 秒内有效）")

    for item in updates:
        if item["deletion"]:
            continue
        local_ref = item["local_ref"]
        local_sha = item["local_sha"]
        remote_sha = item["remote_sha"]

        if local_ref.startswith("refs/tags/"):
            # 先推分支再推 tag：否则远端出现指向不存在提交的 tag。
            contains = _git_text(root, ["branch", "-r", "--contains", local_sha]).strip()
            if not contains:
                report.add(
                    "<push>", 0, "tag-order",
                    f"{item['remote_ref']} 指向的提交还不在任何远端分支上；先推分支",
                )
            continue
        if not local_ref.startswith("refs/heads/"):
            continue

        if ZERO_SHA_RE.match(remote_sha):
            files = _git_text(root, ["ls-tree", "-r", "--name-only", local_sha])
            log = _git_text(root, ["log", "--format=%H%x1f%B%x1e", local_sha, "--not", "--remotes"])
        else:
            anc = subprocess.run(
                ["git", "-C", str(root), "merge-base", "--is-ancestor", remote_sha, local_sha],
                capture_output=True, check=False,
            )
            if anc.returncode != 0 and not allow_force:
                report.add(
                    "<push>", 0, "non-ff",
                    f"{item['remote_ref']} 非快进：远端有本地没有的提交，推上去会覆盖它",
                )
                continue
            files = _git_text(root, ["diff", "--name-only", f"{remote_sha}..{local_sha}"])
            log = _git_text(root, ["log", "--format=%H%x1f%B%x1e", f"{remote_sha}..{local_sha}"])

        for name in files.splitlines():
            name = norm(name.strip())
            if not name:
                continue
            if name in PRIVATE_PUSH_PATHS or name.startswith(("files/", "spikes/")):
                report.add(name, 0, "private-path", "私有面文件进入了本次要推送的历史")

        for chunk in log.split("\x1e"):
            if "\x1f" not in chunk:
                continue
            sha, body = chunk.split("\x1f", 1)
            sha = sha.strip()
            stamp = STAMP_RE.search(body)
            if not stamp:
                if any(sha.startswith(a) for a in ack):
                    continue
                subject = _msg_subject(body)
                report.add(
                    "<push>", 0, "no-stamp",
                    f"{sha[:9]} 缺少 Mooring-Gate 尾注（提交时跳过了钩子）：{subject[:50]}",
                )
            elif stamp.group(1) == "skipped":
                print(f"[push] 警告：{sha[:9]} 提交时跳过了门禁 —— {stamp.group(0).strip()}")
    return report.finish()


# ── 双端全量（cross） ─────────────────────────────────────────────────

CROSS_STAMP_NAME = "mooring-cross-stamp.json"
CROSS_STAMP_MAX_AGE = 24 * 3600
CROSS_CONFIG_HINT = "~/.mooring/cross-targets.tsv"

# 全量：门禁自测 + 四道全仓巡检。用 `--no-cross` 阻断递归——自测里也有 cross 用例，
# 而 cross 会再跑一遍自测，不阻断就是无限套娃。
CROSS_SUITE: list[list[str]] = [
    ["{py}", "hooks/selftest.py", "--no-cross"],
    ["{py}", "hooks/mooring_gate.py", "repo", "--all"],
    ["{py}", "hooks/mooring_gate.py", "privacy", "--all"],
    ["{py}", "hooks/mooring_gate.py", "naming", "--all"],
    ["{py}", "hooks/mooring_gate.py", "comment", "--all"],
]


def load_cross_targets(path: Path) -> list[dict[str, str]]:
    """目标清单（本地机器上的配置，不入库）。

    `名称 \t 类型 \t 地址 \t 解释器`，类型为 `local` 或 `ssh`。
    放家目录而不是仓库：里面是主机名或内网地址，进了仓库就是泄露。
    """
    out: list[dict[str, str]] = []
    if not path.is_file():
        return out
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = [p.strip() for p in line.split("\t")]
        if len(parts) < 2:
            continue
        name, kind = parts[0], parts[1]
        detail = parts[2] if len(parts) > 2 else ""
        py = parts[3] if len(parts) > 3 and parts[3] else (
            sys.executable if kind == "local" else "python"
        )
        if kind not in ("local", "ssh"):
            continue
        if kind == "ssh" and not detail:
            continue
        out.append({"name": name, "kind": kind, "detail": detail, "python": py})
    return out


def cross_plan() -> list[list[str]]:
    """测试用短路开关：只测调度逻辑时不必真跑 80 多例。

    `MOORING_CROSS_CHECK=ok|fail` 把检查换成一个必然成功/失败的极短进程，
    这样「任一端失败即拒绝」能用几百毫秒验证。生产路径永远是 full。
    """
    mode = os.environ.get("MOORING_CROSS_CHECK", "full")
    if mode == "ok":
        return [["{py}", "-c", "pass"]]
    if mode == "fail":
        return [["{py}", "-c", "raise SystemExit(3)"]]
    return CROSS_SUITE


def _run_local(archive: bytes, plan: list[list[str]], python: str,
               runner: Path) -> tuple[bool, str]:
    """本机与远端走同一个执行器、同一份计划，避免两端判定漂移。

    执行器取自工作区而不是提交树：树里可能是旧提交，还不含这个脚本。
    """
    tmp = Path(tempfile.mkdtemp(prefix="mooring-cross-"))
    try:
        with tarfile.open(fileobj=io.BytesIO(archive)) as tf:
            tf.extractall(tmp)
        plan_path = tmp / "cross-plan.json"
        plan_path.write_text(json.dumps(plan), encoding="utf-8")
        if not runner.is_file():
            return False, f"缺少执行器：{runner}"
        try:
            r = subprocess.run([python, str(runner), str(tmp), str(plan_path)],
                               capture_output=True, timeout=1800)
        except (OSError, subprocess.TimeoutExpired) as exc:
            return False, f"无法执行 {python}：{exc}"
        out = (r.stdout + r.stderr).decode("utf-8", "replace").strip()
        if os.environ.get("MOORING_CROSS_VERBOSE") == "1" and out:
            print(out, flush=True)
        if r.returncode != 0:
            tail = out.splitlines()[-10:]
            return False, "退出码 %d\n%s" % (r.returncode, "\n".join(tail))
        return True, ""
    except (OSError, tarfile.TarError) as exc:
        return False, f"解包失败：{exc}"
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def _ssh(host: str, remote_cmd: str, timeout: int = 900) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", host, remote_cmd],
        capture_output=True, timeout=timeout,
    )


def _run_ssh(target: dict[str, str], archive: bytes) -> tuple[bool, str]:
    """远端只执行一条 python 调用，所有编排在 cross_run.py 里。

    这台 PC 的默认 shell 是 PowerShell：`&&`、`%TEMP%`、内层引号语义都和 cmd 不同。
    拼命令必然踩到其中一个，所以远端只允许出现「python 脚本 参数 参数」这种形状。
    """
    host = target["detail"]
    py = target["python"]
    if not shutil.which("ssh"):
        return False, "本机没有 ssh，无法验证远端"

    mk = (
        f'{py} -c "import os,tempfile;'
        f"d=os.path.join(tempfile.gettempdir(),'mooring-cross-{int(time.time())}');"
        f'os.makedirs(d,exist_ok=True);print(d)"'
    )
    try:
        probe = _ssh(host, mk, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return False, f"连不上 {host}：{exc}"
    if probe.returncode != 0:
        return False, f"连不上 {host}：{probe.stderr.decode('utf-8', 'replace').strip()[:200]}"
    workdir = probe.stdout.decode("utf-8", "replace").strip().replace("\r", "").splitlines()[-1]

    try:
        with tempfile.TemporaryDirectory() as staging:
            src = Path(staging) / "src.tar"
            src.write_bytes(archive)
            plan = Path(staging) / "cross-plan.json"
            plan.write_text(json.dumps(cross_plan()), encoding="utf-8")
            runner = Path(__file__).resolve().parent / "cross_run.py"
            scp = subprocess.run(
                ["scp", "-q", "-o", "ConnectTimeout=10",
                 str(src), str(plan), str(runner), f"{host}:{workdir}"],
                capture_output=True, timeout=300,
            )
            if scp.returncode != 0:
                return False, f"传到 {host} 失败：{scp.stderr.decode('utf-8', 'replace')[:200]}"

            # -X utf8：PC 上 python 默认按代码页（cp936）输出，回传后全是乱码，
            # 失败时连"哪个用例挂了"都读不出来。
            run = _ssh(
                host,
                f'{py} -X utf8 "{workdir}/cross_run.py" "{workdir}" "{workdir}/cross-plan.json"',
            )
        ok = run.returncode == 0
        out = (run.stdout + run.stderr).decode("utf-8", "replace").strip()
        if os.environ.get("MOORING_CROSS_VERBOSE") == "1" and out:
            print(out, flush=True)
        tail = out.splitlines()[-10:]
        return ok, "" if ok else f"退出码 {run.returncode}\n" + "\n".join(tail)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return False, f"{host} 执行异常：{exc}"
    finally:
        try:
            cleanup = (
                py + ' -c "import shutil;'
                "shutil.rmtree(r'" + workdir + "',ignore_errors=True)\""
            )
            _ssh(host, cleanup, timeout=60)
        except Exception:
            pass


def gate_cross(root: Path, sha: str, targets_path: Path, force: bool = False) -> int:
    """双端全量：同一个提交树，在本机与远端各跑一遍，两端都绿才放行。

    为什么按提交树而不是工作区：推上去的是提交，工作区干净与否与推送内容无关。
    用 `git archive <sha>` 取树，两端解出来的东西逐字节相同，测的才是同一份东西。

    为什么必须两端：这是双端产品。只在 Mac 上绿，说明不了 Windows 上那套
    shell 缺失、路径分隔符、代码页的坑不存在——而这几个坑本项目全部踩过。
    """
    report = Report("cross")
    if not sha:
        report.add("<cross>", 0, "no-sha", "拿不到要推送的提交")
        return report.finish()
    full = _git_text(root, ["rev-parse", "--verify", f"{sha}^{{commit}}"]).strip()
    if not full:
        report.add("<cross>", 0, "bad-sha", f"解析不出提交：{sha}")
        return report.finish()
    sha = full  # 用完整对象名做凭据键，否则 `HEAD` 会被当成一个固定槽位

    targets = load_cross_targets(targets_path)
    if len(targets) < 2:
        report.add(
            "<cross>", 0, "targets",
            f"双端门禁需要至少两个目标，当前 {len(targets)} 个；配置写在 {CROSS_CONFIG_HINT}",
        )
        return report.finish()

    stamp_path = root / ".git" / CROSS_STAMP_NAME
    try:
        stamp = json.loads(stamp_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        stamp = {}
    record = stamp.get(sha) if isinstance(stamp, dict) else None
    if not force and isinstance(record, dict):
        age = time.time() - float(record.get("at", 0))
        passed = record.get("targets", {})
        if age < CROSS_STAMP_MAX_AGE and all(passed.get(t["name"]) for t in targets):
            print(f"[cross] 复用 {sha[:9]} 的双端绿凭据（{int(age)} 秒前）")
            return 0

    try:
        arc = subprocess.run(
            ["git", "-C", str(root), "archive", "--format=tar", sha],
            capture_output=True, check=False,
        )
    except FileNotFoundError:
        print("[gate] 找不到 git", file=sys.stderr)
        return 2
    if arc.returncode != 0 or not arc.stdout:
        report.add("<cross>", 0, "archive", f"取不到 {sha[:9]} 的树："
                   + arc.stderr.decode("utf-8", "replace").strip()[:200])
        return report.finish()

    results: dict[str, bool] = {}
    failures: list[str] = []
    for target in targets:
        if target["kind"] == "local":
            ok, detail = _run_local(
                arc.stdout, cross_plan(), target["python"],
                Path(__file__).resolve().parent / "cross_run.py",
            )
        else:
            ok, detail = _run_ssh(target, arc.stdout)
        results[target["name"]] = ok
        print(f"[cross] {target['name']:<10} {'通过' if ok else '失败'}")
        if not ok:
            failures.append(f"{target['name']}：{detail}")

    for line in failures:
        report.add("<cross>", 0, "failed", line)
    if not failures:
        try:
            stamp[sha] = {"at": time.time(), "targets": results}
            stamp_path.parent.mkdir(parents=True, exist_ok=True)
            stamp_path.write_text(json.dumps(stamp, ensure_ascii=False), encoding="utf-8")
        except OSError:
            pass
    return report.finish()


# ── 门禁卫生（hygiene） ──────────────────────────────────────────────

HOOK_FILES = (".githooks/pre-commit", ".githooks/commit-msg", ".githooks/pre-push")


def gate_hygiene(root: Path, mode: str, paths: list[str]) -> int:
    """钩子存在、可执行、被 git 指到。

    这道门禁防的是最难发现的一种失效：门禁写了、也跑过，但 git 根本没调用它。
    钩子文件没有可执行位时 git 静默跳过，退出码 0，看起来和"检查通过"一模一样。
    """
    report = Report("hygiene")

    for rel in HOOK_FILES:
        path = root / rel
        if not path.is_file():
            report.add(rel, 0, "hy-missing", "钩子文件不存在", "")
            continue
        # 可执行位只对 POSIX 有意义；Windows 上 git 不执行钩子，检查它等于自欺
        if os.name != "nt" and not (path.stat().st_mode & 0o111):
            report.add(rel, 0, "hy-noexec",
                       "钩子没有可执行位，git 会静默忽略它（git add --chmod=+x 修复）", "")

    configured = _git_text(root, ["config", "--get", "core.hooksPath"]).strip()
    if configured != ".githooks":
        message = f"core.hooksPath 是 {configured or '(未设置)'}，应为 .githooks；否则钩子从不运行"
        if os.name == "nt":
            print(f"[warn] {message}（本机 git 不执行钩子，已记录）")
            report.warns += 1
        else:
            report.add(".git/config", 0, "hy-hookspath", message, "")

    if os.environ.get("MOORING_SKIP_GATES") == "1":
        print("[warn] MOORING_SKIP_GATES=1：本轮门禁被绕过，汇报时必须写明绕过了什么")

    return report.finish()


# ── 文件规模（size） ─────────────────────────────────────────────────

SIZE_EXEMPT_RE = re.compile(r"file-size-exemption:\s*(\d+)")


def load_size_rules(root: Path):
    rules: list[tuple[re.Pattern, int, int, str]] = []
    path = root / "hooks/lib/size-rules.tsv"
    if path.is_file():
        for line in path.read_text(encoding="utf-8-sig").splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 4:
                continue
            rules.append((re.compile(cols[1]), int(cols[2]), int(cols[3]), cols[0]))
    return rules


def load_size_allow(root: Path) -> tuple[dict[str, tuple[int, str]], list[str]]:
    allow: dict[str, tuple[int, str]] = {}
    problems: list[str] = []
    path = root / "hooks/lib/size-allow.tsv"
    if not path.is_file():
        return allow, problems
    for lineno, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), start=1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) < 3:
            problems.append(f"hooks/lib/size-allow.tsv:{lineno} 需要 3 列（路径/上限/理由）")
            continue
        try:
            cap = int(cols[1])
        except ValueError:
            problems.append(f"hooks/lib/size-allow.tsv:{lineno} 上限不是整数")
            continue
        if len(cols[2].strip()) < 8:
            problems.append(f"hooks/lib/size-allow.tsv:{lineno} 理由太短")
            continue
        allow[norm(cols[0])] = (cap, cols[2].strip())
    return allow, problems


def count_code_lines(path: str, text: str) -> int:
    """按 ESLint max-lines 语义计数：跳过空行与纯注释行。"""
    ext = ext_of(path)
    total = 0
    in_block = False
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        if ext in (".rs", ".css") or is_hook(path):
            if in_block:
                if "*/" in stripped:
                    in_block = False
                continue
            if stripped.startswith("/*"):
                if "*/" not in stripped:
                    in_block = True
                continue
            if stripped.startswith("//"):
                continue
        if ext in (".py", ".sh", ".toml", ".yml", ".yaml") and stripped.startswith("#"):
            continue
        total += 1
    return total


def gate_size(root: Path, mode: str, paths: list[str]) -> int:
    """单文件不许长到没人敢改；历史巨型文件走白名单，且只减不增。"""
    rules = load_size_rules(root)
    if not rules:
        print("[size] 规则表缺失，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    allow, problems = load_size_allow(root)
    report = Report("size")
    for problem in problems:
        report.add(problem.split(":")[0], 0, "sz-allow-invalid", problem, "")

    files = paths if paths else walk_files(root)
    checked = 0
    for path in files:
        if ext_of(path) not in (".rs", ".py", ".md", ".css", ".html", ".sh"):
            continue
        text = read_work(root, path)
        if not text:
            continue
        matched = next(((err, warn, kind) for rx, err, warn, kind in rules if rx.search(path)), None)
        if matched is None:
            continue
        error_cap, warn_cap, _kind = matched
        lines = count_code_lines(path, text)
        checked += 1

        exempt = SIZE_EXEMPT_RE.search(text)
        if exempt:
            error_cap = max(error_cap, int(exempt.group(1)))

        if path in allow:
            cap, _reason = allow[path]
            if lines > cap:
                report.add(path, 0, "sz-over-allow",
                           f"{lines} 行超过白名单上限 {cap}（白名单只减不增）", "")
            elif lines <= error_cap:
                report.add(path, 0, "sz-allow-stale",
                           f"已降到 {lines} 行（阈值 {error_cap}），请从白名单移除", "")
            elif lines < cap * 0.9:
                report.warns += 1
                print(f"[warn] {path} 白名单上限 {cap} 偏松，当前 {lines} 行，可收紧")
            continue

        if lines > error_cap * 1.05:
            report.add(path, 0, "sz-over", f"{lines} 行超过上限 {error_cap}", "")
        elif lines > error_cap:
            report.warns += 1
            print(f"[warn] {path} {lines} 行，略超上限 {error_cap}（5% 容差内）")
        elif lines > warn_cap:
            report.warns += 1
            print(f"[warn] {path} {lines} 行，超过提醒线 {warn_cap}")

    if not checked:
        print("[size] 跳过：没有可计数的源文件")
        return report.finish()
    return report.finish()


# ── 界面色值（ui-tokens） ────────────────────────────────────────────


def load_ui_rules(root: Path):
    tokens: list[re.Pattern] = []
    scan: list[re.Pattern] = []
    deny: list[tuple[str, re.Pattern, str]] = []
    path = root / "hooks/lib/ui-token-rules.tsv"
    if path.is_file():
        for line in path.read_text(encoding="utf-8-sig").splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 2 or len(cols[1]) < 1:
                continue
            if cols[0] == "T":
                tokens.append(re.compile(cols[1]))
            elif cols[0] == "S":
                scan.append(re.compile(cols[1]))
            elif cols[0] == "D" and len(cols) >= 3:
                deny.append((cols[1], re.compile(cols[2]), cols[3] if len(cols) > 3 else ""))
    return tokens, scan, deny


def gate_ui_tokens(root: Path, mode: str, paths: list[str]) -> int:
    """色值只能来自 token 文件，样式里不许出现裸色。

    一旦允许随手写十六进制，主题就分裂成两套：改 token 的地方不生效，
    真正生效的是散落在组件里的那些字面量，最后没人知道界面到底用哪个色。
    """
    tokens, scan, deny = load_ui_rules(root)
    if not scan or not deny:
        print("[ui-tokens] 规则表缺失，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    report = Report("ui-tokens")
    files = paths if paths else walk_files(root)
    checked = 0
    for path in files:
        if not any(rx.search(path) for rx in scan):
            continue
        if any(rx.search(path) for rx in tokens):
            continue
        checked += 1
        text = read_work(root, path)
        for idx, line in enumerate(text.splitlines(), start=1):
            for rule_id, rx, note in deny:
                if rx.search(line):
                    report.add(path, idx, rule_id, note, line)
    if not checked:
        print("[ui-tokens] 跳过：没有需要检查的样式文件")
    return report.finish()


# ── 功能下线残留（retired） ──────────────────────────────────────────


def load_retired(root: Path):
    keywords: list[tuple[str, str]] = []
    targets: list[tuple[str, str]] = []
    path = root / "hooks/lib/retired-features.tsv"
    if path.is_file():
        for line in path.read_text(encoding="utf-8-sig").splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 2:
                continue
            if cols[0] == "K":
                keywords.append((cols[1].strip(), cols[2].strip() if len(cols) > 2 else ""))
            elif cols[0] == "T":
                targets.append((cols[1].strip(), cols[2].strip() if len(cols) > 2 else ""))
    return keywords, targets


def gate_retired(root: Path, mode: str, paths: list[str]) -> int:
    """下线或推迟的功能，不得残留在登记表与打包清单里。

    删代码时没人回头清清单，等到打包才炸——那种故障发生在最不该出错的时刻。
    """
    keywords, targets = load_retired(root)
    if not keywords:
        print("[retired] 跳过：下线登记表为空（有功能下线时再登记）")
        return 0
    if not targets:
        print("[retired] 规则表缺少 T 行，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    report = Report("retired")
    for rel, note in targets:
        path = root / rel
        if not path.is_file():
            report.add(rel, 0, "rt-target-missing",
                       f"扫描目标不存在（改名后检查会静默失效）：{note}", "")
            continue
        text = read_work(root, rel).lower().replace("-", "_")
        for keyword, reason in keywords:
            if keyword.lower().replace("-", "_") in text:
                report.add(rel, 0, "rt-remnant", f"仍残留已下线功能「{keyword}」（{reason}）", "")
    return report.finish()


# ── 启动路径凭据（startup-keychain） ─────────────────────────────────


def rust_strip_comments(text: str) -> str:
    """把 Rust 注释替换成等长空白，字符串原样保留。

    两件事必须同时成立，否则判定会歪：
    - 注释里的 API 名不算违规（注释经常写"这里不读钥匙串"），所以要抹掉；
    - 字符串里的路径算违规（`Command::new("/usr/bin/security")` 就是真调用），所以不能抹。
    """
    out = list(text)
    i, n = 0, len(text)

    while i < n:
        ch = text[i]

        # 原始字符串 r"..." / r#"..."# / br#"..."#
        level = 0
        start = i
        if ch == "r":
            level = 1
        elif ch == "b" and i + 1 < n and text[i + 1] == "r":
            level = 2
        if level:
            j = i + level
            hashes = 0
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                terminator = '"' + "#" * hashes
                k = text.find(terminator, j + 1)
                i = n if k < 0 else k + len(terminator)
                continue
            i = start + level
            continue

        if ch == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\":
                    j += 2
                    continue
                if text[j] == '"':
                    j += 1
                    break
                j += 1
            i = j
            continue

        # 字符字面量与生命周期共用单引号，只有形如 'a' / '\n' 才当字面量跳过
        if ch == "'":
            m = re.match(r"'(?:\\.|[^\\'])'", text[i:])
            i += m.end() if m else 1
            continue

        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            for p in range(i, j):
                out[p] = " "
            i = j
            continue

        if text.startswith("/*", i):
            depth, j = 0, i
            while j < n:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                    continue
                if text.startswith("*/", j):
                    depth -= 1
                    j += 2
                    if depth == 0:
                        break
                    continue
                j += 1
            for p in range(i, min(j, n)):
                if out[p] != "\n":
                    out[p] = " "
            i = j
            continue

        i += 1

    return "".join(out)


FN_RE = re.compile(r"\bfn\s+([A-Za-z_]\w*)\s*(?:<[^{;]*?>)?\s*\(")
CALL_RE = re.compile(r"\b([A-Za-z_]\w*)\s*(?:::\s*)?\(")
NOT_CALLS = frozenset(
    {"if", "while", "for", "match", "return", "Some", "Ok", "Err", "None", "loop",
     "async", "await", "move", "fn", "let", "vec", "format", "println", "write",
     "unwrap", "expect", "map", "and_then", "unwrap_or", "to_string", "into"}
)


def _brace_body(text: str, open_index: int) -> tuple[int, int]:
    """从 `{` 开始找配对的 `}`，返回 (起始, 结束) 的下标。"""
    depth = 0
    for i in range(open_index, len(text)):
        ch = text[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return open_index, i + 1
    return open_index, len(text)


def rust_functions(path: str, text: str) -> list[tuple[str, int, int, str, str, str]]:
    """列出文件里的函数：[(名字, 函数起始行, 正文起始行, 调用用正文, 路径, 命中用正文)]。

    调用用正文抹掉字符串（避免把字符串里的同名词当调用）；
    命中用正文保留字符串（`Command::new("/usr/bin/security")` 必须能被看见）。
    跳过 trait 里的声明（`fn f();`），那种没有函数体，追进去会误判。
    """
    uncommented = rust_strip_comments(text)
    calls_text = blank_strings(uncommented)
    result: list[tuple[str, int, int, str, str, str]] = []

    for m in FN_RE.finditer(calls_text):
        brace = calls_text.find("{", m.end())
        if brace < 0:
            continue
        if calls_text.find(";", m.end(), brace) >= 0:
            continue
        start, end = _brace_body(calls_text, brace)
        line = calls_text.count("\n", 0, m.start()) + 1
        body_line = calls_text.count("\n", 0, start) + 1
        result.append(
            (m.group(1), line, body_line, calls_text[start:end], path, uncommented[start:end])
        )
    return result


def load_startup_rules(root: Path):
    entry_rx: list[tuple[re.Pattern, str]] = []
    api: list[tuple[str, re.Pattern, str]] = []

    entry_path = root / "hooks/lib/startup-keychain-entry.tsv"
    if entry_path.is_file():
        for line in entry_path.read_text(encoding="utf-8-sig").splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 2:
                continue
            entry_rx.append((re.compile(cols[1]), cols[2] if len(cols) > 2 else ""))

    api_path = root / "hooks/lib/startup-keychain-api.tsv"
    if api_path.is_file():
        for line in api_path.read_text(encoding="utf-8-sig").splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 3:
                continue
            api.append((cols[1], re.compile(cols[2]), cols[3] if len(cols) > 3 else ""))
    return entry_rx, api


def load_startup_allow(root: Path) -> tuple[dict, list[str]]:
    allow: dict[tuple[str, str, str], str] = {}
    problems: list[str] = []
    path = root / "hooks/lib/startup-keychain-allow.tsv"
    if not path.is_file():
        return allow, problems
    for lineno, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), start=1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) < 4:
            problems.append(f"hooks/lib/startup-keychain-allow.tsv:{lineno} 需要 4 列（路径/函数/规则/理由）")
            continue
        reason = cols[3].strip()
        if len(reason) < 8:
            problems.append(f"hooks/lib/startup-keychain-allow.tsv:{lineno} 理由太短，等于没写")
            continue
        allow[(norm(cols[0]), cols[1].strip(), cols[2].strip())] = reason
    return allow, problems


def gate_startup_keychain(root: Path, mode: str, paths: list[str], max_depth: int = 8) -> int:
    """启动入口的调用链里出现凭据读取即失败。

    判定看的是「从启动入口出发能不能走到」，不是「文件里有没有这个词」：
    挂载流程里读钥匙串是正常的，启动流程里读才会弹授权框。
    """
    entry_rx, api = load_startup_rules(root)
    if not entry_rx or not api:
        print("[startup-keychain] 规则表缺失，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    allow, problems = load_startup_allow(root)
    report = Report("startup-keychain")
    for problem in problems:
        report.add(problem.split(":")[0], 0, "sk-allow-invalid", problem, "")

    sources = paths if paths else [p for p in file_list(root, "all", []) if p.endswith(".rs")]
    sources = [p for p in sources if p.endswith(".rs") and not is_fixture(p)
               and "/target/" not in f"/{p}"]
    if not sources:
        if report.errors:
            return report.finish()
        print("[startup-keychain] 跳过：仓库内没有 Rust 源码（门禁在写入首个 .rs 后开始生效）")
        return 0

    functions: dict[str, list[tuple[str, int, int, str, str, str]]] = {}
    for path in sources:
        text = read_work(root, path)
        for fn in rust_functions(path, text):
            functions.setdefault(fn[0], []).append(fn)

    entries = [fn for fns in functions.values() for fn in fns
               if any(rx.search(fn[4]) for rx, _ in entry_rx)]
    if not entries:
        report.add("hooks/lib/startup-keychain-entry.tsv", 0, "sk-no-entry",
                   "没有文件命中启动入口规则，门禁在此处会空转", "")
        return report.finish()

    seen: set[tuple[str, int]] = set()
    parents: dict[tuple[str, int], tuple[str, int] | None] = {}
    frontier = [(fn, None) for fn in entries]
    depth = 0

    while frontier and depth <= max_depth:
        nxt = []
        for (name, line, body_line, body, path, api_body), parent in frontier:
            key = (path, line)
            if key in seen:
                continue
            seen.add(key)
            parents[key] = parent

            for rule_id, rx, note in api:
                hit = rx.search(api_body)
                if not hit:
                    continue
                if (norm(path), name, rule_id) in allow:
                    continue
                chain = " → ".join(f"{Path(p).name}:{n}" for p, n in _chain(key, parents))
                hit_line = body_line + api_body.count("\n", 0, hit.start())
                report.add(path, hit_line, rule_id, f"{note}｜{chain}", "")

            for call in CALL_RE.finditer(body):
                callee = call.group(1)
                if callee in NOT_CALLS:
                    continue
                for fn in functions.get(callee, []):
                    if (fn[4], fn[1]) not in seen:
                        nxt.append((fn, key))
        frontier = nxt
        depth += 1

    return report.finish()


def _chain(key, parents) -> list[tuple[str, int]]:
    out = [key]
    seen = {key}
    while True:
        parent = parents.get(out[-1])
        if parent is None or parent in seen:
            break
        out.append(parent)
        seen.add(parent)
    return list(reversed(out))


# ── 规则文档防漂移（rule-index） ─────────────────────────────────────

REF_RE = re.compile(
    r"(?<![\w/.-])((?:files|docs|hooks|server|scripts|design|spikes)/[\w\-./]+\.(?:md|tsv|py|rs|toml|sh|yml|yaml|json|css))"
)
SECTION_RE = re.compile(r"^(#{2,4})\s+(\d+(?:\.\d+)*)\.?\s+(.*)$")
ADR_RE = re.compile(r"^##\s+ADR-(\d{3})\b(.*)$")
MOVED_RE = re.compile(r"已迁出|已移除|已删除|见\s|指针")


def load_rule_index_config(root: Path):
    docs: list[tuple[str, str]] = []
    scans: list[tuple[str, str]] = []
    examples: list[re.Pattern] = []
    pending: dict[str, str] = {}
    path = root / "hooks/lib/rule-index-rules.tsv"
    if not path.is_file():
        return docs, scans, examples, pending
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = line.split("\t")
        kind = cols[0].strip()
        if kind == "DOC" and len(cols) >= 2:
            docs.append((cols[1].strip(), cols[2].strip() if len(cols) > 2 else ""))
        elif kind == "SCAN" and len(cols) >= 2:
            scans.append((cols[1].strip(), cols[2].strip() if len(cols) > 2 else ""))
        elif kind == "EXAMPLE" and len(cols) >= 2:
            examples.append(re.compile(cols[1].strip()))
        elif kind == "PENDING" and len(cols) >= 3:
            pending[cols[1].strip()] = cols[2].strip()
    return docs, scans, examples, pending


def gate_rule_index(root: Path, mode: str, paths: list[str]) -> int:
    """规则文档的编号与引用必须自洽。

    编号重复的后果不是排版难看：两处写同一个章节号，改了一处，另一处就变成
    「按旧规则干活」的陷阱；引用的路径写错则更隐蔽——读者点不到，也不知道该信哪份。
    """
    docs, scans, examples, pending = load_rule_index_config(root)
    if not docs and not scans:
        print("[rule-index] 规则索引配置为空，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    report = Report("rule-index")
    section_owner: dict[str, tuple[str, int]] = {}
    adr_owner: dict[str, tuple[str, int]] = {}

    # 私有面不入库：整个 files/ 都没检出时这是公开面克隆，配置项跳过；检出后缺失即真漂移。
    private_tree_absent = not (root / "files").is_dir()
    skipped_private = 0

    def scan_doc(rel: str, want_sections: bool) -> None:
        nonlocal skipped_private
        if not (root / rel).is_file():
            if private_tree_absent and rel.startswith(PRIVATE_PUSH_PATHS):
                skipped_private += 1
            else:
                report.add(rel, 0, "ri-doc-missing", "配置里列出的文档不存在", "")
            return
        path = root / rel
        last_num: tuple[int, ...] | None = None
        for idx, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), start=1):
            adr = ADR_RE.match(line)
            if adr:
                if adr.group(1) in adr_owner:
                    other, oline = adr_owner[adr.group(1)]
                    report.add(rel, idx, "ri-adr-dup",
                               f"ADR-{adr.group(1)} 已在 {other}:{oline} 定义", line)
                else:
                    adr_owner[adr.group(1)] = (rel, idx)

            if want_sections:
                sec = SECTION_RE.match(line)
                # 迁出指针的编号抄自原文档，不遵循本文档的顺序，两种判定都要放过它。
                if sec and not MOVED_RE.search(sec.group(3)):
                    # 保留全部层级：3.20.1 是 3.20 的子节，截成两段会被判成「与父节相同」。
                    cur = tuple(int(x) for x in sec.group(2).split("."))
                    if last_num is not None and cur <= last_num:
                        report.add(rel, idx, "ri-section-order",
                                   f"章节编号必须递增：{'.'.join(map(str, cur))} 排在 "
                                   f"{'.'.join(map(str, last_num))} 之后", line)
                    last_num = cur
                    sid = sec.group(2)
                    if sid in section_owner:
                        other, oline = section_owner[sid]
                        report.add(rel, idx, "ri-section-dup",
                                   f"章节 {sid} 已在 {other}:{oline} 定义", line)
                    else:
                        section_owner[sid] = (rel, idx)

            for m in REF_RE.finditer(line):
                ref = m.group(1)
                if any(rx.search(ref) for rx in examples):
                    continue
                if (root / ref).exists():
                    if ref in pending:
                        report.add(rel, idx, "ri-pending-stale",
                                   f"引用已存在，请从 PENDING 表删掉：{ref}", pending[ref])
                    continue
                if ref in pending:
                    report.warns += 1
                    continue
                report.add(rel, idx, "ri-ref-missing", f"引用路径不存在：{ref}", line.strip())

    for rel, _note in docs:
        scan_doc(rel, True)
    for rel, _note in scans:
        scan_doc(rel, False)

    if skipped_private:
        print(f"[rule-index] 跳过 {skipped_private} 处私有面文档：未检出 files/（公开面克隆）")

    return report.finish()


def run_chain(root: Path, mode: str) -> int:
    # 先查钩子本身是否真的在跑：它失效时后面的结论都不成立
    code = gate_hygiene(root, mode, [])
    if code:
        return code
    code = gate_repo(root, mode, [])
    if code:
        return code
    code = gate_privacy(root, mode, [], None)
    if code:
        return code
    # 文件名与是否入库无关，始终扫整个工作区
    code = gate_naming(root, "all", [])
    if code:
        return code
    code = gate_rule_index(root, "all", [])
    if code:
        return code
    code = gate_size(root, "all", [])
    if code:
        return code
    code = gate_ui_tokens(root, "all", [])
    if code:
        return code
    code = gate_retired(root, "all", [])
    if code:
        return code
    # 启动路径是跨文件属性，只跑「已改动文件」等于没查
    code = gate_startup_keychain(root, "all", [])
    if code:
        return code
    return gate_comment(root, mode, [])


def main(argv: list[str]) -> int:
    if not argv:
        print(__doc__)
        return 0

    cmd = argv[0]
    rest = argv[1:]

    mode = "all" if cmd in ("naming", "pre-push") else "staged"
    if cmd == "pre-commit":
        mode = "staged"
    paths: list[str] = []
    message_file: str | None = None
    updates_file: str | None = None
    sha = ""
    targets_file: str | None = None
    force = False
    reason = ""
    ttl = PUSH_ALLOW_TTL
    root = repo_root()

    i = 0
    while i < len(rest):
        arg = rest[i]
        if arg == "--staged":
            mode = "staged"
        elif arg == "--all":
            mode = "all"
        elif arg == "--message-file":
            i += 1
            if i >= len(rest):
                print("[gate] --message-file 需要一个路径", file=sys.stderr)
                return 2
            message_file = rest[i]
        elif arg == "--updates":
            i += 1
            if i >= len(rest):
                print("[gate] --updates 需要一个路径（或用 - 读 stdin）", file=sys.stderr)
                return 2
            updates_file = rest[i]
        elif arg == "--sha":
            i += 1
            if i >= len(rest):
                print("[gate] --sha 需要一个提交", file=sys.stderr)
                return 2
            sha = rest[i]
        elif arg == "--targets":
            i += 1
            if i >= len(rest):
                print("[gate] --targets 需要一个路径", file=sys.stderr)
                return 2
            targets_file = rest[i]
        elif arg == "--reason":
            i += 1
            if i >= len(rest):
                print("[gate] --reason 需要文本", file=sys.stderr)
                return 2
            reason = rest[i]
        elif arg == "--ttl":
            i += 1
            if i >= len(rest):
                print("[gate] --ttl 需要秒数", file=sys.stderr)
                return 2
            try:
                ttl = int(rest[i])
            except ValueError:
                print("[gate] --ttl 必须是整数秒", file=sys.stderr)
                return 2
        elif arg == "--force":
            force = True
        elif arg == "--root":
            i += 1
            root = Path(rest[i])
        elif arg.startswith("--"):
            print(f"[gate] 未知参数: {arg}", file=sys.stderr)
            return 2
        else:
            paths.append(arg)
            mode = "paths"
        i += 1

    if cmd == "comment":
        return gate_comment(root, mode, paths)
    if cmd == "naming":
        return gate_naming(root, mode, paths)
    if cmd == "privacy":
        return gate_privacy(root, mode, paths, message_file)
    if cmd == "repo":
        return gate_repo(root, mode, paths)
    if cmd == "rule-index":
        return gate_rule_index(root, mode, paths)
    if cmd == "hygiene":
        return gate_hygiene(root, mode, paths)
    if cmd == "size":
        return gate_size(root, mode, paths)
    if cmd == "ui-tokens":
        return gate_ui_tokens(root, mode, paths)
    if cmd == "retired":
        return gate_retired(root, mode, paths)
    if cmd == "startup-keychain":
        return gate_startup_keychain(root, mode, paths)
    if cmd == "testlock":
        return gate_testlock(root, mode, paths, message_file)
    if cmd == "oracleack":
        return gate_oracleack(root, mode, paths, message_file)
    if cmd == "commitmsg":
        return gate_commitmsg(root, message_file)
    if cmd == "push":
        if updates_file == "-":
            updates_text = sys.stdin.read()
        elif updates_file:
            fp = Path(updates_file)
            if not fp.is_file():
                print(f"[gate] 找不到推送清单: {updates_file}", file=sys.stderr)
                return 2
            updates_text = fp.read_bytes().decode("utf-8", "replace")
        else:
            print("[gate] push 需要 --updates（钩子会把 stdin 转成临时文件）", file=sys.stderr)
            return 2
        return gate_push(root, updates_text, allow_force=os.environ.get("MOORING_ALLOW_FORCE") == "1")
    if cmd == "allow-push":
        target = sha or _git_text(root, ["rev-parse", "HEAD"]).strip()
        if not target:
            print("[gate] 解析不出提交", file=sys.stderr)
            return 2
        if len(reason.strip()) < PUSH_ALLOW_MIN_REASON:
            print("[gate] 授权理由不能为空，且要写明用户是怎么同意的", file=sys.stderr)
            return 2
        path = write_push_allow(root, [target], reason.strip(), ttl)
        print(f"[allow-push] 已授权 {target[:9]}，{ttl} 秒内有效")
        print(f"[allow-push] 理由：{reason.strip()}")
        print(f"[allow-push] 令牌：{path}")
        return 0
    if cmd == "revoke-push":
        path = push_allow_path(root)
        if path.is_file():
            path.unlink()
            print("[revoke-push] 已撤销")
        else:
            print("[revoke-push] 本来就没有授权")
        return 0
    if cmd == "cross":
        if not sha and updates_file:
            text = (sys.stdin.read() if updates_file == "-"
                    else Path(updates_file).read_bytes().decode("utf-8", "replace")
                    if Path(updates_file).is_file() else "")
            heads = [u["local_sha"] for u in parse_push_updates(text)
                     if not u["deletion"] and u["local_ref"].startswith("refs/heads/")]
            sha = heads[0] if heads else ""
        if not sha:
            sha = _git_text(root, ["rev-parse", "HEAD"]).strip()
        targets = (Path(targets_file) if targets_file
                   else Path.home() / ".mooring" / "cross-targets.tsv")
        return gate_cross(root, sha, targets, force=force)
    if cmd in ("pre-commit", "pre-push"):
        code = run_chain(root, mode)
        if code:
            return code
        # testlock 需要提交信息才能判豁免，因此只在 commit-msg 里跑 staged 模式；
        # 推送前跑全仓覆盖形状巡检（不涉及提交信息），oracleack 跟 pre-commit 走。
        if cmd == "pre-commit":
            return gate_oracleack(root, mode, [], None)
        return gate_testlock(root, "all", [], None)
    if cmd == "rules":
        for name in ("comment-rules", "privacy-rules", "repo-forbidden",
                     "testlock-rules", "commit-rules"):
            p = root / "hooks/lib" / f"{name}.tsv"
            if not p.is_file():
                print(f"{name:<18} 缺失")
                continue
            count = sum(
                1 for line in p.read_text(encoding="utf-8-sig").splitlines()
                if line.strip() and not line.lstrip().startswith("#")
            )
            print(f"{name:<18} {count} 条")
        return 0

    print(f"[gate] 未知子命令: {cmd}\n", file=sys.stderr)
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
