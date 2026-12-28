# 阶段 5 手工验收清单

需要真实的平台、真实的社区模块与真实的站点的项目。自动化测试只用回环地址：装与更新的是测试自己的 `TestServer`，模块、Profile 与 `modules.json` 都写在用例的临时目录里，端到端用例让模块的一条规则改变一个发往 `127.0.0.1` 的请求的去向。所以下面这些覆盖不了：真实的社区模块（它的写法、它引用的规则集与 `[MITM]` 名单都是别人写的）、从真实站点取一个 `.sgmodule`、真实的浏览器经代理发出的请求、Windows、Linux 与 macOS 上数据目录与文件的权限与属主（Unix 上的 `0o600` 与 `0o700` 带 `#[cfg(unix)]`：这台 Windows 开发机编译不到，M1 的提交 CI 也还没有见过，所以至今没有被编译、运行过）、真实的使用者对 `rurge module` 输出的观感。由项目所有者在自己的机器上验收；每一项记下日期、系统版本与结果。**一项也没有做过。**

清单随里程碑逐节增加：现有 M1（模块，12 项）、M2（脚本引擎与运行，M2b，6 项）、M3（HTTP、规则与 DNS 脚本挂接，M3b，6 项）和 M4（全局 API，4 项）四节，共 28 项。阶段 5 的总设计是 `docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md`，M1 的设计是 `docs/superpowers/specs/2026-11-12-phase5-m1-modules-design.md`（先读它第 22 节：第 1 ～ 21 条是写计划与执行时对正文的订正），M2 的设计是 `docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`（先读第 17、20 节），M3 的设计是 `docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md`（先读第 16、17、19 节），已完成的实施计划包括 `docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md`、`docs/superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md`、`docs/superpowers/plans/2026-12-16-phase5-m2b-script-engine-plan.md` 与 `docs/superpowers/plans/2026-12-17-phase5-m3b-script-hooks-engine-plan.md`；API、脚本运行时行为与每一句诊断见 `docs/api/phase5.md`，与 Surge 的差异登记在 `docs/surge-compatibility-matrix.md` 的 1.5 节与第 3、6、7、8、10 节。**每一项都要在 Windows、Linux 与 macOS 上各做一遍。**

## 怎么用

**先做哪一节。** 现有 M1 至 M4 四节（共 28 项），按节从上往下做：M1 里 1 ～ 8 只动 Profile 的目录与数据目录里的文件，9 只看文件的权限，10 手改坏一份状态文件（做完改回来），11 要 `rurge run --watch`，12 要另起一次带 `--no-network` 的守护进程；M2 里 `M2/1` ～ `M2/6` 验证真实平台上的事件与 cron 脚本运行、日志与存储权限、`debug=true` 热重读、网络切换、死循环/OOM 隔离及优雅停机；M3 里 `M3/1` ～ `M3/6` 验证真浏览器经 MITM 跑 `http-request` / `http-response`、真机进程路径与 DNS 解析下的 `SCRIPT` 规则与 `[Host] script:`、`scripting` 实时开关与热重载换代，以及离线 CLI 提示与告警清理。M4 检查网络快照、请求、通知脚本和社区脚本。每一项做完把改过的文件与开关状态改回来；不再用到的模块或脚本删掉（1 放的那一个 `block.sgmodule` 留给 6 与 11 用）。

**引用怎么写。** 这一份里引用清单的项一律写 `节/编号`（如 `M1/3`），同一节之内可以只写编号。

**共用的前置条件。**

- `cargo build --release`，用得到的二进制（`target/release/rurge`，Windows 下是 `target\release\rurge.exe`）。下文按平台写作 `rurge.exe`（Windows）或 `./rurge`（macOS / Linux）。
- 一份测试用 Profile（下文的 `<conf>`）：

  ```ini
  [General]
  http-listen = 127.0.0.1:6152
  socks5-listen = 127.0.0.1:6153
  http-api = testkey@127.0.0.1:6171
  loglevel = debug

  [Rule]
  FINAL,DIRECT
  ```

  本地模块放在这份文件所在的目录里（文件名以 `.sgmodule` 结尾；不往子目录里找）。新放进去的模块要下一次载入才看得到，照每一项的说明重启 `rurge run` 或让它重载（11 那一条用 `--watch`）。每一项要加的规则写在 `[Rule]` 里 `FINAL,DIRECT` 的前面。
- 数据目录用一个专门的空目录，下文的命令都写 `--data-dir <数据目录>`；`modules.json` 与 `modules/` 由守护进程建在它里面。
- 上面那份 Profile 里的 `loglevel = debug` 不是 rurge 认的取值（认的是 `verbose`、`info`、`notify`、`warning` 四个，不分大小写）：`rurge check` 对它给一条 `W0012`（`` invalid value `debug` for `loglevel`, using default ``），`rurge run` 起来时也打这一条，`loglevel` 用缺省的 `notify`；`rurge run` 带着 `--log-level` 时日志的级别由命令行定，所以照清单带 `--log-level debug` 做的项不受影响。要一份没有这条告警的 Profile，把那一行删掉，或改写成 `loglevel = info`（rurge 把它映到 DEBUG 一级）。
- 守护进程：`rurge.exe run -c <conf> --data-dir <数据目录> --log-level debug`（macOS / Linux 是 `./rurge run …`）。日志行写在标准输出，`rurge run` 打的诊断（`warning[W…]: …`，不带位置）与 `error: …` 在标准错误；`rurge check` 的输出在**标准输出**：每条诊断一行，有 `hint` 的下面另起一行。下文「日志」都指这里。
- `rurge module` 的命令按两种写法之一找守护进程：带 `-c <conf> --data-dir <数据目录>`（与 `rurge status` 一样），或带 `--remote 127.0.0.1:6171 --key testkey`。下文写作 `rurge module …`。改状态的子命令成功时先打一行（例如 `` enabled: `Router` ``、`` installed `Router` ``），再一行为 `reloaded: N error(s), N warning(s)`；重载失败时标准错误是 `the change is saved, but the reload failed: N error(s); the running configuration is unchanged`，退出码 1。
- 让浏览器或 `curl` 走 rurge 的代理（不改系统设置）：`curl.exe -x http://127.0.0.1:6152 …`；Edge、Chrome 与 Chromium 带 `--user-data-dir=<一个新的空目录>` 与 `--proxy-server="http://127.0.0.1:6152"` 另起一个实例。Windows 的 `curl` 写 `curl.exe`（`curl` 是 PowerShell 的别名），`-o NUL` 在 macOS 与 Linux 上写 `-o /dev/null`。
- `rurge check` 读的目录里也有模块：`rurge check -c <conf> --data-dir <数据目录>` 会读 `modules.json` 与本地模块，`--effective` 打印叠加之后的配置。它不联网，也不创建或写数据目录。
- 每一步执行后，在对应行填写「结果」（通过 / 不通过，附简要说明）、「日期」与「系统版本」三栏；三个平台各填一次（标 W、L、M）。

---

## M1　模块

自动化里证明过的是：本地与已安装模块的读、参数的代换与叠加、`{{{名字}}}` 与 `%APPEND%` / `%INSERT%`、带错误与不适用（`#!system`、`#!requirement`）的模块不叠、诊断的次序与遮挡、`modules.json` 的读与写（含坏的文件不动）、安装与更新只经回环上的 `TestServer`、七个端点的答复与固定的错误文字、`rurge module` 九个子命令的输出与退出码，以及一条端到端（装一个模块、启用它，它的 `[Rule]` 一条规则让一个回环请求被拒）。上面这些都只在**一台 Windows 11 x86-64 开发机**上跑过，不是 CI，CI 也没有见过 M1 的提交。下面是回环与一台机器验不了的：真实的社区模块、从真实站点下载、真实浏览器经代理看规则有没有生效、三个平台上文件的权限与属主、`--watch` 在真实的编辑器写文件之后的行为。**一项也没有做过。**

### 前置条件

- 同「怎么用」：`cargo build --release`；一份 `http-listen`、`socks5-listen`、`http-api` 与 `loglevel` 的 `<conf>`；`--data-dir` 给一个专门的空目录；日志；`rurge module` 的两种写法。
- 1、2、7、8 与 11 要在 Profile 的目录里放自己写的 `.sgmodule` 文件（这几项不要用社区的模块）；3、4、5、9 与 12 要一个公开的社区模块的 URL（下文写作 `<模块 URL>`），5 的后半要改那份文件，只有它是自己托管的才做得到（不是就照 5 写的记成「没有条件」）；6 要装一个 `#!name=Block` 的模块，用一个自己托管的 `.sgmodule` 的 URL；1、6、7、8 与 11 要一个真实的站点（下文写作 `<站点>`；11 另要一个，写作 `<另一个站点>`）。
- 每一项做完，`rurge module remove <名字>` 或者删掉放进去的文件；`disable` 过的模块把状态改回去（1 放的那个 `block.sgmodule` 留到最后）。

| # | 操作 | 期望 | 怎么看 | 结果 | 日期 | 系统版本 |
| --- | --- | --- | --- | --- | --- | --- |
| M1/1 | **本地模块与启用。** 在 Profile 的目录里放 `block.sgmodule`，内容是 `#!name=Block` 与一行 `[Rule]` 的 `DOMAIN,<站点>,REJECT`；重启 `rurge run`。先 `curl.exe -x http://127.0.0.1:6152 -sS -o NUL -w "%{http_code}\n" http://<站点>/`，再 `rurge module list`；然后 `rurge module enable Block`，再做一次同样的请求；最后 `rurge module disable Block`，再做一次 | 启用之前：请求打得开（`200` 一类），`list` 里有一行 `Block (local, disabled, modified <时间>): Rule 1`（没有 `#!version` 时没有 `, version …` 那一段）。`enable` 打一行 `` enabled: `Block` `` 与 `reloaded: …`，之后同一个请求被拒（`curl` 以错误结束，记下它的原话），`GET /v1/requests/recent` 里这个请求的 `rule` 是 `DOMAIN,<站点>,REJECT`、`policy` 是 `["REJECT"]`、`status` 是 `rejected`。`disable` 之后又打得开 | `rurge module list` 的输出；`curl` 的输出与退出码；`curl.exe -s -H "X-Key: testkey" "http://127.0.0.1:6171/v1/requests/recent?limit=1000"` | | | |
| M1/2 | **参数。** 在 Profile 的目录里放 `param.sgmodule`：`#!name=Param`、`#!arguments=host`、`[MITM]` 一行 `hostname = {{{host}}}`，再写一行 `[Rule]` 的 `DOMAIN,{{{host}}},DIRECT`；重启 `rurge run`，`rurge module enable Param`，`rurge module set Param host=example.com`。然后 `rurge check -c <conf> --data-dir <数据目录> --effective`、`rurge module list`、`rurge module show Param`，并读 `GET /v1/modules` 与 `GET /v1/modules/detail?name=Param` 的答复，看日志 | 叠加之后的配置里 `[MITM]` 的那一行是 `hostname = example.com`、`[Rule]` 里是 `DOMAIN,example.com,DIRECT`（`--effective` 的输出里有它，因为代换进去的值进了配置本身）。值出现在两类地方：叠加之后的配置（`--effective` 的这两行；规则的文字也随请求记录的 `rule`、会话日志与 `GET /v1/rules` 出现，同直接写进 Profile 一样，这一项不发请求）与数据目录里的 `modules.json`（Unix 上只有属主能读）。`list`、`show`、两个端点的答复里只有参数名 `host`、没有 `example.com`，载入时的日志与诊断里也没有它（诊断里遮回 `{{{host}}}`），出现了就是不合期望。`show` 的 `text` 是代换之前的原文，里面是 `{{{host}}}` | `--effective` 的输出；`list` 与 `show` 的输出；两个端点的 JSON；日志；`modules.json` | | | |
| M1/3 | **装一个公开的社区模块。** `rurge module install <模块 URL>`，再 `rurge module list`；`rurge module enable <它列表里的名字>`，再 `rurge check -c <conf> --data-dir <数据目录> --effective`。做完 `rurge module remove <名字>` | `install` 打 `installed` 那一行与 `reloaded: …`，`list` 里这一行是 `<名字> (installed, disabled, …)`——新装的不启用；`modules/` 里多一个以 64 个十六进制字符命名的 `.sgmodule`，它的字节与下载到的一样。`enable` 之后 `--effective` 里出现它的 `[MITM]` 主机名或它的规则（按它写的是哪一种）；它写了不能改的节时 `rurge check` 打出 `W0044`（那是它自己的问题，不算不通过） | `rurge module list` 的输出；数据目录里 `modules/` 与 `modules.json`；`--effective` 的输出；`rurge check` 的诊断 | | | |
| M1/4 | **带令牌的 URL。** 用 `<模块 URL>` 加一个查询串（`?token=S3CR3T`，或链接里写用户名口令）再装一次同一个模块，记下 `install` 的标准输出与标准错误；再 `rurge module show <名字>`、`rurge module list`，并读 `GET /v1/modules` 的答复与日志。做完 `rurge module remove <名字>` | 输出里没有 `S3CR3T` 与链接里的用户名口令，最多到 `scheme://host[:port]/…`（下载失败时 `error:` 那一行里的 `origin` 也是这个样子）；`show`、`list` 与端点的答复里没有它；日志里没有它。它只在数据目录的 `modules.json` 里 | `install` 的两条流；`show` 与 `list` 的输出；端点的 JSON；日志；`modules.json`（只在 Unix 上看权限，不必打印内容） | | | |
| M1/5 | **更新。** 先 `rurge module install <模块 URL>`（3 那一条做完时删过它），再让那份文件改掉 `#!version=` 的值（自己托管的站点上改；别人的模块就把这一步记成「没有条件」），`rurge module update <名字>`，再 `rurge module list`；如果那个模块引用了规则集，读 `GET /v1/external_resources` 里那个资源那一项 | `update` 打 `` updated `<名字>` `` 与 `reloaded: …`；`list` 里是新版本；`modules/` 里那个文件的字节换了。它引用的资源在后台重新下载：`GET /v1/external_resources` 里那一项的 `fromModule` 是这个模块的名字，`updatedAt`（更新时刻）变新；只有这个模块引用的才重新下载，Profile 也引用的那一项 `fromModule` 是 `null`、不动 | `list` 的输出；`modules/` 里那个文件；`external_resources` 那一项的 `fromModule` 与 `updatedAt` | | | |
| M1/6 | **删除与同名的本地模块。** 同时有本地的 `Block`（1 那一条放的）与一个装下来的、也叫 `Block` 的模块（装一个 `#!name=Block` 的模块，用自己托管的文件即可）：`rurge module enable Block`、`rurge module remove Block`，再 `rurge module list`；然后 `rurge module disable Block` 再 `enable Block`，看 1 的那条规则是不是还生效；最后 `rurge module disable Block`（7 与 8 发的是同一个请求，`Block` 启用着会先把它拒掉） | `remove` 打 `` removed `Block` `` 与 `reloaded: …`；已安装的那一份的文件与 `modules.json` 里 `installed` 的那一项都没了；`modules` 里 `Block` 的设置**还在**（本地那个模块也叫这个名字：设置按名字存，删一个已安装的同名模块不拿掉它）：`list` 里本地那一行仍是 `enabled`，1 的规则照旧生效。删除只删已安装的模块，本地模块的文件不动 | `list` 的输出；`modules/` 与 `modules.json`；1 的那条规则还生不生效（同一个请求） | | | |
| M1/7 | **`#!system` 不适用。** 在 Profile 的目录里放 `ios.sgmodule`：`#!name=For iOS`、`#!system=ios`，一行 `[Rule]` 的 `DOMAIN,<站点>,REJECT`；重启 `rurge run`，`rurge module enable "For iOS"`，再 `rurge module list`，并做 1 的那个请求 | `enable` 成功（它不在 `available` 之外），`list` 里这一行是 `For iOS (local, enabled, …): not applied: for ios only`；那个请求照旧打得开（它的规则没生效）；日志里有一条 `W0043`：`` module `For iOS` is not applied: for ios only `` | `list` 的输出；`curl` 的结果；日志 | | | |
| M1/8 | **写了不能改的节。** 在 Profile 的目录里放 `proxy.sgmodule`：`#!name=With Proxy`、一个 `[Proxy]` 节（照手册的写法写一行）、一行 `[Rule]` 的 `DOMAIN,<站点>,REJECT`；重启 `rurge run`，`rurge module enable "With Proxy"`，再 `rurge check -c <conf> --data-dir <数据目录>`，并做 1 的那个请求 | `rurge check` 给一条 `W0044`：`` module `With Proxy` cannot change `[Proxy]`; the section is ignored ``（退出码 0，那不是错误）；`[Proxy]` 那一节的行没有进配置（`--effective` 里看不到它），`[Rule]` 那一行照叠，所以 1 的请求被拒。`list` 里这一行的结局是 `Rule 1`（被拒的节不算进去） | `rurge check` 的输出；`--effective` 的输出；`list` 的输出；`curl` 的结果 | | | |
| M1/9 | **数据目录的权限。** 装一个模块（`rurge module install <模块 URL>`）、给一个声明了参数的模块设一个参数（例如 2 的 `rurge module set Param host=example.com`；`set` 只收模块声明过的参数）之后，在 Linux 与 macOS 上 `ls -l <数据目录>/modules.json` 与 `ls -ld <数据目录>/modules`；Windows 上用 `icacls <数据目录>\modules.json` 与图形界面的「安全」页看 | Linux 与 macOS：`modules.json` 是 `-rw-------`、`modules/` 是 `drwx------`（只属主可读、可进）。Windows：与数据目录里的别的文件相同（没有另设 ACL） | `ls -l` / `ls -ld`；`icacls` | | | |
| M1/10 | **坏掉的 `modules.json`。** 先停掉守护进程，用编辑器把 `modules.json` 改坏（例如删掉一个 `}`），记下它的字节；`rurge.exe run -c <conf> --data-dir <数据目录> --log-level debug` 起来，看标准错误与 `rurge module list`；再 `rurge module enable Block`；最后把文件改回原样、重启 | 起来时一条 `W0043`：`no module is applied: the module state cannot be read: …`（读不了的那一句）；一个模块也不叠（1 的规则不生效），`list` 里每个模块的结局是 `not applied: the module state cannot be read: …`。`rurge module enable` 失败：标准错误是 `error: rurge at … answered 500: the module state cannot be read: …; fix or remove modules.json`，退出码 1；文件的字节一个也没有变，也没有多出 `.broken` 一类的文件。改回之后一切照旧 | 标准错误里的 `W0043`；`list` 的输出；`enable` 的标准错误与退出码；文件的字节 | | | |
| M1/11 | **`--watch`。** 用 `rurge.exe run -c <conf> --data-dir <数据目录> --watch --log-level debug` 起（Profile 的目录里先放着 1 的 `block.sgmodule`），`rurge module enable Block`，做一次 1 的请求；然后把 `block.sgmodule` 里那一行改成 `DOMAIN,<另一个站点>,REJECT`，再做一次；再把 `block.sgmodule` 删掉，做一次；然后往同一个目录里新放一个 `fresh.sgmodule`（`#!name=Fresh` 与 1 的那一行 `DOMAIN,<站点>,REJECT`），做一次，`rurge module enable Fresh` 之后再做一次；最后删掉 `fresh.sgmodule`、把 `block.sgmodule` 放回去（内容同 1），做一次 | 改文件之前那个请求被拒；改了文件之后重载一次（日志里有一条载入的行，`list` 里这一行还是 `Rule 1`），同一个请求又打得开（规则换了）。删掉之后重载，`list` 里没有它、请求照旧打得开。新放进去的 `Fresh` 在重载之后出现在 `list` 里、是 `disabled`（新发现的不启用），请求照旧打得开，`enable Fresh` 之后被拒——`--watch` 监视的是目录，不只是清单上的文件。`block.sgmodule` 放回去之后 `Block` 是 `enabled`、请求被拒：启用与参数按名字存在 `modules.json` 里，删掉模块的文件不动它们。每一次都等重载之后（日志里有载入的那一行）再发请求 | `list` 的输出；日志；`curl` 的结果 | | | |
| M1/12 | **不联网时安装。** 停掉守护进程，用 `rurge.exe run -c <conf> --data-dir <数据目录> --no-network` 起（`1` 的 `block.sgmodule` 在不在都可以），执行 `rurge module install <模块 URL>`，记下标准输出与标准错误、退出码；再 `rurge module list` 与 `ls <数据目录>` | 安装失败：标准错误是 `error: rurge at http://127.0.0.1:6171 answered 400: rurge was started with --no-network and downloads no module`，退出码 1，它不发任何请求（站点的访问日志里没有那一次）；`list` 与数据目录都没有变（没有 `modules.json` 时也没有多出来） | `install` 的两条流与退出码；`list` 的输出；数据目录的内容；站点的访问日志（有条件就看） | | | |

---

## M2　脚本引擎与运行（M2b）

自动化里证明过的是：五条硬要求冒烟、`QuickJs` 执行者（`$done` 与尾随死循环、OOM/栈溢出/超时/取消/未捕获异常/`NoDone`、64 个定时器与 Promise 微任务排队、`debug=true` 热重读）、全部 M2 全局对象（`$environment`、`$script`、`$argument` 脱敏、只含 `log` 的 `console` 含循环引用/getter 异常防御、`$persistentStore` 键值校验、`$cronexp` / `$event`、未实现与禁用全局为 `undefined`）、`CronDriver`、`Engine::{start_scripts, stop_scripts, fire_script_event, submit_cron}`、`GET /v1/scripting` `"runs"` 计数与回环上的守护进程端到端。上面这些都只在**一台 Windows 11 x86-64 开发机**上跑过，**CI 尚未运行过 M2b**（Linux 与 macOS 上 QuickJS-NG C 编译尚未在 CI 验证）。下面是回环与一台机器验不了的：三个平台真实文件系统权限、真实编辑器保存触发 `debug=true`、真实物理网络切换触发 `network-changed`、长时 5/6 段 `cron` 与 2 MiB 日志轮转、高并发限制下超时/OOM 隔离与停机表现。**一项也没有做过。**

### 前置条件

- 同「怎么用」：`cargo build --release`；一份带 `http-api = testkey@127.0.0.1:6171` 的 `<conf>` 与专门的空 `--data-dir <数据目录>`；用于测试的自写 `.js` 脚本放在 `<conf>` 所在目录（做完后清理恢复）。

| # | 操作 | 期望 | 怎么看 | 结果 | 日期 | 系统版本 |
| --- | --- | --- | --- | --- | --- | --- |
| M2/1 | **`engine-started`、环境全局与文件权限。** 在 `<conf>` 的 `[Script]` 加 `on-start = type=event, event-name=engine-started, script-path=start.js, argument="token=S3CR3T-m2"`，`start.js` 将 `$environment`（`system`、`surge-version`、`surge-build`、`language`、`device-model`）、`$script`（`name`、`type`、`startTime`、`sessionID`、`binaryBodyMode`）与 `$argument` 写入 `$persistentStore` 键 `"m2-start"`，`console.log("m2-started", $environment.system, $event.name)` 后调 `$done()`；启动 `rurge run`。接着检查 `scripts/store/` 与 `scripts/logs/` 权限（Linux / macOS 用 `ls -ld` / `ls -l`；Windows 用 `icacls`）与 `rurge run` 日志 / `GET /v1/scripting` | 启动后 `$persistentStore` 写入正确平台字段（`system` 为 `Windows` / `macOS` / `Linux`，`surge-version` 为 `"5.7.0"`、`surge-build` 为 `"5007000"`，`type` 为 `"event"`，`sessionID` 为 8 位小写十六进制）；`scripts/logs/on-start-*.log` 含 `[<sessionID>] m2-started ... engine-started`；Unix 上目录 `drwx------`、文件 `-rw-------`，Windows 继承数据目录 ACL；daemon 日志与 `GET /v1/scripting` 不含 `S3CR3T` 与 `argument` | `scripts/store/` 与 `scripts/logs/` 文件内容及 `ls -l` / `icacls` 输出；`GET /v1/scripting` JSON；daemon 日志 | | | |
| M2/2 | **`profile-reloaded`、`debug=true` 热重读与 `runs` 计数。** 配 `on-reload = type=event, event-name=profile-reloaded, script-path=reload.js, debug=true`，`reload.js` 初稿写 `"v1"` 到 `"m2-reload"`；启动后用编辑器将 `reload.js` 改为写 `"v2"`（不改 `<conf>`），通过 `POST /v1/profiles/reload`（或 Unix `SIGHUP`）触发重载；再临时删掉 `reload.js` 触发一次重载，最后恢复 `reload.js` 再重载 | 首次改写后重载，`"m2-reload"` 立即更新为 `"v2"`；删掉文件重载时 `GET /v1/scripting` 该项 `"runs"` 记下 `"missing": 1`（不回退旧缓存）；恢复后再次重载 `"done"` 递增且 `"v2"` 写回；同名脚本计数跨重载保留 | `$persistentStore` 对应文件；`GET /v1/scripting` 的 `"runs"` 对象 | | | |
| M2/3 | **真实网络切换触发 `network-changed`。** 配 `on-net = type=event, event-name=network-changed, script-path=net.js`，记录 `$event.name` 与触发时间到 `$persistentStore` 键 `"m2-net"` 并 `console.log`；稳定运行 30 秒以上确认无误触发，再在真机切换一次 Wi-Fi SSID 或插拔有线网卡 | 稳定期间与日常 IPv6 隐私地址轮换均不触发 `on-net`；真实切换网络后数秒内 `on-net` 运行一次，`"m2-net"` 写入 `"network-changed"`，日志出现新记录 | `scripts/logs/on-net-*.log`；`$persistentStore`；`GET /v1/scripting` `"runs"` | | | |
| M2/4 | **5/6 段 `cron` 运行、`$cronexp` 与日志 2 MiB 轮转。** 配两条 `cron`：6 段 `* * * * * *` 与 5 段 `* * * * *`，分别写 `$cronexp` 到 `$persistentStore`；另起一条每次 `console.log` 约 600 KiB 文本的 `cron`（测试单条 512 KiB 截断与多次写入后 2 MiB 轮转） | 6 段每秒、5 段每分钟按本机墙上时钟准确触发（`I0007` 仅告知，`--strict` 不失败）；600 KiB 日志在字符边界截断并带 ` [truncated]`；累计超过 2 MiB 时先改名 `.log.1` 再开新 `.log`（总占盘 <= 4 MiB） | `scripts/logs/` 下 `.log` 与 `.log.1` 大小及末字符；`GET /v1/scripting` `"runs"` | | | |
| M2/5 | **`scripting` 开关、并发/内存上限与死循环 / OOM 隔离。** 以 `--script-concurrency 2 --script-memory-limit 16m` 启动 `rurge run`；配一条死循环脚本（`timeout=1`）、一条分配 `new Uint8Array(64 * 1024 * 1024)` 的脚本和一条正常脚本（选用可在运行中重复触发的脚本类型，如 `type=event, event-name=profile-reloaded` 配合 `POST /v1/profiles/reload` / `SIGHUP` 重载，或 6 段 `* * * * * *` 的 `cron`）。先各触发跑一次，再 `POST /v1/features/scripting` 置 `false` 后再次触发、重启守护进程验证开关持久化并置回 `true` 后再触发 | 死循环脚本 1 秒后以 `timeout` 结束、OOM 脚本以 `out-of-memory` 结束，均不拖垮守护进程，正常脚本照常 `done`；`scripting` 为 `false` 时每次提交结为 `disabled` 并写进 `state.json` 跨重启保留；改回 `true` 后再次触发恢复执行 | `GET /v1/scripting` `"runs"`（`timeout`、`out-of-memory`、`disabled`、`done`）；daemon WARN/DEBUG 日志；`state.json` | | | |
| M2/6 | **优雅停机在 2 秒内打断在途死循环脚本。** 配一条 `timeout=30` 的死循环 `event` 脚本（如挂在 `profile-reloaded` 上），触发重载使工作线程卡在死循环后，立即发 `POST /v1/stop`（或在终端按 `Ctrl-C` / 发 `SIGTERM`） | 守护进程不再等到 30 秒，在约 2 秒停机预算内经 `stop_scripts` 打断在途脚本并干净退出（退出码 0），不会在 tokio 停机路径卡死 | `POST /v1/stop` 后进程退出耗时与退出码；daemon 日志 | | | |

---

## M3　HTTP、规则与 DNS 脚本挂接（M3b）

自动化里证明过的是：七种互换值 `Value` 与 32 层上限、无 `unsafe` 8192 字节分块 latin1 往返、对象形式头大小写无关 `Proxy`、`$done` 首次采集与重入/致命中断隔离、`ScriptHooks` 四类脚本输入输出解析与 `IN_SCRIPT_HTTP` 防递归死锁、无重写节 HTTPS 目标（去 `X2`）、`Resolver` 单锁在途合并与 `bypass_cache` 隔离、`W0013` 移除 `SCRIPT` 与 `W0027` 退役，以及回环上的真实 `QuickJs` 引擎与守护进程/离线命令端到端。上面这些都只在**一台 Windows 11 x86-64 开发机**上跑过，**M3b 提交尚未在 CI 验证**。下面是回环与一台机器验不了的：真浏览器信任 MITM CA 后的实际 HTTPS/HTTP2 页面行为、真实网站 gzip 应答与无正文 204 协作、真机真实进程路径下的 `SCRIPT` 规则、真实上游 DNS 下的 `[Host] script:` 缓存与 `server`/`servers` 转发。**一项也没有做过。**

### 前置条件

- 同「怎么用」：`cargo build --release`；一份带 `http-listen`、`socks5-listen`、`http-api` 的 `<conf>` 与专门的空 `--data-dir <数据目录>`；用于 `M3/1` 与 `M3/2` 的 MITM 测试需先按阶段 4 手工清单生成并让测试浏览器信任 rurge MITM CA（在独立 `--user-data-dir` 浏览器实例中验证，测完移除信任）；测试用 `.js` 脚本自写并放在 `<conf>` 所在目录，做完清理恢复。

| # | 操作 | 期望 | 怎么看 | 结果 | 日期 | 系统版本 |
| --- | --- | --- | --- | --- | --- | --- |
| M3/1 | **真浏览器经 MITM 跑 `http-request` 与 `debug=true` 备注。** 先用**不含任何重写节**的 Profile 配一条 `http-request` 脚本把明文 `http://` 目标 `url` 改写至真实 `https://` 测试站点（验证无重写节可直接走 HTTPS 且原 `Host` 保持不变）；再配 MITM 信任的测试浏览器分别访问触发改头（对象形式大小写无关改 `$request.headers["X-Test"]` 并回传 `$request.headers`）、直接答复（自定义状态/头/正文）、`abort` 与 `debug=true`（`console.log` 18 行）的四条 `http-request` 脚本 | 无重写节的 `https://` 改写成功返回内容且未报 502/`X2`；浏览器看到自定义直接答复页面、`abort` 目标连接中止且请求记录标 `failed` 并带 `aborted by http-request script` 备注、改头请求到达源站无重复混合大小写键；`debug=true` 请求在 `GET /v1/requests/recent` 的 `notes` 出现 16 行日志加 `… 2 more lines` | 浏览器开发者工具网络面板；`GET /v1/requests/recent` 的 `notes`；`GET /v1/scripting` 的 `"runs"` | | | |
| M3/2 | **真浏览器经 MITM 跑 `http-response`（`gzip`、`[Body Rewrite]`、HTTP/2 `204`、二进制与全头模式）。** 开启 `[MITM] h2 = true`，配置四个站点/路径分别测试：(a) `[Body Rewrite]` 与 `http-response`（`requires-body=true`）同时命中同一应答；(b) 上游返回 `Content-Encoding: gzip` 应答由 `http-response` 解压改写正文；(c) HTTP/2 源站返回 `204 No Content` 同时命中 `[Body Rewrite]` 与 `http-response`；(d) 带 `binary-body-mode=true`（验证 `$script.binaryBodyMode === true` 与 `Uint8Array`）和 `full-header-mode=true`（验证 `Array.isArray($response.headers)`）的脚本 | (a) `http-response` 看到 `[Body Rewrite]` 改写后的正文并叠加修改；(b) 脚本拿到解压后的明文正文，改写返回给浏览器时 `Content-Encoding` 已去掉且页面渲染正常；(c) HTTP/2 `204` 正常完成不挂死不报错；(d) 二进制与全头数组模式在真实 HTTPS 页面下往返无乱码、保留重复头次序 | 浏览器开发者工具网络面板（协议列见 `h2`、响应头与正文）；`GET /v1/requests/recent`；脚本日志 | | | |
| M3/3 | **真机 `SCRIPT` 规则读真实 `processPath`、`requires-resolve` 与一次求值缓存。** 配 `SCRIPT,proc-rule,DIRECT,requires-resolve` 与紧随其后的同名 `SCRIPT,proc-rule,REJECT`（脚本校验 `$request.processPath` 非空且匹配当前测试进程如 `curl`，同时读取 `$request.dnsResult.v4Addresses` 并用 `$persistentStore` 计运行次数）；经代理用 `curl` 与浏览器分别发起请求 | `curl` 触发时脚本收到真实平台进程路径（Windows 完整 `.exe` 路径、macOS/Linux 可执行文件路径）与非空 `$request.dnsResult`；两条同名 `SCRIPT` 在同一次请求求值中仅运行一次（`$persistentStore` 计数每次请求只加 1）；`GET /v1/requests/recent` 的 `notes` 出现 ``SCRIPT `proc-rule`: matched`` 或 `not matched` | `curl` / 浏览器请求结果；`$persistentStore` 计数文件；`GET /v1/requests/recent` 的 `notes` | | | |
| M3/4 | **真机 `[Host] script:` 缓存、清除、`server`/`servers` 与 `{}` 回退。** 在 `[Host]` 配三条 `script:`：(a) 返回 `{ address: "<测试 IP>", ttl: 120 }`；(b) 返回 `{ server: "<可达公共或内网 DNS IP>" }`（端口由宿主配 53）；(c) 返回 `{}` 回退标准解析。依次访问三个域名，检查 `GET /v1/dns`，再调 `POST /v1/dns/flush` 后再次访问 (a) | (a) 首次命中运行脚本、二次命中直接走缓存（`$persistentStore` 计数不变），`GET /v1/dns` 的 `dnsCache` 见 `server: "script:<name>"`，调 `POST /v1/dns/flush` 后该项清除并再次运行脚本；(b) 向指定 DNS 53 端口查询且结果不进缓存；(c) 回退标准解析且不落入后续 `[Host]` 条目 | `GET /v1/dns`；`POST /v1/dns/flush`；`GET /v1/scripting` `"runs"`；daemon DEBUG 日志（`[Host] script answered`） | | | |
| M3/5 | **`scripting` 开关实时切换与配置热重载换代。** 在运行中调 `POST /v1/features/scripting` 置 `{"enabled":false}`，依次发请求触及 `http-request`、`http-response`、`SCRIPT` 与 `[Host] script:`；随后置回 `true` 再测；最后修改某脚本文件并改 `<conf>` 调 `POST /v1/profiles/reload`（或 `SIGHUP`）触发热重载再发请求 | 开关为 `false` 时四类脚本均不执行（请求记录见 `disabled` / 标准回退），置回 `true` 立即恢复执行（无需重启）；热重载后新一代 `ScriptHooks` 与新脚本文本生效，同名脚本 `GET /v1/scripting` `"runs"` 计数跨重载保留 | `POST /v1/features/scripting`；`POST /v1/profiles/reload`；`GET /v1/requests/recent`；`GET /v1/scripting` | | | |
| M3/6 | **`rurge check` 与离线 `rule match` / `dns lookup` 提示。** 对同时含 `SCRIPT` 规则、`[Host] script:`、`http-request` 与 `http-response` 的 `<conf>` 依次执行 `rurge check -c <conf> --data-dir <数据目录>`、`rurge rule match -c <conf> --data-dir <数据目录> <域名> --explain` 与 `rurge dns lookup -c <conf> --data-dir <数据目录> <域名> --trace` | `rurge check` 退出码 `0` 且输出不含 `W0013`（`SCRIPT`）与 `W0027`（`script:`）；`rule match --explain` 输出含 `SCRIPT rules run only in the rurge daemon; treated as no match`；`dns lookup --trace` 的 `stderr` 含 ``[Host] `<域名>`: scripts run only in the rurge daemon; resolved without the script``、不含 `W0027` 并回退标准解析返回结果 | 三条命令的标准输出、标准错误与退出码 | | | |

---

## M4　全局 API 与通知事件（M4b）

沿用 M3 的独立配置与数据目录。测试脚本使用 `type=event,event-name=engine-started`，异步用例在最后一个回调里调用 `$done()`。只记录比对结果，隐藏网络标识与凭据。

| # | 操作 | 期望 | 怎么看 | 结果 | 日期 | 系统版本 |
| --- | --- | --- | --- | --- | --- | --- |
| M4/1 | 切换真实网络，用 `network-changed` 脚本读取 `$network`。在有 GeoIP 数据的环境里查询一个已知地址 | 地址、接口、DNS 与当前网络相符，缺失项为空。国家与 AS 信息和本地库一致 | 对照系统网络设置和脚本日志 | | | |
| M4/2 | 让 `$httpClient` 和 `fetch` 访问可控的 HTTPS 服务，分别用策略组和默认规则，检查重复头、二进制正文、重定向和 HTTP/2 尾部字段 | 选路符合配置，数组头保留同名字段，尾部字段存在时可读，正文与服务端相同 | 核对服务端记录及 `/v1/requests/recent` | | | |
| M4/3 | 单工作线程下发一条带选项的通知，让两个 `notification` 脚本接收。让其中一个再发通知，随后热重载去掉一个接收脚本并重测 | 未提供的字段省略，选项回传，再次发送抛异常，无循环。重载后仅现有接收脚本运行 | 观察脚本日志与 `/v1/scripting` 计数。阶段 6 再核对桌面显示 | | | |
| M4/4 | 用已审阅的社区脚本处理测试数据，覆盖 URL 查询参数、UTF-8 编解码、摘要和策略组切换 | 结果与样本预期相同，切换后的 `selectGroupDetails()` 与实际选择一致 | 比对脱敏后的输出及策略组状态，完成后恢复原选择 | | | |
