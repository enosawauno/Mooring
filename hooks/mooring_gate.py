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
    pre-commit                                    依次跑四道（staged）
    pre-push                                      依次跑四道（all）
    rules                                         打印规则条数（自检用）

退出码：0 通过（可能有 warning），1 有 error，2 环境/规则错误。
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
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


# ── 调度 ─────────────────────────────────────────────────────────────


class LOG:
    debug = bool(os.environ.get("MOORING_GATE_DEBUG"))


GATES = [
    ("repo", lambda r, m, p: gate_repo(r, m, p)),
    ("privacy", None),
    ("naming", None),
    ("comment", None),
]


def run_chain(root: Path, mode: str) -> int:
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
    if cmd in ("pre-commit", "pre-push"):
        return run_chain(root, "staged" if cmd == "pre-commit" else "all")
    if cmd == "rules":
        for name in ("comment-rules", "privacy-rules", "repo-forbidden"):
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
