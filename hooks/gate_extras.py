"""从 mooring_gate 拆出来的门禁：下线残留、交接文档、镜像一致性。

为什么单独一个文件：主文件已经顶过三次规模上限。拆的依据不是「类别好看」，
而是「实现不依赖其它门禁的内部状态」——这三道都只读文件（镜像那道再调一次
同步脚本取清单）、不需要 diff、不需要调用图，搬出来零风险。

基础设施（Report / read_work）仍然从主文件导入。调用方向是单向的：
主文件在分发处延迟导入本模块，本模块在顶层导入主文件——运行时主文件已加载完成。
"""

import base64 as _base64
import binascii as _binascii
import hashlib
import json as _json
import os as _os
import re as _re
import shutil as _shutil
import subprocess as _subprocess
import sys
import tempfile as _tempfile
from pathlib import Path

from dev_gate import dev_processes, load_dev_rules, run_dev  # noqa: F401 注册用
from mooring_gate import (
    Report,
    _git,
    _git_text,
    file_list,
    load_rules,
    load_ui_rules,
    read_work,
    slurp,
    walk_files,
)

# 交接文档的六个必需章节。改动这里必须同步改 templates 与 AGENTS.md，
# 否则下一个人会照着模板写出「门禁认不出」的文档。
REQUIRED_SECTIONS = [
    "必须先读",
    "当前实时情况",
    "已经做了什么",
    "下一步按顺序",
    "验证边界",
    "禁止事项",
]

HANDOFF_DIR = "files/handoff"
HANDOFF_TEMPLATE = "HANDOFF-TEMPLATE.md"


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


def run_retired(root: Path, mode: str, paths: list[str]) -> int:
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


def run_handoff(root: Path, mode: str, paths: list[str]) -> int:
    """交接文档必须按模板的六节写，不能只给一段摘要。

    摘要式交接的问题不是不好看，是「少了哪一节没人知道」：没写验证边界的交接，
    下一个人会把纸面规则当成实测结论；没写禁止事项的交接，会有人顺手推上去。
    所以按节检查，缺一节就报。
    """
    folder = root / HANDOFF_DIR
    if not folder.is_dir():
        print(f"[handoff] 跳过：没有 {HANDOFF_DIR}/ 目录（尚未产生过交接）")
        return 0

    docs = sorted(p for p in folder.glob("*.md") if p.name != HANDOFF_TEMPLATE)
    if not docs:
        print(f"[handoff] 跳过：{HANDOFF_DIR}/ 下还没有交接文档")
        return 0

    report = Report("handoff")
    for path in docs:
        rel = f"{HANDOFF_DIR}/{path.name}"
        if not path.name[:8].isdigit() or "-handoff-" not in path.name:
            report.add(rel, 0, "ho-name",
                       "交接文件名必须是 yyyymmdd-handoff-<主题>.md（按日期排序才能取到最新一份）", "")
        text = path.read_text(encoding="utf-8", errors="replace")
        headings = [line for line in text.splitlines() if line.startswith("## ")]
        joined = "\n".join(headings)
        for section in REQUIRED_SECTIONS:
            if section not in joined:
                report.add(rel, 0, "ho-section",
                           f"缺少必需章节「{section}」——按 HANDOFF-TEMPLATE.md 补齐，不要只给摘要", "")
    return report.finish()


# ── 镜像（mirror）：PC 上那份拷贝必须与本机一致 ──────────────────────


def mirror_target() -> str | None:
    """读 `~/.mooring/pc-mirror.tsv` 里的 pc 行，返回 `目标:远端目录`。

    没配置就返回 None：这道门禁是给「有第二台机器」的人用的，别人 clone 下来
    不该因为没配 NAS 就被拦在提交之外。没配置时跳过，配了就必须一致。
    """
    path = Path(_os.environ.get("MOORING_MIRROR_CONFIG") or Path.home() / ".mooring" / "pc-mirror.tsv")
    if not path.is_file():
        return None
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = [col.strip() for col in line.split("\t")]
        if len(cols) < 4 or cols[0] != "pc":
            continue
        return f"{cols[2]}:{cols[3].rstrip('/')}"
    return None


def local_manifest(root: Path) -> dict[str, str]:
    """跑同步脚本自己的 manifest，而不是在这里重写一套排除规则。

    排除项放在 `hooks/lib/mirror-rules.tsv`，同步脚本读它、门禁也读它——两份实现
    迟早会漂移，而漂移的表现是「同步说一致、门禁说没同步」，最难查的那种。
    """
    script = root / "scripts" / "pc_mirror.py"
    if not script.is_file():
        raise RuntimeError("scripts/pc_mirror.py 不见了，镜像门禁无从比对")
    proc = _subprocess.run(
        [sys.executable, str(script), "manifest", "--root", str(root)],
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise RuntimeError((proc.stderr or proc.stdout).strip()[:300])
    return _json.loads(proc.stdout)


def _sample(items: list[str]) -> str:
    head = "、".join(items[:4])
    return head + (f" 等 {len(items)} 个" if len(items) > 4 else "")


def run_mirror(root: Path, mode: str, paths: list[str]) -> int:
    report = Report("mirror")
    target = mirror_target()
    if target is None:
        print("[mirror] 跳过：没有配置 PC 镜像目标（~/.mooring/pc-mirror.tsv）")
        return 0

    state_file = Path(_os.environ.get("MOORING_MIRROR_STATE") or Path.home() / ".mooring" / "mirror-state.json")
    if not state_file.is_file():
        report.add("(镜像)", 0, "mirror-never",
                   "还没同步过：先跑 python3 scripts/pc_mirror.py sync")
        return report.finish()

    try:
        state = _json.loads(state_file.read_text(encoding="utf-8"))
        current = local_manifest(root)
    except (OSError, ValueError, RuntimeError) as err:
        report.add("(镜像)", 0, "mirror-broken", f"读不出镜像状态：{err}")
        return report.finish()

    recorded = state.get("manifest") or {}
    recorded_target = state.get("remote") or ""
    if recorded_target not in ("", "offline") and recorded_target != target:
        report.add("(镜像)", 0, "mirror-target",
                   f"镜像目标换了（状态里是 {recorded_target}，配置是 {target}）：重跑一次 sync")

    added = sorted(rel for rel in current if rel not in recorded)
    changed = sorted(rel for rel in current if rel in recorded and current[rel] != recorded[rel])
    removed = sorted(rel for rel in recorded if rel not in current)
    if added:
        report.add("(镜像)", 0, "mirror-added",
                   f"这些文件本机有、PC 上还没有：{_sample(added)}")
    if changed:
        report.add("(镜像)", 0, "mirror-changed",
                   f"这些文件本机改过、PC 上还是旧的：{_sample(changed)}")
    if removed:
        report.add("(镜像)", 0, "mirror-removed",
                   f"这些文件本机已删、PC 上还在：{_sample(removed)}")
    if report.errors:
        code = report.finish()
        print("[mirror] 下一步：python3 scripts/pc_mirror.py sync")
        return code
    return report.finish()


# ── 依赖边界 / 危险删除 / 公开面 ────────────────────────────────────────
#
# 三道都只读规则表、文件与 git 索引，不依赖其它门禁的内部状态，所以放在主文件之外。
# 判据一律来自 hooks/lib 下的 TSV：改规则不改代码，改行为才改代码。

PLATFORM_MANIFEST = "crates/mooring-core/Cargo.toml"

# 规则表跟着门禁自己走，不跟被检查的目录走：`--root` 指向别处时仍然读这一份规则。
LIB = Path(__file__).resolve().parent / "lib"

# 这几行里出现 SAFETY(...) 就认为已经写清楚「为什么可以删」。
SAFETY_WINDOW = 3
TEST_BLOCK_WINDOW = 80

# 只看这些扩展名：规则表与文档里会原样引用删除命令的字面量，扫进来只会让门禁拦自己。
CODE_SUFFIXES = (".rs", ".py", ".sh", ".mjs", ".cjs", ".js", ".ts", ".ps1")


def _rel(root: Path, path: str) -> str:
    """报错里只留仓库相对路径：绝对路径会把本机目录带进日志与提交信息。"""
    p = Path(path)
    if p.is_absolute():
        try:
            return p.resolve().relative_to(Path(root).resolve()).as_posix()
        except ValueError:
            return p.as_posix()
    return p.as_posix()


def _load_allow(path: Path) -> list[tuple[_re.Pattern, str]]:
    """两列格式：路径正则 <TAB> 理由。缺表就当成不放行任何路径。"""
    out: list[tuple[_re.Pattern, str]] = []
    if not path.is_file():
        return out
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) < 2:
            continue
        try:
            out.append((_re.compile(cols[0]), cols[1].strip()))
        except _re.error as exc:
            raise SystemExit(f"[rules] {path.name}: 正则无效 {cols[0]}\n  {exc}")
    return out


def run_deps(root: Path, mode: str, paths: list[str]) -> int:
    """核心层不得依赖平台绑定 crate。

    只看 `crates/mooring-core/Cargo.toml` 的依赖段（含 dev 与 target 段）：一次反向
    依赖就足以让核心被平台层绑死，而这类问题编译期不报错、要到换端时才发作。
    """
    report = Report("deps")
    manifest = Path(paths[0]) if paths else Path(root) / PLATFORM_MANIFEST
    if not manifest.is_file():
        print("[deps] 通过（树里没有核心层清单，无此项）")
        return 0
    deny, _ = load_rules(LIB / "deps-rules.tsv")

    section = ""
    text = manifest.read_text(encoding="utf-8", errors="replace")
    for lineno, line in enumerate(text.splitlines(), start=1):
        stripped = line.strip()
        if stripped.startswith("["):
            section = stripped
            continue
        if "dependencies" not in section or "=" not in stripped or stripped.startswith("#"):
            continue
        name = stripped.split("=", 1)[0].strip().strip('"')
        for rule_id, rx, note, _scope in deny:
            if rx.search(name):
                report.add(_rel(root, str(manifest)), lineno, rule_id, f"{name}：{note}", stripped)
    return report.finish()


def _added_lines(root: Path, path: str) -> dict[int, str] | None:
    """暂存 diff 里的新增行：行号 → 内容。拿不到 diff 就返回 None。"""
    text = _git_text(root, ["diff", "--cached", "-U0", "--", path])
    if not text.strip():
        return None
    out: dict[int, str] = {}
    lineno = 0
    for line in text.splitlines():
        if line.startswith("@@"):
            match = _re.search(r"\+(\d+)", line)
            if match:
                lineno = int(match.group(1))
            continue
        if line.startswith("+") and not line.startswith("+++"):
            out[lineno] = line[1:]
            lineno += 1
    return out


def _has_safety(lines: list[str], lineno: int) -> bool:
    start = max(0, lineno - 1 - SAFETY_WINDOW)
    window = lines[start:lineno]
    return any(_re.search(r"SAFETY\s*\(", text) for text in window)


def _in_test_block(lines: list[str], lineno: int) -> bool:
    """删自己刚建的东西多半写在测试块里；往上 80 行内见到 cfg(test) 就算。"""
    start = max(0, lineno - 1 - TEST_BLOCK_WINDOW)
    window = lines[start:lineno]
    return any("#[cfg(test)]" in text for text in window)


def _code_part(line: str) -> str:
    """去掉行尾注释：注释里提到删除函数是说明，不是真的在删。"""
    for marker in ("//", "#"):
        cut = line.find(marker)
        if cut > 0:
            line = line[:cut]
    return line


def run_danger(root: Path, mode: str, paths: list[str]) -> int:
    """递归删除必须写清楚为什么可以删。

    判据不是「有没有删」，而是「这一行有没有交代凭什么删」：命中危险调用后要求
    同一行或上方三行内有 SAFETY(...)。测试目录与测试文件整体放行，它们删的是
    自己刚建的临时目录；整棵树扫描不做，那会命中几百行夹具，最后谁都不看报告。
    """
    report = Report("danger")
    if mode != "staged" and not paths:
        print("[danger] 跳过：只看暂存新增行；整棵树扫会命中大量测试夹具")
        return 0

    deny, _ = load_rules(LIB / "danger-rules.tsv")
    allow = _load_allow(LIB / "danger-allow.tsv")

    for path in file_list(root, mode, paths):
        rel = _rel(root, path)
        if not rel.lower().endswith(CODE_SUFFIXES):
            continue
        if any(rx.search(rel) for rx, _ in allow):
            continue
        text = slurp(root, mode, path) if mode == "staged" else read_work(root, path)
        if not text:
            continue
        lines = text.splitlines()
        added = _added_lines(root, rel) if mode == "staged" else None
        if added is None:
            # 自测与手工指明文件时没有暂存 diff：按整文件看，宁严不放。
            added = {i: line for i, line in enumerate(lines, start=1)}
        for lineno, line in sorted(added.items()):
            code = _code_part(line)
            for rule_id, rx, note, _scope in deny:
                if not rx.search(code):
                    continue
                if _has_safety(lines, lineno) or _in_test_block(lines, lineno):
                    continue
                report.add(rel, lineno, rule_id, note, line)
                break
    return report.finish()


INSTALLER_SUFFIXES = (".dmg", ".exe", ".msi")
RELEASE_MANIFEST = "latest.json"


def _sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def run_release(root: Path, mode: str, paths: list[str]) -> int:
    """安装包与清单必须自洽。

    镜像管的是工作树，这一道单独盯 `release/`：清单里的 sha256、字节数与包本身对不上，
    客户端就会把下载下来的东西判成损坏；反过来，出了新包却没进清单，等于这一版没人
    收得到。两端是否一致由镜像与 cross 兜住，这里只做本机可判的那部分。
    """
    report = Report("release")
    out = Path(root) / "release"
    if not out.is_dir():
        print("[release] 跳过：还没有 release 目录")
        return 0
    installers = sorted(
        p for p in out.iterdir() if p.is_file() and p.suffix.lower() in INSTALLER_SUFFIXES
    )
    if not installers:
        print("[release] 跳过：release/ 里还没有安装包")
        return 0

    manifest_path = out / RELEASE_MANIFEST
    rel_manifest = f"release/{RELEASE_MANIFEST}"
    if not manifest_path.is_file():
        report.add(rel_manifest, 0, "rel-no-manifest",
                   "有安装包却没有清单：客户端无从校验下载", "")
        return report.finish()
    try:
        manifest = _json.loads(manifest_path.read_text(encoding="utf-8"))
        assets = manifest.get("assets")
        if not isinstance(assets, list):
            raise ValueError("assets 不是数组")
    except (ValueError, UnicodeDecodeError) as exc:
        report.add(rel_manifest, 0, "rel-manifest-broken", f"清单读不出来：{exc}", "")
        return report.finish()

    listed: set[str] = set()
    platforms: set[str] = set()
    for asset in assets:
        if not isinstance(asset, dict):
            report.add(rel_manifest, 0, "rel-asset-shape", "清单条目不是对象", str(asset))
            continue
        name = str(asset.get("url") or "")
        platforms.add(f"{asset.get('platform')}/{asset.get('arch')}")
        if not name or "/" in name or "\\" in name or ":" in name:
            report.add(rel_manifest, 0, "rel-asset-name",
                       "清单里应写纯文件名，写路径会把本机目录带出去", name)
            continue
        listed.add(name)
        target = out / name
        if not target.is_file():
            report.add(rel_manifest, 0, "rel-asset-missing", f"清单里有、release/ 里没有：{name}", "")
            continue
        size = target.stat().st_size
        if asset.get("bytes") != size:
            report.add(rel_manifest, 0, "rel-asset-bytes",
                       f"{name} 字节数不一致（清单 {asset.get('bytes')}，实际 {size}）", "")
        digest = _sha256_of(target)
        if str(asset.get("sha256") or "").lower() != digest:
            report.add(rel_manifest, 0, "rel-asset-sha", f"{name} 的 sha256 与清单不一致", "")

    for inst in installers:
        if inst.name not in listed:
            # 清单滞后不等于产物有问题：客户端只是收不到这个包。真正的危险是
            # sha256 或字节数对不上，那一条仍然是 error。
            report.warns += 1
            print(f"[warn] release/{inst.name} 在 release/ 里但清单没收录（先跑 scripts/release_manifest.py）")

    for need in ("macos/arm64", "windows/x64"):
        if need not in platforms:
            report.warns += 1
            print(f"[warn] release 缺少 {need} 产物（只发一半，另一半用户收不到更新）")

    # 签名这一段是发布链的开关：没有 latest.json.sig，客户端无从确认这份清单是谁发的。
    # 缺私钥时脚本可以选择不出签名，但门禁不能装看不见——除非显式设了放行开关。
    sig_path = out / "latest.json.sig"
    if not sig_path.is_file():
        if _os.environ.get("MOORING_ALLOW_UNSIGNED") == "1":
            report.warns += 1
            print("[warn] 清单没有签名（MOORING_ALLOW_UNSIGNED=1）：这份清单不得发布")
        else:
            report.add(rel_manifest, 0, "rel-unsigned",
                       "清单没有 latest.json.sig：先跑 scripts/generate-manifest-key.py", "")
    else:
        pub_path = _pubkey_path(root)
        if pub_path is None:
            report.add(rel_manifest, 0, "rel-no-pubkey",
                       "有签名却找不到公钥：把 hooks/lib/manifest-pubkey.pem 补回来", "")
        else:
            verdict = _signature_verifies(manifest_path, sig_path, pub_path)
            if verdict is None:
                # 这一端没有 openssl：没法验，但也不能当成验过。
                report.warns += 1
                print("[warn] release 跳过验签：这一端没有 openssl，签名未经核验")
            elif verdict is False:
                report.add(rel_manifest, 0, "rel-sig-bad",
                           "清单签名验不过：签的不是这份内容，或密钥换过", "")
    return report.finish()


def _pubkey_path(root: Path) -> Path | None:
    """公钥是公开材料，入库；私钥只在本机。

    先看仓库里那份（两端都能验，cross 才有意义），再退到本机家目录那份。
    环境变量只给自测用。
    """
    for candidate in (
        Path(_os.environ.get("MOORING_RELEASE_PUBKEY", "")),
        Path(root) / "hooks/lib/manifest-pubkey.pem",
        Path.home() / ".mooring" / "runtime-manifest-signing-key.pub.pem",
    ):
        if str(candidate) and candidate.is_file():
            return candidate
    return None


def _signature_verifies(manifest: Path, sig: Path, pub: Path) -> bool | None:
    """签名文件是 base64 的 64 字节；openssl 要原始字节，临时落盘再验。

    返回 `None` 表示这一端没有 openssl，判不了——判不了不等于通过，调用方要单独报。
    """
    if _shutil.which("openssl") is None:
        return None
    try:
        raw = _base64.b64decode(sig.read_bytes().strip())
    except (ValueError, _binascii.Error):
        return False
    with _tempfile.NamedTemporaryFile(suffix=".sig", delete=False) as handle:
        handle.write(raw)
        tmp = Path(handle.name)
    try:
        done = _subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", str(pub),
             "-rawin", "-in", str(manifest), "-sigfile", str(tmp)],
            capture_output=True,
        )
        return done.returncode == 0
    except OSError:
        return False
    finally:
        tmp.unlink(missing_ok=True)


def run_surface(root: Path, mode: str, paths: list[str]) -> int:
    """私有面不许入库，公开面不许带本机痕迹。

    `files/` 与 `spikes/` 是给自己看的，进暂存区就失败；`docs/` 是要推出去的，
    里面出现内网地址、本机路径、日期或任务编号同样失败。整棵树模式看的是已入库
    文件（`git ls-files`），所以历史上的越线也能被抓出来。
    """
    report = Report("surface")
    if paths:
        files = [p for p in paths]
    elif mode == "staged":
        files = file_list(root, "staged", [])
    else:
        try:
            listed = [p for p in _git(root, ["ls-files", "-z"]) if p]
        except FileNotFoundError:
            print("[surface] 跳过：这一端没有 git，列不出已入库文件")
            return 0
        files = listed
        if not files:
            # 另一端的镜像树没有 .git：没有索引就没有「已入库」这个概念，
            # 空列表不等于干净，必须说出来。
            print("[surface] 跳过：这棵树没有 git 索引（镜像副本），无法判断已入库内容")
            return 0

    deny, _ = load_rules(LIB / "surface-rules.tsv")
    for path in files:
        rel = _rel(root, path)
        if rel.startswith("files/") or rel.startswith("spikes/"):
            report.add(rel, 0, "surface-private", "私有面不入库：这些目录永不推送", rel)
            continue
        if not rel.startswith("docs/"):
            continue
        text = slurp(root, mode, rel) if mode == "staged" else read_work(root, rel)
        for lineno, line in enumerate(text.splitlines(), start=1):
            for rule_id, rx, note, _scope in deny:
                if rx.search(line):
                    report.add(rel, lineno, rule_id, note, line.strip())
    return report.finish()


# 主文件只留一个转发入口：逐个写封装会把 mooring_gate.py 顶出规模上限。
# 存函数名而不是函数对象：本文件的追加顺序不该影响注册表能否加载。
GATE_RUNNERS = {
    "deps": "run_deps",
    "danger": "run_danger",
    "surface": "run_surface",
    "release": "run_release",
    "ui-tokens": "run_ui_tokens",
    "dev": "run_dev",
}


def run_gate(name: str, root: Path, mode: str, paths: list[str]) -> int:
    runner = globals().get(GATE_RUNNERS.get(name, ""))
    if runner is None:
        print(f"[gate] 没有这道门禁：{name}", file=sys.stderr)
        return 2
    return runner(root, mode, paths)


def run_ui_tokens(root: Path, mode: str, paths: list[str]) -> int:
    """色值只能来自 token 文件，样式里不许出现裸色。

    一旦允许随手写十六进制，主题就分裂成两套：改 token 的地方不生效，
    真正生效的是散落在组件里的那些字面量，最后没人知道界面到底用哪个色。
    """
    tokens, scan, deny = load_ui_rules(Path(root))
    if not scan or not deny:
        print("[ui-tokens] 规则表缺失，无法判定（不要当成通过）", file=sys.stderr)
        return 2

    report = Report("ui-tokens")
    files = paths if paths else walk_files(Path(root))
    checked = 0
    for path in files:
        if not any(rx.search(path) for rx in scan):
            continue
        if any(rx.search(path) for rx in tokens):
            continue
        checked += 1
        text = read_work(Path(root), path)
        for idx, line in enumerate(text.splitlines(), start=1):
            for rule_id, rx, note in deny:
                if rx.search(line):
                    report.add(path, idx, rule_id, note, line)
    if not checked:
        print("[ui-tokens] 跳过：没有需要检查的样式文件")
    return report.finish()
