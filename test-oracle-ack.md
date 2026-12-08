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
