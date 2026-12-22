use std::path::Path;

#[test]
fn sync_progress_card_puts_the_speed_curve_above_the_progress_bar() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let card = js
        .split("class=\"sync-progress-card\"")
        .nth(1)
        .expect("应当有同步进度卡")
        .split("<div class=\"sync-stats\"")
        .next()
        .expect("进度卡应当完整");
    let curve_at = card.find("${syncSpeedBlockHTML(p)}").expect("进度卡里要有速度曲线块");
    let bar_at = card.find("class=\"sync-bar\"").expect("进度条仍在");
    assert!(curve_at < bar_at, "速度曲线放在进度条上方，进度条沉底：{card}");
    for helper in [
        "function syncSpeedCurveModel(",
        "function syncSmoothSeries(",
        "function syncMonotoneTangents(",
        "function syncSpeedHover(",
    ] {
        assert!(js.contains(helper), "缺速度曲线实现 {helper}");
    }
    let head = card
        .split("class=\"sync-progress-head\"")
        .nth(1)
        .expect("进度卡要有标题行")
        .split("</div>")
        .next()
        .expect("标题行应当完整");
    assert!(
        head.contains("${syncSpeedReadoutHTML(p)}") && head.contains("sync-progress-count"),
        "读数搬到标题行左侧、计数百分比靠右，都不再压进曲线区：{head}"
    );
    assert!(
        head.find("${syncSpeedReadoutHTML(p)}") < head.find("sync-progress-count"),
        "读数在左、计数百分比在右：{head}"
    );
    assert!(
        !card.contains("fmtSyncAt(p.at_ms)"),
        "进度卡右上角的日期已删除：{card}"
    );
    let readout = js
        .split("function syncSpeedReadoutHTML(p)")
        .nth(1)
        .expect("应当有速度读数渲染函数")
        .split("\nfunction ")
        .next()
        .expect("读数函数应当完整");
    assert!(
        readout.contains("p.elapsed_ms > 0") && readout.contains("p.bytes"),
        "完成态读数用平均速度（bytes / elapsed_ms）：{readout}"
    );
    assert!(
        !js.contains("sync-speed-peak") && !css.contains("sync-speed-peak"),
        "曲线上不画峰值黑点"
    );
    let block = js
        .split("function syncSpeedBlockHTML(p)")
        .nth(1)
        .expect("应当有速度曲线块渲染函数")
        .split("\nfunction ")
        .next()
        .expect("速度曲线块函数应当完整");
    assert!(
        block.contains("p.state === \"dry_run\"") && block.contains("return \"\""),
        "预演不记也不画速度曲线：{block}"
    );
    assert!(
        js.contains("const SYNC_SPEED_PLOT_WIDTH = 100;"),
        "曲线铺满内容宽，右端与右对齐文字同一条竖线"
    );
    assert!(
        block.contains("mask=\"url(#syncSpeedMask)\"")
            && block.contains("offset=\"12%\"")
            && block.contains("offset=\"88%\""),
        "曲线与色块左右两端都按数据范围羽化，不留硬切边：{block}"
    );
    assert!(
        js.contains("const bottom = 56;"),
        "曲线基线抬到 56，色块底部 6px 留给进度条盖住"
    );
    let model = js
        .split("function syncSpeedCurveModel(samples, progress)")
        .nth(1)
        .expect("应当有曲线取点函数")
        .split("\nfunction ")
        .next()
        .expect("取点函数应当完整");
    assert!(
        model.contains("Math.min(plotWidth, (count - 1) * plotWidth / (SYNC_SPEED_SLOTS - 1))")
            && model.contains("ratio * plotWidth")
            && model.contains("const stepX = count > 1 ? endX / (count - 1) : 0;"),
        "曲线右端落在进度条当前填充位置，采样等分这段宽度；没有总量时退回固定 60 槽：{model}"
    );
    assert!(
        block.contains("syncSpeedCurveModel(samples, progress)")
            && block.contains("data-progress=")
            && js.contains("syncSpeedCurveModel(raw, progress)")
            && js.contains("const dist = Math.abs(item.x - xView);"),
        "悬停取点必须按同一完成比例定位，不能仍按固定槽位换算出画面外的点"
    );
    let chart = css
        .split(".sync-speed-chart {")
        .nth(1)
        .expect("应当有速度曲线容器样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(chart.contains("height: 64px"), "曲线区高度 64px：{chart}");
    assert!(
        chart.contains("margin: 0 0 -6px"),
        "曲线区底边让出 6px 给进度条压住色块：{chart}"
    );
    let bar = css
        .split(".sync-bar {")
        .nth(1)
        .expect("应当有进度条样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        bar.contains("z-index: 1"),
        "进度条要压在曲线色块底部之上：{bar}"
    );
    let readout_css = css
        .split(".sync-speed-readout {")
        .nth(1)
        .expect("应当有读数样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        !readout_css.contains("position: absolute") && !readout_css.contains("linear-gradient"),
        "读数不再叠在曲线上，也不需要同底色渐隐垫底：{readout_css}"
    );
    assert!(
        css.contains(".sync-speed-value") && css.contains("font-size: 22px"),
        "速度读数用 22px 数值档：只有曲线配一个数字"
    );
    assert!(
        css.contains("vector-effect: non-scaling-stroke"),
        "曲线描边不随横向拉伸变形"
    );
}

#[test]
fn sync_scope_tree_is_a_collapsed_floating_layer_with_tri_state_folders() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let step_two = js
        .split("const stepTwo = `")
        .nth(1)
        .expect("应当有第二步模板")
        .split("const stepThree = `")
        .next()
        .expect("第二步模板应当完整");
    assert!(
        step_two.contains("data-act=\"sync-tree-open\"") && step_two.contains("data-sync-tree-summary"),
        "同步范围默认只显示一个收起的选择条，点击才展开目录树：{step_two}"
    );
    assert!(
        step_two.contains("勾选的文件夹会同步，未勾选的不会同步"),
        "第二步用一句人话说明勾选与排除的关系：{step_two}"
    );
    for gone in ["源目录勾选树", "加载源目录", "sync-tree-cols", "sync-tree-load", "sync-browse-enter"] {
        assert!(!js.contains(gone), "旧的两栏勾选树界面与文案应全部移除：{gone}");
    }
    for helper in [
        "function syncTreeState(",
        "function syncTreeBlocked(",
        "function syncTreeToggle(",
        "function syncTreeSummary(",
        "function syncTreeOpenPopover(",
        "function syncTreePositionPopover(",
    ] {
        assert!(js.contains(helper), "缺目录树实现 {helper}");
    }
    assert!(
        js.contains("document.body.appendChild(syncTreePopover)"),
        "目录树浮层挂在 body 下，不参与弹窗布局，展开不会挤压或抖动窗口"
    );
    assert!(
        js.contains("if (syncTreePopover) {") && js.contains("syncTreeClosePopover();"),
        "再次点击选择条可收起浮层，默认收起"
    );
    let pop = css
        .split(".sync-tree-popover {")
        .nth(1)
        .expect("应当有目录树浮层样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        pop.contains("position: fixed") && pop.contains("z-index:"),
        "目录树浮层固定定位且盖在弹窗之上，可超出弹窗范围：{pop}"
    );
    let trigger = css
        .split(".sync-scope-trigger {")
        .nth(1)
        .expect("应当有选择条样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        trigger.contains("height: 32px"),
        "收起时选择条与其它输入框同宽同高：{trigger}"
    );
    let check = css
        .split(".sync-tree-check {")
        .nth(1)
        .expect("应当有树勾选框样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(check.contains("width: 16px") && check.contains("height: 16px"), "勾选框尺寸：{check}");
    assert!(
        css.contains(".sync-tree-check[data-state=\"mixed\"]"),
        "半选（横杠）状态与全选同样有明确样式"
    );
    assert!(
        css.contains(".sync-form-panel {") && css.contains("height: min(470px"),
        "弹窗尺寸保持不变，展开浮层不改变窗口高度"
    );
}

#[test]
fn sync_preview_conflict_policy_uses_fixed_cards_and_floating_picker() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    assert!(
        js.contains("冲突文件处理方式")
            && js.contains("比较后覆盖")
            && js.contains("不覆盖同名文件")
            && js.contains("截止时间前视为相同")
            && js.contains("暂不执行"),
        "冲突文件处理浮层要有标题与四个处理选项"
    );
    assert!(
        js.contains("data-sync-policy-cutoff") && js.contains("type=\"datetime-local\""),
        "截止时间选项要带日期时间输入框"
    );
    for label in ["新增", "覆盖", "相同跳过", "目标独有", "将传输文件", "将传输字节", "按规则排除"] {
        assert!(js.contains(&format!("<span>{label}</span>")), "预览卡片缺少文案：{label}");
    }
    let stats = css
        .split(".sync-preview-stats {")
        .nth(1)
        .expect("应当有统计卡片网格样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        stats.contains("grid-auto-rows: 66px"),
        "卡片行高固定，内容不能把卡片撑大：{stats}"
    );
    let policy_stats = js
        .split("function syncDiffPolicyStats")
        .nth(1)
        .expect("应当有按策略重算卡片数字的函数")
        .split("/* 数字目标值")
        .next()
        .expect("函数应当完整");
    assert!(
        policy_stats.contains("preview.policy === \"ignore\"")
            && policy_stats.contains("preview.policy === \"cutoff\"")
            && policy_stats.contains("cut > 0"),
        "切换策略要即时本地重算覆盖/跳过/将传输字节，非法截止时间不能当成有效时间计算"
    );
    let card = css
        .split(".sync-preview-stats > div {")
        .nth(1)
        .expect("应当有卡片样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        card.contains("height: 66px") && card.contains("overflow: hidden"),
        "卡片高度固定并裁切溢出内容：{card}"
    );
    assert!(
        js.contains("policySaved") && js.contains("disabled aria-disabled=\"true\""),
        "已保存的策略再次预览时只读回显，不能隐藏也不能重新打开选择"
    );
    assert!(
        js.contains("function syncCutoffValid") && js.contains("ms > 0"),
        "截止时间必须校验大于 0，避免负数传到后端只报参数错误"
    );
    let confirm = js
        .split("if (action === \"sync-preview-confirm\")")
        .nth(1)
        .expect("应当有预览确认动作")
        .split("if (action === \"sync-confirm\")")
        .next()
        .expect("动作块应当完整");
    assert!(
        confirm.contains("syncCutoffValid(preview.cutoff)")
            && confirm.contains("bridge.syncConfirm(taskId, chosen, cutoffMs)"),
        "确认前要拦住非法截止时间，并把所选策略与截止时间原样回传"
    );
    assert!(
        js.contains("report.preview_diff_error") && js.contains("diffNote"),
        "两侧对比失败时要在预览里显示告警，不能静默放行"
    );
    let popover = css
        .split(".sync-policy-popover {")
        .nth(1)
        .expect("应当有冲突策略浮层样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        popover.contains("position: fixed") && popover.contains("z-index:"),
        "策略选择是贴着触发器展开、逃出滚动区裁剪的下拉窗口：{popover}"
    );
    let sub = css
        .split(".sync-policy-popover-sub {")
        .nth(1)
        .expect("应当有浮层副标题样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        sub.contains("white-space: nowrap") && !sub.contains("text-overflow") && !sub.contains("overflow: hidden"),
        "副标题要一行完整显示，不能折行也不能省略号截断：{sub}"
    );
    let trigger = css
        .split(".sync-policy-trigger {")
        .nth(1)
        .expect("应当有触发器样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        trigger.contains("width: 340px"),
        "触发器与下拉窗同宽：{trigger}"
    );
    assert!(
        js.contains("<span>冲突文件处理方式</span>")
            && js.contains("仅首次执行前询问，选定后按此方式同步，不再重复询问")
            && !js.contains("sync-policy-popover-foot")
            && !js.contains("<em>仅首次执行前询问</em>"),
        "两句话合并成副标题放在主标题下，浮层里不再单独出现右上角提示与底部说明"
    );
    assert!(
        js.contains("const width = Math.min(rect.width") && js.contains("syncPositionPolicyPopover()"),
        "浮层宽度取自触发器并贴着它向下展开"
    );
    assert!(
        css.contains(".sync-policy-trigger:disabled"),
        "只读回显时按钮要呈现禁用态"
    );
    let policy_row = css
        .split(".sync-policy-row {")
        .nth(1)
        .expect("应当有同名文件处理设置条样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        policy_row.contains("background: var(--surface-raised)")
            && policy_row.contains("min-height: 40px"),
        "同名文件处理要收成一条设置栏，标签与触发器不能悬在两端：{policy_row}"
    );
    assert!(
        policy_row.contains("justify-content: flex-start"),
        "设置栏的当前值与下拉按钮紧跟标签，不能推到最右：{policy_row}"
    );
    let overlay_body = js
        .split("const body = error")
        .nth(1)
        .expect("应当有预览正文模板")
        .split("syncKickPreviewAnim();")
        .next()
        .expect("正文模板应当完整");
    assert!(
        !overlay_body.contains("${footNote}"),
        "按规则排除与将传输统计不能挤在策略行下面，应当和按钮同排在底栏"
    );
    assert!(
        js.contains("<div class=\"add-foot\">\n        ${footNote}\n        <button class=\"btn\" data-act=\"sync-preview-cancel\">"),
        "统计行要放在底栏左侧，按钮靠右"
    );
    assert!(
        js.contains("个与源同名 · 按规则排除 <b data-sync-preview-stat=\"excluded\">")
            && !js.contains("<div class=\"sync-preview-foot\">按规则排除"),
        "按规则排除与将传输要并进目标已有文件的警示条，底栏不再单列一行"
    );
    assert!(
        js.contains("esc(syncPreviewTrim(stats.excluded))")
            && js.contains("node.closest(\".sync-preview-warn\") ? syncPreviewTrim(shown[key]) : shown[key]"),
        "警示条里的数字跟在句子里，不能沿用卡片的补位字符，否则标签两侧会撑出空白"
    );
}

#[test]
fn sync_detail_has_a_log_entry_toggle_and_no_flat_transfer_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let app = std::fs::read_to_string(root.join("ui/app.js")).expect("应当读到 app.js");
    let css = std::fs::read_to_string(root.join("ui/events.css")).expect("应当读到 events.css");

    let detail = js
        .split("function syncDetailHTML")
        .nth(1)
        .expect("应当有同步详情视图")
        .split("function syncView")
        .next()
        .expect("详情视图应当完整");
    assert!(
        detail.contains("data-act=\"sync-detail-log\""),
        "同步详情标题栏右上角要有传输日志入口"
    );
    assert!(
        !detail.contains("同步失败文件"),
        "文件级失败明细不再平铺在详情页，改由传输日志统一展示"
    );

    assert!(
        app.contains("action === \"sync-detail-log\"") && app.contains("action === \"sync-detail-back\""),
        "点日志入口切换整卡、点返回回到概览"
    );
    let back = app
        .split("action === \"sync-detail-back\"")
        .nth(1)
        .expect("应当有返回概览处理")
        .split("if (action.startsWith")
        .next()
        .expect("返回处理应当完整");
    assert!(
        back.contains("state.freshSyncView = true"),
        "从传输日志返回时跳过详情滚动恢复，不能把历史记录表直接滚到底：{back}"
    );
    let patch = app
        .split("function patchContent(el) {")
        .nth(1)
        .expect("应当有内容区局部重绘")
        .split("\nfunction render()")
        .next()
        .expect("重绘函数应当完整");
    assert!(
        patch.contains("node.scrollHeight > node.clientHeight + 2")
            && patch.contains("canScroll && node.scrollTop")
            && patch.contains("sel === \".event-log\" && !canScroll"),
        "普通容器没撑出滚动条不算贴底；日志区未撑出时正停在最新处，撑满后要继续跟随到底"
    );
    let open = app
        .split("action === \"sync-detail-log\"")
        .nth(1)
        .expect("应当有日志入口处理")
        .split("action === \"sync-detail-back\"")
        .next()
        .expect("日志入口处理应当完整");
    assert!(
        open.contains("syncScrollLogToLatest") && app.contains("function syncScrollLogToLatest"),
        "运行中点开传输日志要先落到最新一条，用户往上翻后不回拉：{open}"
    );

    assert!(
        css.contains(".detail-log-entry {") && css.contains(".detail-log-back {"),
        "复用共享详情那套日志入口与返回按钮的样式"
    );
}

#[test]
fn sync_detail_log_view_lists_success_and_failure_in_file_order() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");

    let view = js
        .split("function syncDetailLogHTML")
        .nth(1)
        .expect("应当有同步传输日志视图")
        .split("function syncView")
        .next()
        .expect("日志视图应当完整");
    assert!(view.contains("detail-log"), "日志视图复用详情卡样式");
    assert!(view.contains("data-act=\"sync-detail-back\""), "日志视图顶部要有返回按钮");
    assert!(view.contains("logs"), "日志视图从 detail.logs 取文件级明细");
    assert!(
        view.contains("k-${esc(e.kind)}") && view.contains("event-line"),
        "每行按 kind 着色，成功与失败同一套逐行样式"
    );
    assert!(
        view.contains("e.path") && view.contains("e.reason"),
        "每行显示文件路径与结果原文"
    );
    assert!(
        view.contains("logClock(e.at_ms)"),
        "时间戳复用时区与共享详情日志一致的时分秒格式"
    );
    assert!(
        view.contains("log_total"),
        "明细被截断时用总数说明只展示了最近多少条"
    );

    let sync_view = js
        .split("function syncView")
        .nth(1)
        .expect("应当有同步页视图")
        .split("function syncFormHTML")
        .next()
        .unwrap_or("");
    assert!(
        sync_view.contains("syncDetailLogHTML") && sync_view.contains("detailLogId"),
        "点入口后整卡切换成日志视图，返回时回到概览"
    );

    let refresh = js
        .split("async function refreshSyncSnapshot")
        .nth(1)
        .expect("应当有同步快照刷新")
        .split("async function loadSyncDetail")
        .next()
        .expect("刷新函数应当完整");
    assert!(
        refresh.contains("state.detailLogId === sync.selected") && refresh.contains("await loadSyncDetail(sync.selected)"),
        "传输日志打开时每次轮询都重读明细，运行中的新文件事件才会持续出现"
    );
}
