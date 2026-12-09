/* 视图层：输入是一份已经整理好的模型，输出是字符串。
   配色一律走 ui.css 与 theme.css 的变量，这里没有颜色字面量。 */

const STATE_META = {
  moored: { text: "已挂载", cls: "s-moored", act: "open", actText: "打开" },
  adrift: { text: "已断开", cls: "s-adrift", act: "retry", actText: "重试" },
  hauling: { text: "挂载中", cls: "s-hauling", act: "retry", actText: "重试" },
  snagged: { text: "需处理", cls: "s-snagged", act: "resolve", actText: "重试" },
  unmoored: { text: "已卸载", cls: "s-unmoored", act: "mount", actText: "挂载" }
};

const ICONS = {
  mark: '<svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 8.6V4.2c0-.6.7-.9 1.1-.5L6 6.7l2.9-3c.4-.4 1.1-.1 1.1.5v4.4" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  scan: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M13.5 8a5.5 5.5 0 1 1-1.7-4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><path d="M13.6 2.4v2.8H10.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  radar: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><circle cx="8" cy="8" r="5.2" stroke="currentColor" stroke-width="1.2" opacity=".5"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><path d="M8 8l4.2-3.2" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><path d="M12.4 8a4.4 4.4 0 0 0-4.4-4.4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>',
  gear: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><circle cx="8" cy="8" r="2.1" stroke="currentColor" stroke-width="1.3"/><path d="M8 1.7v1.4M8 12.9v1.4M1.7 8h1.4M12.9 8h1.4M3.6 3.6l1 1M11.4 11.4l1 1M12.4 3.6l-1 1M4.6 11.4l-1 1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>',
  shares: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><rect x="2.2" y="3" width="11.6" height="5" rx="1.6" stroke="currentColor" stroke-width="1.3"/><rect x="2.2" y="9.4" width="11.6" height="3.6" rx="1.4" stroke="currentColor" stroke-width="1.3"/><path d="M5 5.5h.01M5 11.2h.01" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
  timeline: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M3 13V4M3 4h7.5M3 8h5M3 12h8.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="12.2" cy="4" r="1.3" stroke="currentColor" stroke-width="1.3"/></svg>',
  doctor: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M2.4 8h2.2l1.3-3 2.2 6 1.4-3h4.1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  feedback: '<svg width="16" height="16" viewBox="0 0 1024 1024" fill="currentColor" fill-rule="evenodd" aria-hidden="true"><path d="M401.493333 725.333333H213.333333a85.333333 85.333333 0 0 1-85.333333-85.333333V213.333333a85.333333 85.333333 0 0 1 85.333333-85.333333h640a85.333333 85.333333 0 0 1 85.333334 85.333333v426.666667a85.333333 85.333333 0 0 1-85.333334 85.333333h-187.818666l-96.853334 140.885334a42.666667 42.666667 0 0 1-70.314666 0L401.493333 725.333333zM320 490.581333a42.666667 42.666667 0 1 0 0-85.333333 42.666667 42.666667 0 0 0 0 85.333333zm213.333333 0a42.666667 42.666667 0 1 0 0-85.333333 42.666667 42.666667 0 0 0 0 85.333333zm213.333334 0a42.666667 42.666667 0 1 0 0-85.333333 42.666667 42.666667 0 0 0 0 85.333333z"/></svg>',
  settings: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M2.4 5h11.2M2.4 11h11.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="6" cy="5" r="1.6" stroke="currentColor" stroke-width="1.3"/><circle cx="10.4" cy="11" r="1.6" stroke="currentColor" stroke-width="1.3"/></svg>',
  anchor: '<svg width="26" height="26" viewBox="0 0 24 24" fill="none" aria-hidden="true"><circle cx="12" cy="5" r="2" stroke="currentColor" stroke-width="1.5"/><path d="M12 7v11M6.5 14.5c0 3 2.5 4.5 5.5 4.5s5.5-1.5 5.5-4.5M8.6 10.4 12 12.6l3.4-2.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>'
};

function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
}

function rowHTML(t) {
  const m = STATE_META[t.state] || STATE_META.adrift;
  return `
    <div class="row ${m.cls}" data-id="${t.id}" tabindex="0" role="button" aria-label="${esc(t.label)}，${m.text}">
      <span class="bar" aria-hidden="true"></span>
      <div class="row-main">
        <div class="row-line">
          <span class="row-title">${esc(t.label)}</span>
          <span class="row-addr">${esc(t.host)}/${esc(t.share)}</span>
        </div>
        <div class="row-sub">${esc(t.sub)}</div>
        <div class="meter" aria-hidden="true"><i style="width:${Math.max(0, Math.min(100, t.meter))}%"></i></div>
      </div>
      <div class="row-side">
        <span class="row-state">${m.text}</span>
        <button class="row-act" data-act="${m.act}" data-id="${t.id}">${m.actText}</button>
      </div>
    </div>`;
}

function meterSegments(targets) {
  const order = ["moored", "hauling", "adrift", "snagged", "unmoored"];
  const total = targets.length || 1;
  return order
    .map((k) => {
      const n = targets.filter((t) => t.state === k).length;
      if (!n) return "";
      return `<i class="${STATE_META[k].cls}" style="flex:${n / total}" title="${STATE_META[k].text} ${n}"></i>`;
    })
    .join("");
}

function bannerHTML(model) {
  if (!model.degraded) return "";
  return `<div class="banner"><b>没有在探测</b><span>${esc(model.degraded)}</span></div>`;
}

function emptyBlock(model) {
  return `
    <div class="empty">
      <div class="empty-mark">${ICONS.anchor}</div>
      <div class="empty-title">还没有共享</div>
      <p class="empty-text">${
        model.degraded
          ? "先建一份配置，保存后立刻开始探测。配置文件里不含密码，密码存在本机的加密文件里。"
          : "加一个 SMB 共享，默认每 60 秒探测一次。断开后自动重连；需要处理时会说明原因。"
      }</p>
      <button class="btn primary wide" data-act="add-shared">添加共享</button>
      <button class="btn ghost wide" data-act="config">打开配置目录</button>
    </div>`;
}

function panelHTML(model) {
  const targets = model.targets;
  const moored = targets.filter((t) => t.state === "moored").length;
  const needs = targets.filter((t) => t.state === "adrift" || t.state === "snagged").length;
  const summary = targets.length
    ? `<b>${moored}</b> 已挂载${needs ? ` · <b class="warn">${needs}</b> 需处理` : ""}`
    : "未配置";

  return `
    <div class="panel" role="dialog" aria-label="Mooring 面板">
      <header class="panel-head">
        <span class="mark">${ICONS.mark}</span>
        <span class="brand">Mooring</span>
        <span class="head-summary">${summary}</span>
        <button class="icon-btn" data-act="scan" title="全部重试一次">${ICONS.scan}</button>
        <button class="icon-btn" data-act="main" title="打开窗口">${ICONS.gear}</button>
      </header>

      ${targets.length ? `<div class="state-meter" aria-hidden="true">${meterSegments(targets)}</div>` : ""}
      ${bannerHTML(model)}

      <div class="panel-body">
        ${
          targets.length
            ? `<div class="group">
                <div class="group-label">网络共享 <span class="count">${targets.length}</span><span class="group-note">SMB</span></div>
                ${targets.map(rowHTML).join("")}
              </div>`
            : emptyBlock(model)
        }
      </div>

      <footer class="panel-foot">
        <button class="btn primary" data-act="scan">全部重试</button>
        <button class="btn" data-act="main">打开窗口</button>
      </footer>
      <div class="panel-foot-note">${model.uptime === null ? "演示数据" : `进程已运行 ${model.uptime} 秒 · 每 ${model.interval || 60} 秒探测`}</div>
    </div>`;
}

function sparkPath(series) {
  const w = 320;
  const h = 56;
  const pad = 4;
  const max = Math.max(10, ...series);
  const step = series.length > 1 ? (w - pad * 2) / (series.length - 1) : 0;
  return series
    .map((v, i) => {
      const x = pad + i * step;
      const y = h - pad - (v / max) * (h - pad * 2);
      return `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`;
    })
    .join(" ");
}

function sparkHTML(t) {
  const m = STATE_META[t.state] || STATE_META.adrift;
  const filled = t.series.filter((v) => v > 0);
  const mean = filled.length ? filled.reduce((a, b) => a + b, 0) / filled.length : null;
  const meanText = mean === null ? "平均 —" : `平均 ${mean >= 1000 ? (mean / 1000).toFixed(1) + " s" : Math.round(mean) + " ms"}`;
  const empty = t.series.length < 2;
  return `
    <div class="spark-card">
      <div class="spark-head">
        <span>${t.series.length ? `最近 ${t.series.length} 次探测耗时` : "探测耗时"}</span>
        <span class="spark-avg">${meanText}</span>
      </div>
      ${
        empty
          ? '<div class="spark-empty">还没攒够样本</div>'
          : `<svg class="spark ${m.cls}" viewBox="0 0 320 56" preserveAspectRatio="none" aria-hidden="true">
              <path class="spark-line" d="${sparkPath(t.series)}" />
              <path class="spark-area" d="${sparkPath(t.series)} L316 56 L4 56 Z" />
            </svg>`
      }
      <div class="spark-axis"><span>最早的</span><span>最近一次</span></div>
    </div>`;
}

function detailHTML(t, model) {
  const m = STATE_META[t.state] || STATE_META.adrift;
  const events = (model.timeline || []).filter((e) => e.share === t.share).slice(0, 4);
  return `
    <div class="detail">
      <div class="detail-head">
        <div>
          <div class="detail-title">${esc(t.label)}</div>
          <div class="detail-sub">${esc(t.host)}/${esc(t.share)} · ${esc(t.mount)}</div>
        </div>
        <span class="pill ${m.cls}">${m.text}</span>
      </div>
      ${t.note ? `<div class="detail-note ${m.cls}">${esc(t.note)}</div>` : ""}

      <div class="metrics">
        <div class="metric">
          <div class="metric-k">延迟</div>
          <div class="metric-v">${t.latencyText}<span>${t.latencyUnit}</span></div>
        </div>
        <div class="metric">
          <div class="metric-k">连续失败</div>
          <div class="metric-v">${t.fails}<span>次</span></div>
        </div>
        <div class="metric">
          <div class="metric-k">探测次数</div>
          <div class="metric-v">${t.probes}<span>次</span></div>
        </div>
      </div>

      ${sparkHTML(t)}

      <div class="detail-actions">
        <button class="btn primary" data-act="${m.act}" data-id="${t.id}">${m.actText}</button>
        <button class="btn" data-act="edit-target" data-id="${t.id}">编辑连接</button>
        <button class="btn" data-act="${t.intent === "mounted" ? "unmount" : "mount"}" data-id="${t.id}">
          ${t.intent === "mounted" ? "卸载" : "挂载"}
        </button>
      </div>

      <div class="detail-meta">
        <div><span>协议</span><b>SMB</b></div>
        <div><span>探测</span><b>每 ${t.interval} 秒</b></div>
        <div><span>挂载点</span><b>${esc(t.mount)}</b></div>
        <div><span>登录后</span><b>${t.autoMount ? "自动挂载" : "手动挂载"}</b></div>
      </div>

      <div class="events">
        <div class="events-head">最近事件</div>
        ${
          events.length
            ? events
                .map(
                  (e) => `
          <div class="event">
            <span class="event-at">${esc(e.clock)}</span>
            <span class="event-move">${esc(e.what)}</span>
            <span class="event-reason">${esc(e.gap)}</span>
          </div>`
                )
                .join("")
            : '<div class="event empty-row">这个共享还没有记录</div>'
        }
      </div>
    </div>`;
}

function sharesView(model) {
  if (!model.targets.length) {
    return `<div class="page"><div class="page-head"><h1>共享</h1><p>管理 SMB 共享的挂载、探测与连接状态。</p></div>${emptyBlock(model)}</div>`;
  }
  const t = model.targets.find((x) => x.id === model.selected) || model.targets[0];
  return `
    <div class="page split">
      <div class="list-col">
        <div class="page-head compact list-head">
          <div>
            <h1>共享</h1>
            <p>管理 SMB 共享的挂载、探测与连接状态。</p>
          </div>
          <button class="btn small primary" data-act="add-shared">添加共享</button>
        </div>
        <div class="list">
          ${model.targets.map((x) => `<div class="row-wrap ${x.id === t.id ? "on" : ""}">${rowHTML(x)}</div>`).join("")}
          <button class="row-add" data-act="add-shared" title="添加共享" aria-label="添加共享">
            <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <path d="M8 3v10M3 8h10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
            </svg>
          </button>
        </div>
      </div>
      ${detailHTML(t, model)}
    </div>`;
}

function timelineView(model) {
  const rows = model.timeline || [];
  const stats = model.timelineStats || { dropout: 0, recovered: 0, rows: 0, latest: "—" };
  return `
    <div class="page">
      <div class="page-head">
        <h1>时间线</h1>
        <p>一行一条迁移，追加写。连续失败期间只在第一次记一条，恢复时记一条。</p>
      </div>

      <div class="stat-row">
        <div class="stat"><div class="stat-k">断开</div><div class="stat-v">${stats.dropout}<span>次</span></div></div>
        <div class="stat"><div class="stat-k">恢复</div><div class="stat-v">${stats.recovered}<span>次</span></div></div>
        <div class="stat"><div class="stat-k">记录</div><div class="stat-v">${stats.rows}<span>行</span></div></div>
        <div class="stat"><div class="stat-k">最近一次</div><div class="stat-v small">${esc(stats.latest)}</div></div>
      </div>

      ${
        rows.length
          ? `<table class="tl">
              <thead><tr><th>时刻</th><th>共享</th><th>事项</th><th class="right">距上一条</th></tr></thead>
              <tbody>
                ${rows
                  .map(
                    (e) => `
                  <tr>
                    <td class="mono">${esc(e.clock)}</td>
                    <td>${esc(e.share)}</td>
                    <td class="move">${esc(e.what)}</td>
                    <td class="right mono">${esc(e.gap)}</td>
                  </tr>`
                  )
                  .join("")}
              </tbody>
            </table>`
          : '<div class="verdict">还没有记录。连续失败达到阈值、或者从断开恢复过来的时候才会写第一条。</div>'
      }
    </div>`;
}

function doctorView(model) {
  const d = model.doctor;
  if (!d) {
    return `<div class="page"><div class="page-head"><h1>诊断</h1><p>选中一个共享，看它停在哪一步。</p></div></div>`;
  }
  const mark = { ok: "✓", fail: "✗", skip: "—", hang: "!" };
  return `
    <div class="page">
      <div class="page-head">
        <h1>诊断</h1>
        <p>连不上时先分清停在哪一步：名字、端口、共享名、凭据。</p>
      </div>

      <div class="doctor-bar">
        <span class="doctor-target">目标 <b>${esc(d.target)}</b></span>
        <span class="doctor-host">${esc(d.host)}</span>
        <button class="btn small" data-act="diagnose" data-id="${esc(model.selected)}">重新诊断</button>
      </div>

      <ol class="steps">
        ${d.steps
          .map(
            (s) => `
          <li class="step ${s.result}">
            <span class="step-i">${mark[s.result] || "·"}</span>
            <div class="step-body">
              <div class="step-t">${esc(s.name)}</div>
              <div class="step-d">${esc(s.detail)}</div>
            </div>
            <span class="step-r mono">${esc(s.cost)}</span>
          </li>`
          )
          .join("")}
      </ol>

      <div class="verdict ${d.tone}">${esc(d.verdict)}</div>
    </div>`;
}

function setRowHTML(k, desc, control) {
  return `
    <div class="set-row">
      <div class="set-main">
        <div class="set-k">${k}</div>
        <div class="set-d">${desc}</div>
      </div>
      <div class="set-c">${control}</div>
    </div>`;
}

function settingsView(model) {
  return `
    <div class="page">
      <div class="page-head">
        <h1>设置</h1>
        <p>配置是唯一来源：改完保存立刻生效。探测不读界面里的任何东西。</p>
      </div>

      <div class="set-group">
        <div class="set-label">文件</div>
        ${setRowHTML("配置文件", `${esc(model.configPath)} · 不含密码`, '<button class="btn small" data-act="config">打开目录</button>')}
        ${setRowHTML("状态与时间线", `${esc(model.stateDir)} · 意图表与 timeline.jsonl`, '<button class="btn small" data-act="config">打开目录</button>')}
      </div>

      <div class="set-group">
        <div class="set-label">共享</div>
        ${
          model.targets
            .map((t) =>
              setRowHTML(
                esc(t.label),
                `${esc(t.host)}/${esc(t.share)} → ${esc(t.mount)} · 每 ${t.interval} 秒`,
                `<button class="btn small" data-act="disable-target" data-id="${esc(t.id)}">停用</button>`
              )
            )
            .join("") +
          (model.disabled || [])
            .map((t) =>
              setRowHTML(
                esc(t.share),
                `${esc(t.host)}/${esc(t.share)} · 已停用，不参与探测`,
                `<span class="set-state off">已停用</span><button class="btn small" data-act="enable-target" data-id="${esc(t.id)}">启用</button>`
              )
            )
            .join("")
        }
        ${
          model.targets.length || (model.disabled || []).length
            ? ""
            : setRowHTML("还没有共享", "到「共享」页添加一条，保存后立刻开始探测", "")
        }
      </div>

      <div class="set-group">
        <div class="set-label">启动</div>
        ${setRowHTML(
          "登录时自动启动",
          "写一个只属于当前用户的启动项，指向现在这个可执行文件。换位置之后要重新开一次。",
          `<button class="toggle ${model.login ? "on" : ""}" data-act="login" role="switch" aria-checked="${model.login ? "true" : "false"}"><i></i></button>`
        )}
        ${setRowHTML("只允许一个实例", "第二个实例会直接退出，否则两边会互相覆盖意图表。", '<span class="set-state">已启用</span>')}
      </div>

      <div class="set-group">
        <div class="set-label">提醒</div>
        ${setRowHTML(
          "状态变化时通知",
          "只报断开与需处理，恢复时补一条，不报每次探测成功。",
          `<button class="toggle ${model.notify ? "on" : ""}" data-act="notify" role="switch" aria-checked="${model.notify ? "true" : "false"}"><i></i></button>`
        )}
      </div>

      <div class="set-group">
        <div class="set-label">凭据</div>
        ${setRowHTML("只在真正挂载时读取", "启动路径不碰凭据，避免每次开机弹授权框。", '<span class="set-state">已启用</span>')}
        ${setRowHTML("密码不写进配置", "配置里只有引用名。密码存在本机加密文件里，跟着这台机器，换机器解不开。", "")}
      </div>

      <div class="set-group">
        <div class="set-label">关于</div>
        ${setRowHTML(`Mooring ${esc(model.version)}`, `${esc(model.platform)} · 双端 SMB 挂载管理器`, "")}
      </div>
    </div>`;
}

function bytesText(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KB`;
  return `${n} B`;
}

/* 结果态照 QV：52 px 圆盘（成功打勾、失败感叹号）→ 18 px 结论 → 编号行 → 上传行 → 原因行，整块居中。 */
function feedbackResultHTML(result) {
  if (!result) return "";
  const ok = result.uploaded;
  const mark = `
    <svg class="fb-mark ${ok ? "" : "bad"}" width="52" height="52" viewBox="0 0 52 52" aria-hidden="true">
      <circle cx="26" cy="26" r="26"/>
      ${
        ok
          ? '<path d="M14 27l8 8 16-17"/>'
          : '<path d="M26 13v16"/><circle class="dot" cx="26" cy="37" r="2.4"/>'
      }
    </svg>`;
  const idLine = ok
    ? `<div class="fb-result-id">编号：${esc(result.id || "")}　·　${result.attachmentCount || 0} 个附件</div>`
    : "";
  const upload = ok
    ? `<div class="fb-result-upload ok">${state.feedback.copied ? "已复制" : "已上传"}，服务端编号 ${esc(result.remoteId || "")}</div>`
    : `<div class="fb-result-upload">本地包已生成，可重新上传</div>`;
  const reason = ok
    ? ""
    : `<div class="fb-result-reason">原因：${esc(result.error || "上传没有完成")}</div>`;
  return `
    <div class="fb-result-body">
      ${mark}
      <div class="fb-result-headline">${ok ? "反馈已发送成功" : "反馈上传失败"}</div>
      ${idLine}
      ${upload}
      ${reason}
    </div>`;
}

/// QV 的反馈是标题栏图标打开的居中浮层：640×427、圆角 25、内边距 24，
/// 顶部一行标题 + 关闭，下面是表单与页脚。不是侧栏里的一页。
/* 添加共享：3:2 的卡片（640×427），表单行照 QV 状态面板的 96px 标签列。
   连接时正文只隐藏不塌陷，环叠在同一块区域里，卡片尺寸与位置都不动。 */
/* 扫描结果下拉：只列 Disk 共享；空结果、错误和加载都在同一个位置说清楚。 */
function scanMenuHTML(add) {
  if (!add.scan.open) return "";
  if (add.scan.busy) {
    return `<div class="add-scan-menu"><div class="add-scan-note">正在扫描…</div></div>`;
  }
  if (add.scan.error) {
    return `<div class="add-scan-menu"><div class="add-scan-note err">${esc(add.scan.error)}</div></div>`;
  }
  if (!add.scan.items.length) {
    return `<div class="add-scan-menu"><div class="add-scan-note">没有可见的共享</div></div>`;
  }
  return `<div class="add-scan-menu" role="listbox" aria-label="可见的共享">${add.scan.items
    .map(
      (name) =>
        `<button class="add-scan-item" role="option" data-act="pick-share" data-id="${esc(name)}">${esc(name)}</button>`
    )
    .join("")}</div>`;
}

function addOverlayHTML() {
  const add = state.add;
  if (!add.open) return "";

  const v = add.values;
  const editing = add.mode === "edit";
  const win = state.model && state.model.platform === "windows";
  const canScan = state.live && state.model && state.model.platform === "macos";
  const row = (key, label, placeholder, type) => `
    <div class="add-row">
      <span>${label}</span>
      <input class="add-input" data-add-field="${key}" type="${type || "text"}"
        value="${esc(v[key])}" placeholder="${placeholder}" spellcheck="false">
    </div>`;

  const shareRow = `
    <div class="add-row">
      <span>共享名称</span>
      <div class="add-scan-wrap">
        <input class="add-input" data-add-field="share" value="${esc(v.share)}" placeholder="SMB 共享名，如 TestFiles" spellcheck="false">
        <button class="add-scan ${add.scan.busy ? "is-busy" : ""}" data-act="scan-shares"
          title="${canScan ? "扫描该账号可见的共享" : "当前平台暂不支持扫描共享"}"
          aria-label="扫描共享" ${canScan && !add.busy ? "" : "disabled"}>
          ${add.scan.busy ? '<span class="add-scan-spin" aria-hidden="true"></span>' : ICONS.radar}
        </button>
        ${scanMenuHTML(add)}
      </div>
    </div>`;

  const ring = `
    <div class="add-ring" role="status" aria-label="正在连接">
      <div class="add-ring-halo" aria-hidden="true"></div>
      <svg viewBox="0 0 108 108" aria-hidden="true">
        <circle class="add-ring-track" cx="54" cy="54" r="37"></circle>
        <g class="add-ring-spin"><circle class="add-ring-arc" cx="54" cy="54" r="37"></circle></g>
      </svg>
    </div>`;

  return `
    <div class="overlay">
      <div class="add-panel ${add.busy ? "is-busy" : ""}" role="dialog" aria-modal="true" aria-label="${editing ? "编辑连接" : "添加共享"}">
        <div class="add-head">
          <span class="add-title">${editing ? "编辑连接" : "添加共享"}</span>
          <button class="fb-close" data-act="add-close" title="关闭" aria-label="关闭" ${add.busy ? "disabled" : ""}>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
          </button>
        </div>
        <div class="add-stage">
          <div class="add-form">
            <div class="add-row">
              <span>连接标识</span>
              <input class="add-input" data-add-field="id" value="${esc(v.id)}" placeholder="nas-media"
                spellcheck="false" ${editing ? "disabled" : ""}>
            </div>
            ${row("host", "主机地址", "IP 地址或主机名（192.0.2.10 或 nas.lan）")}
            ${row("user", "登录用户", "SMB 账户名，如 Admin")}
            ${row("pass", "登录密码", editing ? "留空表示不改密码" : "该账户的服务器密码", "password")}
            ${shareRow}
            ${row(
              "mount",
              win ? "挂载盘符" : "挂载位置",
              win ? "留空自动，如 Z:、Y:" : "留空自动，如 ~/mountmate/TestFiles"
            )}
            <div class="add-row">
              <span>探测间隔</span>
              <div class="add-interval-wrap">
                <input class="add-input" data-add-field="interval" type="text" inputmode="numeric"
                  autocomplete="off" value="${esc(v.interval)}" placeholder="60">
                <span class="add-unit">秒</span>
              </div>
            </div>
            <div class="add-error">${esc(add.error || "")}</div>
          </div>
          ${add.busy ? ring : ""}
        </div>
        <div class="add-foot">
          <button class="btn primary" data-act="add-submit" ${add.busy ? "disabled" : ""}>${add.busy ? (editing ? "正在保存" : "正在连接") : editing ? "保存修改" : "连接并添加"}</button>
        </div>
      </div>
    </div>`;
}

function feedbackOverlayHTML() {
  const fb = state.feedback;
  if (!fb.open) return "";

  const attachmentRows = fb.attachments
    .map(
      (item) => `
      <div class="fb-att">
        <span class="fb-att-name">${esc(item.originalName)}</span>
        <span class="fb-att-size">${bytesText(item.bytes)}</span>
        <button class="fb-att-remove" data-act="fb-remove" data-name="${esc(item.fileName)}">移除</button>
      </div>`
    )
    .join("");

  const preview =
    fb.previewOpen && fb.preview
      ? `
      <div class="fb-preview">
        <div class="fb-preview-h">将随反馈提交的诊断信息</div>
        <pre>${esc(fb.preview.metadataText)}</pre>
        <div class="fb-preview-h">日志尾部</div>
        <pre>${esc(fb.preview.logsText)}</pre>
      </div>`
      : "";

  const formBody = `
    <div class="fb-scroll">
      <textarea id="fb-text" class="fb-text" maxlength="20000" spellcheck="false"
        placeholder="截图直接 Ctrl+V 粘贴，也可以把文件拖进这里。最多 8 个，单个 ≤ 50 MB。">${esc(fb.text)}</textarea>

      ${
        fb.attachments.length
          ? `<div class="fb-att-hint">已添加 ${fb.attachments.length} 个附件：</div>`
          : ""
      }
      <div class="fb-atts">${attachmentRows}</div>
      ${preview}
    </div>`;

  const formFoot = `
    <div class="fb-status">${esc(fb.status || "")}</div>
    <div class="fb-foot-row">
      <div class="fb-logs">
        <div class="fb-logs-switch">
          <label class="fb-check"><input type="checkbox" id="fb-logs" ${fb.includeLogs ? "checked" : ""}> 附带诊断日志</label>
          <button class="fb-link" data-act="fb-preview">${fb.previewOpen ? "收起将包含的信息" : "查看将包含的信息"}</button>
        </div>
        <div class="fb-logs-hint">仅勾选后读取诊断信息与时间线；提交前可查看，目录已脱敏。</div>
        ${
          fb.pending
            ? `<div class="fb-pending">有 ${fb.pending} 条反馈还没送出去。<button class="fb-link" data-act="fb-recover">现在补传</button> · <button class="fb-link" data-act="fb-reveal">打开目录</button></div>`
            : ""
        }
      </div>
      <div class="fb-actions">
        ${
          fb.text || fb.attachments.length
            ? `<button class="btn" data-act="fb-clear" ${fb.busy ? "disabled" : ""}>清空</button>`
            : ""
        }
        <button class="btn" data-act="fb-add" ${fb.busy ? "disabled" : ""}>添加附件</button>
        <button class="btn primary fb-gap-lg" data-act="fb-submit" ${fb.busy ? "disabled" : ""}>${fb.busy ? "正在提交…" : "提交反馈"}</button>
      </div>
    </div>`;

  // 结果态：标题行收起（结论由大标题说），底部只剩 复制编号 / 关闭 / 重新上传。
  const resultFoot = `
    <div class="fb-actions">
      ${
        fb.result && fb.result.uploaded && fb.result.remoteId
          ? `<button class="btn" data-act="fb-copy">复制编号</button>`
          : ""
      }
      <button class="btn" data-act="fb-close">关闭</button>
      ${fb.result && !fb.result.uploaded ? `<button class="btn primary" data-act="fb-recover">重新上传</button>` : ""}
    </div>`;

  return `
    <div class="overlay">
      <div class="fb-panel ${fb.result ? "is-result" : ""}" role="dialog" aria-modal="true" aria-label="反馈">
        ${
          fb.result
            ? ""
            : `<div class="fb-head">
          <span class="fb-title">反馈</span>
          <button class="fb-close" data-act="fb-close" title="关闭" aria-label="关闭">
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
          </button>
        </div>`
        }
        <div class="fb-body">${fb.result ? feedbackResultHTML(fb.result) : formBody}</div>
        <div class="fb-foot">${fb.result ? resultFoot : formFoot}</div>
      </div>
    </div>`;
}

function windowHTML(model, view) {
  const needs = model.targets.filter((t) => t.state === "adrift" || t.state === "snagged").length;
  const views = {
    shares: () => sharesView(model),
    timeline: () => timelineView(model),
    doctor: () => doctorView(model),
    settings: () => settingsView(model)
  };
  const current = view;
  const nav = [
    ["shares", "共享", ICONS.shares, needs || ""],
    ["timeline", "时间线", ICONS.timeline, ""],
    ["doctor", "诊断", ICONS.doctor, ""],
    ["settings", "设置", ICONS.settings, ""]
  ];
  const mac = model.platform !== "windows";
  const status = model.degraded ? "未在探测" : "探测中";
  const lights = mac
    ? `
      <div class="win-lights">
        <button class="win-dot close" data-act="win-close" title="关闭" aria-label="关闭">
          <svg width="8" height="8" viewBox="0 0 8 8" fill="none" aria-hidden="true"><path d="M1.5 1.5l5 5M6.5 1.5l-5 5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>
        </button>
        <button class="win-dot min" data-act="win-min" title="最小化" aria-label="最小化">
          <svg width="8" height="8" viewBox="0 0 8 8" fill="none" aria-hidden="true"><path d="M1 4h6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>
        </button>
        <button class="win-dot zoom is-off" disabled aria-label="窗口不可最大化"></button>
      </div>`
    : "";
  const caption = mac
    ? ""
    : `
      <div class="tb-caption">
        <button class="tb-cap" data-act="win-min" title="最小化" aria-label="最小化">
          <svg width="17" height="17" viewBox="0 0 17 17" fill="none" aria-hidden="true"><path d="M2.5 8.5h12" stroke="currentColor" stroke-width="3" stroke-linecap="round"/></svg>
        </button>
        <button class="tb-cap close" data-act="win-close" title="关闭" aria-label="关闭">
          <svg width="17" height="17" viewBox="0 0 17 17" fill="none" aria-hidden="true"><path d="M3 3l11 11M14 3L3 14" stroke="currentColor" stroke-width="3" stroke-linecap="round"/></svg>
        </button>
      </div>`;

  const resizeZones = state.live
    ? ["n", "s", "e", "w", "ne", "nw", "se", "sw"]
        .map((edge) => `<div class="rz rz-${edge}" data-rz="${edge}"></div>`)
        .join("")
    : "";

  return `
    <div class="win ${mac ? "is-mac" : "is-windows"}">
      ${resizeZones}
      <!-- 整条标题栏可拖：deep 才会覆盖子元素；按钮与输入仍由 Tauri 的 clickable 判定拦下。 -->
      <header class="titlebar" data-tauri-drag-region="deep">
        <div class="tb-left">${lights}</div>
        <div class="tb-right">
          <span class="tb-status">${status}</span>
          <button class="tb-icon ${state.feedback.open ? "on" : ""}" data-act="tb-feedback" title="发送反馈" aria-label="发送反馈">${ICONS.feedback}</button>
          ${caption}
        </div>
      </header>

      <div class="win-body">
        <aside class="side">
          <nav class="side-nav">
            ${nav
              .map(
                ([k, label, icon, badge]) => `
              <button class="nav ${current === k ? "on" : ""}" data-view="${k}">
                ${icon}<span>${label}</span>${badge ? `<i class="nav-badge">${badge}</i>` : ""}
              </button>`
              )
              .join("")}
          </nav>
          <div class="side-foot">
            <span class="mark">${ICONS.mark}</span>
            <span class="side-name">Mooring</span>
            <span class="side-ver">${esc(model.version)}</span>
          </div>
        </aside>
        <section class="content">${views[view]()}</section>
      </div>
      ${addOverlayHTML()}
      ${feedbackOverlayHTML()}
    </div>`;
}
