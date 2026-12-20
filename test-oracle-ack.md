# 断言变更登记

> 这不是文档，是门禁 `oracleack` 的登记表。改测试里任何一条断言的期望值，必须在这里加一行，
> 并且**本次提交必须同时改动本文件**——旧条目不能替新改动背书。

格式：`路径 | 改前断言 | 改后断言 | 依据`

- 四段缺一不可，`改后断言` 与 `依据` 为空视为没写。
- 路径写仓库相对路径，可用反引号包裹。
- 以 `#` 或 `>` 开头的行是注释。

为什么要有这张表：代码改了测试没跟上，`testlock` 会拦；但反过来——**为了让测试变绿而把期望值改松**，
CI 照样是绿的。改断言等于改验收标准，必须留下"谁改的、改成什么、凭什么是这样"。

## 登记

`hooks/selftest.py` | 44 例，无 testlock / oracleack 用例 | 59 例，新增 testlock 8 例、oracleack 6 例 | 新增两道门禁，按其卫生要求必须自带反向用例
`hooks/selftest.py` | 59 例，无 commitmsg / push 用例 | 81 例，新增 commitmsg 9 例、push 13 例 | 新增两道门禁（提交信息格式与证据、推送范围守卫），按其卫生要求必须自带反向用例
`hooks/selftest.py` | 62 处推送用例读 git 输出用默认编码 | 显式 UTF-8 + errors=replace | Windows 中文代码页下默认编码是 cp936，会把 UTF-8 输出解成乱码，跨端跑同一份用例会失败
`hooks/selftest.py` | 81 例，「0 通过 0 失败」视为成功 | 88 例，并让 0 例直接失败 | 新增 cross 7 例；同时修掉一个假绿：筛选参数拼错时会报 0 例却退出 0
`hooks/selftest.py` | 88 例（cross 7 例） | 90 例（cross 9 例） | 远端输出曾按代码页解成乱码、本机输出被吞，加两条用例把「必须能看见执行过程」锁住
`hooks/selftest.py` | 90 例，push 13 例且不需要授权 | 98 例，push 21 例（新增授权 8 例） | 新增推送授权门禁：无令牌/不匹配/过期/理由过短均须拦下，故原有推送用例一律补授权前置
`hooks/selftest.py` | 117 例，仅 rule-index 与 startup-keychain 有用例 | 154 例，新增 hygiene 8 例、size 12 例、ui-tokens 7 例、retired 7 例、testlock 豁免精度 3 例 | 新增七道门禁，按其卫生要求必须自带反向用例；hygiene 的钩子可执行位在 Windows 无对应概念，该处断言按平台分开写，Windows 只验提醒不验失败
`hooks/selftest.py` | privacy 6 例 | privacy 8 例，新增「服务账号不当作邮箱」与「放行后仍拦真实邮箱」 | priv-email 规则补了 git@ / hg@ / svn@ 三个服务账号豁免，必须同时锁住「放过服务账号」与「仍拦个人邮箱」两条，否则下次放宽没人发现
`hooks/selftest.py` | rule-index 13 例 | rule-index 17 例，新增公开面克隆跳过与私有面缺失仍报错两组 | rule-index 新增「私有面整体未检出则跳过」的分支，必须同时锁住「跳过」与「仍然报错」两个方向，否则这道分支会把真漂移一起放过
`hooks/selftest.py` | rule-index 17 例 | rule-index 19 例，新增「章节乱序即失败」与「子节编号不算乱序」 | rule-index 新增顺序检查，必须同时锁住「乱序要报」与「子节不误报」两个方向，否则修误报时会把真乱序一起放过
`hooks/selftest.py` | 163 例 | 171 例，新增 handoff 8 例 | 交接门禁新上线，必须锁住「六节齐全通过」「缺一节报错且点名」「只有模板视为没有交接」「文件名不合规报错」四条，否则摘要式交接能混过去
`hooks/selftest.py` | 171 例集中在一个文件（900 代码行，顶穿 size 上限） | 171 例不变，用例按门禁拆到 hooks/tests/ 四个文件，共享夹具进 _support.py | 纯结构搬运，未改任何断言期望值或用例名；拆前拆后各跑一遍均为 171 通过 0 失败，故断言语义不变
`hooks/tests/test_git.py` | cross 9 例，Rust 从未纳入双端全量 | cross 15 例，新增 Rust 段六条：无 manifest 空过、缺工具链判失败、编译失败上报、失败点明步骤、PATH 回落到家目录、回落结果可比对 | cross 原先只跑 Python 门禁，Rust 编不过的树照样放行。新增分支必须同时锁住「缺工具链算失败」与「只有无 manifest 才算无此项」两个方向，否则跳过会重新伪装成全绿
`crates/mooring-core/tests/state_machine.rs` | 22 例，未区分「挂载还在就回已挂载」与「人工重试才清障」 | 23 例，新增 `recovery_leaves_a_mount_that_is_still_there_alone` | 恢复路径两条边动作不同（自动恢复不发拆卸也不发挂载，人工重试才进恢复作业），迁移表只测去向测不出这个区别；不锁的话，为了省事把两条边合并不会被发现，而合并的代价是拆掉一个在用的挂载。既有 22 例的期望值一字未改
`crates/mooring-platform-mac/tests/mounts.rs` | 13 例，导入未按平台门控 | 13 例不变，仅把 `read` 的导入挪到 `cfg(target_os = "macos")` 下 | 该用例本身只在 macOS 跑，未门控会在 Windows 构建出 unused 警告；用例、断言与期望值一字未改
`crates/mooring-platform-mac/tests/watch.rs` | 2 例，只验「没有事件源要报 Closed 而不是 Idle」 | 8 例，新增快照提取 3 例、变化时报事件 1 例、不变化时报 Idle 1 例、命令不可用报 Closed 1 例、poll 不超时 1 例 | 事件源从「永远关闭」改成接口快照差分，三向都必须锁住：变化要报（否则等于没有事件源）、不变化不报（误报会让每轮都多一次探针）、取不到要报 Closed（报 Idle 会让调用方一直等）。快照只取名字/地址/状态，误取 media 或流量计数就等于把误报写死，故单测 |
`crates/mooring-platform-mac/tests/mounts.rs` | 7 例，挂载点比较只按路径分量 | 8 例，新增「父目录是软链时仍能对上」 | `mount_present` 改为先把父目录解成真实路径再比：内核报 `/private/var/…`，配置里写 `/var/…`，按分量比必判没挂载。旧口径下所有测试仍全绿，是端到端验收才暴露，故必须补一条不依赖真实挂载的用例
`crates/mooring-platform-mac/tests/mount.rs` | 11 例，只有一条真跑 umount 的验收 | 12 例，新增端到端验收 `real_mount_roundtrip`（挂载 → 表里可见 → 卸载 → 表里消失），默认 `#[ignore]`，主机与共享名走环境变量 | 端到端只在手动执行时跑，不进门禁，因为要真实主机与钥匙串凭据；它存在的意义正是抓判定层测不出的东西（这次就抓到了软链路径比较的缺陷）
`crates/mooring-platform-mac/tests/{mounts,watch}.rs` | 15 例，导入未按平台门控 | 15 例不变，`fs` 加 `cfg(unix)`、`Platform` 与 `MacPlatform` 加 `cfg(target_os = "macos")` | 被门控的用例只在对应平台编译，导入没门控就会在另一端报未使用；用例、断言与期望值一字未改
`crates/mooring-core/tests/engine.rs` | 5 例，记账器按目标序号记录；没有重启用例 | 6 例，新增 `a_restart_does_not_resurrect_an_unmounted_share`；记账器改收 `&Goal`，三处断言改为按共享名匹配 | 落盘之后写进文件的东西必须能认出是哪个共享，序号只在一份配置里有意义，故 `Recorder` 的三个方法改收 `&Goal`；新增的端到端用例锁住「点过解缆 → 重启不复活」这条链路，它是这次改动的唯一验收标准。既有五例的断言条件与期望值未变
`crates/mooring-core/tests/engine.rs` | 6 例，假平台的挂载表与配置用同一个字符串 | 7 例，新增 `a_symlinked_mountpoint_is_still_recognised`（`#[cfg(unix)]`，表里报真实路径、配置写软链） | 调度器曾自己写了一遍 `==` 比较，绕开平台层「只解父目录」的规则：挂着的卷被判成没挂，去挂一个已经挂着的挂载点，目标直接卡住。原有用例全绿是因为假平台两边给的都是同一个字符串，故必须补一条两边写法不同的。既有六例断言未改
`crates/mooring-core/tests/state_machine.rs` | 25 例；`recovery_leaves_a_mount_that_is_still_there_alone` 与 `recovery_with_missing_mount_goes_hauling` 都从干净的 `Adrift` 起步，断言收到 `Record(Recovered)` | 25 例，两例改为从 `with_recorded_dropout(Adrift)` 起步（先喂三次失败）；新增 `a_healthy_start_is_not_a_recovery`、`one_recovery_is_written_once` | 两小时长跑里发现启动就写一条假的「已恢复」：`Adrift` 只是初态，健康目标第一次探针成功被当成恢复。同时发现同一次恢复会被写两条（进 `Hauling` 一条、验证成功一条）。判据改为「`Recovered` 只能跟在 `Dropout` 之后」，两例原断言因此失效，必须改用例而不是改判定
`crates/mooring-core/tests/scheduler.rs` | 24 例；`the_whole_recovery_walk_reaches_moored` 从 `Adrift` 直接走到已挂载并断言验证那一步收到 `Record(Recovered)` | 24 例，同一用例先喂三次失败再走恢复，断言改为「全程 `Dropout` 恰好一条、`Recovered` 恰好一条」 | 同上：没有丢过就没有恢复；另外把「只写一条」也变成断言，防止验证探针成功被当成第二次恢复
`crates/mooring-core/tests/engine.rs` | 7 例；`the_recorder_hears_about_intent_and_timeline` 断言启动后记账器收到 `Recovered` | 7 例，同一用例改为断言**没**收到 `Recovered`（该目标一次也没掉过），`Unmounted` 意图断言不变 | 同上。这条用例原本把错误行为写成了验收标准，改名与断言一起改
`crates/mooring-core/tests/engine.rs` | 7 例，没有任何用例覆盖平台事件源（引擎从未调用 `watch`） | 8 例，新增 `a_network_change_from_the_event_source_probes_right_away` 与配套的 `Watched` / `OneEvent` 假实现 | 引擎开始消费平台事件源，这是新行为，必须有用例锁住「事件到了要立刻重探」；把投递那一行去掉后该用例立刻红。既有七例的断言与期望值未变
`crates/mooring-platform-win/tests/watch.rs` | 无此文件 | 新增 1 例（`#[cfg(windows)]`）：注册成功且 `poll` 在等待上限内返回 | 注册失败时实现固定报 `Closed`，所以「不是 `Closed`」等价于「系统接受了注册」；真机改网络会打断在用连接，不适合放进测试
`crates/mooring-core/tests/state_machine.rs` | 25 例，挂载失败只有一条分支可走（`Busy` 与 `Other` 同处理） | 27 例，新增 `a_mount_timeout_fails_like_the_others_but_says_why` 与 `a_plain_mount_failure_stays_quiet` | `MountOutcome` 新增 `Timeout` 分支后，状态机对它的处理必须与其余失败一致但多留一条告警，两条用例分别锁住「超时要解释」与「其余失败不许吵」；去掉那条告警，前一条立刻红。既有二十五例的断言未变
`crates/mooring-platform-mac/tests/mount.rs` | 13 例（11 常跑 + 2 忽略）；没有覆盖挂载超时这条路 | 14 例，新增 `real_mount_that_never_answers_times_out_and_leaves_nothing`（`#[ignore]`，环境变量给不可路由地址） | `MountOutcome` 新增 `Timeout` 分支后，只有真机能证明「到点返回的就是这个分类、且不留半条挂载」。不留残骸那条断言是这次新增的重点：命令被杀在半路可能留下没人认领的挂载。既有十三例未改
`crates/mooring-platform-win/tests/watch.rs` | 1 例（注册成功 + `poll` 按上限返回） | 2 例，新增 `a_real_interface_change_reaches_the_callback`（`#[ignore]`，环境变量给网卡索引） | 注册返回 0 只说明系统收下回调地址，收下之后永不调用也完全正常。只有真关一次网卡才能证明通知会到。既有用例未改
`crates/mooring-core/tests/scheduler.rs` | 26 例；快照里没有「最近一次探针结论」与耗时，只能看到状态 | 28 例，新增 `the_snapshot_carries_the_last_probe_result_and_its_cost` 与 `a_hung_probe_lands_in_the_snapshot_as_the_reason` | `Entry` 新增 `last` 与 `last_ms` 两个字段，界面要靠它们说出「主机不可达 / 无响应」与延迟；既有二十六例的断言与期望值未变，这条登记只为「测试文件本提交有改动」留痕
`hooks/tests/test_static.py` | repo 门禁 8 例；全仓扫描不区分源码与产物目录 | 10 例，新增 `产物目录整目录跳过` 与 `强行暂存的产物仍被拦` | 安装包改落根目录 `release/`，全仓巡检必须跳过它（一个 dmg 就会把 repo 判红）；这两例成对存在——只做跳过的部分，强行暂存就漏了。既有 8 例的断言与期望值未改
`hooks/tests/test_git.py` | cross/push/testlock/oracleack/commitmsg 四组用例；没有镜像门禁的任何用例 | 新增 `run_mirror` 一组 8 例：没配目标跳过、从未同步、记录后一致、改文件被拦、新增文件被拦、两处点名 | 新增 `gate mirror`（本机与 PC 的拷贝必须一致），来源是 `scripts/pc_mirror.py` 的清单与 `~/.mooring/mirror-state.json`；既有四组的断言与期望值未改
`crates/mooring-cli/tests/config.rs` | 23 例；配置顶层只有 `targets` 一个键 | 26 例，新增 `a_missing_notify_key_means_on`、`notify_can_be_turned_off_explicitly`、`notify_must_be_a_boolean` | 配置新增顶层 `notify`：缺省为真（老文件里没有这一项，不该因为少一个键就把提醒静音），写成字符串要报错而不是当真值。既有二十三例的断言与期望值未改，新增用例全部是新写的
`crates/mooring-platform-mac/tests/mount.rs` | 11 例；`mount()` 只有两个参数，没有「凭据」这个概念 | 15 例，新增 `the_helper_handoff_survives_awkward_passwords`、`a_truncated_handoff_is_rejected`，并把两处调用改成三参数（第三参数传 `None`） | 挂载新增可选凭据：给了凭据走辅助进程（NetFS，密码只走标准输入），没给仍走系统条目。既有 11 例的断言与期望值未改，两处调用只是补了一个 `None`
`crates/mooring-platform-mac/tests/probe.rs` | 平台是单元结构体，`MacPlatform.probe(...)` | 改成 `MacPlatform::new().probe(...)` | 平台结构体多了一个可选的凭据来源字段，单元结构体变成有字段的 struct。断言未改
`crates/mooring-platform-mac/tests/watch.rs` | `let platform = MacPlatform;`（单元结构体，无字段） | `let platform = MacPlatform::new();` | 平台结构体新增一个可选的凭据来源字段，不再是单元结构体；用例的断言与期望值一处未改，只是换了构造方式
`crates/mooring-platform-win/tests/connect.rs` | `let platform = WindowsPlatform;`（单元结构体，无字段） | `let platform = WindowsPlatform::new();` | 同上，两端平台结构体一起加了凭据来源字段；用例的断言与期望值一处未改
`crates/mooring-cli/tests/config.rs` | `interval_only_accepts_two_values`：10 秒报错、字符串 30 报错 | `interval_accepts_positive_integer_seconds`：10 秒解析为 `Custom(10)`，字符串 30、0、1.5 仍报错 | `Interval` 从只允许 15/30 扩到自定义正整数秒，旧断言把「10 秒要拒绝」写死了；新的验收标准是「正整数秒可用，非数字/0/小数仍拒绝」，用例名与断言同时改
`crates/mooring-core/tests/state_machine.rs` | 27 例；`Moored` 下 `U_UNMOUNT` 只断言 `PersistIntent(Unmounted)` | 28 例，新增 `unmounting_while_mounted_actually_unmounts`，同时断言 `ClearObstruction` | 手动卸载只写意图会让界面显示已卸载、盘符还在；用测试锁住「卸载必须真的拆」，既有 27 例断言未改
`crates/mooring-platform-win/tests/connect.rs` | `classify_connect(1219) == MountOutcome::AuthRejected` | `classify_connect(1219) == MountOutcome::CredentialConflict` | 1219 是客户端在本地拒绝「同一服务器上的第二套凭据」，密码根本没送到服务器；判成认证被拒会走 60/120/180 慢速重试并把人引去改一个正确的密码。处置改为停手等用户断开旧连接
`crates/mooring-core/tests/platform_contract.rs` | 容量用例里写了真实卷名与对应来源串 | 改为占位 `/Volumes/example` 与 `//nas/example` | 隐私门禁不接受真实卷名；这两处只作查找用的路径键，断言与期望值一字未改
`crates/mooring-cli/tests/run.rs` | `a_target_with_auto_mount_off_starts_unmoored`：`auto_mount=false` 播种为 `Unmounted` | `a_target_with_auto_mount_off_keeps_its_intent_and_gets_a_manual_policy`：意图仍为 `Mounted`，`Policy.auto_mount == false` | `auto_mount` 从「首次意图播种」改成「挂载闸门」：写进意图会把目标变成用户解缆，连巡检一起停掉，界面无法回答在不在线（ADR-038）
`crates/mooring-core/tests/scheduler.rs` | `a_second_recheck_within_ten_seconds_is_merged`：首轮重检发生在探针在途时，第二次调用的探期应保持不变 | 先等探针回来、第一次重检真的排到探期，再断言十秒内合并；另加在途探针、在途动作、空排不占窗三例 | 审计发现 `recheck_all` 把在途探针的到点时刻提前，调度器随即把「未回来」记成失败；修复后「用掉窗口」改为以真的排到目标为准（ADR-038）
`crates/mooring-core/tests/store.rs` | 原有 13 例，断言未变 | 新增 2 例：挂载清单的字段与 `table_ok=false`；既有断言一处未改 | 新增对外只读挂载清单（ADR-039），只加用例，不改任何期望值
`crates/mooring-cli/tests/run.rs` | 原有 6 例，断言未变 | 新增 `an_old_unmoored_manual_target_is_migrated_once` 1 例；既有断言一处未改 | 旧 `auto_mount=false` 播种成解缆的目标需要一次性迁移（ADR-038 第 6 条），只加用例不改期望值
`crates/mooring-core/tests/scheduler.rs` | 原有 33 例，断言未变 | 新增 `the_snapshot_remembers_how_the_last_mount_went` 1 例；既有断言一处未改 | 快照新增 `last_mount`，用来区分「待手动挂载」与「上次挂载失败」（ADR-038 第 7 条），只加用例
`crates/mooring-core/tests/state_machine.rs` | 原有 33 例，无「已连接」断言 | 新增 `a_first_successful_mount_is_recorded_as_connected` 1 例；既有断言未改 | 首次挂载成功此前不写时间线，健康共享的事件区永远是空的；补 Connected 事件让「连接成功」可见
`crates/mooring-cli/tests/config.rs` | 原有 26 例，断言未变 | 新增 3 例：同主机两账号拒绝、同账号通过、停用目标不拦；既有断言一处未改 | 配置层新增「同一台服务器只允许一个用户名」校验（ADR-041），只加用例
`crates/mooring-app/src/host/doctor_tests.rs` | 并发断言包在 `if ran_concurrently` 里：诊断若提前返回，整条用例空过 | 去掉条件，诊断在 150 毫秒内返回即失败，并追加「诊断本身必须成功」 | 弱绿与通过长得一样。文档保留地址的连接一旦立刻失败，这条用例就再也验不到锁，宁可当场报出来
`crates/mooring-app/src/host_util_tests.rs` | 4 例：跨共享配对、未恢复不进平均、缺文件、共享日志顺序 | 5 例，新增 `a_recovery_without_a_dropout_is_not_counted` | 恢复次数改为只算接上一次断开的，否则页面会写出「0 次断开、1 次恢复」；既有四例断言未改
`crates/mooring-core/tests/engine.rs` | `Fixed` 测试替身与 `impl Platform` 不分平台编译，另一端无人使用 | 两者加 `cfg(unix)`，与唯一的使用用例同生同灭 | 只移动门控，断言与期望值一字未改；Windows 上该替身本来就是死代码
`crates/mooring-app/src/save_file.rs` | `escape_applescript` 与其断言在另一端照样编译 | 函数、导入与那条断言加 `cfg(target_os = "macos")` | 只有访达那条问路分支调用它，另一端走 PowerShell；断言内容与期望值一字未改
`hooks/tests/test_static.py` | 没有这三道门禁的任何用例 | 新增 surface 9 例、deps 6 例、danger 6 例 | 三道此前只有文档承诺、没有实现；每条都给出「违规输入必须失败」的反向用例：私有面入暂存区、对外文档带内网痕迹、核心依赖平台层、无 SAFETY 的递归删除，以及各自的放行边界
`hooks/tests/test_static.py` | 没有 release 门禁的任何用例 | 新增 11 例：无目录跳过、无包跳过、有包无清单、清单与包一致、sha256 不符、清单点名但文件缺失、清单写本机路径 | 这道门禁的判据全是「包与清单是否对得上」，没有一例是在真机上能顺手遇到的；写错 sha 或漏收录都只有严格比对才看得出来
`hooks/tests/test_static.py` | release 用例只覆盖包与清单，不涉及签名 | 新增 5 例：清单无签名、签名与公钥匹配、清单被改后验签失败、rel-unsigned 与 rel-sig-bad 各自命中 | 签名是发布链的开关；「没签」与「签错」必须由门禁分别报出，不能靠人肉核对
`hooks/tests/test_static.py` | 验签只走环境变量指定的公钥 | 新增 1 例：公钥放在仓库 hooks/lib 时同样通过 | 公钥改为入库，两台机器都靠它验签；这条用例锁住「不再依赖本机家目录」这一行为
`hooks/tests/test_static.py` | 签名相关用例无条件调用 openssl | 无 openssl 时打印跳过，并提前返回 | 另一端的门禁要能跑完整自测；缺工具必须显式跳过，不能抛栈也不能假装绿
`crates/mooring-core/tests/state_machine.rs` | a_plain_mount_failure_stays_quiet：断言普通挂载失败不发 warn | a_plain_mount_failure_records_the_reason：断言 Warn 原文等于平台给的原因 | 旧断言记录的是「失败不解释」这个行为，而问题正是界面看不到原因；新断言锁住原因必须原样进时间线
`crates/mooring-platform-win/tests/connect.rs` | 四个异常码各断言等于 MountOutcome::Other | 逐码断言 Other(reason) 且 reason 含错误码 | Other 现在带原因，断言必须同时锁住「分类没变」和「原因带码」
`crates/mooring-platform-mac/tests/mount.rs` | 权限不足/未知失败断言等于 MountOutcome::Other | 断言 Other(reason) 且含 stderr 原文或非空 | 同上：分类不变，原因不能是空话
`crates/mooring-platform-win/tests/connect.rs` | `translates_connection_failures_without_calling_everything_auth` 里没有 86 | 新增一条断言：`classify_connect(86) == MountOutcome::AuthRejected`，既有断言一处未改 | 实测对 macOS 共享用错密码，WNetAddConnection2 返回 86 而不是 1326；判成普通失败会让目标对着一个错密码无限重试，且界面只说「错误码 86」
`crates/mooring-core/tests/scheduler.rs` | 没有「开机头几轮」的用例 | 新增 `the_first_three_probes_run_five_seconds_apart` 与 `an_auth_rejection_keeps_its_own_delay_during_warmup` 两例；既有 34 例断言未改 | 开机短间隔是新的排程规则：三轮之后必须回到配置的档位，认证失败不能跟着 5 秒连试；两条都用「下一探间隔」做判据
`crates/mooring-core/tests/state_machine.rs` | `from_hauling` 表里没有「挂在别处」这一格 | 新增一条期望 `Hauling + Mount(Elsewhere) → Snagged`，并新增 `elsewhere_names_the_foreign_mountpoint` | 挂在别处不是失败：退避重试没有第二种结果，必须停下等人；告警里要写出那个路径，界面才说得清「该去哪退出它」。既有 34 条期望未改。
`crates/mooring-core/tests/platform_contract.rs` | 没有「挂载表条目指向哪个远程共享」的用例 | 新增 `a_mount_entry_names_its_remote_share` 与 `elsewhere_only_matches_the_same_share` | 两端的 `source` 写法不同（`//host:445/编码名` 与 `\\host\share`），认不出来就只能逐字比对，中文与空格名比不过；且「同服务器上的别的共享」不能算冲突。
`crates/mooring-core/tests/engine.rs` | 没有「挂载是否错峰」与「代理僵死是否自愈」的用例 | 新增 `mounts_start_staggered`（相邻两次挂载间隔 ≥1 秒）与 `a_wedged_agent_is_revived_once`（连续两次超时只重启一次） | 开机同时挂多个共享会把系统挂载代理堵死，之后每次都超时；错峰是从源头避开，自愈是堵死之后的出路，两者都必须被锁住。既有 14 条用例未改。
`crates/mooring-platform-mac/tests/mount.rs` | 没有「无密码时会不会退回钥匙串」的用例 | 新增 `without_a_stored_password_it_says_so`：无凭据必须返回 `NoCredential` | 凭据只许一处来源；退回系统钥匙串等于第二套密码，用哪套取决于用户以前在访达里连过没，且失败原因被掩盖。既有 13 条用例未改。
`hooks/tests/test_scan.py` | 无 dev 用例 | 新增 19 例 dev 门禁用例（记录缺失 / 记录过期 / 坏记录 / pid 不在 / 多余实例 / 辅助进程放行 / 读不到进程表 / 缺规则表） | 新增 `gate dev`，按门禁卫生要求必须自带反向用例；既有用例的断言与用例名一字未改
`hooks/selftest.py` | RUNNERS 里没有 dev | 增 `dev` 一项 | 新门禁不在自测入口注册就永远跑不到，那 19 例等于不存在
`server/feedback/test_server.py` | 37 例，限流以 `allow()` 在解析请求体前一次计数，`retry_after()` 固定返回窗口全长 | 42 例：限流三例改用 `reserve` / `release`，新增「被拒提交不占额度」「`Retry-After` 只算剩余窗口」「撤未知票据无害」四例；其余 33 例期望值与其例行断言一字未改 | 行为本身改了：额度改为包落盘后才占，`Retry-After` 改为真实剩余秒数。旧断言锁的是旧语义（失败也扣额度、让用户等满一小时），不改就是拿旧标准验收新行为；新增用例同时锁住「失败退还」与「只剩多久就说多久」两个方向，否则退回旧实现不会有任何一条测试变红
`crates/mooring-platform-win/tests/shares.rs` | 没有「已有会话时拒绝访问怎么报」的用例 | 新增 `denial_over_an_existing_session_reads_as_a_conflict`：原本有会话 + 5 判冲突，没有会话 + 5 仍是权限不足，认证失败不因旧会话改判 | 已有连接用另一套身份时客户端不会再开第二条，回来的是 5；报成「没有列举权限」会把人引去查共享权限。既有 10 条用例的断言一字未改
`crates/mooring-platform-win/tests/sessions.rs` | 没有「占用账号到底读不读得出来」的用例 | 新增 ignored 实机用例 `the_occupying_account_is_readable`：本机有连接时 `users()` 必须非空 | 1219 的复用分支全靠这一步读出占用账号；读不出来就永远停在冲突卡片，而旧实现用 PATH 找 powershell，GUI 进程不保证有
`crates/mooring-platform-win/tests/sessions.rs` | 没有「本机身份」与「自动断开」的判定用例 | 新增 `a_session_under_the_machine_name_is_the_local_account`、`a_server_account_is_not_a_local_identity` 与 ignored 实机 `disconnecting_reports_the_cleared_connections` | 1219 的自动断开只允许对本机账号会话生效；服务器上的另一个账号必须留给用户决定。实机断言只覆盖「报告了被断开的连接」——`Get-SmbConnection` 是机器级视图，跨登录会话删除会报 2250，同一会话内已用 `net use` 复核
`crates/mooring-platform-win/tests/shares.rs` | 没有「取消本会话连接并复核」的用例 | 新增 ignored 实机 `cancelling_clears_this_sessions_connections`：取消后 `connection_remotes` 必须为空 | 自动断开原来经 `net use` 子进程，删不掉时仍回报成功，导致重挂再撞 1219；改为进程内 `WNetCancelConnection2W` 并复核，报告成功但连接还在是最坏结果
`crates/mooring-platform-win/tests/sessions.rs` | 用例覆盖 `parse` / `quote`（PowerShell 文本解析） | 改为 `split_remote` 的 UNC 拆分用例；实机用例保留 | 会话清单与身份改由 `NetUseEnum` level 2 直接给出，不再有 PowerShell 文本可解析；拆分逻辑是唯一还需要锁住的纯函数
`crates/mooring-platform-win/tests/shares.rs` | `cancelling_clears_this_sessions_connections` 只覆盖无盘符连接 | 断言不变，实机前置改为同时造一条带盘符（`T:`）与一条无盘符连接 | 取消改按盘符优先：实测按远端路径取消失败而连接原样留着；带盘符的连接是现场的真实形态
`crates/mooring-cli/tests/config.rs` | `an_empty_target_list_is_rejected`：`parse({"targets":[]})` 必须报「空」 | 改名为 `an_empty_target_list_is_allowed_for_editing`：空表解析成 0 个目标，`notify` 保持原值；「空表不能跑巡检」下移到 `mooring run` 入口 | 删掉最后一条共享后配置文件就是空表，`parse` 若继续拒绝，界面既加不回新一条、下次启动还会带降级；空表对「正在编辑的配置」是合法状态，只对「巡检进程」才是错。CLI 仍拒绝：空表与全停用在 `run` 入口各给一条错误
`crates/mooring-cli/tests/run.rs` | `a_config_with_everything_disabled_is_a_clear_error`：`plan` 必须报「没有启用」 | 改为 `a_config_with_everything_disabled_prepares_an_empty_plan`：`plan` 返回空目标、空策略，入口再拦「没有启用的目标」 | 全停用与空表一样是界面要能承载的状态（列出停用项、就地启用）；在准备阶段拒绝会让宿主降级，界面既列不出来也加不回去。CLI 的拒绝挪到 `main.rs`，用户可见结论不变
`crates/mooring-core/tests/scheduler.rs` | 36 例，没有删除相关用例 | 40 例，新增 `retiring_a_target_drops_only_that_row`、`a_retired_target_is_never_probed_again`、`a_probe_that_lands_after_retirement_is_dropped`、`a_mount_that_lands_after_retirement_is_torn_down` | 删除改成按槽位打墓碑而不是重建引擎；不锁的话「编号被压缩导致串号」「墓碑目标又被巡检」「迟到的挂载留下一个没人管的卷」三种回退都不会被发现
`crates/mooring-platform-win/tests/capacity.rs` | 3 例：缓存读回与失效、系统盘真读 | 5 例，新增 `a_cold_drive_is_claimed_for_one_attempt_only` 与手动 `a_listing_carries_capacity_for_drives_that_were_already_mounted` | 补读额度是每盘每进程一次：重复读表不能反复去问一台可能是僵尸的服务器，故必须锁住「只发一次」；读表带容量那条只能真机验，默认 `#[ignore]`，靠环境变量与桌面会话手跑。既有三例的断言与期望值一字未改
`crates/mooring-app/src/commands_tests.rs` | 5 例，只验 pick_mountpoint 的占用判定 | 6 例，新增 `the_automatic_root_sits_under_the_home_directory` | 默认挂载根从 ~/mountmate 换成 ~/MooringMount，这个名字同时写进界面提示与失败文案；不锁住的话改一处漏一处，用户照着提示填就落到旧目录。既有五例的断言与期望值一字未改
`crates/mooring-cli/tests/config.rs` | 32 例，没有同步配置解析用例 | 42 例，新增 10 例同步配置解析用例（全量往返、缺省、后端默认端口、未知键、无 source、空勾选、非法端口、非法组合、重复 id、无 sync 段默认）；既有断言一字未改 | S1 同步任务配置模型新增 sync 段与严格校验，新字段与拒绝路径必须被测试锁住；只加用例，不改任何期望值
`crates/mooring-cli/tests/config.rs` | 42 例，同步限速键为 `bandwidth_limit_kib` | 42 例，字段名与断言改为 `bandwidth_limit_mb`（MB/s）；用例数不变 | 全局限速单位定为 MB/s，配置键随单位改名；只改键名，无新增或减少用例
`crates/mooring-cli/tests/config.rs` | 42 例，勾选树项只有 path/included | 42 例不变，补 tree 的 `dir` 字段解析断言（缺省 true、显式 false 保留）；另新增 `tests/sync.rs` 9 例 | S2 过滤规则翻译要区分勾中的是文件还是目录，TreeEntry 增 `dir`；config 既有断言只补新字段检查，未改任何期望值
`crates/mooring-app/src/sync/sync_tests.rs` | 15 例 | 25 例，新增 10 例：RC 请求形状与 Basic auth、状态/统计/bwlimit 解析与 401、可达性表 TTL 与三次告警、重试退避状态机、预演与并发闸门、历史/日志 50 次 30 天保留、文件滚动与进度往返、时间线追加与滚动、限速边界与唤醒强制重发、job 等待/结果分类/日志判定；既有 15 例未改 | S4 RC 客户端与执行层新增，必须锁住请求形状、退避与落盘滚动；只加用例，不改既有断言
`crates/mooring-app/src/sync/sync_tests.rs` | 25 例 | 34 例，新增 9 例：probe_tcp 端口检测、并发落盘、SystemProbe/etime、run_task 端到端、重试后成功、认证 snagged、不可达跳过、chunked 响应、stats URL 编码；既有断言按真 rclone 实测修正（rcd 子命令、createEmptySrcDirs 顶层、JobStatus 去掉 exitCode 改报文分类、真实 JSON 失败日志样本、engine-log 留存） | 审计发现协议与实现偏差，必须把实测形状写回测试；新增用例锁住修好的执行循环与并发出错路径
`crates/mooring-cli/tests/config.rs` | 42 例，勾选树可省略 dir、自定义规则不校验 | 44 例：勾选树必须显式 dir（既有用例补字段），新增缺 dir 拒绝与危险/畸形规则拒绝 2 例；既有断言未改 | 审计修复：dir 不再静默猜默认值、Q10 自定义规则校验落地；只补字段与新用例
`scripts/test_fetch_rclone.py` | 9 例，版本断言硬编码 1.76.1、指纹用例 mkdtemp 不清理 | 9 例不变：版本断言改 semver 且要求 archive 含版本，指纹用例改用 TemporaryDirectory | 版本升级不再改测试，临时目录不泄漏
`crates/mooring-core/tests/platform_contract.rs` | 9 例，无目录监听契约用例 | 10 例，新增 `a_platform_without_directory_watching_reports_an_error`；既有断言未改 | S5 新增 `Platform::watch_directory` 默认实现，必须锁住「没实现的平台显式报错、不返回永远关闭的源」；只加用例
`crates/mooring-app/src/sync/tests/sync.rs` | 34 例，run_task 不传持久排除表（传空数组） | 35 例，新增 `run_task_applies_persisted_case_exclusions_to_the_filter_rules`，验证预检落盘的排除路径进入过滤规则第 3 层且在树勾中之前；既有 34 例未改 | S6 预检持久排除表要参与每次同步，必须锁住接线；只加用例，不改既有断言
`crates/mooring-app/src/sync/tests/sync.rs` | 35 例，断言 remote_env 注入 `RCLONE_CONFIG_MOORING_*`、`dstFs = "mooring:p"`，CopyRequest/run_task 调用不带凭据 | 35 例不变：remote_env 用例改为 `connection_strings_carry_per_task_credentials_without_a_named_remote`；CopyRequest 断言 `dstFs` 为 `:smb,host=...,encoding="...":p` 连接串；5 处 TaskRunRequest 加 `auth` 字段、copy_request 传 state_dir/auth | 固定命名 remote 在共享引擎里会被多任务覆盖，改为每任务连接字符串；断言随模型更新，用例数不变
`crates/mooring-app/src/sync/tests/sftp_keys.rs` | 7 例，断言写一次性 `rclone-remote.conf` 的 `host_keys = <路径>` 与 `--config` 参数 | 7 例不变：该用例改为 `connection_strings_embed_obscured_credentials_and_inline_host_keys`，断言三种后端连接串、`host_keys="ssh-ed25519 ..."` 内联条目、无 `known_hosts` 路径、无 `--config`；其余 6 例未改 | rclone `host_keys` 实测要内联公钥而非路径，配置文件路径方案会报 invalid base64；断言随注入方式更新
`crates/mooring-app/src/sync/tests/precheck.rs` | 8 例，e2e 假 rclone 校验 `--config` 配置文件含 `host_keys = ` | 8 例不变：e2e 假 rclone 改为校验目标参数是 `:sftp,...host_keys="ssh-ed25519 AAAAC3..."` 连接串、无 `--config`、无已知文件路径与 HOST_KEYS 环境变量；失败用例补写 host_keys 后再走连接串 | 预检目标端改用每任务连接字符串，host_keys 改内联注入；断言随模型更新
`crates/mooring-platform-mac/tests/watch_directory.rs` | 9 例，无事件在途时 Drop 的用例 | 10 例，新增 `dropping_while_events_are_in_flight_does_not_crash`；既有 9 例未改 | FSEvents 回调在派发队列上的 Drop 竞态会踩已释放发送端（cross 实测 SIGSEGV）；Drop 先 dispatch_sync_f 排空再释放，新增用例锁住该路径
`crates/mooring-app/src/sync/tests/service.rs` | 6 例，`draft()` 构造不含 username/password | 6 例不变：`draft()` 补 `username`/`password` 两个空默认字段，断言未改；另新增 `crates/mooring-app/src/host/sync_bridge_tests.rs` 3 例锁定凭据落库与校验 | 同步任务表单新增手动用户名密码且凭据只进凭据库不进配置；既有用例只因结构体新字段补齐编译默认值，不改变任何期望
`crates/mooring-app/src/host/sync_bridge_tests.rs` | 3 例，无同步任务重排用例 | 4 例，新增 `sync_reorder_changes_task_sequence_and_rejects_mismatch`；既有 3 例未改 | 同步卡片拖拽排序需要落盘，新增 sync_reorder 命令与配置重排校验；只加用例
`crates/mooring-app/src/sync/tests/sync.rs` | 35 例，回收用例断言 htpasswd 被删除 | 36 例：新增 `guard_keeps_fresh_htpasswd_when_reclaiming_a_stale_record`；回收用例的 `ht.exists()` 断言改为保留 htpasswd；既有其余断言未改 | 修复 reclaim 启动时误删本次 htpasswd 导致 RC 401，并锁住旧记录存在时新 htpasswd 不被回收删除
`crates/mooring-app/src/sync/tests/remote_browse.rs` | 新增文件，无既有断言 | 4 例：`remote_paths_follow_each_backend_grammar`、`lsf_output_is_trimmed_and_deduplicated`、`browse_remote_builds_protocol_paths_with_form_or_stored_credentials`（假 rclone e2e）、`browse_remote_requires_credentials` | 新增远端目录浏览：按协议归一/拼接路径、凭据经 obscure 后只进连接串、SFTP 未确认指纹拒绝；新测试锁住这三条判据
`crates/mooring-app/src/sync/tests/remote_browse.rs` | 4 例，`browse_remote_requires_credentials` 只断言错误含「用户名」 | 4 例不变：该用例补充断言错误不含「rclone」，锁住「先校验凭据再定位 rclone」；其余 3 例未改 | 修复 cross 隔离副本无 rclone 缓存时缺凭据用例先报找不到 rclone 的失败；断言加强以锁顺序
`crates/mooring-app/src/sync/tests/remote_browse.rs` | 4 例，无 rclone 错误清洗与 SMB 绝对路径回根用例 | 6 例：新增 `rclone_errors_are_cleaned_to_one_readable_reason`（SMB CRITICAL / WebDAV 401 / 未知 stderr）与 `an_smb_absolute_path_starts_from_the_share_root_with_a_notice`（假 rclone 验证从共享根列出并带提示）；既有 4 例补 `notice == None` 断言 | 修复弹窗显示原始 stderr 含连接串与密码、旧 SMB 绝对路径直接报 Network Name Not Found；只加用例与补 notice 断言
`crates/mooring-app/src/sync/tests/webdav_cert.rs` | 新增文件，无既有断言 | 4 例：`confirmed_cert_is_saved_privately_and_passed_to_rclone`、`fingerprint_matches_openssl_sha256`、`scan_reads_the_server_certificate`（本地 openssl s_server）、`webdav_browse_passes_confirmed_certificate_to_rclone`（假 rclone e2e） | 新增 WebDAV 自签证书确认与固定信任：按 host:port 存证书、只给对应 WebDAV 任务加 --ca-cert、不跳过校验；测试锁住这些判据
`crates/mooring-cli/tests/config.rs` | `each_backend_has_its_own_default_port` 期望 webdav 443、sftp 22 | 期望 webdav 5006、sftp 21 | 协议默认端口路由表改为 WebDAV 5006（5006 不可达时回退 443）、SFTP 21；断言随新路由表更新
`crates/mooring-app/src/sync/tests/webdav_cert.rs` | 4 例，无 SAN 覆盖校验 | 7 例，新增 SAN 文本匹配、证书覆盖当前主机、确认拒绝不覆盖证书 3 例 | 证书不覆盖当前主机时 rclone 仍会拒绝连接，必须用 SAN 校验阻止保存并给界面提示；只加用例
`crates/mooring-app/src/sync/tests/routing.rs` | 新增文件，无既有断言 | 2 例：`webdav_default_falls_back_to_443_when_5006_is_unreachable`、`other_protocols_and_custom_ports_are_not_rewritten` | 新增按协议端口路由：WebDAV 默认 5006 不可达且 443 可达时回退 443，自定义端口与其他协议不改写；纯逻辑测试锁住回退边界
`crates/mooring-app/src/sync/tests/webdav_cert.rs` | 按 host:port 存 PEM、断言 `--ca-cert`；不覆盖 SAN 的证书被拒 | 改为全局信任指纹集合、连接串带 `override.no_check_certificate=true`、无 SAN 证书按指纹接受；新增换 IP 命中与证书变更拒绝 2 例 | 实测 rclone 的 `--ca-cert` 仍按 URL host 校验 SAN，无 SAN 自签证书连不上；改为连接前抓证书比对指纹承担校验，rclone 侧跳过它那套校验，信任不再绑 host:port
`crates/mooring-app/src/sync/tests/sync.rs` | WebDAV 连接串断言只到 `vendor=other,user=` | 断言含 `override.no_check_certificate=true` | 同上，WebDAV 连接串必须让 rclone 跳过 SAN 校验
`crates/mooring-app/src/sync/tests/sftp_keys.rs` | WebDAV 连接串精确值到 `encoding="Slash,Dot":docs` | 精确值末尾加 `,override.no_check_certificate=true` | rclone 的 --ca-cert 仍按 URL host 校验 SAN，无 SAN 自签证书连不上；WebDAV 连接串改为跳过 rclone 校验、由连接前指纹比对承担信任判定
`crates/mooring-app/src/sync/tests/remote_browse.rs` | WebDAV 浏览段用假 host `nas.lan`，只断言连接串 | 改用本地 TLS 服务并信任其指纹，新增 override 断言，Vault 凭据断言保留 | 新模型下 WebDAV 连接前必须校验指纹，假 host 无法过校验；凭据来源断言不变
`crates/mooring-app/src/sync/tests/trigger.rs` | `realtime_events_during_a_run_are_skipped_not_queued`：在跑期间到点的脏事件直接清掉，结束后不补跑 | 改为 `realtime_events_during_a_run_trigger_one_follow_up_after_it_finishes`：在跑期间保留脏标记，结束后按最后一条变更防抖合并补跑一轮，不并发、不重复 | 修实时同步在上一轮运行期间丢弃变更：首次全量上传耗时数分钟，期间改的文件既不在本轮扫描结果里也不会补跑；实时语义改为在跑期间合并、结束后补跑一次
`crates/mooring-app/src/sync/tests/remote_browse.rs` | `rclone_errors_are_cleaned_to_one_readable_reason` 断言英文原始报错、`connectivity_check_connects_at_the_root_and_propagates_failures` 断言含 `i/o timeout` | 改为断言中文可读原因（共享不存在、认证失败、端口拒绝连接、超时）且不含 `dial tcp`/`error listing` 内部报错，证书错误仍保留 `x509` | 错误文案改为面向用户的自然语言，不再把 rclone 内部英文与底层报错直接暴露到界面
