use std::path::Path;

#[test]
fn sync_detail_events_do_not_shrink_into_each_other() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/sync.css");
    let css = std::fs::read_to_string(&path).expect("应当读到 sync.css");
    let block = css
        .split(".sync-detail .events")
        .nth(1)
        .expect("应当有同步详情事件区的覆盖规则")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        block.contains("flex: 0 0 auto"),
        "同步详情的多个事件块不能按剩余空间收缩，否则内容会互相压住"
    );
}

#[test]
fn sync_detail_has_no_certificate_or_fingerprint_buttons() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/sync-ui.js");
    let js = std::fs::read_to_string(&path).expect("应当读到 sync-ui.js");
    let actions = js
        .split("detail-actions sync-actions")
        .nth(1)
        .expect("应当有详情页动作条")
        .split("</div>")
        .next()
        .expect("动作条应当完整");
    assert!(
        !actions.contains("data-act=\"sync-webdav-cert\""),
        "证书确认在向导保存预览与运行时自动弹框处理，详情页不该常驻该按钮"
    );
    assert!(
        !actions.contains("data-act=\"sync-scan-keys\""),
        "主机指纹在运行时自动弹框处理，详情页不该常驻该按钮"
    );
    assert!(
        js.contains("if (task.backend === \"sftp\" && !task.host_keys_ready)"),
        "SFTP 指纹仍应在运行时自动弹出确认"
    );
    assert!(
        js.contains("syncOpenWebdavCert"),
        "WebDAV 证书仍应在预览/运行时自动弹出确认"
    );
}

#[test]
fn webdav_cert_confirm_is_not_blocked_by_a_missing_san() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/sync-ui.js");
    let js = std::fs::read_to_string(&path).expect("应当读到 sync-ui.js");
    let overlay = js
        .split("function syncWebdavCertOverlayHTML()")
        .nth(1)
        .expect("应当有证书确认弹窗")
        .split("function syncOverlayHTML()")
        .next()
        .expect("弹窗函数应当完整");
    assert!(
        !overlay.contains("cert.host_covered === false"),
        "无 SAN 证书照样按指纹信任，不能再因 SAN 不匹配禁用确认"
    );
    let confirm = overlay
        .lines()
        .find(|line| line.contains("sync-webdavcert-confirm"))
        .expect("应当有确认按钮");
    assert!(
        !confirm.contains("uncovered"),
        "确认按钮不应被 uncovered 禁用：{confirm}"
    );
}

#[test]
fn sync_form_suggests_saved_hosts_and_autofills_last_successful_port() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let bridge = std::fs::read_to_string(root.join("ui/bridge.js")).expect("应当读到 bridge.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    assert!(bridge.contains("sync_form_history"), "前端必须能读后端表单历史");
    assert!(js.contains("bridge.syncFormHistory()"), "打开表单时要拉取历史输入");
    assert!(
        js.contains("history.last_success_ports") && js.contains("portInput.value = sync.form.values.port"),
        "选协议后要按该协议上次成功端口自动填写端口"
    );
    assert!(
        js.contains("function syncSuggestItems") && js.contains("data-sync-suggest"),
        "主机与端口输入要弹出历史建议下拉"
    );
    assert!(css.contains(".sync-suggest-menu"), "建议下拉要有对应样式");
}

#[test]
fn sync_preview_shows_rule_excluded_count_and_centers_stats() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    assert!(
        js.contains("按规则排除") && js.contains("preview.excluded") && js.contains("syncPreviewExcluded"),
        "预览要显示按规则排除的文件数，且排除数必须独立异步统计，不能卡住预览结果返回"
    );
    let stats = css
        .split(".sync-preview-stats > div")
        .nth(1)
        .expect("应当有统计卡片样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(stats.contains("align-items: center") && stats.contains("text-align: center"), "标题与数字在框内水平居中");
    assert!(css.contains("grid-template-columns: repeat(4, 1fr)"), "四个统计卡片等宽一行");
}

#[test]
fn rule_textareas_write_into_the_same_keys_the_draft_serializes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    assert!(
        js.contains("data-sync-field=\"excludeText\"") && js.contains("data-sync-field=\"includeText\""),
        "排除/包含 textarea 的字段键必须与 draftFromSyncForm 读取的 excludeText/includeText 一致，否则输入被静默丢弃"
    );
    assert!(
        !js.contains("data-sync-field=\"exclude\"") && !js.contains("data-sync-field=\"include\""),
        "旧键名会让规则只写进 values.exclude 而保存为空白"
    );
}

#[test]
fn confirming_a_preview_closes_the_dialog_before_the_long_running_sync_returns() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let block = js
        .split("if (action === \"sync-preview-confirm\")")
        .nth(1)
        .expect("应当有预览确认动作")
        .split("if (action === \"sync-confirm\")")
        .next()
        .expect("动作块应当完整");
    let close_at = block
        .find("sync.preview = null")
        .expect("确认后必须关闭预览弹窗");
    let await_at = block
        .find("await bridge.syncConfirm")
        .expect("应当调用 syncConfirm");
    assert!(
        close_at < await_at,
        "syncConfirm 直到整轮同步结束才返回；必须先关预览弹窗再等它，否则任务已在跑、弹窗还停在旧预览"
    );
}

#[test]
fn sync_preview_loading_uses_the_qv_sensor_start_ring() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let ring = js
        .split("function syncPreviewRingHTML()")
        .nth(1)
        .expect("应当有预览环标记")
        .split("function syncPreviewSuccessHTML()")
        .next()
        .expect("环标记函数应当完整");
    for class in ["add-ring-halo", "add-ring-track", "add-ring-spin", "add-ring-arc"] {
        assert!(ring.contains(class), "预览要复用 QV 传感器启动的环：缺 {class}");
    }
    assert!(
        ring.contains("cx=\"54\" cy=\"54\" r=\"37\""),
        "环尺寸须与 QV 一致：108 视口、r=37、描边 6"
    );
    let overlay = js
        .split("function syncPreviewOverlayHTML()")
        .nth(1)
        .expect("应当有预览弹窗渲染函数")
        .split("function syncHostKeyOverlayHTML()")
        .next()
        .expect("预览渲染函数应当完整");
    let body = overlay
        .split("const body = error")
        .nth(1)
        .expect("应当有预览正文")
        .split("sync-preview-head")
        .next()
        .expect("正文模板应当完整");
    let stage_at = body.find("spinning ? ring : success").expect("环/对勾要在正文上方");
    let stats_at = body.find("${cards}").expect("统计卡片在下");
    assert!(stage_at < stats_at, "旋转动画在上、数据卡片在下");
    assert!(css.contains(".sync-preview-stage .add-ring"), "预览弹窗要把环放回正常流居中");
    assert!(js.contains("function syncPatchPreviewLive"), "预览运行中要就地刷新下方数字，避免动画重起");
    let app = std::fs::read_to_string(root.join("ui/app.js")).expect("应当读到 app.js");
    assert!(app.contains("syncPatchPreviewLive()"), "每秒轮询要给预览数字补实时刷新");
    let head = overlay.split("add-head").nth(1).expect("应当有标题区");
    assert!(head.contains("sync-preview-sub"), "精简后的说明放主标题下方当副标题");
    assert!(!overlay.contains("以下为预览结果"), "顶部不要保留啰嗦说明段落");
}

#[test]
fn closing_the_preview_releases_the_task_auto_trigger_hold() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let bridge = std::fs::read_to_string(root.join("ui/bridge.js")).expect("应当读到 bridge.js");
    assert!(bridge.contains("sync_preview_dismiss"), "前端要能通知后端解除预览挂起");
    assert!(bridge.contains("sync_preview_excluded"), "排除数要独立请求后端");
    let cancel = js
        .split("if (action === \"sync-preview-cancel\")")
        .nth(1)
        .expect("应当有预览取消动作")
        .split("if (action === \"sync-preview-confirm\")")
        .next()
        .expect("动作块应当完整");
    assert!(cancel.contains("bridge.syncPreviewDismiss"), "关闭或暂不执行预览必须解除自动触发挂起");
    let escape = js
        .split("if (sync.preview) {")
        .nth(1)
        .expect("Esc 应当能关预览")
        .split("if (sync.hostKey)")
        .next()
        .expect("Esc 分支应当完整");
    assert!(escape.contains("syncPreviewDismiss"), "Esc 关预览也要解除挂起");
}

#[test]
fn sync_preview_stats_roll_up_from_zero_and_the_ring_stops_when_done() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    assert!(js.contains("function syncPreviewResetAnim"), "每次预览要从零重播");
    assert!(js.contains("requestAnimationFrame(syncPreviewAnimStep)"), "数据要逐帧滚动增长");
    assert!(
        js.contains("if (previewOnly) {") && js.contains("syncPreviewResetAnim(taskId)"),
        "重新预览要先弹出加载态并从零开始，不能等结果出来才显示静态数字"
    );
    let loading_block = js
        .split("if (previewOnly) {")
        .nth(1)
        .expect("应当有预览加载态入口")
        .split("sync.busy = true;")
        .next()
        .expect("预览加载分支应当完整");
    assert!(loading_block.contains("loading: true"), "重新预览开始时弹窗为加载态");
    let success = js
        .split("function syncPreviewSuccessHTML()")
        .nth(1)
        .expect("预览成功要有 QV 成功标记")
        .split("</div>`")
        .next()
        .expect("成功标记应当完整");
    assert!(
        success.contains("viewBox=\"0 0 52 52\"")
            && success.contains("M 14 27 L 22 35 L 38 18")
            && success.contains("r=\"26\""),
        "成功态必须与 QV SuccessMark 同形：52 绿盘、对勾路径 M 14 27 L 22 35 L 38 18"
    );
    assert!(js.contains("spinning ? ring : success"), "数据还在滚动时保持旋转环，滚完才换成功对勾");
    assert!(
        js.contains("stage.outerHTML = syncPreviewSuccessHTML()"),
        "切对勾只就地换图标，不能整窗 render 造成闪动"
    );
    assert!(
        js.contains("function syncPreviewPad") && js.contains("\"\\u2007\""),
        "数值要按等宽 figure space 补位，滚动时宽度不能变"
    );
    let b_rule = css
        .split(".sync-preview-stats b")
        .nth(1)
        .expect("应当有统计数值样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        b_rule.contains("tabular-nums") && b_rule.contains("white-space: pre"),
        "数值要用等宽数字并保留补位空格，防止横向抖动"
    );
    assert!(
        js.contains("const allSettled = !preview.loading && !!preview.report && excludedReady && !moving")
            && js.contains("preview.settled = true"),
        "对勾必须等预览结束、排除数落定且数字停止增长后才出现"
    );
    let tick = css
        .split(".sync-preview-tick-line")
        .nth(1)
        .expect("应当有对勾线条样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        tick.contains("stroke-width: 4.2") && tick.contains("stroke-linecap: round"),
        "对勾线宽 4.2、圆头圆角，与 QV 一致"
    );
}

#[test]
fn sync_preview_stage_keeps_fixed_height_when_switching_icon() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let stage = css
        .split(".sync-preview-stage {")
        .nth(1)
        .expect("应当有预览图标舞台样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        stage.contains("height: 108px") && stage.contains("box-sizing: border-box") && !stage.contains("min-height"),
        "环与成功对勾切换时舞台高度必须固定，否则下方统计卡片会被顶起跳动：{stage}"
    );
}

#[test]
fn preview_success_mark_matches_the_ring_size_and_halo_fades_inside_its_box() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sync_css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let ui_css = std::fs::read_to_string(root.join("ui/ui.css")).expect("应当读到 ui.css");
    let tick = sync_css
        .split(".sync-preview-tick {")
        .nth(1)
        .expect("应当有成功标记尺寸规则")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        tick.contains("width: 80px") && tick.contains("height: 80px"),
        "成功对勾圆盘必须与旋转环外径一致（r=37、描边 6 → 80px）：{tick}"
    );
    let halo = ui_css
        .split(".add-ring-halo {")
        .nth(1)
        .expect("应当有光晕规则")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        halo.contains("circle closest-side"),
        "光晕渐变半径须为 closest-side，否则 96px 盒子边缘仍有透明度、被圆角裁出硬边"
    );
    assert!(
        !halo.contains("transparent 100%"),
        "终点须用同色相 0% 混合，避免向 transparent 黑插值产生灰边"
    );
}

#[test]
fn ring_rotation_runs_on_a_composited_box_not_the_inner_group() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let views = std::fs::read_to_string(root.join("ui/views.js")).expect("应当读到 views.js");
    let css = std::fs::read_to_string(root.join("ui/ui.css")).expect("应当读到 ui.css");
    assert!(
        js.contains("<div class=\"add-ring-spin\">") && views.contains("<div class=\"add-ring-spin\">"),
        "旋转必须放在包住 svg 的普通 HTML 盒子上，由合成层做变换；转在 svg 内部的 g 上每帧重画矢量，看着会抖"
    );
    assert!(
        !js.contains("<g class=\"add-ring-spin\">") && !views.contains("<g class=\"add-ring-spin\">"),
        "不能把动画放回 svg 内部的 g"
    );
    let spin = css
        .split(".add-ring-spin {")
        .nth(1)
        .expect("应当有旋转规则")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        spin.contains("will-change: transform")
            && spin.contains("transform-origin: 50% 50%")
            && spin.contains("width: 108px")
            && spin.contains("height: 108px"),
        "旋转层要固定 108 尺寸、提升为合成层并绕自身中心旋转：{spin}"
    );
    assert!(!spin.contains("transform-box"), "HTML 旋转层不需要 view-box 参照");
}

#[test]
fn step_one_next_button_checks_connectivity_before_advancing() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let bridge = std::fs::read_to_string(root.join("ui/bridge.js")).expect("应当读到 bridge.js");
    let main = std::fs::read_to_string(root.join("src/main.rs")).expect("应当读到 main.rs");
    let commands = std::fs::read_to_string(root.join("src/commands.rs")).expect("应当读到 commands.rs");
    assert!(js.contains("检测连通性并继续"), "第一步按钮文案要改为「检测连通性并继续」");
    assert!(js.contains("正在检测…"), "检测期间按钮要显示进行中");
    assert!(bridge.contains("sync_check_connection") && bridge.contains("syncCheckConnection"), "前端要能调用连通性检测命令");
    assert!(commands.contains("sync_check_connection") && main.contains("commands::sync_check_connection"), "后端要注册连通性检测命令");
    let next = js
        .split("if (action === \"sync-form-next\")")
        .nth(1)
        .expect("应当有下一步动作")
        .split("if (action === \"sync-form-prev\")")
        .next()
        .expect("动作块应当完整");
    assert!(next.contains("if (step === 1)") && next.contains("syncCheckConnectionStep()"), "第一步点下一步必须先走连通性检测");
    let helper = js
        .split("async function syncCheckConnectionStep(allowCertPrompt)")
        .nth(1)
        .expect("应当有连通性检测流程")
        .split("async function syncFinishWebdavCertRetry")
        .next()
        .expect("检测流程函数应当完整");
    assert!(helper.contains("bridge.syncCheckConnection(draft)"), "检测要调用后端");
    assert!(helper.contains("current.step = 2"), "检测通过才进入下一步");
    assert!(helper.contains("current.error = message"), "检测失败要停在第一步显示原因");
    let failed_branch = helper
        .split("} catch (checkErr)")
        .nth(1)
        .expect("应当有失败分支")
        .split("current.error = message")
        .next()
        .expect("失败分支应当完整");
    assert!(!failed_branch.contains("step = 2"), "检测失败绝不能进入下一步");
    assert!(js.contains("retry.type === \"check\""), "WebDAV 证书确认后要重跑连通性检测");
}

#[test]
fn sync_form_body_reserves_the_scrollbar_so_textarea_resize_does_not_shift_layout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let body = css
        .split(".sync-form-body {")
        .nth(1)
        .expect("应当有表单内容区样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        body.contains("overflow-y: scroll") && body.contains("overflow-x: hidden"),
        "表单内容区必须常驻滚动槽，拖高文本框出现滚动条时不能挤窄内容：{body}"
    );
    assert!(
        body.contains("padding: 0 15px 14px 24px"),
        "右侧内边距要扣掉 9px 滚动条宽度，保持内容左右对称：{body}"
    );
}

#[test]
fn interval_field_is_only_shown_when_trigger_is_interval() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let step = js
        .split("const stepThree =")
        .nth(1)
        .expect("应当有第三步表单")
        .split("const stepFour =")
        .next()
        .expect("第三步表单应当完整");
    let row = step
        .split("<div class=\"sync-field\" data-sync-field-row=\"interval\"")
        .nth(1)
        .expect("定时间隔字段要带可切换显示的行标记")
        .split("</div>")
        .next()
        .expect("字段行应当完整");
    assert!(
        row.contains("${v.trigger === \"interval\" ? \"\" : \"hidden\"}"),
        "定时间隔字段只在触发方式为定时时渲染，手动与实时下整行隐藏：{row}"
    );
    let option = js
        .split("if (field === \"trigger\")")
        .nth(1)
        .expect("触发方式切换要处理联动")
        .split("if (field === \"backend\")")
        .next()
        .expect("联动分支应当完整");
    assert!(
        option.contains("[data-sync-field-row='interval']")
            && option.contains("hidden = sync.form.values.trigger !== \"interval\""),
        "切换触发方式时要就地切换定时间隔字段行的 hidden：{option}"
    );
    assert!(
        css.contains(".sync-field[hidden]"),
        ".sync-field 声明了 display:flex，必须显式让 hidden 生效，否则隐藏不了"
    );
}

#[test]
fn sync_form_has_no_max_parallel_tasks_field() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let step = js
        .split("const stepThree =")
        .nth(1)
        .expect("应当有第三步表单")
        .split("const stepFour =")
        .next()
        .expect("第三步表单应当完整");
    assert!(
        !step.contains("max_parallel_tasks") && !step.contains("同时任务数"),
        "策略与调度里不再渲染「同时任务数」字段：{step}"
    );
    assert!(
        js.contains("max_parallel_tasks: num(v.max_parallel_tasks)"),
        "删除字段后保存草稿仍要沿用默认并发数，不能让保存链路失效"
    );
}

#[test]
fn sync_task_cards_have_no_bottom_meter_line() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).expect("应当读到 views.js");
    let sync = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let row = views
        .split("function rowHTML(t, card = false, grip = false)")
        .nth(1)
        .expect("应当有卡片行渲染函数")
        .split("function meterSegments")
        .next()
        .expect("卡片行渲染函数应当完整");
    let meter_line = row
        .lines()
        .find(|line| line.contains("class=\"meter\""))
        .expect("挂载卡片仍要保留底部容量/计时条");
    assert!(
        meter_line.contains("t.sync") && meter_line.contains("\"\""),
        "同步任务卡片不渲染底部横线（那是挂载探测的计时器）：{meter_line}"
    );
    let sync_row = sync
        .split("function syncRowHTML(task, card)")
        .nth(1)
        .expect("应当有同步任务卡片渲染函数")
        .split("\nfunction ")
        .next()
        .expect("同步任务卡片渲染函数应当完整");
    assert!(
        !sync_row.contains("meter"),
        "同步任务卡片不应再传进度条数据：{sync_row}"
    );
}

#[test]
fn switching_to_sync_waits_for_the_first_snapshot_before_rendering() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = std::fs::read_to_string(root.join("ui/app.js")).expect("应当读到 app.js");
    let nav = app
        .split("const nav = event.target.closest(\"[data-view]\")")
        .nth(1)
        .expect("应当有侧栏导航点击处理")
        .split("const kindBtn")
        .next()
        .expect("导航点击处理应当完整");
    let branch = nav
        .split("if (state.view === \"sync\" && state.live)")
        .nth(1)
        .expect("应当有切到同步页的分支")
        .split("return;")
        .next()
        .expect("分支应当完整");
    let first_render = branch.find("render()").expect("分支内应当有渲染");
    let waiting = branch.find("if (state.model.sync) render();");
    assert!(
        waiting.map(|at| at <= first_render).unwrap_or(false),
        "首次进入同步页时快照还没到，不能先渲染空态再被任务列表顶掉；只有 model.sync 已就位才先渲染：{branch}"
    );
    assert!(
        !branch[..branch.find("refreshSyncSnapshot").unwrap_or(branch.len())].contains("\n      render();"),
        "快照请求之前不能无条件渲染：{branch}"
    );
}

#[test]
fn sync_detail_shows_history_without_the_sync_log_block() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let css = std::fs::read_to_string(root.join("ui/sync.css")).expect("应当读到 sync.css");
    let detail = js
        .split("function syncDetailHTML(task, detail)")
        .nth(1)
        .expect("应当有同步详情渲染函数")
        .split("\nfunction ")
        .next()
        .expect("同步详情渲染函数应当完整");
    assert!(
        !detail.contains("同步日志") && !detail.contains("logs.slice"),
        "同步详情不再渲染「同步日志」块：{detail}"
    );
    assert!(
        detail.contains("sync-history-block"),
        "历史记录块要带占满剩余空间的标记"
    );
    let rule = css
        .split(".sync-detail .events.sync-history-block {")
        .nth(1)
        .expect("历史记录块要有占满剩余高度的样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        rule.contains("flex: 1 0 auto"),
        "同步日志移除后，历史记录吃掉剩余高度且内容多时不被压缩：{rule}"
    );
}

#[test]
fn sidebar_sync_entry_is_named_sync_tasks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let views = std::fs::read_to_string(root.join("ui/views.js")).expect("应当读到 views.js");
    assert!(
        views.contains("[\"sync\", \"同步任务\", \"\"]"),
        "侧栏的同步入口文案要改成「同步任务」"
    );
    assert!(
        !views.contains("[\"sync\", \"同步\", \"\"]"),
        "旧的侧栏文案「同步」不应保留"
    );
}

#[test]
fn sync_detail_drops_the_trigger_meta_row() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let meta = js
        .split("class=\"detail-meta\"")
        .nth(1)
        .expect("同步详情应有基本信息区")
        .split("</div>\\n\\n")
        .next()
        .expect("基本信息区应当完整");
    assert!(
        !meta.contains("<span>触发</span>"),
        "同步详情基本信息里不再显示「触发」行：{meta}"
    );
    for keep in ["<span>状态</span>", "<span>原路径</span>", "<span>目标路径</span>"] {
        assert!(meta.contains(keep), "其余基本信息行应保留 {keep}：{meta}");
    }
}

#[test]
fn clicking_a_sync_card_renders_once_and_returns_to_the_top() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sync = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let app = std::fs::read_to_string(root.join("ui/app.js")).expect("应当读到 app.js");
    let select = sync
        .split("function syncSelectOnClick(target) {")
        .nth(1)
        .expect("应当有同步卡片点击处理")
        .split("\nfunction ")
        .next()
        .expect("点击处理应当完整");
    assert!(
        select.contains("detail.scrollTop = 0"),
        "点击卡片要把详情滚回顶部，不能沿用上一个任务留在失败日志处的滚动位置：{select}"
    );
    assert!(
        !select.contains("\n  render();\n"),
        "点击卡片只应在详情取回后渲染一次，先渲染再加载会造成闪烁抖动：{select}"
    );
    assert!(
        select.contains("loadSyncDetail(id).then(() => render())"),
        "等详情取回再渲染：{select}"
    );
    let nav = app
        .split("const nav = event.target.closest(\"[data-view]\")")
        .nth(1)
        .expect("应当有侧栏导航点击处理")
        .split("const kindBtn")
        .next()
        .expect("导航点击处理应当完整");
    assert!(
        nav.contains(".detail") && nav.contains("scrollTop = 0"),
        "切换主视图时旧详情的滚动位置不能带进新视图：{nav}"
    );
}

#[test]
fn sync_task_card_is_as_tall_as_a_share_card_without_the_meter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cards = std::fs::read_to_string(root.join("ui/cards.css")).expect("应当读到 cards.css");
    let ui = std::fs::read_to_string(root.join("ui/ui.css")).expect("应当读到 ui.css");
    let share = cards
        .split(".list .row {")
        .nth(1)
        .expect("应当有共享卡片基础样式")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        share.contains("padding: 10px 12px 9px 26px"),
        "共享卡片基线内边距是 10/9：{share}"
    );
    let meter_margin = cards
        .split(".list .row .meter {")
        .nth(1)
        .expect("共享卡片的容量条有单独间距")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(meter_margin.contains("margin-top: 5px"), "容量条间距按 5px 计：{meter_margin}");
    let meter_height = ui
        .split("\n.meter {")
        .nth(1)
        .expect("应当有容量条高度定义")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(meter_height.contains("height: 2px"), "容量条高度按 2px 计：{meter_height}");
    let sync = cards
        .split(".list .row.sync-row {")
        .nth(1)
        .expect("同步任务卡片要有补齐高度的规则")
        .split('}')
        .next()
        .expect("规则应当完整");
    assert!(
        sync.contains("padding-bottom: 16px"),
        "同步卡片去掉了容量条，底边内边距要由 9 加到 16，才能和共享卡片同高：{sync}"
    );
}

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
        .split("function syncSpeedCurveModel(samples)")
        .nth(1)
        .expect("应当有曲线取点函数")
        .split("\nfunction ")
        .next()
        .expect("取点函数应当完整");
    assert!(
        model.contains("x: index * stepX") && !model.contains("SYNC_SPEED_SLOTS - count"),
        "曲线第 1 点贴左缘、新点向右长，和进度条同方向往前跑：{model}"
    );
    assert!(
        !js.contains("SYNC_SPEED_SLOTS - raw.length"),
        "悬停取点也要按左起坐标，不能还按靠右对齐算"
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
fn sync_raw_failure_text_is_not_repeated_in_detail_note_or_progress_head() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let text = js
        .split("function syncProgressText(task)")
        .nth(1)
        .expect("应当有进度文案函数")
        .split("\nfunction ")
        .next()
        .expect("进度文案函数应当完整");
    assert!(
        !text.contains("p.message") && text.contains("SYNC_STATE_TEXT[p.state]?.[0]"),
        "失败时标题行只显示短状态（失败/已完成等），不能把原始报错塞进去：{text}"
    );
    assert!(
        !js.contains("${p && p.message ? `<div class=\"detail-note\">"),
        "卡上方的提示条不再无条件渲染整段 rclone 原始报错"
    );
    assert!(
        js.contains("p && p.state === \"skipped\" && p.message"),
        "只有跳过原因这类短中文提示保留在提示条，原始失败信息留在失败列表"
    );
}

#[test]
fn sync_detail_actions_have_no_recheck_conflicts_button() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::fs::read_to_string(root.join("ui/sync-ui.js")).expect("应当读到 sync-ui.js");
    let actions = js
        .split("class=\"detail-actions sync-actions\"")
        .nth(1)
        .expect("应当有同步详情操作栏")
        .split("</div>")
        .next()
        .expect("操作栏应当完整");
    assert!(
        !actions.contains("重新检测冲突") && !actions.contains("data-act=\"sync-recheck\""),
        "同步详情操作栏不再显示「重新检测冲突」按钮：{actions}"
    );
    for keep in ["立即同步", "重新预览", "编辑任务", "删除任务"] {
        assert!(actions.contains(keep), "其余操作按钮应保留 {keep}：{actions}");
    }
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
