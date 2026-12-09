/* 交互层：拿模型、发动作、重绘。
   应用的窗口与浏览器的演示走同一条路径，区别只在 bridge 背后是命令还是假数据。 */

const state = {
  stage: "panel",
  view: "shares",
  selected: null,
  model: null,
  live: bridge.live,
  login: false,
  notify: true,
  signature: "",
  add: {
    open: false,
    mode: "add",
    editId: null,
    busy: false,
    error: "",
    values: { id: "", host: "", share: "", mount: "", user: "", pass: "", interval: 60 },
    scan: { busy: false, items: [], error: "", open: false }
  },
  feedback: {
    open: false,
    loaded: false,
    kind: "bug",
    text: "",
    includeLogs: true,
    attachments: [],
    preview: null,
    previewOpen: false,
    result: null,
    copied: false,
    pending: 0,
    busy: false,
    status: ""
  }
};

const slot = () => document.getElementById("slot");

/* 扫描是异步的；主机/用户/密码一改，旧请求的结果必须丢掉。 */
let addScanSeq = 0;

function stageFromHash() {
  const parts = location.hash.replace("#", "").split("/");
  const stage = parts[0] === "main" ? "main" : "panel";
  const view = parts[1] || "shares";
  return { stage, view };
}

function focusKey() {
  const active = document.activeElement;
  if (!active || active === document.body) return null;
  if (active.dataset && active.dataset.addField) {
    return `[data-add-field="${active.dataset.addField}"]`;
  }
  if (active.dataset && active.dataset.act) {
    return `[data-act="${active.dataset.act}"]${active.dataset.id ? `[data-id="${active.dataset.id}"]` : ""}`;
  }
  if (active.dataset && active.dataset.view) return `[data-view="${active.dataset.view}"]`;
  if (active.classList && active.classList.contains("row")) return `.row[data-id="${active.dataset.id}"]`;
  return null;
}

function render() {
  const el = slot();
  if (!state.model) return;
  const key = focusKey();
  const model = state.model;

  if (state.stage === "panel") el.innerHTML = panelHTML(model);
  else el.innerHTML = windowHTML(model, state.view);

  document.querySelectorAll("#tabs button").forEach((button) => {
    button.classList.toggle("on", button.dataset.stage === state.stage);
  });

  if (key) {
    const again = el.querySelector(key);
    if (again) again.focus({ preventScroll: true });
  }
  state.signature = signatureOf(model);
}

/* 结构没变就别重绘：每秒重建一次 DOM 会把悬停和过渡一起打断。 */
function signatureOf(model) {
  // 表单类页面、添加/编辑弹窗与反馈浮层里有正在输入的内容，每秒重绘会把光标和文字一起冲掉。
  if (state.feedback.open || state.add.open || ["add", "password"].includes(state.view)) {
    return JSON.stringify({
      view: state.view,
      stage: state.stage,
      selected: state.selected,
      addOpen: state.add.open,
      feedbackOpen: state.feedback.open
    });
  }
  return JSON.stringify({
    degraded: model.degraded,
    view: state.view,
    stage: state.stage,
    selected: model.selected,
    rows: model.targets.map((t) => [t.id, t.state, t.sub, t.meter, t.latency, t.series.length]),
    doctor: model.doctor ? model.doctor.steps.map((s) => s.result).join("") : "",
    timeline: model.timeline ? model.timeline.length : 0,
    login: model.login,
    notify: model.notify
  });
}

function patchLive() {
  const model = state.model;
  document.querySelectorAll(".row[data-id]").forEach((row) => {
    const target = model.targets.find((t) => t.id === row.dataset.id);
    const sub = row.querySelector(".row-sub");
    if (target && sub) sub.textContent = target.sub;
  });
  const note = document.querySelector(".panel-foot-note");
  if (note && model.uptime !== null) {
    note.textContent = `进程已运行 ${model.uptime} 秒 · 每 ${model.interval || 60} 秒探测`;
  }
}

async function pull() {
  if (state.live) {
    const snap = await bridge.snapshot();
    state.model = liveModel(snap, state.selected);
  } else {
    state.model = demoModel(state.selected);
  }
  if (!state.selected && state.model.selected) state.selected = state.model.selected;
  state.model.selected = state.selected;
  state.model.login = state.login;
  if (!state.live) {
    state.model.notify = state.notify;
  }

  if (signatureOf(state.model) !== state.signature) render();
  else patchLive();
}

/**
 * 写完配置立刻让引擎重来一遍。
 *
 * 不这么做，用户每改一个开关都要重启面板——那句话写在界面上已经很久了，而它一直
 * 只是「没做」的托词。重载失败时配置是写进去的，只是没生效，提示必须说清这一点。
 */
async function reloadAfterWrite() {
  if (!state.live) {
    toast("已保存（演示数据不会重载引擎）");
    await pull();
    return;
  }
  try {
    await bridge.reload();
    toast("已保存并生效");
  } catch (err) {
    toast(`已保存，但没能重新加载：${err}`);
  }
  await pull();
}

let toastEl = null;

function toast(text) {
  if (toastEl) toastEl.remove();
  toastEl = document.createElement("div");
  toastEl.className = "toast";
  toastEl.textContent = text;
  document.body.appendChild(toastEl);
  const node = toastEl;
  window.setTimeout(() => {
    if (node.parentNode) node.remove();
  }, 2400);
}

/* ── 反馈 ─────────────────────────────────────────────────── */

let feedbackDraftTimer = null;

async function loadFeedback() {
  const fb = state.feedback;
  if (state.live) {
    try {
      const data = await bridge.feedbackLoad();
      fb.kind = data.kind || "bug";
      fb.text = data.text || "";
      fb.includeLogs = data.includeLogs !== false;
      fb.attachments = data.attachments || [];
      fb.pending = data.pending || 0;
    } catch (err) {
      toast(String(err));
    }
  }
  fb.loaded = true;
  render();
}

function saveFeedbackDraftNow() {
  if (!state.live) return;
  const fb = state.feedback;
  bridge.feedbackSaveDraft({ kind: fb.kind, text: fb.text, includeLogs: fb.includeLogs }).catch(() => {});
}

function scheduleFeedbackDraft() {
  if (!state.live) return;
  window.clearTimeout(feedbackDraftTimer);
  feedbackDraftTimer = window.setTimeout(saveFeedbackDraftNow, 600);
}

function setFeedbackKind(kind) {
  state.feedback.kind = kind;
  scheduleFeedbackDraft();
  render();
}

async function addFeedbackAttachments() {
  if (!state.live) {
    toast("演示模式：不会选文件");
    return;
  }
  let paths = [];
  try {
    paths = await bridge.feedbackPick();
  } catch (err) {
    toast(String(err));
    return;
  }
  for (const path of paths) {
    try {
      const item = await bridge.feedbackAdd(path);
      state.feedback.attachments.push(item);
    } catch (err) {
      toast(String(err));
    }
  }
  if (paths.length) {
    saveFeedbackDraftNow();
    render();
  }
}

async function removeFeedbackAttachment(name) {
  if (state.live) {
    try {
      await bridge.feedbackRemove(name);
    } catch (err) {
      toast(String(err));
      return;
    }
  }
  state.feedback.attachments = state.feedback.attachments.filter((a) => a.fileName !== name);
  saveFeedbackDraftNow();
  render();
}

async function refreshFeedbackPreview() {
  const fb = state.feedback;
  if (!state.live) {
    fb.preview = { metadataText: "演示模式：没有诊断信息", logsText: "演示模式：没有日志" };
    render();
    return;
  }
  try {
    fb.preview = await bridge.feedbackPreview(fb.includeLogs);
  } catch (err) {
    fb.preview = { metadataText: String(err), logsText: "" };
  }
  render();
}

async function toggleFeedbackPreview() {
  const fb = state.feedback;
  fb.previewOpen = !fb.previewOpen;
  if (fb.previewOpen) await refreshFeedbackPreview();
  else render();
}

async function submitFeedback() {
  const fb = state.feedback;
  if (fb.busy) return;
  if (!fb.text.trim() && !fb.attachments.length) {
    toast("写点内容，或加一个附件");
    return;
  }
  if (!state.live) {
    // 演示外壳没有上传通道：用一条固定编号把结果态走通，版式核对不必真发一条。
    fb.result = {
      id: "fb-demo-0001",
      uploaded: true,
      remoteId: "M-0005",
      attachmentCount: fb.attachments.length,
      error: null
    };
    fb.copied = false;
    fb.text = "";
    fb.attachments = [];
    fb.status = "";
    render();
    return;
  }

  fb.busy = true;
  fb.status = "正在打包并上传…";
  const attachmentCount = fb.attachments.length;
  render();
  try {
    const result = await bridge.feedbackSubmit(fb.kind, fb.text.trim(), fb.includeLogs);
    fb.result = { ...result, attachmentCount };
    fb.copied = false;
    fb.status = "";
    fb.text = "";
    fb.attachments = [];
    fb.includeLogs = true;
    fb.previewOpen = false;
    fb.preview = null;
    fb.kind = "bug";
    await bridge.feedbackClear().catch(() => {});
    const data = await bridge.feedbackLoad().catch(() => null);
    if (data) fb.pending = data.pending || 0;
  } catch (err) {
    fb.status = String(err);
  } finally {
    fb.busy = false;
    render();
  }
}

async function clearFeedback() {
  const fb = state.feedback;
  if (state.live) await bridge.feedbackClear().catch(() => {});
  fb.kind = "bug";
  fb.text = "";
  fb.includeLogs = true;
  fb.attachments = [];
  fb.preview = null;
  fb.previewOpen = false;
  fb.result = null;
  fb.status = "";
  render();
}

async function recoverFeedback() {
  if (!state.live) {
    toast("演示模式：不会补传");
    return;
  }
  const fb = state.feedback;
  try {
    const report = await bridge.feedbackRecover();
    // 结果卡上的「重新上传」只针对刚失败的那一条：送出去就地变成功，不把用户丢回空表单。
    const matched = report.last && fb.result && report.last.id === fb.result.id;
    if (matched && report.last.remoteId) {
      fb.result = { ...fb.result, uploaded: true, remoteId: report.last.remoteId, error: null };
      fb.copied = false;
    }
    await loadFeedback();
    if (!(matched && report.last.remoteId)) toast(`补传：成功 ${report.uploaded}，失败 ${report.failed}`);
  } catch (err) {
    toast(String(err));
  }
}

async function handleFeedbackAction(action) {
  switch (action) {
    case "fb-close":
      closeFeedback();
      break;
    case "fb-copy":
      await copyFeedbackId();
      break;
    case "fb-add":
      await addFeedbackAttachments();
      break;
    case "fb-preview":
      await toggleFeedbackPreview();
      break;
    case "fb-submit":
      await submitFeedback();
      break;
    case "fb-clear":
      await clearFeedback();
      break;
    case "fb-recover":
      await recoverFeedback();
      break;
    case "fb-reveal":
      if (state.live) await bridge.feedbackReveal().catch((err) => toast(String(err)));
      else toast("演示模式：没有目录可开");
      break;
    case "fb-reset":
      state.feedback.result = null;
      render();
      break;
    default:
      break;
  }
}

/* ── 添加共享：主窗口内弹窗 ───────────────────────────────────── */

function resetAdd() {
  addScanSeq += 1;
  state.add.busy = false;
  state.add.error = "";
  state.add.mode = "add";
  state.add.editId = null;
  state.add.scan = { busy: false, items: [], error: "", open: false };
  state.add.values = { id: "", host: "", share: "", mount: "", user: "", pass: "", interval: 60 };
}

function openAdd() {
  resetAdd();
  state.add.open = true;
  render();
}

/* 编辑连接：同一个弹窗，带出原有信息；密码留空表示不改。 */
function openEdit(id) {
  const target = (state.model.targets || []).find((t) => t.id === id);
  if (!target) return;
  state.add.busy = false;
  state.add.error = "";
  state.add.mode = "edit";
  state.add.editId = id;
  addScanSeq += 1;
  state.add.scan = { busy: false, items: [], error: "", open: false };
  state.add.values = {
    id: target.id,
    host: target.host,
    share: target.share,
    mount: target.mount,
    user: target.user || "",
    pass: "",
    interval: target.interval || 60
  };
  state.add.open = true;
  render();
}

function closeAdd() {
  if (state.add.busy) return;
  addScanSeq += 1;
  state.add.scan = { busy: false, items: [], error: "", open: false };
  state.add.open = false;
  render();
}

/* 扫描当前表单里的账号可见的共享。密码只在这次请求里用，不写进状态以外的任何地方。 */
async function scanShares() {
  const v = state.add.values;
  const host = v.host.trim();
  const user = v.user.trim();
  if (!host || !user || !v.pass) {
    state.add.scan = { busy: false, items: [], error: "先填主机、用户名和密码", open: true };
    render();
    return;
  }

  const seq = ++addScanSeq;
  state.add.scan = { busy: true, items: [], error: "", open: true };
  render();
  try {
    const items = await bridge.scanShares(host, user, v.pass);
    if (seq !== addScanSeq) return;
    state.add.scan = { busy: false, items, error: "", open: true };
  } catch (err) {
    if (seq !== addScanSeq) return;
    state.add.scan = { busy: false, items: [], error: String(err), open: true };
  }
  render();
}

function addDraft() {
  const v = state.add.values;
  const secs = String(v.interval).trim();
  return {
    id: v.id.trim(),
    host: v.host.trim(),
    share: v.share.trim(),
    mountpoint: v.mount.trim(),
    username: v.user.trim(),
    // 留空按默认 60；填 0 或负数要交给校验报错，不能被 || 悄悄改成 60。
    interval: secs === "" ? 60 : Number(secs),
    auto_mount: true
  };
}

async function submitAdd() {
  const draft = addDraft();
  if (!draft.id || !draft.host || !draft.share) {
    state.add.error = "id、主机、共享名都要填";
    render();
    return;
  }
  if (!Number.isInteger(draft.interval) || draft.interval < 10 || draft.interval > 3600) {
    state.add.error = "探测间隔要填 10 到 3600 之间的整数秒";
    render();
    return;
  }

  state.add.error = "";
  state.add.busy = true;
  render();

  const editing = state.add.mode === "edit";
  const started = Date.now();
  try {
    let result = null;
    if (state.live) {
      result = editing
        ? await bridge.updateShare(draft, state.add.values.pass)
        : await bridge.connectShare(draft, state.add.values.pass);
    } else {
      // 演示里也走满一个 QV 旋转周期，方便核对动画。
      await new Promise((resolve) => setTimeout(resolve, 1050));
      result = { mountpoint: draft.mountpoint || `/Volumes/${draft.share}`, warning: null };
    }
    const left = 900 - (Date.now() - started);
    if (left > 0) await new Promise((resolve) => setTimeout(resolve, left));

    await pull();
    state.add.open = false;
    state.add.busy = false;
    render();
    const where = result && result.mountpoint ? `，挂载到 ${result.mountpoint}` : "";
    toast(
      (result && result.warning) ||
        (state.live
          ? editing
            ? `已保存修改${where}`
            : `已添加共享${where}，正在后台连接`
          : "演示模式：不会写配置文件")
    );
  } catch (err) {
    state.add.busy = false;
    state.add.error = String(err);
    render();
  }
}

async function openFeedback() {
  state.feedback.open = true;
  state.feedback.result = null;
  state.feedback.copied = false;
  if (!state.feedback.loaded) await loadFeedback();
  else render();
}

function closeFeedback() {
  const fb = state.feedback;
  fb.open = false;
  fb.result = null;
  fb.copied = false;
  fb.previewOpen = false;
  fb.preview = null;
  fb.status = "";
  render();
}

/* 服务端编号是唯一能对上收件端那条记录的东西，放按钮里免得用户手动抄。 */
function copyText(text) {
  if (navigator.clipboard && navigator.clipboard.writeText) {
    return navigator.clipboard.writeText(text);
  }
  return new Promise((resolve, reject) => {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    if (ok) resolve();
    else reject(new Error("复制失败"));
  });
}

async function copyFeedbackId() {
  const fb = state.feedback;
  const id = fb.result && fb.result.remoteId;
  if (!id) return;
  try {
    await copyText(id);
    fb.copied = true;
    render();
  } catch (err) {
    toast("复制失败，请手动记下编号");
  }
}

/* ── 演示模式的状态推进 ───────────────────────────────────────── */

const DEMO_IDS = ["backup", "desk"];

function advanceDemo(target) {
  if (target.state === "adrift") {
    target.state = "hauling";
    target.note = "已拆下，等待服务器";
    target.next = 3;
  } else if (target.state === "hauling") {
    target.state = "moored";
    target.note = "";
    target.reason = null;
    target.latency = target.id === "desk" ? 21 : 4;
    target.fails = 0;
    target.probes += 1;
    target.next = DEMO_IDS.includes(target.id) ? 14 : null;
  } else if (target.state === "moored" && DEMO_IDS.includes(target.id)) {
    target.state = "adrift";
    target.reason = "主机不可达";
    target.fails += 1;
    target.latency = null;
    target.next = 8;
  }
}

function tickDemo() {
  SNAPSHOT.targets.forEach((target) => {
    if (typeof target.next === "number" && target.next > 0) {
      target.next -= 1;
      if (target.next === 0) advanceDemo(target);
    }
  });
}

function demoAct(action, id) {
  const target = SNAPSHOT.targets.find((t) => t.id === id);
  switch (action) {
    case "open":
      toast(`在访达中打开 ${target ? target.mount : ""}`);
      break;
    case "retry":
      target.state = "hauling";
      target.note = "正在重新挂载 · 第 1 次尝试";
      target.next = 3;
      target.fails = 0;
      break;
    case "resolve":
      target.state = "hauling";
      target.note = "凭据已更新 · 正在重连";
      target.next = 2;
      break;
    case "mount":
      target.state = "hauling";
      target.note = "正在挂载";
      target.next = 2;
      target.intent = "mounted";
      break;
    case "unmount":
      target.state = "unmoored";
      target.note = "你已卸载";
      target.next = null;
      target.intent = "unmounted";
      break;
    case "scan":
      SNAPSHOT.targets.forEach((t) => {
        if (t.state === "adrift" || t.state === "snagged") {
          t.state = "hauling";
          t.note = "正在重新挂载 · 第 1 次尝试";
          t.next = 3;
        }
      });
      toast("已全部排入探测");
      break;
    case "diagnose":
      toast("演示模式：诊断固定在这四条");
      break;
    case "config":
      toast("演示模式：看设置页里的路径");
      break;
    case "main":
      state.stage = "main";
      break;
    case "login":
      state.login = !state.login;
      toast(state.login ? "已设为登录时启动（演示）" : "已取消登录时启动（演示）");
      break;
    case "notify":
      state.notify = !state.notify;
      toast(state.notify ? "会通知状态变化（演示）" : "已关掉状态变化通知（演示）");
      break;
    case "add-shared":
      state.stage = "main";
      openAdd();
      break;
    case "add-form":
      openAdd();
      break;
    case "edit-target":
      openEdit(id);
      break;
    case "settings-back":
      state.view = "settings";
      break;
    case "disable-target":
    case "enable-target":
      toast("演示模式：不会改配置");
      break;
    default:
      break;
  }
}

async function dispatch(action, id) {
  if (action === "add-close") {
    closeAdd();
    return;
  }
  if (action === "add-submit") {
    await submitAdd();
    return;
  }
  if (action === "scan-shares") {
    await scanShares();
    return;
  }
  if (action === "pick-share") {
    state.add.values.share = id;
    addScanSeq += 1;
    state.add.scan = { busy: false, items: [], error: "", open: false };
    render();
    return;
  }
  if (action === "tb-feedback") {
    if (state.feedback.open) closeFeedback();
    else await openFeedback();
    return;
  }
  if (action === "win-min" || action === "win-close") {
    if (!state.live) return;
    const call = action === "win-min" ? bridge.windowMinimize : bridge.windowClose;
    await call().catch((err) => toast(String(err)));
    return;
  }
  if (action.startsWith("fb-")) {
    await handleFeedbackAction(action);
    return;
  }
  if (!state.live) {
    demoAct(action, id);
    await pull();
    return;
  }
  try {
    switch (action) {
      case "add-form":
        openAdd();
        return;
      case "settings-back":
        state.view = "settings";
        render();
        return;
      case "disable-target":
        await bridge.setEnabled(id, false);
        await reloadAfterWrite();
        return;
      case "enable-target":
        await bridge.setEnabled(id, true);
        await reloadAfterWrite();
        return;
      case "login": {
        const next = !state.login;
        await bridge.setLogin(next);
        state.login = next;
        toast(next ? "已设为登录时启动" : "已取消登录时启动");
        break;
      }
      case "edit-target":
        openEdit(id);
        return;
      case "notify": {
        const next = !state.model.notify;
        await bridge.setNotify(next);
        await pull();
        toast(next ? "状态变化会通知" : "已关掉状态变化通知");
        break;
      }
      case "open":
        await bridge.openTarget(id);
        toast("已在访达中打开");
        break;
      case "retry":
        await bridge.act(id, "retry");
        toast("已排入下一次探测");
        break;
      case "resolve":
        await bridge.act(id, "resolve");
        toast("已重置，等它重试");
        break;
      case "mount":
        await bridge.act(id, "mount");
        toast("已要求挂载");
        break;
      case "unmount":
        await bridge.act(id, "unmount");
        toast("已卸载，不会自动挂回");
        break;
      case "scan":
        for (const target of state.model.targets) await bridge.act(target.id, "retry");
        toast("已全部排入探测");
        break;
      case "diagnose":
        state.model.doctor = await bridge.diagnose(id || state.selected);
        render();
        return;
      case "config":
        await bridge.reveal();
        break;
      case "main":
        await bridge.showMain();
        break;
      case "add-shared":
        if (state.stage === "panel") await bridge.showMain("add");
        else openAdd();
        return;
      default:
        break;
    }
    await pull();
  } catch (err) {
    toast(String(err));
  }
}

document.addEventListener("click", (event) => {
  const tab = event.target.closest("#tabs button");
  if (tab) {
    state.stage = tab.dataset.stage;
    render();
    return;
  }

  const nav = event.target.closest("[data-view]");
  if (nav) {
    state.view = nav.dataset.view;
    if (state.view === "doctor" && state.live && !state.model.doctor) {
      dispatch("diagnose", state.selected);
    }
    if (state.view === "feedback" && !state.feedback.loaded) {
      loadFeedback();
      return;
    }
    render();
    return;
  }

  const kindBtn = event.target.closest("[data-act='fb-kind']");
  if (kindBtn) {
    event.stopPropagation();
    setFeedbackKind(kindBtn.dataset.kind);
    return;
  }

  const removeBtn = event.target.closest("[data-act='fb-remove']");
  if (removeBtn) {
    event.stopPropagation();
    removeFeedbackAttachment(removeBtn.dataset.name);
    return;
  }

  const button = event.target.closest("[data-act]");
  if (button) {
    event.stopPropagation();
    const id = button.dataset.id || state.selected;
    dispatch(button.dataset.act, id);
    return;
  }

  const row = event.target.closest(".row");
  if (row) selectTarget(row.dataset.id);
});

/* 菜单栏面板：鼠标移开就收。失焦只在点了别处时才发生，鼠标只是移开不会失焦。 */
let panelHideTimer = 0;

function cancelPanelHide() {
  if (panelHideTimer) {
    clearTimeout(panelHideTimer);
    panelHideTimer = 0;
  }
}

document.documentElement.addEventListener("mouseleave", (event) => {
  if (!state.live || state.stage !== "panel" || event.relatedTarget) return;
  cancelPanelHide();
  panelHideTimer = setTimeout(() => {
    panelHideTimer = 0;
    if (state.stage === "panel") bridge.hidePanel().catch(() => {});
  }, 300);
});

document.documentElement.addEventListener("mouseenter", cancelPanelHide);

document.addEventListener("mousedown", (event) => {
  if (!state.live || event.button !== 0) return;
  const zone = event.target.closest(".rz");
  if (!zone || !zone.dataset.rz) return;
  event.preventDefault();
  bridge.windowResize(zone.dataset.rz).catch((err) => toast(String(err)));
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && state.add.open) {
    if (state.add.scan.open) {
      addScanSeq += 1;
      state.add.scan = { busy: false, items: [], error: "", open: false };
      render();
      return;
    }
    event.preventDefault();
    closeAdd();
    return;
  }
  if (event.key === "Escape" && state.feedback.open) {
    event.preventDefault();
    closeFeedback();
    return;
  }
  if (event.key !== "Enter" && event.key !== " ") return;
  const row = event.target.closest(".row");
  if (!row || event.target.closest("button")) return;
  event.preventDefault();
  selectTarget(row.dataset.id);
});

document.addEventListener("input", (event) => {
  const target = event.target;
  const addField = target && target.closest("[data-add-field]");
  if (addField) {
    const field = addField.dataset.addField;
    state.add.values[field] = addField.value;
    if (["host", "user", "pass", "share"].includes(field)) {
      addScanSeq += 1;
      state.add.scan = { busy: false, items: [], error: "", open: false };
      const menu = document.querySelector(".add-scan-menu");
      if (menu) menu.remove();
    }
    return;
  }
  if (target && target.id === "fb-text") {
    state.feedback.text = target.value;
    scheduleFeedbackDraft();
  }
});

document.addEventListener("change", (event) => {
  const target = event.target;
  if (target && target.id === "fb-logs") {
    state.feedback.includeLogs = target.checked;
    scheduleFeedbackDraft();
    if (state.feedback.previewOpen) refreshFeedbackPreview();
  }
});

function selectTarget(id) {
  state.selected = id;
  if (state.stage === "panel") state.stage = "main";
  if (state.model) {
    state.model.selected = id;
    state.model.doctor = null;
  }
  render();
}

/* 面板让主窗口跳到某一页时改的是 hash，这里跟上。 */
window.addEventListener("hashchange", () => {
  const route = stageFromHash();
  state.stage = route.stage;
  state.view = route.view;
  if (state.view === "add") {
    state.view = "shares";
    state.add.open = true;
  }
  if (state.view === "password") state.view = "shares";
  if (state.view === "feedback") {
    state.view = "shares";
    state.feedback.open = true;
  }
  if (state.feedback.open && !state.feedback.loaded) {
    loadFeedback();
    return;
  }
  render();
});

async function boot() {
  const route = stageFromHash();
  state.stage = route.stage;
  state.view = route.view;
  if (state.view === "add") {
    state.view = "shares";
    state.add.open = true;
  }
  if (state.view === "password") state.view = "shares";
  if (state.view === "feedback") {
    state.view = "shares";
    state.feedback.open = true;
  }
  if (state.live) {
    document.body.classList.add("in-app");
    const bar = document.querySelector(".review-bar");
    if (bar) bar.remove();
    state.login = await bridge.loginState().catch(() => false);
  }

  await pull();
  render();

  // 平台类名只影响窗口外观：Windows 的无边框窗口要透明底，圆角才露得出来。
  document.body.classList.add(
    state.model && state.model.platform === "windows" ? "platform-windows" : "platform-macos"
  );

  if (state.feedback.open && !state.feedback.loaded) await loadFeedback();

  window.setInterval(async () => {
    if (!state.live) tickDemo();
    try {
      await pull();
    } catch (err) {
      toast(String(err));
    }
  }, 1000);
}

// 托盘面板的「添加共享」跳到主窗口后要能直接把浮层叫出来，见 show_main。
window.__mooringOpenAdd = openAdd;

boot();
