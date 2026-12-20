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
