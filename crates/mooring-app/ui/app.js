/* 交互层：拿模型、发动作、重绘。
   应用的窗口与浏览器的演示走同一条路径，区别只在 bridge 背后是命令还是假数据。 */

const state = {
  stage: "panel",
  view: "shares",
  selected: null,
  model: null,
  /* 详情页的逐行日志按共享缓存；切换选中或刚做过动作时重取。 */
  shareLog: null,
  /* 详情卡切到完整事件日志的挂载 id；null 表示概览态。 */
  detailLogId: null,
  /* 刚切进同步页的那一轮：详情要从顶部显示，别把上次停在日志深处的滚动位置带回来。 */
  freshSyncView: false,
  /* 指针正停在哪一枚动作按钮上（键是 act:id）。展开态由这里记着，
     不只靠 :hover —— 内容区每次重建都会换掉按钮节点，只靠 :hover 的话，
     新节点会先按收起画出来、再展开一次，看上去就是闪一下。 */
  pillHover: null,
  shareLogLoading: null,
  conflict: null,
  conflictLoading: null,
  /* 诊断结果按共享缓存：轮询每秒整体换一次模型，不留一份在这里就等于没做。 */
  doctors: {},
  /* 诊断预取在途的挂载 id，避免每秒 pull 重复发请求。 */
  doctorLoading: null,
  live: bridge.live,
  /* 与后端同一个默认：首次启动就把登录自启打开，界面在这里先按"开"画，
     真实的 plist 状态由启动时的 login_state 校正。 */
  login: true,
  notify: true,
  /* 标题栏按钮样式。配置里那一项决定；macOS 始终按交通灯画，忽略它。 */
  windowControls: "traffic",
  signature: "",
  /* 外壳签名：与它相同就只换内容区，见 render() 与 shellSignature()。 */
  shellSig: "",
  /* 删除是两下：第一下把按钮换成「确认删除」，四秒不动就复位。
     不做成弹窗，是因为这一排已经够长，再盖一层反而挡住要看的信息。 */
  pendingDelete: null,
  /* 同步任务界面：卡片/详情、表单、首次预演确认与 SFTP 指纹确认的浮层状态。 */
  sync: {
    selected: null,
    detail: null,
    detailId: null,
    detailLoading: null,
    form: { open: false, editingId: null, values: null, tree: [], browse: { rel: "", items: [], error: "", loading: false }, error: "", busy: false },
    preview: null,
    hostKey: null,
    busy: false,
    pendingDelete: null
  },
  /* 锁屏。phase: open（已进入）/ setup / confirm / unlock / recover（输恢复码）
     / recovery（展示刚生成的恢复码）。
     saved 与 phase 分开记：saved 是「设过没有、几位」，设置页据它决定显示什么，
     解锁画面的格子数也来自它；phase 只表示这一刻走到了哪一步。
     recovery 是明文，只在生成的那一刻存在内存里，保存或完成之后清掉。 */
  lock: {
    phase: "open",
    length: 4,
    saved: null,
    hasRecovery: false,
    editing: false,
    resetting: false,
    recovery: "",
    recoveryInput: "",
    savedPath: "",
    digits: "",
    first: "",
    error: "",
    busy: false
  },
  add: {
    open: false,
    mode: "add",
    editId: null,
    hasPassword: false,
    busy: false,
    error: "",
    values: { id: "", host: "", share: "", mount: "", user: "", pass: "", interval: 60 },
    scan: { busy: false, items: [], error: "", open: false },
    animate: false
  },
  feedback: {
    open: false,
    loaded: false,
    kind: "bug",
    text: "",
    includeLogs: true,
    attachments: [],
    result: null,
    copied: false,
    pending: 0,
    busy: false,
    status: ""
  },
};

const slot = () => document.getElementById("slot");

/* 行拖拽的运行时状态。放这么前是因为 render() 要读 busy 标记，别让它落在暂时性死区里。 */
let rowDrag = null;
let rowDragBusy = false;
let rowDragEndedAt = 0;

/* 扫描是异步的；主机/用户/密码一改，旧请求的结果必须丢掉。 */
let addScanSeq = 0;
/* 「确认删除」这个临时态的自复位计时器。 */
let deleteTimer = null;

/* 每个窗口的角色由壳在页面脚本之前写死：面板窗口永远只画紧凑面板，主窗口永远画全界面。
   只认 hash 是不够的——hash 一变，380 宽的面板就会把整个主界面塞进来。 */
const WINDOW_STAGE =
  window.__mooringWindowStage === "main" || window.__mooringWindowStage === "panel"
    ? window.__mooringWindowStage
    : location.hash.startsWith("#main")
      ? "main"
      : "panel";

function stageFromHash() {
  const parts = location.hash.replace("#", "").split("/");
  const view = parts[1] || "shares";
  // 老书签与托盘菜单里的 #/timeline 曾指向已删的诊断页，落到共享页才有高亮和诊断预取。
  return { stage: WINDOW_STAGE, view: view === "timeline" ? "shares" : view };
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

/* 外壳签名：这些变了才需要整窗重建。导航选中项不在里面——它只换内容区。 */
function shellSignature(model) {
  return JSON.stringify({
    stage: state.stage,
    platform: model.platform,
    version: model.version,
    needs: needsAttention(model.targets),
    windowControls: state.windowControls,
    lock: state.lock.phase,
    feedback: state.feedback.open,
    add: state.add.open,
    syncOverlay: !!(
      state.sync &&
      (state.sync.form.open ||
        state.sync.preview ||
        state.sync.hostKey ||
        state.sync.webdavCert ||
        state.sync.remoteBrowse)
    )
  });
}

/* 侧栏的选中态与计数徽标就地改：重建侧栏会让悬停与过渡从零开始。 */
function patchSideNav(win, model) {
  const needs = needsAttention(model.targets);
  const addLabel = state.view === "sync" ? "添加同步" : "添加挂载";
  const pill = win.querySelector(".add-pill");
  if (pill) {
    pill.hidden = state.view !== "shares" && state.view !== "sync";
    pill.setAttribute("aria-label", addLabel);
    const text = pill.querySelector(".add-pill-text");
    if (text && text.textContent !== addLabel) text.textContent = addLabel;
  }
  win.querySelectorAll(".side-nav .nav").forEach((button) => {
    button.classList.toggle("on", button.dataset.view === state.view);
    if (button.dataset.view !== "shares") return;
    let badge = button.querySelector(".nav-badge");
    if (!needs) {
      if (badge) badge.remove();
      return;
    }
    if (!badge) {
      badge = document.createElement("i");
      badge.className = "nav-badge";
      button.appendChild(badge);
    }
    badge.textContent = String(needs);
  });
}

/* 只换内容区，外壳不动。输入类页面与浮层各有自己的焦点和动画，一律走整窗重建。 */
function patchContent(el) {
  if (state.stage !== "main" || state.lock.phase !== "open") return false;
  if (state.add.open || state.feedback.open) return false;
  if (state.sync && (state.sync.form.open || state.sync.preview || state.sync.hostKey || state.sync.webdavCert || state.sync.remoteBrowse)) return false;
  if (state.view === "add" || state.view === "password") return false;
  const win = el.querySelector(".win");
  const section = win && win.querySelector(".content");
  if (!section) return false;
  /* 重绘前记住三块滚动区的位置：列表、事件日志、详情面板本身。
     每轮巡检都会把内容区整块换掉，滚动区因此被重建：滚到下面看旧记录，
     下一次刷新就弹回顶部，一整段历史永远读不完。滚动条本身是隐藏的，
     用户只能靠内容判断位置，跳回去之后连"我滚到哪儿了"都没法重找。
     详情面板也要记：内容比面板高时是它在滚（日志区被内容撑满、自己滚不动），
     只记 .event-log 会漏掉这一种。贴底的情况单独记标记：新行追加在末尾，
     人本来就该停在最下面。 */
  const keeps = [".list", ".event-log", ".detail"]
    .map((sel) => {
      const node = section.querySelector(sel);
      if (!node) return null;
      /* 内容没撑出滚动条时不能算「贴底」：否则切到内容更短的视图（如传输日志）
         会被标成 atBottom，回到概览时反而把历史表直接滚到底。 */
      const canScroll = node.scrollHeight > node.clientHeight + 2;
      /* 日志是追加型尾部：还没撑出滚动条说明正停在最新处，之后新行把它撑满时
         要继续跟随到底，而不是停在顶部。其余容器只有真的能滚时才谈贴底。 */
      const followTail = sel === ".event-log" && !canScroll;
      const atBottom =
        followTail || (canScroll && node.scrollTop + node.clientHeight >= node.scrollHeight - 2);
      return { sel, top: node.scrollTop, atBottom };
    })
    .filter(Boolean);
  section.innerHTML = viewHTML(state.view, state.model);
  /* 刚切进同步页时跳过详情滚动恢复：上次停在历史记录深处的位置不能带进新视图。
     其余轮照旧保留，免得每秒轮询把正在读的旧记录弹回顶部。 */
  const freshSync = state.freshSyncView;
  state.freshSyncView = false;
  for (const keep of keeps) {
    if (freshSync && keep.sel === ".detail") continue;
    const node = section.querySelector(keep.sel);
    if (!node) continue;
    node.scrollTop = keep.atBottom ? node.scrollHeight : keep.top;
  }
  patchSideNav(win, state.model);
  return true;
}

function render() {
  // 拖拽与落位动画期间重建 DOM，会把正在拖的那一行和它的占位一起抹掉。
  if (rowDragBusy) return;
  const el = slot();
  if (!state.model) return;
  const key = focusKey();
  const model = state.model;
  const shell = shellSignature(model);

  if (!(shell === state.shellSig && patchContent(el))) {
    if (state.stage === "panel") el.innerHTML = panelHTML(model);
    else el.innerHTML = windowHTML(model, state.view);
    if (state.lock.phase !== "open") el.insertAdjacentHTML("beforeend", lockHTML(state.lock));
    state.shellSig = shell;
  }

  if (state.add.animate) {
    state.add.animate = false;
  }

  document.querySelectorAll("#tabs button").forEach((button) => {
    button.classList.toggle("on", button.dataset.stage === state.stage);
  });

  if (state.lock.phase !== "open") {
    lockFocus();
  } else if (key) {
    const again = el.querySelector(key);
    if (again) again.focus({ preventScroll: true });
  }
  state.signature = signatureOf(model);
}

/* 结构没变就别重绘：每秒重建一次 DOM 会把悬停和过渡一起打断。 */
function signatureOf(model) {
  // 锁屏期间只让锁自己的状态参与比对：每秒重绘会把正在输入的格子与光标一起冲掉。
  if (state.lock.phase !== "open") {
    return JSON.stringify({
      lock: state.lock.phase,
      len: state.lock.length,
      err: state.lock.error,
      busy: state.lock.busy
    });
  }
  // 表单类页面、添加/编辑弹窗与反馈浮层里有正在输入的内容，每秒重绘会把光标和文字一起冲掉。
  if (state.feedback.open || state.add.open || ["add", "password"].includes(state.view)) {
    return JSON.stringify({
      view: state.view,
      stage: state.stage,
      selected: state.selected,
      addOpen: state.add.open,
      feedbackOpen: state.feedback.open
      // 注意：不要把 login/notify 加回来。开关的视觉状态就是那个原生 checkbox，
      // 不需要重绘；一重绘，0.4s 的过渡就被掐断。
    });
  }
  if (state.sync && (state.sync.form.open || state.sync.preview || state.sync.hostKey || state.sync.webdavCert || state.sync.remoteBrowse)) {
    return JSON.stringify({
      view: state.view,
      stage: state.stage,
      syncForm: state.sync.form.open,
      syncBusy: state.sync.form.busy || state.sync.busy,
      syncPreview: !!state.sync.preview,
      syncHostKey: !!state.sync.hostKey,
      syncHostKeyScanned: state.sync.hostKey ? state.sync.hostKey.scanned : false,
      syncWebdavCert: !!state.sync.webdavCert,
      syncRemoteBrowse: !!state.sync.remoteBrowse
    });
  }
  const syncSig =
    state.view === "sync" && model.sync
      ? model.sync.tasks.map((t) => [
          t.id,
          t.backend,
          t.mode,
          t.host,
          t.path,
          t.trigger,
          t.host_keys_ready,
          t.realtime_unavailable,
          t.progress ? [t.progress.state, t.progress.bytes, t.progress.total_bytes, t.progress.at_ms, t.progress.failures.length] : null
        ])
      : "";
  return JSON.stringify({
    sync: syncSig,
    syncSelected: state.sync ? state.sync.selected : null,
    syncDetail: state.sync && state.sync.detail
      ? [
          state.sync.detail.history.length,
          state.detailLogId ? state.sync.detail.log_total || state.sync.detail.logs.length : 0,
          state.sync.detail.conflict_groups.length
        ]
      : null,
    degraded: model.degraded,
    view: state.view,
    stage: state.stage,
    selected: model.selected,
    // sub 与 meter 不进签名：它们跟着「离下次探测还有几秒」每秒都变，
    // 放进来就等于每秒整块重建一次内容区——悬停中的按钮被换掉、动画从头再来，
    // 看上去就是一直在抖。这两个字段由 patchLive 就地改写。
    // 行里的延迟文字由 patchLive 就地改写，不拿它触发重建。
    rows: model.targets.map((t) => [t.id, t.state]),
    doctor: model.doctor ? model.doctor.steps.map((s) => s.result).join("") : "",
    login: model.login,
    notify: model.notify
  });
}

function patchLive() {
  const model = state.model;
  document.querySelectorAll(".row[data-id]").forEach((row) => {
    const target = model.targets.find((t) => t.id === row.dataset.id);
    const sub = row.querySelector(".row-sub");
    if (!target || !sub) return;
    // 卡片副行是「地址｜共享名」两段结构，整段一起重写才留得住分隔线；
    // 只改最后一段会在下次整页重绘时又长回来，看上去就是小字在跳。
    if (sub.classList.contains("row-sub-meta")) sub.innerHTML = rowMetaHTML(target);
    else sub.textContent = target.sub;
    const fill = row.querySelector(".meter > i");
    if (fill) fill.style.width = `${Math.max(0, Math.min(100, target.meter))}%`;
  });
  const note = document.querySelector(".panel-foot-note");
  if (note && model.uptime !== null) {
    note.textContent = `进程已运行 ${model.uptime} 秒 · 每 ${model.interval || 60} 秒探测`;
  }
  if (typeof syncPatchPreviewLive === "function") syncPatchPreviewLive();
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
  state.model.shareLog =
    state.shareLog && state.shareLog.id === state.selected ? state.shareLog.rows : [];
  if (state.selected && (!state.shareLog || state.shareLog.id !== state.selected)) {
    loadShareLog(state.selected);
  }
  const active = (state.model.targets || []).find((target) => target.id === state.selected);
  const needsConflict = active && active.state === "snagged" && active.lastMount === "credential-conflict";
  if (needsConflict && (!state.conflict || state.conflict.id !== state.selected)) {
    loadConflict(state.selected);
  }
  state.model.conflict =
    state.conflict && state.conflict.id === state.selected ? state.conflict.sessions : null;
  // 诊断结果只在「同一个共享、同一个状态」下还算数：状态变了就得重新诊断，
  // 否则页面上会留着一份和当前事实对不上的结论。
  const cached = state.doctors[state.selected];
  state.model.doctor = cached && cached.state === stateOf(state.selected) ? cached.view : null;
  // 初始选中的共享由 model 直接带出、没走 selectTarget，概览四步自检会停在「正在诊断…」；
  // 这里补一次预取，命中缓存时 ensureDoctor 自己会跳过。
  if (state.view === "shares" && state.selected) ensureDoctor(state.selected);

  state.model.login = state.login;
  if (!state.live) {
    state.model.notify = state.notify;
  }
  if (state.live && state.view === "sync") {
    await refreshSyncSnapshot();
    state.model.syncSelected = state.sync.selected;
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

/* 删除的回执。删配置一定会成功，卷卸没卸掉是另一件事：
   卸载失败只说清「卷还在、去访达推一下」，不能把删除本身报成失败。 */
function removalToast(warning) {
  if (!warning) return "已删除这条挂载";
  return warning === "timeout"
    ? "已删除挂载，但卸载 15 秒没完成，卷可能还在；过一会儿在访达里推一下"
    : "已删除挂载，但卷没卸掉（还有程序在用它）；在访达里推出即可";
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
  await ingestFeedbackPaths(paths);
}

/* 附件入库的两条来源：系统选择器与拖放给出真实路径；粘贴给的是内存里的字节。
   两条都要过同一套上限，不然「拖进来 9 个」会绕过「最多 8 个」。 */
const FEEDBACK_MAX_ATTACHMENTS = 8;
const FEEDBACK_MAX_BYTES = 50 * 1024 * 1024;

function feedbackSlots() {
  return FEEDBACK_MAX_ATTACHMENTS - state.feedback.attachments.length;
}

function feedbackTook(added) {
  if (!added) return;
  saveFeedbackDraftNow();
  render();
}

async function ingestFeedbackPaths(paths) {
  if (!paths.length) return;
  const slots = feedbackSlots();
  if (slots <= 0) {
    toast(`最多 ${FEEDBACK_MAX_ATTACHMENTS} 个附件`);
    return;
  }
  let added = 0;
  for (const path of paths.slice(0, slots)) {
    try {
      state.feedback.attachments.push(await bridge.feedbackAdd(path));
      added += 1;
    } catch (err) {
      toast(String(err));
    }
  }
  feedbackTook(added);
}

/* 粘贴板上只有图时，网页拿不到路径；把字节交给后端落成草稿附件。 */
const PASTE_IMAGE_TYPES = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/jpg": "jpg",
  "image/webp": "webp",
  "image/gif": "gif",
  "image/bmp": "bmp",
  "image/heic": "heic"
};

function pastedFileName(file) {
  const given = (file.name || "").trim();
  const named = /^[^/\\]+\.([a-z0-9]{1,5})$/i.exec(given);
  if (named && PASTE_IMAGE_TYPES[file.type]) return given;
  const ext = PASTE_IMAGE_TYPES[file.type];
  if (!ext) return null;
  const now = new Date();
  const two = (n) => String(n).padStart(2, "0");
  const stamp =
    `${now.getFullYear()}${two(now.getMonth() + 1)}${two(now.getDate())}` +
    `-${two(now.getHours())}${two(now.getMinutes())}${two(now.getSeconds())}`;
  return `截图-${stamp}.${ext}`;
}

function fileAsBase64(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(`读不到 ${file.name || "这张图"}`));
    reader.onload = () => {
      const url = String(reader.result || "");
      const comma = url.indexOf(",");
      if (comma < 0) reject(new Error("这张图读出来是空的"));
      else resolve(url.slice(comma + 1));
    };
    reader.readAsDataURL(file);
  });
}

async function ingestPastedFiles(files) {
  if (!state.live) {
    toast("演示模式：不会添加附件");
    return;
  }
  const slots = feedbackSlots();
  if (slots <= 0) {
    toast(`最多 ${FEEDBACK_MAX_ATTACHMENTS} 个附件`);
    return;
  }
  let added = 0;
  for (const file of files.slice(0, slots)) {
    const name = pastedFileName(file);
    if (!name) {
      toast("这种格式贴不进来，另存成 PNG 再拖进来");
      continue;
    }
    if (file.size === 0) {
      toast(`${name} 是空文件`);
      continue;
    }
    if (file.size > FEEDBACK_MAX_BYTES) {
      toast(`${name} 超过单个附件上限`);
      continue;
    }
    try {
      const data = await fileAsBase64(file);
      state.feedback.attachments.push(await bridge.feedbackAddBytes(name, data));
      added += 1;
    } catch (err) {
      toast(String(err));
    }
  }
  feedbackTook(added);
}

/* 粘贴板里既有文字又有图时，文字优先——从 Word 里选一段话常常连带一张位图。 */
function pastedImages(data) {
  const out = [];
  if (data.files && data.files.length) {
    for (const file of data.files) out.push(file);
  } else if (data.items) {
    for (const item of data.items) {
      if (item.kind !== "file") continue;
      const file = item.getAsFile();
      if (file) out.push(file);
    }
  }
  return out;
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

/* 上一次添加时填的连接参数。放在本机：换台机器不该继承，重装也不该带走。
   密码不进来——它只认凭据文件；这里记的是主机、账号、探测间隔。
   读不到就退回配置里最后一条目标，至少不是一张全空的表。 */
const ADD_MEMORY_KEY = "mooring.add.last";

function lastAddMemory() {
  try {
    const raw = JSON.parse(localStorage.getItem(ADD_MEMORY_KEY) || "null");
    if (raw && typeof raw.host === "string" && raw.host.trim()) return raw;
  } catch (err) {
    /* 存坏了就当没存过，不要因为一条偏好把添加页卡住。 */
  }
  const targets = (state.model && state.model.targets) || [];
  const last = targets[targets.length - 1];
  return last
    ? { host: last.host, user: last.user || "", interval: last.interval || 60 }
    : {};
}

function rememberAdd(draft) {
  try {
    localStorage.setItem(
      ADD_MEMORY_KEY,
      JSON.stringify({
        host: draft.host,
        user: draft.username,
        interval: draft.interval
      })
    );
  } catch (err) {
    /* 记不住只影响下次预填，不影响这次已经写好的配置。 */
  }
}

function resetAdd() {
  addScanSeq += 1;
  /* 再次加挂载时保留上次填过的连接参数：同一台 NAS 加第二个共享，
     主机、账号、间隔都要重打一遍才叫折磨。只清四样，它们每次都不一样：
     标识、显示名称、共享名称、盘符——留着任意一个都会挂到错的地方。 */
  const live = state.add.values || {};
  const prev = live.host ? live : lastAddMemory();
  state.add.busy = false;
  state.add.error = "";
  state.add.mode = "add";
  state.add.editId = null;
  state.add.hasPassword = false;
  state.add.scan = { busy: false, items: [], error: "", open: false };
  state.add.animate = false;
  state.add.values = {
    id: "",
    name: "",
    host: prev.host || "",
    share: "",
    mount: "",
    user: prev.user || "",
    // 掩码是「已保存」的占位，不是密码本身：带到新表单里会显示成八个点，
    // 但既不能用来连接，也不该让用户以为已经填过。
    pass: live.pass === PASSWORD_MASK ? "" : live.pass || "",
    interval: prev.interval || 60
  };
}

function openAdd() {
  resetAdd();
  state.add.open = true;
  state.add.animate = true;
  render();
  // 这台主机存过密码就回填掩码：再填一次是重复劳动，掩码本身就是「已保存」。
  syncSavedPassword();
}

/* 编辑连接：同一个弹窗，带出原有信息；密码留空表示不改。 */
/* 主机存过密码时，把掩码填回密码框并记下 hasPassword。
   加第二个共享、或从编辑页退出来再加，都不该再让人重打一遍。 */
let savedPasswordSeq = 0;
async function syncSavedPassword() {
  const seq = ++savedPasswordSeq;
  const host = (state.add.values.host || "").trim();
  if (!host || !state.live) return;
  let hosts = [];
  try {
    hosts = await bridge.passwordHosts();
  } catch (err) {
    return;
  }
  if (seq !== savedPasswordSeq || !state.add.open || state.add.values.host.trim() !== host) return;
  const saved = hosts.some((item) => item.toLowerCase() === host.toLowerCase());
  state.add.hasPassword = saved;
  if (saved && !state.add.values.pass) state.add.values.pass = PASSWORD_MASK;
  if (!saved && state.add.values.pass === PASSWORD_MASK) state.add.values.pass = "";
  render();
}

function openEdit(id) {
  const target = (state.model.targets || []).find((t) => t.id === id);
  if (!target) return;
  state.add.busy = false;
  state.add.error = "";
  state.add.mode = "edit";
  state.add.editId = id;
  state.add.hasPassword = false;
  addScanSeq += 1;
  state.add.scan = { busy: false, items: [], error: "", open: false };
  state.add.values = {
    id: target.id,
    name: target.name || "",
    host: target.host,
    share: target.share,
    mount: target.mount,
    user: target.user || "",
    pass: "",
    interval: target.interval || 60
  };
  state.add.open = true;
  state.add.animate = true;
  render();

  // 演示态没有凭据库，假定都存过；应用里按凭据文件里的主机表判断。
  if (!state.live) {
    state.add.hasPassword = true;
    state.add.values.pass = PASSWORD_MASK;
    render();
    return;
  }

  // 已存过密码就把掩码填回框里。明文从不下发，这串只是「已保存」的占位；
  // 原样提交时按「留空」处理，不会把占位写成新密码。
  bridge
    .passwordHosts()
    .then((hosts) => {
      if (!state.add.open || state.add.editId !== id || state.add.mode !== "edit") return;
      const saved = (hosts || []).some((host) => host.toLowerCase() === target.host.toLowerCase());
      if (!saved) return;
      state.add.hasPassword = true;
      if (!state.add.values.pass) state.add.values.pass = PASSWORD_MASK;
      render();
    })
    .catch(() => {});
}

function closeAdd() {
  if (state.add.busy) return;
  addScanSeq += 1;
  state.add.scan = { busy: false, items: [], error: "", open: false };
  state.add.animate = false;
  state.add.open = false;
  render();
}

/* 扫描当前表单里的账号可见的共享。密码只在这次请求里用，不写进状态以外的任何地方。 */
async function scanShares() {
  const v = state.add.values;
  const host = v.host.trim();
  const user = v.user.trim();
  // 扫描要真密码；掩码只是占位。存过密码时发空串，后端从凭据文件里取，
  // 明文不必再回到界面。
  let pass = v.pass === PASSWORD_MASK ? "" : v.pass;
  if (!pass && !state.add.hasPassword) {
    await syncSavedPassword();
    pass = state.add.values.pass === PASSWORD_MASK ? "" : state.add.values.pass;
  }
  if (!host || !user || (!pass && !state.add.hasPassword)) {
    state.add.scan = { busy: false, items: [], error: "先填主机、用户名和密码", open: true };
    render();
    return;
  }

  const seq = ++addScanSeq;
  state.add.scan = { busy: true, items: [], error: "", open: true };
  render();
  try {
    const items = await bridge.scanShares(host, user, pass);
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
    // 条目名不再让人填：它就是共享名。编辑时沿用原来的键，改名不影响已有意图与选中态。
    id: v.id || uniqueId(v.share.trim()),
    // 显示名空着就不写：卡片标题回落到共享名，配置文件里也不留空字段。
    name: v.name.trim(),
    host: v.host.trim(),
    share: v.share.trim(),
    mountpoint: v.mount.trim(),
    username: v.user.trim(),
    // 留空按默认 60；填 0 或负数要交给校验报错，不能被 || 悄悄改成 60。
    interval: secs === "" ? 60 : Number(secs),
    auto_mount: true
  };
}

// 用共享名当条目名；撞名时加后缀。内部键要唯一，用户不该为此操心。
function uniqueId(share) {
  const base = share || "share";
  const taken = new Set((state.model.targets || []).map((t) => t.id));
  if (!taken.has(base)) return base;
  for (let n = 2; n < 100; n += 1) {
    if (!taken.has(`${base}-${n}`)) return `${base}-${n}`;
  }
  return `${base}-${Date.now()}`;
}

async function submitAdd() {
  const draft = addDraft();
  if (!draft.host || !draft.share) {
    state.add.error = "主机和共享名都要填";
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
  // 掩码两种模式都按「没填」处理：编辑时沿用已存密码，新增时没得沿用，
  // 更不能把这八个点当成新密码写进凭据。
  const pass = state.add.values.pass === PASSWORD_MASK ? "" : state.add.values.pass;
  const started = Date.now();
  try {
    let result = null;
    if (state.live) {
      result = editing
        ? await bridge.updateShare(draft, pass)
        : await bridge.connectShare(draft, pass);
    } else {
      // 演示里也走满一个 QV 旋转周期，方便核对动画。
      await new Promise((resolve) => setTimeout(resolve, 1050));
      result = { mountpoint: draft.mountpoint || `/Volumes/${draft.share}`, warning: null };
    }
    const left = 900 - (Date.now() - started);
    if (left > 0) await new Promise((resolve) => setTimeout(resolve, left));

    if (!editing) rememberAdd(draft);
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
  /* 把光标直接放进正文框：打开就是为了写，再多一步点击是白费。 */
  const text = document.getElementById("fb-text");
  if (text) {
    text.focus({ preventScroll: true });
    const end = text.value.length;
    text.setSelectionRange(end, end);
  }
}

function closeFeedback() {
  const fb = state.feedback;
  fb.open = false;
  fb.result = null;
  fb.copied = false;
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
    case "config":
      toast("演示模式：看设置页里的路径");
      break;
    case "main":
      // 演示态下不换 stage：面板窗口换成主界面就等于把整个应用塞进 380 宽的弹层。
      if (WINDOW_STAGE === "main") state.stage = "main";
      else toast("演示模式：主窗口在「主窗口」标签里");
      break;
    case "add-shared":
      // 演示态的面板也不换成主界面；真实应用里这一步走 show_main("add")。
      if (WINDOW_STAGE === "main") {
        state.stage = "main";
        openAdd();
      } else {
        toast("演示模式：主窗口在「主窗口」标签里");
      }
      break;
    case "add-form":
      openAdd();
      break;
    case "edit-target":
      openEdit(id);
      break;
    case "settings-back":
      state.view = "settings";
      render();
      break;
    case "delete-target":
      toast("演示模式：不会删配置");
      break;
    case "disable-target":
    case "enable-target":
      toast("演示模式：不会改配置");
      break;
    default:
      break;
  }
}

/* 锁屏。它只是界面锁：巡检照跑，配置一处不动，解开就回到原来的界面。
   恢复码是第二把钥匙，忘了密码时用它重设；它跟 4/6 位密码不是一回事。 */
function lockFocus() {
  const field = document.querySelector(".lock-field");
  if (field) {
    field.focus({ preventScroll: true });
    const end = field.value.length;
    field.setSelectionRange(end, end);
    return;
  }
  const input = document.querySelector(".lock-input");
  if (input) input.focus({ preventScroll: true });
}

/* 放弃当前这一步：回到进入这条路之前的界面。
   - 从设置页开始的设置流程 → 回界面
   - 解锁页点「忘记密码」进来的 → 回解锁页（不能顺手把锁解开）
   - 已经看到恢复码 → 没有退路，那串码丢了就再也没了 */
function cancelLockSetup() {
  const lock = state.lock;
  if (lock.phase === "unlock" || lock.phase === "recovery") return;
  if (lock.phase === "recover") {
    lock.phase = "unlock";
  } else if (lock.resetting) {
    lock.phase = "recover";
  } else {
    lock.phase = "open";
  }
  lock.resetting = false;
  lock.editing = false;
  lock.digits = "";
  lock.first = "";
  lock.error = "";
  render();
}

/* 只改格子与按钮，不重建 DOM：输入一半被重绘会把光标和已输入的内容一起冲掉。 */
function paintLockBoxes() {
  const lock = state.lock;
  document.querySelectorAll(".lock-box").forEach((box, index) => {
    box.classList.toggle("is-filled", index < lock.digits.length);
    // 输入框是透明的，没有可见光标；「下一位」这一格把边框提亮一档当光标用。
    box.classList.toggle("is-next", index === lock.digits.length);
  });
  const submit = document.querySelector('[data-act="lock-submit"]');
  if (submit) submit.disabled = lock.busy || lock.digits.length !== lock.length;
}

async function submitLock() {
  const lock = state.lock;
  if (lock.busy || lock.digits.length !== lock.length) return;

  if (lock.phase === "setup") {
    lock.first = lock.digits;
    lock.digits = "";
    lock.error = "";
    lock.phase = "confirm";
    render();
    return;
  }

  if (lock.phase === "confirm") {
    if (lock.digits !== lock.first) {
      lock.first = "";
      lock.digits = "";
      lock.error = "两次输入不一致，重新设置";
      lock.phase = "setup";
      render();
      return;
    }
    lock.busy = true;
    const code = lock.digits;
    const recovery = lock.recoveryInput;
    const resetting = lock.resetting;
    try {
      const result = resetting
        ? await bridge.resetLock(recovery, code)
        : await bridge.setLock(code);
      lock.saved = result.length;
      lock.length = result.length;
      lock.editing = false;
      lock.resetting = false;
      lock.first = "";
      lock.digits = "";
      lock.error = "";
      lock.busy = false;
      // 新生成的恢复码只在内存里存在这一会儿：先摆出来，再问用户往哪存。
      lock.recovery = result.recovery;
      lock.savedPath = "";
      lock.phase = "recovery";
      if (state.live) {
        state.lock.hasRecovery = true;
      }
      render();
      window.setTimeout(saveRecoveryToFile, 120);
    } catch (err) {
      lock.busy = false;
      lock.digits = "";
      lock.first = "";
      lock.error = String(err);
      if (resetting) {
        // 恢复码没过：退回输码那一步。让人对着一个已经失效的「设新密码」继续没有意义。
        lock.phase = "recover";
        lock.resetting = false;
      }
      render();
    }
    return;
  }

  if (lock.phase === "unlock") {
    lock.busy = true;
    let ok = false;
    try {
      ok = await bridge.checkLock(lock.digits);
    } catch (err) {
      lock.error = "读不到锁屏设置，重新输一次";
    }
    lock.busy = false;
    if (ok) {
      lock.phase = "open";
      lock.digits = "";
      lock.error = "";
      render();
      // 进入窗口就把全部共享重检一遍：在线的跳过，没挂的补挂。
      bridge.recheck().catch(() => {});
      return;
    }
    lock.digits = "";
    if (!lock.error) lock.error = "密码不对";
    render();
  }
}

/* 另一个窗口把锁解开了。跟着进去，并把这一窗的锁屏残料清掉——
   否则面板上还留着上一次输错的提示与没输完的格子。 */
function unlockedByOtherWindow() {
  if (state.lock.phase === "open") return;
  state.lock.phase = "open";
  state.lock.busy = false;
  state.lock.digits = "";
  state.lock.first = "";
  state.lock.error = "";
  render();
}

/* 恢复码是 16 个 Crockford base32 字符。这里只验「形状」：位数对不对、
   有没有字母表外的字符。真正的校验在重设那一步，与写新密码同一次完成。 */
const RECOVERY_SHAPE = /^[0-9A-HJKMNP-TV-Z]{16}$/;

function normalizeRecoveryInput(text) {
  const cleaned = String(text || "")
    .toUpperCase()
    .replace(/[-\s]/g, "")
    .replace(/O/g, "0")
    .replace(/[IL]/g, "1");
  return RECOVERY_SHAPE.test(cleaned) ? cleaned : null;
}

/* 输码这一步只把格式收好，然后进「设新密码」；两步都过了才真正写盘。 */
async function submitRecovery() {
  const lock = state.lock;
  if (lock.busy) return;
  const normalized = normalizeRecoveryInput(lock.recoveryInput);
  if (!normalized) {
    lock.error = "恢复码是 16 位。抄写的空格和连字符无所谓。";
    render();
    return;
  }
  lock.recoveryInput = normalized;
  lock.resetting = true;
  lock.phase = "setup";
  lock.digits = "";
  lock.first = "";
  lock.error = "";
  render();
}

/* 恢复码的文本：带生成时间与用途说明。取消保存也没关系——码还在界面上，能抄。 */
function recoveryFileText(code) {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const stamp = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(now.getMinutes())}`;
  return [
    "Mooring 启动密码恢复码",
    `生成时间：${stamp}`,
    "",
    code,
    "",
    "用于重设 Mooring 的启动密码：启动时点「忘记密码」，输入它即可。",
    "不要放进同步盘，也不要发给别人。重新设置密码后，恢复码失效"
  ].join("\n");
}

/* 弹保存对话框。取消不报错——码已经在屏幕上了。 */
async function saveRecoveryToFile() {
  const lock = state.lock;
  if (lock.phase !== "recovery" || !lock.recovery) return;
  if (!state.live) {
    toast("演示模式：不会弹保存对话框");
    return;
  }
  try {
    const path = await bridge.saveRecovery(recoveryFileText(lock.recovery));
    if (!path) return;
    lock.savedPath = path;
    render();
  } catch (err) {
    toast(String(err));
  }
}

/* 关掉启动密码：删掉那份摘要文件。删不掉要如实报错——静默失败会让人以为
   关掉了，下次启动却仍停在输入框上，那比报一个错更难解释。 */
async function clearLock() {
  if (!state.live) {
    state.lock.saved = null;
    state.lock.hasRecovery = false;
    state.lock.editing = false;
    render();
    toast("演示模式：不会写文件");
    return;
  }
  try {
    await bridge.clearLock();
    state.lock.saved = null;
    state.lock.hasRecovery = false;
    state.lock.editing = false;
    render();
    toast("启动密码已关闭，下次打开不再询问");
  } catch (err) {
    toast(String(err));
  }
}

/* 锁屏的输入走一个看不见的 input：键盘、粘贴、输入法都能用，格子只负责显示几位。
   恢复码走另一个可见文本框，内容原样记下来，格式到提交时才收。 */
document.addEventListener("input", (event) => {
  const input = event.target;
  if (!input.classList) return;
  if (input.classList.contains("lock-field")) {
    state.lock.recoveryInput = input.value;
    if (state.lock.error) {
      state.lock.error = "";
      const note = document.querySelector(".lock-err");
      if (note) note.textContent = "";
    }
    return;
  }
  if (!input.classList.contains("lock-input")) return;
  const lock = state.lock;
  const digits = input.value.replace(/\D/g, "").slice(0, lock.length);
  input.value = digits;
  lock.digits = digits;
  if (lock.error) {
    lock.error = "";
    const note = document.querySelector(".lock-err");
    if (note) note.textContent = "";
  }
  paintLockBoxes();
  // 解锁时输满就提交；设置与确认留给「下一步」，填错一位还能回头改。
  if (lock.phase === "unlock" && digits.length === lock.length) submitLock();
});

document.addEventListener("keydown", (event) => {
  if (state.lock.phase === "open") return;
  // 恢复码那一屏与展示恢复码那一屏都不能用 Esc 退掉：前者退到解锁页，
  // 后者退掉就把唯一一次显示的码丢了。
  if (
    event.key === "Escape" &&
    state.lock.phase !== "unlock" &&
    state.lock.phase !== "recovery"
  ) {
    event.preventDefault();
    cancelLockSetup();
    return;
  }
  if (event.key !== "Enter") return;
  if (event.target.classList && event.target.classList.contains("lock-field")) {
    event.preventDefault();
    submitRecovery();
    return;
  }
  if (event.target.classList && event.target.classList.contains("lock-input")) {
    event.preventDefault();
    submitLock();
  }
});

/* 点哪里都把焦点还给输入框：锁屏上没有别处可点。
   preventDefault 不能省——点击的默认行为会把焦点移到 body，同一帧里又把刚给
   出去的焦点抢走，用户看到的就是「点了没反应、打不了字」。 */
document.addEventListener("pointerdown", (event) => {
  if (state.lock.phase === "open") return;
  if (event.target.closest && event.target.closest("[data-act]")) return;
  event.preventDefault();
  lockFocus();
});

/* 运行中的任务打开传输日志时，先落到最新一条（文件顺序的末尾）；
   用户随后往上翻看旧记录则保位置，不回拉。 */
function syncScrollLogToLatest() {
  const id = state.detailLogId;
  const task = id && typeof syncTaskOf === "function" ? syncTaskOf(id) : null;
  const progress = task && task.progress;
  const live = progress && ["running", "dry_run", "retrying"].indexOf(progress.state) >= 0;
  if (!live) return;
  const detail = document.querySelector(".detail-log");
  const log = detail && detail.querySelector(".event-log");
  if (log) log.scrollTop = log.scrollHeight;
  if (detail) detail.scrollTop = detail.scrollHeight;
}

async function dispatch(action, id) {
  if (action === "sync-detail-log") {
    state.detailLogId = id || (state.sync && state.sync.selected) || null;
    render();
    syncScrollLogToLatest();
    return;
  }
  if (action === "sync-detail-back") {
    state.detailLogId = null;
    /* 传输日志滚过整张卡时，返回概览必须从顶部开始，不能把日志的滚动位置带过去。 */
    state.freshSyncView = true;
    render();
    return;
  }
  if (action.startsWith("sync-")) {
    if (!state.live) {
      toast("演示数据不支持同步操作");
      return;
    }
    await handleSyncAction(action, id);
    return;
  }
  if (action === "detail-log") {
    state.detailLogId = id || state.selected;
    render();
    return;
  }
  if (action === "detail-back") {
    state.detailLogId = null;
    render();
    return;
  }
  if (action === "lock-edit") {
    state.lock.editing = true;
    state.lock.error = "";
    render();
    return;
  }
  if (action === "lock-length") {
    state.lock.length = id === "6" ? 6 : 4;
    state.lock.editing = false;
    state.lock.resetting = false;
    state.lock.recoveryInput = "";
    state.lock.phase = "setup";
    state.lock.digits = "";
    state.lock.first = "";
    state.lock.error = "";
    render();
    return;
  }
  if (action === "lock-cancel") {
    cancelLockSetup();
    return;
  }
  if (action === "lock-forgot") {
    state.lock.phase = "recover";
    state.lock.recoveryInput = "";
    state.lock.error = "";
    render();
    return;
  }
  if (action === "lock-recover") {
    await submitRecovery();
    return;
  }
  if (action === "lock-save") {
    await saveRecoveryToFile();
    return;
  }
  if (action === "lock-done") {
    state.lock.phase = "open";
    state.lock.recovery = "";
    state.lock.recoveryInput = "";
    state.lock.savedPath = "";
    state.lock.resetting = false;
    state.lock.error = "";
    render();
    return;
  }
  if (action === "lock-off") {
    await clearLock();
    return;
  }
  if (action === "lock-submit") {
    await submitLock();
    return;
  }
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
  if (action === "tb-add") {
    if (state.view === "sync") {
      if (!state.live) {
        toast("演示数据不支持同步操作");
        return;
      }
      if (!(state.sync && state.sync.form.open)) await handleSyncAction("sync-new", null);
      return;
    }
    /* 已经在加共享时再点不加一遍：openAdd 会 resetAdd，把这个还没提交的表单清空。 */
    if (!state.add.open) openAdd();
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
      case "delete-target": {
        if (state.pendingDelete !== id) {
          state.pendingDelete = id;
          render();
          clearTimeout(deleteTimer);
          deleteTimer = setTimeout(() => {
            state.pendingDelete = null;
            render();
          }, 4000);
          return;
        }
        clearTimeout(deleteTimer);
        state.pendingDelete = null;
        // 后端删完已经重载过一遍：这里不再补一次。删掉最后一条时配置里是空列表，
        // 再重载会被当成坏配置，界面就会报「已删除，但没能重新加载」。
        const left = await bridge.removeTarget(id);
        toast(removalToast(left));
        state.selected = null;
        await pull();
        return;
      }
      case "disable-target":
        await bridge.setEnabled(id, false);
        await reloadAfterWrite();
        return;
      case "enable-target":
        await bridge.setEnabled(id, true);
        await reloadAfterWrite();
        return;
      case "edit-target":
        openEdit(id);
        return;
      case "open":
        await bridge.openTarget(id);
        toast("已在访达中打开");
        break;
      case "retry":
        await bridge.act(id, "retry");
        loadShareLog(id || state.selected);
        toast("已排入下一次探测");
        break;
      case "resolve":
        await bridge.act(id, "resolve");
        loadShareLog(id || state.selected);
        toast("已重置，等它重试");
        break;
      case "mount":
        await bridge.act(id, "mount");
        loadShareLog(id || state.selected);
        toast("已要求挂载");
        break;
      case "unmount":
        await bridge.act(id, "unmount");
        loadShareLog(id || state.selected);
        toast("已卸载，不会自动挂回");
        break;
      case "scan":
        for (const target of state.model.targets) await bridge.act(target.id, "retry");
        toast("已全部排入探测");
        break;
      case "copy-share-log": {
        const rows = (state.shareLog && state.shareLog.id === state.selected && state.shareLog.rows) || [];
        if (!rows.length) {
          toast("还没有可复制的事件");
          break;
        }
        const text = rows.map((row) => `${logStamp(row.at)}  ${row.text}`).join("\n");
        try {
          await copyText(text);
          toast("事件日志已复制");
        } catch (err) {
          toast("复制失败");
        }
        break;
      }
      case "disconnect-conflict": {
        const targetId = id || state.selected;
        try {
          const cleared = await bridge.clearHostSessions(targetId);
          const users = [...new Set(cleared.map((session) => session.user).filter(Boolean))];
          toast(
            cleared.length
              ? `已请求断开 ${cleared.length} 条连接${users.length ? `（${users.join("、")}）` : ""}，正在重试`
              : "这台服务器没有可断开的连接，已排入重试"
          );
          state.conflict = null;
          await pull();
        } catch (err) {
          toast(String(err));
        }
        break;
      }
      case "open-release":
        await bridge.openRelease();
        toast("已在浏览器打开发布页");
        break;
      case "open-repo":
        await bridge.openRepo();
        toast("已在浏览器打开源码页");
        break;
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

/* 反馈框里的粘贴：文字优先，只有「剪贴板里没有文字、却有图」才当附件。
   拦掉默认行为，否则 WebView 会把这张图当成一段无法插入的内容，什么都不发生。 */
document.addEventListener("paste", (event) => {
  const box = event.target.closest && event.target.closest("#fb-text");
  if (!box || !state.feedback.open) return;
  const data = event.clipboardData;
  if (!data || data.getData("text/plain")) return;
  const files = pastedImages(data);
  if (!files.length) return;
  event.preventDefault();
  ingestPastedFiles(files);
});

/* 拖放走 Tauri 的原生事件：它带真实路径，不受 WebView 拦下 HTML5 拖放的影响。
   反馈浮层开着就认这一次拖入——弹层盖住整窗，落在哪里都是想放进反馈里。 */
function watchFileDrops() {
  const api = window.__TAURI__ && window.__TAURI__.webview;
  if (!state.live || !api || !api.getCurrentWebview) return;
  api
    .getCurrentWebview()
    .onDragDropEvent((event) => {
      const payload = event.payload || {};
      if (payload.type !== "drop" || !payload.paths || !payload.paths.length) return;
      if (!state.feedback.open) return;
      ingestFeedbackPaths(payload.paths);
    })
    .catch(() => {});
}

/* 共享行拖拽排序：只认左缘那颗六点手柄，按住它拖动才换位；点行本身仍是选中。
   拖动时原行留在原位当占位（不可见、占着高度），克隆体跟着指针走；
   指针越过某行中线时占位换位，其余行用 transform 补间滑过去，所以有弹性。
   几何一律用"静止位置"：每换一次位按行高平移缓存的中点，不在每帧读布局。 */
const ROW_DRAG_SLOP = 4;
const ROW_DRAG_FOLLOW = 0.34;
const ROW_SLIDE_MS = 190;
const ROW_SLIDE_EASE = "cubic-bezier(.22,.9,.24,1.16)";

function rowOrderNow() {
  return [...document.querySelectorAll(".list .row-wrap .row")].map(
    (row) => row.dataset.syncId || row.dataset.id
  );
}

function cancelRowDrag() {
  if (!rowDrag) return;
  window.clearTimeout(rowDrag.timer);
  rowDrag = null;
}

function beginRowDrag() {
  const drag = rowDrag;
  if (!drag || drag.active) return;
  // 按下手柄到真正拖动之间如果正好赶上一次重绘，手里这个行已经不在文档上了。
  if (!drag.wrap.isConnected) {
    rowDrag = null;
    return;
  }
  const row = drag.wrap.querySelector(".row");
  if (!row) return;

  drag.active = true;
  rowDragBusy = true;
  drag.orderAtStart = rowOrderNow().join("|");
  drag.wrap.classList.add("is-dragging");
  if (window.getSelection) window.getSelection().removeAllRanges();

  const rect = row.getBoundingClientRect();
  const list = drag.wrap.parentNode;
  drag.list = list;
  drag.height = drag.wrap.offsetHeight;
  drag.others = [...list.querySelectorAll(".row-wrap")].filter((wrap) => wrap !== drag.wrap);
  drag.mids = drag.others.map((wrap) => wrap.getBoundingClientRect().top + wrap.offsetHeight / 2);
  drag.slot = drag.mids.filter((mid) => mid < rect.top + rect.height / 2).length;

  const ghost = row.cloneNode(true);
  ghost.classList.add("row-drag-ghost");
  ghost.style.width = `${rect.width}px`;
  ghost.style.height = `${rect.height}px`;
  ghost.style.transform = `translate3d(${rect.left}px, ${rect.top}px, 0)`;
  document.body.appendChild(ghost);
  drag.ghost = ghost;
  drag.gx = rect.left;
  drag.gy = rect.top;
  drag.grabX = drag.x - rect.left;
  drag.grabY = drag.y - rect.top;
  document.body.classList.add("is-row-dragging");
  drag.frame = window.requestAnimationFrame(dragFrame);
}

/* 每帧只做两件事：把克隆体往指针方向送一截，再判断该不该换位。
   指针位置只记数值，布局只在"换位"那一刻读一次。 */
function dragFrame() {
  const drag = rowDrag;
  if (!drag || !drag.active || !drag.ghost) return;

  const tx = drag.x - drag.grabX;
  const ty = drag.y - drag.grabY;
  drag.gx += (tx - drag.gx) * ROW_DRAG_FOLLOW;
  drag.gy += (ty - drag.gy) * ROW_DRAG_FOLLOW;
  drag.ghost.style.transform = `translate3d(${drag.gx}px, ${drag.gy}px, 0) scale(1.02)`;

  const slot = drag.mids.filter((mid) => mid < drag.y).length;
  if (slot !== drag.slot) slideRowTo(slot);
  drag.frame = window.requestAnimationFrame(dragFrame);
}

/* FLIP：换位前记下各行的位置，插入后把差值当起点、下一帧放回 0，
   其余行于是"滑"到新位置，而不是瞬间跳过去。 */
function slideRowTo(index) {
  const drag = rowDrag;
  if (!drag || index === drag.slot) return;
  const wraps = drag.others;

  // 上一轮补间可能还在跑，先归位，读到的才是静止几何。
  for (const wrap of wraps) {
    wrap.style.transition = "none";
    wrap.style.transform = "";
  }
  const before = wraps.map((wrap) => wrap.getBoundingClientRect().top);
  // 拖到最后一位时不能直接 append：.list 末尾还有停用行与「+」按钮，插过去就跑到它们下面了。
  let ref = index >= wraps.length ? null : wraps[index];
  if (!ref) {
    ref = [...drag.list.children].find((child) => child !== drag.wrap && !wraps.includes(child)) || null;
  }
  drag.list.insertBefore(drag.wrap, ref);
  const after = wraps.map((wrap) => wrap.getBoundingClientRect().top);

  for (let i = 0; i < wraps.length; i += 1) {
    const delta = before[i] - after[i];
    if (delta) wraps[i].style.transform = `translate3d(0, ${delta}px, 0)`;
  }

  // 缓存的中点是静止位置：占位跨过的那几行整体移了一行高。
  const step = index > drag.slot ? -drag.height : drag.height;
  for (let i = Math.min(index, drag.slot); i < Math.max(index, drag.slot); i += 1) {
    drag.mids[i] += step;
  }
  drag.slot = index;

  window.requestAnimationFrame(() => {
    if (rowDrag !== drag) return;
    for (const wrap of wraps) {
      if (!wrap.style.transform) continue;
      wrap.style.transition = `transform ${ROW_SLIDE_MS}ms ${ROW_SLIDE_EASE}`;
      wrap.style.transform = "";
    }
  });
}

function endRowDrag() {
  const drag = rowDrag;
  if (!drag) return;
  window.clearTimeout(drag.timer);
  rowDrag = null;
  if (!drag.active) return;

  window.cancelAnimationFrame(drag.frame);
  document.body.classList.remove("is-row-dragging");
  drag.wrap.classList.remove("is-dragging");

  const finalIds = rowOrderNow();
  if (finalIds.join("|") !== drag.orderAtStart) rowDragEndedAt = Date.now();
  landGhost(drag, () => commitRowOrder(finalIds));
}

/* 松手时克隆体落到占位的位置上再消失：直接删掉会像"卡片凭空没了"。 */
function landGhost(drag, done) {
  const ghost = drag.ghost;
  const row = drag.wrap.querySelector(".row");
  if (!ghost || !row || !ghost.isConnected) {
    if (ghost) ghost.remove();
    done();
    return;
  }
  const rect = row.getBoundingClientRect();
  ghost.style.transition = `transform 150ms ${ROW_SLIDE_EASE}, opacity 150ms linear`;
  ghost.style.transform = `translate3d(${rect.left}px, ${rect.top}px, 0) scale(1)`;
  ghost.style.opacity = "0";
  window.setTimeout(() => {
    ghost.remove();
    done();
  }, 160);
}

/* 落盘的是 id 顺序，不是索引：配置里顺序一变，索引就会指到别人身上。
   停用的行不参与拖拽，按原顺序接在末尾——它们在列表里本来就排最后。 */
async function commitRowOrder(activeIds) {
  if (state.view === "sync") {
    const tasks = (state.model && state.model.sync && state.model.sync.tasks) || [];
    const byId = new Map(tasks.map((task) => [task.id, task]));
    const before = tasks.map((task) => task.id);
    const changed = activeIds.join("|") !== before.join("|");
    if (changed) state.model.sync.tasks = activeIds.map((id) => byId.get(id)).filter(Boolean);
    rowDragBusy = false;
    render();
    if (!changed) return;
    if (!state.live) {
      toast("演示模式：不会写配置");
      return;
    }
    try {
      await bridge.syncReorder(activeIds);
    } catch (err) {
      toast(String(err));
    }
    await pull();
    render();
    return;
  }
  const disabled = ((state.model && state.model.disabled) || []).map((t) => t.id);
  const order = activeIds.concat(disabled);
  const before = ((state.model && state.model.targets) || []).map((t) => t.id).concat(disabled);
  const changed = order.join("|") !== before.join("|");
  if (changed) {
    const byId = new Map(((state.model && state.model.targets) || []).map((t) => [t.id, t]));
    state.model.targets = activeIds.map((id) => byId.get(id)).filter(Boolean);
  }
  rowDragBusy = false;
  render();
  if (!changed) return;
  if (!state.live) {
    toast("演示模式：不会写配置");
    return;
  }
  try {
    await bridge.reorder(order);
  } catch (err) {
    toast(String(err));
  }
  await pull();
  render();
}

document.addEventListener("pointerdown", (event) => {
  if (state.stage !== "main" || event.button !== 0) return;
  const grip = event.target.closest && event.target.closest(".row-grip");
  const wrap = grip && grip.closest(".list .row-wrap");
  if (!wrap) return;
  cancelRowDrag();
  rowDrag = {
    wrap,
    x: event.clientX,
    y: event.clientY,
    startX: event.clientX,
    startY: event.clientY,
    active: false,
    ghost: null,
    timer: 0
  };
});

document.addEventListener("pointermove", (event) => {
  const drag = rowDrag;
  if (!drag) return;
  drag.x = event.clientX;
  drag.y = event.clientY;
  if (!drag.active) {
    // 按在手柄上但还没动，是准备拖；动过阈值才真把卡片拎起来。
    if (Math.hypot(drag.x - drag.startX, drag.y - drag.startY) <= ROW_DRAG_SLOP) return;
    beginRowDrag();
    if (!rowDrag || !rowDrag.active) {
      rowDrag = null;
      return;
    }
  }
  event.preventDefault();
});

/* 拖到一半按 Esc：撤掉这次拖拽，界面按原来的顺序重画。 */
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || !rowDrag || !rowDrag.active) return;
  const drag = rowDrag;
  window.clearTimeout(drag.timer);
  window.cancelAnimationFrame(drag.frame);
  rowDrag = null;
  if (drag.ghost) drag.ghost.remove();
  document.body.classList.remove("is-row-dragging");
  drag.wrap.classList.remove("is-dragging");
  for (const wrap of drag.others) {
    wrap.style.transition = "";
    wrap.style.transform = "";
  }
  rowDragBusy = false;
  rowDragEndedAt = Date.now();
  render();
});

document.addEventListener("pointerup", endRowDrag);
document.addEventListener("pointercancel", endRowDrag);

/* 拖完松手，浏览器还会补一次 click；不拦掉就会顺手把那一行选中。
   窗口只留 300 毫秒：真实点击总在松手后几十毫秒内到达，留太久会吃掉下一次正常换行。 */
document.addEventListener(
  "click",
  (event) => {
    if (!rowDragEndedAt || Date.now() - rowDragEndedAt > 300) return;
    rowDragEndedAt = 0;
    event.preventDefault();
    event.stopPropagation();
  },
  true
);

document.addEventListener("click", (event) => {
  // 拖拽手柄不是导航入口：按一下或拖一下都不该把这张卡选中/打开详情。
  if (event.target.closest(".row-grip")) return;
  const tab = event.target.closest("#tabs button");
  if (tab) {
    state.stage = tab.dataset.stage;
    render();
    return;
  }

  const nav = event.target.closest("[data-view]");
  if (nav) {
    state.view = nav.dataset.view;
    /* 上一个视图的详情可能停在日志深处，滚动位置不能带进新视图。 */
    const oldDetail = document.querySelector(".detail");
    if (oldDetail) oldDetail.scrollTop = 0;
    /* 切进同步页时打标记：这一轮 patchContent 跳过详情滚动恢复，从顶部显示。 */
    state.freshSyncView = state.view === "sync";
    if (state.view === "feedback" && !state.feedback.loaded) {
      loadFeedback();
      return;
    }
    if (state.view === "sync" && state.live) {
      /* 快照没到位前不渲染：否则先画一帧「还没有同步任务」的空态，任务列表回来再顶掉，就是闪屏。 */
      if (state.model.sync) render();
      refreshSyncSnapshot().then(() => render());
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

  // 开关自己的点击由原生 checkbox 处理（label 会把点击转给 input 并触发 change）：
  // 这里放过去，否则一次点击会切换两次等于没切。
  if (event.target.closest(".switch")) return;

  // 开关行其余部分（标签、说明）也可点：替用户点一下这一行的 checkbox，
  // 和直接点开关走同一条路，动画照常。
  const rowAct = event.target.closest("[data-row-act]");
  if (rowAct) {
    const box = rowAct.querySelector(".switch input");
    if (box) box.click();
    return;
  }

  const syncRow = event.target.closest("[data-sync-id]");
  if (syncRow) {
    syncSelectOnClick(event.target);
    return;
  }

  const row = event.target.closest(".row");
  if (row) selectTarget(row.dataset.id);
});

/* 设置里的胶囊开关：原生 checkbox 自己翻，:checked 一变 CSS 就播 0.4s 过渡。
   这里只做三件事——记下状态、写后端、失败时把 input 拨回去（同样有过渡）。
   绝不在这里 render()：重建 DOM 会让圆钮跳到终点，动画就没了。 */
document.addEventListener("change", async (event) => {
  const box = event.target.closest && event.target.closest(".switch input");
  if (!box) return;
  const row = box.closest("[data-row-act]");
  if (!row || row.dataset.rowAct !== "login") return;
  const next = box.checked;
  state.model.login = next;
  state.login = next;
  if (!state.live) {
    toast(next ? "已设为登录时启动" : "已取消登录时启动");
    return;
  }
  try {
    await bridge.setLogin(next);
  } catch (err) {
    box.checked = !next;
    state.model.login = !next;
    state.login = !next;
    toast(String(err));
    return;
  }
  await pull();
  toast(next ? "已设为登录时启动" : "已取消登录时启动");
});


/* 菜单栏面板：鼠标移开就收。失焦只在点了别处时才发生，鼠标只是移开不会失焦。 */
let panelHideTimer = 0;

function cancelPanelHide() {
  if (panelHideTimer) {
    clearTimeout(panelHideTimer);
    panelHideTimer = 0;
  }
}

function schedulePanelHide() {
  if (!state.live || state.stage !== "panel") return;
  cancelPanelHide();
  panelHideTimer = setTimeout(() => {
    panelHideTimer = 0;
    if (state.stage === "panel") bridge.hidePanel().catch(() => {});
  }, 180);
}

/* 动作按钮的展开态跟着指针走：指进来记下，移出去清掉。
   记在 state 里，重建出来的按钮就直接带着展开态，中间没有收起的那一帧。
   同一时刻只允许一枚展开——指针只可能在一处。 */
document.addEventListener("pointerover", (event) => {
  const button = event.target.closest ? event.target.closest(".act") : null;
  if (!button || !button.dataset.key) return;
  const key = button.dataset.key;
  if (state.pillHover === key) return;
  state.pillHover = key;
  document.querySelectorAll(".act.is-open").forEach((other) => {
    if (other !== button) other.classList.remove("is-open");
  });
  button.classList.add("is-open");
});

// 清掉展开态不靠 pointerout：内容区重建之后，浏览器记着的还是那个已被换掉的旧节点，
// 移走时它报的是「从别的元素移出」，按 out 事件判会漏。改成每次指针移动都看它
// 此刻到底在不在某一枚 .act 上面：不在就收起。
document.addEventListener("pointermove", (event) => {
  if (!state.pillHover) return;
  if (event.target.closest && event.target.closest(".act")) return;
  state.pillHover = null;
  document.querySelectorAll(".act.is-open").forEach((button) => {
    if (!button.classList.contains("pending")) button.classList.remove("is-open");
  });
});
document.documentElement.addEventListener("mouseleave", () => {
  state.pillHover = null;
});

document.documentElement.addEventListener("mouseleave", schedulePanelHide);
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
  const syncRow = event.target.closest("[data-sync-id]");
  if (syncRow) {
    if (event.target.closest("button")) return;
    event.preventDefault();
    syncSelectOnClick(event.target);
    return;
  }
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
    let value = addField.value;
    // 掩码可能被接着输入：去掉占位前缀，只留用户新敲的部分。
    if (field === "pass" && value.length > PASSWORD_MASK.length && value.startsWith(PASSWORD_MASK)) {
      value = value.slice(PASSWORD_MASK.length);
      addField.value = value;
    }
    // 只剩一串星号说明用户只是在删占位，按「没改」处理，避免把星号当密码。
    if (field === "pass" && /^\*+$/.test(value) && value.length <= PASSWORD_MASK.length) {
      value = PASSWORD_MASK;
    }
    state.add.values[field] = value;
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
  }
});

/* 掩码框：聚焦时全选，直接输入就是替换；清空后离开又把占位放回去。
   清空本来也等于「不改密码」，恢复占位只是让界面别显示成没存过。 */
document.addEventListener("focusin", (event) => {
  const field = event.target.closest && event.target.closest("[data-add-field='pass']");
  if (field && field.value === PASSWORD_MASK) field.select();
});

/* 点进掩码框时再全选一次：focusin 之后鼠标抬起会把选区收成一个光标，
   那时再输入就会把新密码插在星号中间，存下来是一串带星号的错密码。 */
document.addEventListener("click", (event) => {
  const field = event.target.closest && event.target.closest("[data-add-field='pass']");
  if (field && field.value === PASSWORD_MASK) field.select();
});

document.addEventListener("change", async (event) => {
  const field = event.target.closest && event.target.closest("[data-add-field='host']");
  if (field && state.add.open) syncSavedPassword();

  const controls = event.target.closest && event.target.closest("[data-setting='window-controls']");
  if (!controls) return;
  const value = controls.value === "caption" ? "caption" : "traffic";
  try {
    await bridge.setWindowControls(value);
    state.windowControls = value;
  } catch (err) {
    toast(String(err));
  }
  render();
});

document.addEventListener("focusout", (event) => {
  const field = event.target.closest && event.target.closest("[data-add-field='pass']");
  if (field && !field.value && state.add.hasPassword && state.add.mode === "edit") {
    field.value = PASSWORD_MASK;
    state.add.values.pass = PASSWORD_MASK;
  }
});

/* 拉某个共享的逐行日志。失败就留空，不让详情区因为读不到日志整块消失。 */
async function loadShareLog(id) {
  if (!state.live || !id || state.shareLogLoading === id) return;
  state.shareLogLoading = id;
  try {
    const rows = await bridge.shareLog(id, 50);
    if (state.selected === id) {
      state.shareLog = { id, rows };
      if (state.model) state.model.shareLog = rows;
      render();
    }
  } catch (err) {
    if (state.selected === id) state.shareLog = { id, rows: [] };
  } finally {
    if (state.shareLogLoading === id) state.shareLogLoading = null;
  }
}

/* 1219 时读一下这台服务器现有的连接，把冲突身份显示出来。 */
async function loadConflict(id) {
  if (!state.live || !id || state.conflictLoading === id) return;
  state.conflictLoading = id;
  try {
    const sessions = await bridge.hostSessions(id);
    if (state.selected === id) {
      state.conflict = { id, sessions };
      if (state.model) state.model.conflict = sessions;
      render();
    }
  } catch (err) {
    if (state.selected === id) {
      // 读不到也要给个结果：留空数组比留 null 好——null 会被界面当成「还在读」。
      state.conflict = { id, sessions: [] };
      if (state.model) state.model.conflict = [];
      render();
    }
  } finally {
    if (state.conflictLoading === id) state.conflictLoading = null;
  }
}

function logStamp(at) {
  const d = new Date(at);
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function selectTarget(id) {
  // 面板没有详情区：点行不切页，弹层不能变成主界面。
  if (state.stage === "panel") return;
  state.selected = id;
  state.shareLog = null;
  state.detailLogId = null;
  loadShareLog(id);
  // 共享页概览要画四步自检：切过来就预取，命中缓存则直接画。
  if (state.view === "shares") ensureDoctor(id);
  if (state.model) {
    state.model.selected = id;
    const cached = state.doctors[id];
    state.model.doctor = cached && cached.state === stateOf(id) ? cached.view : null;
  }
  render();
}

/* 当前模型里这个共享停在哪个状态。取不到就给空串，诊断缓存据此失效。 */
function stateOf(id) {
  const targets = (state.model && state.model.targets) || [];
  const hit = targets.find((x) => x.id === id);
  return hit ? hit.state : "";
}

/* 概览态的四步自检要有数据：命中「同一共享、同一状态」缓存就跳过，否则取回写缓存。
   带 loading 标记，避免每秒 pull 在同一秒里重复发请求。 */
async function ensureDoctor(id) {
  if (!state.live || !id || state.doctorLoading === id) return;
  const cached = state.doctors[id];
  if (cached && cached.state === stateOf(id)) return;
  state.doctorLoading = id;
  try {
    const view = await bridge.diagnose(id);
    state.doctors[id] = { view, state: stateOf(id) };
    render();
  } catch (err) {
    // 诊断读失败不弹提示：轮询会在状态变化时重试，连着弹会盖住真正要看的东西。
  } finally {
    if (state.doctorLoading === id) state.doctorLoading = null;
  }
}

/* 面板让主窗口跳到某一页时改的是 hash，这里跟上。 */
window.addEventListener("hashchange", () => {
  const route = stageFromHash();
  state.stage = route.stage;
  state.view = route.view;
  if (state.view === "add") {
    state.view = "shares";
    state.add.open = true;
    state.add.animate = true;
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
    state.add.animate = true;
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
    // 先挂监听再查锁设置：另一个窗口可能正好在这一两步之间解开，晚一步挂就丢掉了那次广播。
    bridge.onLockOpen(unlockedByOtherWindow);
    state.login = await bridge.loginState().catch(() => false);
    state.windowControls = await bridge.windowControls().catch(() => "traffic");
    // 启动只分两种：设过就停在输入框，没设过直接进——密码在设置页里设，
    // 启动时不拿一个「选几位」的界面拦人。查询本身失败就不锁。
    try {
      const known = await bridge.lockState();
      state.lock.hasRecovery = await bridge.lockHasRecovery().catch(() => false);
      // 位数照实记：设置页要显示「已开启 · N 位」，那不因为这一窗已经解开就变成「没设过」。
      state.lock.saved = known.length;
      // 要不要拦是另一件事：同一次运行里另一个窗口已经解开，这一窗直接进。
      if (known.ask) {
        state.lock.length = known.length;
        state.lock.phase = "unlock";
      }
    } catch (err) {
      /* 读不到锁设置：这一次不锁，免得把人关在门外。 */
    }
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

  watchFileDrops();
}

// 托盘面板的「添加共享」跳到主窗口后要能直接把浮层叫出来，见 show_main。
window.__mooringOpenAdd = openAdd;

boot();
