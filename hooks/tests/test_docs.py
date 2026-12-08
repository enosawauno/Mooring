"""文档与规则索引类门禁的用例：rule-index / handoff。

两者都读 Markdown 结构与命名，不建 git 仓库。夹具用 _support.put 落盘。
"""

from __future__ import annotations

from pathlib import Path

from _support import expect_code, expect_hit, mg, put


def _rule_index_fixture(base: Path, docs: dict, agents: str = "见 files/internal/a.md\n") -> Path:
    put(base, "hooks/lib/rule-index-rules.tsv",
        "\n".join([
            "DOC\tfiles/internal/a.md\t核心一",
            "DOC\tfiles/internal/b.md\t核心二",
            "SCAN\tAGENTS.md\t只查引用",
            "EXAMPLE\t/(?:\\d{8}-)?(?:foo|example)[\\w-]*\\.md$",
            "PENDING\tfiles/internal/pending.md\t尚未创建",
        ]) + "\n")
    for name, body in docs.items():
        put(base, f"files/internal/{name}", body)
    put(base, "AGENTS.md", agents)
    return base


def run_rule_index(work: Path) -> None:
    print("\n== rule-index")

    clean = _rule_index_fixture(work / "ri-clean", {
        "a.md": "## 1. 总则\n\n### 1.1 细则\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("编号不重复且引用存在时通过", 0, mg.gate_rule_index, clean, "all", [])

    dup = _rule_index_fixture(work / "ri-dup", {
        "a.md": "## 1. 总则\n\n### 1.1 细则\n",
        "b.md": "## 2. 记录\n\n### 1.1 又定义一次\n",
    })
    out = expect_code("同一章节号在另一份文档重复即失败", 1, mg.gate_rule_index, dup, "all", [])
    expect_hit("重复章节报出首次定义位置", r"ri-section-dup", out)

    adr = _rule_index_fixture(work / "ri-adr", {
        "a.md": "## ADR-001 甲\n",
        "b.md": "## ADR-001 乙\n",
    })
    out = expect_code("决策编号重复即失败", 1, mg.gate_rule_index, adr, "all", [])
    expect_hit("重复决策编号被点名", r"ri-adr-dup", out)

    missing = _rule_index_fixture(work / "ri-missing", {
        "a.md": "## 1. 总则\n\n见 `files/internal/nope.md`\n",
        "b.md": "## 2. 记录\n",
    })
    out = expect_code("引用不存在的路径即失败", 1, mg.gate_rule_index, missing, "all", [])
    expect_hit("缺失引用被点名", r"ri-ref-missing", out)

    example = _rule_index_fixture(work / "ri-example", {
        "a.md": "## 1. 总则\n\n命名示例 `docs/20261208-foo.md`\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("示例路径不当作引用", 0, mg.gate_rule_index, example, "all", [])

    pending = _rule_index_fixture(work / "ri-pending", {
        "a.md": "## 1. 总则\n\n待写 `files/internal/pending.md`\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("登记过待建的路径缺失只提醒", 0, mg.gate_rule_index, pending, "all", [])
    put(pending, "files/internal/pending.md", "## 3. 写完了\n")
    out = expect_code("待建路径建好后必须清掉登记", 1, mg.gate_rule_index, pending, "all", [])
    expect_hit("登记残留被点名", r"ri-pending-stale", out)

    moved = _rule_index_fixture(work / "ri-moved", {
        "a.md": "## 1. 总则\n\n### 1.1 细则\n",
        "b.md": "## 2. 记录\n\n### 1.1 已迁出，见 a.md\n",
    })
    expect_code("已迁出的指针标题不算重复定义", 0, mg.gate_rule_index, moved, "all", [])

    # 乱序：3.3 之后出现 3.1。编号唯一、引用也在，只有顺序错，必须由顺序检查抓住
    disorder = _rule_index_fixture(work / "ri-order", {
        "a.md": "## 1. 总则\n\n### 1.1 甲\n\n### 1.3 丙\n\n### 1.2 乙\n",
        "b.md": "## 2. 记录\n",
    })
    out = expect_code("章节编号乱序即失败", 1, mg.gate_rule_index, disorder, "all", [])
    expect_hit("失败原因指向顺序", r"ri-section-order", out)

    # 子节不算乱序：3.20 之后写 3.20.1 是正常结构，不能报
    nested = _rule_index_fixture(work / "ri-nested", {
        "a.md": "## 1. 总则\n\n### 1.20 甲\n\n#### 1.20.1 甲的子节\n\n### 1.21 乙\n",
        "b.md": "## 2. 记录\n",
    })
    expect_code("子节编号不算乱序", 0, mg.gate_rule_index, nested, "all", [])

    no_cfg = work / "ri-nocfg"
    put(no_cfg, "files/internal/a.md", "## 1. 总则\n")
    expect_code("缺少索引配置时拒绝判定", 2, mg.gate_rule_index, no_cfg, "all", [])

    # 公开面克隆：整个 files/ 都不在，私有面配置项只能跳过。若在这里失败，
    # 任何人 clone 公开仓库跑一遍门禁，第一眼看到的就是红的。
    pub = work / "ri-public"
    put(pub, "hooks/lib/rule-index-rules.tsv",
        "DOC\tfiles/internal/a.md\t私有核心\nSCAN\tAGENTS.md\t私有常驻规则\n")
    out = expect_code("公开面克隆缺私有文档时跳过", 0, mg.gate_rule_index, pub, "all", [])
    expect_hit("跳过要说明跳过了什么", r"跳过 2 处私有面文档", out)

    # 反过来：私有面已经检出，再说「文档不存在」就是真漂移，不能跟着放过。
    drift = work / "ri-drift"
    put(drift, "hooks/lib/rule-index-rules.tsv", "DOC\tfiles/internal/a.md\t私有核心\n")
    put(drift, "files/internal/keep.md", "## 1. 占位，证明私有面已检出\n")
    out = expect_code("私有面已检出但文档缺失即失败", 1, mg.gate_rule_index, drift, "all", [])
    expect_hit("缺失被点名", r"ri-doc-missing", out)


def _handoff_dir() -> str:
    return "files/handoff"


def run_handoff(work: Path) -> None:
    print("\n== handoff")

    no_dir = work / "ho-none"
    no_dir.mkdir(parents=True, exist_ok=True)
    expect_code("没有交接目录时跳过而不是失败", 0, mg.gate_handoff, no_dir, "all", [])

    empty = work / "ho-empty"
    (empty / _handoff_dir()).mkdir(parents=True, exist_ok=True)
    expect_code("目录为空时跳过", 0, mg.gate_handoff, empty, "all", [])

    full = work / "ho-full"
    put(full, f"{_handoff_dir()}/20261208-handoff-示范.md",
        "## 一、必须先读\n\n见 AGENTS.md\n\n"
        "## 二、当前实时情况\n\nHEAD abc\n\n"
        "## 三、已经做了什么\n\n1. 无\n\n"
        "## 四、下一步按顺序\n\n1. 无\n\n"
        "## 五、验证边界\n\n未测\n\n"
        "## 六、禁止事项\n\n不得 push\n")
    expect_code("六节齐全时通过", 0, mg.gate_handoff, full, "all", [])

    missing = work / "ho-missing"
    put(missing, f"{_handoff_dir()}/20261208-handoff-缺节.md",
        "## 一、必须先读\n\n见 AGENTS.md\n\n"
        "## 二、当前实时情况\n\nHEAD abc\n\n"
        "## 三、已经做了什么\n\n1. 无\n\n"
        "## 四、下一步按顺序\n\n1. 无\n\n"
        "## 六、禁止事项\n\n不得 push\n")
    out = expect_code("缺一节即失败", 1, mg.gate_handoff, missing, "all", [])
    expect_hit("失败点名缺的是验证边界", r"验证边界", out)

    # 模板本身不能被当成交接检查，否则它自己会"通过"检查而掩盖真实文档的问题
    only_template = work / "ho-template"
    put(only_template, f"{_handoff_dir()}/HANDOFF-TEMPLATE.md", "## 一、必须先读\n")
    expect_code("只有模板时视为没有交接", 0, mg.gate_handoff, only_template, "all", [])

    bad_name = work / "ho-name"
    put(bad_name, f"{_handoff_dir()}/交接-坏名字.md",
        "## 一、必须先读\n\n## 二、当前实时情况\n\n## 三、已经做了什么\n\n"
        "## 四、下一步按顺序\n\n## 五、验证边界\n\n## 六、禁止事项\n")
    out = expect_code("文件名不含日期前缀即失败", 1, mg.gate_handoff, bad_name, "all", [])
    expect_hit("失败原因指向命名", r"ho-name", out)
