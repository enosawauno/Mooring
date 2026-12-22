/* 同步任务界面：卡片列表 + 右侧详情、表单浮层、首次预演确认、SFTP 指纹确认。
   配色只使用 theme.css 的变量，不写任何色值字面量。 */

function syncState() {
  if (!state.sync) {
    state.sync = {
      selected: null,
      detail: null,
      detailId: null,
      detailLoading: null,
      form: { open: false, editingId: null, step: 1, values: null, tree: [], treeView: null, error: "", busy: false },
      preview: null,
      hostKey: null,
      webdavCert: null,
      remoteBrowse: null,
      history: { hosts: [], ports: {}, last_success_ports: {} },
      busy: false,
      pendingDelete: null
    };
  }
  return state.sync;
}

function syncTaskOf(id) {
  const snap = state.model && state.model.sync;
  return snap && (snap.tasks || []).find((task) => task.id === id);
}

function syncSelectedTask() {
  const sync = syncState();
  const snap = (state.model && state.model.sync) || { tasks: [] };
  const tasks = snap.tasks || [];
  const id = sync.selected || (tasks[0] && tasks[0].id) || null;
  if (!id) return null;
  sync.selected = id;
  return tasks.find((task) => task.id === id) || null;
}

function fmtSyncBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 ** 4) return `${(n / 1024 ** 4).toFixed(2)} TB`;
  if (n >= 1024 ** 3) return `${(n / 1024 ** 3).toFixed(2)} GB`;
  if (n >= 1024 ** 2) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KB`;
  return `${n} B`;
}

/* 传输日志里逐文件事件的短标签：与后端 kind 一一对应。 */
const SYNC_LOG_KIND = {
  copied: "复制",
  deleted: "删除",
  moved: "移动",
  failure: "失败"
};

function fmtSyncAt(ms) {
  if (!ms) return "—";
  const d = new Date(ms);
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getMonth() + 1}月${d.getDate()}日 ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

const SYNC_STATE_TEXT = {
  running: ["同步中", "s-hauling"],
  dry_run: ["预览完成，待确认", "s-hauling"],
  snagged: ["凭据被拒", "s-snagged"],
  failed: ["失败", "s-adrift"],
  skipped: ["已跳过", "s-unmoored"],
  success: ["已完成", "s-moored"],
  realtime_unavailable: ["实时不可用", "s-snagged"],
  retrying: ["重试中", "s-hauling"]
};

const SYNC_PROTOCOL = { smb: "SMB", webdav: "WebDAV", sftp: "SFTP" };
const SYNC_DEFAULT_PORTS = { smb: 445, webdav: 5006, sftp: 21 };

function syncPortHint(backend) {
  const port = SYNC_DEFAULT_PORTS[backend];
  return port ? `例如 ${port}` : "端口";
}

function syncEffectivePort(draft) {
  const port = Number(draft && draft.port);
  if (Number.isFinite(port) && port > 0) return port;
  return SYNC_DEFAULT_PORTS[draft && draft.backend] || 443;
}

function syncRemoteCertError(message) {
  return /certificate signed by unknown authority|x509:|failed to verify certificate/i.test(String(message || ""));
}

async function syncOpenWebdavCert(host, port, retry) {
  const sync = syncState();
  sync.webdavCert = { host, port, loading: true, error: "", cert: null, retry: retry || null };
  render();
  try {
    const cert = await bridge.syncScanWebdavCert(host, port);
    if (!sync.webdavCert) return;
    sync.webdavCert.cert = cert;
    if (cert && cert.port) sync.webdavCert.port = cert.port;
    sync.webdavCert.loading = false;
  } catch (err) {
    if (!sync.webdavCert) return;
    sync.webdavCert.loading = false;
    sync.webdavCert.error = String(err);
  }
  render();
}
const SYNC_TRIGGER = { manual: "手动", interval: "定时", realtime: "实时" };
const SYNC_MODE_TEXT = { copy: "仅上传", download: "仅下载", bisync: "双向同步" };
const SYNC_REMOTE_PATH_HINT = {
  smb: "同步目录/Mooring Sync",
  webdav: "/同步目录/Mooring Sync",
  sftp: "/vol1/1000/同步目录/Mooring Sync"
};

function syncRemotePathHint(backend) {
  return SYNC_REMOTE_PATH_HINT[backend] || "远端路径";
}

const SYNC_BACKEND_OPTIONS = [
  ["smb", "SMB"],
  ["webdav", "WebDAV（HTTPS）"],
  ["sftp", "SFTP"]
];
const SYNC_TRIGGER_OPTIONS = [
  ["manual", "手动"],
  ["interval", "定时"],
  ["realtime", "实时（目录变化）"]
];
const SYNC_MODE_OPTIONS = [
  ["copy", "仅上传"],
  ["download", "仅下载", true],
  ["bisync", "双向同步", true]
];

/* 自绘下拉：原生 select 在深色 WKWebView 里仍按系统浅色控件绘制。 */
function syncSelectHTML(field, options, current) {
  const active = options.find(([value]) => value === current) || options[0];
  return `<div class="sync-select" data-sync-select="${field}">
    <button type="button" class="sync-select-trigger" data-sync-select-trigger="${field}" aria-haspopup="listbox" aria-expanded="false">
      <span class="sync-select-label">${esc(active[1])}</span><i class="sync-caret" aria-hidden="true"></i>
    </button>
    <div class="sync-select-menu" role="listbox">
      ${options.map(([value, label, disabled]) => `<button type="button" class="sync-select-option ${value === current ? "on" : ""} ${disabled ? "is-disabled" : ""}" role="option" aria-selected="${value === current}" data-sync-select-option="${field}" data-value="${esc(value)}" ${disabled ? 'disabled aria-disabled="true"' : ""}><span>${esc(label)}</span><svg class="sync-opt-check" width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2.5 6.4l2.4 2.4 4.6-5.6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg></button>`).join("")}
    </div>
  </div>`;
}

const SYNC_SPEED_SLOTS = 60;
const SYNC_SPEED_PLOT_WIDTH = 100;

function fmtSyncRateParts(bytesPerSec) {
  const n = Number(bytesPerSec) || 0;
  if (n >= 1024 ** 4) return [(n / 1024 ** 4).toFixed(2), "TB/s"];
  if (n >= 1024 ** 3) return [(n / 1024 ** 3).toFixed(2), "GB/s"];
  if (n >= 1024 ** 2) return [(n / 1024 ** 2).toFixed(1), "MB/s"];
  if (n >= 1024) return [String(Math.round(n / 1024)), "KB/s"];
  return [String(Math.round(n)), "B/s"];
}

function fmtSyncRate(bytesPerSec) {
  return fmtSyncRateParts(bytesPerSec).join(" ");
}

/* 两遍五抽头二项平滑：单点毛刺削成波浪，宽峰不被抹平。 */
function syncSmoothSeries(values) {
  let current = values.slice();
  for (let pass = 0; pass < 2; pass++) {
    const next = current.slice();
    for (let i = 0; i < current.length; i++) {
      const l2 = current[Math.max(0, i - 2)];
      const l1 = current[Math.max(0, i - 1)];
      const r1 = current[Math.min(current.length - 1, i + 1)];
      const r2 = current[Math.min(current.length - 1, i + 2)];
      next[i] = (l2 + 4 * l1 + 6 * current[i] + 4 * r1 + r2) / 16;
    }
    current = next;
  }
  return current;
}

/* Fritsch–Carlson 切线：极值处水平，同号斜率取加权调和平均，不出假尖峰。 */
function syncMonotoneTangents(points) {
  const count = points.length;
  const tangents = new Array(count).fill(0);
  if (count < 2) return tangents;
  const secants = new Array(count - 1);
  const widths = new Array(count - 1);
  for (let i = 0; i < count - 1; i++) {
    widths[i] = points[i + 1].x - points[i].x;
    secants[i] = widths[i] === 0 ? 0 : (points[i + 1].y - points[i].y) / widths[i];
  }
  tangents[0] = secants[0];
  tangents[count - 1] = secants[count - 2];
  for (let i = 1; i < count - 1; i++) {
    const before = secants[i - 1];
    const after = secants[i];
    if (before * after <= 0) {
      tangents[i] = 0;
      continue;
    }
    const w1 = 2 * widths[i] + widths[i - 1];
    const w2 = widths[i] + 2 * widths[i - 1];
    tangents[i] = (w1 + w2) / (w1 / before + w2 / after);
  }
  return tangents;
}

/* 曲线横向铺在当前完成比例上，右端与进度条填充终点对齐；没拿到总量时退回 60 槽固定刻度。
   线性刻度、0 贴底；顶按稳健峰值，尖峰裁顶不压扁其余起伏。 */
function syncSpeedCurveModel(samples, progress) {
  const raw = (samples || []).map((value) => Math.max(0, Number(value) || 0));
  const count = raw.length;
  if (!count) return null;
  const values = count >= 2 ? syncSmoothSeries(raw) : raw.slice();
  let max = 0;
  for (const value of values) if (value > max) max = value;
  if (count >= 20) {
    const sorted = values.slice().sort((a, b) => a - b);
    const p85 = sorted[Math.floor((sorted.length - 1) * 0.85)];
    if (p85 > 0 && max > p85 * 4) max = p85;
  }
  max *= 1.1;
  const minScale = 8 * 1024;
  if (max < minScale) max = minScale;
  /* 水平轴与进度条共用完成比例：已完成时右端贴右缘，进行中与进度条填充同步推进。
     基线抬到 56，底部 6px 让进度条压住色块。 */
  const plotWidth = SYNC_SPEED_PLOT_WIDTH;
  const top = 6;
  const bottom = 56;
  const ratio = progress == null || !Number.isFinite(progress) ? null : Math.min(1, Math.max(0, progress));
  const endX = ratio == null
    ? Math.min(plotWidth, (count - 1) * plotWidth / (SYNC_SPEED_SLOTS - 1))
    : ratio * plotWidth;
  const stepX = count > 1 ? endX / (count - 1) : 0;
  const points = values.map((value, index) => {
    let normalized = value / max;
    if (normalized < 0) normalized = 0;
    if (normalized > 1) normalized = 1;
    return { x: count > 1 ? index * stepX : endX, y: bottom - normalized * (bottom - top) };
  });
  return { raw, points, max };
}

function syncCurvePaths(points) {
  const tangents = syncMonotoneTangents(points);
  const first = points[0];
  let line = `M ${first.x.toFixed(2)} ${first.y.toFixed(2)}`;
  for (let i = 0; i < points.length - 1; i++) {
    const p1 = points[i];
    const p2 = points[i + 1];
    const h = (p2.x - p1.x) / 3;
    const c1x = p1.x + h;
    const c1y = p1.y + h * tangents[i];
    const c2x = p2.x - h;
    const c2y = p2.y - h * tangents[i + 1];
    line += ` C ${c1x.toFixed(2)} ${c1y.toFixed(2)}, ${c2x.toFixed(2)} ${c2y.toFixed(2)}, ${p2.x.toFixed(2)} ${p2.y.toFixed(2)}`;
  }
  const last = points[points.length - 1];
  const area = `${line} L ${last.x.toFixed(2)} 64 L ${first.x.toFixed(2)} 64 Z`;
  return { line, area };
}

function syncSpeedReadoutHTML(p) {
  if (!p || p.state === "dry_run") return "";
  const samples = Array.isArray(p.speed_samples) ? p.speed_samples : [];
  if (!samples.length) return "";
  const active = p.state === "running" || p.state === "retrying";
  let rate = active ? Number(p.speed) || 0 : 0;
  if (!active) {
    rate =
      p.elapsed_ms > 0
        ? ((Number(p.bytes) || 0) * 1000) / p.elapsed_ms
        : Number(p.speed) || 0;
  }
  const [value, unit] = fmtSyncRateParts(rate);
  return `<div class="sync-speed-readout" aria-label="${active ? "实时速度" : "平均速度"} ${esc(value)} ${esc(unit)}"><b class="sync-speed-value">${esc(value)}</b><span class="sync-speed-unit">${esc(unit)}</span></div>`;
}

function syncSpeedProgress(p) {
  if (!p || !(Number(p.total_bytes) > 0)) return null;
  return Math.min(1, Math.max(0, (Number(p.bytes) || 0) / Number(p.total_bytes)));
}

function syncSpeedBlockHTML(p) {
  if (!p || p.state === "dry_run") return "";
  const samples = Array.isArray(p.speed_samples) ? p.speed_samples : [];
  if (!samples.length) return "";
  const progress = syncSpeedProgress(p);
  const model = syncSpeedCurveModel(samples, progress);
  if (!model) return "";
  const paths = model.points.length >= 2 ? syncCurvePaths(model.points) : null;
  const first = model.points[0];
  const last = model.points[model.points.length - 1];
  const lastLeft = last.x.toFixed(2);
  const lastTop = ((last.y / 64) * 100).toFixed(2);
  const data = model.raw.map((v) => Math.round(v)).join(",");
  return `<div class="sync-speed-chart" data-sync-speed-chart data-samples="${data}" data-max="${model.max}" data-progress="${progress == null ? "" : progress.toFixed(6)}">
      <svg class="sync-speed-svg" viewBox="0 0 100 64" preserveAspectRatio="none" aria-hidden="true">
        <defs>
          <linearGradient id="syncSpeedFill" x1="0" y1="1" x2="0" y2="0">
            <stop offset="0%" stop-color="var(--accent-green)" stop-opacity="0.28"></stop>
            <stop offset="100%" stop-color="var(--accent-green)" stop-opacity="0"></stop>
          </linearGradient>
          <linearGradient id="syncSpeedFade" gradientUnits="userSpaceOnUse" x1="${first.x.toFixed(2)}" y1="0" x2="${last.x.toFixed(2)}" y2="0">
            <stop offset="0%" stop-color="white" stop-opacity="0"></stop>
            <stop offset="12%" stop-color="white" stop-opacity="1"></stop>
            <stop offset="88%" stop-color="white" stop-opacity="1"></stop>
            <stop offset="100%" stop-color="white" stop-opacity="0"></stop>
          </linearGradient>
          <mask id="syncSpeedMask" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="64">
            <rect x="0" y="0" width="100" height="64" fill="url(#syncSpeedFade)"></rect>
          </mask>
        </defs>
        ${paths ? `<g mask="url(#syncSpeedMask)"><path class="sync-speed-area" d="${paths.area}" fill="url(#syncSpeedFill)"></path><path class="sync-speed-line" d="${paths.line}"></path></g>` : ""}
      </svg>
      <span class="sync-speed-dot" style="left:${lastLeft}%;top:${lastTop}%"></span>
      <i class="sync-speed-guide" aria-hidden="true"></i>
      <span class="sync-speed-hit" aria-hidden="true"></span>
      <span class="sync-speed-tip" role="tooltip"></span>
    </div>`;
}

function syncProgressText(task) {
  const p = task.progress;
  if (!p) return "还没有运行记录";
  if (p.state === "running" || p.state === "retrying" || p.state === "dry_run") {
    const total = p.total_bytes > 0 ? p.total_bytes : p.total_transfers || 0;
    const done = p.total_bytes > 0 ? p.bytes : p.transfers || 0;
    const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
    return `${pct}% · ${fmtSyncBytes(p.bytes)}${p.total_bytes ? ` / ${fmtSyncBytes(p.total_bytes)}` : ""}`;
  }
  return SYNC_STATE_TEXT[p.state]?.[0] || p.state;
}

function syncRowHTML(task, card) {
  const p = task.progress;
  const alert = task.realtime_unavailable;
  const stateText = alert ? "实时不可用" : SYNC_STATE_TEXT[p && p.state] ? SYNC_STATE_TEXT[p.state][0] : "未运行";
  const cls = alert ? "s-snagged" : SYNC_STATE_TEXT[p && p.state] ? SYNC_STATE_TEXT[p.state][1] : "s-unmoored";
  return rowHTML(
    {
      id: task.id,
      sync: true,
      extraClass: "sync-row",
      label: task.name || task.id,
      meta: [
        SYNC_PROTOCOL[task.backend] || task.backend,
        task.host,
        SYNC_TRIGGER[task.trigger] || task.trigger,
        SYNC_MODE_TEXT[task.mode] || task.mode
      ],
      rowState: { text: stateText, cls, act: null, actText: "" }
    },
    card,
    true
  );
}

function syncHostLabel(host) {
  const value = String(host || "").trim();
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(value) || value.includes(":")) return "IP";
  return "域名";
}

function syncDetailHTML(task, detail) {
  const p = task.progress;
  const history = (detail && detail.history) || [];
  const groups = (detail && detail.conflict_groups) || [];
  const renames = (detail && detail.conflict_renames) || [];
  const skipped = (detail && detail.skipped_dirs) || [];
  const stateText = SYNC_STATE_TEXT[p && p.state] ? SYNC_STATE_TEXT[p.state][0] : "未运行";
  const canConfirm = p && p.state === "dry_run";
  const realtime = task.realtime_unavailable;
  return `
    <div class="detail sync-detail">
      <div class="detail-head">
        <div>
          <div class="detail-title">${esc(task.name || task.id)}</div>
        </div>
        <button class="detail-log-entry" data-act="sync-detail-log" data-id="${esc(task.id)}" title="查看传输日志" aria-label="查看传输日志">${ICONS.log}</button>
      </div>

      <div class="detail-meta">
        <div><span>${syncHostLabel(task.credential_host || task.host)}</span><b>${esc(task.credential_host || task.host)}</b></div>
        <div><span>状态</span><b>${esc(stateText)}</b></div>
        <div><span>原路径</span><b>${esc(task.source)}</b></div>
        <div><span>目标路径</span><b>${esc(task.path)}</b></div>
      </div>

      ${realtime ? `<div class="detail-note s-snagged">实时监听已停用：${esc(realtime)}。可改回定时或手动触发。</div>` : ""}
      ${!task.host_keys_ready ? `<div class="detail-note s-snagged">SFTP 主机指纹尚未确认，运行前需要先扫描并确认。</div>` : ""}
      ${p && p.state === "skipped" && p.message ? `<div class="detail-note">${esc(p.message)}</div>` : ""}

      <div class="sync-progress-card">
        <div class="sync-progress-head">${syncSpeedReadoutHTML(p)}<span class="sync-progress-count">${esc(syncProgressText(task))}</span></div>
        ${syncSpeedBlockHTML(p)}
        <div class="sync-bar"><i style="width:${p && p.total_bytes > 0 ? Math.min(100, Math.round((p.bytes / p.total_bytes) * 100)) : 0}%"></i></div>
        <div class="sync-stats">
          <span>已传 ${fmtSyncBytes(p ? p.bytes : 0)}</span>
          <span>文件 ${p ? p.transfers : 0}${p && p.total_transfers ? ` / ${p.total_transfers}` : ""}</span>
          <span>失败 ${p ? p.errors : 0}</span>
          <span>${p && p.eta_secs != null ? `剩余约 ${p.eta_secs} 秒` : ""}</span>
        </div>
      </div>

      <div class="detail-actions sync-actions">
        <button class="btn primary" data-act="sync-run" data-id="${esc(task.id)}" ${state.sync.busy ? "disabled" : ""}>立即同步</button>
        ${canConfirm ? `<button class="btn primary" data-act="sync-confirm" data-id="${esc(task.id)}" ${state.sync.busy ? "disabled" : ""}>确认并同步</button>` : ""}
        <button class="btn" data-act="sync-edit" data-id="${esc(task.id)}">编辑任务</button>
        <button class="btn" data-act="sync-delete" data-id="${esc(task.id)}">${state.sync.pendingDelete === task.id ? "确认删除" : "删除任务"}</button>
      </div>

      ${groups.length || skipped.length ? `<div class="events sync-block"><div class="events-head"><span>大小写冲突（${groups.length} 组）</span></div>
        ${groups.map((group) => {
          const hits = renames.filter((item) => group.indexOf(item.from) >= 0);
          return hits.length
            ? hits.map((item) => `<div class="sync-conflict"><b>${esc(item.from)}</b><span>新文件改名为：${esc(item.to)}</span></div>`).join("")
            : `<div class="sync-conflict"><b>${esc(group[0])}</b><span>同名文件夹整组跳过：${esc(group.join("、"))}</span></div>`;
        }).join("")}
        ${skipped.length ? `<div class="detail-note">以下目录条目超过上限，已跳过检测：${esc(skipped.join("、"))}</div>` : ""}
      </div>` : ""}

      <div class="events sync-block sync-history-block">
        <div class="events-head"><span>历史记录（${history.length}）</span></div>
        ${history.length ? `<table class="tl sync-table"><colgroup><col><col><col><col><col></colgroup><thead><tr><th>时刻</th><th>结果</th><th class="right">传输</th><th class="right">文件</th><th class="right">失败</th></tr></thead><tbody>
          ${history.slice(0, 50).map((row) => `<tr><td class="mono">${esc(fmtSyncAt(row.at_ms))}</td><td>${esc(row.result)}</td><td class="right mono">${esc(fmtSyncBytes(row.bytes))}</td><td class="right mono">${row.files}</td><td class="right mono">${row.failures}</td></tr>`).join("")}
        </tbody></table>` : '<div class="event empty-row">还没有同步历史</div>'}
      </div>
    </div>`;
}

/* 点详情头的日志 icon 后，整张卡切换为传输日志：成功与失败的文件按发生顺序排，
   复用共享详情的日志卡头部与返回按钮。 */
function syncDetailLogHTML(task, detail) {
  const logs = ((detail && detail.logs) || []).slice().reverse();
  const total = detail && detail.log_total != null ? detail.log_total : logs.length;
  return `
    <div class="detail detail-log">
      <div class="detail-log-head">
        <div>
          <div class="detail-title">${esc(task.name || task.id)} · 传输日志</div>
          ${total > logs.length ? `<div class="detail-sub">最近 ${logs.length} 条 / 共 ${total} 条</div>` : ""}
        </div>
        <button class="detail-log-back" data-act="sync-detail-back" title="返回概览" aria-label="返回概览">${ICONS.back}</button>
      </div>
      <div class="events">
        ${
          logs.length
            ? `<div class="event-log" role="log">
                ${logs.map((e) => {
                  const path = e.path || "";
                  const reason = e.reason || "";
                  const action = path && reason.startsWith(path + ": ") ? reason.slice(path.length + 2) : reason;
                  return `<div class="event-line k-${esc(e.kind)}"><span class="event-at">${esc(logClock(e.at_ms))}</span><span class="event-kind">${esc(SYNC_LOG_KIND[e.kind] || "记录")}</span><span class="event-text">${esc(path)}${action ? ` · ${esc(action)}` : ""}</span></div>`;
                }).join("")}
              </div>`
            : '<div class="event empty-row">这个任务还没有传输记录</div>'
        }
      </div>
    </div>`;
}

function syncView(model) {
  const sync = syncState();
  const snap = model.sync || { tasks: [], max_parallel_tasks: 1, bandwidth_limit_mb: 0 };
  const tasks = snap.tasks || [];
  const selected = syncSelectedTask();
  if (!selected) {
    return `<div class="page">
      <div class="page-head"><h1>同步</h1><p>本地目录与远端存储之间同步文件</p></div>
      <div class="empty">
        <div class="empty-title">还没有同步任务</div>
        <p class="empty-text">创建同步任务，配置连接、路径与触发方式。首次执行前需预览确认。</p>
        <button class="btn primary wide" data-act="sync-new">新建同步任务</button>
      </div>
    </div>`;
  }
  return `<div class="page split">
    <div class="page-head"><h1>同步</h1><p>本地目录与远端存储之间同步文件</p></div>
    <div class="list-col">
      <div class="list">
        ${tasks.map((task) => `<div class="row-wrap ${selected && task.id === selected.id ? "on" : ""}">${syncRowHTML(task, true)}</div>`).join("")}
      </div>
    </div>
    <div class="detail-wrap">${state.detailLogId === selected.id ? syncDetailLogHTML(selected, state.sync.detail) : syncDetailHTML(selected, state.sync.detail)}</div>
  </div>`;
}

/* 同步范围树：文件夹有三种状态——勾上（同步）、不勾（排除）、横杠（里面只选了一部分）。
   勾选结果仍存成扁平 tree 条目，规则翻译不变；这里只负责三态计算与规范化。 */
function syncTreeKey(path) {
  return String(path == null ? "" : path).replace(/^\/+|\/+$/g, "");
}

function syncTreeState(tree, path) {
  const clean = syncTreeKey(path);
  const entries = tree || [];
  const self = entries.find((entry) => syncTreeKey(entry.path) === clean);
  const parent = clean.includes("/") ? clean.slice(0, clean.lastIndexOf("/")) : "";
  const inherited = clean ? syncPathIncluded(entries, parent || "/") : false;
  const own = self ? !!self.included : inherited;
  const below = entries.filter((entry) => {
    const key = syncTreeKey(entry.path);
    return key !== clean && (clean === "" ? key !== "" : key.startsWith(clean + "/"));
  });
  if (own) return below.some((entry) => !entry.included) ? "mixed" : "on";
  return below.some((entry) => entry.included) ? "mixed" : "off";
}

/* 显式排除的文件夹整棵子树都不参与同步，取消勾选后里面的子项不能再单独勾。 */
function syncTreeBlocked(tree, path) {
  const clean = syncTreeKey(path);
  if (!clean) return false;
  return (tree || []).some((entry) => {
    const key = syncTreeKey(entry.path);
    return key !== "" && !entry.included && clean.startsWith(key + "/");
  });
}

function syncTreeToggle(tree, path) {
  const clean = syncTreeKey(path);
  const stored = clean || "/";
  const entries = tree || [];
  if (syncTreeState(entries, clean) === "on") {
    const next = entries.filter((entry) => {
      const key = syncTreeKey(entry.path);
      return !(key === clean || (clean === "" ? true : key.startsWith(clean + "/")));
    });
    next.push({ path: stored, included: false, dir: true });
    return next;
  }
  const next = entries.filter((entry) => {
    const key = syncTreeKey(entry.path);
    const ancestorExcluded = !entry.included && (key === "" ? clean !== "" : clean.startsWith(key + "/"));
    if (ancestorExcluded) return false;
    const covered = key === clean || (clean === "" ? true : key.startsWith(clean + "/"));
    return !covered;
  });
  next.push({ path: stored, included: true, dir: true });
  return next;
}

function syncTreeSummary(tree) {
  const entries = tree || [];
  const rootOn = entries.some((entry) => syncTreeKey(entry.path) === "" && entry.included);
  if (rootOn) {
    const excluded = entries.filter((entry) => !entry.included && syncTreeKey(entry.path) !== "");
    return excluded.length ? `整个源目录，已排除 ${excluded.length} 个文件夹` : "整个源目录（全部同步）";
  }
  const included = entries.filter((entry) => entry.included);
  if (!included.length) return "未选择任何文件夹";
  if (included.length === 1) return `只同步：${syncTreeKey(included[0].path) || "/"}`;
  return `已选择 ${included.length} 个文件夹`;
}

let syncTreePopover = null;

function syncTreeViewState(source) {
  const form = syncState().form;
  const text = String(source || "").trim();
  if (!form.treeView || form.treeView.source !== text) {
    form.treeView = { source: text, open: false, expanded: {}, children: {}, loading: {}, error: {} };
  }
  return form.treeView;
}

function syncTreeCheckMarkup(key, state, blocked) {
  const icon =
    state === "on"
      ? '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2.5 6.4l2.4 2.4 4.6-5.6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>'
      : state === "mixed"
        ? '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M3 6h6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>'
        : "";
  const checked = state === "mixed" ? "mixed" : state === "on" ? "true" : "false";
  return `<button type="button" class="sync-tree-check" role="checkbox" aria-checked="${checked}" data-state="${state}" data-act="sync-tree-check" data-id="${esc(key || "/")}" ${blocked ? 'disabled title="先勾上它的父文件夹"' : ""}>${icon}</button>`;
}

function syncTreeArrowMarkup(key, expanded) {
  return `<button type="button" class="sync-tree-arrow" data-act="sync-tree-expand" data-id="${esc(key || "/")}" aria-expanded="${expanded ? "true" : "false"}" aria-label="展开或收起">${expanded ? "▾" : "▸"}</button>`;
}

function syncTreeChildrenHTML(tree, tv, rel, depth) {
  const items = tv.children[rel];
  const pad = 8 + depth * 18;
  if (tv.loading[rel]) return `<div class="sync-tree-note" style="padding-left:${pad + 22}px">正在读取…</div>`;
  if (tv.error[rel]) return `<div class="sync-tree-note is-error" style="padding-left:${pad + 22}px">${esc(tv.error[rel])}</div>`;
  if (!items) return "";
  const dirs = items.filter((item) => item.dir);
  if (!dirs.length) return `<div class="sync-tree-note" style="padding-left:${pad + 22}px">没有子文件夹</div>`;
  return dirs
    .map((item) => {
      const key = item.path;
      const state = syncTreeState(tree, key);
      const blocked = syncTreeBlocked(tree, key);
      const expanded = !!tv.expanded[key];
      const row = `<div class="sync-tree-row" style="padding-left:${pad}px">
        ${syncTreeArrowMarkup(key, expanded)}
        ${syncTreeCheckMarkup(key, state, blocked)}
        <span class="sync-tree-name" title="${esc(item.name)}">${esc(item.name)}</span>
      </div>`;
      const kids = expanded ? syncTreeChildrenHTML(tree, tv, key, depth + 1) : "";
      return `<div class="sync-tree-branch" data-tree-branch="${esc(key)}">${row}${kids}</div>`;
    })
    .join("");
}

function syncTreeBodyHTML() {
  const form = syncState().form;
  const tree = form.tree || [];
  const tv = form.treeView || syncTreeViewState(form.values.source);
  const expanded = !!tv.expanded[""];
  const root = `<div class="sync-tree-row is-root" style="padding-left:8px">
      ${syncTreeArrowMarkup("", expanded)}
      ${syncTreeCheckMarkup("", syncTreeState(tree, ""), false)}
      <span class="sync-tree-name">整个源目录（全部内容）</span>
    </div>`;
  const kids = expanded ? syncTreeChildrenHTML(tree, tv, "", 1) : "";
  return root + kids;
}

function syncTreePopoverMarkup() {
  const form = syncState().form;
  const source = String(form.values.source || "").trim();
  const summary = syncTreeSummary(form.tree);
  return `<div class="sync-tree-pop-head">
      <div class="sync-tree-pop-titles">
        <b>选择要同步的文件夹</b>
        <span class="sync-tree-source" title="${esc(source)}">${esc(source)}</span>
      </div>
      <button type="button" class="sync-tree-close" data-act="sync-tree-close" aria-label="关闭">×</button>
    </div>
    <div class="sync-tree-body">${syncTreeBodyHTML()}</div>
    <div class="sync-tree-foot">
      <span class="sync-tree-summary" data-sync-tree-pop-summary>${esc(summary)}</span>
      <button type="button" class="btn primary" data-act="sync-tree-close">完成</button>
    </div>`;
}

function syncTreeRenderPopover() {
  if (!syncTreePopover) return;
  syncTreePopover.innerHTML = syncTreePopoverMarkup();
}

/* 浮层挂到 body 上、固定定位：不参与弹窗布局，展开与滚动都不会挤压或抖动弹窗。 */
function syncTreePositionPopover() {
  if (!syncTreePopover) return;
  const trigger = document.querySelector("[data-act='sync-tree-open']");
  if (!trigger) return;
  const rect = trigger.getBoundingClientRect();
  const margin = 8;
  const gap = 6;
  const width = Math.min(Math.max(rect.width, 360), window.innerWidth - margin * 2);
  let left = rect.left;
  if (left + width > window.innerWidth - margin) left = window.innerWidth - margin - width;
  if (left < margin) left = margin;
  const below = window.innerHeight - rect.bottom - gap - margin;
  const above = rect.top - gap - margin;
  const preferBelow = below >= 240 || below >= above;
  const maxHeight = Math.min(380, Math.max(160, preferBelow ? below : above));
  const rawTop = preferBelow ? rect.bottom + gap : rect.top - gap - maxHeight;
  const top = Math.max(margin, Math.min(rawTop, window.innerHeight - margin - maxHeight));
  syncTreePopover.style.width = `${Math.round(width)}px`;
  syncTreePopover.style.left = `${Math.round(left)}px`;
  syncTreePopover.style.top = `${Math.round(top)}px`;
  syncTreePopover.style.maxHeight = `${Math.round(maxHeight)}px`;
}

function syncTreeClosePopover() {
  if (syncTreePopover && syncTreePopover.parentNode) syncTreePopover.parentNode.removeChild(syncTreePopover);
  syncTreePopover = null;
  const sync = state.sync;
  if (sync && sync.form && sync.form.treeView) sync.form.treeView.open = false;
  const trigger = document.querySelector("[data-act='sync-tree-open']");
  if (trigger) trigger.setAttribute("aria-expanded", "false");
}

async function syncTreeLoad(rel) {
  const sync = syncState();
  const form = sync.form;
  const tv = form.treeView;
  if (!tv || tv.loading[rel]) return;
  const source = tv.source;
  tv.loading[rel] = true;
  tv.error[rel] = "";
  syncTreeRenderPopover();
  try {
    const items = await bridge.syncBrowseDir(source, rel);
    if (!state.sync || !state.sync.form || state.sync.form.treeView !== tv || tv.source !== source) return;
    tv.children[rel] = Array.isArray(items) ? items : [];
  } catch (err) {
    if (!state.sync || !state.sync.form || state.sync.form.treeView !== tv || tv.source !== source) return;
    tv.error[rel] = String(err && err.message ? err.message : err);
  } finally {
    if (state.sync && state.sync.form && state.sync.form.treeView === tv) {
      tv.loading[rel] = false;
      syncTreeRenderPopover();
    }
  }
}

function syncTreeRefreshSummary() {
  const form = state.sync && state.sync.form;
  if (!form) return;
  const label = document.querySelector("[data-sync-tree-summary]");
  if (label) label.textContent = syncTreeSummary(form.tree);
  syncTreeRenderPopover();
}

function syncTreeOpenPopover() {
  const sync = syncState();
  const form = sync.form;
  if (!form.open || form.busy) return;
  if (syncTreePopover) {
    syncTreeClosePopover();
    return;
  }
  const source = String(form.values.source || "").trim();
  if (!source) {
    form.error = "先填电脑端路径，再选择同步范围";
    render();
    return;
  }
  const tv = syncTreeViewState(source);
  tv.open = true;
  tv.expanded[""] = true;
  syncTreePopover = document.createElement("div");
  syncTreePopover.className = "sync-tree-popover";
  syncTreePopover.setAttribute("role", "dialog");
  syncTreePopover.setAttribute("aria-label", "选择要同步的文件夹");
  document.body.appendChild(syncTreePopover);
  syncTreeRenderPopover();
  syncTreePositionPopover();
  const trigger = document.querySelector("[data-act='sync-tree-open']");
  if (trigger) trigger.setAttribute("aria-expanded", "true");
  if (tv.children[""] === undefined) syncTreeLoad("");
}

const SYNC_FORM_STEPS = ["连接目标", "路径与内容", "策略与调度", "过滤规则"];

function syncFormOverlayHTML() {
  const sync = syncState();
  const form = sync.form;
  if (!form.open) return "";
  const step = form.step || 1;
  const v = form.values;
  const tree = form.tree || [];
  const req = (on) => (on ? '<i class="sync-req" aria-hidden="true">*</i>' : "");
  const field = (key, label, placeholder, opts) => {
    const options = opts || {};
    return `<div class="sync-field">
      <label>${label}${req(options.required)}</label>
      <input class="sync-input" data-sync-field="${key}" type="${options.type || "text"}" value="${esc(v[key] ?? "")}" placeholder="${placeholder || ""}" spellcheck="false" autocomplete="off" ${options.extra || ""}>
    </div>`;
  };
  const stepBar = `<div class="sync-steps" aria-label="步骤">
      ${SYNC_FORM_STEPS.map((name, index) => {
        const n = index + 1;
        const cls = n === step ? "on" : n < step ? "done" : "";
        return `<span class="sync-step ${cls}"><b>${n}</b><span>${esc(name)}</span></span>`;
      }).join("")}
    </div>`;
  const stepOne = `<div class="sync-form-grid">
      ${field("name", "显示名称", "留空自动生成")}
      <div class="sync-field"><label>协议${req(true)}</label>${syncSelectHTML("backend", SYNC_BACKEND_OPTIONS, v.backend)}</div>
      ${field("host", "主机地址", "IP 或主机名", { required: true })}
      ${field("port", "端口", syncPortHint(v.backend), { required: true, extra: 'inputmode="numeric"' })}
      ${field("username", "用户名", "登录账号", { required: true })}
      <div class="sync-field">
        <label>密码${req(true)}</label>
        <input class="sync-input" data-sync-field="password" type="password" value="${esc(v.password ?? "")}" placeholder="${form.hasSavedCredential ? "已保存，留空表示不改" : "该账号的服务器密码"}" spellcheck="false" autocomplete="new-password">
      </div>
    </div>`;
  const stepTwo = `<div class="sync-form-grid">
      <div class="sync-field">
        <label>电脑端路径${req(true)}</label>
        <div class="sync-path-wrap">
          <input class="sync-input" data-sync-field="source" type="text" value="${esc(v.source ?? "")}" placeholder="本机目录绝对路径" spellcheck="false" autocomplete="off">
          <button type="button" class="sync-path-pick" data-act="sync-pick-folder" title="选择文件夹" aria-label="选择文件夹">
            <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M1.75 4.25A1.25 1.25 0 0 1 3 3h3l1.3 1.5H13A1.25 1.25 0 0 1 14.25 5.75v5.5A1.25 1.25 0 0 1 13 12.5H3a1.25 1.25 0 0 1-1.25-1.25v-7Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/></svg>
          </button>
        </div>
      </div>
      <div class="sync-field">
        <label>NAS 远端路径${req(true)}</label>
        <div class="sync-path-wrap">
          <input class="sync-input" data-sync-field="path" type="text" value="${esc(v.path ?? "")}" placeholder="${esc(syncRemotePathHint(v.backend))}" spellcheck="false" autocomplete="off">
          <button type="button" class="sync-path-pick" data-act="sync-browse-remote" title="浏览远端目录" aria-label="浏览远端目录">
            <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M1.75 4.25A1.25 1.25 0 0 1 3 3h3l1.3 1.5H13A1.25 1.25 0 0 1 14.25 5.75v5.5A1.25 1.25 0 0 1 13 12.5H3a1.25 1.25 0 0 1-1.25-1.25v-7Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/></svg>
          </button>
        </div>
      </div>
    </div>
      <div class="sync-field">
        <label>同步范围${req(true)}</label>
        <button type="button" class="sync-scope-trigger" data-act="sync-tree-open" aria-haspopup="dialog" aria-expanded="false">
          <span data-sync-tree-summary>${esc(syncTreeSummary(tree))}</span>
          <i class="sync-caret" aria-hidden="true"></i>
        </button>
        <div class="sync-field-hint">勾选的文件夹会同步，未勾选的不会同步</div>
      </div>`;
  const stepThree = `<div class="sync-form-grid">
      <div class="sync-field"><label>同步策略${req(true)}</label>${syncSelectHTML("mode", SYNC_MODE_OPTIONS, v.mode || "copy")}</div>
      <div class="sync-field"><label>触发方式${req(true)}</label>${syncSelectHTML("trigger", SYNC_TRIGGER_OPTIONS, v.trigger)}</div>
      <div class="sync-field" data-sync-field-row="interval" ${v.trigger === "interval" ? "" : "hidden"}>
        <label>定时间隔（秒）<i class="sync-req" aria-hidden="true">*</i></label>
        <input class="sync-input" data-sync-field="interval" type="text" value="${esc(v.interval ?? "")}" placeholder="仅定时需要，如 1800" spellcheck="false" autocomplete="off" inputmode="numeric">
      </div>
      ${field("transfers", "任务内并发（1–16）", "4", { extra: 'inputmode="numeric"' })}
      ${field("bandwidth_limit_mb", "全局限速 MB/s（0=不限）", "0", { extra: 'inputmode="numeric"' })}
    </div>`;
  const stepFour = `<div class="sync-field sync-rules">
      <label>自定义排除规则（每行一条）</label>
      <textarea data-sync-field="excludeText" rows="3" placeholder="*.tmp&#10;node_modules/**">${esc(v.excludeText || "")}</textarea>
    </div>
    <div class="sync-field sync-rules">
      <label>自定义包含规则（每行一条）</label>
      <textarea data-sync-field="includeText" rows="3" placeholder="*.md&#10;photos/**">${esc(v.includeText || "")}</textarea>
    </div>`;
  const body = step === 1 ? stepOne : step === 2 ? stepTwo : step === 3 ? stepThree : stepFour;
  const isLast = step >= 4;
  return `
    <div class="overlay">
      <div class="add-panel sync-form-panel" role="dialog" aria-modal="true" aria-label="${form.editingId ? "编辑同步任务" : "新建同步任务"}">
        <div class="add-head">
          <span class="add-title">${form.editingId ? "编辑同步任务" : "新建同步任务"}</span>
          <button class="fb-close" data-act="sync-form-close" title="关闭" aria-label="关闭" ${form.busy ? "disabled" : ""}>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
          </button>
        </div>
        <div class="sync-form-body">
          ${stepBar}
          ${body}
          <div class="add-error">${esc(form.error || "")}</div>
        </div>
        <div class="add-foot sync-form-foot">
          <div class="sync-foot-side">
            ${step > 1 ? `<button class="btn" data-act="sync-form-prev" ${form.busy ? "disabled" : ""}>上一步</button>` : ""}
          </div>
          <div class="sync-foot-end">
            <button class="btn" data-act="sync-form-close" ${form.busy ? "disabled" : ""}>取消</button>
            <button class="btn primary" data-act="${isLast ? "sync-form-submit" : "sync-form-next"}" ${form.busy ? "disabled" : ""}>${form.busy ? (step === 1 ? "正在检测…" : "正在保存") : isLast ? "保存并预览" : step === 1 ? "检测连通性并继续" : "下一步"}</button>
          </div>
        </div>
      </div>
    </div>`;
}

const syncPreviewAnim = {
  taskId: null,
  current: {
    files: 0, bytes: 0, excluded: 0, failures: 0,
    newFiles: 0, over: 0, same: 0, only: 0, transferBytes: 0
  },
  raf: 0,
  last: 0
};

const SYNC_POLICY_LABELS = {
  compare: "比较后覆盖",
  ignore: "不覆盖同名文件",
  cutoff: "截止时间前视为相同",
  pause: "暂不执行"
};

function syncCutoffText(date) {
  const pad = (value) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function syncCutoffDefault() {
  return syncCutoffText(new Date());
}

function syncCutoffFromMs(ms) {
  const date = new Date(Number(ms));
  return Number.isFinite(date.getTime()) ? syncCutoffText(date) : syncCutoffDefault();
}

function syncCutoffValid(text) {
  const ms = Date.parse(text || "");
  return Number.isFinite(ms) && ms > 0;
}

function syncPreviewPolicyFields(report) {
  const stored = report && report.conflict_policy;
  const saved = Boolean(stored && SYNC_POLICY_LABELS[stored]);
  return {
    diff: (report && report.preview_diff) || null,
    diffError: (report && report.preview_diff_error) || "",
    choiceRequired: Boolean(report && report.conflict_choice_required),
    policySaved: saved,
    policy: saved ? stored : "compare",
    cutoff: report && report.conflict_cutoff_ms ? syncCutoffFromMs(report.conflict_cutoff_ms) : syncCutoffDefault(),
    policyOpen: false
  };
}

function syncPreviewResetAnim(taskId) {
  syncPreviewAnim.taskId = taskId;
  syncPreviewAnim.current = {
    files: 0, bytes: 0, excluded: 0, failures: 0,
    newFiles: 0, over: 0, same: 0, only: 0, transferBytes: 0
  };
  syncPreviewAnim.last = 0;
}

/* 按当前选中的同名文件策略，从两侧对比结果推出四张卡与将传输字节。 */
function syncDiffPolicyStats(preview) {
  const diff = preview.diff;
  const list = diff.overwrite || [];
  const newFiles = Number(diff.new_files) || 0;
  const targetOnly = Number(diff.target_only) || 0;
  const baseSame = Number(diff.same_files) || 0;
  const newBytes = Number(diff.new_bytes) || 0;
  if (preview.policy === "ignore") {
    return { newFiles, over: 0, same: baseSame + list.length, only: targetOnly, transferBytes: newBytes };
  }
  if (preview.policy === "cutoff") {
    const cut = Date.parse(preview.cutoff || "");
    if (Number.isFinite(cut) && cut > 0) {
      let over = 0;
      let skipped = 0;
      let bytes = newBytes;
      for (const item of list) {
        if (Number(item.modified_ms) >= cut) {
          over += 1;
          bytes += Number(item.size) || 0;
        } else {
          skipped += 1;
        }
      }
      return { newFiles, over, same: baseSame + skipped, only: targetOnly, transferBytes: bytes };
    }
  }
  const totalOverBytes = list.reduce((sum, item) => sum + (Number(item.size) || 0), 0);
  return { newFiles, over: list.length, same: baseSame, only: targetOnly, transferBytes: newBytes + totalOverBytes };
}

/* 数字目标值：运行中读实时进度，完成后读最终报告、两侧对比与异步排除数。 */
function syncPreviewTarget(preview) {
  const diff = preview.diff;
  if (!preview.loading && preview.report) {
    const r = preview.report;
    const excluded = preview.excluded == null ? null : Number(preview.excluded) || 0;
    if (diff && Number(diff.target_files) > 0) {
      return { ...syncDiffPolicyStats(preview), excluded };
    }
    if (diff) {
      return {
        newFiles: Number(diff.new_files) || 0,
        files: Number(r.files) || 0,
        bytes: Number(r.bytes) || 0,
        excluded
      };
    }
    return {
      files: Number(r.files) || 0,
      bytes: Number(r.bytes) || 0,
      excluded,
      failures: (r.failures && r.failures.length) || 0
    };
  }
  const task = syncTaskOf(preview.taskId);
  const p = task && task.progress;
  const live = p && (p.state === "dry_run" || p.state === "running") ? p : null;
  return {
    files: live ? Number(live.transfers) || 0 : 0,
    bytes: live ? Number(live.bytes) || 0 : 0,
    excluded: null,
    failures: live ? Number((live.failures && live.failures.length) || live.errors || 0) : 0
  };
}

/* 等宽 figure space 对称补位：字符串总宽恒定，滚动时居中字形不横向跳。 */
function syncPreviewPad(text, width) {
  const s = String(text);
  if (s.length >= width) return s;
  const gap = width - s.length;
  const left = Math.floor(gap / 2);
  return "\u2007".repeat(left) + s + "\u2007".repeat(gap - left);
}

/* 句子里的数字不需要补位，补位字符会把标签两侧撑出大段空白。 */
function syncPreviewTrim(text) {
  return String(text).replace(/^[\u2007 ]+|[\u2007 ]+$/g, "");
}

function syncPreviewShown(preview) {
  const zero = {
    files: 0, bytes: 0, excluded: 0, failures: 0,
    newFiles: 0, over: 0, same: 0, only: 0, transferBytes: 0
  };
  const cur = syncPreviewAnim.taskId === preview.taskId ? syncPreviewAnim.current : zero;
  const excludedText = preview.excludedFailed
    ? "—"
    : preview.excluded == null
      ? "…"
      : Math.round(cur.excluded);
  return {
    files: syncPreviewPad(Math.round(cur.files), 8),
    bytes: syncPreviewPad(fmtSyncBytes(Math.round(cur.bytes)), 11),
    excluded: syncPreviewPad(excludedText, 8),
    failures: syncPreviewPad(Math.round(cur.failures), 8),
    newFiles: syncPreviewPad(Math.round(cur.newFiles), 8),
    over: syncPreviewPad(Math.round(cur.over), 8),
    same: syncPreviewPad(Math.round(cur.same), 8),
    only: syncPreviewPad(Math.round(cur.only), 8),
    transferBytes: fmtSyncBytes(Math.round(cur.transferBytes))
  };
}

function syncPreviewWriteDom(preview) {
  const shown = syncPreviewShown(preview);
  document.querySelectorAll("[data-sync-preview-stat]").forEach((node) => {
    const key = node.dataset.syncPreviewStat;
    if (!(key in shown)) return;
    const value = node.closest(".sync-preview-warn") ? syncPreviewTrim(shown[key]) : shown[key];
    if (node.textContent !== value) node.textContent = value;
  });
}

/* 每次预览从 0 滚向目标值；只改文本不重绘 DOM，避免打断顶部旋转动画。 */
function syncPreviewAnimStep(now) {
  const sync = state.sync;
  const preview = sync && sync.preview;
  const anim = syncPreviewAnim;
  if (!preview) {
    anim.raf = 0;
    anim.taskId = null;
    return;
  }
  if (anim.taskId !== preview.taskId) syncPreviewResetAnim(preview.taskId);
  const target = syncPreviewTarget(preview);
  const dt = anim.last ? Math.min(120, now - anim.last) : 16;
  anim.last = now;
  const k = 1 - Math.exp(-dt / 180);
  let moving = false;
  for (const key of Object.keys(target)) {
    const to = target[key];
    if (to == null) continue;
    if (!(key in anim.current)) anim.current[key] = 0;
    const diff = to - anim.current[key];
    const snap = Math.max(0.5, Math.abs(to) * 0.0001);
    if (Math.abs(diff) < snap) {
      anim.current[key] = to;
    } else {
      anim.current[key] += diff * k;
      moving = true;
    }
  }
  syncPreviewWriteDom(preview);
  const excludedReady = preview.excluded != null || !!preview.excludedFailed;
  const allSettled = !preview.loading && !!preview.report && excludedReady && !moving;
  if (allSettled) {
    anim.raf = 0;
    anim.last = 0;
    if (!preview.settled) {
      preview.settled = true;
      // 只就地换图标，不整窗重绘，否则切对勾那一下会闪。
      const stage = document.querySelector(".sync-preview-stage");
      if (stage) stage.outerHTML = syncPreviewSuccessHTML();
    }
    return;
  }
  if (moving) {
    anim.raf = requestAnimationFrame(syncPreviewAnimStep);
  } else {
    anim.raf = 0;
    anim.last = 0;
  }
}

function syncKickPreviewAnim() {
  const anim = syncPreviewAnim;
  if (anim.raf) return;
  anim.last = 0;
  anim.raf = requestAnimationFrame(syncPreviewAnimStep);
}

/* 预览运行中只就地改数字，不重绘 DOM，否则顶部旋转动画每秒会重新起转。 */
function syncPatchPreviewLive() {
  const sync = state.sync;
  if (!sync || !sync.preview) return;
  syncKickPreviewAnim();
}

function syncPreviewRingHTML() {
  return `<div class="sync-preview-stage">
        <div class="add-ring" role="status" aria-label="正在预览">
          <div class="add-ring-halo" aria-hidden="true"></div>
        <div class="add-ring-spin">
          <svg viewBox="0 0 108 108" aria-hidden="true">
            <circle class="add-ring-track" cx="54" cy="54" r="37"></circle>
            <circle class="add-ring-arc" cx="54" cy="54" r="37"></circle>
          </svg>
        </div>
        </div>
      </div>`;
}

function syncPreviewSuccessHTML() {
  return `<div class="sync-preview-stage is-success">
        <svg class="sync-preview-tick" viewBox="0 0 52 52" width="52" height="52" role="img" aria-label="预览完成">
          <circle class="sync-preview-tick-disc" cx="26" cy="26" r="26"></circle>
          <path class="sync-preview-tick-line" d="M 14 27 L 22 35 L 38 18"></path>
        </svg>
      </div>`;
}

function syncPreviewPolicyOption(preview, value, title, desc) {
  const active = preview.policy === value;
  return `<div class="sync-policy-option${active ? " on" : ""}">
      <button class="sync-policy-option-main" data-act="sync-policy-pick" data-id="${value}" role="radio" aria-checked="${active ? "true" : "false"}">
        <i class="sync-policy-dot"></i>
        <span><b>${title}</b><em>${desc}</em></span>
      </button>
      ${value === "cutoff" && active ? `<input class="sync-policy-cutoff" type="datetime-local" data-sync-policy-cutoff value="${esc(preview.cutoff)}" aria-label="截止时间">` : ""}
    </div>`;
}

function syncPreviewPolicyPopoverHTML(preview) {
  return `<div class="sync-policy-popover" role="dialog" aria-label="冲突文件处理方式">
      <div class="sync-policy-popover-head">
        <span>冲突文件处理方式</span>
        <small class="sync-policy-popover-sub">仅首次执行前询问，选定后按此方式同步，不再重复询问</small>
      </div>
      <div class="sync-policy-options" role="radiogroup" aria-label="冲突文件处理方式">
        ${syncPreviewPolicyOption(preview, "compare", "比较后覆盖", "按大小和修改时间比较，不同就覆盖，一致跳过")}
        ${syncPreviewPolicyOption(preview, "ignore", "不覆盖同名文件", "目标已有的同名文件一律不动，只传新增")}
        ${syncPreviewPolicyOption(preview, "cutoff", "截止时间前视为相同", "两边都有的同名文件，源端早于该时间的跳过覆盖")}
        ${syncPreviewPolicyOption(preview, "pause", "暂不执行，等人工处理", "关闭后任务保持挂起，下次执行仍会询问")}
      </div>
    </div>`;
}

/* 浮层贴「同名文件处理」的当前值展开：正文区滚走或面板变窄时不跟触发器分离，也不被滚动区裁剪。 */
function syncPositionPolicyPopover() {
  const trigger = document.querySelector("[data-act='sync-policy-toggle']");
  const popover = document.querySelector(".sync-policy-popover");
  if (!trigger || !popover) return;
  const rect = trigger.getBoundingClientRect();
  const gap = 6;
  const margin = 8;
  const width = Math.min(rect.width, window.innerWidth - margin * 2);
  popover.style.width = `${Math.round(width)}px`;
  popover.style.maxHeight = "";
  const height = popover.offsetHeight;
  const spaceBelow = window.innerHeight - rect.bottom - gap - margin;
  const spaceAbove = rect.top - gap - margin;
  let top = rect.bottom + gap;
  if (height > spaceBelow && spaceAbove > spaceBelow) {
    top = Math.max(margin, rect.top - gap - height);
  } else if (height > spaceBelow) {
    popover.style.maxHeight = `${Math.max(120, spaceBelow)}px`;
  }
  let left = rect.left;
  if (left + width > window.innerWidth - margin) left = window.innerWidth - margin - width;
  if (left < margin) left = margin;
  popover.style.top = `${Math.round(top)}px`;
  popover.style.left = `${Math.round(left)}px`;
}

function syncPreviewOverlayHTML() {
  const sync = syncState();
  const preview = sync.preview;
  if (!preview) return "";
  const loading = !!preview.loading;
  const error = preview.error || "";
  const conflicts = preview.conflicts || [];
  const skipped = preview.skippedDirs || [];
  const diff = preview.diff || null;
  const diffError = preview.diffError || "";
  const targetNonEmpty = !loading && !error && !diffError && !!diff && Number(diff.target_files) > 0;
  const targetEmpty = !loading && !error && !diffError && !!diff && Number(diff.target_files) === 0;
  const choiceVisible = targetNonEmpty && !!preview.choiceRequired;
  const policyVisible = targetNonEmpty && (choiceVisible || !!preview.policySaved);
  const cutoffBad = choiceVisible && preview.policy === "cutoff" && !syncCutoffValid(preview.cutoff);
  const paused = choiceVisible && preview.policy === "pause";
  const canRun = !loading && !error && !paused && !cutoffBad;
  // 对勾只在预览结束且下方数字滚完（含异步排除数落定）后出现；滚动期间环继续转。
  const spinning = loading || !preview.settled;
  const stats = syncPreviewShown(preview);
  const title = preview.taskName || preview.taskId || "";
  const ring = syncPreviewRingHTML();
  const success = syncPreviewSuccessHTML();
  let cards;
  if (targetNonEmpty) {
    cards = `<div class="sync-preview-stats">
          <div><span>新增</span><b data-sync-preview-stat="newFiles">${esc(stats.newFiles)}</b></div>
          <div class="is-warn"><span>覆盖</span><b data-sync-preview-stat="over">${esc(stats.over)}</b></div>
          <div><span>相同跳过</span><b data-sync-preview-stat="same">${esc(stats.same)}</b></div>
          <div class="is-muted"><span>目标独有</span><b data-sync-preview-stat="only">${esc(stats.only)}</b></div>
        </div>`;
  } else if (targetEmpty) {
    cards = `<div class="sync-preview-stats">
          <div><span>新增</span><b data-sync-preview-stat="newFiles">${esc(stats.newFiles)}</b></div>
          <div><span>将传输文件</span><b data-sync-preview-stat="files">${esc(stats.files)}</b></div>
          <div><span>将传输字节</span><b data-sync-preview-stat="bytes">${esc(stats.bytes)}</b></div>
          <div><span>按规则排除</span><b data-sync-preview-stat="excluded">${esc(stats.excluded)}</b></div>
        </div>`;
  } else {
    cards = `<div class="sync-preview-stats">
          <div><span>将传输文件</span><b data-sync-preview-stat="files">${esc(stats.files)}</b></div>
          <div><span>将传输字节</span><b data-sync-preview-stat="bytes">${esc(stats.bytes)}</b></div>
          <div><span>按规则排除</span><b data-sync-preview-stat="excluded">${esc(stats.excluded)}</b></div>
          <div><span>失败/跳过</span><b data-sync-preview-stat="failures">${esc(stats.failures)}</b></div>
        </div>`;
  }
  const targetNote = targetNonEmpty
    ? `<div class="sync-preview-warn"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 3L2 20h20L12 3z"/><path d="M12 10v4"/><path d="M12 17h.01"/></svg><span>目标目录已有 ${Number(diff.target_files) || 0} 个文件，其中 ${Number(diff.same_name) || 0} 个与源同名 · 按规则排除 <b data-sync-preview-stat="excluded">${esc(syncPreviewTrim(stats.excluded))}</b> 个 · 将传输 <b data-sync-preview-stat="transferBytes">${esc(syncPreviewTrim(stats.transferBytes))}</b></span></div>`
    : "";
  const diffNote = !loading && !error && diffError
    ? `<div class="sync-preview-warn" title="${esc(diffError)}"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 3L2 20h20L12 3z"/><path d="M12 10v4"/><path d="M12 17h.01"/></svg><span>目标目录对比未完成：${esc(diffError)}；将按默认比较方式同步</span></div>`
    : "";
  const policyRow = policyVisible
    ? `<div class="sync-policy-row">
          <span class="sync-policy-caption">同名文件处理</span>
          <button class="btn sync-policy-trigger"${choiceVisible ? ` data-act="sync-policy-toggle" aria-expanded="${preview.policyOpen ? "true" : "false"}"` : ` disabled aria-disabled="true" title="已保存的处理方式"`}>
            <span>${esc(SYNC_POLICY_LABELS[preview.policy] || SYNC_POLICY_LABELS.compare)}</span>
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>
          </button>
        </div>`
    : "";
  const footNote = targetNonEmpty
    ? (paused
      ? `<div class="sync-preview-foot is-warn">已选暂不执行：关闭后任务保持挂起，不会写入任何文件</div>`
      : cutoffBad
        ? `<div class="sync-preview-foot is-warn">请填写有效的截止时间</div>`
        : "")
    : "";
  const popover = choiceVisible && preview.policyOpen ? syncPreviewPolicyPopoverHTML(preview) : "";
  const body = error
    ? `<p class="sync-preview-lead">预览未完成：${esc(error)}</p>`
    : `${spinning ? ring : success}
        ${cards}
        ${targetNote}
        ${diffNote}
        ${policyRow}
        ${!loading && conflicts.length ? `<div class="sync-preview-note"><b>发现 ${conflicts.length} 组大小写冲突，新增文件将加 _conflict 后缀后同步</b>${conflicts.slice(0, 6).map((group) => `<span>${esc(group.join(" / "))}</span>`).join("")}</div>` : ""}
        ${!loading && skipped.length ? `<div class="detail-note">以下目录条目超过上限，已跳过冲突检测：${esc(skipped.join("、"))}</div>` : ""}
        ${!loading && preview.warning ? `<div class="detail-note">${esc(preview.warning)}</div>` : ""}
        ${!loading && preview.report && preview.report.message ? `<div class="detail-note">${esc(preview.report.message)}</div>` : ""}`;
  syncKickPreviewAnim();
  return `<div class="overlay">
    <div class="add-panel sync-preview-panel" role="dialog" aria-modal="true" aria-label="任务预览">
      <div class="add-head sync-preview-head">
        <div class="sync-preview-title">
          <span class="add-title">任务预览</span>
          <span class="sync-preview-sub">${esc(title)}${title ? " · " : ""}仅检查，不写入任何文件</span>
        </div>
        <button class="fb-close" data-act="sync-preview-cancel" aria-label="关闭"><svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg></button></div>
      <div class="sync-preview-body">
        ${body}
      </div>
      ${popover}
      <div class="add-foot">
        ${footNote}
        <button class="btn" data-act="sync-preview-cancel">${canRun || paused || cutoffBad ? "暂不执行" : loading || error ? "关闭" : "暂不执行"}</button>
        ${!loading && !error ? `<button class="btn primary" data-act="sync-preview-confirm" data-id="${esc(preview.taskId)}" ${sync.busy || !canRun ? "disabled" : ""}>执行同步</button>` : ""}
      </div>
    </div>
  </div>`;
}

function syncHostKeyOverlayHTML() {
  const sync = syncState();
  const hostKey = sync.hostKey;
  if (!hostKey) return "";
  const keys = hostKey.keys || [];
  return `<div class="overlay">
    <div class="add-panel sync-preview-panel" role="dialog" aria-modal="true" aria-label="确认 SFTP 主机指纹">
      <div class="add-head"><span class="add-title">${hostKey.scanned ? "确认 SFTP 主机指纹" : "扫描 SFTP 主机指纹"}</span>
        <button class="fb-close" data-act="sync-hostkey-cancel" aria-label="关闭"><svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg></button></div>
      <div class="sync-preview-body">
        ${hostKey.error ? `<div class="detail-note s-snagged">${esc(hostKey.error)}</div>` : ""}
        ${!hostKey.scanned ? `<p class="sync-preview-lead">需要用 ssh-keyscan 读取 ${esc(hostKey.host)} 的公钥并展示 SHA256 指纹，确认后才会写入并允许连接。</p>` : (keys.length ? `<p class="sync-preview-lead">请核对下面的指纹（与 NAS 上显示的一致）后再确认：</p><div class="sync-key-list">${keys.map((k) => `<div class="sync-key-row"><b>${esc(k.key_type)}</b><code>${esc(k.fingerprint)}</code></div>`).join("")}</div>` : '<div class="detail-note s-snagged">没有取到主机公钥</div>')}
      </div>
      <div class="add-foot">
        <button class="btn" data-act="sync-hostkey-cancel">取消</button>
        ${!hostKey.scanned ? `<button class="btn primary" data-act="sync-hostkey-scan" data-id="${esc(hostKey.taskId)}" ${sync.busy ? "disabled" : ""}>${sync.busy ? "正在扫描" : "开始扫描"}</button>` : `<button class="btn primary" data-act="sync-hostkey-confirm" data-id="${esc(hostKey.taskId)}" ${sync.busy || !keys.length ? "disabled" : ""}>确认并保存</button>`}
      </div>
    </div>
  </div>`;
}

function syncRemoteDraft() {
  const d = draftFromSyncForm();
  return {
    backend: d.backend,
    host: d.host,
    port: d.port,
    credential_host: d.credential_host,
    username: d.username,
    password: d.password,
    path: d.path
  };
}

async function syncLoadRemoteDir(path, opts) {
  const sync = syncState();
  const browse = sync.remoteBrowse;
  if (!browse) return;
  const allowCertPrompt = !opts || opts.allowCertPrompt !== false;
  browse.loading = true;
  browse.error = "";
  const draft = { ...browse.draft, path: path || "" };
  browse.draft = draft;
  render();
  try {
    const view = await bridge.syncBrowseRemote(draft);
    if (!sync.remoteBrowse) return;
    sync.remoteBrowse.view = view;
    sync.remoteBrowse.loading = false;
  } catch (err) {
    if (!sync.remoteBrowse) return;
    sync.remoteBrowse.view = null;
    sync.remoteBrowse.loading = false;
    sync.remoteBrowse.error = String(err);
    if (allowCertPrompt && state.sync.form.open && draft.backend === "webdav" && syncRemoteCertError(String(err))) {
      render();
      await syncOpenWebdavCert(draft.host, syncEffectivePort(draft), { type: "browse" });
      return;
    }
  }
  render();
}

/* 远端目录选择：列表由 rclone 按协议返回，path 是各协议可直接填写的最终形态。 */
function syncRemoteBrowseOverlayHTML() {
  const sync = syncState();
  const browse = sync.remoteBrowse;
  if (!browse) return "";
  const view = browse.view;
  const backend = browse.draft.backend;
  const current = view ? view.path : String(browse.draft.path || "");
  const rootLabel = backend === "smb" ? "共享根目录" : "/";
  const entries = (view && view.entries) || [];
  const canChoose = Boolean(view) && !browse.loading && !browse.error && !(backend === "smb" && !current);
  const hasParent = Boolean(view) && view.parent !== null && view.parent !== undefined;
  return `<div class="overlay">
    <div class="add-panel sync-preview-panel" role="dialog" aria-modal="true" aria-label="选择远端目录">
      <div class="add-head"><span class="add-title">选择远端目录</span>
        <button class="fb-close" data-act="sync-remote-cancel" aria-label="关闭"><svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg></button></div>
      <div class="sync-preview-body">
        <div class="sync-remote-bar">
          <span class="sync-remote-current" title="${esc(current || rootLabel)}">${esc(current || rootLabel)}</span>
          <button class="btn" data-act="sync-remote-root" ${sync.form.busy ? "disabled" : ""}>根目录</button>
          ${hasParent ? `<button class="btn" data-act="sync-remote-up" ${sync.form.busy ? "disabled" : ""}>上一级</button>` : ""}
        </div>
        ${view && view.notice ? `<div class="detail-note">${esc(view.notice)}</div>` : ""}
        ${browse.error ? `<div class="detail-note s-snagged sync-remote-error">${esc(browse.error)}</div><div class="sync-field-hint">可点上方「根目录」重试，或关闭后检查连接信息与路径。</div>` : ""}
        ${browse.loading
          ? `<p class="sync-preview-lead">正在读取远端目录…</p>`
          : entries.length
            ? `<div class="sync-remote-list">${entries.map((item) => `<button class="sync-remote-item" data-act="sync-remote-enter" data-id="${esc(item.path)}"><span>${esc(item.name)}</span><em>进入</em></button>`).join("")}</div>`
            : browse.error ? "" : `<p class="sync-preview-lead">这个目录下没有子目录</p>`}
      </div>
      <div class="add-foot">
        <button class="btn" data-act="sync-remote-cancel">取消</button>
        <button class="btn primary sync-remote-choose" data-act="sync-remote-choose" ${canChoose ? "" : "disabled"}>选择此目录</button>
      </div>
    </div>
  </div>`;
}

function syncWebdavCertOverlayHTML() {
  const sync = syncState();
  const item = sync.webdavCert;
  if (!item) return "";
  const cert = item.cert;
  return `<div class="overlay">
    <div class="add-panel sync-preview-panel" role="dialog" aria-modal="true" aria-label="确认 WebDAV 服务器证书">
      <div class="add-head"><span class="add-title">确认 WebDAV 服务器证书</span>
        <button class="fb-close" data-act="sync-webdavcert-cancel" aria-label="关闭"><svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg></button></div>
      <div class="sync-preview-body">
        <p class="sync-preview-lead">${esc(item.host)}:${item.port} 的 HTTPS 证书不受系统信任。请核对下面的指纹与 NAS 上的证书一致后确认；确认后按证书指纹信任，换 IP 地址只要证书没变就不再要求确认，证书更换后会重新提示。</p>
        ${item.loading ? `<p class="sync-preview-lead">正在读取服务器证书…</p>` : ""}
        ${item.error ? `<div class="detail-note s-snagged sync-remote-error">${esc(item.error)}</div>` : ""}
        ${cert ? `<div class="sync-key-list">
            <div class="sync-key-row"><b>主体</b><code>${esc(cert.subject || "—")}</code></div>
            <div class="sync-key-row"><b>SHA256 指纹</b><code>${esc(cert.fingerprint)}</code></div>
            <div class="sync-key-row"><b>有效期至</b><code>${esc(cert.not_after || "—")}</code></div>
          </div>` : ""}
      </div>
      <div class="add-foot">
        <button class="btn" data-act="sync-webdavcert-cancel">取消</button>
        ${item.error ? `<button class="btn" data-act="sync-webdavcert-retry" ${sync.busy ? "disabled" : ""}>重新读取</button>` : ""}
        <button class="btn primary" data-act="sync-webdavcert-confirm" ${cert && !item.loading ? "" : "disabled"}>确认并信任</button>
      </div>
    </div>
  </div>`;
}

function syncOverlayHTML() {
  return `${syncFormOverlayHTML()}${syncRemoteBrowseOverlayHTML()}${syncWebdavCertOverlayHTML()}${syncPreviewOverlayHTML()}${syncHostKeyOverlayHTML()}`;
}

function emptySyncDraft() {
  return {
    id: "",
    name: "",
    backend: "smb",
    mode: "copy",
    host: "",
    port: "",
    path: "",
    credential_host: "",
    username: "",
    password: "",
    source: "",
    trigger: "manual",
    interval: "",
    transfers: "4",
    max_parallel_tasks: String((state.model && state.model.sync && state.model.sync.max_parallel_tasks) || 1),
    bandwidth_limit_mb: String((state.model && state.model.sync && state.model.sync.bandwidth_limit_mb) || 0),
    includeText: "",
    excludeText: ""
  };
}

async function openSyncForm(task) {
  const sync = syncState();
  if (state.live) {
    try {
      const history = await bridge.syncFormHistory();
      if (history) sync.history = history;
    } catch (err) {
      /* 历史建议读不到只影响补全，不挡新建与编辑。 */
    }
  }
  const history = sync.history || {};
  const values = emptySyncDraft();
  let tree = [];
  if (task) {
    values.id = task.id;
    values.name = task.name || "";
    values.backend = task.backend;
    values.mode = task.mode || "copy";
    values.host = task.host;
    values.port = String(task.port || "");
    values.path = task.path;
    values.credential_host = "";
    values.username = "";
    values.password = "";
    values.source = task.source;
    values.trigger = task.trigger;
    values.interval = task.interval != null ? String(task.interval) : "";
    values.transfers = String(task.transfers || 4);
    values.includeText = (task.include || []).join("\n");
    values.excludeText = (task.exclude || []).join("\n");
    tree = (task.tree || []).map((e) => ({ path: e.path, included: !!e.included, dir: e.dir !== false }));
  } else {
    tree = [{ path: "/", included: true, dir: true }];
    const lastPort = (history.last_success_ports || {})[values.backend];
    if (lastPort) values.port = String(lastPort);
  }
  syncHideSuggest();
  syncTreeClosePopover();
  sync.form = { open: true, editingId: task ? task.id : null, step: 1, values, tree, treeView: null, error: "", busy: false, hasSavedCredential: false, autoUser: "" };
  render();
  syncLookupCredential();
}

/* 主机填过就用凭据库回填：有存过的账号就带出用户名、密码填掩码；没有就留空手填。
   明文密码不下发到界面，掩码只是「已保存」占位，提交时按留空处理。 */
let syncCredentialSeq = 0;
async function syncLookupCredential() {
  const sync = syncState();
  const form = sync.form;
  if (!form.open || !state.live) return;
  const host = String(form.values.host || "").trim();
  const seq = ++syncCredentialSeq;
  let hint = null;
  if (host) {
    try {
      hint = await bridge.syncCredentialHint(host);
    } catch (err) {
      hint = null;
    }
  }
  if (seq !== syncCredentialSeq || !sync.form.open) return;
  if (String(sync.form.values.host || "").trim() !== host) return;
  const values = sync.form.values;
  const auto = sync.form.autoUser || "";
  const currentUser = String(values.username || "").trim();
  if (hint && hint.user) {
    if (!currentUser || currentUser === auto) values.username = hint.user;
    sync.form.autoUser = hint.user;
  } else if (auto && currentUser === auto) {
    values.username = "";
    sync.form.autoUser = "";
  }
  const hasPwd = Boolean(hint && hint.has_password);
  sync.form.hasSavedCredential = hasPwd;
  const currentPass = String(values.password || "");
  if (hasPwd) {
    if (!currentPass || currentPass === PASSWORD_MASK) values.password = PASSWORD_MASK;
  } else if (currentPass === PASSWORD_MASK) {
    values.password = "";
  }
  const userInput = document.querySelector("[data-sync-field='username']");
  if (userInput && userInput.value !== values.username) userInput.value = values.username;
  const passInput = document.querySelector("[data-sync-field='password']");
  if (passInput) {
    if (passInput.value !== values.password) passInput.value = values.password;
    passInput.placeholder = hasPwd ? "已保存，留空表示不改" : "该账号的服务器密码";
  }
}

function closeSyncForm() {
  const sync = syncState();
  if (sync.form.busy) return;
  syncHideSuggest();
  syncTreeClosePopover();
  sync.form.open = false;
  render();
}

function syncTreeSet(tree, path, included, dir) {
  const clean = String(path).replace(/^\/+|\/+$/g, "");
  const key = clean || "/";
  const next = tree.filter((e) => e.path !== key);
  next.push({ path: key, included, dir: Boolean(dir) });
  return next;
}

function draftFromSyncForm() {
  const sync = syncState();
  const v = sync.form.values;
  const lines = (text) => String(text || "").split(/\r?\n/).map((x) => x.trim()).filter(Boolean);
  const num = (value) => {
    const text = String(value ?? "").trim();
    if (!text) return null;
    const n = Number(text);
    return Number.isFinite(n) ? Math.trunc(n) : null;
  };
  return {
    id: String(v.id || "").trim(),
    name: String(v.name || "").trim(),
    source: String(v.source || "").trim(),
    backend: String(v.backend || "smb"),
    host: String(v.host || "").trim(),
    port: num(v.port),
    path: String(v.path || "").trim(),
    credential_host: String(v.credential_host || "").trim(),
    username: String(v.username || "").trim(),
    password: v.password === PASSWORD_MASK ? "" : String(v.password || ""),
    trigger: String(v.trigger || "manual"),
    interval: num(v.interval),
    tree: (sync.form.tree || []).filter((e) => e.path).map((e) => ({ path: e.path, included: !!e.included, dir: !!e.dir })),
    include: lines(v.includeText),
    exclude: lines(v.excludeText),
    transfers: num(v.transfers),
    max_parallel_tasks: num(v.max_parallel_tasks),
    bandwidth_limit_mb: num(v.bandwidth_limit_mb)
  };
}

async function refreshSyncSnapshot() {
  if (!state.live) return;
  try {
    const snap = await bridge.syncSnapshot();
    if (state.model) state.model.sync = snap;
    const sync = syncState();
    const tasks = snap.tasks || [];
    if (!sync.selected || !tasks.some((t) => t.id === sync.selected)) {
      sync.selected = tasks[0] ? tasks[0].id : null;
    }
    if (
      sync.selected &&
      (!sync.detailId || sync.detailId !== sync.selected || state.detailLogId === sync.selected)
    ) {
      /* 打开传输日志时每次轮询都重读明细：任务运行期间新写入的文件事件要立刻出现。 */
      await loadSyncDetail(sync.selected);
    }
  } catch (err) {
    /* 同步快照读失败不打断挂载页；下次轮询再试。 */
  }
}

async function loadSyncDetail(id) {
  const sync = syncState();
  if (!state.live || !id || sync.detailLoading === id) return;
  sync.detailLoading = id;
  try {
    const detail = await bridge.syncDetail(id);
    if (sync.selected === id) {
      sync.detail = detail;
      sync.detailId = id;
    }
  } catch (err) {
    if (sync.selected === id) sync.detail = null;
  } finally {
    if (sync.detailLoading === id) sync.detailLoading = null;
  }
}

function syncStepError(form, step) {
  const v = form.values || {};
  if (step === 1) {
    if (!String(v.host || "").trim()) return "请填写主机地址";
    const portText = String(v.port ?? "").trim();
    if (!portText) return "请填写端口";
    const portNum = Number(portText);
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return "端口需为 1–65535 的整数";
    if (!String(v.username || "").trim()) return "请填写用户名";
    const pass = String(v.password || "");
    if (!form.hasSavedCredential && (!pass || pass === PASSWORD_MASK)) return "请填写密码";
  }
  if (step === 2) {
    if (!String(v.source || "").trim()) return "请填写电脑端路径";
    if (!String(v.path || "").trim()) return "请填写 NAS 远端路径";
    if (!(form.tree || []).some((entry) => entry.included)) return "至少勾选一个要同步的文件夹";
  }
  if (step === 3 && v.trigger === "interval") {
    const text = String(v.interval || "").trim();
    const n = Number(text);
    if (!text || !Number.isFinite(n) || n <= 0) return "定时触发需要填写大于 0 的间隔秒数";
  }
  return "";
}

function syncDismissPreviewForRetry(retry) {
  if (!retry || !retry.taskId) return;
  const sync = syncState();
  if (retry.type === "preview" && sync.preview && sync.preview.taskId === retry.taskId) return;
  if (retry.type === "preview" || (retry.type === "trigger" && retry.previewOnly)) {
    bridge.syncPreviewDismiss(retry.taskId).catch(() => {});
  }
}

async function syncFetchPreviewExcluded(taskId) {
  const sync = syncState();
  const pending = sync.preview;
  if (!pending || pending.taskId !== taskId) return;
  try {
    const count = await bridge.syncPreviewExcluded(taskId);
    const current = syncState().preview;
    if (!current || current.taskId !== taskId) return;
    current.excluded = Number(count) || 0;
    current.excludedFailed = false;
  } catch (err) {
    const current = syncState().preview;
    if (!current || current.taskId !== taskId) return;
    current.excluded = null;
    current.excludedFailed = true;
  }
  syncKickPreviewAnim();
}

async function syncTriggerTask(taskId, previewOnly, allowCertPrompt) {
  const sync = syncState();
  const task = syncTaskOf(taskId);
  if (!task) return;
  if (allowCertPrompt === undefined) allowCertPrompt = true;
  if (task.backend === "sftp" && !task.host_keys_ready) {
    sync.hostKey = { taskId, host: task.host, keys: [], scanned: false, error: "" };
    render();
    return;
  }
  if (previewOnly) {
    syncPreviewResetAnim(taskId);
    sync.preview = {
      taskId,
      taskName: task.name || taskId,
      loading: true,
      report: null,
      conflicts: (sync.detail && sync.detail.conflict_groups) || [],
      skippedDirs: (sync.detail && sync.detail.skipped_dirs) || [],
      warning: "",
      error: "",
      excluded: null,
      excludedFailed: false,
      settled: false,
      ...syncPreviewPolicyFields(null)
    };
  }
  sync.busy = true;
  render();
  try {
    const report = await bridge.syncTrigger(taskId, previewOnly);
    sync.busy = false;
    if (task.backend === "webdav" && syncRemoteCertError(report && report.message)) {
      if (allowCertPrompt) {
        await syncOpenWebdavCert(task.host, task.port, {
          type: "trigger",
          taskId,
          previewOnly: Boolean(previewOnly)
        });
        return;
      }
      const message = (report && report.message) || "WebDAV 服务器证书仍未通过校验";
      if (previewOnly && sync.preview && sync.preview.taskId === taskId) {
        sync.preview = { ...sync.preview, loading: false, error: message };
      } else {
        toast(message);
      }
      render();
      return;
    }
    if (report.preview_required) {
      if (!sync.preview || sync.preview.taskId !== taskId) syncPreviewResetAnim(taskId);
      sync.preview = {
        taskId,
        taskName: task.name || taskId,
        loading: false,
        report,
        conflicts: (sync.detail && sync.detail.conflict_groups) || [],
        skippedDirs: (sync.detail && sync.detail.skipped_dirs) || [],
        warning: "",
        error: "",
        excluded: null,
        excludedFailed: false,
        settled: false,
        ...syncPreviewPolicyFields(report)
      };
      syncFetchPreviewExcluded(taskId);
    } else {
      toast(report.status === "success" ? "同步完成" : report.message || `同步结束：${report.status}`);
    }
    await refreshSyncSnapshot();
    await loadSyncDetail(taskId);
  } catch (err) {
    sync.busy = false;
    const message = String(err);
    if (task.backend === "webdav" && syncRemoteCertError(message)) {
      if (allowCertPrompt) {
        render();
        await syncOpenWebdavCert(task.host, task.port, {
          type: "trigger",
          taskId,
          previewOnly: Boolean(previewOnly)
        });
        return;
      }
      if (previewOnly && sync.preview && sync.preview.taskId === taskId) {
        sync.preview = { ...sync.preview, loading: false, error: message };
      } else {
        toast(message);
      }
      render();
      return;
    }
    if (previewOnly && sync.preview && sync.preview.taskId === taskId) {
      sync.preview = { ...sync.preview, loading: false, error: message };
    } else {
      toast(message);
    }
  }
  render();
}

async function syncRetryPreview(taskId, allowCertPrompt) {
  const sync = syncState();
  const task = syncTaskOf(taskId);
  if (!task) return;
  if (allowCertPrompt === undefined) allowCertPrompt = true;
  syncPreviewResetAnim(taskId);
  sync.preview = {
    taskId,
    taskName: task.name || taskId,
    loading: true,
    report: null,
    conflicts: (sync.detail && sync.detail.conflict_groups) || [],
    skippedDirs: (sync.detail && sync.detail.skipped_dirs) || [],
    warning: "",
    error: "",
    excluded: null,
    excludedFailed: false,
    settled: false,
    ...syncPreviewPolicyFields(null)
  };
  render();
  try {
    const report = await bridge.syncTrigger(taskId, true);
    if (task.backend === "webdav" && syncRemoteCertError(report && report.message)) {
      if (allowCertPrompt) {
        await syncOpenWebdavCert(task.host, task.port, { type: "preview", taskId });
        return;
      }
      if (sync.preview && sync.preview.taskId === taskId) {
        sync.preview = {
          ...sync.preview,
          loading: false,
          error: (report && report.message) || "WebDAV 服务器证书仍未通过校验"
        };
      }
      render();
      return;
    }
    if (sync.preview && sync.preview.taskId === taskId) {
      sync.preview = { ...sync.preview, loading: false, report, excluded: null, excludedFailed: false, settled: false, ...syncPreviewPolicyFields(report) };
      syncFetchPreviewExcluded(taskId);
    }
    await refreshSyncSnapshot();
    await loadSyncDetail(taskId);
    if (sync.preview && sync.preview.taskId === taskId) {
      sync.preview = {
        ...sync.preview,
        conflicts: (sync.detail && sync.detail.conflict_groups) || [],
        skippedDirs: (sync.detail && sync.detail.skipped_dirs) || []
      };
    }
  } catch (err) {
    const message = String(err);
    if (task.backend === "webdav" && syncRemoteCertError(message)) {
      if (allowCertPrompt) {
        await syncOpenWebdavCert(task.host, task.port, { type: "preview", taskId });
        return;
      }
      if (sync.preview && sync.preview.taskId === taskId) {
        sync.preview = { ...sync.preview, loading: false, error: message };
      }
      render();
      return;
    }
    if (sync.preview && sync.preview.taskId === taskId) {
      sync.preview = { ...sync.preview, loading: false, error: message };
    }
  }
  render();
}

/* 第一步「检测连通性并继续」：先本地校验，再按草稿实际连远端；通过才进第二步，失败停在原地显示原因。 */
async function syncCheckConnectionStep(allowCertPrompt) {
  const sync = syncState();
  const form = sync.form;
  if (!form.open || form.busy) return;
  if ((form.step || 1) !== 1) return;
  await syncLookupCredential();
  const err = syncStepError(form, 1);
  if (err) {
    form.error = err;
    render();
    return;
  }
  form.error = "";
  form.busy = true;
  render();
  const draft = syncRemoteDraft();
  try {
    await bridge.syncCheckConnection(draft);
    const current = syncState().form;
    if (!current.open) return;
    current.busy = false;
    if (JSON.stringify(syncRemoteDraft()) !== JSON.stringify(draft)) {
      current.error = "检测期间连接信息已修改，请重新检测";
      render();
      return;
    }
    current.error = "";
    current.step = 2;
    render();
  } catch (checkErr) {
    const current = syncState().form;
    current.busy = false;
    const message = String(checkErr);
    if (allowCertPrompt !== false && draft.backend === "webdav" && syncRemoteCertError(message)) {
      render();
      await syncOpenWebdavCert(draft.host, syncEffectivePort(draft), { type: "check" });
      return;
    }
    current.error = message;
    render();
  }
}

async function syncFinishWebdavCertRetry(retry) {
  const sync = syncState();
  await refreshSyncSnapshot();
  if (retry && retry.type === "check") {
    render();
    await syncCheckConnectionStep(false);
    return;
  }
  if (retry && retry.type === "browse" && sync.remoteBrowse) {
    render();
    await syncLoadRemoteDir(sync.remoteBrowse.draft.path, { allowCertPrompt: false });
    return;
  }
  if (retry && retry.type === "preview" && retry.taskId) {
    await syncRetryPreview(retry.taskId, false);
    return;
  }
  if (retry && retry.type === "trigger" && retry.taskId) {
    await syncTriggerTask(retry.taskId, Boolean(retry.previewOnly), false);
    return;
  }
  if (retry && retry.taskId) {
    await loadSyncDetail(retry.taskId);
  }
  render();
}

async function handleSyncAction(action, id) {
  const sync = syncState();
  if (action === "sync-new") {
    await openSyncForm(null);
    return true;
  }
  if (action === "sync-form-close") {
    closeSyncForm();
    return true;
  }
  if (action === "sync-form-next") {
    if (!sync.form.open || sync.form.busy) return true;
    const step = sync.form.step || 1;
    if (step === 1) {
      await syncCheckConnectionStep();
      return true;
    }
    const err = syncStepError(sync.form, step);
    if (err) {
      sync.form.error = err;
      render();
      return true;
    }
    sync.form.error = "";
    syncTreeClosePopover();
    sync.form.step = Math.min(4, (sync.form.step || 1) + 1);
    render();
    return true;
  }
  if (action === "sync-form-prev") {
    if (!sync.form.open || sync.form.busy) return true;
    sync.form.error = "";
    syncTreeClosePopover();
    sync.form.step = Math.max(1, (sync.form.step || 1) - 1);
    render();
    return true;
  }
  if (action === "sync-browse-remote") {
    if (!sync.form.open || sync.form.busy) return true;
    const draft = syncRemoteDraft();
    sync.remoteBrowse = { draft, view: null, loading: true, error: "" };
    render();
    await syncLoadRemoteDir(draft.path);
    return true;
  }
  if (action === "sync-remote-cancel") {
    sync.remoteBrowse = null;
    render();
    return true;
  }
  if (action === "sync-remote-root") {
    if (!sync.remoteBrowse) return true;
    await syncLoadRemoteDir(sync.remoteBrowse.draft.backend === "smb" ? "" : "/");
    return true;
  }
  if (action === "sync-remote-up") {
    if (!sync.remoteBrowse || !sync.remoteBrowse.view) return true;
    const parent = sync.remoteBrowse.view.parent;
    if (parent === null || parent === undefined) return true;
    await syncLoadRemoteDir(parent);
    return true;
  }
  if (action === "sync-remote-enter") {
    if (!sync.remoteBrowse) return true;
    await syncLoadRemoteDir(id || "");
    return true;
  }
  if (action === "sync-remote-choose") {
    if (!sync.remoteBrowse || !sync.remoteBrowse.view) return true;
    const path = sync.remoteBrowse.view.path;
    if (sync.remoteBrowse.draft.backend === "smb" && !path) return true;
    sync.form.values.path = path;
    sync.remoteBrowse = null;
    sync.form.error = "";
    render();
    return true;
  }
  if (action === "sync-webdav-cert") {
    const task = syncTaskOf(id || sync.selected);
    if (!task || task.backend !== "webdav") return true;
    await syncOpenWebdavCert(task.host, task.port, { type: "task", taskId: task.id });
    return true;
  }
  if (action === "sync-webdavcert-cancel") {
    const item = sync.webdavCert;
    sync.webdavCert = null;
    if (item && item.retry && item.retry.type === "preview" && sync.preview) {
      sync.preview = { ...sync.preview, loading: false, error: "WebDAV 服务器证书未确认，预览已暂停" };
    }
    if (item && item.retry && item.retry.type === "check" && sync.form && sync.form.open) {
      sync.form.error = "WebDAV 服务器证书未确认，未继续";
    }
    syncDismissPreviewForRetry(item && item.retry);
    render();
    return true;
  }
  if (action === "sync-webdavcert-retry") {
    const item = sync.webdavCert;
    if (!item) return true;
    await syncOpenWebdavCert(item.host, item.port, item.retry);
    return true;
  }
  if (action === "sync-webdavcert-confirm") {
    const item = sync.webdavCert;
    if (!item || !item.cert) return true;
    sync.busy = true;
    render();
    try {
      await bridge.syncConfirmWebdavCert(item.host, item.port, item.cert.pem);
      const retry = item.retry || null;
      sync.webdavCert = null;
      sync.busy = false;
      toast("已信任该 WebDAV 证书");
      await syncFinishWebdavCertRetry(retry);
    } catch (err) {
      sync.busy = false;
      if (sync.webdavCert) sync.webdavCert.error = String(err);
      render();
    }
    return true;
  }
  if (action === "sync-pick-folder") {
    if (!sync.form.open || sync.form.busy) return true;
    try {
      const picked = await bridge.pickSyncSourceFolder(String(sync.form.values.source || "").trim());
      if (picked) {
        sync.form.values.source = picked;
        syncTreeClosePopover();
        sync.form.treeView = null;
        render();
      }
    } catch (err) {
      sync.form.error = String(err);
      render();
    }
    return true;
  }
  if (action === "sync-edit") {
    const task = syncTaskOf(id || sync.selected);
    if (task) await openSyncForm(task);
    return true;
  }
  if (action === "sync-tree-open") {
    syncTreeOpenPopover();
    return true;
  }
  if (action === "sync-tree-close") {
    syncTreeClosePopover();
    return true;
  }
  if (action === "sync-tree-expand") {
    const syncObj = syncState();
    const tv = syncObj.form.treeView;
    if (!tv) return true;
    const key = syncTreeKey(id);
    const next = !tv.expanded[key];
    tv.expanded[key] = next;
    if (next && tv.children[key] === undefined && !tv.loading[key]) {
      syncTreeRenderPopover();
      await syncTreeLoad(key);
    } else {
      syncTreeRenderPopover();
    }
    return true;
  }
  if (action === "sync-tree-check") {
    const syncObj = syncState();
    const tv = syncObj.form.treeView;
    if (!tv) return true;
    const key = syncTreeKey(id);
    if (syncTreeBlocked(syncObj.form.tree, key)) return true;
    syncObj.form.tree = syncTreeToggle(syncObj.form.tree, key);
    syncObj.form.error = "";
    const errorBox = document.querySelector(".sync-form-body .add-error");
    if (errorBox) errorBox.textContent = "";
    syncTreeRefreshSummary();
    return true;
  }
  if (action === "sync-form-submit") {
    if (!sync.form.open || sync.form.busy) return true;
    sync.form.busy = true;
    sync.form.error = "";
    render();
    let saved = null;
    try {
      saved = await bridge.syncSave(draftFromSyncForm());
    } catch (err) {
      sync.form.busy = false;
      sync.form.error = String(err);
      render();
      return true;
    }
    const taskId = saved.task_id || sync.selected;
    sync.form.open = false;
    sync.form.busy = false;
    if (taskId) sync.selected = taskId;
    sync.detail = null;
    sync.detailId = null;
    await refreshSyncSnapshot();
    await loadSyncDetail(taskId);
    syncPreviewResetAnim(taskId);
    sync.preview = {
      taskId,
      taskName: (syncTaskOf(taskId) || {}).name || taskId || "",
      loading: true,
      report: null,
      conflicts: saved.conflict_groups || [],
      skippedDirs: saved.skipped_dirs || [],
      warning: saved.warning || "",
      error: "",
      excluded: null,
      excludedFailed: false,
      settled: false,
      ...syncPreviewPolicyFields(null)
    };
    render();
    const submitTask = syncTaskOf(taskId);
    try {
      const report = await bridge.syncTrigger(taskId, true);
      if (submitTask && submitTask.backend === "webdav" && syncRemoteCertError(report && report.message)) {
        await syncOpenWebdavCert(submitTask.host, submitTask.port, { type: "preview", taskId });
        return true;
      }
      if (sync.preview && sync.preview.taskId === taskId) {
        sync.preview = { ...sync.preview, loading: false, report, excluded: null, excludedFailed: false, settled: false, ...syncPreviewPolicyFields(report) };
        syncFetchPreviewExcluded(taskId);
      }
      await refreshSyncSnapshot();
      await loadSyncDetail(taskId);
    } catch (err) {
      const message = String(err);
      if (submitTask && submitTask.backend === "webdav" && syncRemoteCertError(message)) {
        await syncOpenWebdavCert(submitTask.host, submitTask.port, { type: "preview", taskId });
        return true;
      }
      if (sync.preview && sync.preview.taskId === taskId) {
        sync.preview = { ...sync.preview, loading: false, error: message };
      }
    }
    render();
    return true;
  }
  if (action === "sync-delete") {
    if (sync.pendingDelete !== id) {
      sync.pendingDelete = id;
      render();
      return true;
    }
    sync.pendingDelete = null;
    try {
      await bridge.syncRemove(id);
      sync.selected = null;
      await refreshSyncSnapshot();
      toast("同步任务已删除");
    } catch (err) {
      toast(String(err));
    }
    render();
    return true;
  }
  if (action === "sync-run" || action === "sync-preview") {
    await syncTriggerTask(id || sync.selected, action === "sync-preview");
    return true;
  }
  if (action === "sync-policy-toggle") {
    const preview = sync.preview;
    if (!preview || !preview.choiceRequired) return true;
    preview.policyOpen = !preview.policyOpen;
    render();
    syncPositionPolicyPopover();
    return true;
  }
  if (action === "sync-policy-pick") {
    const preview = sync.preview;
    if (!preview || !preview.choiceRequired) return true;
    if (!id || !(id in SYNC_POLICY_LABELS)) return true;
    preview.policy = id;
    preview.policyOpen = true;
    render();
    syncPositionPolicyPopover();
    return true;
  }
  if (action === "sync-preview-cancel") {
    const taskId = sync.preview && sync.preview.taskId;
    sync.preview = null;
    render();
    if (taskId) {
      try {
        await bridge.syncPreviewDismiss(taskId);
      } catch (err) {
        /* 取消失败只影响自动触发恢复时机，不挡关闭窗口。 */
      }
    }
    return true;
  }
  if (action === "sync-preview-confirm") {
    const taskId = id || (sync.preview && sync.preview.taskId);
    if (!taskId) return true;
    const preview = sync.preview;
    const chosen = preview && preview.choiceRequired ? preview.policy : null;
    if (chosen === "pause") return true;
    let cutoffMs = null;
    if (chosen === "cutoff") {
      cutoffMs = Date.parse(preview.cutoff || "");
      if (!syncCutoffValid(preview.cutoff)) {
        toast("请填写有效的截止时间");
        return true;
      }
    }
    // syncConfirm 要等整轮同步跑完才返回；先关预览弹窗，让详情页按轮询显示同步进度。
    sync.preview = null;
    sync.busy = true;
    render();
    try {
      const report = await bridge.syncConfirm(taskId, chosen, cutoffMs);
      sync.busy = false;
      toast(report.status === "success" ? "同步完成" : report.message || `同步结束：${report.status}`);
      await refreshSyncSnapshot();
      await loadSyncDetail(taskId);
    } catch (err) {
      sync.busy = false;
      toast(String(err));
      await refreshSyncSnapshot();
      await loadSyncDetail(taskId);
    }
    render();
    return true;
  }
  if (action === "sync-confirm") {
    const taskId = id || sync.selected;
    // 走触发入口：首次执行会回到预览弹窗，在那里选同名文件处理方式；已有历史时直接开跑。
    await syncTriggerTask(taskId, false);
    return true;
  }
  if (action === "sync-recheck") {
    const taskId = id || sync.selected;
    sync.busy = true;
    render();
    try {
      const result = await bridge.syncRecheck(taskId);
      sync.busy = false;
      toast((result.conflict_groups || []).length ? `检测完成：${result.conflict_groups.length} 组大小写冲突已处理` : "检测完成：没有大小写冲突");
      await refreshSyncSnapshot();
      await loadSyncDetail(taskId);
    } catch (err) {
      sync.busy = false;
      toast(String(err));
    }
    render();
    return true;
  }
  if (action === "sync-scan-keys") {
    const taskId = id || sync.selected;
    sync.hostKey = { taskId, host: (syncTaskOf(taskId) || {}).host || "", keys: [], scanned: false, error: "" };
    render();
    return true;
  }
  if (action === "sync-hostkey-cancel") {
    sync.hostKey = null;
    render();
    return true;
  }
  if (action === "sync-hostkey-scan") {
    if (!sync.hostKey) return true;
    sync.busy = true;
    sync.hostKey.error = "";
    render();
    try {
      const keys = await bridge.syncScanHostKeys(id || sync.hostKey.taskId);
      sync.hostKey = { ...sync.hostKey, keys, scanned: true, error: keys.length ? "" : "没有取到主机公钥" };
    } catch (err) {
      sync.hostKey.error = String(err);
    }
    sync.busy = false;
    render();
    return true;
  }
  if (action === "sync-hostkey-confirm") {
    if (!sync.hostKey) return true;
    sync.busy = true;
    render();
    try {
      const lines = (sync.hostKey.keys || []).map((k) => k.line);
      await bridge.syncConfirmHostKeys(id || sync.hostKey.taskId, lines);
      sync.hostKey = null;
      sync.busy = false;
      toast("主机指纹已确认");
      await refreshSyncSnapshot();
    } catch (err) {
      sync.busy = false;
      sync.hostKey.error = String(err);
    }
    render();
    return true;
  }
  return false;
}

function syncSelectOnClick(target) {
  const row = target.closest && target.closest("[data-sync-id]");
  if (!row) return false;
  const sync = syncState();
  const id = row.dataset.syncId;
  if (!id) return false;
  if (id === sync.selected && sync.detail && sync.detailId === id) {
    const current = document.querySelector(".detail");
    if (current) current.scrollTop = 0;
    return true;
  }
  sync.selected = id;
  sync.detail = null;
  sync.detailId = null;
  state.detailLogId = null;
  /* 旧任务的滚动位置留在失败日志深处，换卡后不能带过去。 */
  const detail = document.querySelector(".detail");
  if (detail) detail.scrollTop = 0;
  loadSyncDetail(id).then(() => render());
  return true;
}

/* 勾选树的白名单语义：最长匹配的祖先/自身条目生效；祖先目录勾中时后代默认纳入，
   显式取消的子项压过祖先。 */
function syncPathIncluded(tree, path) {
  const clean = String(path).replace(/^\/+|\/+$/g, "");
  let best = null;
  let bestLen = -1;
  for (const entry of tree || []) {
    const entryPath = String(entry.path || "").replace(/^\/+|\/+$/g, "");
    const exact = entryPath === clean;
    const ancestor = entryPath === "" ? clean !== "" : clean.startsWith(entryPath + "/");
    if (!exact && !ancestor) continue;
    if (!exact && entry.dir === false) continue;
    if (entryPath.length > bestLen) {
      bestLen = entryPath.length;
      best = entry;
    }
  }
  return best ? !!best.included : false;
}

/* 主机/端口历史建议：浮层挂 body 上，不参与整窗重绘，输入时不会丢焦点。 */
function syncSuggestItems(field, raw) {
  const sync = syncState();
  const history = sync.history || {};
  const query = String(raw || "").trim().toLowerCase();
  let all = [];
  if (field === "host") {
    all = (history.hosts || []).map(String);
  } else if (field === "port") {
    const backend = (sync.form && sync.form.values && sync.form.values.backend) || "";
    all = ((history.ports || {})[backend] || []).map(String);
    const last = ((history.last_success_ports || {})[backend]);
    if (last && !all.includes(String(last))) all.unshift(String(last));
  } else {
    return [];
  }
  const seen = new Set();
  const matched = [];
  for (const value of all) {
    if (!value || seen.has(value)) continue;
    seen.add(value);
    const lower = value.toLowerCase();
    if (query && !lower.includes(query)) continue;
    if (query && lower === query) continue;
    matched.push({ value, starts: query ? lower.startsWith(query) : true });
  }
  matched.sort((a, b) => Number(b.starts) - Number(a.starts));
  return matched.slice(0, 8).map((item) => item.value);
}

function syncHideSuggest() {
  const menu = document.getElementById("sync-suggest-menu");
  if (menu) menu.remove();
}

function syncPositionSuggest(input, menu) {
  const rect = input.getBoundingClientRect();
  const gap = 4;
  const margin = 8;
  const width = Math.min(Math.max(rect.width, 140), window.innerWidth - margin * 2);
  menu.style.width = `${Math.round(width)}px`;
  const height = menu.offsetHeight;
  const below = window.innerHeight - rect.bottom - gap - margin;
  const above = rect.top - gap - margin;
  let top = rect.bottom + gap;
  if (height > below && above > below) top = Math.max(margin, rect.top - gap - height);
  else if (height > below) menu.style.maxHeight = `${Math.max(80, below)}px`;
  const left = Math.max(margin, Math.min(rect.left, window.innerWidth - margin - width));
  menu.style.top = `${Math.round(top)}px`;
  menu.style.left = `${Math.round(left)}px`;
}

function syncShowSuggest(input) {
  const field = input && input.dataset ? input.dataset.syncField : "";
  if (!state.sync || !state.sync.form.open || (field !== "host" && field !== "port")) return;
  const items = syncSuggestItems(field, input.value);
  if (!items.length) {
    syncHideSuggest();
    return;
  }
  let menu = document.getElementById("sync-suggest-menu");
  if (!menu) {
    menu = document.createElement("div");
    menu.id = "sync-suggest-menu";
    menu.className = "sync-suggest-menu";
    menu.setAttribute("role", "listbox");
    document.body.appendChild(menu);
  }
  menu.dataset.field = field;
  menu.innerHTML = items
    .map((value) => `<button type="button" class="sync-suggest-item" role="option" data-sync-suggest="${esc(value)}">${esc(value)}</button>`)
    .join("");
  syncPositionSuggest(input, menu);
}

function syncPickSuggest(value) {
  const sync = syncState();
  const menu = document.getElementById("sync-suggest-menu");
  const field = menu ? menu.dataset.field : "";
  if (!sync.form.open || (field !== "host" && field !== "port")) return;
  sync.form.values[field] = value;
  const input = document.querySelector(`[data-sync-field='${field}']`);
  if (input) input.value = value;
  syncHideSuggest();
  if (field === "host") syncLookupCredential();
}

document.addEventListener("mousedown", (event) => {
  const item = event.target.closest && event.target.closest("[data-sync-suggest]");
  if (!item) return;
  event.preventDefault();
  syncPickSuggest(item.dataset.syncSuggest);
}, true);

document.addEventListener("focusin", (event) => {
  const field = event.target.closest && event.target.closest("[data-sync-field]");
  if (!field || !state.sync || !state.sync.form.open) return;
  const key = field.dataset.syncField;
  if (key === "host" || key === "port") syncShowSuggest(field);
});

document.addEventListener("focusout", (event) => {
  const field = event.target.closest && event.target.closest("[data-sync-field]");
  if (!field || !state.sync || !state.sync.form.open) return;
  const key = field.dataset.syncField;
  if (key === "host" || key === "port") syncHideSuggest();
});

function closeSyncSelects(except) {
  document.querySelectorAll(".sync-select.open").forEach((node) => {
    if (node === except) return;
    node.classList.remove("open");
    const trigger = node.querySelector("[data-sync-select-trigger]");
    if (trigger) trigger.setAttribute("aria-expanded", "false");
  });
}

/* 菜单用 fixed 定位贴到触发器下方/上方，逃出弹窗滚动容器裁剪，也不参与布局不引起抖动。 */
function positionSyncSelectMenu(wrap) {
  if (!wrap || !wrap.classList.contains("open")) return;
  const trigger = wrap.querySelector("[data-sync-select-trigger]");
  const menu = wrap.querySelector(".sync-select-menu");
  if (!trigger || !menu) return;
  const rect = trigger.getBoundingClientRect();
  const gap = 4;
  const margin = 8;
  const width = Math.min(Math.max(rect.width, 120), window.innerWidth - margin * 2);
  menu.style.maxHeight = "";
  menu.style.width = `${Math.round(width)}px`;
  const height = menu.offsetHeight;
  const spaceBelow = window.innerHeight - rect.bottom - gap - margin;
  const spaceAbove = rect.top - gap - margin;
  let top = rect.bottom + gap;
  if (height > spaceBelow && spaceAbove > spaceBelow) {
    top = Math.max(margin, rect.top - gap - height);
  } else if (height > spaceBelow) {
    menu.style.maxHeight = `${Math.max(80, spaceBelow)}px`;
  }
  let left = rect.left;
  if (left + width > window.innerWidth - margin) {
    left = Math.max(margin, window.innerWidth - margin - width);
  }
  menu.style.top = `${Math.round(top)}px`;
  menu.style.left = `${Math.round(left)}px`;
}

document.addEventListener("click", (event) => {
  const trigger = event.target.closest && event.target.closest("[data-sync-select-trigger]");
  const option = event.target.closest && event.target.closest("[data-sync-select-option]");
  const sync = syncState();
  const inSuggest =
    event.target.closest &&
    event.target.closest("#sync-suggest-menu, [data-sync-field='host'], [data-sync-field='port']");
  if (!inSuggest) syncHideSuggest();
  if (!sync.form.open) {
    closeSyncSelects();
    return;
  }
  if (trigger) {
    event.preventDefault();
    const wrap = trigger.closest(".sync-select");
    const wasOpen = wrap.classList.contains("open");
    closeSyncSelects(wrap);
    wrap.classList.toggle("open", !wasOpen);
    trigger.setAttribute("aria-expanded", String(!wasOpen));
    if (!wasOpen) positionSyncSelectMenu(wrap);
    return;
  }
  if (option) {
    event.preventDefault();
    const wrap = option.closest(".sync-select");
    const field = option.dataset.syncSelectOption;
    sync.form.values[field] = option.dataset.value || "";
    if (field === "trigger") {
      const intervalRow = document.querySelector("[data-sync-field-row='interval']");
      if (intervalRow) intervalRow.hidden = sync.form.values.trigger !== "interval";
    }
    if (field === "backend") {
      const pathInput = document.querySelector("[data-sync-field='path']");
      if (pathInput) pathInput.placeholder = syncRemotePathHint(sync.form.values.backend);
      const portInput = document.querySelector("[data-sync-field='port']");
      if (portInput) {
        portInput.placeholder = syncPortHint(sync.form.values.backend);
        const lastPort = ((sync.history || {}).last_success_ports || {})[sync.form.values.backend];
        sync.form.values.port = lastPort ? String(lastPort) : "";
        portInput.value = sync.form.values.port;
      }
      syncHideSuggest();
    }
    const text = option.querySelector("span");
    const label = wrap.querySelector(".sync-select-label");
    if (label && text) label.textContent = text.textContent;
    wrap.querySelectorAll(".sync-select-option").forEach((item) => {
      const on = item === option;
      item.classList.toggle("on", on);
      item.setAttribute("aria-selected", String(on));
    });
    closeSyncSelects();
    return;
  }
  closeSyncSelects();
});

window.addEventListener("resize", () => {
  syncHideSuggest();
  document.querySelectorAll(".sync-select.open").forEach(positionSyncSelectMenu);
});

document.addEventListener(
  "scroll",
  (event) => {
    if (!event.target || event.target.id !== "sync-suggest-menu") syncHideSuggest();
    document.querySelectorAll(".sync-select.open").forEach(positionSyncSelectMenu);
  },
  true
);

document.addEventListener("input", (event) => {
  const field = event.target.closest && event.target.closest("[data-sync-field]");
  if (!field || !state.sync || !state.sync.form.open) return;
  const key = field.dataset.syncField;
  let value = field.value;
  if (key === "password" && value.length > PASSWORD_MASK.length && value.startsWith(PASSWORD_MASK)) {
    value = value.slice(PASSWORD_MASK.length);
    field.value = value;
  }
  state.sync.form.values[key] = value;
  if (key === "host" || key === "port") syncShowSuggest(field);
});

document.addEventListener("focusin", (event) => {
  const field = event.target.closest && event.target.closest("[data-sync-field='password']");
  if (field && field.value === PASSWORD_MASK && field.select) field.select();
});

document.addEventListener("click", (event) => {
  const field = event.target.closest && event.target.closest("[data-sync-field='password']");
  if (field && field.value === PASSWORD_MASK && field.select) field.select();
});

document.addEventListener("focusout", (event) => {
  const field = event.target.closest && event.target.closest("[data-sync-field='password']");
  if (!field || !state.sync || !state.sync.form.open) return;
  if (!field.value && state.sync.form.hasSavedCredential) {
    field.value = PASSWORD_MASK;
    state.sync.form.values.password = PASSWORD_MASK;
  }
});

document.addEventListener("change", (event) => {
  const syncField = event.target.closest && event.target.closest("[data-sync-field]");
  if (syncField && syncField.dataset.syncField === "host" && state.sync && state.sync.form.open) {
    syncLookupCredential();
  }
});

document.addEventListener("change", (event) => {
  const input = event.target.closest && event.target.closest("[data-sync-policy-cutoff]");
  const sync = state.sync;
  const preview = sync && sync.preview;
  if (!input || !preview || !preview.choiceRequired) return;
  preview.cutoff = input.value;
  render();
  syncPositionPolicyPopover();
});

/* 冲突策略浮层：点浮层与触发按钮之外收起，不拦其它按钮的点击。 */
document.addEventListener(
  "pointerdown",
  (event) => {
    const sync = state.sync;
    const preview = sync && sync.preview;
    if (!preview || !preview.policyOpen) return;
    const target = event.target;
    if (!target || !target.closest) return;
    if (target.closest(".sync-policy-popover, [data-act='sync-policy-toggle']")) return;
    preview.policyOpen = false;
    if (!target.closest("[data-act]")) render();
  },
  true
);

window.addEventListener("resize", () => {
  if (state.sync && state.sync.preview && state.sync.preview.policyOpen) syncPositionPolicyPopover();
});

document.addEventListener(
  "scroll",
  (event) => {
    const preview = state.sync && state.sync.preview;
    if (!preview || !preview.policyOpen) return;
    const target = event.target;
    if (target && target.closest && target.closest(".sync-policy-popover")) return;
    syncPositionPolicyPopover();
  },
  true
);

/* 同步范围浮层：点外面或滚动窗体时收起/跟随，浮层自身滚动不受影响。 */
document.addEventListener(
  "pointerdown",
  (event) => {
    if (!syncTreePopover) return;
    const target = event.target;
    if (target && target.closest && target.closest(".sync-tree-popover, [data-act='sync-tree-open']")) return;
    syncTreeClosePopover();
  },
  true
);

document.addEventListener(
  "scroll",
  (event) => {
    if (!syncTreePopover) return;
    const target = event.target;
    if (target && target.closest && target.closest(".sync-tree-popover")) return;
    syncTreePositionPopover();
  },
  true
);

window.addEventListener("resize", () => {
  if (syncTreePopover) syncTreePositionPopover();
});

let syncSpeedHot = null;

function hideSyncSpeedHot() {
  if (!syncSpeedHot) return;
  syncSpeedHot.classList.remove("is-hot");
  syncSpeedHot = null;
}

function syncSpeedHover(event) {
  const chart = event.target.closest && event.target.closest("[data-sync-speed-chart]");
  if (syncSpeedHot && syncSpeedHot !== chart) hideSyncSpeedHot();
  if (!chart) return;
  const raw = String(chart.dataset.samples || "")
    .split(",")
    .map(Number)
    .filter((value) => Number.isFinite(value));
  if (raw.length < 2) return;
  const progressRaw = chart.dataset.progress;
  const progress = progressRaw == null || progressRaw === "" ? null : Number(progressRaw);
  const model = syncSpeedCurveModel(raw, progress);
  const rect = chart.getBoundingClientRect();
  if (!model || !rect.width) return;
  const xView = ((event.clientX - rect.left) / rect.width) * 100;
  let index = 0;
  let nearest = Infinity;
  model.points.forEach((item, i) => {
    const dist = Math.abs(item.x - xView);
    if (dist < nearest) {
      nearest = dist;
      index = i;
    }
  });
  const point = model.points[index];
  const guide = chart.querySelector(".sync-speed-guide");
  const hit = chart.querySelector(".sync-speed-hit");
  const tip = chart.querySelector(".sync-speed-tip");
  if (!guide || !hit || !tip) return;
  guide.style.left = `${point.x}%`;
  hit.style.left = `${point.x}%`;
  hit.style.top = `${(point.y / 64) * 100}%`;
  const ago = raw.length - 1 - index;
  tip.textContent = `${ago === 0 ? "刚刚" : `${ago} 秒前`} · ${fmtSyncRate(raw[index])}`;
  chart.classList.add("is-hot");
  syncSpeedHot = chart;
  const px = (point.x / 100) * rect.width;
  const py = (point.y / 64) * rect.height;
  const tipWidth = tip.offsetWidth || 120;
  const tipHeight = tip.offsetHeight || 22;
  const left = Math.max(4, Math.min(px - tipWidth / 2, rect.width - tipWidth - 4));
  const top = py - tipHeight - 8 >= 0 ? py - tipHeight - 8 : py + 8;
  tip.style.left = `${left}px`;
  tip.style.top = `${top}px`;
}

document.addEventListener("pointermove", syncSpeedHover);
document.addEventListener("pointerdown", syncSpeedHover);
document.addEventListener("mouseout", (event) => {
  if (!event.relatedTarget) hideSyncSpeedHot();
});

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  const sync = syncState();
  if (syncTreePopover) {
    event.preventDefault();
    syncTreeClosePopover();
    return;
  }
  if (document.getElementById("sync-suggest-menu")) {
    event.preventDefault();
    syncHideSuggest();
    return;
  }
  if (document.querySelector(".sync-select.open")) {
    event.preventDefault();
    closeSyncSelects();
    return;
  }
  if (sync.webdavCert) {
    event.preventDefault();
    const item = sync.webdavCert;
    sync.webdavCert = null;
    if (item && item.retry && item.retry.type === "preview" && sync.preview) {
      sync.preview = { ...sync.preview, loading: false, error: "WebDAV 服务器证书未确认，预览已暂停" };
    }
    if (item && item.retry && item.retry.type === "check" && sync.form && sync.form.open) {
      sync.form.error = "WebDAV 服务器证书未确认，未继续";
    }
    syncDismissPreviewForRetry(item && item.retry);
    render();
    return;
  }
  if (sync.remoteBrowse) {
    event.preventDefault();
    sync.remoteBrowse = null;
    render();
    return;
  }
  if (sync.preview && sync.preview.policyOpen) {
    event.preventDefault();
    sync.preview.policyOpen = false;
    render();
    return;
  }
  if (sync.preview) {
    event.preventDefault();
    const taskId = sync.preview.taskId;
    sync.preview = null;
    render();
    if (taskId) bridge.syncPreviewDismiss(taskId).catch(() => {});
    return;
  }
  if (sync.hostKey) {
    event.preventDefault();
    sync.hostKey = null;
    render();
    return;
  }
  if (sync.form.open) {
    event.preventDefault();
    closeSyncForm();
  }
});
