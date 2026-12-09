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
  passwordFor: null,
  passwordsDirty: true,
  signature: ""
};

const slot = () => document.getElementById("slot");

function stageFromHash() {
  const parts = location.hash.replace("#", "").split("/");
  const stage = parts[0] === "main" ? "main" : "panel";
  const view = parts[1] || "shares";
  return { stage, view };
}

function focusKey() {
  const active = document.activeElement;
  if (!active || active === document.body) return null;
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
    note.textContent = `进程已运行 ${model.uptime} 秒 · 每 ${model.interval || 15} 秒巡检`;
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
    state.model.passwordHosts = state.model.targets.map((t) => t.host);
  } else if (state.passwordsDirty) {
    // 只在需要时问一次：这条命令会解密凭据文件，不该每秒跑。
    state.model.passwordHosts = await bridge.passwordHosts().catch(() => []);
    state.passwordsDirty = false;
  }
  state.model.passwordFor = state.passwordFor;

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
      target.note = "正在重新系泊 · 第 1 次尝试";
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
      target.note = "你已解缆";
      target.next = null;
      target.intent = "unmounted";
      break;
    case "scan":
      SNAPSHOT.targets.forEach((t) => {
        if (t.state === "adrift" || t.state === "snagged") {
          t.state = "hauling";
          t.note = "正在重新系泊 · 第 1 次尝试";
          t.next = 3;
        }
      });
      toast("已全部排入探针");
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
      state.view = "add";
      break;
    case "add-form":
      state.view = "add";
      break;
    case "password":
      state.passwordFor = id;
      state.view = "password";
      break;
    case "save-password":
      state.view = "settings";
      state.passwordFor = null;
      toast("演示模式：不会写凭据文件");
      break;
    case "settings-back":
      state.view = "settings";
      break;
    case "save-target":
      state.view = "settings";
      toast("演示模式：不会写配置文件");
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
  if (!state.live) {
    demoAct(action, id);
    await pull();
    return;
  }
  try {
    switch (action) {
      case "add-form":
        state.view = "add";
        render();
        return;
      case "settings-back":
        state.view = "settings";
        render();
        return;
      case "save-target": {
        const draft = draftFromForm();
        if (!draft.id || !draft.host || !draft.share || !draft.mountpoint) {
          toast("id、主机、共享名、挂载点都要填");
          return;
        }
        await bridge.addTarget(draft);
        const password = (document.getElementById("f-pass") || {}).value || "";
        if (password) {
          await bridge.savePassword(draft.host, draft.user, password);
          state.passwordsDirty = true;
        }
        await reloadAfterWrite();
        state.view = "settings";
        render();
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
      case "login": {
        const next = !state.login;
        await bridge.setLogin(next);
        state.login = next;
        toast(next ? "已设为登录时启动" : "已取消登录时启动");
        break;
      }
      case "password":
        state.passwordFor = id;
        state.view = "password";
        render();
        return;
      case "save-password": {
        const target = state.model.targets.find((t) => t.id === id);
        const user = (document.getElementById("p-user") || {}).value || "";
        const password = (document.getElementById("p-pass") || {}).value || "";
        if (!target) {
          toast("找不到这个共享");
          return;
        }
        if (!user.trim()) {
          toast("用户名要填");
          return;
        }
        if (password) {
          await bridge.savePassword(target.host, user.trim(), password);
          state.passwordsDirty = true;
          toast(`已保存「${target.label}」的密码`);
        } else {
          await bridge.forgetPassword(target.host);
          state.passwordsDirty = true;
          toast(`已清除「${target.label}」的密码`);
        }
        state.view = "settings";
        state.passwordFor = null;
        await pull();
        return;
      }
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
        toast("已排入下一次探针");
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
        toast("已解缆，不会自动挂回");
        break;
      case "scan":
        for (const target of state.model.targets) await bridge.act(target.id, "retry");
        toast("已全部排入探针");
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
        await bridge.showMain("add");
        break;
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

  const segBtn = event.target.closest("#f-interval button");
  if (segBtn) {
    document.querySelectorAll("#f-interval button").forEach((b) => {
      b.classList.toggle("on", b === segBtn);
    });
    return;
  }

  const nav = event.target.closest("[data-view]");
  if (nav) {
    state.view = nav.dataset.view;
    if (state.view === "doctor" && state.live && !state.model.doctor) {
      dispatch("diagnose", state.selected);
    }
    render();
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

document.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" && event.key !== " ") return;
  const row = event.target.closest(".row");
  if (!row || event.target.closest("button")) return;
  event.preventDefault();
  selectTarget(row.dataset.id);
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

/* 表单里的值。interval 用分段控件读当前选中的那个。 */
function draftFromForm() {
  const value = (id) => (document.getElementById(id) || {}).value || "";
  const picked = document.querySelector("#f-interval button.on");
  return {
    id: value("f-id").trim(),
    host: value("f-host").trim(),
    share: value("f-share").trim(),
    mountpoint: value("f-mount").trim(),
    username: value("f-user").trim(),
    interval: Number(picked ? picked.dataset.v : 15),
    auto_mount: true
  };
}

/* 面板让主窗口跳到某一页时改的是 hash，这里跟上。 */
window.addEventListener("hashchange", () => {
  const route = stageFromHash();
  state.stage = route.stage;
  state.view = route.view;
  render();
});

async function boot() {
  const route = stageFromHash();
  state.stage = route.stage;
  state.view = route.view;
  if (state.live) {
    document.body.classList.add("in-app");
    const bar = document.querySelector(".review-bar");
    if (bar) bar.remove();
    state.login = await bridge.loginState().catch(() => false);
  }

  await pull();
  render();

  window.setInterval(async () => {
    if (!state.live) tickDemo();
    try {
      await pull();
    } catch (err) {
      toast(String(err));
    }
  }, 1000);
}

boot();
