# Mooring

**双端网络挂载管理器。** 把 SMB 与 WebDAV 共享系在系统上，断了自动接回来。

macOS 和 Windows 都有"记住网络盘"的机制，但都不解决真正的问题：**NAS 重启之后，那个卷看着还在，实际已经读不动了**。

Finder 一直转圈，资源管理器显示红叉，而大多数"自动重连"工具都以为你连着呢——因为 `mount` 的输出里那一行还在。

Mooring 把挂载当成一件需要**持续维护**的事，而不是一次性的动作：定期探活、判定退化、必要时强制卸载再挂回来。

> **状态：早期开发中。** 挂载核心还没写。当前仓库里是质量门禁、设计规范和界面预览——先立规矩，再写实现。

## 它要解决什么

| 场景 | 现在的表现 | Mooring 的做法 |
|---|---|---|
| NAS 系统更新重启 | 卷还在，IO 永久阻塞 | 有超时的探活，判定失效后强卸重挂 |
| 笔记本合盖唤醒 | 挂载点变成空壳，重挂成了 `share-1` | 清理残留目录，按配置的挂载点重挂 |
| 换网络（家里 → 公司） | 拿旧地址死等 | 按网络环境选地址，探不通就跳过 |
| 凭据被拒 | 无限重试，把 NAS 或域账号锁掉 | 进入 `Snagged` 状态并停止重试 |
| 挂载卡死 | 你不知道为什么、掉了多久 | 结构化日志 + 掉线时间线 |

四种状态贯穿全局：`Moored`（已系泊）/ `Adrift`（掉线）/ `Hauling`（重连中）/ `Snagged`（卡死）。

## 仓库里现在有什么

```
hooks/                      质量门禁（Python 3，双端可跑）
├── mooring_gate.py         四道检查 + 剥字符串词法
├── selftest.py             反向测试 44 例
├── lib/*.tsv               规则表，与代码分离
└── selftest/               测试用例
.githooks/                  pre-commit / commit-msg / pre-push
design/panel-preview.html   托盘面板与顶部条的设计预览
theme.css                   设计 token（CSS 变量）
```

## 门禁

```bash
python3 hooks/mooring_gate.py pre-commit    # 四道一起跑（暂存区）
python3 hooks/mooring_gate.py pre-push      # 四道一起跑（全仓）
python3 hooks/selftest.py                   # 门禁自身的反向测试
```

只依赖 `git` 和 `python3`，不需要 Node、Rust 或其他运行时。

| 门禁 | 拦什么 |
|---|---|
| `comment` | 注释里的台账：转述需求来源（"用户要求…"）、内部编号、日期、竞品名 |
| `privacy` | 硬编码密钥、真实邮箱、内网地址、本机用户路径 |
| `repo` | 构建产物、`.env`、二进制、BOM、冲突标记、混合换行、尾随空白 |
| `naming` | 文件名必须是 `yyyymmdd-主体.md` |

启用钩子：`git config core.hooksPath .githooks`

**已知限制**：精简构建的 Git（不带 POSIX shell）无法执行钩子，Windows 上可能遇到。检测方法：钩子里写 `exit 1`，如果 `git commit` 仍然成功，就是这种 Git。此时改用 `python hooks/mooring_gate.py pre-commit` 手工跑。

## 路线

- [x] 质量门禁与反向测试
- [x] 设计 token 与界面预览
- [ ] `mooring-core`：状态机、探活、退避重连
- [ ] macOS 挂载层（NetFS + Keychain）
- [ ] Windows 挂载层（`WNetAddConnection2` + Credential Manager）
- [ ] 托盘界面与首启向导
- [ ] 签名、公证、安装包

## 设计取舍

几条已经定下来的，写在 `docs/` 之外的内部文档里，这里只列结论：

- **Windows 只做用户会话进程，不做服务。** Session 0 里映射的盘，用户在桌面上看不见。
- **强卸必须有判据。** 只有探活明确返回"无响应"才能强制卸载，不能因为"状态未知"就卸——卸载是危险操作，误判一次可能伤到真实数据。
- **凭据不进配置文件**，走 Keychain 与 Credential Manager。配置文件里只有引用名，因此可以进 Git、可以同步。
- **启动路径不碰凭据存储。** 启动时读 Keychain 会弹授权框，未签名或 ad-hoc 签名下每换一版都重弹。

## License

MIT
