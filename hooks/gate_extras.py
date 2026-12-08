"""从 mooring_gate 拆出来的门禁：下线残留与交接文档。

为什么单独一个文件：主文件已经顶过三次规模上限。拆的依据不是「类别好看」，
而是「实现不依赖其它门禁的内部状态」——这两道都只读文件、不需要 diff、
不需要调用图，搬出来零风险（ADR 里的拆分约束见 size-allow.tsv）。

基础设施（Report / read_work）仍然从主文件导入。调用方向是单向的：
主文件在分发处延迟导入本模块，本模块在顶层导入主文件——运行时主文件已加载完成。
"""

import sys
from pathlib import Path

from mooring_gate import Report, read_work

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
