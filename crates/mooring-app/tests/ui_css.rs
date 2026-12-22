use std::path::Path;

#[test]
fn share_empty_state_has_no_icon_and_short_text() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/views.js");
    let js = std::fs::read_to_string(&path).expect("应当读到 views.js");
    let block = js
        .split("function emptyBlock(model) {")
        .nth(1)
        .expect("应当有共享挂载空状态")
        .split("function panelHTML(model)")
        .next()
        .expect("空状态函数应当完整");
    assert!(
        !block.contains("empty-mark"),
        "共享挂载空状态不画图标，和同步任务空状态一致：{block}"
    );
    assert!(
        !block.contains("默认每 60 秒探测一次"),
        "共享挂载空状态不再铺陈探测间隔与重连机制，说明精简为一句话：{block}"
    );
    assert!(
        js.split("function emptyBlock(model) {")
            .nth(1)
            .expect("应当有共享挂载空状态")
            .split("function panelHTML(model)")
            .next()
            .expect("空状态函数应当完整")
            .contains("data-act=\"add-shared\""),
        "「添加共享」按钮保留"
    );
    assert!(
        !js.contains("<div class=\"empty-mark\">${ICONS.doctor}</div>"),
        "诊断页空状态图标也删掉，与共享挂载空状态统一"
    );
}

#[test]
fn every_tab_has_a_page_head_with_a_punctuation_free_subtitle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let sync = std::fs::read_to_string(root.join("ui/sync-ui.js")).unwrap();
    let css = std::fs::read_to_string(root.join("ui/window.css")).unwrap();

    let subtitle = |h1: &str, src: &str| -> String {
        let after = src
            .split(&format!("<h1>{h1}</h1>"))
            .nth(1)
            .unwrap_or_else(|| panic!("缺少 {h1} 的标题"));
        let inner = after.split("<p>").nth(1).expect("标题后应有副标题");
        inner.split("</p>").next().expect("副标题应当闭合").to_string()
    };

    for (h1, expected, src) in [
        ("共享挂载", "管理 SMB 共享的连接", views.as_str()),
        ("同步", "本地目录与远端存储之间同步文件", sync.as_str()),
        ("设置", "调整启动、安全与窗口偏好", views.as_str()),
        ("关于", "版本、文件位置与许可", views.as_str()),
    ] {
        let actual = subtitle(h1, src);
        assert_eq!(actual, expected, "{h1} 副标题不符");
        assert!(
            !actual.ends_with(['。', '.', '！', '，']),
            "{h1} 副标题句末不要标点：{actual}"
        );
    }

    let shares = views
        .split("function sharesView(model) {")
        .nth(1)
        .expect("应当有共享挂载视图")
        .split("/* 四步自检流程带")
        .next()
        .expect("共享挂载视图应当完整");
    assert_eq!(
        shares.matches("page-head").count(),
        2,
        "共享挂载空状态与有数据状态都要有页头"
    );
    let sync_view = sync
        .split("function syncView(model) {")
        .nth(1)
        .expect("应当有同步视图")
        .split("function syncTreeKey")
        .next()
        .expect("同步视图应当完整");
    assert_eq!(
        sync_view.matches("page-head").count(),
        2,
        "同步空状态与有数据状态都要有页头"
    );
    assert!(
        !views.contains("异常状态排查") && !views.contains("连不上时先分清停在哪一步"),
        "诊断页删除后副标题不应残留"
    );
    assert!(
        !views.contains("开机自启与启动密码"),
        "设置副标题不再按平台分两句"
    );
    assert!(
        css.contains("grid-template-rows: auto minmax(0, 1fr)")
            && css.contains(".page.split > .page-head")
            && css.contains("grid-column: 1 / -1"),
        "分栏页页头要跨两列占第一行，不能挤掉列表与详情两列"
    );
}

#[test]
fn share_empty_state_has_no_config_button() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let block = js
        .split("function emptyBlock(model) {")
        .nth(1)
        .expect("应当有共享挂载空状态")
        .split("function panelHTML(model)")
        .next()
        .expect("空状态函数应当完整");
    assert!(
        !block.contains("data-act=\"config\""),
        "空状态只留「添加共享」，不引导用户手改配置目录：{block}"
    );
    assert!(
        block.contains("data-act=\"add-shared\""),
        "「添加共享」按钮保留"
    );
    assert!(
        js.contains("data-act=\"config\""),
        "设置页/关于页的「打开目录」入口不受影响"
    );
}

#[test]
fn titlebar_add_button_only_on_shares_and_sync_tabs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();

    let header = views
        .split("const addLabel = current === \"sync\"")
        .nth(1)
        .expect("标题栏应有添加按钮标签逻辑")
        .split("</header>")
        .next()
        .expect("标题栏模板应当完整");
    assert!(
        header.contains("current === \"shares\" || current === \"sync\"") && header.contains("addHidden"),
        "添加按钮在诊断/设置/关于带 hidden，切 tab 时由 patchSideNav 就地切换：{header}"
    );
    assert!(
        app.contains("pill.hidden = state.view !== \"shares\" && state.view !== \"sync\""),
        "切 tab 时按视图就地显示或隐藏按钮，切到诊断/设置/关于就藏起来"
    );
    let css = std::fs::read_to_string(root.join("ui/window.css")).unwrap();
    assert!(
        css.contains(".add-pill[hidden]") && css.contains("display: none"),
        "hidden 属性要压过 .add-pill 的 inline-flex，否则按钮藏不掉"
    );
    assert!(
        app.contains("state.view === \"sync\""),
        "同步 tab 下按钮走新建同步任务，不再打开添加共享"
    );
}

#[test]
fn doctor_tab_is_gone_but_shared_detail_steps_remain() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();
    let bridge = std::fs::read_to_string(root.join("ui/bridge.js")).unwrap();

    // 侧栏没有「连接诊断」入口，路由表也不再指向独立诊断页。
    let nav = views
        .split("const nav = [")
        .nth(1)
        .expect("应有侧栏导航")
        .split("];")
        .next()
        .expect("导航数组应当完整");
    assert!(
        !nav.contains("\"doctor\"") && !nav.contains("连接诊断"),
        "侧栏须删掉连接诊断 tab：{nav}"
    );
    assert_eq!(
        nav.matches("[\"").count(),
        4,
        "侧栏只留共享挂载、同步任务、设置、关于四项：{nav}"
    );
    let routes = views
        .split("const render = {")
        .nth(1)
        .expect("应有内容区路由表")
        .split("}[view]")
        .next()
        .expect("路由表应当完整");
    assert!(
        !routes.contains("doctor: doctorView"),
        "内容区路由须删掉诊断页：{routes}"
    );
    assert!(
        !views.contains("function doctorView(model)"),
        "独立诊断页视图须整段删除"
    );
    assert!(
        !app.contains("state.view === \"doctor\""),
        "交互层不再有诊断页分支"
    );
    assert!(
        !app.contains("doctorTargetPopover") && !app.contains("doctor-target-pick"),
        "诊断页的挂载切换浮层须一并删除"
    );

    // 共享详情里的四步自检仍靠这条链路，不能跟着 tab 一起删。
    assert!(views.contains("function stepsHTML(d)"), "四步自检共用函数须保留");
    assert!(app.contains("ensureDoctor(id)"), "共享详情的诊断预取须保留");
    assert!(bridge.contains("async diagnose(id)"), "诊断桥接须保留");
}

#[test]
fn shared_steps_band_keeps_its_compact_style() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let css = std::fs::read_to_string(root.join("ui/window.css")).unwrap();

    // 四步流程抽成共用函数，供共享详情概览复用。
    let steps_fn = views
        .split("function stepsHTML(d) {")
        .nth(1)
        .expect("应有共用的四步流程函数")
        .split("\n}")
        .next()
        .expect("四步函数应当完整");
    assert!(
        steps_fn.contains("step-s") && steps_fn.contains("stepState"),
        "四步节点用 result 映射状态词，抽成共用函数：{steps_fn}"
    );

    let step_i = css
        .split(".step-i {")
        .nth(1)
        .expect("应有步骤图标样式")
        .split("}")
        .next()
        .expect("步骤图标样式应当完整");
    assert!(
        step_i.contains("width: 44px") && step_i.contains("font-size: 18px"),
        "步骤图标保持 44px / 18px：{step_i}"
    );
    assert!(
        !step_i.contains("box-shadow"),
        "步骤图标不加圆环描边：{step_i}"
    );
    assert!(
        !css.contains(".step-i,\n"),
        "档位段不得把步骤图标字号覆盖回 12px：{css}"
    );

    let steps_band = css
        .split(".steps {")
        .nth(1)
        .expect("应有流程带样式")
        .split("}")
        .next()
        .expect("流程带样式应当完整");
    assert!(
        !steps_band.contains("background")
            && !steps_band.contains("border-radius"),
        "四步流程带不加深色底色，不拆成四个卡片：{steps_band}"
    );
    let step_node = css
        .split(".step {")
        .nth(1)
        .expect("应有步骤节点样式")
        .split("}")
        .next()
        .expect("步骤节点样式应当完整");
    assert!(
        !step_node.contains("background")
            && !step_node.contains("padding"),
        "单个步骤节点不自带背景或内边距：{step_node}"
    );

    let step_t = css
        .split(".step-t {")
        .nth(1)
        .expect("应有步骤名样式")
        .split("}")
        .next()
        .expect("步骤名样式应当完整");
    assert!(
        step_t.contains("font-size: 13px") && step_t.contains("font-weight: 600"),
        "步骤名 13px / 600：{step_t}"
    );

    let step_s = css
        .split(".step-s {")
        .nth(1)
        .expect("应有状态词样式")
        .split("}")
        .next()
        .expect("状态词样式应当完整");
    assert!(
        step_s.contains("border-radius: 999px")
            && step_s.contains("padding: 3px 10px")
            && step_s.contains("font-size: 11px"),
        "状态词做浅底胶囊 11px：{step_s}"
    );

    let connector = css
        .split(".step:not(:last-child)::after {")
        .nth(1)
        .expect("应有流程连线样式")
        .split("}")
        .next()
        .expect("流程连线样式应当完整");
    assert!(
        connector.contains("height: 2px") && connector.contains("accent-green-edge"),
        "流程连线 2px 且用强调色：{connector}"
    );
}

#[test]
fn share_detail_has_diagnosis_and_log_icon_that_switches_to_full_log() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();

    // 四步自检抽成共用函数，诊断页与详情页画同一套流程带。
    assert!(
        views.contains("function stepsHTML(d)"),
        "四步自检须抽成共用函数供详情页复用：{views}"
    );

    // 概览态详情：删掉最近事件区块，加日志入口 icon 与四步自检。
    let detail = views
        .split("function detailHTML(t, model) {")
        .nth(1)
        .expect("应有详情视图")
        .split("/* 点详情头的日志 icon")
        .next()
        .expect("详情视图应当完整");
    assert!(
        detail.contains("data-act=\"detail-log\"") && detail.contains("stepsHTML(model.doctor)"),
        "概览详情须有日志入口 icon 与四步自检：{detail}"
    );
    assert!(
        !detail.contains("class=\"events\"") && !detail.contains("copy-share-log"),
        "概览详情须删掉最近事件区块：{detail}"
    );

    // 点 icon 后整卡切换为完整事件日志视图，带返回按钮。
    assert!(
        views.contains("function detailLogHTML(t, model)")
            && views.contains("data-act=\"detail-back\""),
        "须有完整日志视图与返回按钮：{views}"
    );
    let shares = views
        .split("function sharesView(model) {")
        .nth(1)
        .expect("应有共享视图")
        .split("/* 时间线只存")
        .next()
        .expect("共享视图应当完整");
    assert!(
        shares.contains("state.detailLogId === t.id"),
        "详情区按日志态切换视图：{shares}"
    );

    // 交互层：日志态标记、两个动作、切挂载时复位。
    assert!(
        app.contains("detailLogId: null"),
        "须有日志态标记：{app}"
    );
    assert!(
        app.contains("action === \"detail-log\"") && app.contains("action === \"detail-back\""),
        "须有进入/退出日志视图两个动作：{app}"
    );
    let select_fn = app
        .split("function selectTarget(id) {")
        .nth(1)
        .expect("应有 selectTarget")
        .split("\n}")
        .next()
        .expect("selectTarget 应当完整");
    assert!(
        select_fn.contains("state.detailLogId = null"),
        "切换挂载须复位日志态：{select_fn}"
    );

    // 概览态四步自检要有数据：选中挂载时预取诊断。
    assert!(
        app.contains("function ensureDoctor") && select_fn.contains("ensureDoctor(id)"),
        "选中挂载须预取诊断，否则概览四步自检是空壳：{app}"
    );
}

#[test]
fn detail_log_back_uses_a_back_arrow_icon() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();

    let log_view = views
        .split("function detailLogHTML(t, model) {")
        .nth(1)
        .expect("应有完整日志视图")
        .split("\n}")
        .next()
        .expect("日志视图应当完整");

    // 返回按钮用明确的返回箭头图标（位置由另一条测试锁住）。
    let back_btn = log_view
        .split("<button class=\"detail-log-back\"")
        .nth(1)
        .expect("应有返回按钮")
        .split("</button>")
        .next()
        .expect("返回按钮应当完整");
    assert!(
        back_btn.contains("ICONS.back"),
        "返回按钮须用返回箭头图标：{back_btn}"
    );
    assert!(
        !back_btn.contains("ICONS.log"),
        "返回按钮不再复用列表图标：{back_btn}"
    );

    // ICONS.back 是左向箭头，不是列表：含横线与左折角。
    let back_icon = views
        .split("  back: '")
        .nth(1)
        .expect("应有 back 图标")
        .split("',")
        .next()
        .expect("back 图标应当完整");
    assert!(
        back_icon.contains("stroke-linecap=\"round\"") && back_icon.contains("stroke-linejoin=\"round\""),
        "返回箭头须是描边圆角箭头：{back_icon}"
    );
}

#[test]
fn detail_diagnose_comes_before_capacity_and_actions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();

    let detail = views
        .split("function detailHTML(t, model) {")
        .nth(1)
        .expect("应有详情视图")
        .split("/* 点详情头的日志 icon")
        .next()
        .expect("详情视图应当完整");

    let diagnose = detail.find("class=\"detail-diagnose\"").expect("应有四步自检区");
    let ring = detail.find("${ringHTML(t)}").expect("应有容量环");
    let actions = detail.find("class=\"detail-actions\"").expect("应有动作栏");
    assert!(
        diagnose < ring && diagnose < actions,
        "四步自检须排在容量环与动作栏之上：{detail}"
    );
}

#[test]
fn detail_capacity_block_sits_lower() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let css = std::fs::read_to_string(root.join("ui/window.css")).unwrap();

    let ring = css
        .split(".ring-block {")
        .nth(1)
        .expect("应有容量环样式")
        .split("}")
        .next()
        .expect("容量环样式应当完整");
    assert!(
        ring.contains("margin-top: 24px"),
        "容量环整块（含图例与下方动作栏）须比原来下移 10px：{ring}"
    );
}

#[test]
fn detail_log_back_sits_at_the_log_entry_place_on_the_right() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let css = std::fs::read_to_string(root.join("ui/events.css")).unwrap();

    let log_view = views
        .split("function detailLogHTML(t, model) {")
        .nth(1)
        .expect("应有完整日志视图")
        .split("\n}")
        .next()
        .expect("日志视图应当完整");

    // 返回按钮排在标题块之后，和概览态日志入口同一位置（标题右侧）。
    let title_end = log_view.find("<div class=\"detail-title\">").expect("应有标题");
    let back_btn = log_view.find("<button class=\"detail-log-back\"").expect("应有返回按钮");
    assert!(
        title_end < back_btn,
        "返回按钮须排在标题之后（右侧），不再在标题左侧：{log_view}"
    );

    let back_css = css
        .split(".detail-log-back {")
        .nth(1)
        .expect("应有返回按钮样式")
        .split("}")
        .next()
        .expect("返回按钮样式应当完整");
    assert!(
        back_css.contains("margin: -3px 0 -3px auto"),
        "返回按钮须用 auto 右边距贴到标题右侧，和日志入口同一位置：{back_css}"
    );
}

#[test]
fn pull_prefetches_doctor_for_the_initially_selected_share() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();

    let pull = app
        .split("async function pull() {")
        .nth(1)
        .expect("应有 pull")
        .split("\n}")
        .next()
        .expect("pull 应当完整");

    // 首次进共享页时 selected 由 model 直接赋值，绕过 selectTarget；
    // pull 必须补一次预取，否则概览四步自检永远停在「正在诊断…」。
    assert!(
        pull.contains("state.view === \"shares\"") && pull.contains("ensureDoctor(state.selected)"),
        "pull 须为初始选中的共享预取诊断：{pull}"
    );
}

#[test]
fn skipped_step_name_uses_the_same_text_color_as_other_steps() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let css = std::fs::read_to_string(root.join("ui/window.css")).unwrap();

    let step_t = css
        .split(".step-t {")
        .nth(1)
        .expect("应有步骤名样式")
        .split("}")
        .next()
        .expect("步骤名样式应当完整");
    assert!(
        step_t.contains("color: var(--text-primary)"),
        "所有步骤名统一用主文字色：{step_t}"
    );

    // 未检步骤不再把名字淡化：skip 规则只管状态词胶囊，不管步骤名。
    assert!(
        !css.contains(".step.skip .step-t"),
        "未检步骤名不得淡于其他步骤，须删掉 skip 对 .step-t 的淡化：{css}"
    );
    assert!(
        css.contains(".step.skip .step-s"),
        "状态词胶囊的未检淡化须保留：{css}"
    );
}

#[test]
fn detail_overview_diagnose_section_has_no_rediagnose_button() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();

    let detail = views
        .split("function detailHTML(t, model) {")
        .nth(1)
        .expect("应有详情视图")
        .split("/* 点详情头的日志 icon")
        .next()
        .expect("详情视图应当完整");
    assert!(
        !detail.contains("重新诊断") && !detail.contains("data-act=\"diagnose\""),
        "概览详情的四步自检区须删掉重新诊断按钮：{detail}"
    );
}

#[test]
fn detail_overview_section_title_is_connection_status() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();

    let detail = views
        .split("function detailHTML(t, model) {")
        .nth(1)
        .expect("应有详情视图")
        .split("/* 点详情头的日志 icon")
        .next()
        .expect("详情视图应当完整");
    assert!(
        detail.contains(">连接状态<") && !detail.contains(">四步自检<"),
        "详情概览分区标题须为「连接状态」：{detail}"
    );
}

#[test]
fn diagnostic_step_labels_and_probe_spinner_use_the_sync_preview_motion() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).unwrap();
    let css = std::fs::read_to_string(root.join("ui/window.css")).unwrap();

    let steps = views
        .split("function stepsHTML(d) {")
        .nth(1)
        .expect("应有四步流程函数")
        .split("\n}")
        .next()
        .expect("函数应当完整");
    assert!(
        steps.contains("probing: \"探测中\"") && steps.contains("step-spin"),
        "探测进程须显示蓝色探测中并画旋转图标：{steps}"
    );

    let probing = css
        .split(".step.probing .step-s {")
        .nth(1)
        .expect("应有探测中状态样式")
        .split("}")
        .next()
        .expect("样式应当完整");
    assert!(
        probing.contains("var(--accent-blue)"),
        "探测中状态词须用蓝色：{probing}"
    );

    let spin = css
        .split(".step-spin {")
        .nth(1)
        .expect("应有探测旋转样式")
        .split("}")
        .next()
        .expect("样式应当完整");
    assert!(
        spin.contains("animation: add-spin 2100ms linear infinite")
            && spin.contains("will-change: transform"),
        "探测图标须复用预览的合成层旋转动画，周期翻倍到 2100ms（速度减半）：{spin}"
    );
}

#[test]
fn old_timeline_hash_lands_on_shares() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();
    let stage = app
        .split("function stageFromHash() {")
        .nth(1)
        .expect("应有 hash 路由函数")
        .split("\n}")
        .next()
        .expect("函数应当完整");
    assert!(
        stage.contains("view === \"timeline\" ? \"shares\" : view"),
        "老书签 #/timeline 须落到共享页，否则侧栏不高亮且诊断不预取：{stage}"
    );
}

#[test]
fn orphan_diagnose_actions_timeline_bridge_and_stale_css_are_gone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();
    let bridge = std::fs::read_to_string(root.join("ui/bridge.js")).unwrap();
    let css = std::fs::read_to_string(root.join("ui/ui.css")).unwrap();

    assert!(
        !app.contains("case \"diagnose\""),
        "诊断 tab 已删，派发里的 diagnose 分支是孤儿，须清掉"
    );
    assert!(
        !bridge.contains("async timeline("),
        "时间线页已删，桥接层的 timeline 方法无调用者，须清掉"
    );
    assert!(
        !css.contains(".spark-empty"),
        "诊断页折线已删，spark-empty 样式无引用，须清掉"
    );

    let state = app
        .split("const state = {")
        .nth(1)
        .expect("应有 state 定义")
        .split("\n};")
        .next()
        .expect("state 应当完整");
    assert!(
        state.contains("doctorLoading: null"),
        "doctorLoading 须在 state 里显式声明，不能靠运行时动态挂属性：{state}"
    );
}

#[test]
fn switching_into_sync_tab_shows_detail_from_the_top() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = std::fs::read_to_string(root.join("ui/app.js")).unwrap();

    // 切进 sync 时打一个一次性标记，区别于「sync 内部每秒轮询」的普通 render。
    let nav = app
        .split("const nav = event.target.closest(\"[data-view]\")")
        .nth(1)
        .expect("应当有侧栏导航点击处理")
        .split("const kindBtn")
        .next()
        .expect("导航点击处理应当完整");
    assert!(
        nav.contains(r#"state.freshSyncView = state.view === "sync""#),
        "切进同步页要打顶部重置标记，不能沿用上次停在日志深处的滚动位置：{nav}"
    );

    // patchContent 恢复滚动前认这个标记：命中就跳过 .detail 的恢复并清标记。
    let patch = app
        .split("function patchContent(el) {")
        .nth(1)
        .expect("应当有内容区局部重绘")
        .split("\nfunction render()")
        .next()
        .expect("重绘函数应当完整");
    assert!(
        patch.contains("freshSyncView")
            && patch.contains("freshSync && keep.sel === \".detail\""),
        "切进同步页那一轮要跳过详情滚动恢复，其余轮照旧：{patch}"
    );
}

#[test]
fn readme_matches_the_four_tab_interface() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(root.join("../../README.md")).unwrap();
    assert!(
        !readme.contains("连接诊断") && !readme.contains("五个页签"),
        "README 不应再描述已删的诊断 tab 与五个页签"
    );
    assert!(
        !readme.contains("名字解析") && !readme.contains("端口 445"),
        "README 不应保留四步自检的旧文案"
    );
    assert!(
        readme.contains("四个页签"),
        "README 应写明当前是四个页签"
    );
}

#[test]
fn detail_overview_diagnose_section_has_fixed_height() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let css = std::fs::read_to_string(root.join("ui/events.css")).unwrap();

    let diagnose = css
        .split(".detail-diagnose {")
        .nth(1)
        .expect("应有详情四步自检区样式")
        .split("}")
        .next()
        .expect("样式应当完整");
    assert!(
        diagnose.contains("height: 150px")
            && diagnose.contains("flex: 0 0 150px")
            && diagnose.contains("box-sizing: border-box"),
        "详情四步自检区须固定高度并禁用伸缩，切换状态时下方容量环不动：{diagnose}"
    );
}
