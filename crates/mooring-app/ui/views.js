/* 视图层：输入是一份已经整理好的模型，输出是字符串。
   配色一律走 ui.css 与 theme.css 的变量，这里没有颜色字面量。 */

/* 已保存密码在编辑框里的占位。它是固定字面量，不是真密码：明文从不下发到界面，
   保存时若原样提交这串，后端按「留空」处理，只改其它字段，不动凭据。 */
const PASSWORD_MASK = "********";

/* 行左缘的拖拽手柄：六个方块，两列三行。只有按住它才能拖，点行本身仍是选中。 */
const ROW_GRIP = `<span class="row-grip" title="拖动排序" aria-hidden="true">${"<i></i>".repeat(6)}</span>`;

const STATE_META = {
  moored: { text: "已挂载", cls: "s-moored", act: "open", actText: "立即打开" },
  adrift: { text: "已断开", cls: "s-adrift", act: "retry", actText: "立即重试" },
  hauling: { text: "挂载中", cls: "s-hauling", act: "retry", actText: "立即重试" },
  snagged: { text: "需处理", cls: "s-snagged", act: "resolve", actText: "立即重试" },
  unmoored: { text: "已卸载", cls: "s-unmoored", act: "mount", actText: "立即挂载" }
};

const ICONS = {
  mark: '<svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 8.6V4.2c0-.6.7-.9 1.1-.5L6 6.7l2.9-3c.4-.4 1.1-.1 1.1.5v4.4" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  scan: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M13.5 8a5.5 5.5 0 1 1-1.7-4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><path d="M13.6 2.4v2.8H10.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  radar: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><circle cx="8" cy="8" r="5.2" stroke="currentColor" stroke-width="1.2" opacity=".5"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><path d="M8 8l4.2-3.2" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><path d="M12.4 8a4.4 4.4 0 0 0-4.4-4.4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>',
  gear: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><circle cx="8" cy="8" r="2.1" stroke="currentColor" stroke-width="1.3"/><path d="M8 1.7v1.4M8 12.9v1.4M1.7 8h1.4M12.9 8h1.4M3.6 3.6l1 1M11.4 11.4l1 1M12.4 3.6l-1 1M4.6 11.4l-1 1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>',
  doctor: '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M2.4 8h2.2l1.3-3 2.2 6 1.4-3h4.1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  /* 标题栏气泡：viewBox 收到图形自身的包围盒（128,128–938.67,866.22），墨水宽 15。
     按 1024 的整幅缩放会再小一圈，和旁边三个图标不在同一条视觉带上。 */
  feedback: '<svg width="15" height="13.6567" viewBox="128 128 810.667 738.219" fill="currentColor" fill-rule="evenodd" aria-hidden="true"><path d="M401.493333 725.333333H213.333333a85.333333 85.333333 0 0 1-85.333333-85.333333V213.333333a85.333333 85.333333 0 0 1 85.333333-85.333333h640a85.333333 85.333333 0 0 1 85.333334 85.333333v426.666667a85.333333 85.333333 0 0 1-85.333334 85.333333h-187.818666l-96.853334 140.885334a42.666667 42.666667 0 0 1-70.314666 0L401.493333 725.333333zM320 490.581333a42.666667 42.666667 0 1 0 0-85.333333 42.666667 42.666667 0 0 0 0 85.333333zm213.333333 0a42.666667 42.666667 0 1 0 0-85.333333 42.666667 42.666667 0 0 0 0 85.333333zm213.333334 0a42.666667 42.666667 0 1 0 0-85.333333 42.666667 42.666667 0 0 0 0 85.333333z"/></svg>',
  /* 标题栏齿轮：17 画布上拼实心齿轮——盘半径 5、齿顶 7.2、齿 2.8×3.6、中孔 2。
     整枚渲到 16，墨水约 13.5，比气泡小一圈。字体里的齿轮是细线描边，夹在实心气泡
     与 3 px 的关闭之间像另一个控件。 */
  "tb-gear": '<svg width="16" height="16" viewBox="0 0 17 17" aria-hidden="true"><g fill="currentColor"><circle cx="8.5" cy="8.5" r="5"/><rect x="7.1" y="1.3" width="2.8" height="3.6"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(45 8.5 8.5)"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(90 8.5 8.5)"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(135 8.5 8.5)"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(180 8.5 8.5)"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(225 8.5 8.5)"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(270 8.5 8.5)"/><rect x="7.1" y="1.3" width="2.8" height="3.6" transform="rotate(315 8.5 8.5)"/></g><circle cx="8.5" cy="8.5" r="2" fill="var(--bg-elevated)"/></svg>',
  /* 标题栏加号：与齿轮同一套实心画法（17 画布、臂宽 2.8、总长 12），
     旁边三枚里两枚是实心，描边加号会显得轻一档。 */
  "tb-plus": '<svg width="16" height="16" viewBox="0 0 17 17" aria-hidden="true"><path fill="currentColor" d="M7.1 2.5h2.8v4.6h4.6v2.8h-4.6v4.6H7.1v-4.6H2.5V7.1h4.6z"/></svg>',
  /* 复制：两张错位叠放的圆角纸，前一张留白边，重叠处才分得开。 */
  copy: '<svg width="15" height="15" viewBox="0 0 16 16" aria-hidden="true"><g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"><rect x="5.4" y="5.4" width="8.2" height="8.2" rx="1.6"/><path d="M10.6 5.4V3.9c0-.8-.6-1.4-1.4-1.4H3.9c-.8 0-1.4.6-1.4 1.4v5.3c0 .8.6 1.4 1.4 1.4h1.5"/></g></svg>',
  anchor: '<svg width="26" height="26" viewBox="0 0 24 24" fill="none" aria-hidden="true"><circle cx="12" cy="5" r="2" stroke="currentColor" stroke-width="1.5"/><path d="M12 7v11M6.5 14.5c0 3 2.5 4.5 5.5 4.5s5.5-1.5 5.5-4.5M8.6 10.4 12 12.6l3.4-2.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>'
};

function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
}

/* 挂载点的最后一段。完整路径已经在标题下面那行出现过，字段行再抄一遍，
   看起来像两个不同的东西；这里只留共享名，回答「挂在哪一级」。
   Windows 的挂载点是一个盘符（`Z:`），没有可省的父目录，原样返回。 */
function mountLeaf(path) {
  const text = String(path == null ? "" : path);
  const trimmed = text.replace(/[\\/]+$/, "");
  if (!trimmed) return text;
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || text;
}

/* 还在连接路上：刚加进来、或者主机已经探通、挂载还没开始。
   这两种都还不能算「断了」——画成红字会让人去点重试，替程序跑它本来就要跑的第一步。
   只看 `last`（上一次探测结论），不看探测次数：次数缺字段时会把真失败也判成连接中。 */
function isConnecting(t) {
  if (t.state !== "adrift" || t.mounted) return false;
  if (t.last == null) return true;
  // 探通了、但还没记过任何一次挂载动作：正往挂载作业里走。
  return t.last === "ok" && !t.lastMount;
}

/* 导航徽标只数「要人处理」的：正在连接的不算，挂载中的不算。 */
function needsAttention(targets) {
  return targets.filter((t) => (t.state === "adrift" && !isConnecting(t)) || t.state === "snagged").length;
}

/* 手动挂载的目标探通了、卷不在，不该显示「已断开」——那不是断线，是等用户点。
   文案走中性色（与解缆同一档），动作仍是「立即挂载」。 */
function stateMeta(t) {
  if (isConnecting(t)) {
    return { text: "连接中", cls: "s-hauling", act: null, actText: "" };
  }
  if (!t.autoMount && t.state === "adrift" && t.last === "ok" && !t.mounted) {
    if (t.lastMount && t.lastMount !== "ok") {
      return { text: "未挂上", cls: "s-adrift", act: "retry", actText: "立即挂载" };
    }
    return { text: "待挂载", cls: "s-unmoored", act: "retry", actText: "立即挂载" };
  }
  // 挂在别处是另一种事：共享是通的、数据也在，只是不归本程序管。
  // 给它自己的词和颜色，不混进「需处理」那一格的橙。
  if (t.elsewhere) {
    return { text: "他人挂载", cls: "s-elsewhere", act: "retry", actText: "重新尝试" };
  }
  const meta = STATE_META[t.state] || STATE_META.adrift;
  // 挂载作业在跑的时候不给「立即重试」：再点一次只是排第二个动作，不会更快。
  if (t.state === "hauling") return { ...meta, act: null };
  return meta;
}

/* 卡片副行把地址、共享名与「延迟」并排：三段之间一条竖线。
   放回标题行会和名字抢宽度，名字一长就把地址挤成省略号。 */
/* 延迟按网络质量上色：<30 不上色（就是副行原本的灰）、30–100 橙、>100 红。
   顺畅是常态，常态不该带颜色；只有「偏慢」和「拖」值得被一眼看见。
   只动字色，不加底色——同一行里状态胶囊已经是一块色，再叠一层会互相解释不清。
   边界写死成两个显式比较：100 属于「一般」，差一个等号就成了红色。 */
function latencyClass(ms) {
  if (typeof ms !== "number" || !Number.isFinite(ms)) return "";
  if (ms < 30) return "";
  if (ms <= 100) return " lat-mid";
  return " lat-slow";
}

/* 副行里的毫秒数，取的是那行文案本身而不是 `last_ms` 字段：
   断线时字段可能还留着上一次的成功读数，而屏幕上写的是「密码被拒」——
   照字段上色会把一句失败说明染成绿色。
   名字不能叫 `latencyOf`：bridge.js 里那个同名函数返回 { text, unit }，
   脚本按顺序加载、后声明的同名函数会覆盖前面一个，分级就永远拿不到数字。 */
function subLatencyMs(sub) {
  const hit = /^延迟 (\d+) ms$/.exec(sub);
  return hit ? Number(hit[1]) : null;
}

function rowMetaHTML(t) {
  // 副行三段同一套字：地址与延迟不再走等宽，只由延迟分级给颜色。
  const sub = String(t.sub == null ? "" : t.sub);
  const ms = subLatencyMs(sub);
  const telemetry = ms === null ? "" : ` class="${latencyClass(ms).trim()}"`;
  return `<span>${esc(t.host)}</span><i class="sep" aria-hidden="true"></i><span>${esc(t.share)}</span><i class="sep" aria-hidden="true"></i><span${telemetry}>${esc(sub)}</span>`;
}

function rowHTML(t, card = false) {
  const m = stateMeta(t);
  // 卡片是导航面：状态做成胶囊钉在右上角，动作全部留在详情页。
  // 行内再放按钮会占住副行右侧，明明还有空位却把地址和延迟挤成省略号。
  const stateChip = `<span class="row-state">${m.text}</span>`;
  const act = m.act ? `<button class="row-act" data-act="${m.act}" data-id="${t.id}">${m.actText}</button>` : "";
  return `
    <div class="row ${m.cls}" data-id="${t.id}" tabindex="0" role="button" aria-label="${esc(t.label)}，${m.text}">
      <span class="bar" aria-hidden="true"></span>
      <div class="row-main">
        <div class="row-line">
          <span class="row-title">${esc(t.label)}</span>
          ${card ? "" : `<span class="row-addr">${esc(t.host)}/${esc(t.share)}</span>`}
        </div>
        <div class="row-sub${card ? " row-sub-meta" : ""}">${card ? rowMetaHTML(t) : esc(t.sub)}</div>
        <div class="meter" aria-hidden="true"><i style="width:${Math.max(0, Math.min(100, t.meter))}%"></i></div>
      </div>
      <div class="row-side">
        ${stateChip}
        ${card ? "" : act}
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

/* 锁屏：压在整窗上的一层。五个阶段——设密码、确认、解锁、输恢复码、保存恢复码。
   启动时只走「解锁」，没设过密码就直接进；设密码从设置页进来。
   密码用格子只表达「输了几位」，真正的输入在一个透明 input 里；
   恢复码是另一把钥匙，走单独的可见文本框，跟 4/6 格互不相干。 */
function lockHTML(lock) {
  const title =
    lock.phase === "confirm"
      ? "再输入一次"
      : lock.phase === "unlock"
        ? "输入启动密码"
        : lock.phase === "recover"
          ? "输入恢复码"
          : lock.phase === "recovery"
            ? "保存恢复码"
            : lock.resetting
              ? "设置新密码"
              : "设置启动密码";
  const note =
    lock.phase === "confirm"
      ? "与上一次保持一致"
      : lock.phase === "unlock"
        ? `${lock.length} 位数字`
        : lock.phase === "recover"
          ? "16 位，分组用 - 连起来也行"
          : lock.phase === "recovery"
            ? "这是重设密码的唯一凭据"
            : lock.resetting
              ? `输入 ${lock.length} 位新密码`
              : `输入 ${lock.length} 位数字`;

  if (lock.phase === "recovery") {
    const saved = lock.savedPath
      ? `<span class="lock-ok" title="${esc(lock.savedPath)}">已保存</span>`
      : `<span class="lock-err">还没保存</span>`;
    return `
      <div class="lock" data-phase="recovery">
        <div class="lock-card" role="dialog" aria-modal="true" aria-label="${title}">
          <div class="lock-title">${title}</div>
          <p class="lock-sub">${note}</p>
          <div class="lock-code" aria-label="恢复码">${esc(lock.recovery)}</div>
          <p class="lock-note">用它可以在忘记密码时重设。相当于另一把钥匙：放进密码管理器，
            或抄在纸上，别留在会同步的目录里。</p>
          <div class="lock-foot">
            ${saved}
            <button class="btn" data-act="lock-save">保存到文件</button>
            <button class="btn primary" data-act="lock-done">完成</button>
          </div>
        </div>
      </div>`;
  }

  if (lock.phase === "recover") {
    return `
      <div class="lock ${lock.error ? "is-wrong" : ""}" data-phase="recover">
        <div class="lock-card" role="dialog" aria-modal="true" aria-label="${title}">
          <div class="lock-title">${title}</div>
          <p class="lock-sub">${note}</p>
          <input class="lock-field" type="text" autocomplete="off" spellcheck="false"
            maxlength="19" placeholder="XXXX-XXXX-XXXX-XXXX" aria-label="恢复码"
            value="${esc(lock.recoveryInput)}">
          <div class="lock-foot">
            <span class="lock-err">${esc(lock.error)}</span>
            <button class="btn" data-act="lock-cancel">取消</button>
            <button class="btn primary" data-act="lock-recover">继续</button>
          </div>
        </div>
      </div>`;
  }

  /* 格子本身不画描边（反馈 Q 追加）；`is-next` 只用来在那一格里放出闪烁的光标线，
     这层样式在 window.css，别再给它加边框。 */
  const boxes = Array.from(
    { length: lock.length },
    (_, index) =>
      `<span class="lock-box ${index < lock.digits.length ? "is-filled" : ""}${
        index === lock.digits.length ? " is-next" : ""
      }"><i></i></span>`
  ).join("");
  const ready = lock.digits.length === lock.length && !lock.busy;
  /* 解锁页只有「输入启动密码 / 6 位数字」，看不出这密码是什么、哪来的（反馈 Q · M-0027）。
     补一句用途；有恢复码时才提重设的路，没有恢复码提了是空头支票。 */
  const hint =
    lock.phase === "unlock"
      ? `<p class="lock-note">这是你自己在这台电脑上设的启动密码，用来保护已保存的共享凭据。${
          lock.hasRecovery ? "忘了就用恢复码重设。" : ""
        }</p>`
      : "";
  const forgot =
    lock.phase === "unlock" && lock.hasRecovery
      ? '<button class="lock-link" data-act="lock-forgot">忘记密码</button>'
      : "";
  const body = `
    <div class="lock-boxes">${boxes}</div>
    <div class="lock-foot">
      <span class="lock-err">${esc(lock.error)}</span>
      ${forgot}
      ${
        lock.phase === "unlock"
          ? ""
          : '<button class="btn" data-act="lock-cancel">取消</button>'
      }
      <button class="btn primary" data-act="lock-submit" ${ready ? "" : "disabled"}>
        ${lock.phase === "unlock" ? "解锁" : "下一步"}
      </button>
    </div>
    <input class="lock-input" type="text" inputmode="numeric" autocomplete="off"
      maxlength="${lock.length}" aria-label="启动密码">`;

  return `
    <div class="lock ${lock.error ? "is-wrong" : ""}" data-phase="${lock.phase}">
      <div class="lock-card" role="dialog" aria-modal="true" aria-label="${title}">
        <div class="lock-title">${title}</div>
        <p class="lock-sub">${note}</p>
        ${hint}
        ${body}
      </div>
    </div>`;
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
      <button class="btn wide" data-act="config">打开配置目录</button>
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

/* 容量按十进制换算：盘上标的是 16TB，指的就是 16×10¹² 字节，跟系统里显示的对照得上。
   用 1024 进制会和 Finder、资源管理器给出的数字差一截，用户会以为算错了。 */
function fmtBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "—";
  if (bytes >= 1e12) return `${(bytes / 1e12).toFixed(2)} TB`;
  if (bytes >= 1e9) {
    const gb = bytes / 1e9;
    return `${gb >= 100 ? Math.round(gb) : gb.toFixed(1)} GB`;
  }
  return `${Math.max(1, Math.round(bytes / 1e6))} MB`;
}

/* 三个同心环，由外到内：已用、可用、总容量。
   前两个是真比例，第三个画满当基准——总容量本身不是一个占比，套进度没有意义。
   容量读不到就不画：三个空环比不画更让人以为盘是空的。 */
/* 详情卡的动作按钮：静止是 32 的圆，悬停长成 100 的胶囊并露出文案。
   五个动作同一形态，色调分三种：primary（绿，当前最该做的那件事）、
   plain（中性）、danger（红，删除）。
   展开态记在 state.pillHover 里，重建出来的按钮直接带着它，见 app.js 的指针处理。 */
function actBtn(act, icon, label, id, tone, extra) {
  const key = `${act}:${id}`;
  const open = state.pillHover === key ? " is-open" : "";
  const tint = tone ? ` t-${tone}` : "";
  return `<button class="act${tint}${open}${extra ? " " + extra : ""}" data-act="${act}" data-id="${id}"
          data-key="${key}" aria-label="${label}" title="${label}">
          <span class="act-ico">${icon}</span><span class="act-label">${label}</span>
        </button>`;
}

/* 删除挂载：形态与其余四枚相同，只是红。图标用给定的那一个（448×512 的垃圾桶），
   文案跟着二次确认变字。 */
function deleteBtn(t, label) {
  const pending = t.id === state.pendingDelete ? "pending" : "";
  return actBtn("delete-target", TRASH_ICON, label, t.id, "danger", pending);
}

const TRASH_ICON =
  '<svg viewBox="0 0 448 512" aria-hidden="true"><path fill="currentColor" d="M135.2 17.7L128 32H32C14.3 32 0 46.3 0 64S14.3 96 32 96H416c17.7 0 32-14.3 32-32s-14.3-32-32-32H320l-7.2-14.3C307.4 6.8 296.3 0 284.2 0H163.8c-12.1 0-23.2 6.8-28.6 17.7zM416 128H32L53.2 467c1.6 25.3 22.6 45 47.9 45H346.9c25.3 0 46.3-19.7 47.9-45L416 128z"></path></svg>';

const ACT_ICONS = {
  /* 一律实心、24 网格、只吃 currentColor，与垃圾桶那枚同一画法：
     都按「墨迹铺满 2..22」来画，所以五枚摆在一起时大小、重量是一致的。
     线条版与实心版混排过一版，细线那些显得又小又轻，看着像从别处抠来的。 */
  open: '<svg viewBox="2 3.8 20 16.4" aria-hidden="true"><path fill="currentColor" d="M2 6.4A2.6 2.6 0 0 1 4.6 3.8h4.1l2.1 2.1H19.4A2.6 2.6 0 0 1 22 8.5v9.1a2.6 2.6 0 0 1-2.6 2.6H4.6A2.6 2.6 0 0 1 2 17.6z"/></svg>',
  retry: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 3a9 9 0 1 0 8.5 12h-2.2A6.8 6.8 0 1 1 12 5.2V9l5-4-5-4z"/></svg>',
  mount: '<svg viewBox="4 3 16 17.5" aria-hidden="true"><path fill="currentColor" d="M11 3h2v10.2l3.3-3.3 1.4 1.4L12 17l-5.7-5.7 1.4-1.4 3.3 3.3zM4 18h16v2.5H4z"/></svg>',
  unmount: '<svg viewBox="4 3 16 17.5" aria-hidden="true"><path fill="currentColor" d="M11 21h2V10.8l3.3 3.3 1.4-1.4L12 7l-5.7 5.7 1.4 1.4 3.3-3.3zM4 3.5h16V6H4z"/></svg>',
  edit: '<svg viewBox="3 2.6 17.4 18.4" aria-hidden="true"><path fill="currentColor" d="M3 17.2V21h3.8L19.9 6.9a1.6 1.6 0 0 0 0-2.3l-1.5-1.5a1.6 1.6 0 0 0-2.3 0L3 17.2z"/></svg>',
  pause: '<svg viewBox="5 3.5 14 17" aria-hidden="true"><path fill="currentColor" d="M5 3.5h4.9v17H5zM14.1 3.5h4.9v17h-4.9z"/></svg>',
};

function ringHTML(t) {
  const cap = t.capacity;
  if (!cap || !(cap.total > 0)) return "";
  const used = Math.max(0, Math.min(cap.total, cap.used || 0));
  const free = Math.max(0, cap.total - used);
  const pctUsed = (used / cap.total) * 100;
  const pctFree = 100 - pctUsed;
  const arc = (r, pct, cls) => {
    const c = 2 * Math.PI * r;
    const len = (pct / 100) * c;
    return `<circle class="ring-track" cx="66" cy="66" r="${r}"></circle>
      <circle class="ring-arc ${cls}" cx="66" cy="66" r="${r}"
        stroke-dasharray="${len.toFixed(2)} ${(c - len).toFixed(2)}"
        transform="rotate(-90 66 66)"></circle>`;
  };
  return `
      <div class="ring-block">
        <svg class="ring" viewBox="0 0 132 132" role="img"
          aria-label="已用 ${pctUsed.toFixed(0)}%，可用 ${pctFree.toFixed(0)}%">
          ${arc(60, pctFree, "r-free")}
          ${arc(45, pctUsed, "r-used")}
          ${arc(31, 100, "r-total")}
          <text class="ring-v" x="66" y="74" text-anchor="middle">${pctUsed.toFixed(0)}<tspan class="ring-u" dx="2">%</tspan></text>
        </svg>
        <div class="ring-legend">
          <div class="ring-row"><i class="dot r-used"></i><span>已用</span><b>${fmtBytes(used)}</b></div>
          <div class="ring-row"><i class="dot r-free"></i><span>可用</span><b>${fmtBytes(free)}</b></div>
          <div class="ring-row"><i class="dot r-total"></i><span>总容量</span><b>${fmtBytes(cap.total)}</b></div>
        </div>
      </div>`;
}

/* 三列读数：延迟、连续失败、探测次数。
   原来长在共享页的详情面板里，诊断页也要看这三个数——详情面板只留容量与动作，
   读数跟着「为什么连不上」这个问题走到诊断页。 */
function metricsHTML(t) {
  return `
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
    </div>`;
}

function sparkHTML(t) {
  const m = stateMeta(t);
  const filled = t.series.filter((v) => v > 0);
  const mean = filled.length ? filled.reduce((a, b) => a + b, 0) / filled.length : null;
  const meanText = mean === null ? "平均 —" : `平均 ${mean >= 1000 ? (mean / 1000).toFixed(1) + " s" : Math.round(mean) + " ms"}`;
  /* 少于两个点画不出折线，所以标题不能报次数：只有一次样本时说「最近 1 次探测耗时」，
     下面却写「还没攒够样本」，同一块里自相矛盾。没有轴就没有「最早的 / 最近一次」。 */
  const empty = t.series.length < 2;
  return `
    <div class="spark-card">
      <div class="spark-head">
        <span>${empty ? "探测耗时" : `最近 ${t.series.length} 次探测耗时`}</span>
        <span class="spark-avg">${meanText}</span>
      </div>
      ${
        empty
          ? '<div class="spark-empty">还没攒够样本</div>'
          : `<svg class="spark ${m.cls}" viewBox="0 0 320 56" preserveAspectRatio="none" aria-hidden="true">
              <path class="spark-line" d="${sparkPath(t.series)}" />
              <path class="spark-area" d="${sparkPath(t.series)} L316 56 L4 56 Z" />
            </svg>
            <div class="spark-axis"><span>最早的</span><span>最近一次</span></div>`
      }
    </div>`;
}

const LOG_KIND = {
  dropout: "断开",
  recovered: "恢复",
  connected: "连接",
  warn: "警告",
  intent: "意图",
  other: "记录"
};

function logClock(at) {
  const d = new Date(at);
  const pad = (n) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

/* 账号写法不统一：`NAS\enosawa`、`enosawa@nas`、`enosawa` 是同一个。 */
function sameAccountName(a, b) {
  const plain = (name) =>
    String(name || "")
      .split("\\")
      .pop()
      .split("@")[0]
      .trim()
      .toLowerCase();
  const left = plain(a);
  return !!left && left === plain(b);
}

function conflictHTML(t, model) {
  // `null` 是「还没读到」，空数组是「读到了但一条没有」——两者不能都说成正在读取。
  const loading = model.conflict == null;
  const users = [];
  for (const session of model.conflict || []) {
    if (session.user && !users.includes(session.user)) users.push(session.user);
  }
  const sameUser = users.length > 0 && users.every((user) => sameAccountName(user, t.user));
  const who = users.length ? `（${users.join("、")}）` : "";
  const lead = loading
    ? "这台服务器上已有一条别的凭据的连接，正在读取它的身份。"
    : sameUser
      ? `这台服务器上已有同账号${who}的连接，但复用它挂载没有成功。`
      : users.length
        ? `这台服务器上已有一条别的账号${who}的连接。`
        : "这台服务器上已有一条另一套凭据的连接，但读不到它的身份。";
  const rule = sameUser
    ? "先断开再重试。"
    : "Windows 一个登录会话只允许一套凭据，必须先断开它，才能用服务器账号挂载。";
  return `<div class="conflict">
    <div class="conflict-text">${esc(lead)}${esc(rule)}</div>
    <button class="btn" data-act="disconnect-conflict" data-id="${t.id}">断开旧连接并重试</button>
  </div>`;
}

/* 停用的共享也能选中：它没有探测/容量这些活数据，详情只给身份、来源和「启用」。
   不给「删除」——删除走的是引擎里的目标，停用项不在那儿，得先启用才能删。 */
function disabledDetailHTML(d) {
  return `
    <div class="detail">
      <div class="detail-head">
        <div>
          <div class="detail-title">${esc(d.share)}</div>
          <div class="detail-sub">${esc(d.mount)}</div>
        </div>
      </div>

      <div class="detail-meta">
        <div><span>协议</span><b>SMB</b></div>
        <div><span>状态</span><b>已停用</b></div>
        <div><span>挂载点</span><b>${esc(mountLeaf(d.mount))}</b></div>
        <div><span>登录后</span><b>${d.autoMount ? "自动挂载" : "手动挂载"}</b></div>
      </div>

      <div class="detail-actions">
        <button class="btn primary" data-act="enable-target" data-id="${esc(d.id)}">启用</button>
      </div>
    </div>`;
}

function detailHTML(t, model) {
  const m = stateMeta(t);
  const events = model.shareLog || [];
  const conflict = t.state === "snagged" && t.lastMount === "credential-conflict";
  return `
    <div class="detail">
      <div class="detail-head">
        <div>
          <div class="detail-title">${esc(t.label)}</div>
          <div class="detail-sub">${esc(t.mount)}</div>
        </div>
      </div>

      <div class="detail-meta">
        <div><span>协议</span><b>SMB</b></div>
        <div><span>探测</span><b>每 ${t.interval} 秒</b></div>
        <div><span>挂载点</span><b>${esc(mountLeaf(t.mount))}</b></div>
        <div><span>登录后</span><b>${t.autoMount ? "自动挂载" : "手动挂载"}</b></div>
      </div>

      ${conflict ? conflictHTML(t, model) : t.note ? `<div class="detail-note ${m.cls}">${esc(t.note)}</div>` : ""}

      ${ringHTML(t)}

      <div class="detail-actions">
        ${m.act ? actBtn(m.act, ACT_ICONS[m.act] || ACT_ICONS.open, m.actText, t.id, "primary") : ""}
        ${actBtn("edit-target", ACT_ICONS.edit, "编辑连接", t.id)}
        ${actBtn(
          t.intent === "mounted" ? "unmount" : "mount",
          ACT_ICONS.mount,
          t.intent === "mounted" ? "立即卸载" : "立即挂载",
          t.id
        )}
        ${actBtn("disable-target", ACT_ICONS.pause, "暂停巡检", t.id)}
        ${deleteBtn(t, state.pendingDelete === t.id ? "确认删除" : "删除挂载")}
      </div>

      <div class="events">
        <div class="events-head">
          <span>最近事件</span>
          <button class="event-copy" data-act="copy-share-log" title="复制最近事件" aria-label="复制最近事件" ${events.length ? "" : "disabled"}>${ICONS.copy}</button>
        </div>
        ${
          events.length
            ? `<div class="event-log" role="log">
                ${events
                  .map(
                    (e) => `
                <div class="event-line k-${esc(e.kind)}">
                  <span class="event-at">${esc(logClock(e.at))}</span>
                  <span class="event-kind">${esc(LOG_KIND[e.kind] || "记录")}</span>
                  <span class="event-text">${esc(e.text)}</span>
                </div>`
                  )
                  .join("")}
              </div>`
            : '<div class="event empty-row">这个共享还没有记录</div>'
        }
      </div>
    </div>`;
}

function sharesView(model) {
  // 只剩停用项时也必须画出列表：否则全部停用后这一页会变成"空态"，再也点不到它们。
  if (!model.targets.length && !(model.disabled || []).length) {
    return `<div class="page">${emptyBlock(model)}</div>`;
  }
  const disabled = model.disabled || [];
  const pickedDisabled = disabled.find((x) => x.id === model.selected);
  const t = pickedDisabled || model.targets.find((x) => x.id === model.selected) || model.targets[0] || null;
  return `
    <div class="page split">
      <div class="list-col">
        <div class="list">
          ${model.targets
            .map(
              (x) =>
                `<div class="row-wrap ${t && x.id === t.id ? "on" : ""}">${ROW_GRIP}${rowHTML(x, true)}</div>`
            )
            .join("")}
          ${(model.disabled || [])
            .map(
              (x) => `
            <div class="row off${x.id === model.selected ? " on" : ""}" data-id="${esc(x.id)}" tabindex="0" role="button" aria-label="${esc(x.share)}，已停用">
              <span class="bar" aria-hidden="true"></span>
              <div class="row-main">
                <div class="row-line">
                  <span class="row-title">${esc(x.share)}</span>
                </div>
                <div class="row-sub">
                  <span>${esc(x.host)}</span><i class="sep" aria-hidden="true"></i><span>${esc(x.share)}</span><i class="sep" aria-hidden="true"></i><span>已停用，不参与探测</span>
                </div>
                <div class="meter" aria-hidden="true"><i style="width:0%"></i></div>
              </div>
              <div class="row-side">
                <span class="row-state">已停用</span>
              </div>
            </div>`
            )
            .join("")}
        </div>
      </div>
      <div class="detail-wrap">
        ${pickedDisabled ? disabledDetailHTML(pickedDisabled) : t ? detailHTML(t, model) : ""}
      </div>
    </div>`;
}

/* 时间线只存 Unix 毫秒；钟点与时长都在前端算，不落第二份格式。 */
function fmtClock(at) {
  const d = new Date(at);
  const pad = (n) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function fmtDuration(ms) {
  if (ms == null) return "—";
  const secs = Math.round(ms / 1000);
  if (secs < 60) return `${secs} 秒`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return secs % 60 ? `${mins} 分 ${secs % 60} 秒` : `${mins} 分钟`;
  return `${Math.floor(mins / 60)} 小时 ${mins % 60} 分`;
}

/* 诊断页下半段：全机汇总加这一条共享的掉线与恢复。
   汇总回答「这台机器断过几回」，列表回答「这一条最近怎么断的」——两种口径分开写清楚，
   否则用户看到「全机 5 次」和列表里 1 条，会以为漏记。 */
function timelineHTML(model) {
  const t = model.timeline;
  const rows = (t && t.rows) || [];
  return `
      <div class="doctor-bar">
        <span class="doctor-target">掉线与恢复</span>
        <span class="doctor-host">上面三个数是全机，列表只列这一条共享</span>
      </div>
      <div class="stat-row">
        <div class="stat"><div class="stat-k">全机断开</div><div class="stat-v">${t ? t.dropouts : 0}<span>次</span></div></div>
        <div class="stat"><div class="stat-k">全机恢复</div><div class="stat-v">${t ? t.recoveries : 0}<span>次</span></div></div>
        <div class="stat"><div class="stat-k">平均恢复</div><div class="stat-v small">${t && t.recoveryAvgMs != null ? fmtDuration(t.recoveryAvgMs) : "—"}</div></div>
      </div>
      ${
        rows.length
          ? `<table class="tl">
              <thead><tr><th>时刻</th><th>事项</th><th class="right">距上一条</th></tr></thead>
              <tbody>${rows
                .map((e, i) => {
                  const prev = rows[i + 1];
                  const gap = prev ? fmtDuration(Number(e.at) - Number(prev.at)) : "—";
                  return `<tr>
                    <td class="mono">${fmtClock(e.at)}</td>
                    <td class="move">${e.what === "dropout" ? "断开" : "恢复"}</td>
                    <td class="right mono">${gap}</td>
                  </tr>`;
                })
                .join("")}</tbody>
            </table>`
          : '<div class="verdict">这一条共享还没有掉线记录。连续失败到第 3 次、或者从断开恢复过来时才会写第一条。</div>'
      }`;
}

function doctorView(model) {
  const d = model.doctor;
  if (!d) {
    // 空状态：说清这一步该做什么，并给一个能立刻走的按钮。
    return `
      <div class="page narrow">
        <div class="page-head">
          <h1>诊断</h1>
          <p>连不上时先分清停在哪一步：名字、端口、共享名、凭据。</p>
        </div>
        <div class="empty">
          <div class="empty-mark">${ICONS.doctor}</div>
          <div class="empty-title">还没选中共享</div>
          <p class="empty-text">在「共享」列表里点一条，回来这里就会按四步查一遍。</p>
          <button class="btn primary" data-view="shares">去共享列表</button>
        </div>
      </div>`;
  }
  const mark = { ok: "✓", fail: "✗", skip: "—", hang: "!" };
  /* 诊断页回答的是「这一条共享怎么了」，所以三列读数与耗时曲线跟过来：
     它们在详情面板里时，用户要判断「是断了还是一直慢」得来回切页。 */
  const t = (model.targets || []).find((x) => x.id === model.selected) || null;
  return `
    <div class="page">
      <div class="page-head">
        <h1>诊断</h1>
        <p>连不上时先分清停在哪一步：名字、端口、共享名、凭据。</p>
      </div>

      <div class="doctor-bar">
        <span class="doctor-target">目标 <b>${esc(d.target)}</b></span>
        <span class="doctor-host">${esc(d.host)}</span>
        <button class="btn" data-act="diagnose" data-id="${esc(model.selected)}">重新诊断</button>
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
      ${
        t
          ? `<div class="doctor-bar">
              <span class="doctor-target">探测</span>
              <span class="doctor-host">延迟、连续失败与探测次数只在命中这一条时刷新</span>
            </div>
            ${metricsHTML(t)}
            ${sparkHTML(t)}`
          : ""
      }
      ${timelineHTML(model)}
    </div>`;
}

/* 胶囊开关：label.switch + 原生 checkbox，点/空格都由 change 事件统一派发。 */
function switchHTML(on, label) {
  return `<label class="switch">
      <input type="checkbox" aria-label="${label}" ${on ? "checked" : ""}>
      <span class="slider"></span>
    </label>`;
}

/* 设置行：开关在左，标签在上，说明另起一行贴着标签左对齐——
   说明放在同一行末尾会被截断，放到下面才读得完。 */
function setRowHTML(k, desc, control, act) {
  return `
    <div class="set-row"${act ? ` data-row-act="${act}"` : ""}>
      ${control}
      <span class="set-k">${k}</span>
      <span class="set-d">${desc}</span>
    </div>`;
}

/* 字段行：标签同样从上往下排，控件在右，与开关行同一条起始线。 */
function setFieldHTML(k, desc, control) {
  return `
    <div class="set-row is-field">
      <span class="set-k">${k}</span>
      <span class="set-d">${desc}</span>
      <span class="set-c">${control}</span>
    </div>`;
}

/* 启动密码的控件：没设过给「设置密码」，设过给「换密码 / 关闭」，
   正在挑位数时换成两档。密码本身在设置页里设，启动那一下只负责问。 */
function lockControlHTML(lock) {
  if (lock.editing) {
    return `<span class="set-acts">
      <button class="btn" data-act="lock-length" data-id="4">4 位</button>
      <button class="btn" data-act="lock-length" data-id="6">6 位</button>
      <button class="btn" data-act="lock-cancel">取消</button>
    </span>`;
  }
  if (lock.saved) {
    return `<span class="set-acts">
      <span class="set-state">已开启 · ${lock.saved} 位</span>
      <button class="btn" data-act="lock-edit">换密码</button>
      <button class="btn" data-act="lock-off">关闭</button>
    </span>`;
  }
  return `<button class="btn" data-act="lock-edit">设置密码</button>`;
}

/* 设置浮层：照 QV 的通用设置面板——613×455、内边距 24、圆角 25（与窗口同档）。
   结构是一列：标题 → 分组（11px 组名 + 一根发丝线）→ 34px 行（左控件 + 标签 + 说明）
   → 右下角主按钮。颜色只有中性灰加一个绿（勾选与主按钮），不再混蓝。 */
function settingsOverlayHTML() {
  if (!state.settings.open) return "";
  return `
    <div class="overlay">
      <div class="set-sheet" role="dialog" aria-modal="true" aria-label="设置">
        <div class="set-title">设置</div>

        <div class="set-body">
          <div class="set-group">
            <div class="set-label">启动设置<i aria-hidden="true"></i></div>
            ${setRowHTML(
              "开机自启",
              "登录后自动启动，只驻留菜单栏",
              switchHTML(state.model.login, "开机自启"),
              "login"
            )}
          </div>

          <div class="set-group">
            <div class="set-label">安全设置<i aria-hidden="true"></i></div>
            ${setFieldHTML(
              "启动密码",
              state.lock.saved
                ? `每次启动先输 ${state.lock.saved} 位数字，忘了可用恢复码重设`
                : "打开后先输 4 或 6 位数字才能进界面",
              lockControlHTML(state.lock)
            )}
          </div>
        </div>

        <div class="set-foot">
          <button class="btn primary" data-act="set-close">完成</button>
        </div>
      </div>
    </div>`;
}

/* 版本、文件位置与许可。三张卡，只读；能点的只有「打开目录」。 */
function aboutView(model) {
  const mac = model.platform !== "windows";
  return `
    <div class="page">
      <div class="page-head">
        <h1>关于</h1>
        <p>版本、文件位置与许可。</p>
      </div>

      <section class="about-card">
        <h2>更新和校验</h2>
        <div class="about-row"><span class="about-k">当前版本</span><span class="about-v">${esc(model.version)}</span></div>
        <div class="about-row"><span class="about-k">运行平台</span><span class="about-v">${mac ? "macOS" : "Windows"} · 单进程托盘</span></div>
        <div class="about-row"><span class="about-k">自动检查</span><span class="about-v">未接入：清单要先验签名，验签依赖还没批</span></div>
        <div class="about-actions">
          <button class="about-primary" data-act="open-release">打开发布页</button>
        </div>
      </section>

      <section class="about-card">
        <h2>日志和文件</h2>
        <div class="about-row"><span class="about-k">配置文件</span><span class="about-v">${esc(model.configPath)}</span></div>
        <div class="about-row"><span class="about-k">状态目录</span><span class="about-v">${esc(model.stateDir)}</span></div>
        <div class="about-row"><span class="about-k">时间线</span><span class="about-v">timeline.jsonl · 超过 4 MiB 滚一代</span></div>
        <div class="about-row"><span class="about-k">许可</span><span class="about-v">MIT</span></div>
        <div class="about-actions">
          <button class="btn" data-act="config">打开目录</button>
        </div>
      </section>

      <section class="about-card">
        <h2>开发者</h2>
        <div class="about-row end"><span class="about-k">作者</span><span class="about-v">ENOSAWA</span></div>
        <div class="about-row end">
          <span class="about-k">源码</span>
          <button class="about-v about-link" data-act="open-repo">github.com/enosawauno/Mooring
            <svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M3.2 8.8 8.8 3.2M4.6 3.2h4.2v4.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>
          </button>
        </div>
        <div class="about-row end"><span class="about-k">许可</span><span class="about-v">MIT</span></div>
      </section>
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
  const canScan =
    state.live &&
    state.model &&
    (state.model.platform === "macos" || state.model.platform === "windows");
  const opening = add.animate ? " is-opening" : "";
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
    <div class="overlay${opening}">
      <div class="add-panel ${add.busy ? "is-busy" : ""}${opening}" role="dialog" aria-modal="true" aria-label="${editing ? "编辑连接" : "添加共享"}">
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
            <div class="add-row">
              <span>登录密码</span>
              <input class="add-input" data-add-field="pass" type="password"
                value="${esc(v.pass)}"
                placeholder="${editing ? "留空表示不改密码" : "该账户的服务器密码"}"
                autocomplete="new-password" spellcheck="false">
            </div>
            ${shareRow}
            ${row(
              "mount",
              win ? "挂载盘符" : "挂载位置",
              win ? "留空自动，如 Z、Y" : "留空自动，如 ~/mountmate/TestFiles"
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
    </div>`;

  const formFoot = `
    <div class="fb-status">${esc(fb.status || "")}</div>
    <div class="fb-foot-row">
      <div class="fb-logs">
        <div class="fb-logs-switch">
          <label class="fb-check"><input type="checkbox" id="fb-logs" ${fb.includeLogs ? "checked" : ""}> 附带诊断日志</label>
        </div>
        <div class="fb-logs-hint">仅勾选后读取诊断信息与时间线，目录已脱敏。</div>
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
          <span class="fb-title">提交反馈和需求</span>
          <button class="fb-close" data-act="fb-close" title="关闭" aria-label="关闭">
            <svg width="20" height="20" viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M5 5l10 10M15 5l-10 10" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>
          </button>
        </div>`
        }
        <div class="fb-body">${fb.result ? feedbackResultHTML(fb.result) : formBody}</div>
        <div class="fb-foot">${fb.result ? resultFoot : formFoot}</div>
      </div>
    </div>`;
}

/* 日/夜开关的滑块本体：图形自己带颜色，不跟主题走；状态只由 is-dark 一个类表达。
   云与星放在滑块内部，跟着滑块一起位移。装饰不跑循环动画——这一块会随巡检重绘，
   循环动画每次重建都会从头开始，看起来像在抖。 */
function themeTrackHTML(dark) {
  const moon = `<svg class="ts-icon ts-moon" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M13.4 9.9A5.9 5.9 0 0 1 6.1 2.6 5.9 5.9 0 1 0 13.4 9.9Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/></svg>`;
  const sun = `<svg class="ts-icon ts-sun" viewBox="0 0 16 16" fill="none" aria-hidden="true"><circle cx="8" cy="8" r="3" stroke="currentColor" stroke-width="1.3"/><path d="M8 1.4v1.5M8 13.1v1.5M1.4 8h1.5M13.1 8h1.5M3.3 3.3l1.1 1.1M11.6 11.6l1.1 1.1M12.7 3.3l-1.1 1.1M4.4 11.6l-1.1 1.1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>`;
  return `<span class="theme-switch ${dark ? "is-dark" : ""}">${moon}${sun}</span>`;
}

/* 内容区单独出一份：导航切换只替换这一块，外壳（标题栏、侧栏、缩放手柄）保持原节点。
   整窗替换会让透明窗口每点一次做一次全量重排，点击要等它排完才看得见反应。 */
function viewHTML(view, model) {
  const render = {
    shares: sharesView,
    doctor: doctorView,
    about: aboutView
  }[view];
  return (render || sharesView)(model);
}

function windowHTML(model, view) {
  const needs = needsAttention(model.targets);
  const current = view;
  const dark = document.documentElement.dataset.theme === "dark";
  /* 导航不带图标：三个入口的字自己说明去处，前面再挂一枚线描图标，
     只是把文字往右推一截。字数放得开，名字也就敢写全——四个字比两个字少猜。 */
  const nav = [
    ["shares", "共享挂载", needs || ""],
    ["doctor", "连接诊断", ""],
    ["about", "关于", ""]
  ];
  /* 两端同一套交通灯，都在左上角。窗口没有系统边框，右侧也不再画「— ×」：
     同一条标题栏上摆两套关闭键，用户得先分辨哪个是真的。 */
  const lights = `
      <div class="win-lights">
        <button class="win-dot close" data-act="win-close" title="关闭" aria-label="关闭">
          <svg width="8" height="8" viewBox="0 0 8 8" fill="none" aria-hidden="true"><path d="M1.5 1.5l5 5M6.5 1.5l-5 5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>
        </button>
        <button class="win-dot min" data-act="win-min" title="最小化" aria-label="最小化">
          <svg width="8" height="8" viewBox="0 0 8 8" fill="none" aria-hidden="true"><path d="M1 4h6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>
        </button>
        <button class="win-dot zoom is-off" disabled aria-label="窗口不可最大化"></button>
      </div>`;

  const resizeZones = state.live
    ? ["n", "s", "e", "w", "ne", "nw", "se", "sw"]
        .map((edge) => `<div class="rz rz-${edge}" data-rz="${edge}"></div>`)
        .join("")
    : "";

  return `
    <div class="win">
      ${resizeZones}
      <!-- 整条标题栏可拖：deep 才会覆盖子元素；按钮与输入仍由 Tauri 的 clickable 判定拦下。 -->
      <header class="titlebar" data-tauri-drag-region="deep">
        <div class="tb-left">${lights}</div>
        <div class="tb-right">
          <!-- 不挂 title（反馈 P · M-0026）：这枚按钮自带「添加挂载」四个字，
               原生气泡只是把同样的字再说一遍，而它贴着窗口右缘会被切掉一半。 -->
          <button class="add-pill ${state.add.open ? "on" : ""}" data-act="tb-add" aria-label="添加挂载">
            <span class="add-pill-fill" aria-hidden="true"></span>
            <span class="add-pill-icon">${ICONS["tb-plus"]}</span>
            <span class="add-pill-text">添加挂载</span>
          </button>
          <button class="tb-tool" data-act="theme-toggle" role="switch" aria-checked="${dark}"
            aria-label="深色模式" title="${dark ? "切换到亮色" : "切换到深色"}">
            ${themeTrackHTML(dark)}
          </button>
          <button class="tb-tool ${state.settings.open ? "on" : ""}" data-act="tb-settings" title="设置" aria-label="设置">
            ${ICONS["tb-gear"]}
          </button>
          <button class="tb-tool ${state.feedback.open ? "on" : ""}" data-act="tb-feedback" title="发送反馈" aria-label="发送反馈">
            ${ICONS.feedback}
          </button>
        </div>
      </header>

      <div class="win-body">
        <aside class="side">
          <nav class="side-nav">
            ${nav
              .map(
                ([k, label, badge]) => `
              <button class="nav ${current === k ? "on" : ""}" data-view="${k}">
                <span>${label}</span>${badge ? `<i class="nav-badge">${badge}</i>` : ""}
              </button>`
              )
              .join("")}
          </nav>
          <div class="side-foot">
            <div class="side-id">
              <span class="side-name">Mooring</span>
              <span class="side-beta">Beta</span>
              <span class="side-ver">${esc(model.version)}</span>
            </div>
          </div>
        </aside>
        <section class="content">${viewHTML(view, model)}</section>
      </div>
      ${addOverlayHTML()}
      ${feedbackOverlayHTML()}
      ${settingsOverlayHTML()}
    </div>`;
}
