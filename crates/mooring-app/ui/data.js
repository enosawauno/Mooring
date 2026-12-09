/*
 * 演示数据。
 *
 * 形状对齐 core 给出的快照行：状态、连续失败、认证计数、下次探测时刻、挂载标志。
 * 接入真数据时只替换这一份，视图层不必改动 —— 这也是「界面只读快照」在代码上的样子。
 */

const SNAPSHOT = {
  scannedAgo: 4,
  interval: 15,
  version: "0.1.0",
  degraded: null,

  targets: [
    {
      id: "media",
      label: "固态存储池",
      host: "nas.lan",
      share: "media",
      mount: "/Volumes/media",
      state: "moored",
      usage: 78,
      used: "12.63",
      total: "16.19",
      unit: "TB",
      latency: 3,
      fails: 0,
      probes: 192,
      next: null,
      attempt: 0,
      autoMount: true,
      intent: "mounted",
      series: [4, 3, 3, 5, 3, 4, 6, 3, 3, 2, 3, 3]
    },
    {
      id: "bulk",
      label: "机械存储池",
      host: "nas.lan",
      share: "data",
      mount: "/Volumes/data",
      state: "moored",
      usage: 76,
      used: "21.2",
      total: "27.87",
      unit: "TB",
      latency: 6,
      fails: 0,
      probes: 191,
      next: null,
      attempt: 0,
      autoMount: true,
      intent: "mounted",
      series: [7, 6, 6, 8, 6, 5, 7, 6, 6, 7, 6, 6]
    },
    {
      id: "backup",
      label: "备份文件夹",
      host: "nas.lan",
      share: "backup",
      mount: "/Volumes/backup",
      state: "hauling",
      note: "正在重新挂载 · 第 2 次尝试",
      usage: 76,
      used: "3.4",
      total: "4.0",
      unit: "TB",
      latency: null,
      fails: 1,
      probes: 188,
      next: 4,
      attempt: 2,
      autoMount: true,
      intent: "mounted",
      series: [5, 6, 5, 9, 24, 0, 0, 0, 0, 0, 0, 0]
    },
    {
      id: "desk",
      label: "WindowsShare",
      host: "192.0.2.12",
      share: "test",
      mount: "/Volumes/test",
      state: "adrift",
      reason: "主机不可达",
      usage: 20,
      used: "0.42",
      total: "2.0",
      unit: "TB",
      latency: null,
      fails: 2,
      probes: 176,
      next: 12,
      attempt: 0,
      autoMount: true,
      intent: "mounted",
      series: [6, 7, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    },
    {
      id: "archive",
      label: "归档卷",
      host: "nas.lan",
      share: "files",
      mount: "/Volumes/files",
      state: "snagged",
      note: "凭据被拒，已暂停自动重试",
      usage: 5,
      used: "9.8",
      total: "12.0",
      unit: "TB",
      latency: null,
      fails: 0,
      probes: 171,
      next: null,
      attempt: 3,
      autoMount: true,
      intent: "mounted",
      series: [8, 9, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    },
    {
      id: "legacy",
      label: "旧素材盘",
      host: "nas.lan",
      share: "share",
      mount: "/Volumes/share",
      state: "unmoored",
      note: "你已卸载",
      usage: 44,
      used: "1.1",
      total: "2.5",
      unit: "TB",
      latency: null,
      fails: 0,
      probes: 0,
      next: null,
      attempt: 0,
      autoMount: false,
      intent: "unmounted",
      series: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    }
  ],

  timeline: [
    { at: "14:58:40", target: "备份文件夹", from: "已挂载", to: "挂载中", reason: "探测无响应", dur: "6 分 12 秒" },
    { at: "14:58:40", target: "WindowsShare", from: "已挂载", to: "已断开", reason: "主机不可达", dur: "23 分 08 秒" },
    { at: "14:57:02", target: "归档卷", from: "已断开", to: "需处理", reason: "凭据被拒 3 次", dur: "3 分 51 秒" },
    { at: "14:52:31", target: "归档卷", from: "已挂载", to: "已断开", reason: "凭据被拒", dur: "1 小时 12 分" },
    { at: "14:41:09", target: "备份文件夹", from: "挂载中", to: "已挂载", reason: "探测成功", dur: "18 秒" },
    { at: "14:40:51", target: "备份文件夹", from: "已断开", to: "挂载中", reason: "探测成功", dur: "41 秒" },
    { at: "14:40:10", target: "备份文件夹", from: "已挂载", to: "已断开", reason: "探测无响应", dur: "2 小时 03 分" },
    { at: "12:37:00", target: "旧素材盘", from: "已挂载", to: "已卸载", reason: "手动卸载", dur: "4 小时 26 分" },
    { at: "09:32:18", target: "固态存储池", from: "已断开", to: "已挂载", reason: "探测成功", dur: "14 秒" },
    { at: "09:32:04", target: "固态存储池", from: "已挂载", to: "已断开", reason: "主机不可达", dur: "1 小时 08 分" },
    { at: "08:11:24", target: "机械存储池", from: "已断开", to: "已挂载", reason: "探测成功", dur: "12 秒" },
    { at: "08:11:12", target: "机械存储池", from: "已挂载", to: "已断开", reason: "主机不可达", dur: "5 小时 40 分" }
  ],

  doctor: {
    target: "WindowsShare",
    host: "192.0.2.12",
    steps: [
      { name: "名字解析", result: "ok", detail: "192.0.2.12 → 直连地址", cost: "0 ms" },
      { name: "端口 445", result: "ok", detail: "TCP 已连通，11 ms", cost: "11 ms" },
      { name: "共享列表", result: "fail", detail: "服务器可达，共享列表里没有 test", cost: "68 ms" },
      { name: "凭据", result: "skip", detail: "共享不存在时不验凭据", cost: "—" }
    ],
    verdict: {
      tone: "warn",
      text: "服务器在，但共享名对不上。端口能连只说明门开着，不说明屋里有人。"
    }
  },

  credentials: [
    { name: "nas-home", where: "钥匙串", used: "4 个共享" },
    { name: "office-nas", where: "钥匙串", used: "1 个共享" }
  ]
};
