# 阶段 5「脚本与模块」设计文档

| 项       | 内容 |
| -------- | ---- |
| 日期     | 2026-11-12 |
| 状态     | 草案。已决事项（第 16 节 P5-D1 ～ D26）是在项目所有者"自己决定、继续做"的常设授权下定的，所有者可以改 |
| 对应需求 | [需求文档](../../requirements.md) 第 7 节「阶段 5」：FR-CFG-13；FR-SCR-01 ～ 07、09、10；FR-MOD-01；FR-RULE-01（`SCRIPT`）；FR-DNS-05（`script:`）；另有 FR-SCR-04、FR-MOD-02 阶段栏写 5 的部分与 FR-CFG-08 的版本标识（第 1.2 节） |
| 兼容基线 | [Surge 兼容性清单](../../surge-compatibility-matrix.md) 第 1.2、1.3、1.5、3.1 ～ 3.3、6.3、7.1、7.5、8、10.4 节（阶段格含 5 的 67 行）；手册文本取自 2026-11-12：脚本九页与 2026-10-14 的基线逐字节相同，模块页与 HTTP API 页 11-03 之后改过（新内容标着 iOS 6.0.0+ / Mac 6.11.0+，手册别处已写到 Mac 6.12.0） |
| 前置     | 阶段 1 ～ 4 的里程碑都已合并，四个阶段各有验收文档，手工验收都没有做；CI 最近一次三平台全绿是 `41c35d4` 上的运行 40824893108；编译了阶段 4 全部代码的两次运行（41942769682、42591636752）都没有全绿，后一次在 Linux 上失败的那一条修在 `4d10dd4`，`4d10dd4` 与其后的提交 CI 没有见过 |
| 调研     | [`docs/reports/2026-11-12-manual-recheck.md`](../../reports/2026-11-12-manual-recheck.md)（手册与发行说明重对：11-03 之后改的 22 页与新的 2 页、官方频道帖子 1823 ～ 1849、清单里阶段格含 5 的 67 行）；[`docs/reports/2026-11-12-phase5-js-engine-survey.md`](../../reports/2026-11-12-phase5-js-engine-survey.md)（JavaScript 引擎：rquickjs、Boa、V8、Nova，与社区脚本要的运行环境） |

本文档是阶段 5 的总设计：定目标与范围、读手册得到的事实与需求文档的出入、技术选型、crate 边界、跨里程碑共用的做法、里程碑拆分、测试策略与验收。每个里程碑开工前再各写一份细化设计与实施计划（同阶段 2 ～ 4）；类型与函数的名字、API 的 JSON 形状、文件的名字与格式、常数的取值、诊断码的编号在那里定稿，不在本文档展开。

两份调研都是只读的：读手册与官方频道的公开网页、crates.io 的公开数据、GitHub 上公开的文件，没有观察过 Surge 的行为，没有下载、编译或运行任何一个 JavaScript 引擎。代码的事实读的是 `4281254`。社区脚本只取事实（GPL 的代码只读，不抄）。

## 1. 目标与范围

### 1.1 阶段目标

"社区脚本与模块原样运行"（需求文档第 7 节）。落到使用上：Profile 目录里的 `.sgmodule` 与经 URL 安装的模块能启用、带参数，叠加之后的 Profile 就是生效的配置，`rurge check --effective` 能把它打印出来；`[Script]` 的七种脚本按手册的条件运行——`http-request` / `http-response` 改经 HTTP 引擎的请求与应答，`SCRIPT` 规则与 `[Host]` 的 `script:` 在规则与 DNS 的路径上给出结果，`event` 脚本在四种事件上、`cron` 脚本按表达式的时间运行；社区脚本里探测运行环境的写法（第 9.1 节）把 rurge 认成 Surge；每次运行有时限、死循环能被打断、内存有上限、并发有上限并排队；`scripting` 开关运行中切换、重启之后保留。

### 1.2 范围内（引用需求文档编号）

| 领域 | 需求 |
| ---- | ---- |
| 模块 | FR-CFG-13（六个元数据指令、`{{{参数}}}`、`%APPEND%` / `%INSERT%`、可覆盖节与限制、平台限制、本地与 URL 安装、启用 / 禁用 / 更新、参数值持久化）、FR-MOD-01（叠加引擎、有效配置的导出）、FR-MOD-02 的阶段 5 一半（经 API 与命令行列出、安装、启用 / 禁用、更新、设参数；阶段栏写 5 / 6，Dashboard 一侧在阶段 6） |
| 脚本的声明与运行 | FR-SCR-01（内嵌引擎、每次运行独立的上下文、能打断同步代码、并发上限与排队、内存上限、`engine` 接受而不区分）、FR-SCR-02（15 个参数、旧形式、远程脚本的下载与更新）、FR-SCR-06（脚本日志）、FR-SCR-09（`scripting` 开关） |
| 七种类型 | FR-SCR-03、FR-SCR-07；FR-RULE-01 的 `SCRIPT` 与它的 `requires-resolve`；FR-DNS-05 的 `script:` |
| 全局 API | FR-SCR-04 阶段栏写 5 的部分（`$environment` `$script` `$network` `$argument` `$trigger` `$done` `$httpClient` `$persistentStore` `$utils` `$surge` `console.log` `setTimeout` / `clearTimeout`）；FR-SCR-10 与它要的 `$notification.post`（第 2.2 节）；FR-SCR-05 的 WebAPI 子集（P1） |
| 版本标识 | FR-CFG-08：`$environment["surge-version"]` 随脚本有；`CORE_VERSION` 的新编码在阶段 5 完成时（第 9.1 节，Q5） |
| 遗留 | 前几个阶段登记到阶段 5 的事项（第 1.5 节） |

### 1.3 范围外

| 项 | 去向 |
| -- | ---- |
| `POST /v1/scripting/evaluate`（mock 执行任意脚本）、`POST /v1/scripting/cron/evaluate`（按名运行 cron 脚本）、手动触发事件脚本（`$event.name = "manually"`）、`$trigger` 的各个取值 | 阶段 6（FR-SCR-08）。阶段 5 没有手动触发，`$trigger` 总是没有设（第 9.2 节）；清单 L896 的阶段格随之改（第 2.2 节） |
| `$httpAPI`、`$input`、`[Panel]` 与动态面板（FR-MOD-03） | 阶段 6。`[Panel]` 的行照样随模块叠加（第 5.5 节），照旧是"解析了但不生效"的节 |
| 通知在桌面上弹出、Logbook | 阶段 6（FR-OBS）。阶段 5 的 `$notification.post` 进 rurge 自己的通知（第 9.9 节），`$surge.logbook` 写一行日志（第 9.8 节） |
| Web Dashboard 的模块页与脚本页、脚本编辑器、`profile diff` | 阶段 6（清单 L850：`profile diff` 显示叠加之后的有效配置）；阶段 5 给 `rurge check --effective`（第 5.10 节） |
| 守护进程没有运行时用命令行管理模块 | 阶段 6（命令行全集）。阶段 5 的 `rurge module` 经运行中的守护进程（第 5.9 节） |
| Surge 自带的内部模块 | 不做（清单 L111 已登记 🟡） |
| WebView 引擎才有的东西（完整的 WebAPI、`Intl`） | 只做 FR-SCR-05 的子集（P1，第 9.10 节）；引擎不提供 `Intl`（第 15 节风险 C） |
| iOS 专有的：`wake-system`、`$intent`、`$network["cellular-data"]`、`$surge.setCellularModeEnabled` 的效果 | 接受、没有效果（清单已登记） |
| 11-12 的手册里与阶段 5 无关的新内容（VLESS、`server-certificates`、抓包会话写到磁盘、`block-quic = adaptive` 的新判法等） | 重对报告第 5 节，归各阶段与项目所有者（Q6） |

### 1.4 里程碑拆分

五个里程碑。顺序依据两点：**模块只是文本的叠加**，不要新包、不碰运行时，又是验收第 2、3 条的全部，先做；**脚本先有运行时、再挂到热路径上**——`cron` 与 `event` 脚本不经过请求的流水线，先用它们把运行、调度、时限与上限做实，再挂到 HTTP 引擎、规则与 DNS 上。

| 里程碑 | 内容 | 需求 | 可验收的产出 |
| ------ | ---- | ---- | ------------ |
| **M1 模块** | 模块的来源与名字、启用状态与参数值的存放（第 5.2、5.3 节）；`#!` 指令、平台与条件、参数的代换（第 5.4 节）；叠加（第 5.5 节）与每行的来处（第 5.6 节）；`Reach`（第 5.7 节）；安装、更新、删除（第 5.8 节）；`GET/POST /v1/modules`、`GET /v1/modules/detail`、rurge 专有的管理端点与 `rurge module` 命令（第 5.9 节）；`rurge check --effective`（第 5.10 节）；外部资源的 `fromModule`；`[IP Rewrite]` 与 `[MITM]` 在模块里的叠加（第 1.5 节）。不加新包 | FR-CFG-13、FR-MOD-01、FR-MOD-02 的阶段 5 一半 | 模块样本叠加之后的有效配置与快照一致（验收第 2 条）；参数、`%APPEND%`、`%INSERT%` 的用例（验收第 3 条）；手册的两个示例模块 |
| **M2 脚本的运行时与调度** | 新 crate `rurge-script` 与 rquickjs（第 3、4 节）；`[Script]` 类型化与脚本的来源（第 6 节）；一次运行（第 7 节）：独立的上下文、工作线程、排队、时限与打断、内存上限、结局、日志；`$environment` `$script` `$argument` `$trigger` `$done` `console.log` `setTimeout` / `clearTimeout` `$persistentStore`（第 9 节）；`cron`、`event` 的 `engine-started` / `profile-reloaded` / `network-changed`、`generic` 只认下来（第 8.5 ～ 8.7 节）；`scripting` 开关与 `GET /v1/scripting`（第 10 节） | FR-SCR-01、02、06、07 的事件与 cron、09，FR-SCR-04 的一部分 | 死循环的脚本在时限到时被打断；排队计入时限；并发上限；cron 的表达式；三种事件各触发一次 |
| **M3 HTTP、规则与 DNS 的挂接** | `http-request` / `http-response`（第 8.1、8.2 节：流水线里的位置、`pattern`、`requires-body`、`max-size`、`binary-body-mode`、`full-header-mode`、记录的备注）；`SCRIPT` 规则与 `requires-resolve`（第 8.3 节）；`[Host]` 的 `script:`（第 8.4 节）；引用不存在的脚本名让 Profile 校验失败（清单 L255、L534） | FR-SCR-03、07 的规则与 DNS，FR-RULE-01 的 `SCRIPT`，FR-DNS-05 的 `script:` | 经 HTTP 引擎的请求与应答被脚本改写、直接答复、中止；`SCRIPT` 规则的命中与缓存；`[Host]` 脚本的四种结果 |
| **M4 其余的全局 API** | `$httpClient`（第 9.5 节）、`$network`（第 9.6 节）、`$utils`（第 9.7 节）、`$surge`（第 9.8 节）、`$notification.post` 与 rurge 自己的通知、`notification` 事件与 FR-SCR-10（第 9.9 节）；WebAPI 子集（第 9.10 节，P1） | FR-SCR-04 的其余、05、07 的 `notification`、10 | 回环上的服务器经 `$httpClient` 的七个方法与选项；`notification` 事件脚本里调 `$notification.post` 抛异常 |
| **M5 收尾与验收** | 脚本样本集（验收第 1 条）；基准；`CORE_VERSION`（Q5）；阶段 5 的需求逐句对照代码（照阶段 1、3、4 的做法）、验收文档、手工清单、兼容性清单（重对报告第 6 节的十六处与 L896）、README；读 CI | — | 第 14 节 |

M2 体量最大，细化设计时多半拆成两份计划：M2a（`[Script]`、来源、一次运行、排队与上限、M2 的全局）→ M2b（`cron`、事件、开关与 API、日志）。M3 也可能把 HTTP 一侧与规则、DNS 两侧拆开。WebAPI 子集是 P1，M4 拖长时可以单独成一份计划。

**M2 起要等项目所有者**：rquickjs 的三个包不在锁文件里，要从 crates.io 下载，而本项目的会话不下载、不安装东西——阶段 4 / M2 因为同一个理由把 `p12-keystore` 留在 0.2.1（阶段 4 / M2 设计第 20 节第 1 条）。所以 M2 的第一个任务等所有者回答 Q1（同意引入这三个包，并允许下载或自己把它们取到本机）之后才开工；M3、M4 在 M2 之后。M1 不加新包，不等。Q1 没有回答之前，M2 里不要引擎的部分可以先做：`[Script]` 的解析与类型化、名字与引用的检查、脚本的来源与资源管理器的 `script`、`Reach`、cron 表达式与时间表、`$persistentStore` 的存放、`scripting` 开关与 `GET /v1/scripting`；M3 的挂接（三个 trait、注入、一次求值里的缓存、`requires-resolve`、HTTP 引擎里的钩子与缓冲）也可以先接一个测试替身的脚本宿主、用替身测，引擎有了再接上并补端到端的用例。冒烟（第 13 节第 1 条）失败——编不过，或五条硬要求有一条做不到——就停下交给所有者，不自己换引擎。

### 1.5 前几个阶段登记到本阶段的事项

| 来源 | 事项 | 去向 |
| ---- | ---- | ---- |
| 阶段 1 / M2 设计（`[Host]` `script:` 一行，⛔ 阶段 5）与 M2b 计划；清单 L534 | `[Host]` 的 `script:`：构建时 `W0027` 并跳过这一条；手册说引用不存在的脚本名让 Profile 校验失败 | M3（第 8.4 节） |
| 清单 L255、L270、L284；阶段 1 验收文档 FR-RULE-02 的 `requires-resolve`（需求文字有问题） | `SCRIPT` 规则永不匹配（`crates/rurge-rules/src/matcher.rs` 的 `Matcher::Unsupported("SCRIPT")`）；`requires-resolve` 存进 `RuleParams.requires_resolve`、没有东西读它；结果在同一次求值里缓存；引用不存在的脚本名让 Profile 校验失败 | M3（第 8.3 节） |
| 阶段 1 / M5b 计划延后第 11 行；阶段 1 验收文档 FR-CFG-16 的「…触发 `profile-reloaded` 事件脚本」 | `profile-reloaded` 事件脚本（Logbook 归阶段 6） | M2（第 8.5 节） |
| 阶段 3 / M1 计划延后第 14 行；阶段 3 验收文档 FR-IN-09 的「（…`network-changed` 脚本…）」 | `network-changed` 事件脚本 | M2（第 8.5 节） |
| 阶段 3 / M2 设计与 `docs/status.md` 的阶段 3 / M2 一节；阶段 3 验收文档 FR-IN-07 的「…与 `$request.processPath` 使用」 | `$request.processPath` 读会话的进程槽（`SessionHandle::process()`），不另起查找 | M3（第 8.3 节） |
| 阶段 3 / M5 计划延后第 12 行（P9） | `[IP Rewrite]` 在模块里的叠加 | M1（第 5.5 节） |
| 阶段 4 / M2a 计划「全局约束」的"不做" | 模块里 `[MITM]` 的 `%APPEND%` / `%INSERT%` | M1（第 5.5 节） |
| 阶段 4 / M4 设计与 M4b 计划；阶段 4 验收文档 FR-HTTP-10 的「…备注（…脚本…）」（不属于阶段 4） | 请求记录里脚本的备注 | M3（第 8.1、8.2 节） |
| 阶段 4 验收文档 FR-HTTP-07 的「先于脚本」、FR-HTTP-09 的「…→ 脚本」与「每请求 / 响应最多一个脚本」（需求文字有问题） | 脚本在流水线里的位置、每个请求与应答至多一个脚本 | M3（第 8.1、8.2 节）；阶段 5 的验收文档对照这几句 |
| 阶段 1 / M5 设计（外部资源的 `type`）、`docs/api/phase1.md` 第 124、130 行；阶段 1 验收文档 FR-CFG-14 的「…脚本」（需求文字有问题） | 资源管理器多一种 `script`；`fromModule` 有值 | M2（`script`）、M1（`fromModule`） |
| 阶段 4 / M3b 计划「执行期修正记录」第 92 行 | `crates/rurge-config/src/reach.rs` 的四个拒绝里还没有脚本 | M2：`script-path` 是本机路径时先问 `Reach`（第 6.3 节） |
| 阶段 1 总设计（模块叠加在阶段 5，文本层的 `Origin::Module` 预留） | `Origin::Module` 的 `reach()` 暂答 `Nowhere`（"nothing loads modules yet"） | M1（第 5.7 节） |
| 阶段 1 / M4a 起的 `scripting` 开关（`GET` 读作关、`POST` 答 501）；`state.json` 第 2 版里的 `scripting` 字段 | 开关生效 | M2（第 10.1 节） |
| 阶段 3 总设计第 1.3 节（`$network` 要的网络快照） | `$network`；交给引擎的 `NetworkFacts` 只带主网卡、默认网关与 Wi-Fi，平台层的快照另有系统的 DNS 服务器与主网卡的 IPv4 地址，IPv6 的完整地址与 IPv6 一侧的主网卡两边都没有 | M4（第 9.6 节） |
| FR-CFG-08；阶段 1 验收文档 FR-CFG-08 的两句（不属于阶段 1）；阶段 4 总设计第 17 节末段 | `$environment["surge-version"]`；`CORE_VERSION` 的新编码 | M2（`surge-version`）、M5（`CORE_VERSION`，Q5） |
| 阶段 1 验收文档 FR-CFG-18 的「`[Script]` 旧声明形式」（不属于阶段 1） | 旧形式的解析 | M2（第 6.1 节） |
| 归项目所有者、与本阶段相交的 | M8c 计划延后第 51 行（脱敏视图换成只显示已知无害内容的视图）；`unsafe` 只在 `rurge-platform`（`CLAUDE.md`「架构」） | 不代定，第 11 节与第 16 节 Q2 |

## 2. 重读手册的结果，与需求文档的出入

### 2.1 重读的结论

阶段 5 开始时把手册与发行说明重对了一遍（报告 [`2026-11-12-manual-recheck.md`](../../reports/2026-11-12-manual-recheck.md)）：手册目录 89 页，65 页与 11-03 逐字节相同、22 页改了、多了两页；**阶段 5 读的脚本九页**（`scripting/` 下八页与 `rules/script.html`）与 10-14 的基线逐字节相同；与阶段 5 有关的改动在模块页（五处）与 HTTP API 页（`GET /v1/modules` 的 `modules`、`GET /v1/modules/detail`）。清单里阶段格含 5 的 67 行逐行对过：**与手册不符的是 1.5 节的三行**（L113 可覆盖节、L115 `[MITM]` 限制、L116 `[Rule]` 限制，都是模块页 11-03 之后改的），另有十六处手册写得比清单细（报告第 6 节），本设计照手册写、M5 补进清单。官方频道帖子 1823 ～ 1849 里与阶段 5 有关的四条在报告第 3 节。重对同前几次一样**没有观察过 Surge 的实际行为**。

### 2.2 照手册而与需求文档、清单字面不同的

| 需求文档 / 清单 | 手册 | 本设计 |
| --------------- | ---- | ------ |
| 清单 L116"策略只能是 `DIRECT` `REJECT` `REJECT-TINYGIF`" | 11-12 的 `profile/module.html`：模块里的规则可以用内置策略与 Profile 里定义的任何策略、策略组；模块不能定义新策略；写了 Profile 里没有的策略，报未知策略 | 照手册（第 5.5 节）；M1 改清单 L116 |
| 清单 L115"只能改 `hostname` 与 `skip-server-cert-verify`" | 11-12：`hostname`、`client-source-address`、`skip-server-cert-verify`、`tcp-connection`、`h2` 五个 | 照手册，但 `tcp-connection` 不是 `[MITM]` 的键：`http/mitm.html` 的键表没有它，清单 7.2 节 L589 与 `CLAUDE.md`「事实来源」把它记成"`[MITM]` 没有这个键"——模块给它与 Profile 给它一样是未知的键（`W0001`）；手册两页前后不一致这件事登记在清单（M1） |
| 清单 L113 的可覆盖节 | 11-12：多了 `[Ponte]`、`[DHCP]`（照 `[General]` 的办法改）、`[Tailscale *]`（整节替换）；行式节多了 Body Rewrite、Map Local、SSID Setting、Panel；`[WireGuard *]` 从"逐键覆盖或追加"改成整节替换 | 照手册（第 5.5 节）；M1 改清单 L113，`[Ponte]`、`[DHCP]`、`[Tailscale *]`、`[Panel]` 在 rurge 里照旧是"解析了但不生效"的节，模块给的行照样叠、照样不生效 |
| 清单 L896 的阶段格写 5（`GET /v1/scripting`、`POST /v1/scripting/evaluate`、`POST /v1/scripting/cron/evaluate`） | — | 照需求文档 FR-SCR-08：`GET /v1/scripting` 在阶段 5，两个 `evaluate` 在阶段 6；M5 改清单 L896 |
| FR-SCR-04 写"`$notification` 6"，FR-SCR-10（阶段 5）要"`notification` 事件脚本内调用 `$notification.post` 抛异常" | `scripting/event.html`：Surge 每发一条通知都触发 `notification` 事件 | `$notification.post` 阶段 5 就有：进 rurge 自己的通知，写日志、触发 `notification` 事件，事件脚本里调它抛异常；在桌面上弹出在阶段 6（第 9.9 节）。需求文档 FR-SCR-04 的括号随本文档订正 |
| 需求文档 3.2 节 `rurge-script` 依赖 `rurge-http`、`rurge-policy` | — | `rurge-script` 只依赖 `rurge-config` 与第三方包；引擎依赖它、实现它的宿主 trait；HTTP、规则、DNS 经各自的 trait 由引擎接到脚本上（第 4 节，同阶段 4 的 `rurge-http`）。需求文档随本文档订正 |
| 清单 8.3 节 `http-request` 一行的备注"手册：脚本在规则匹配之前运行，阶段 5 设计流水线的顺序时照它" | `scripting/http-request.html`："before Surge performs rule matching"；`getting-started/how-surge-works.html`："After a policy is selected, HTTP requests and responses can be rewritten, mapped to local data, or processed by scripts." | 手册两页不一致。阶段 4 照后一页定了每个请求先求规则、选策略再重写（P4-D5）；请求脚本照同一个次序排在 Body Rewrite 之后、取上游连接之前，脚本改了 `url` 照 URL Rewrite 的 `header` 的办法换目标、不重求规则（第 8.1 节）。清单那一行改成 🟡 并写明（M3） |
| FR-MOD-01"叠加结果可导出为有效配置用于 `profile diff`" | — | 导出在阶段 5（`rurge check --effective`，第 5.10 节），`profile diff` 命令在阶段 6（清单 L850） |

### 2.3 手册没有写、由本设计定的

重对报告第 7 节列的几处（多个模块叠加的次序、模块里同一节出现两次）与写设计时遇到的，在本设计里的归宿（"M*n*"表示细化设计里定稿并登记清单的里程碑）：

| # | 问题 | 做法 |
| - | ---- | ---- |
| 1 | 多个模块的叠加次序 | 按模块名字的次序（Unicode 码位），一个接一个叠到前面叠好的结果上；所以 `key = value` 后叠的盖过先叠的，行式节里后叠的行排在最前（第 5.5 节，M1） |
| 2 | 模块里同一节出现两次 | 照 Profile 的读法只用第一段（`Profile::section` 取第一个），后面的给一条告警（M1） |
| 3 | 模块的名字从哪里来、两个模块同名 | `#!name=` 的值，没有就用文件名去掉 `.sgmodule`；同名时本地的先于已安装的、同类按路径的次序，后面的不载入、给告警，API 里带 `load-error`（第 5.2 节，M1） |
| 4 | 模块的行引起错误 | 那个模块整个不叠加，它的错误改作这个模块的告警，API 里带 `load-error`；Profile 自己的错误照旧让载入失败（第 5.5 节，M1） |
| 5 | 模块里写了不能改的节或键 | 不叠、给告警：`[Proxy]`、`[Proxy Group]`（手册明说）、`[Keystore]`、`[Port Forwarding]`、`[Testing]`、`[Replica]` 与不认识的节；`[MITM]` 里四个可改的键之外的（含 CA 的三个键）（第 5.5 节，M1） |
| 6 | 模块里的 `#!include`、`#!MANAGED-CONFIG` | 不起作用、给告警（M1） |
| 7 | 没有声明的 `{{{x}}}`、参数值里的换行 | 没有声明的原样留着、给告警；参数值不许有换行（设参数的端点拒绝），代换只做一遍（第 5.4 节，M1） |
| 8 | `%APPEND%` / `%INSERT%` 用在 Profile 里没有的键上 | 结果就是模块给的值；接在原值前后时以 `, ` 连接，不管这个键是不是列表——读不出的值照常由这个键自己的诊断报（M1） |
| 9 | 本地模块放在哪里、新发现的模块启不启用 | `-c` 给的那个文件所在目录里的 `*.sgmodule`，不进子目录；新发现的与新装的都缺省不启用（第 5.2、5.3 节，M1） |
| 10 | 已安装模块的更新 | 只在使用者要时更新（`tools/cli.html`：Surge 也不查远端有没有变）；更新时立刻重新下载它引用的脚本与规则集（帖子 1837 / 1838）（第 5.8 节，M1） |
| 11 | 下载到的文本里的 `script-path` | 只收绝对的 HTTP(S) URL；本机路径（相对或绝对）照 `Reach` 拒绝（第 6.3 节，M2） |
| 12 | 脚本文件的编码与大小 | UTF-8，去掉开头的 BOM；不是 UTF-8 或超过上限（M2 定）的当作缺失（M2） |
| 13 | 远程脚本还没下载到时触发了 | 当作缺失：这次运行没有效果；启动不等下载（第 6.3 节，M2） |
| 14 | 没有调 `$done`、也再没有东西能让它调 | 立刻结束、给告警，不空等到时限（结果与手册的"超时之后以告警结束"一样，只是早结束；登记）（第 7.5 节，M2） |
| 15 | 内存上限与栈 | 每次运行缺省 256 MiB，命令行可改；栈的上限低于工作线程的栈，深递归成为脚本里的异常、不让进程崩溃（第 7.4 节，M2） |
| 16 | cron 的时区、夏令时、上一次还没跑完 | 本机的时区；不存在的本地时间跳过、出现两次的只跑第一次；到时上一次还没结束就跳过这一次；错过的不补跑（第 3.5、8.6 节，M2） |
| 17 | 同一个事件上有几个脚本 | 各跑一次，按 `[Script]` 的次序排队（第 8.5 节，M2） |
| 18 | `engine-started` 何时算"启动完" | 第一份配置生效、监听器都起来之后，每个进程一次（第 8.5 节，M2） |
| 19 | `http-request` 的 `$request.headers` 里同名的头（没有 `full-header-mode` 时） | M3 定（手册只说 `full-header-mode` 保留重复的字段） |
| 20 | `max-size = -1` 时的硬上限 | 请求与应答都是 32 MB（手册只给了请求一侧的 32 MB）（第 8.1、8.2 节，M3） |
| 21 | 应答正文的编码 rurge 解不了（`br`、`zstd`，M3c 之前） | 跳过 `requires-body` 的应答脚本、记一条备注，同 Body Rewrite（M3） |
| 22 | 脚本直接答复的 `response` 过不过应答一侧的重写与脚本 | 不过：同 Map Local 的短路，它是"代替上游"（阶段 4 第 2.3 节 3.1）（M3） |
| 23 | `$httpClient` 不给 `policy` 时走哪里 | 照规则选（Q4）（第 9.5 节，M4） |
| 24 | `auto-cookie` 的 Cookie 存在哪里、跟几次重定向 | 每个脚本名一份、只在内存里，重启清掉；重定向的次数上限在 M4 定（M4） |
| 25 | `$surge.setEnhancedModeEnabled` 能不能由下载到的脚本调 | 不能：写在下载到的文本里的脚本调它返回 `false` 并告警（第 9.8 节，Q3）（M4） |
| 26 | `policy-descriptor` 能不能写 `external` | 不能：它会起程序，任何脚本都不收（第 9.5 节，M4） |
| 27 | `rurge rule match` 遇到 `SCRIPT` 规则 | 离线的命令不跑脚本：当作不匹配，`--explain` 说明原因（M3） |

## 3. 技术选型

### 3.1 JavaScript 引擎（P5-D1）

**rquickjs 0.14.0**（MIT），QuickJS-NG 的 Rust 绑定，只开缺省特性（调研报告第 3 节）。理由：候选里只有它同时满足五条硬要求——ES2020 及以上；能打断正在跑的同步代码（`Runtime::set_interrupt_handler`，回调返回真就抛一个脚本接不住的异常）；能给一次运行设内存上限（`Runtime::set_memory_limit`）；`rust_version`（1.87）不高于 CI 钉的 1.89；构建时不下载预编译的二进制。否决的：V8（`v8` 缺省从 GitHub 下载预编译的静态库，二进制大，供应链大）、Boa（没有按时间的中断与内存上限，0.22 要 Rust 1.91）、Nova（不成熟，没有这两样）。

代价：要编一份 C 的引擎（`cc`，随 `rquickjs-sys` 带着源码）；rquickjs 的平台表把 `x86_64-pc-windows-msvc` 在 QuickJS 一栏标成"experimental"（第 15 节风险 A）；QuickJS-NG 不打算做 `Intl`；没有 JIT。所有者可以撤回（Q1）。

需求文档第 8 节风险 R4 的应对写的是"阶段 5 设计文档用脚本样本集对比候选引擎"，这一条**没有做**：本项目的会话不下载、不安装东西，调研没有编译或运行任何一个引擎，候选之间只凭公开的事实比（调研报告第 2 节）。样本集在 M2 的第一个任务里只对 rquickjs 跑（第 13 节第 1 条）；那时 rquickjs 过不了五条硬要求里的哪一条，就停下交给所有者（Q1）。

### 3.2 特性与不开的

只开缺省特性 `std`。不开：`futures`（要 `async-lock`，锁文件里没有；事件循环自己写，第 3.3 节）、`parallel`（一次运行从头到尾在一个线程上，不需要 `Runtime` 跨线程）、`loader` / `dyn-load`（脚本是普通脚本，不是 ES 模块，也不装原生模块）、`bindgen`（三个平台都随附绑定）、`rust-alloc`（会让内存上限不生效）、`macro`。细化设计发现要别的特性时，只开不带新包的。

### 3.3 运行模型（P5-D3）

- **每次运行一个新的 `Runtime` 与 `Context`**（FR-SCR-01 的"每次运行独立上下文"）：建好之后设内存上限、栈的上限与打断的回调，装上这一种脚本的全局对象（第 9 节）与输入（第 8 节），执行脚本的文本，推动事件循环，直到结局（第 7.5 节），然后整个丢掉——挂着的定时器、Promise 的任务与宿主的调用随之取消。两次运行之间不共享任何脚本里的对象；`$persistentStore` 与脚本的日志是唯一跨运行的东西。
- **固定 N 个工作线程**（N 是并发上限，缺省 3，第 7.2 节）：普通的系统线程，不是 tokio 的工作线程——同步的脚本代码会占住它所在的线程（`CLAUDE.md`「测试约定」里会停住 tokio 工作线程的那一类）。每个线程从一个先进先出的队列取运行；一次运行从头到尾在一个线程上（rquickjs 没开 `parallel` 时 `Runtime` 本来就不能跨线程）。
- **宿主的调用**（`$httpClient`、`$utils.geoip`、`$surge` 等要引擎的东西）：工作线程把请求经通道交给 tokio 的运行时，结果回到这次运行的收件箱；事件循环在收件箱上等，等的上限是时限与最近的定时器里早的那个。定时器（`setTimeout`）在事件循环里自己排，不用 tokio 的定时器。
- **编译结果能不能跨运行复用**（QuickJS 能把编译出的字节码写出来再读回）：M2 量过一次运行的开销之后再定；复用只能复用字节码，不能复用任何运行时里的对象。

### 3.4 字节（P5-D6）

Rust 到脚本：`TypedArray::<u8>::new`、`ArrayBuffer::new`，是安全的接口。脚本到 Rust：rquickjs 0.13 起读类型化数组的 `as_bytes` / `as_slice` 是 `unsafe fn`（调研第 3.4 节），本工作区禁用 `unsafe_code`。所以不写 `unsafe`：脚本一侧把 `Uint8Array` 按块变成每个字符不超过 0xFF 的字符串（各块收进数组再 `join`），Rust 取出字符串、逐个字符转回字节；这段转换的 JavaScript 是 rurge 自己的代码，随引擎的全局对象装进每次运行。代价是两次拷贝、慢一些（10 MB 的正文估计几十毫秒，没有量过，M5 的基准量）。要不要改成给 `rurge-script` 一个拷贝字节的 `unsafe` 例外，归所有者（Q2）。

### 3.5 cron 的表达式与时区

自己写（几百行，锁文件里没有 cron 的包，也不为它加）：五段（分、时、日、月、周）或前加秒的六段（手册 `scripting/cron.html`）；每段是 `*`、数、`a-b`、逗号分隔的列表与 `/n` 步进；月份与星期的英文缩写不分大小写，星期的 0 与 7 都是星期日；日与周两段都不是 `*` 时满足其一就算（Vixie cron 的读法，手册没有写，登记）。用本机的时区：首选 `chrono` 的 `Local`，但工作区（`4281254`）没有直接用 `chrono`——锁文件里的 0.4.45 只是 `russh-util` 在 wasm32 上的依赖，源码在本机的 cargo 缓存里，它的 `clock` 特性在三个平台上要的包是不是都在缓存里没有核过；M2 先用 `--offline` 核，缺包就改用别的取法（例如自己读系统的时区），不为它下载；不存在的本地时间（夏令时开始）跳过，出现两次的（夏令时结束）只跑第一次；每次从当前的时间算下一次，错过的（进程挂起、系统睡眠）不补跑。

### 3.6 编码与密码学

`$utils.ungzip` 用 `flate2`；WebAPI 子集（第 9.10 节）的摘要、HMAC、AES-GCM 与随机数用 `ring`，`atob` / `btoa` 用 `base64`，`URL` / `URLSearchParams` 用 `url`；JSON 用 `serde_json`。这些都已在锁文件里；细化设计核对每一个在哪个 crate 里、开了哪些特性，不给共用的依赖加特性（`CLAUDE.md`「这台开发机」）。

### 3.7 依赖总表

原则同阶段 4（P4-D24）：新包只为做不出来或不该自己做的东西引入，许可在 NFR-11 的白名单里，在提交说明与 `docs/status.md` 里逐个写出名字、版本、许可与传递依赖；所有者可以撤回（Q1）。

| 包 | 新 / 已有 | 用途 | 许可 |
| -- | --------- | ---- | ---- |
| `rquickjs` 0.14.0、`rquickjs-core` 0.14.0、`rquickjs-sys` 0.14.0 | 新 | JavaScript 引擎（QuickJS-NG 的 C 源随 `rquickjs-sys`） | MIT（QuickJS-NG 也是 MIT） |
| `hashbrown` 0.17、`cc` 1.x | 已有（`rquickjs-core`、`rquickjs-sys` 的依赖） | — | MIT OR Apache-2.0 |
| `flate2`、`ring`、`base64`、`url`、`serde_json` | 已有（工作区根的 `[workspace.dependencies]` 里有，`rurge-script` 加成直接依赖） | `ungzip`、WebAPI 子集、JSON | 各自的许可在锁文件里早已核过 |
| `chrono` 0.4.45 | 在锁文件里，只是 `russh-util` 在 wasm32 上的依赖，工作区没有直接用它 | cron 的本地时间 | MIT OR Apache-2.0；`clock` 特性要的包在不在本机缓存里 M2 核（第 3.5 节） |

不引入：`rquickjs-extra`（定时器等现成的模块，第 3.3 节自己写）、cron 的包、Cookie 的包（第 9.5 节自己写最小的一份）、`async-lock`。`unsafe` 不变：`rurge-script` 是 `forbid`（Q2 之前）。三个新包要下载，所有者回答 Q1 之前不加（第 1.4 节）。

## 4. Workspace 与 crate 边界（P5-D7）

| crate | 本阶段的变化 |
| ----- | ------------ |
| `rurge-script`（新） | 平台无关，`forbid(unsafe_code)`：引擎的封装、一次运行（工作线程、排队、时限与打断、内存上限、结局）、全局 API 的绑定、cron 的表达式与时间表、事件的分派、`$persistentStore`、脚本的日志文件。依赖 `rurge-config`（`[Script]` 的类型）与第三方包；**不依赖** `rurge-engine`、`rurge-http`、`rurge-rules`、`rurge-dns`、`rurge-policy`、`rurge-net`、`rurge-platform`——要拨号、查 GeoIP、读网络、切策略组与开关、发通知的全局 API 经它定义的宿主 trait 由引擎实现（同 `rurge-http` 与 `rurge-tun` 的做法） |
| `rurge-config` | 模块的读取与叠加（新模块，M1）：`#!` 指令、参数的代换、各节的叠加、`Origin::Module` 带上来处与类型、`reach()` 按类型答；`[Script]` 类型化、从 `W0016` 的名单拿掉（M2）；`SCRIPT` 规则与 `[Host] script:` 引用的名字的检查（M3）；新的诊断码；`redact.rs` 遮住 `argument` 与参数值（第 5.11、11 节） |
| `rurge-rules` | `SCRIPT` 的求值：照 `evaluate` 注入 `LazyResolver`、`evaluate_with_process` 注入 `LazyProcess` 的办法，再注入一个问脚本的 trait，一次求值里按脚本名缓存结果（M3） |
| `rurge-dns` | `[Host] script:` 经注入的 trait 问脚本，结果进缓存；`{}` 与没有效果回退到标准的解析（M3） |
| `rurge-http` | 请求与应答的脚本：在引擎实现的 trait 上加钩子；"读完头那一刻定缓冲与否"多算上要正文的脚本；脚本的备注进请求记录（M3） |
| `rurge-net` | 资源管理器多一种 `Script`（M2）；模块的下载用资源管理器已有的取法（M1） |
| `rurge-engine` | 持有 `rurge-script` 的运行时；实现它的宿主 trait 与 `rurge-http`、`rurge-rules`、`rurge-dns` 的脚本 trait；在启动完、重载之后、`network_changed` 里分派事件；cron 的时间表随配置原子切换；`$httpClient` 的请求经规则或给定的策略拨出、进请求记录；rurge 自己的通知（第 9.9 节）（M2 ～ M4） |
| `rurge-platform` | `$network` 要的、网络快照里还没有的两项（IPv6 的主地址与 IPv6 一侧的主网卡，第 9.6 节，M4）：只读，用已有的依赖（`if-addrs`），不为它加放开 `unsafe` 的函数；做不到的平台照实写 |
| `rurge-api` | `/v1/modules`、`/v1/modules/detail`、rurge 专有的模块管理端点、`GET /v1/scripting`、`/v1/features/scripting` 生效（M1、M2）。仍只依赖 `rurge-engine` 与 `rurge-config` |
| `rurge`（bin） | `rurge module …`（经 API）、`rurge check --effective`、`--script-concurrency` 与 `--script-memory-limit`（各有对应的环境变量，FR-CFG-17）、模块状态文件在数据目录里的位置 |

需求文档 3.2 节 `rurge-script` 一行的依赖随本文档订正。依赖方向：`rurge (bin) → { rurge-engine → { rurge-script → rurge-config, rurge-http, rurge-rules, rurge-dns, rurge-tun, … }, rurge-api, rurge-platform }`；`rurge-script` 与 `rurge-http`、`rurge-rules`、`rurge-dns` 互不依赖。

## 5. 模块（M1，P5-D8 ～ D13）

### 5.1 现状（`4281254`）

`crates/` 里没有模块的代码（`sgmodule` 在 `crates/` 下出现 0 次）；文本层预留了 `Origin::Module(String)`，它的 `reach()` 答 `Nowhere`；`[Script]`、`[Panel]` 等在 `crates/rurge-config/src/deferred.rs` 的名单里，解析成原样的行、给 `W0016`；`GET /v1/modules` 答 `{"enabled":[],"available":[]}`，`POST` 答 405；外部资源的 `fromModule` 恒为 `null`。

### 5.2 来源与名字（P5-D8）

- **本地模块**：`-c` 给的那个文件所在目录里的 `*.sgmodule`（扩展名不分大小写，不进子目录）；托管配置时也是 `-c` 那个文件的目录。读的是磁盘上的文件，改了之后下一次载入（启动或重载）生效。
- **已安装的模块**：经 `rurge module install <URL>` 下载、存在数据目录的 `modules/` 下，连同它的来源 URL（第 5.8 节）。
- **没有内部模块**（清单 L111）。
- **名字**：`#!name=` 的值，没有就用文件名去掉 `.sgmodule`；区分大小写（API 按名字开关）。两个模块同名：本地的先于已安装的、同类按路径的次序，排在后面的不载入、给告警，API 里它带 `load-error`。
- **类型**：API 的 `type` 是 `local` 或 `installed`，没有 `internal`。

### 5.3 启用状态与参数值（P5-D9）

- 存在数据目录的一个 rurge 专有的文件里（名字与格式在 M1 定）：每个模块名一项，是否启用与参数值；写是原子的；Unix 上只属主可读（参数值当凭据，第 5.11 节）。
- 新发现的本地模块与新装的模块**缺省不启用**：第三方的文本不该因为放进了目录或装上了就生效，要使用者打开。
- 状态里有、目录与数据目录里已经没有的模块名：载入时不理会，文件里保留（文件可能只是暂时移开了）；`rurge module remove` 才删。
- 参数值只给声明了的名字存；没设过的用 `#!arguments` 里的缺省值。
- `rurge check` 照守护进程的读法读数据目录（`--data-dir`，缺省是平台的数据目录，同它读已缓存的订阅与已下载的 Profile 来源）里的模块状态与已安装的模块，不拿数据目录的锁、不写。状态文件原子地写（先写临时文件再改名），不拿锁读到的总是某一个完整的版本。

### 5.4 读一个模块（P5-D11）

- **切法**：先代换参数（下一条），再用 Profile 的同一个解析器（`crates/rurge-config/src/text/mod.rs` 的 `parse_str`）切成节与行，注释、行级的 requirement 与 `#` 禁用的行照 Profile 的读法；每一行的来处是这个模块（第 5.6 节）。
- **头部的 `#!` 指令**：`#!name`、`#!desc`、`#!system`、`#!arguments`、`#!arguments-desc`、`#!requirement` 六个起作用；`#!category` 给 API 的 `category`；别的 `#!key=value`（`author`、`homepage`、`version` 等）原样留给 API 的 `header`（键小写，手册）。`#!include`、`#!MANAGED-CONFIG` 在模块里不起作用、给告警（第 2.3 节第 6 条）。
- **`#!system=`**：`mac` 读作适用于全部桌面平台；`ios`、`tvos` 与不认识的取值（不分大小写）让这个模块不叠加、给告警（清单 L119 的读法）。
- **`#!requirement=`**：与行级的 requirement 同一套变量与求值（`CORE_VERSION`、`SYSTEM`、`SYSTEM_VERSION`、`DEVICE_MODEL`、`LANGUAGE`，`crates/rurge-config/src/requirement.rs`）；为假时这个模块不叠加。
- **`#!arguments=`**：逗号分隔的 `名字` 或 `名字:缺省值`；名字只用字母、数字与下划线（手册），别的写法这一项不认、给告警；同名的第二项不认。
- **代换**：载入之前（手册），把文本里每个声明了的 `{{{名字}}}`（大小写敏感）换成使用者给的值，没给就用缺省值；只做一遍，值里的 `{{{…}}}` 不再展开；没有声明的 `{{{x}}}` 原样留着、给告警；参数值不许有换行与回车（设参数的端点拒绝），所以一个值不会变出新的行或新的节。查询串的写法与 `%PARAMETER%` 不认（手册明说不支持，清单 L120）。代换不改变行数（使用者的值与 `#!arguments` 里的缺省值都没有换行），所以代换之后的第 N 行就是原文的第 N 行：`parse_str` 照旧对代换之后的整份文本做，每一行代换之前的文字按行号对回去（第 5.11 节要用）；放在文本层的哪个类型里在 M1 定。

### 5.5 叠加（P5-D10）

**次序**：启用的、平台与条件都合的模块按名字的次序（Unicode 码位），一个接一个叠到前面叠好的结果上，第一个叠到 Profile（连同 include 进来的行）上。每一步照手册的规则：

| 节 | 叠法 |
| -- | ---- |
| `[General]`、`[MITM]`、`[Ponte]`、`[DHCP]` | `key = value` 换掉同名键的值（没有就加上）；`key = %APPEND% v` 接在原值后面、`key = %INSERT% v` 放在原值前面，以 `, ` 连接，原来没有这个键时结果就是 `v`。`[MITM]` 只叠 `hostname`、`client-source-address`、`skip-server-cert-verify`、`h2` 四个（`tcp-connection` 见第 2.2 节）；别的键，包括 CA 的 `ca-p12`、`ca-passphrase`、`ca-keystore-name`，不叠、给告警（手册：模块不能改 CA） |
| `[WireGuard *]`、`[Tailscale *]`、`[MTProto]`、`[Snell Server]` | 整节换掉 Profile 里同名的节，没有就加上 |
| `[Ruleset *]` | 行接进同名的内联规则集（Profile 或先叠的模块里有的），没有就新建；不删、不改次序 |
| `[Rule]`、`[Script]`、`[URL Rewrite]`、`[Header Rewrite]`、`[Body Rewrite]`、`[Map Local]`、`[Host]`、`[IP Rewrite]`、`[SSID Setting]`、`[Panel]` | 这个模块的行（照模块里的次序）放到这一节原有内容的最前面，Profile 里没有这一节就新建 |
| `[Proxy]`、`[Proxy Group]` 与别的节 | 不叠、给告警（第 2.3 节第 5 条） |

所以对 `key = value`，后叠的模块盖过先叠的；对行式节，后叠的模块的行排在最前、先被匹配。

- **规则里的策略**：内置策略与 Profile 里定义的任何策略、策略组（11-12 的手册）；模块不能定义策略。写了不存在的策略，同 Profile 里一样是 `E0007`——于是落到下一条。
- **带错误的模块不叠加**：先把 Profile 自己（连同 include 进来的行）类型化，有错误照旧让载入失败（`rurge run` 不启动、重载不换配置）；之后按上面的次序一个一个叠，每叠上一个就类型化一遍，出了错误（`E…`）就不叠这个模块、退回叠它之前的结果，它的错误改作这个模块的告警，API 里它带 `load-error`，接着叠下一个。所以类型化至多做"启用的模块个数加一"遍；错误归到引出它的那个模块，不靠错误指的行在哪个文件里（一个模块整节换掉 `[WireGuard *]`、让 Profile 里引用这一节的策略出错时，错误指的是 Profile 的行）。代价：Profile 自己得能单独载入，不能靠模块补上它缺的东西。理由：手册的 API 有 `load-error`，一个坏的第三方模块不该让整个 Profile 起不来。
- **前几个阶段登记的**：`[IP Rewrite]` 的行与别的行式节一样放到最前（阶段 3 / M5 计划延后第 12 行）；`[MITM] hostname = %APPEND% …` 照上表（阶段 4 / M2a）。

### 5.6 每行的来处

每一行带着它的来处：Profile 的文件与行号，或模块的名字、文件与行号（`Origin::Module` 带上这些与模块的类型）。诊断照这个指位置；`GET /v1/modules` 的 `sections`（每节加了几行）照这个数；阶段 6 的 `rule match` / `rule explain` 报命中的规则来自哪里（11-12 的 `tools/cli.html`）照这个取，阶段 5 不改那两个命令的输出。外部资源的 `fromModule` 填引用它的模块名（`docs/api/phase1.md` 第 130 行）：它在 `4281254` 的 `crates/rurge-api/src/routes/resources.rs` 里的类型是 `()`（恒为 `null`），`crates/rurge-api/tests/api.rs` 里有断言它是 `null` 的用例，M1 改这个类型与这些用例。

### 5.7 `Reach`（P5-D12）

- 本地模块是使用者自己目录里的文件，同 include 进来的本地文件：`Reach::Anywhere`。
- 已安装的模块是下载到的文本：`Reach::Nowhere`——不能指本机的文件（`#!include` 的本地路径、`RULE-SET` / `DOMAIN-SET` 的本地文件、`[Map Local]` 的 `data=` 路径、`policy-path` 的本地路径与 `script-path` 的本机路径，都照 `crates/rurge-config/src/reach.rs` 的拒绝），不能起程序。
- `Origin::reach` 照旧是把来处映射到 `Reach` 的唯一一处，按 `Origin::Module` 带的类型答（`CLAUDE.md`「下载到的文本」）。
- 下载到的文本里的脚本还有两条限制：只能用 URL 的脚本（第 6.3 节），`$surge.setEnhancedModeEnabled` 不起作用（第 9.8 节）。下载到的文本里的脚本该不该运行、能做什么，归所有者（Q3）；本设计照 Surge 让它们运行。

### 5.8 安装、更新、删除（P5-D13）

- 都经守护进程：数据目录在它运行时归它独占（数据目录的锁），命令行是 API 的前端（第 5.9 节）。
- **安装**：给一个 HTTP(S) URL；下载用 `rurge-net` 内部 HTTP 客户端已有的取法（同远程规则集的出口、时限与大小上限）——资源管理器现有的种类（`crates/rurge-net/src/resource/mod.rs` 的 `ResourceKind`）里没有模块，已安装的模块又不按间隔更新，要不要为它多一种在 M1 定；下载到的文本读不成模块（没有一节）就不装；装下来的文件存进数据目录的 `modules/`，记下来源的 URL。来源的 URL 当凭据：同订阅的链接，不进日志，显示时最多到 `scheme://host[:port]/…`（`CLAUDE.md`「凭据」）。
- **更新**：重新下载这个模块，**立刻重新下载它引用的脚本与规则集**，不等各自的更新间隔（帖子 1837 / 1838）；从同一个 URL 重新安装同样。
- **删除**：删文件与它的状态。本地模块不经 rurge 删（是使用者的文件）。
- 启用、停用、设参数、更新与删除之后都重载一次（配置原子切换，AR-04）。

### 5.9 API 与命令行

| 端点 | 阶段 5 |
| ---- | ------ |
| `GET /v1/modules` | `enabled`、`available`（名字）与 `modules`：每项的 `name`、`enabled`、`type`、`path`、`description`、`category`、`header`、`arguments`（只有名字，从不给值）、`updated-at`（文件的修改时间）、`sections` 或 `load-error`，照 11-12 的手册 |
| `GET /v1/modules/detail?name=` | 同上一项再加 `text`（模块文件的原文，代换之前）；没有这个名字答 404 |
| `POST /v1/modules` | `{"名字": true / false}`，启用或停用（手册），之后重载 |
| rurge 专有：安装、更新、删除、设参数（`/v1/rurge/modules/…`，M1 定） | 第 5.8 节 |

命令行：`rurge module list`、`show <名字>`、`enable`、`disable`、`install <URL>`、`update`、`remove`、设参数的一条（名字在 M1 定），都经运行中的守护进程的 API（找它的办法同 `status`、`reload`、`stop`：`-c` 或 `--remote` / `--key`）；守护进程没有运行时照 `status` 的样子报错。`list` 与 `show` 照 11-12 的 `tools/cli.html` 给类型、`#!version`、修改时间、每节的行数或载入错误；`show` 再给全部 `#!` 头字段、参数名与原文，从不显示参数值。

### 5.10 有效配置

`rurge check -c <文件> --effective` 打印叠加之后的 Profile：节与行按生效的次序，每一行看得出来处（格式在 M1 定）。它读数据目录（同第 5.3 节：`--data-dir`，缺省是平台的数据目录）里的模块状态与已安装的模块、不写数据目录、不联网（同 `rurge check` 已有的规矩）；验收第 2 条的快照比的就是它。输出里代换过的行是代换之后的样子——这是使用者在自己的终端上看自己的配置，同 Profile 文件里本来就写着的密码；它不进日志，也不是 API 的输出。`profile diff` 在阶段 6。

### 5.11 脱敏与凭据

- 参数值当凭据（模块的参数里常有令牌与账号）：不进日志、错误文本、API 输出与 `Debug`；API 的 `arguments` 只给名字（手册）；`module show` 不显示值。
- 脱敏视图里，代换过的模块行显示代换之前的样子（`{{{名字}}}`）；诊断引用一行的文字时同样用代换之前的样子。所以叠加要留着每一行代换之前的文字（M1）。
- 新的写法进 `crates/rurge-config/tests/secrets.rs`。

## 6. 脚本的声明与来源（M2，P5-D14、D15）

### 6.1 `[Script]` 的两种写法与 15 个参数

- **现代形式** `名字 = key=value, …`；**旧形式** `<类型> <值> <参数>`：`http-request` / `http-response` 的值是 `pattern`，`cron` 的是 `cronexp`，`event` 的是 `event-name`，`rule` / `dns` / `generic` 的是名字（手册 `scripting/overview.html`）。
- 15 个参数：`type`（缺省 `generic`）、`script-path`（必填）、`script-update-interval`（秒，缺省 86400）、`timeout`（秒，缺省 5）、`argument`、`engine`、`debug`、`pattern`、`requires-body`、`max-size`（缺省取 Mac 的 10 MB，帖子 1824 确认）、`binary-body-mode`、`full-header-mode`、`cronexp`、`event-name`、`wake-system`。
- **不合的行这一行不认**、给告警：缺 `script-path`、不认识的 `type`、`http-*` 缺 `pattern` 或 `pattern` 编不过、`cronexp` 读不出、取值读不出。手册说"拒绝这一行"；照兼容性原则只告警、不让载入失败。不认识的参数告警、忽略。
- `engine` 接受、不区分（FR-SCR-01）；`wake-system` 接受、没有效果。
- `pattern` 的正则方言同阶段 4 的重写（`fancy-regex`，以 ICU 的语法为准，P4-D14）。
- 一行的切法：`value.rs` 与 `redact.rs` 在同一个提交里改（`CLAUDE.md`「一行怎样拆成各项」）；`cronexp` 带空格，要能用引号包住。

### 6.2 名字

- 现代形式写在等号左边；旧形式里 `rule` / `dns` / `generic` 的值是名字，别的类型取 `script-path` 的最后一段（手册）。
- 同名的第二行不认、给告警。模块的行叠在最前（第 5.5 节），所以模块定义的同名脚本盖过 Profile 的，与"模块的设置高于 Profile"一致。
- `SCRIPT` 规则引用的名字必须是认下来的 `type=rule` 脚本，`[Host] script:` 引用的必须是 `type=dns` 脚本；名字不存在或类型不对都是错误（手册："Profile 校验失败"；同引用不存在的策略 `E0007`，新的码在 M3 定）。

### 6.3 `script-path`（P5-D15）

- **本机路径**（相对或绝对）只在 `Reach::Anywhere` 的文本里认：相对的照 Profile 的目录（`-c` 那个文件所在的目录，手册）解析——本地模块就在那个目录里，所以是同一个目录。下载到的文本（托管配置的副本、远程 include、已安装的模块）里的本机路径照 `reach.rs` 的样子拒绝、给告警：`Reach` 多一个"脚本"的拒绝，与已有的四个并列（第 1.5 节）。托管配置时也是这样分：副本里的行是 `Reach::ManagedCopy`，不认本机路径；`-c` 那个文件总在本机，它所在目录里的本地模块是使用者自己的文件（`Anywhere`），相对路径照这个目录解析（`crates/rurge-config/src/config.rs` 的 `finish` 已经拿本机文件的目录作相对路径的起点）。
- **HTTP(S) URL**：资源管理器多一种 `script` 资源（手册 HTTP API 的资源类型里本来就有 `script`），按 `script-update-interval` 更新，下载到的副本存在数据目录（同别的资源）。启动不等下载：还没下载到的脚本当作缺失。URL 的显示照外部资源已有的做法。
- 下载到的文本里只收绝对的 URL；相对路径不照下载的地址解析成 URL（第 2.3 节第 11 条）。

### 6.4 读入与 `debug`

- 本地的脚本在载入配置时读（`rurge check` 因此能报缺失的文件），每次重载重读；`debug = true` 时每次运行前从磁盘重读（只对本地路径，手册）。
- UTF-8，去掉开头的 BOM；不是 UTF-8 或超过大小上限（M2 定）的当作缺失。
- **缺失**（文件不在、读不了、远程的还没下载到）：这个脚本的每次运行都没有效果（第 7.5 节）；载入时给一条告警，运行时不每次重复。

## 7. 一次运行（M2，P5-D3 ～ D5）

### 7.1 过程

触发（第 8 节）→ 进队列，时限从这一刻起算 → 一个工作线程取到它 → 新的 `Runtime` 与 `Context`，装上全局对象与这一种脚本的输入 → 执行脚本的文本 → 推动事件循环（Promise 的任务、到时的定时器、回来的宿主调用）→ 结局 → 丢掉整个运行时（第 3.3 节）。

### 7.2 并发与排队

- 工作线程的个数就是并发上限：缺省 3（FR-SCR-01），`--script-concurrency` 与对应的环境变量可改（FR-CFG-17）。Surge 的 JSC 至多 2 个、WebView 至多 3 个（清单 8.1 节）；rurge 只有一个引擎，取 3。
- 一个先进先出的队列，七种类型共用（手册没有分优先级）；**排队的时间计入时限**（FR-SCR-01）；时限在排队时就到了的，以超时结束、不运行（手册 Performance Constraints）。

### 7.3 时限

`timeout`（秒，缺省 5）从进队列算起。打断的回调查时限，到了就打断同步代码（FR-SCR-01："超时可中断同步代码"，清单 L648 的建议）；事件循环的等待以时限为上限。超时：一条告警，没有效果。

### 7.4 内存与栈

每次运行的内存上限缺省 256 MiB，`--script-memory-limit` 与对应的环境变量可改；超了引擎里的分配失败，这次运行没有效果、给告警。栈的上限（`set_max_stack_size`）低于工作线程自己的栈（两个数在 M2 定），深递归成为脚本里的异常，不让进程崩溃。

### 7.5 结局（P5-D5）

- `$done(结果)` 只有第一次有效，之后的调用忽略；`$done()` 同 `$done({})`（手册）；结果不是对象时当作 `{}`。`$done` 之后这次运行结束：挂着的定时器与 `$httpClient` 请求取消（手册：结束时挂着的定时器全取消），还在跑的同步代码被打断。
- **没有效果**的几种：超时；没有捕获的异常（手册："uncaught exception aborts the session and the script has no effect"）；超过内存上限；脚本缺失；`scripting` 关着；没有调 `$done`、而且再也不会有东西让它调（没有挂着的 Promise 任务、定时器与宿主调用）——最后这一种**立刻结束**、给告警，不空等到时限（第 2.3 节第 14 条）。
- "没有效果"对各类型：`http-request` / `http-response` 原样继续；`rule` 不匹配；`dns` 回退到标准的解析；`event`、`cron`、`generic` 什么也不做。

### 7.6 重载与开关

已经开始的运行用开始时的那份脚本与配置跑完；之后的用新的（AR-04）；cron 的时间表按新配置重建。`scripting` 关着时任何脚本都不运行（第 10.1 节），关掉的那一刻已经在跑的跑完。

### 7.7 日志（P5-D24）

- **每个脚本一个日志文件**（数据目录下，按脚本名；大小上限与轮转在 M2 定）：`console.log` 写进去，每行前面是这次运行的 `$script.sessionID`，对象写成 JSON，一行至多 512 KB（手册）；没有捕获的异常的消息与栈也写进这里。
- **rurge 自己的日志**：每次运行一行 DEBUG（脚本名、类型、排队与运行的时长、结局）；超时、异常、内存超限、没有 `$done` 各一行 WARN，只写脚本名与结局的种类——异常的消息里可能有脚本处理的数据，不进 rurge 的日志；脚本缺失在载入时 WARN 一次。`argument` 的值、参数值、`$persistentStore` 的内容、`$httpClient` 的头与正文从不进 rurge 的日志。
- `debug = true` 的 `http-*` 脚本，`console.log` 的输出另进这个请求的记录的备注（手册，第 8.1 节）。

## 8. 七种脚本（P5-D16 ～ D20）

### 8.1 `http-request`（M3）

- 只看经 HTTP 引擎的请求；HTTPS 要先被 MITM 解密（手册）。
- **位置**：每个请求先求规则、选策略（P4-D5），再 Header Rewrite → URL Rewrite（`302` / `307` / `reject` 短路）→ Map Local（命中就短路）→ Body Rewrite → **请求脚本** → 取上游连接（阶段 4 设计第 6.2 节留的位置；手册一处说"在规则匹配之前"，第 2.2 节）。
- **匹配**：`pattern` 比完整的 URL；不中时把 URL 的主机换成 `Host` 头、换成 SNI 主机名各再比一次（手册）；按 `[Script]` 的次序第一个匹配的运行，每个请求至多一个。
- **`requires-body`**：缓冲整个请求正文（同 Body Rewrite 的缓冲，阶段 4 设计第 8.4 节；读完头那一刻定缓冲与否，多算上这一种）。超过 `max-size`：这个连接被终止——HTTP/1.1 关连接、HTTP/2 重置这个流，同阶段 4 请求正文超过 32 MB 的做法（手册："the connection is terminated"）；`-1` 只受 32 MB 的硬上限。请求是 chunked 或带 `Expect: 100-continue` 时正文不能改：脚本照跑、头的改动生效、正文的改动不生效（手册），这样的请求不为脚本缓冲正文。
- **`$request`**：`url`、`method`、`headers`（对象；`full-header-mode` 时是 `{field, value}` 的数组，保留重复与次序）、`body`（只在 `requires-body` 且正文不空时有；`binary-body-mode` 时是 `Uint8Array`，否则是 UTF-8 的字符串）、`id`（同一个请求的应答脚本拿到同一个）。
- **结果**：`url`——换 URL，照 URL Rewrite 的 `header` 的办法换拨号的目标、不重选策略，**不改 `Host` 头**（手册明说与 URL Rewrite 不同）；`headers`——换掉全部请求头，与正文的帧不一致（例如错的 `Content-Length`）或有歧义时拒绝这个请求（手册），给 502 错误页，同阶段 4 Header Rewrite 改到框架头的做法（阶段 4 设计第 2.3 节 3.15）；`body`——只在 `requires-body` 时有效，换正文、重算 `Content-Length`；`response`——`status`（缺省 200）、`headers`、`body`，rurge 直接答复、不连上游，不过应答一侧的重写与脚本（第 2.3 节第 22 条）；`abort`——关连接或重置流；`{}`——原样继续。
- **备注**：超限、超时、异常、内存超限各在这个请求的记录上留一条备注（脚本名与结局）；`debug` 的输出同样（第 7.7 节）。

### 8.2 `http-response`（M3）

- 应答头到了、请求的 URL 匹配 `pattern`（比法同上）时运行；每个应答至多一个（手册）。
- **不带 `requires-body`**：一收到应答头就运行；结果带了 `body` 就中止连接（手册）。
- **`requires-body`**：缓冲解压之后的整个应答正文（手册）；Body Rewrite 在先，脚本看到改写之后的正文（清单 L618）；解不了的编码跳过脚本、记备注（第 2.3 节第 21 条）。超过 `max-size`：退回直通、跳过脚本、记录上加一条备注（手册）；`-1` 只受 32 MB 的硬上限。解压之后不再压回（P4-D13）。
- **`$response`**：`status`、`headers`（同上）、`body`（同上）；`$request` 有 `url`、`method`、`headers`、`id`。
- **结果**：`status`、`headers`（换掉全部；帧的规则同上）、`body`、`abort`。
- HTTP/2 上没有正文的应答（304、204、`HEAD` 的应答）同时命中应答脚本与 Body Rewrite 时要对（帖子 1843；第 13 节有一条用例）。

### 8.3 `rule`（M3，P5-D18）

- `SCRIPT,<脚本名>,<策略>[,requires-resolve]`：求规则走到这一行才运行；同一次求值里引用同一个脚本的多条规则只跑一次（清单 L284）；没有效果就是不匹配（手册：脚本缺失或 `scripting` 关着时不匹配）。
- 接口照 `crates/rurge-rules/src/engine.rs` 已有的注入办法（第 4 节）；求值本来就是异步的。
- **`$request`**：`hostname`、`destPort`、`sourcePort`、`protocol`（`HTTP`、`HTTPS`、`TCP`、`UDP`、`QUIC`、`STUN`）、`processPath`（读会话的进程槽 `SessionHandle::process()`，同 `PROCESS-NAME` 至多等 200 毫秒，三个平台都给，清单 8.3 节）、`userAgent` 与 `url`（只在经 HTTP 引擎的请求上）、`sourceIP`、`listenPort`、`dnsResult`（`{v4Addresses, v6Addresses}`，只在 `requires-resolve` 时）；拿不到的是 `null`（手册）。
- **`requires-resolve`**：先解析域名，同 IP 规则的按需解析，结果在这次求值里共用；不带时不触发 DNS，域名的请求 `dnsResult` 为空（手册）。
- **结果**：`$done({matched: true / false})`。
- `SCRIPT` 不支持 `pre-matching`（手册 `rules/script.html`）：带它的 `SCRIPT` 规则给告警、这个参数不起作用。

### 8.4 `dns`（M3，P5-D19）

- `[Host]` 的 `域名 = script:<名字>`（通配可用）：要解析一个匹配那一条的域名时运行；输入 `$domain`。
- **结果**：`address`（一个 IPv4 或 IPv6 的字符串）、`addresses`（数组）、`server`（用这个 IP 的 DNS 服务器去查）、`servers`（数组）之一；带地址时可带 `ttl`（秒）进 DNS 缓存（没带时的缓存时长在 M3 定）；`{}`、不合法的结果与没有效果都回退到标准的解析（手册）。
- `server` / `servers` 只收 IP 的字符串（手册："a valid IP address"），用普通的 DNS 去问。
- 与增强模式的 fake-ip 怎样相处，照 `[Host]` 的 IP 映射在那里的做法（M3 核对之后定）。
- `W0027`（构建时跳过 `script:` 的告警）在 M3 退役。

### 8.5 `event`（M2；`notification` 在 M4，P5-D20）

| 事件 | 何时 |
| ---- | ---- |
| `engine-started` | 第一份配置生效、监听器都起来之后，每个进程一次；`$network` 可读（手册） |
| `profile-reloaded` | 运行中每一次成功的重载之后；启动时的第一次载入不算（手册），重载失败不算 |
| `network-changed` | `Engine::network_changed` 每被调一次（它只在网络真的变了时调，`CLAUDE.md`「网络与进程」） |
| `notification` | rurge 自己的通知每发一条（阶段 5 只有脚本的 `$notification.post`，第 9.9 节）；`$event.data` 有 `title`、`subtitle`、`body` 与 `identifier`，缺的省略，经 `$notification.post` 发的另带 `script-options`（手册）；rurge 的通知的 `identifier` 给什么在 M4 定 |

没有 `event-name` 的 `event` 脚本永不运行（手册）；同一个事件上的几个脚本各跑一次、按 `[Script]` 的次序排队；输入 `$event.name`、`$event.data`，结果忽略。

### 8.6 `cron`（M2）

- 表达式见第 3.5 节；输入 `$cronexp`；结果忽略。
- 到时上一次运行还没结束：这一次跳过（DEBUG 一行），不排第二个。
- 一小时多于 10 次的表达式在载入时给一条告警（手册说的耗电告警）。

### 8.7 `generic`（M2）

认下来，`GET /v1/scripting` 列出；阶段 5 没有触发它的途径（手动与面板在阶段 6）。

## 9. 全局 API（M2、M4，P5-D22、D23、D26）

### 9.1 `$environment`（M2）

| 键 | 值 |
| -- | -- |
| `system` | `macOS`、`Windows`、`Linux`（清单 8.2 节） |
| `surge-version` | 与 `CORE_VERSION` 对应的 Surge Mac 版本的字符串：两者出自同一张表，不各写一个数。`CORE_VERSION` 是 22 时是 `5.7.0`（手册 `profile/requirement.html`：22 对应 Mac 5.7.0）；M5 照 FR-CFG-08 切到新编码之后是新编码对应的版本（首个值 6009000 对应 `6.9.0`，Q5） |
| `surge-build` | 只有数字的字符串（脚本会拿它比大小），值在 M2 定 |
| `language` | 与 requirement 的 `LANGUAGE` 同一个来处：`crates/rurge-platform/src/sysinfo.rs` 的 `SystemInfo::language`（如 `en-US`），由可执行文件交给引擎；取不到时的值在 M2 定 |
| `device-model` | 与 requirement 的 `DEVICE_MODEL` 同一个来处：`SystemInfo::model`（如 `Mac15,6`、`Latitude 7440`）；取不到时的值在 M2 定 |

社区脚本探测运行环境（调研第 4 节）：`$environment['surge-version']` 要为真；**不定义** `Egern`、`module`、`$task`、`$loon`、`$rocket` 与 `$environment['stash-version']`，否则会被认成别的 App。

### 9.2 `$script`、`$argument`、`$trigger`（M2）

- `$script`：`name`、`type`、`startTime`（这次运行开始的时间，UNIX 秒，手册）、`sessionID`（短的随机 ID，日志行的前缀）、`binaryBodyMode`。
- `$argument`：只在这一行写了 `argument=` 时有（手册）。
- `$trigger`：阶段 5 里从不设——正常的触发不设（手册），手动、面板、快捷指令的触发在阶段 6 或不提供。

### 9.3 `$done`、`console.log`、`setTimeout` / `clearTimeout`（M2）

- `$done`：第 7.5 节。
- `console.log`：第 7.7 节。只给手册写了的 `console.log`。
- `setTimeout(fn[, delay])`：毫秒；至多 24 小时、同时挂着至多 64 个（手册；多出的怎样在 M2 定）；这次运行结束时全部取消。`clearTimeout` 总是有（清单 8.2 节：比手册宽，照手册写的脚本不受影响）。

### 9.4 `$persistentStore`（M2）

- `write(值, [键])`：值是字符串，`null` 删除，成功返回 `true`；单值至多 32 MB（Mac，手册）。`read([键])` 返回字符串或 `null`。
- 省略键时，同一个 `script-path` 的脚本共用一项（手册）；给了键时任何脚本给出同一个键就读写同一项（手册的语义，脚本之间不隔离）。
- 键是不带路径分隔符的名字（手册）：空的、带 `/`、`\`、NUL 的与 `.` / `..` 不收（写返回 `false`、读返回 `null`）。
- 存在数据目录下的一个目录里，每个键一个文件，使用者可以直接改（手册：Mac 把数据写在一个目录里）；文件名怎样由键得来（Windows 的保留名、不分大小写的文件系统）在 M2 定；写是原子的。

### 9.5 `$httpClient`（M4，P5-D23）

- 七个方法 `get`、`post`、`put`、`delete`、`head`、`options`、`patch`；第一个参数是 URL 字符串或选项对象；回调 `(error, response, data)`：成功时 `error` 是 `null`，`response` 有 `status` 与 `headers`（`full-header-mode` 时是数组），`data` 是字符串或（`binary-mode`）`Uint8Array`（手册）。
- **选项**：`url`（必填，只收 HTTP(S)）、`headers`（给了就盖过全部已有的头）、`body`（字符串；对象编成 JSON 并设 `Content-Type: application/json`；`TypedArray`）、`timeout`（秒，缺省 5）、`policy`（已有的策略或组名）、`policy-descriptor`（一个临时策略的完整写法，优先于 `policy`）、`insecure`（不校验证书）、`auto-redirect`（缺省开）、`auto-cookie`（缺省开）、`binary-mode`、`full-header-mode`（手册）。
- **限制**：每次运行至多 20 个并发请求；请求与应答的正文各至多 256 MB（Mac，手册）。
- **经哪里出去**：给了 `policy` 或 `policy-descriptor` 就经它；**没给时照规则选**（会话的目标是 URL 的主机与端口，协议是 HTTP 或 HTTPS，没有进程与来源设备；手册没有写，Q4）。经 rurge 自己的出站（`CLAUDE.md`「出站套接字只有一处建法」），不经系统代理。照规则选的那条路用 HTTP 引擎现有的、每个请求求规则、选策略、拨号的那条（阶段 4 设计第 6.2 节，经引擎实现的 trait）：把 `$httpClient` 的请求当作一个没有客户端连接的请求交给它；要不要为此拆出一个单独的入口在 M4 定。Q4 若答"总走 `DIRECT`"，这一步省掉。
- **`policy-descriptor`**：照 `[Proxy]` 一行解析，只活在这一个请求里；凭据照 `[Proxy]` 的规矩不进日志；**不收 `external`**（它会起程序，任何脚本都不收，第 2.3 节第 26 条）。
- **记录**：每个请求进请求记录（手册："Requests made by scripts appear in the request list"），看得出是哪个脚本发的（字段在 M4 定）。
- **Cookie**：`auto-cookie` 开着时每个脚本名一份、只在内存里，重启清掉；关着时 `Cookie` 与 `Set-Cookie` 当普通的头（手册）。自己写最小的一份（域、路径、过期、`Secure`），不加包。
- 回调在这次运行的事件循环里执行；运行结束时没回来的请求取消。

### 9.6 `$network`（M4）

`wifi`（`ssid`、`bssid`）、`v4`（`primaryAddress`、`primaryInterface`、`primaryRouter`）、`v6`（`primaryAddress`、`primaryInterface`）、`dns`（系统的 DNS 服务器地址的数组）；没有 `cellular-data`（iOS 专有）；拿不到的是 `null`。平台层的网络快照（`crates/rurge-platform/src/netenv/mod.rs` 的 `Snapshot`）已有主网卡的名字（IPv4 默认路由的网卡，没有 IPv4 默认路由时是 IPv6 的）与默认网关、Wi-Fi 的 SSID 与 BSSID、系统的 DNS 服务器、主网卡的 IPv4 地址与 IPv6 地址的 /64 前缀；交给引擎的 `NetworkFacts`（`crates/rurge-config/src/network.rs`）只带主网卡、默认网关与 Wi-Fi。所以 M4 让 `NetworkFacts` 多带 DNS 服务器与 IPv4 地址，在平台层补上两边都没有的 IPv6 的完整主地址与 IPv6 一侧的主网卡（第 4 节），做不到的平台照实写。`$network` 交给脚本（脚本是使用者装的），rurge 不把它写进自己的日志（`CLAUDE.md`「日志的分级」）。

### 9.7 `$utils`（M4）

`geoip(ip)` 给 ISO 3166 的国家码、`ipasn(ip)` 给 AS 号（拿不到时 `null`）、`ipaso(ip)` 给 AS 组织名，都查引擎已经载入的 GeoIP 与 ASN 数据库；`ungzip(Uint8Array)` 给 `Uint8Array` 或 `null`，输出至多 128 MB（Mac，手册）。

### 9.8 `$surge`（M4）

| 方法 | 做法 |
| ---- | ---- |
| `setSelectGroupPolicy(组, 策略)` | 同 API 选 `select` 组的成员；策略须是组的成员（手册）；返回是否成功 |
| `selectGroupDetails()` | `{groups: {组名: [成员名]}, decisions: {组名: 选中的策略}}`（手册的形状，清单 8.2 节） |
| `retestGroup(组, 回调)` | 让一个自动组重测一轮，回调的结果带 `availablePolicyNames`（手册） |
| `setOutboundMode(模式)` | `"direct"`、`"global-proxy"`、`"rule"`（与 `POST /v1/outbound` 的 `proxy` 不同名，清单 8.2 节） |
| `setHTTPCaptureEnabled(b)`、`setRewriteEnabled(b)` | 同 `POST /v1/features/capture`、`rewrite`（写进 `state.json`） |
| `setEnhancedModeEnabled(b)` | 同 `POST /v1/features/enhanced_mode`（`crates/rurge-api/src/routes/features.rs` 里已有的那条路）；**只对写在使用者自己的文本里的脚本**（`Reach::Anywhere`）——它改系统设置，下载到的文本里的脚本调它返回 `false`、给告警（Q3） |
| `setCellularModeEnabled(b)` | 返回 `false`（清单 8.2 节） |
| `logbook(内容)` | Logbook 在阶段 6；阶段 5 写一行 INFO 日志（脚本名与内容，内容截到 512 KB） |

setter 都返回布尔（手册）。

### 9.9 `$notification` 与 rurge 自己的通知（M4，P5-D22）

- `$notification.post(title, subtitle, body[, options])` 交给 rurge 自己的通知（在引擎里）：内容写进这个脚本的日志文件；rurge 的日志 INFO 一行只说哪个脚本发了通知，内容只在 DEBUG；然后触发 `notification` 事件（第 8.5 节）。
- 选项（`action`、`url`、`text`、`media-url`、`media-base64`、`media-base64-mime`、`auto-dismiss`、`sound`）接受，原样放进事件的 `script-options`；它们的效果（桌面上的显示、点击的动作、媒体）在阶段 6。
- **`notification` 事件脚本里调 `$notification.post` 抛异常**（FR-SCR-10、手册：防止循环）；脚本没有接住就以异常结束、没有效果。
- 阶段 6 让这份通知在桌面上弹出，并把 rurge 自己的通知（策略变化等）也送进来。

### 9.10 WebAPI 子集（M4，P1）

`atob`、`btoa`、`TextEncoder`、`TextDecoder`（UTF-8）、`URL`、`URLSearchParams`、`crypto.getRandomValues`、`crypto.subtle`（`digest` 的 SHA-1 / SHA-256 / SHA-384 / SHA-512，HMAC 的 `importKey`（`raw`）、`sign`、`verify`，AES-GCM 的 `importKey`（`raw`）、`encrypt`、`decrypt`）、`fetch`（经 `$httpClient` 的同一条路，返回 Promise；`Response` 有 `status`、`headers`、`text()`、`json()`、`arrayBuffer()`）（FR-SCR-05）。用 Rust 写或随引擎带一段 rurge 自己写的 JavaScript，细化设计定；P1，M4 拖长时可以单独成一份计划。

### 9.11 不提供的

`$httpAPI`、`$input`（阶段 6）；`$intent`（iOS）；`setInterval`（手册没有，清单 8.2 节的 🔁 不承诺）；`require`、`module`、`exports`、`process`（Node.js 的东西，社区脚本拿 `module` 判断 Node.js）；`Egern`、`$task`、`$loon`、`$rocket`（别的 App）；`Intl`（引擎没有）。脚本调没有的函数得到 `TypeError`，没有接住就没有效果，同在 Surge 的 JSC 上。

## 10. 功能开关、API 与命令行

### 10.1 `scripting` 开关（P5-D21）

`GET` 读真实状态、`POST` 切换，切换对之后开始的运行生效（已经在跑的跑完）。写进 `state.json` 第 2 版里已有的 `scripting` 字段（"没设过 / 开 / 关"三种），下次启动照用。**缺省（没设过时）开**：配置里写了 `[Script]` 就是要它运行，同阶段 4 的 `mitm`、`rewrite`（P4-D19）。关着时：`SCRIPT` 规则不匹配、HTTP 脚本跳过（FR-SCR-09）、`dns` 脚本回退、`cron` 与 `event` 不运行。

### 10.2 API

| 端点 | 本阶段 |
| ---- | ------ |
| `GET` / `POST /v1/features/scripting` | 生效（第 10.1 节） |
| `GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules` | 第 5.9 节 |
| rurge 专有的模块管理（`/v1/rurge/modules/…`） | 第 5.8、5.9 节 |
| `GET /v1/scripting` | 列出认下来的脚本（名字、类型、来源、`pattern` / `cronexp` / `event-name`、缺失与否），从不给 `argument` 的值；手册没有给形状，M2 定 |
| `POST /v1/scripting/evaluate`、`POST /v1/scripting/cron/evaluate` | 阶段 6 |
| `GET /v1/requests/recent`、`active` | 记录多脚本的备注（M3）与 `$httpClient` 的请求（M4） |

形状写进新建的 `docs/api/phase5.md`；日志行在哪一级说什么也写在那里（同 `docs/api/phase3.md`、`phase4.md`）。

### 10.3 命令行

`rurge module …`（第 5.9 节）；`rurge check --effective`（第 5.10 节）；`--script-concurrency`、`--script-memory-limit` 与对应的环境变量（rurge 专有的运行时选项只走命令行参数与环境变量，FR-CFG-17）；`rurge check` 给出模块与 `[Script]` 的诊断；`rurge rule match` 遇到 `SCRIPT` 规则当作不匹配并在 `--explain` 里说明（第 2.3 节第 27 条）。

## 11. 配置的解析、诊断与脱敏

- `[Script]` 从"解析了但不生效"的名单（`W0016`，`crates/rurge-config/src/deferred.rs`）里拿掉、类型化（M2）；M2 之前模块里的 `[Script]` 行照样叠、照样给 `W0016`。语料库快照 `corpus__corpus__kitchen-sink.snap` 里那一行随之改。
- 新的诊断（编号在细化设计里定）：每个码在 `codes::hint` 的表里做一个决定（`CLAUDE.md`「诊断」）；"不适用 / 没有效果"一类的告警先问 `ParamReader::has_unrejected`。
- 凭据：`[Script]` 一行的 `argument=` 的值与模块的参数值（第 5.11 节）在脱敏视图里遮住、进 `crates/rurge-config/tests/secrets.rs`；`[Script]` 一行的切法改动时 `value.rs` 与 `redact.rs` 同一个提交。脱敏视图是一张"藏什么"的清单、尽力而为（`CLAUDE.md`「凭据」）；要不要换成只显示已知无害内容的视图归所有者（M8c 计划延后第 51 行），本阶段不动。
- 模块用 Profile 的同一个解析器（第 5.4 节）：注释、requirement、禁用的行、节头的读法都一样；`[MITM] # 注释` 这样的节头照旧（阶段 4 的 Q3 仍归所有者）。

## 12. 错误处理与可观测性

- 日志与错误以英文为主（NFR-10）；各行的级别见第 7.7 节与第 9.9 节；模块载入的问题每次载入每个模块至多一行 WARN，运行中不重复。
- 脚本的输出（`console.log`、异常的消息与栈、通知的内容）进这个脚本的日志文件，不进 rurge 的日志；参数值、`argument`、`$persistentStore` 的内容、`$httpClient` 的头与正文在任何级别都不进 rurge 的日志（同 P4-D25 对用户流量的做法）。
- 进程与网络的信息照旧只在 DEBUG（`CLAUDE.md`「日志的分级」）。
- 计数（按类型与结局的运行次数、排队的时长、超时、异常、内存超限）：放在 `GET /v1/scripting` 或 rurge 专有的端点里，M2 定。

## 13. 测试策略（P5-D25）

**沿用的规矩**（`CLAUDE.md`「测试约定」）：只用回环与端口 0；失败时也不离开回环与临时目录；有界等待；起 `rurge` 的用例经 `rurge_command()` / `rurge_process()` 并给 `--data-dir`；缺省的 `cargo test` 不改系统设置。**测试里的脚本不离开回环**：`$httpClient` 与 `fetch` 只连回环上的 `TestServer`；`dns` 脚本给的 `server` 是测试自己的 DNS 服务器（`rurge_dns::testing::tcp_and_udp_on_one_port()`）；GeoIP 的两个下载地址照旧指到回环。**测试用的模块与脚本是为测试写的**，不从社区的仓库抄（其中有 GPL 的代码）。

1. **引擎的冒烟**（M2 的第一个任务）：先在这台机器上编 rquickjs，对引擎跑一小份样本——ES2020 的写法、Promise 与 `async` / `await`、打断 `while (true) {}`、内存上限、深递归成为异常而不是崩溃；推送之后看 CI 三个平台（第 15 节风险 A）。完整的样本集在 M5。
2. **运行时的单元**（`rurge-script`）：`$done` 的语义；没有接住的异常；排队计入时限（占满 N 个工作线程，第 N+1 个以超时结束、不运行）；"没有挂着的事就立刻结束"；定时器；`$persistentStore`（键的规则、`null` 删除、32 MB、原子写）；`console.log` 的截断；cron 表达式的解析与"下一次"的计算（固定的时刻做输入；夏令时的两种情形用注入的本地时间来测）；字节的 latin1 往返。
3. **模块的快照**（`rurge-config`，insta）：为测试写的模块样本与手册的两个示例（MitM All Hostnames、Game Console SNAT）叠加之后的有效配置（验收第 2 条）；参数的缺省值、使用者的值、没有声明的占位、大小写；`%APPEND%`、`%INSERT%` 在 `[General]` 与 `[MITM]` 上（验收第 3 条）；整节替换、`[Ruleset *]` 的合并、两个模块在行式节里的次序；`#!system`、`#!requirement`；已安装模块的 `Reach`；带错误的模块不叠加。
4. **脚本样本集**（验收第 1 条，M5 收齐，各片在 M2 ～ M4 里写）：覆盖七种类型与主要的全局 API，每个样本带预期的结果；另有一个照调研第 4 节的事实写的探测运行环境的脚本，结论必须是 Surge。
5. **端到端**（引擎）：`http-request` / `http-response` 经阶段 4 的夹具（明文与解密之后、HTTP/1.1 与 HTTP/2）——直接答复、中止、`Content-Length` 不一致给 502、`max-size` 的两种结局与 `-1`、chunked 与 `Expect` 不改正文、Body Rewrite 与应答脚本的次序、**HTTP/2 上没有正文的应答同时命中应答脚本与 Body Rewrite**（帖子 1843）；`SCRIPT` 规则带 `requires-resolve` 与一次求值里的缓存（数运行的次数）；`[Host]` 脚本的四种结果与回退；三种事件（启动、重载、经文件后端的网络变化）；六段的每秒 cron（有界等待）；`notification` 事件与 FR-SCR-10；`$httpClient` 的七个方法、重定向、Cookie、二进制、20 个并发。
6. **上限**（验收第 4 条）：时限打断同步的死循环；排队计入时限；并发上限；内存上限。会让工作线程停住的用例照规矩在用例自己的线程上按系统时钟等；新写的计时用例提交前单独循环跑二十次以上。
7. **基准**（忽略的用例，不作门禁，M5）：一次冷的运行（新的运行时加一个 50 KB 左右的脚本）、热路径上的一个规则脚本、一个 10 MB 的二进制正文经 latin1 的往返、一个处理 JSON 的应答脚本。

每个任务结束的门禁不变：`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`。

## 14. 阶段 5 验收标准（对应需求文档第 7 节）

1. **脚本样本集（覆盖七种类型与主要 API）运行结果与预期一致**——第 13 节第 4 条全部通过；样本与预期逐个写进验收文档。
2. **模块样本叠加后的有效配置与快照一致**——第 13 节第 3 条的快照。
3. **`{{{参数}}}` 与 `%APPEND%` / `%INSERT%` 用例通过**——第 13 节第 3 条里的那几条。
4. **超时与并发限制生效**——第 13 节第 6 条。
5. 阶段 5 的需求逐句对照代码（照阶段 1、3、4 的做法），几个数照实写。
6. 三平台 CI 绿；没有证据的照实写，不写成通过。

社区的模块与脚本在三个平台的真实网络上原样运行，只能在手工验收里做（`docs/acceptance/phase5-manual.md`），没有做的照实写。

## 15. 风险

| 编号 | 风险 | 影响 | 应对 |
| ---- | ---- | ---- | ---- |
| A | QuickJS-NG 在 MSVC 上是"experimental"（rquickjs 的平台表），要 VS 2022 新一些的版本与 `<stdatomic.h>` | Windows 上编不过，或编出来行为不对 | M2 的第一个任务先在这台机器上编并跑冒烟样本；推送之后看 CI 三个平台；编不过就停下，交给所有者（Q1） |
| B | C 写的引擎的内存安全：第三方的脚本利用引擎的缺陷 | 在 rurge 的进程里执行任意代码 | 沙箱里没有文件与进程的接口；时限与内存上限；及时升级 rquickjs；下载到的文本只能用 URL 的脚本、不能开增强模式；所有者定（Q1、Q3） |
| C | 没有 `Intl`，`toLocaleString` 一类只有不按地区的写法 | 依赖它的脚本失败或输出不同 | 登记；样本集与手工验收里看常见的社区脚本 |
| D | 字节经 latin1 字符串往返，慢 | 大的二进制正文的脚本变慢 | M5 的基准量；Q2 |
| E | 热路径上的脚本：每次运行一个新的运行时，规则与 DNS 脚本与 cron 共用一个队列 | 规则脚本拖慢建连；慢的 cron 脚本占满工作线程时规则脚本超时、不匹配 | M2 量一次运行的开销、再定编译结果的复用（第 3.3 节）；并发上限可改；计数看得到排队 |
| F | 社区脚本依赖 WebView 才有的或手册没写的行为（完整的 `fetch`、`setInterval`、`Intl`、Node.js 的写法） | 原样运行失败 | 样本集与手工验收；差异登记 |
| G | 第三方代码的供应链：已安装的模块与脚本带着网络的能力，还能改 rurge 的状态（`$surge`） | 装了一个坏模块的后果 | `Reach`（第 5.7 节）、`policy-descriptor` 不收 `external`、开增强模式只给使用者自己的文本、启用要使用者打开；Q3 |
| H | 凭据在模块参数、`argument`、`$persistentStore`、脚本的日志里 | 经日志、API、`Debug` 出去 | 第 5.11、7.7、11、12 节 |
| I | Surge 改得快（11-12 的手册已写到 Mac 6.12.0） | 设计写完、手册又变 | 每个里程碑的细化设计重看用到的手册页；M5 重对一次发行说明 |
| J | 范围大（全局 API 的面最宽的一个阶段） | 迟迟没有可用的版本 | M1 交付时模块就有用；M2 交付时 cron 与事件脚本有用；M3 交付时 HTTP、规则与 DNS 脚本有用；WebAPI 是 P1，可以挪后 |
| K | 时间相关的用例（cron、时限、排队）在 CI 上不稳 | 门禁偶发变红 | 有界等待、注入的时钟、计时用例单独循环跑二十次以上（第 13 节第 6 条） |
| L | 所有者回答 Q1 之前不能下载 rquickjs | 要引擎的部分停在 M1 之后 | M1 不等；M2 里不要引擎的部分与 M3 的挂接可以先做；M1 做完时照常停一次，把 Q1 与推送一起交给所有者（第 1.4 节） |

## 16. 已决事项与开放问题

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| P5-D1 | JavaScript 引擎 | rquickjs 0.14.0，只开缺省特性；多三个新包，要下载，所有者回答 Q1 之前不加；所有者可以撤回（第 3.1、3.2、3.7 节，Q1） |
| P5-D2 | 里程碑与顺序 | 第 1.4 节：模块 → 脚本的运行时与调度 → HTTP、规则与 DNS 的挂接 → 其余的全局 API → 收尾与验收；M1 不等，M2 起等 Q1 |
| P5-D3 | 运行模型 | 每次运行一个新的 `Runtime` 与 `Context`；N 个普通的系统线程；一个先进先出的队列；宿主的调用经通道交给 tokio；编译结果的复用等 M2 量过再定，不复用运行时里的对象（第 3.3、7.1 节） |
| P5-D4 | 上限的缺省 | 并发 3、每次运行的内存 256 MiB，各有命令行参数与环境变量；时限从进队列算起，打断同步代码（第 7.2 ～ 7.4 节） |
| P5-D5 | 结局 | `$done` 只有第一次有效；超时、没有接住的异常、内存超限、缺失、开关关着都没有效果；没有挂着的事又没有 `$done` 时立刻结束（第 7.5 节） |
| P5-D6 | 字节 | 不写 `unsafe`：脚本到 Rust 经 latin1 的字符串（第 3.4 节，Q2） |
| P5-D7 | crate | 新的 `rurge-script` 只依赖 `rurge-config` 与第三方包；引擎实现它的宿主 trait；HTTP、规则、DNS 各定一个 trait、不依赖它（第 4 节） |
| P5-D8 | 模块的来源与名字 | 本地是 `-c` 那个文件的目录里的 `*.sgmodule`，已安装的在数据目录的 `modules/`，没有内部模块；名字取 `#!name`、否则文件名；同名的后一个不载入（第 5.2 节） |
| P5-D9 | 启用状态与参数值 | 数据目录里一个 rurge 专有的文件，只属主可读；新发现与新装的缺省不启用（第 5.3 节） |
| P5-D10 | 叠加 | 按名字的次序一个接一个叠；各节照 11-12 的手册；`[MITM]` 只叠四个键；带错误的模块整个不叠、给 `load-error`（第 5.5 节） |
| P5-D11 | 参数 | 载入之前代换声明了的占位，只做一遍；没有声明的原样留着并告警；值不许有换行；值当凭据，脱敏视图与诊断显示代换之前的文字（第 5.4、5.11 节） |
| P5-D12 | `Reach` | 本地模块 `Anywhere`、已安装的 `Nowhere`；下载到的文本里只能用 URL 的脚本，`$surge.setEnhancedModeEnabled` 不起作用（第 5.7、6.3、9.8 节，Q3） |
| P5-D13 | 模块的管理 | 经守护进程的 API，命令行是前端；更新立刻重新下载它的脚本与规则集；`rurge check --effective` 打印有效配置（第 5.8 ～ 5.10 节） |
| P5-D14 | `[Script]` 的解析 | 两种写法、15 个参数；不合的行告警并不认，不让载入失败；同名的后一行不认；引用不存在或类型不对的脚本名是错误（第 6.1、6.2 节） |
| P5-D15 | 脚本的来源 | 本机路径只在使用者自己的文本里、照 Profile 的目录解析；URL 是资源管理器的 `script` 资源；启动不等下载；缺失的脚本没有效果（第 6.3、6.4 节） |
| P5-D16 | HTTP 脚本的位置与结果 | 先求规则、再 Header Rewrite → URL Rewrite → Map Local → Body Rewrite → 请求脚本；改 `url` 照 `header` 的办法换目标、不重选策略、不改 `Host`；`headers` 的帧不一致给 502；直接答复不过应答一侧（第 8.1、8.2 节） |
| P5-D17 | HTTP 脚本的上限 | `max-size` 缺省 10 MB；请求超了终止连接，应答超了直通加备注；`-1` 两侧都只受 32 MB 的硬上限（第 8.1、8.2 节） |
| P5-D18 | `SCRIPT` 规则 | 注入的 trait；一次求值里按脚本名缓存；`processPath` 读进程槽；没有效果就不匹配；`pre-matching` 不起作用并告警（第 8.3 节） |
| P5-D19 | `dns` 脚本 | `[Host] script:` 经注入的 trait；四种结果与 `ttl`；`{}` 与没有效果回退（第 8.4 节） |
| P5-D20 | 事件与 cron | 四个事件何时触发（第 8.5 节）；cron 自己写，本机时区，跳过重叠，不补跑（第 3.5、8.6 节） |
| P5-D21 | `scripting` 开关 | 生效、持久化，缺省开；关着时什么脚本都不运行（第 10.1 节） |
| P5-D22 | 全局 API 的范围 | 第 9 节；`$notification.post` 进 rurge 自己的通知与 `notification` 事件，桌面显示在阶段 6；`$surge.logbook` 写日志；不提供 `setInterval` 与 Node.js 的东西 |
| P5-D23 | `$httpClient` | 不给策略时照规则选（Q4）；经 rurge 自己的出站；进请求记录；Cookie 每个脚本名一份、只在内存里；`policy-descriptor` 不收 `external`（第 9.5 节） |
| P5-D24 | 日志与凭据 | 脚本的输出进每个脚本的日志文件；rurge 的日志只写脚本名与结局；参数值、`argument`、存储的内容与 `$httpClient` 的头与正文不进日志（第 7.7、11、12 节） |
| P5-D25 | 测试 | 测试的脚本不离开回环；测试用的模块与脚本为测试而写；M2 的第一个任务先跑引擎的冒烟（第 13 节） |
| P5-D26 | 版本标识 | `$environment["surge-version"]` 与 `CORE_VERSION` 出自同一张表；`CORE_VERSION` 在 M5 照 FR-CFG-08 切到新编码（第 9.1 节，Q5） |

开放问题（留给项目所有者；本阶段按上表做，所有者的答复改变的部分在当时的里程碑里改）：

| 编号 | 问题 |
| ---- | ---- |
| Q1 | JavaScript 引擎用 rquickjs 0.14.0 同意吗？它多三个新包（`rquickjs`、`rquickjs-core`、`rquickjs-sys`，MIT），要编一份 C 的引擎（QuickJS-NG），QuickJS 在 MSVC 上被它的作者标成 experimental。否决了 V8（构建时下载预编译的库）与 Boa（没有按时间的中断与内存上限，最新版要 Rust 1.91）。同意的话，这三个包要从 crates.io 下载：本项目的会话不下载、不安装东西，要所有者允许下载或自己把它们取到本机；M2 等这一条的回答（第 1.4 节） |
| Q2 | 从类型化数组读出字节：照本设计经 latin1 的字符串（不写 `unsafe`，慢一些），还是给 `rurge-script` 一个只拷贝字节的 `unsafe` 例外（要改 `CLAUDE.md`「架构」里"只有 `rurge-platform` 放宽"那一条与 `unsafe_functions.rs` 的名单）？ |
| Q3 | 下载到的文本（已安装的模块、托管配置的副本、远程 include）里的 `[Script]`：照 Surge 让它们运行（本设计：只能用 URL 的脚本，沙箱里没有文件与进程的接口，`$surge.setEnhancedModeEnabled` 不起作用，启用模块要使用者自己打开），还是更严（例如要另外的许可）或更宽？这是"下载到的文本不因为被 include 而多出权力"（`CLAUDE.md`）第一次遇到"运行代码"。另有同类的一件：已安装的模块能改 `[General]` 的任何键（同托管配置的副本），包括 `http-api` 与监听的地址（`http-listen`、`socks5-listen`）——启用一个模块就是信任它这些设置；本设计照 Surge 不限制，要不要限制也归这一条 |
| Q4 | `$httpClient` 不给 `policy` 时：照规则选（本设计的临时做法），还是总走 `DIRECT`，或别的？手册没有写 |
| Q5 | 阶段 5 完成时 `CORE_VERSION` 照 FR-CFG-08 切到新编码、首个值 6009000（`surge-version` 随之是 `6.9.0`）同意吗？新编码说的是"与已实现功能对齐的 Surge Mac 版本"，而 11-12 的手册与发行说明已经到 Mac 6.11.0 / 6.12.0，阶段 1 ～ 4 还有没做完的（阶段 4 的 jq 与 `br`、`zstd` 等） |
| Q6 | 11-12 的手册里与阶段 5 无关的新内容（重对报告第 5 节：VLESS、Trust Tunnel 的 `client-random-auth-key`、`server-certificates`、抓包会话写到磁盘与开关抓包时关连接、`block-quic = adaptive` 的新判法、Temporary Avoidance、`log-file-size-limit`、WireGuard 与 Tailscale 的本机地址）各自要不要做、什么时候做？ |

另有几件仍归所有者、与本阶段相交、本阶段不动的：脱敏视图要不要换成只显示已知无害内容的视图（M8c 计划延后第 51 行）；阶段 4 的 Q1 ～ Q6（用户流量与凭据、重写节的头值、`[MITM] # 注释` 的节头、新包与 `webpki-roots` 的许可、CA 自动装进信任库、阶段栏）；NFR-01 的读数（阶段 3 / M5 计划延后第 4 行）。

## 17. 需同步的文档

| 文档 | 改动 | 时机 |
| ---- | ---- | ---- |
| `docs/requirements.md` | 3.2 节 `rurge-script` 一行的依赖与职责；FR-SCR-04 的阶段栏写成"5（`$httpAPI` `$input` 6；`$notification.post` 在桌面上的显示 6，阶段 5 设计第 2.2 节）"（第 2.2 节） | 随本文档 |
| `CLAUDE.md` | 「现在在哪里」记下阶段 5 开始、本文档与两份报告 | 随本文档 |
| `docs/README.md` | 本文档与两份报告各一项 | 随本文档 |
| `docs/surge-compatibility-matrix.md` | 1.5 节 L113、L115、L116 与模块的新写法（M1）；8.3 节 `http-request` 一行改 🟡（M3）；L896 的阶段格、重对报告第 6 节的十六处、第 2.3 节里登记的读法、各行的状态（各里程碑与 M5） | 各里程碑收尾 |
| `README.md`（中英） | 状态、特性表与路线图 | 各里程碑收尾 |
| `docs/api/phase5.md` | 新建：模块的端点、`/v1/scripting`、开关、记录的新字段、日志行 | M1 起 |
| `docs/acceptance/phase5-manual.md` | 新建：三个平台上常用的社区模块与脚本、模块的安装与更新、cron 与事件脚本在真实的网络变化上 | M1 起逐里程碑加 |
| `docs/acceptance/phase5-acceptance.md` | 新建：第 14 节逐条的证据与需求逐句对照代码的结果 | M5 |
| `docs/testing.md` | 新的测试约定：测试的脚本不离开回环、测试用的模块与脚本为测试而写、时间相关的用例的等法 | M1、M2 |
| `docs/status.md` | 阶段 5 各里程碑的一节；新包逐个写出（第 3.7 节） | 各里程碑收尾 |

## 18. 细化设计对本文的订正

各里程碑的细化设计改了本文正文意思的地方列在那份设计里，这里只指过去：

- M1（模块）：[`2026-11-12-phase5-m1-modules-design.md`](2026-11-12-phase5-m1-modules-design.md) 第 20 节，九条：第 5.4 节（一整行只有一个占位时，值能让它成为节头；声明了而没有值也没有缺省时代换成空串）、第 5.11 节与 P5-D11（参数值不进模块的端点、`Debug` 与诊断，作为配置的内容出现时同写在 Profile 里的值）、第 5.8 节（下载用 Profile 来源的客户端，不多一种 `ResourceKind`）、第 5.5 节（`[MITM]` 叠手册的五个键、模块里的 `FINAL` 不叠、`dry_build` 与 `mitm::check` 的错误不归给模块）、第 2.3 节第 3 条（已安装模块的缺省名字）、第 5.3 节（状态文件坏了不动）。
- M2（脚本的运行时与调度）：[`2026-11-13-phase5-m2-script-runtime-design.md`](2026-11-13-phase5-m2-script-runtime-design.md) 第 18 节，四条：第 1.4 节（M2 按要不要 JavaScript 引擎拆，M2a 不等 Q1）、第 4 节（cron 表达式的读法在 `rurge-config`，`rurge-script` 算下一次与时间表）、第 8.6 节（一小时多于 10 次是提示 `I0007`，不是告警）、第 6.1、7.7、9.3、9.4 节（写的 KB、MB 按 KiB、MiB 算）。
- M3（HTTP、规则与 DNS 的挂接）：[`2026-11-15-phase5-m3-script-hooks-design.md`](2026-11-15-phase5-m3-script-hooks-design.md) 第 17 节，第 1 ～ 6 条订正本文（第 7 条订正 M2 细化设计）：第 1.4 节（M3 按要不要 JavaScript 引擎拆，M3a 不等 Q1）、第 8.3 节与 P5-D18（带 `pre-matching` 的 `SCRIPT` 照旧是错误 `E0014`）、第 8.1 节（`full-header-mode` 的数组里同名的几行保留到达的次序，不同名字之间的次序不保留）、第 8.2 节与第 13 节第 5 条（应答脚本交回的帧与正文不合时换掉帧、备注一条，不给 502）、第 8.4 节（`always-real-ip` 的名字映射到脚本时增强模式的应答器不跑脚本）、第 7.7 节（`console.log` 的输出进备注每次至多 16 行）。
- M4（其余的全局 API）：[`2026-12-15-phase5-m4-global-apis-design.md`](2026-12-15-phase5-m4-global-apis-design.md) 第 16 节，三条订正本文：第 1.4 节（M4 按要不要 JavaScript 引擎拆，M4a 不等 Q1，M4b 在 M2b 之后）、第 9.5 节（照 2026-12-15 手册 Mac 6.12.0+，`$httpClient` 每次运行并发上限由 20 提高到 64，应答对象支持 `trailers`）、第 9.5 / 9.7 / 9.8 节（256 MB、128 MB、512 KB 按 MiB / KiB 算）。
