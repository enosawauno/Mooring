/* 桥：界面取数据的唯一入口。
   在应用里走 Tauri 命令，在浏览器里走演示数据 —— 视图层不该知道这个区别。 */

const TAURI = window.__TAURI__;
const LIVE = Boolean(TAURI && TAURI.core);

const bridge = {
  live: LIVE,

  async snapshot() {
    return TAURI.core.invoke("snapshot");
  },

  async act(id, action) {
    return TAURI.core.invoke("act", { id, action });
  },

  /* 时间线：全机汇总加选定共享的最近若干条。进诊断页时才读。 */
  async timeline(id, limit) {
    return TAURI.core.invoke("timeline", { id, limit });
  },

  /* 单个共享的事件日志，给详情页的「最近事件」用。 */
  async shareLog(id, limit) {
    return TAURI.core.invoke("share_log", { id, limit });
  },

  /* 这台服务器上现有的 SMB 连接，以及断开它们。只在 Windows 的 1219 场景用。 */
  async hostSessions(id) {
    return TAURI.core.invoke("host_sessions", { id });
  },

  async clearHostSessions(id) {
    return TAURI.core.invoke("clear_host_sessions", { id });
  },

  async diagnose(id) {
    return TAURI.core.invoke("diagnose", { id });
  },

  async check(hostName, share, username) {
    return TAURI.core.invoke("check", { hostName, share, username });
  },

  async scanShares(hostName, username, password) {
    return TAURI.core.invoke("scan_shares", { hostName, username, password });
  },

  async openTarget(id) {
    return TAURI.core.invoke("open_target", { id });
  },

  async reveal() {
    return TAURI.core.invoke("reveal");
  },

  async openRelease() {
    return TAURI.core.invoke("open_release");
  },

  async openRepo() {
    return TAURI.core.invoke("open_repo");
  },

  async showMain(view) {
    return TAURI.core.invoke("show_main", { view: view || null });
  },

  /* 哪些服务器已经存了密码。只回主机名，不碰密码本身。 */
  async passwordHosts() {
    return LIVE ? TAURI.core.invoke("password_hosts") : [];
  },

  async loginState() {
    return TAURI.core.invoke("login_state");
  },

  async setLogin(on) {
    return TAURI.core.invoke("set_login", { on });
  },

  async setNotify(on) {
    return TAURI.core.invoke("set_notify", { on });
  },

  async connectShare(draft, password) {
    return TAURI.core.invoke("connect_share", { draft, password });
  },

  async windowControls() {
    return TAURI.core.invoke("window_controls");
  },

  async setWindowControls(value) {
    return TAURI.core.invoke("set_window_controls", { value });
  },

  async updateShare(draft, password) {
    return TAURI.core.invoke("update_share", { draft, password });
  },

  /// 删掉一条挂载：配置、密码（无兄弟共享时）与系统里那条卷。卷卸不掉只报不拦。
  async removeTarget(id) {
    return TAURI.core.invoke("remove_target", { id });
  },

  async setEnabled(id, on) {
    return TAURI.core.invoke("set_target_enabled", { id, on });
  },

  /** 配置写完让引擎重来一遍，不重启进程。 */
  async reload() {
    return TAURI.core.invoke("reload");
  },

  /* 锁屏：`length` 是设过几位（没设过为 null），`ask` 是这一刻要不要停在输入框。 */
  async lockState() {
    return TAURI.core.invoke("screen_lock");
  },

  /* 另一个窗口把锁解开了。主窗口与菜单栏面板各是一份前端，谁先解开都要让另一边知道，
     否则在一边输完密码进了界面，另一边还停在输密码那一屏。事件后端的名字同名。 */
  onLockOpen(callback) {
    if (!LIVE || !TAURI.event) return;
    TAURI.event.listen("mooring-lock-open", () => callback()).catch(() => {});
  },

  async setLock(code) {
    return TAURI.core.invoke("set_screen_lock", { code });
  },

  /* 用恢复码重设密码。后端在同一步里校验并写入，回的是新的恢复码。 */
  async resetLock(recovery, code) {
    return TAURI.core.invoke("reset_screen_lock", { recovery, code });
  },

  /* 文件里有没有恢复码。旧版本的锁文件没有，界面据此决定要不要显示「忘记密码」。 */
  async lockHasRecovery() {
    return TAURI.core.invoke("screen_lock_recovery");
  },

  /* 让用户挑位置保存恢复码。回写入路径，取消时 null。 */
  async saveRecovery(body) {
    return TAURI.core.invoke("save_recovery_file", { body });
  },

  async checkLock(code) {
    return TAURI.core.invoke("check_screen_lock", { code });
  },

  async clearLock() {
    return TAURI.core.invoke("clear_screen_lock");
  },

  /* 打开窗口/解锁后的一次全面重检。后端十秒内合并，连着调用没代价。 */
  async recheck() {
    return TAURI.core.invoke("recheck");
  },

  /* 拖拽排序：按 id 顺序写回配置，后端顺带重载引擎让快照跟上。 */
  async reorder(ids) {
    return TAURI.core.invoke("reorder_targets", { ids });
  },

  async feedbackLoad() {
    return TAURI.core.invoke("feedback_load");
  },

  async feedbackPick() {
    return TAURI.core.invoke("feedback_pick_files");
  },

  async feedbackAdd(path) {
    return TAURI.core.invoke("feedback_add_attachment", { path });
  },

  /* 粘贴进来的图没有路径，字节以 base64 交上去，由后端落进草稿目录。 */
  async feedbackAddBytes(name, data) {
    return TAURI.core.invoke("feedback_add_attachment_bytes", { name, data });
  },

  async feedbackRemove(fileName) {
    return TAURI.core.invoke("feedback_remove_attachment", { fileName });
  },

  async feedbackSaveDraft(draft) {
    return TAURI.core.invoke("feedback_save_draft", { draft });
  },

  async feedbackClear() {
    return TAURI.core.invoke("feedback_clear");
  },

  async feedbackSubmit(kind, text, includeLogs) {
    return TAURI.core.invoke("feedback_submit", { kind, text, includeLogs });
  },

  async feedbackRecover() {
    return TAURI.core.invoke("feedback_recover");
  },

  async feedbackReveal() {
    return TAURI.core.invoke("feedback_reveal");
  },

  async hidePanel() {
    return TAURI.core.invoke("hide_panel");
  },

  async windowMinimize() {
    return TAURI.core.invoke("window_minimize");
  },

  async windowClose() {
    return TAURI.core.invoke("window_close");
  },

  async windowResize(direction) {
    return TAURI.core.invoke("window_resize", { direction });
  },

  async syncSnapshot() {
    return TAURI.core.invoke("sync_snapshot");
  },

  async syncDetail(id) {
    return TAURI.core.invoke("sync_detail", { id });
  },

  async syncSave(draft) {
    return TAURI.core.invoke("sync_save", { draft });
  },

  async syncRemove(id) {
    return TAURI.core.invoke("sync_remove", { id });
  },

  async syncReorder(ids) {
    return TAURI.core.invoke("sync_reorder", { ids });
  },

  async syncTrigger(id, previewOnly) {
    return TAURI.core.invoke("sync_trigger", { id, previewOnly: Boolean(previewOnly) });
  },

  async syncConfirm(id) {
    return TAURI.core.invoke("sync_confirm", { id });
  },

  async syncRecheck(id) {
    return TAURI.core.invoke("sync_recheck", { id });
  },

  async syncScanHostKeys(id) {
    return TAURI.core.invoke("sync_scan_host_keys", { id });
  },

  async syncConfirmHostKeys(id, lines) {
    return TAURI.core.invoke("sync_confirm_host_keys", { id, lines });
  },

  async syncBrowseDir(source, rel) {
    return TAURI.core.invoke("sync_browse_dir", { source, rel: rel || "" });
  },

  async syncBrowseRemote(draft) {
    return TAURI.core.invoke("sync_browse_remote", { draft });
  },

  async syncCheckConnection(draft) {
    return TAURI.core.invoke("sync_check_connection", { draft });
  },

  async syncScanWebdavCert(hostName, port) {
    return TAURI.core.invoke("sync_scan_webdav_cert", { hostName, port });
  },

  async syncConfirmWebdavCert(hostName, port, pem) {
    return TAURI.core.invoke("sync_confirm_webdav_cert", { hostName, port, pem });
  },

  async syncCredentialHint(hostName) {
    return TAURI.core.invoke("sync_credential_hint", { hostName });
  },

  async syncFormHistory() {
    return TAURI.core.invoke("sync_form_history");
  },

  async syncPreviewExcluded(id) {
    return TAURI.core.invoke("sync_preview_excluded", { id });
  },

  async syncPreviewDismiss(id) {
    return TAURI.core.invoke("sync_preview_dismiss", { id });
  },

  async pickSyncSourceFolder(initial) {
    return TAURI.core.invoke("pick_sync_source_folder", { initial: initial || "" });
  }
};

/* ── 把两边的数据整理成同一份模型 ─────────────────────────────── */

const REASON = {
  ok: "探测成功",
  auth: "凭据被拒",
  share: "共享不存在",
  host: "主机不可达",
  hang: "无响应"
};

/* 挂载动作自己的失败原因。与探测结果分开：探测通了不代表挂得上。 */
const MOUNT_REASON = {
  ok: "挂载成功",
  auth: "认证被拒",
  "no-credential": "这台服务器还没有存密码",
  "credential-conflict": "这台服务器上已有别的凭据建立的连接",
  busy: "挂载点被占用或卷名冲突",
  dirty: "挂载点非空",
  timeout: "挂载超时",
  other: "挂载失败"
};

function clockOf(at) {
  const d = new Date(at);
  const pad = (n) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function gapText(ms) {
  const secs = Math.round(ms / 1000);
  if (secs < 60) return `${secs} 秒`;
  if (secs < 3600) return `${Math.round(secs / 60)} 分`;
  return `${(secs / 3600).toFixed(1)} 小时`;
}

/// 距下次探测的进度：刚探完是 0%，快到时接近 100%。
function meterFor(target) {
  if (target.state === "snagged" || target.state === "unmoored") return 0;
  if (target.next === null || target.next === undefined) return 100;
  const interval = target.interval || 60;
  return Math.max(2, Math.min(100, Math.round(((interval - target.next) / interval) * 100)));
}

/* 副标题只写「这一行还能补充什么」，不重复右边那格状态字。
   两处同时写「已挂载」，用户读到的是同一件事说两遍。 */
function subFor(target) {
  if (target.elsewhere) return `已由别的程序挂在 ${target.elsewhere}`;
  const reason = REASON[target.last] || "尚未探过";
  // 还在连接路上就别念「尚未探过 · 不会自动重试」：那是在描述失败，而不是进行中。
  if (isConnecting(target)) {
    // 按「探通了没有」分句，不按探测次数：次数只说明问过几次，不说明通没通。
    return target.last === "ok" ? "已连通，正在挂载" : "正在连接";
  }
  switch (target.state) {
    case "moored":
      /* 只认 `latency` 一个字段：真实快照与演示数据都写它。
         曾经这里读 `last_ms`，而 liveModel 组装条目时只给了 `latency`——
         真实应用里副行永远是「等待下一次探测」，演示页因为有 last_ms 反而正常。 */
      return target.latency === null || target.latency === undefined
        ? "等待下一次探测"
        : `延迟 ${target.latency} ms`;
    case "adrift": {
      const tail =
        target.next === null || target.next === undefined
          ? "不会自动重试"
          : `${target.next} 秒后重试`;
      /* 探测通了却还是断开，卡住的是挂载那一步。这时写「探测成功」会和右边那颗
         「已断开」互相拆台——同一行两个结论就是这么来的。 */
      if (target.last === "ok" && target.lastMount && target.lastMount !== "ok") {
        return `挂载没成功 · ${tail}`;
      }
      return `${reason} · ${tail}`;
    }
    case "hauling":
      return `上次：${reason}${target.next ? ` · ${target.next} 秒后继续` : ""}`;
    case "snagged":
      return `${reason} · 已停止自动重试`;
    case "unmoored":
      return "不会自动挂回";
    default:
      return "";
  }
}

function noteFor(target) {
  const reason = REASON[target.last] || "尚未探过";
  if (target.state === "moored") {
    // 正常挂载不写说明：右上那颗「已挂载」已经说完了，再来一条只是复读。
    // 但「探测通过、挂载表里却没有这条路径」是真异常，留着。
    return target.mounted ? "" : "探测通过，但挂载表里没有这条路径";
  }
  if (target.elsewhere) {
    // 数据是好的，只是不在我们的挂载点。说清楚该动谁：先把它从那个程序里退出。
    return `同一共享已经挂在 ${target.elsewhere}。要让本程序接管，先在那里退出这个卷。`;
  }
  if (target.state === "snagged" && target.lastMount === "no-credential") {
    /* 凭据只有一处来源：本应用自己的存储。系统钥匙串不再当退路，
       所以这一格要直接说清楚去哪儿填，而不是笼统地「检查凭据」。 */
    return "这台服务器还没存密码。在「编辑连接」里填一次，之后自动重试。";
  }
  if (target.state === "snagged") {
    return target.last === "auth"
      ? "服务器拒绝了认证。改完密码点「重试」。"
      : "已暂停自动重试。请检查挂载点或凭据后重试。";
  }
  if (target.state === "adrift") {
    // 手动挂载的目标探通了也不会自己挂，不能写成「挂载没成功」。
    if (target.last === "ok" && target.autoMount === false) {
      if (target.lastMount && target.lastMount !== "ok") {
        const why = MOUNT_REASON[target.lastMount] || "挂载失败";
        return `上次挂载失败：${why}。处理后可再点「立即挂载」。`;
      }
      return "探测通过，但这台共享设成了手动挂载。点「立即挂载」挂上。";
    }
    // 还在连的路上：这时候说「挂载没成功」是在提前宣布一个还没发生的结果。
    if (isConnecting(target)) {
      return target.last === "ok"
        ? "探测通过，正在往挂载点走。这一步不需要你做什么。"
        : "还没探过，正在连过去。这一步不需要你做什么。";
    }
    // 探测成功却已断开，失败在挂载那一步；再说「探测未通过」会自相矛盾。
    if (target.last === "ok") {
      return "探测通过，但挂载没成功。退避重试中，不卸载任何东西。";
    }
    return `探测未通过：${reason}。退避重试中，不卸载任何东西。`;
  }
  return "";
}

/* 探测耗时的写法：过了一秒就换算成秒，不然三个大数字会挤在一起。 */
function latencyOf(ms) {
  if (ms === null || ms === undefined) return { text: "—", unit: "" };
  if (ms >= 1000) return { text: (ms / 1000).toFixed(1), unit: "s" };
  return { text: String(ms), unit: "ms" };
}

function liveModel(snap, selected) {
  const targets = snap.targets.map((t) => {
    const latency = latencyOf(t.last_ms);
    const item = {
      id: t.id,
      name: t.name || "",
      label: t.label,
      host: t.host,
      share: t.share,
      user: t.user,
      mount: t.mount,
      state: t.state,
      meter: meterFor(t),
      // 容量由核心里那份挂载表带出来。读不到就是 null，界面据此不画环。
      capacity:
        t.total_bytes === null || t.total_bytes === undefined || t.free_bytes === null || t.free_bytes === undefined
          ? null
          : { total: t.total_bytes, used: Math.max(0, t.total_bytes - t.free_bytes) },
      // 延迟只保留这一个字段：副行、读数与诊断页都读它，别再另开一个同义键。
      latency: t.last_ms,
      latencyText: latency.text,
      latencyUnit: latency.unit,
      fails: t.fails,
      probes: t.probes,
      next: t.next,
      mounted: t.mounted,
      last: t.last,
      lastMount: t.last_mount,
      // 「已由别的程序挂在别处」时那个路径。没这一格，界面只能说「需处理」，
      // 而用户真正要知道的是它现在挂在哪儿。
      elsewhere: t.elsewhere || null,
      series: t.series || [],
      interval: t.interval,
      autoMount: t.auto_mount,
      intent: t.intent
    };
    /* 副行与说明必须拿转换后的条目算。原始条目是 snake_case，`lastMount` 在那儿
       根本不存在，isConnecting 会把「挂过一次、失败了」当成「还在连第一次」，
       于是副行写「已连通，正在挂载」，右边那颗状态却是「已断开」（同一条两种结论）。 */
    item.sub = subFor(item);
    item.note = noteFor(item);
    return item;
  });
  return {
    degraded: snap.degraded,
    version: snap.version,
    platform: snap.platform,
    uptime: snap.uptime,
    interval: targets.length ? targets[0].interval : 60,
    configPath: snap.config_path,
    stateDir: snap.state_dir,
    targets,
    disabled: snap.disabled || [],
    notify: snap.notify !== false,
    selected: selected || (targets[0] && targets[0].id),
    doctor: null
  };
}

function demoModel(selected) {
  const targets = SNAPSHOT.targets.map((raw) => {
    const t = {
      id: raw.id,
      name: raw.name || "",
      label: raw.label,
      host: raw.host,
      share: raw.share,
      mount: raw.mount,
      user: raw.user || "",
      state: raw.state,
      note: raw.note || "",
      meter: raw.meter === undefined ? raw.usage : raw.meter,
      capacity: demoCapacity(raw),
      latency: raw.latency,
      latencyText: raw.latency === null ? "—" : String(raw.latency),
      latencyUnit: raw.latency === null ? "" : "ms",
      fails: raw.fails,
      probes: raw.probes,
      next: raw.next,
      // 演示数据要给出「上一次探测结论」，否则界面会把每条未挂载的都当成「刚开始连」。
      last: raw.last === undefined ? null : raw.last,
      lastMount: raw.lastMount === undefined ? null : raw.lastMount,
      mounted: raw.mounted === true,
      series: raw.series,
      interval: 15,
      autoMount: raw.autoMount,
      intent: raw.intent
    };
    // 副行走与真实路径同一个函数：演示里写死的句子会和状态、颜色对不上。
    t.sub = subFor(t);
    return t;
  });
  return {
    degraded: null,
    version: SNAPSHOT.version,
    platform: "macos",
    uptime: null,
    interval: SNAPSHOT.interval,
    configPath: "~/Library/Application Support/Mooring/mooring.json",
    stateDir: "~/Library/Application Support/Mooring",
    targets,
    disabled: [],
    notify: true,
    selected: selected || "media",
    doctor: demoDoctor()
  };
}

/* 演示数据里的容量是「12.63」加单位这种写法，换成字节交给同一套格式化。 */
function demoCapacity(t) {
  const mult = t.unit === "TB" ? 1e12 : t.unit === "GB" ? 1e9 : null;
  const total = parseFloat(t.total);
  const used = parseFloat(t.used);
  if (!mult || !Number.isFinite(total) || !Number.isFinite(used)) return null;
  return { total: total * mult, used: used * mult };
}

function demoDoctor() {
  const d = SNAPSHOT.doctor;
  return {
    target: d.target,
    host: d.host,
    steps: d.steps,
    verdict: d.verdict.text,
    tone: d.verdict.tone
  };
}
