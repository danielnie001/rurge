# 阶段 5 / M2「脚本的运行时与调度」细化设计

| 项 | 内容 |
| -- | ---- |
| 日期 | 2026-11-13 |
| 状态 | 草案。已决事项（第 16 节 M2-D1 ～ D24）是在项目所有者"自己决定、继续做"的常设授权下定的，所有者可以改 |
| 上位设计 | [阶段 5 总设计](2026-11-12-phase5-scripting-modules-design.md) 第 1.4 节 M2 一行、第 3、4 节、第 6、7 节（P5-D3 ～ D5、D14、D15）、第 8.5 ～ 8.7 节（P5-D20）、第 9.1 ～ 9.4 节、第 10 节（P5-D21）、第 2.3 节第 11 ～ 18 条；本文第 18 节是对总设计正文的订正 |
| 对应需求 | FR-SCR-01、FR-SCR-02、FR-SCR-06、FR-SCR-07 的事件与 cron、FR-SCR-09，FR-SCR-04 的一部分（`$environment` `$script` `$argument` `$trigger` `$done` `console.log` `setTimeout` / `clearTimeout` `$persistentStore`） |
| 手册 | 2026-11-12 取的 `scripting/overview.html`、`scripting/api.html`、`scripting/cron.html`、`scripting/event.html`、`scripting/generic.html`，与总设计读的是同一份文本 |
| 代码 | 读的是 `aaf97ea`（阶段 5 / M1 做完的那一个提交） |
| 分支 | `phase5-m2`，从 `aaf97ea` 起 |
| 计划 | 两份：M2a 不要引擎的部分 → M2b 引擎与运行（第 15 节）。M2a 不等 Q1，先写、先做；M2b 等项目所有者回答总设计 Q1 再写。都由协调的会话逐个任务调 Pi 做、逐个任务评审 |

本文把总设计第 6、7 节与第 8.5 ～ 9.4 节已经定了的做法（两种写法与 15 个参数、名字、来源与 `Reach`、一次运行的过程、排队与时限、结局、事件与 cron、开关）落到类型、函数、文件与常数上，再定总设计留给 M2 的几件：两种写法怎样分、诊断码、cron 的细节、脚本文件的大小上限、`$persistentStore` 与日志文件的文件名、日志文件的大小与轮转、`surge-build` 与取不到语言和机型时的值、`setTimeout` 超限的结局、`GET /v1/scripting` 的形状。写本文时改了总设计正文意思的地方列在第 18 节。写计划与执行时对本文正文的订正在第 20 节，读正文之前先看它。

## 1. 范围与产出

### 1.1 为什么这样拆

总设计第 1.4 节建议 M2 拆成"M2a：`[Script]`、来源、一次运行、排队与上限、M2 的全局 → M2b：cron、事件、开关与 API、日志"。本文改成**按要不要 JavaScript 引擎拆**：rquickjs 的三个包要从 crates.io 下载，项目所有者回答 Q1 之前不能加（总设计第 1.4 节）；按总设计的拆法，M2a 的第一个任务就要引擎，两份计划都得等。按引擎拆，M2a 里的每一件都不碰引擎、不等 Q1 就能做；M2b 的第一个任务是冒烟（总设计第 13 节第 1 条），冒烟不过就停下交给所有者。这一处改的是总设计正文的意思，订正在第 18 节第 1 条。

M2a 也做"一次运行"里不属于引擎的那部分机器：队列、工作线程、从进队列算起的时限、排队时就超时的不运行、开关、只许一个在途、结局与 rurge 自己的日志、计数（第 9 节）。它们对任何引擎都一样，替身执行者就能测；Q1 的回答要是换了引擎，这部分不用重写。

### 1.2 M2a：不要引擎的部分

- `[Script]` 的切法与类型化：两种写法、15 个参数、名字与重复、不合的行（第 3、4 节）；从 `W0016` 的名单拿掉。
- cron 表达式的读法（`rurge-config`）、"下一次"的计算与时间表（`rurge-script`）（第 5 节）。
- 脚本的来源：本机路径的读入、大小与编码、`Reach`；资源管理器的 `script` 资源；`fromModule`（第 6 节）。
- 新 crate `rurge-script` 里不碰引擎的四块：`$persistentStore` 的存放（第 7 节）、脚本的日志文件（第 8 节）、运行器（第 9 节）、cron 的下一次与时间表（第 5.3、5.4 节）。
- `scripting` 开关生效与 `GET /v1/scripting`（第 10 节）。
- 新的诊断码（第 12 节）；`docs/api/phase5.md` 的 M2a 一节；兼容性清单的登记。

M2a 做完时**还没有任何脚本会运行**：运行器只有替身执行者，引擎也还没有接上 cron 的定时与事件。`GET /v1/scripting` 列得出认下来的脚本与它们的来源可不可用；开关读写得了、存得住，但关与开在 M2b 之前没有可见的差别。这些照实写进 `docs/status.md`。

### 1.3 M2b：引擎与运行（等 Q1）

- 冒烟：加 rquickjs 0.14.0，在这台机器上编，跑五条硬要求（第 11.1 节）。
- 执行者：每次运行一个新的 `Runtime` 与 `Context`、内存与栈的上限、打断、事件循环、结局（第 11.2 节）。
- M2 的全局：`$environment`、`$script`、`$argument`、`$trigger`（从不设）、`$done`、`console.log`、`setTimeout` / `clearTimeout`、`$persistentStore`，与 `cron`、`event` 的输入（第 11.3、11.4 节）。
- 引擎的接线：运行器归引擎持有、`--script-concurrency` 与 `--script-memory-limit`、三个事件、cron 的定时随配置原子切换、`debug` 的重读、`GET /v1/scripting` 的计数（第 11.5 节）。
- 端到端与收尾。

### 1.4 不在 M2 的

`http-request` / `http-response` / `rule` / `dns` 的挂接与 `SCRIPT` 规则、`[Host] script:` 的名字检查（M3）；字节的 latin1 往返（总设计第 3.4 节；`binary-body-mode` 在 M3 才第一次用到它，跟着 M3 做）；`$httpClient`、`$network`、`$utils`、`$surge`、`$notification` 与 `notification` 事件、WebAPI 子集（M4）；`POST /v1/scripting/evaluate`、`POST /v1/scripting/cron/evaluate`、手动与面板的触发、`generic` 的任何触发（阶段 6）。

## 2. 现状（`aaf97ea`）

- `[Script]` 在"解析了但不生效"的名单里（`crates/rurge-config/src/deferred.rs` 的 `DEFERRED`），载入时给一条 `W0016`（`W_DEFERRED_SECTION`，`crates/rurge-config/src/config.rs` 约第 1061 ～ 1078 行）。`config.rs` 里有三条用例靠 `[Script]` 引出 `W0016`：`a_load_gives_each_diagnostic_the_hint_of_its_code`（约第 2309 行）、`warnings`（约第 2758 行，数 `W0016` 是 1 条）、`an_ssid_setting_section_is_read_and_no_longer_inactive`（约第 6661 行，期望的消息里有 `[Script]`）。语料库 `tests/corpus/valid/kitchen-sink.conf` 与 M1a 的模块例子 `tests/modules/script-and-rules/` 里有 `[Script]`，它们的快照（`corpus__corpus__kitchen-sink.snap` 的 `deferred` 与 `W0016` 一行，`modules__modules__script-and-rules.snap` 的 `W0016` 一行）也记着它；凭据用例 `crates/rurge-config/tests/secrets.rs` 里有一行现代形式的 `[Script]`（`argument=cookie=…`）。文本层把它当行式节（`crates/rurge-config/src/text/mod.rs` 的 `ORDERED_SECTIONS`），模块叠加把它放在最前（`crates/rurge-config/src/module/overlay.rs` 的 `Treatment::Front`）。
- `SCRIPT` 规则解析成 `RuleKind::Script(String)`、在 `INACTIVE_RULE_TYPES` 里（`crates/rurge/src/capabilities.rs`）；`[Host]` 的 `script:` 解析成 `HostValue::Script(String)`、给 `W0027`。两者在 M2 不动（M3）。
- `GET /v1/scripting` 答 `{"scripts": []}`（`crates/rurge-api/src/routes/misc.rs`，不读状态）；`GET /v1/features/scripting` 答 `{"enabled": false}`，`POST` 答 501（`crates/rurge-api/src/routes/features.rs`）；`state.json` 第 2 版里已有 `scripting: Option<bool>`（`crates/rurge-engine/src/state.rs`），从没有写过。
- 资源管理器的种类（`crates/rurge-net/src/resource/mod.rs` 的 `ResourceKind`）没有 `Script`；外部资源列表的类型名在 `crates/rurge-engine/src/external_resources.rs` 的 `type_name`。Map Local 的 URL 数据是现成的样子：引擎在 `crates/rurge-engine/src/runtime.rs` 的 `build_rewrite` 里登记 `ResourceKind::MapLocal`，标签 `map local data {key 的前 8 位} ({origin})`。
- 脱敏：`crates/rurge-config/src/redact.rs` 的 `SECRET_PARAMS` 里已有 `argument`（注释说的就是 `[Script]` 一行的 `argument`），用例里有现代形式的一行。
- 没有 `rurge-script` 这个 crate。`chrono` 0.4.45 在锁文件里，只是 `russh-util` 在 wasm32 上的依赖；在会话的草稿区里试过：只开 `clock` 与 `std` 的 `chrono` 用 `--offline` 在这台机器上编得过、`Local` 取得到本机的时区，它要的 37 个包全在工作区的锁文件里、版本相同（Linux 与 macOS 上要的几个只有 CI 编）。

## 3. `[Script]` 的一行（M2-D1 ～ D6）

### 3.1 两种写法怎样分（M2-D1）

手册：现代形式 `名字 = key=value, …`；旧形式 `<类型> <值> <参数>`，例如 `http-response ^http://example.com script-path=x.js,requires-body=true`。两种写法里都有 `=`，名字里又允许有空格，所以按下面的次序认，第一条成立的就是：

1. 照别的定义行（`crates/rurge-config/src/value.rs` 的 `split_definition`）在第一个 `=` 处切成左右两半；没有 `=` 或左半是空的：这一行不认（第 3.4 节）。
2. 左半（去掉首尾空白）里没有空白：**现代形式**，名字就是左半。
3. 左半里有空白，而这一行的第一个词（到第一个空白为止）按 ASCII 不分大小写是七种类型之一：试着照**旧形式**读——第一个词是类型；跳过空白，下一个词是值（可以整个包在 `"` 里，引号里能有空格，`cron` 的表达式就要这样写）；再跳过空白，余下的是参数，照现代形式右半的读法切。余下的是空的、或它的第一项是 `key=value` 而 `key` 不空且不带空白，旧形式成立。
4. 否则是**现代形式**，名字是左半（名字里有空格，例如 `My Script = type=cron,…`；又例如 `cron job = type=cron,…`：第 3 步试旧形式时余下的是 `= type=cron,…`，第一项的键是空的，不成立）。

旧形式的值按类型落到参数上：`http-request` / `http-response` 落到 `pattern`，`cron` 落到 `cronexp`，`event` 落到 `event-name`，`rule` / `dns` / `generic` 是名字（手册）。旧形式里参数又写了同一个键的，以值为准（值写在前面，同下面"同一个键写了两次取第一个"），不另告警。

### 3.2 15 个参数（M2-D2）

参数照现代形式右半的读法切（`value.rs` 的 `split_fields`：引号只在一项的开头或第一个 `=` 之后打开、括号里的逗号不切），键按 ASCII 不分大小写。

| 参数 | 取值 | 缺省 | 用于 | 读不出 |
| ---- | ---- | ---- | ---- | ------ |
| `type` | 七种之一，ASCII 不分大小写 | `generic` | 全部 | 不认这一行（`W0050`） |
| `script-path` | 本机路径或 HTTP(S) URL（第 6 节） | 必填 | 全部 | 缺了不认这一行（`W0050`）；`http://` / `https://` 开头而 URL 读不出的，不认（`W0012`） |
| `script-update-interval` | 整数秒 | 86400 | URL 的脚本 | 不认（`W0012`） |
| `timeout` | 正的整数秒 | 5 | 全部 | 不认（`W0012`） |
| `argument` | 任意文字 | 没有 | 全部 | — |
| `engine` | `auto`、`jsc`、`webview` | `auto` | 全部 | 不认（`W0012`）；三种都接受、不区分（FR-SCR-01） |
| `debug` | 布尔 | `false` | 全部 | 不认（`W0012`） |
| `pattern` | 正则（`fancy-regex`，P4-D14） | — | `http-*` 必填 | 缺了不认（`W0050`）；编不过不认（`W0012`） |
| `requires-body` | 布尔 | `false` | `http-*` | 不认（`W0012`） |
| `max-size` | 整数字节，`-1` 表示只受硬上限（M3） | 10485760 | `http-*` | 不认（`W0012`） |
| `binary-body-mode` | 布尔 | `false` | `http-*` | 不认（`W0012`） |
| `full-header-mode` | 布尔 | `false` | `http-*` | 不认（`W0012`） |
| `cronexp` | cron 表达式（第 5.1 节） | — | `cron` 必填 | 缺了不认（`W0050`）；读不出不认（`W0012`） |
| `event-name` | `engine-started`、`profile-reloaded`、`network-changed`、`notification` | 没有：永不运行（手册） | `event` | 不是这四个之一的不认（`W0012`） |
| `wake-system` | 布尔 | `false` | `cron` | 不认（`W0012`）；接受、没有效果，不告警（同 Surge Mac） |

- 布尔照现有参数的读法（`value.rs` 的 `ParamMap::bool`）。`timeout` 用 `ParamMap::u32`，0 不收；`script-update-interval` 照 `RULE-SET` 的 `update-interval` 读成 `i64`（`crates/rurge-config/src/rule.rs`），0 与负数照资源管理器已有的处理（`crates/rurge-net/src/resource/mod.rs`）；`max-size` 读成 `i64`，只收 `-1` 与非负数。
- 不认识的键：`W0001`、忽略这一项，这一行照常。消息照 `[Map Local]` 的写法（`crates/rurge-config/src/rewrite.rs` 的 `MAP_UNKNOWN_KEY` 与 `MAP_UNKNOWN_KEY_UNNAMED`）：键是普通的名字（`crates/rurge-config/src/spec/reader.rs` 的 `is_plain_name`）时是 ``[Script] `{name}`: unknown parameter `{key}` ignored``，否则是 ``[Script] `{name}`: unknown parameter ignored``。没有 `=` 的项（例如 `argument` 的值没加引号、逗号之后的那一段）也用后一句：它可能是 `argument` 的值的一部分，消息里不写它。
- 用在不适用的类型上（例如 `cron` 写了 `pattern`、`rule` 写了 `cronexp`）：`W0028`、忽略这一项，不再读它的值，所以一个参数至多一条诊断（`CLAUDE.md`「诊断」里 `ParamReader::has_unrejected` 的同一个原则；`ParamReader` 是策略行用的，`[Script]` 不用它）。消息照策略行的写法：``[Script] `{name}`: `{param}` does not apply to `{type}` scripts; ignored``。`script-update-interval` 写在本机路径的脚本上同样 `W0028`：``[Script] `{name}`: `script-update-interval` does not apply to a local script; ignored``。
- 同一个键写了两次：照 `ParamMap` 现有的做法取第一个（`ParamMap::get`），不另告警。
- `max-size` 在 M2 只读进类型里，M3 才用。

### 3.3 名字与重复（M2-D3）

- 现代形式的名字是左半；旧形式里 `rule` / `dns` / `generic` 的名字是值，别的类型取 `script-path` 的最后一段：URL 取路径（不含查询与片段）里最后一个 `/` 之后的部分，本机路径取文件名；取出来是空的（例如 URL 以 `/` 结尾）不认这一行（`W0050`）。
- 名字区分大小写（同策略名）。同名的第二行不认、给 `W0051`；比较在叠加之后的整节上做，模块的行在最前（总设计第 5.5 节），所以模块定义的同名脚本盖过 Profile 的。
- 名字不许有换行与 NUL（文本层已经保证）；别的字符都收，日志文件的文件名另有办法（第 8 节）。

### 3.4 不合的行（M2-D4）

照兼容性原则只告警、不让载入失败（总设计 P5-D14）。不认的行不进 `Config::scripts`，`GET /v1/scripting` 不列。告警的消息开头是 `[Script] `，认得出名字的带上名字：

| 情形 | 码 | 消息（英文，照抄进计划） |
| ---- | -- | ------------------------ |
| 没有 `=`、名字是空的、旧形式的名字取出来是空的 | `W0050` | ``[Script]: the line has no script name; the line is ignored`` |
| 缺 `script-path` | `W0050` | ``[Script] `{name}`: `script-path` is required; the line is ignored`` |
| 不认识的 `type` | `W0050` | ``[Script] `{name}`: unknown script type `{value}`; the line is ignored`` |
| `http-*` 缺 `pattern`、`cron` 缺 `cronexp` | `W0050` | ``[Script] `{name}`: `{param}` is required for a `{type}` script; the line is ignored`` |
| 一个参数的值读不出 | `W0012` | ``[Script] `{name}`: invalid `{param}`: {reason}; the line is ignored`` |
| 同名的第二行 | `W0051` | ``[Script] `{name}`: a script of this name is already defined; the line is ignored`` |

`{reason}` 是各读法自己的说明（例如 cron 的第 5.1 节、正则编译的错误文字）。值本身不进消息：`argument` 从不进，别的参数的值也不写（脱敏只遮 `argument`，消息里不复述值最稳）。

### 3.5 切法与脱敏（M2-D5）

- 现代形式的右半与旧形式的参数部分用的是 `value.rs` 现有的 `split_fields`，不改它。旧形式的"第一个词、值、余下"是新的切法，写在 `[Script]` 的读法里（`crates/rurge-config/src/script.rs`，第 4 节）。
- `CLAUDE.md`「一行怎样拆成各项」：解析器与脱敏的读法在同一个提交里一起改。`redact.rs` 在 `aaf97ea` 上对旧形式的一行是怎样读的，照代码推（第一个 `=` 之前的整段当作键，之后的当作定义）：`argument=` 作为定义里的一项照样被遮。所以第一个任务先写凭据的用例（`crates/rurge-config/tests/secrets.rs`）——两种写法、`argument` 的值带逗号与引号、旧形式的值里带 `=`——看它们在现有的 `redact.rs` 上是不是都遮住；有没遮住的，`redact.rs` 与 `[Script]` 的读法在同一个提交里改。
- `argument` 的值在类型里是 `Secret<String>`（`crates/rurge-config/src/spec/secret.rs`），`Debug` 不显示它。

### 3.6 `[Script]` 从 `W0016` 的名单拿掉（M2-D6）

`DEFERRED` 去掉 `Script`；`[Panel]` 留着（阶段 6）。`W0016` 的消息里不再有 `[Script]`：第 2 节列的三条用例改用 `[Panel]` 引出 `W0016`（它们要的仍是"有 `W0016`"）；两份快照随之改（总设计第 11 节）：语料库的 `deferred` 少了 `Script`、`W0016` 一行少了 `[Script]`、多出四条 `W0052`（四个脚本文件都不在），模块例子的快照少了 `W0016` 一行、多出两条 `W0052`。`W0052` 的消息只带写的 `script-path`（第 6.1 节），所以快照在三个平台上相同。模块的叠加不变（`[Script]` 仍是 `Treatment::Front`）。

## 4. 类型（`rurge-config`）

新文件 `crates/rurge-config/src/script.rs`（`pub mod script;`）与 `crates/rurge-config/src/cron.rs`（`pub mod cron;`，第 5.1 节）。`Config` 多一个字段 `pub scripts: Vec<Script>`，按叠加之后 `[Script]` 一节里的次序（事件的排队次序就是它，第 11.5 节）。

```rust
pub struct Script {
    pub name: String,
    pub kind: ScriptKind,
    pub source: ScriptSource,
    pub timeout: Duration,                    // 秒，缺省 5
    pub argument: Option<Secret<String>>,
    pub debug: bool,
    pub span: Span,                           // 这一行的位置；来处（模块）从它取
}

pub enum ScriptKind {
    HttpRequest(HttpScript),
    HttpResponse(HttpScript),
    Rule,
    Dns,
    Event(Option<EventName>),                 // None：没有 event-name，永不运行
    Cron(CronSpec),
    Generic,
}

pub struct HttpScript {
    pub pattern: Pattern,                     // crates/rurge-config/src/rule.rs 的 Pattern
    pub requires_body: bool,
    pub max_size: MaxSize,                    // Bytes(u64) | Unlimited（-1）
    pub binary_body_mode: bool,
    pub full_header_mode: bool,
}

pub enum EventName { EngineStarted, ProfileReloaded, NetworkChanged, Notification }

pub enum ScriptSource {
    Local { path: PathBuf, text: Result<ScriptText, Missing> },
    Remote { url: Url, update_interval: i64 },   // 秒；缺省 86400
}

pub struct ScriptText(Arc<str>);              // Debug 只显示长度：ScriptText(<n> bytes)
pub enum Missing { NotFound, Unreadable(String), TooLarge, NotUtf8 }
```

- 派生同 `Config` 的其余字段（`Clone, Debug, PartialEq, Eq`）；`ScriptText` 与 `ScriptSource` 手写 `Debug`（第 13 节）。`Unreadable` 里的文字是系统的错误说明，不带文件的内容。
- 每个类型的 `type` 名（`http-request` 等，`GET /v1/scripting` 与日志要用）由 `ScriptKind::name()` 给出，一处定义。
- 在 `config.rs` 的 `finish` 里、`[Map Local]` 之后读 `[Script]`：`script::parse(profile.section("Script")…active_entries(), base_dir, &mut diags)`，照 `rewrite::parse_map_local` 的样子（`base_dir` 就是相对路径的起点，第 6.1 节）。
- `ConfigSummary` 不加字段。

## 5. cron（M2-D7 ～ D9）

### 5.1 表达式的读法（`rurge-config`，M2-D7）

读法放在 `rurge-config`（`crates/rurge-config/src/cron.rs`），因为读不出的 `cronexp` 要在载入时报（总设计第 6.1 节），而 `rurge-config` 不依赖 `rurge-script`；"下一次"的计算要本机的时区，放在 `rurge-script`（第 5.3 节）。这改了总设计第 4 节 `rurge-script` 一行"cron 的表达式与时间表"的分工，订正在第 18 节第 2 条。

```rust
pub struct CronSpec {
    pub source: String,        // 写的样子，去掉首尾空白（$cronexp 与 GET /v1/scripting 用它）
    pub seconds: u64,          // 第 0 ～ 59 位；五段的表达式只有第 0 位
    pub minutes: u64,          // 0 ～ 59
    pub hours: u32,            // 0 ～ 23
    pub days: u32,             // 第 1 ～ 31 位
    pub months: u16,           // 第 1 ～ 12 位
    pub weekdays: u8,          // 第 0 ～ 6 位，0 是星期日
    pub any_day: bool,         // 日一段以 `*` 开头
    pub any_weekday: bool,     // 周一段以 `*` 开头
}
pub fn parse(text: &str) -> Result<CronSpec, String>;   // Err 是第 3.4 节的 {reason}
```

- 段由一个或多个空格、制表符分开；**五段**（分、时、日、月、周）或**六段**（前加秒）（手册）。别的段数：``expected 5 or 6 fields, found {n}``。
- 每段是逗号分开的项；每项是 `*`、一个数、`a-b`，后面可以跟 `/n`（`n` ≥ 1）。`*/n` 从这一段的最小值起每 `n` 个取一个，`a-b/n` 在区间里每 `n` 个取一个；**`a/n` 当作 `a-最大值/n`**（Quartz 等的读法；有的实现把它读成只有 `a`，手册没有写；照前一种读，登记）。
- 范围：秒与分 0 ～ 59、时 0 ～ 23、日 1 ～ 31、月 1 ～ 12、周 0 ～ 7（0 与 7 都是星期日）。月份 `jan` ～ `dec` 与星期 `sun` ～ `sat` 的英文缩写不分大小写，能用在区间里（`mon-fri`）。超出范围、`a > b`、空的项、`n` 为 0 或不是数：读不出，`{reason}` 说是哪一段、哪一项（``invalid {field} field `{item}` ``，`{field}` 是 `second`、`minute`、`hour`、`day`、`month`、`weekday`）。
- **日与周**（Vixie cron 的读法，总设计第 3.5 节）：两段都不以 `*` 开头时满足其一就算，否则两段都要满足（以 `*` 开头的段本来就是全部）。
- 一个永远不会到的表达式（例如 `0 0 31 2 *`）读得出：它的下一次总是没有（第 5.3 节），载入时不告警。

### 5.2 一小时多于 10 次（M2-D8）

手册说一小时多于 10 次的 cron 脚本给"耗电"的告警。rurge 跑在桌面与服务器上，这不是问题，所以是一条**提示**（`I0007`）而不是告警——`rurge check --strict` 不因为一个每秒的 cron 而失败。算法：`seconds` 里置位的个数 × `minutes` 里置位的个数 > 10 就给（时、日、月、周只决定哪些小时里会跑，不改一个小时里跑几次）。消息：``[Script] `{name}`: `cronexp` fires more than 10 times an hour``。

### 5.3 下一次（`rurge-script`，M2-D9）

```rust
pub fn next_after<Tz: chrono::TimeZone>(spec: &CronSpec, after: DateTime<Utc>, zone: &Tz) -> Option<DateTime<Utc>>;
```

- 在本地的墙上时间里往后找：从 `after` 的本地时间的下一秒（六段）或下一分钟的第 0 秒（五段）起，按月 → 日 → 时 → 分 → 秒逐段跳到下一个满足的值，不逐秒试。
- 每个满足的本地时间交给 `zone.from_local_datetime`：`None`（夏令时开始时跳过的那一段）**跳过**；`Single(t)` 且 `t > after` 就是它；`Ambiguous(早, 晚)`（夏令时结束时出现两次的那一段）**只认早的那一个**——`早 > after` 就是它，否则跳过。所以每个本地时间至多跑一次：重复的那一小时里第二遍不跑，每 5 分钟一次这样的表达式在那一小时里停下（总设计第 2.3 节第 16 条；登记，第 17 节）。
- 最多往后找 9 年（2 月 29 日加上日与周的组合，最长的间隔在两个闰年之间跨过 2100 年，8 年）；找不到就是 `None`，这个脚本不会定时运行（M2b 在 DEBUG 写一行）。
- 生产用 `chrono::Local`；用例给自己写的 `TimeZone`（两次切换的固定规则）测夏令时的两种情形（总设计第 13 节第 2 条）。
- **错过的不补跑**：每次从当前的时间算下一次（总设计第 3.5 节），见第 5.4 节。

### 5.4 时间表（`rurge-script`，M2-D9）

```rust
pub struct Schedule<Tz: chrono::TimeZone> { … }
impl<Tz: chrono::TimeZone> Schedule<Tz> {
    pub fn new(entries: Vec<(Arc<str>, CronSpec)>, now: DateTime<Utc>, zone: Tz) -> Self;
    pub fn next_wake(&self) -> Option<DateTime<Utc>>;
    pub fn due(&mut self, now: DateTime<Utc>) -> Due;
}
pub struct Due { pub run: Vec<Arc<str>>, pub late: Vec<Arc<str>> }
```

- `new`：每一项的下一次是 `next_after(spec, now, zone)`。`entries` 按 `Config::scripts` 里 cron 脚本的次序。
- `due(now)`：下一次不晚于 `now` 的项，按 `entries` 的次序；`now` 减去下一次不超过 **60 秒**的进 `run`，更晚的进 `late`（机器睡过、墙上的时钟往前跳：错过的不补跑）；这些项的下一次从 `now` 重新算。
- `next_wake`：各项下一次里最早的；全是 `None` 时是 `None`。
- 它是纯的：不读时钟、不起线程，当前的时间由调用方给，用例给固定的时刻。M2b 的驱动（第 11.5 节）每次至多睡 60 秒再看墙上的时钟，时钟被往回调时不会睡过头太久；`late` 的每一项 DEBUG 一行。
- 重载时用新配置的 cron 脚本、从当时的时间建一个新的时间表（总设计第 7.6 节）。

`chrono` 成为 `rurge-script` 的直接依赖：`[workspace.dependencies]` 加 `chrono = { version = "0.4.45", default-features = false, features = ["clock", "std"] }`，`rurge-script` 写 `chrono.workspace = true`。草稿区的试验说明锁文件不多一个包（第 2 节）；第一个用到它的任务核对 `Cargo.lock` 的改动只有 `rurge-script` 一项里多出 `chrono`，并核对它没有给工作区里已经在编的共用依赖（例如 `windows-core`）加新的特性——加了会换哈希、几乎全部重编（`CLAUDE.md`「这台开发机」），先看剩余空间。

## 6. 脚本的来源（M2-D10 ～ D12）

### 6.1 本机路径（M2-D10）

- `script-path` 以 `http://` 或 `https://`（ASCII 不分大小写）开头的是 URL（第 6.2 节），别的都是本机路径（`file://` 也是，它会读不到、成为缺失）。
- **`Reach`**：本机路径只在 `Reach::Anywhere` 的行里认（`Origin::reach()`：主 Profile、本地 include、本地模块）。`crates/rurge-config/src/reach.rs` 多一个 `script_refusal()`，与已有的四个并列；`ManagedCopy` 与 `Nowhere` 的行给 `W0033`、不认这一行：

  | `Reach` | 消息 | 提示 |
  | ------- | ---- | ---- |
  | `ManagedCopy` | ``[Script] `{name}`: the downloaded copy of a managed profile cannot run a local script; the line is ignored`` | ``give `script-path` a URL instead`` |
  | `Nowhere` | ``[Script] `{name}`: a downloaded file cannot run a local script; the line is ignored`` | ``write the line in the local profile to run a local script`` |

  下载到的文本里相对的路径同样拒绝，不照下载的地址解析成 URL（总设计第 2.3 节第 11 条）。
- 相对路径照 `base_dir`（`-c` 那个文件所在的目录，`finish` 已经拿它作起点）解析；本地模块就在这个目录里，所以模块里的相对路径也照它（总设计第 6.3 节）。
- **载入时读**（`rurge check` 因此报得出缺失）：先看文件的大小，超过 **16 MiB** 不读（`TooLarge`）；读出来去掉开头的一个 BOM，再按严格的 UTF-8 解（`NotUtf8`）；文件不在是 `NotFound`，别的读错是 `Unreadable(系统的说明)`。缺失的脚本这一行照样认（`GET /v1/scripting` 列它、标成不可用），每种缺失给一条 `W0052`：

  ``[Script] `{name}`: the script `{path}` cannot be used: {why}; it has no effect until it can``

  `{path}` 是这一行写的 `script-path`（去掉首尾空白），不是解析之后的路径：消息与快照在各台机器上相同，相对的路径从哪里算由提示说（第 12 节）。`{why}` 是 `it does not exist`、`it is larger than 16 MiB`、`it is not UTF-8`、`{系统的说明}`。每次载入（启动、重载、`rurge check`）都读一遍，运行时不重复告警（总设计第 6.4 节）。
- 16 MiB 的上限（总设计第 2.3 节第 12 条留给 M2）：社区里打包过的脚本一两 MB，16 MiB 足够；每次运行要把它整个交给引擎编译，再大就是另一类东西了。

### 6.2 URL 与资源管理器的 `script`（M2-D11）

- `Url::parse` 读不出：`W0012`、不认这一行。URL 里的用户名与密码照资源管理器已有的做法用、不显示（`crates/rurge-net/src/resource/mod.rs` 的 `ResourceStatus::shown`：有标签就是标签，没有就是去掉用户名与密码、留着路径与查询的 URL）。
- `crates/rurge-net/src/resource/mod.rs` 的 `ResourceKind` 多一个 `Script`；外部资源列表的类型名是 `script`（`crates/rurge-engine/src/external_resources.rs` 的 `type_name`，手册 HTTP API 的资源类型里本来就有它）；它不是规则集，同一个文件的 `set_kind` 对它交回 `None`（那条用例列的种类加上它）。
- 引擎在建运行时的地方（`crates/rurge-engine/src/runtime.rs`，与 `build_rewrite` 登记 Map Local 的 URL 数据同一处的样子）为每个 URL 的脚本登记一个资源：`ResourceSpec { source: Url(url), update_interval: Some(script-update-interval), kind: Script }`，标签 `script {key 的前 8 位} ({origin})`（同 Map Local 的标签只显示源站：脚本的 URL 常把令牌放在查询里）。几行脚本用同一个 URL 时是同一个资源，间隔照 `merge_interval` 已有的规矩合并。
- 用 `get_checked` 登记，`Check` 是 `script::check_text`：去掉 BOM 之后是严格的 UTF-8、不超过 16 MiB。不合格的下载照资源管理器已有的做法记为失败、留着上一份好的副本。
- **启动不等下载**：还没有可用副本的 URL 脚本就是缺失（运行时的结局在第 9.4 节）；资源管理器自己的失败日志照旧，`GET /v1/scripting` 标成不可用。M2a 里没有运行，所以 M2a 只登记与列出；M2b 运行时从资源的 `current()` 取文字。

### 6.3 `fromModule` 与模块的更新（M2-D12）

M1a 的 `Config::url_uses`（`crates/rurge-config/src/config.rs`，按规则、`[Host]`、内联规则集、Map Local 的次序收集 URL 与那一行的位置；`crates/rurge-engine/src/external_resources.rs` 照它算 `fromModule`）在 Map Local 之后加上 `[Script]` 里的 URL 与 `Script::span`，按 `Config::scripts` 的次序；它的用例 `url_uses_follows_the_order_of_design_13` 随之加一项。于是 URL 的脚本在 `GET /v1/external_resources` 里带 `fromModule`，M1b 的"更新模块时只刷新它引用的资源"（`POST /v1/rurge/modules/update`）也就刷新它引用的脚本——总设计第 2.3 节第 10 条"更新时立刻重新下载它引用的脚本与规则集"由此对上。

## 7. `$persistentStore` 的存放（`rurge-script`，M2-D13、D14）

### 7.1 键与身份（M2-D13）

- 给了键：键要是一个"不带路径分隔符的名字"（手册）——空的、带 `/`、`\` 或 NUL 的、恰好是 `.` 或 `..` 的不收：写返回 `false`、读返回 `null`。别的都收，大小写有别。任何脚本给出同一个键就读写同一项（手册的语义，脚本之间不隔离）。
- 省略键：同一个 `script-path`（这一行写的样子，去掉首尾空白）的脚本共用一项（手册）。
- 一项的**身份**是 `key:` 加键，或 `path:` 加 `script-path`；两种身份的前缀不同，所以一个叫 `path:x` 的键与省略键的脚本不会撞上。

### 7.2 文件（M2-D14）

- 目录：数据目录下的 `scripts/store/`，第一次写时建；每项一个文件，文件里就是值本身的 UTF-8（手册：Mac 写在一个目录里、可以直接改）。
- **文件名** = 可读的部分 + `-` + 身份的 SHA-256 的前 8 个字节（16 个小写十六进制数字）：可读的部分是键，或 `script-path` 的最后一段（同第 3.3 节的取法），ASCII 的字母、数字、`-`、`_` 之外的字符都换成 `_`，至多 48 个字符，空的写 `_`。所以：大小写不同的两个键文件名也不同（哈希不同），不分大小写的文件系统上不撞；可读的部分之后总接着 `-` 与哈希，文件名（去掉后缀）不会恰好是 Windows 的保留名（`CON`、`NUL`、`COM1` 等），也不以点或空格结尾；使用者认得出是哪一项。`sha2` 已是工作区的依赖。
- **写**：值不是字符串时（M2b 的绑定里）写返回 `false`；`null` 删除这一项的文件（不在也算成功）；值超过 **32 MiB**（手册的 Mac 上限，按 MiB 算）写返回 `false`。写法同 `crates/rurge-dns/src/fakeip/file.rs`：先写同目录里的临时文件（名字带进程号与一个递增的数，几个工作线程同时写同一项也不会写到同一个临时文件），再改名替换；Unix 上文件 `0o600`、目录 `0o700`（存的常是令牌与 Cookie）。后写的赢。写失败返回 `false`、在 rurge 的日志写一行 DEBUG（只写身份的哈希与系统的说明，不写键与值）。
- **读**：文件不在、超过 32 MiB（使用者直接改大了）、不是 UTF-8 都返回 `null`；后两种 DEBUG 一行。
- 读写都在工作线程上同步做（工作线程是普通的系统线程，第 9.2 节）。
- 接口：`Store::open(dir: PathBuf) -> Store`、`Store::read(&self, id: &Identity) -> Option<String>`、`Store::write(&self, id: &Identity, value: Option<&str>) -> bool`、`Identity::key(&str) -> Option<Identity>`（键不合规时 `None`）、`Identity::path(&str) -> Identity`。

## 8. 脚本的日志文件（`rurge-script`，M2-D15）

- 目录：数据目录下的 `scripts/logs/`；每个脚本一个文件，文件名照第 7.2 节的办法由身份 `name:` 加脚本名得来，后缀 `.log`。
- 一条记录（一次 `console.log`、一次没有接住的异常的消息与栈）写成 `[{sessionID}] {文字}` 加一个换行；文字里的换行照原样留着。一条记录至多 **512 KiB**（手册写 512 KB），超了在字符的边界上截断、后接 ` [truncated]`。
- 文件写到 **2 MiB** 时改名成同名加 `.1`（替换上一个 `.1`）、再开一个新的；所以每个脚本至多 4 MiB。
- 脚本会把令牌写进自己的日志：Unix 上文件 `0o600`、目录 `0o700`，同第 7.2 节。
- 写失败：每个脚本名在一个进程里 WARN 一次（``cannot write the log of script `{name}`: {error}``），之后只 DEBUG。
- 写日志在工作线程上同步做；同一个脚本几次运行同时写，靠每个文件一把锁排开，一条记录不会被另一条插进来。
- 接口：`Logs::open(dir: PathBuf) -> Logs`、`Logs::write(&self, name: &str, session: &str, text: &str)`。M2a 只有这一层与它的用例；`console.log` 与异常在 M2b 接上。

## 9. 运行器（`rurge-script`，M2-D16 ～ D19）

### 9.1 接口（M2-D16）

```rust
pub trait Executor<J>: Send + Sync + 'static {
    /// 跑一次，直到结局。`ctl.interrupted()` 变真之后尽快返回。
    fn run(&self, job: &J, ctl: &RunControl) -> Outcome;
}

pub struct Submission<J> {
    pub name: Arc<str>,          // 脚本名：计数、只许一个在途、日志都按它
    pub kind: &'static str,      // ScriptKind::name()，只进日志
    pub timeout: Duration,
    pub job: J,                  // 执行者要的东西；M2a 的用例是替身，M2b 是 ScriptJob
}

pub enum Outcome { Done, Timeout, Exception, OutOfMemory, NoDone, Missing, Disabled, Skipped, Cancelled, Failed }

pub struct Runner<J> { … }
impl<J: Send + 'static> Runner<J> {
    pub fn new(workers: NonZeroUsize, executor: Arc<dyn Executor<J>>, enabled: Arc<AtomicBool>) -> Runner<J>;
    pub fn submit(&self, s: Submission<J>) -> RunHandle;            // 结局经 RunHandle 取
    pub fn submit_exclusive(&self, s: Submission<J>) -> RunHandle;  // 同名的还在途就 Skipped
    pub fn counts(&self) -> BTreeMap<Arc<str>, Counts>;
    pub fn close(&self, wait: Duration);
}
pub struct RunHandle(tokio::sync::oneshot::Receiver<Outcome>);    // 可以 .await，也可以丢掉
pub struct RunControl { … }
impl RunControl {
    pub fn deadline(&self) -> Instant;
    pub fn interrupted(&self) -> bool;
    pub fn wait(&self, until: Instant);   // 等到 until、时限或被取消，先到的那个
}
```

- 运行器对 `J` 一无所知：它只管排队、线程、时限、开关、计数与 rurge 自己的日志。执行者拿到 `J` 与 `RunControl`，自己决定怎样跑（M2b 是 rquickjs，第 11.2 节）。
- `Outcome::Done` 在 M2 不带结果：M2 的三种类型（`cron`、`event`、`generic`）结果都忽略。M3 要请求与应答的结果时给它加上，到时改这个类型。
- `Failed`：执行者 panic 了（`catch_unwind` 接住）。工作线程照常活着，不让并发悄悄少一个；WARN 一行 ``script `{name}` failed inside rurge``。

### 9.2 队列与工作线程（M2-D17）

- `workers` 个普通的系统线程，名字 `rurge-script-{i}`、栈 8 MiB（M2b 的冒烟核对 rquickjs 的栈上限在它之下，第 11.2 节），由一个 `Mutex<VecDeque>` 加 `Condvar` 的先进先出队列喂；七种类型共用一个队列（总设计第 7.2 节）。不是 tokio 的线程：同步的脚本会占住它所在的线程。
- **时限从进队列算起**：`deadline = 进队列的时刻 + timeout`。工作线程取到一个时 `now ≥ deadline` 就以 `Timeout` 结束、不交给执行者（手册："a session that cannot start within the timeout window completes as a timeout"）。
- `RunControl::interrupted()` 在 `now ≥ deadline` 或这次运行被取消（第 9.5 节）时为真；它只读一个原子量与 `Instant::now()`，执行者可以频繁地问（rquickjs 的打断回调就是这样问的）。执行者在时限到时返回 `Timeout`，被取消时返回 `Cancelled`。
- `submit` 从异步与同步的代码里都能调，不阻塞（只锁一下队列）。
- `RunControl::wait` 是执行者的事件循环等定时器用的（第 11.2 节）：靠一个条件变量，运行器关闭时叫醒它；M4 的宿主调用回来时也要叫醒它，到时给 `RunControl` 加收件箱（总设计第 3.3 节）。

### 9.3 开关与只许一个在途（M2-D18）

- `enabled` 是引擎的 `scripting` 开关（第 10.1 节）。`submit` 时关着：立刻 `Disabled`、不进队列；进了队列、还没开始时被关掉的，工作线程取到时再看一次，也是 `Disabled`。已经开始的跑完（总设计第 7.6 节）。
- `submit_exclusive`（cron 用）：同名的一个还在队列里或正在跑，这一个 `Skipped`、不进队列（总设计第 8.6 节"不排第二个"；"还没结束"连排队的也算）。

### 9.4 结局、日志与计数（M2-D19）

| 结局 | 含义 | rurge 的日志 |
| ---- | ---- | ------------ |
| `Done` | 调了 `$done` | DEBUG |
| `Timeout` | 排队或运行中到了时限 | WARN |
| `Exception` | 没有接住的异常（消息与栈进脚本的日志文件，M2b） | WARN |
| `OutOfMemory` | 超了内存上限 | WARN |
| `NoDone` | 没有调 `$done`，也再没有东西能让它调（立刻结束，总设计第 2.3 节第 14 条） | WARN |
| `Missing` | 脚本缺失（第 6 节；载入时已经告警过） | DEBUG |
| `Disabled` | `scripting` 关着 | DEBUG |
| `Skipped` | `submit_exclusive` 时同名的还在途 | DEBUG |
| `Cancelled` | 运行器关闭时取消 | DEBUG |
| `Failed` | 执行者 panic | WARN |

- 每次结束一行 DEBUG：``script `{name}` ({kind}) ended: {outcome}, queued {q} ms, ran {r} ms``。WARN 的几种另写一行，只有名字与结局的种类：``script `{name}` ({kind}) ended without effect: {outcome}``。`argument`、参数值、存储的内容、异常的消息都不进 rurge 的日志（总设计第 7.7 节、P5-D24）。结局的英文名是 `done`、`timeout`、`exception`、`out-of-memory`、`no-done`、`missing`、`disabled`、`skipped`、`cancelled`、`failed`（`GET /v1/scripting` 也用这些）。
- **计数**（总设计第 12 节"M2 定"）：每个脚本名一份 `Counts { outcomes: BTreeMap<&'static str, u64>, queued_ms: u64, ran_ms: u64 }`，在内存里、重启清零；重载不清（名字还在就接着数）。M2b 把它放进 `GET /v1/scripting`（第 11.5 节）。

### 9.5 关闭

`close(wait)`：不再收新的（之后的 `submit` 是 `Cancelled`）；队列里的都以 `Cancelled` 结束；正在跑的标记取消、`interrupted()` 变真；至多等 `wait` 让工作线程退出，等不到的不再等（进程退出时它们随之结束）。M2b 在守护进程停止时调它。

## 10. `scripting` 开关与 `GET /v1/scripting`（M2-D20、D21）

### 10.1 开关（M2-D20）

照阶段 4 的 `rewrite` 开关的样子（`crates/rurge-engine` 里的开关与 `state.json` 第 2 版、`crates/rurge-api/src/routes/features.rs` 的分支）：

- 引擎持有一个 `Arc<AtomicBool>`，启动时取 `state.json` 的 `scripting`，没设过是**开**（总设计 P5-D21）；`Engine::set_scripting(bool)` 改它并写 `state.json`（写失败照 `rewrite` 已有的做法）。
- `GET /v1/features/scripting` 答真实的状态；`POST` 切换、答新的状态，INFO 一行 ``scripting switched via http-api``（带 `enabled`，同 `rewrite`）。
- 重启照用存下的值；重载不改它。运行器拿同一个 `Arc<AtomicBool>`（第 9.3 节）。
- M2a 里没有脚本在跑，开关的效果要到 M2b 才看得见（第 1.2 节）。

### 10.2 `GET /v1/scripting`（M2-D21）

手册没有给形状（总设计第 10.2 节）。rurge 的形状：

```json
{
  "scripts": [
    {
      "name": "nightly",
      "type": "cron",
      "path": "/etc/rurge/cron.js",
      "local": true,
      "available": true,
      "cronexp": "0 2 * * *",
      "timeout": 5,
      "debug": false,
      "fromModule": null
    }
  ]
}
```

- 按 `Config::scripts` 的次序。`path`：本机路径写解析之后的路径；URL 写资源的 `shown()`（标签，第 6.2 节）。`local`：是不是本机路径。`available`：本机的有没有读到文字；URL 的资源有没有可用的副本。
- 按类型多的键：`http-*` 有 `pattern`、`requiresBody`、`maxSize`（`-1` 表示只受硬上限）、`binaryBodyMode`、`fullHeaderMode`；`cron` 有 `cronexp`；`event` 有 `eventName`（没有时 `null`）。
- `fromModule`：这一行来自哪个模块的名字，来自 Profile 自己的是 `null`（同外部资源的 `fromModule`）。
- **从不给 `argument` 的值**，也不给"有没有写 `argument`"；脚本的文字不给。
- M2b 每项多一个 `runs`：第 9.4 节的计数（`{"done": 3, "timeout": 1, …, "queuedMs": …, "ranMs": …}`，没有出现过的结局不列）。
- 现有的用例（`crates/rurge-api/tests/api.rs` 里 `/v1/scripting` 答 `{"scripts": []}`、`/v1/features/scripting` 答关与 501 的几处）随之改。

## 11. M2b：引擎与运行（M2-D22 ～ D24，等 Q1）

本节在项目所有者回答总设计 Q1、准许从 crates.io 取 rquickjs 的三个包之后才做。

### 11.1 冒烟（M2b 的第一个任务）

- 工作区加 `rquickjs = "0.14.0"`，只开缺省的特性（总设计第 3.2 节），`rurge-script` 用它。`Cargo.lock` 只多 `rquickjs`、`rquickjs-core`、`rquickjs-sys` 三个包（调研第 3 节）；多了别的、或给工作区里已经在编的共用依赖加了特性，就停下。
- 五条硬要求各一条用例（`crates/rurge-script/tests/smoke.rs`），都在一个 8 MiB 栈的线程上跑：
  1. 语言：可选链、空值合并、`BigInt`、`Promise.allSettled`、`globalThis`、`String.prototype.matchAll` 与 `async` / `await` 都能用；
  2. 打断：`while (true) {}` 与包在 `try { … } catch {}` 里的同一个循环，都在打断回调开始返回真之后结束，脚本接不住；
  3. 内存：上限 16 MiB 时，分配 64 MiB 的脚本得到 `out of memory`，进程不崩；
  4. 栈：JS 的栈上限 1 MiB 时，无穷递归成为脚本接得住的异常，进程不崩；
  5. 构建：`rquickjs-sys` 的构建脚本只用 `cc` 编随包带的 C 源、不下载东西（读它的 `build.rs`），在这台机器上（MSVC）编得过。
- 有一条不过：停下，把哪一条、在哪个平台、输出交给项目所有者（总设计第 3.1 节），不自己换引擎、不放宽要求。三个平台都编过要等推送之后的 CI（风险 A）。

### 11.2 执行者（M2-D22）

`crates/rurge-script/src/engine.rs` 的 `QuickJs` 实现第 9.1 节的 `Executor<ScriptJob>`：

```rust
pub struct ScriptJob {
    pub script: Arc<rurge_config::script::Script>,   // 开始时的那一份（总设计第 7.6 节）
    pub text: Option<Arc<str>>,                      // None：缺失
    pub input: Input,                                // Cron { cronexp } | Event { name }
}
```

一次运行：

1. `text` 是 `None`：`Missing`，不建运行时。`debug = true` 的本机脚本先照第 6.1 节重读文件，读不成也是 `Missing`（总设计第 6.4 节）。
2. 建 `Runtime`：`set_memory_limit`（`--script-memory-limit`）、`set_max_stack_size(1 MiB)`、`set_interrupt_handler`（`ctl.interrupted()` 或已经调过 `$done` 时返回真）；建 `Context::full`。
3. 装全局（第 11.3 节）与输入（第 11.4 节），以脚本名作文件名求值脚本的文字（经典脚本，不是 ES 模块）。
4. 事件循环，反复：
   - 跑完挂着的 Promise 任务；
   - 调过 `$done`：`Done`；
   - 有到时的定时器：按到时的先后（同时到的按建的次序）各调一次，回到第一步；
   - 没有挂着的任务、定时器与宿主调用（M2 没有宿主调用，M4 的 `$httpClient` 才有），又没调 `$done`：立刻 `NoDone`（总设计第 2.3 节第 14 条）；
   - 否则 `ctl.wait(最早的定时器)`（第 9.1 节），醒来时到了时限就是 `Timeout`、被取消就是 `Cancelled`。
5. 异常的认法：打断回调返回真而抛出的——调过 `$done` 是 `Done`，被取消是 `Cancelled`，否则 `Timeout`；消息是 `out of memory` 的是 `OutOfMemory`（冒烟核对 QuickJS-NG 超限时抛的就是它）；别的、在求值或回调里没人接住的是 `Exception`，消息与栈写进脚本的日志文件（第 8 节）。
6. 整个丢掉 `Context` 与 `Runtime`，挂着的定时器随之没了。

- 没有接住的 Promise 拒绝不结束这次运行（迟一点挂上的处理还能接住它）；之后再没有东西能调 `$done` 时照 `NoDone` 结束。rquickjs 有拒绝的回调时把原因写进脚本的日志，冒烟时核它有没有。
- 栈：工作线程 8 MiB（第 9.2 节），JS 的栈上限 1 MiB，深递归成为脚本接得住的异常（冒烟第 4 条）。
- 字节码不复用，每次运行编译一次；M2b 量一次编译 1 MiB 的脚本要多久、记进计划，复用到 M3（HTTP 脚本每个请求跑一次）再看（总设计第 3.3 节"M2 量过再定"）。

### 11.3 M2 的全局（M2-D23）

| 全局 | 值 |
| ---- | -- |
| `$environment` | 对象：`system`（`Platform::system_name()`：`macOS`、`Windows`、`Linux`）、`surge-version`、`surge-build`、`language`、`device-model`（下面） |
| `$script` | 对象：`name`；`type`（`ScriptKind::name()`）；`startTime`（这次运行开始时的 UNIX 时间，秒，带毫秒的小数）；`sessionID`（8 个小写十六进制数字，用工作区已有的 `rand` 取）；`binaryBodyMode`（M2 的三种类型总是 `false`） |
| `$argument` | 写了 `argument` 时是它的值（字符串）；没写时这个名字不定义（`typeof $argument === "undefined"`） |
| `$trigger` | 不定义（总设计第 9.2 节） |
| `$done(value)` | 第一次有效，之后的调用什么也不做；值在 M2 的三种类型里不用 |
| `console.log(...args)` | 各参数：字符串照原样，别的 `JSON.stringify`（抛出或得到 `undefined` 时用 `String(x)`），以一个空格接起来写进日志文件（第 8 节）；`console` 上只有 `log`（总设计第 9.3 节） |
| `setTimeout(fn, delay, ...args)` | `fn` 不是函数抛 `TypeError`（不收字符串）；`delay` 是毫秒，不是有限的数或小于 0 当 0，大于 86400000 抛 `RangeError`；同时挂着的已有 64 个时抛 `Error`；返回一个正整数 |
| `clearTimeout(id)` | 不认识的 `id` 什么也不做 |
| `$persistentStore` | `write(value, key)`、`read(key)`，第 7 节；`value` 不是字符串（`null` 除外）时写返回 `false`；`key` 是 `undefined` 或 `null` 当作省略，不是字符串当作不合规 |

- 不定义 `Egern`、`module`、`$task`、`$loon`、`$rocket` 与 `$environment["stash-version"]`（总设计第 9.1 节）；M4 的全局（`$httpClient` 等）在 M2 也不定义，探测它们的脚本得到"没有"。
- `surge-version` 与 `surge-build`：可执行文件里与 `CORE_VERSION` 同一张表（`crates/rurge/src/capabilities.rs`）。`surge-version` 是 `CORE_VERSION` 对应的 Surge Mac 版本（22 是 `5.7.0`，手册 `profile/requirement.html`）；`surge-build` 由它照 FR-CFG-08 的新编码算出（主 × 1000000 + 次 × 1000 + 修订：`5.7.0` 是 `5007000`），M5 切到新编码之后与 `CORE_VERSION` 相等。表里没有当前的 `CORE_VERSION` 时一条用例变红。
- `language` 与 `device-model`：取 `#!requirement` 用的同一个 `Environment`（`crates/rurge/src/cli/mod.rs` 的 `environment`），取不到时的值也同它：语言取 `$LANG`、再没有是 `en-US`，机型取 CPU 的架构（总设计第 9.1 节留给 M2 的就这样定）。
- 可执行文件把这五个值作为 `rurge_script::Environment` 交给引擎。

### 11.4 `cron` 与 `event` 的输入（M2-D23）

- `cron`：`$cronexp` 是 `CronSpec::source`（写的样子）。
- `event`：`$event` 是 `{ name, data }`；`name` 是事件名，三种事件的 `data` 都是 `{}`（手册说没有数据，没说是什么）。
- 结果都忽略（总设计第 8.5、8.6 节）。

### 11.5 引擎的接线（M2-D24）

- **持有**：运行器、`$persistentStore` 的存放、日志文件与 `Environment` 每个进程一份，随 `EngineShared`（`crates/rurge-engine/src/shared.rs`）走，重载不重建（计数接着数）；脚本随运行时的一代走（`Config::scripts`），URL 的脚本的资源句柄在建运行时时取（第 6.2 节）。
- **命令行**：`rurge run` 多 `--script-concurrency <N>`（环境变量 `RURGE_SCRIPT_CONCURRENCY`，1 ～ 64，缺省 3）与 `--script-memory-limit <SIZE>`（`RURGE_SCRIPT_MEMORY_LIMIT`，照 `--capture-size` 用 `parse_size` 读，至少 1 MiB，缺省 256 MiB）（总设计 P5-D4）；读不出的值由 clap 拒绝。
- **事件**，每种把 `event-name` 是它的脚本按 `Config::scripts` 的次序各 `submit` 一次（总设计第 8.5 节）：
  - `engine-started`：`run.rs` 里 `rurge running` 那一行之后（第一份配置生效、监听器都起来之后），每个进程一次；
  - `profile-reloaded`：`reload` 成功、`profile reloaded` 那一行之后，用新的一代的脚本；M1b 的模块操作经同一个重载，也算；
  - `network-changed`：`Engine::network_changed` 的末尾，所以经文件后端的网络变化与直接调它的用例都触发。
- **cron 的驱动**：一个 tokio 任务持有当前一代的 `Schedule<Local>`（第 5.4 节），睡到 `next_wake` 与 60 秒之后二者早的那个，醒来 `due(Utc::now())`，`run` 里的各 `submit_exclusive`；`Engine::swap_runtime`（`crates/rurge-engine/src/reload.rs`）换代时经 `watch` 通道交给它新一代的 cron 脚本，它从当时的时间建新的时间表。
- **`debug`**：第 11.2 节第 1 步。**计数**：`GET /v1/scripting` 的 `runs`（第 10.2 节）。
- **停止**：守护进程停止时、关了监听器之后 `close(2 秒)`（第 9.5 节）。
- 日志行在哪一级、说什么，写进 `docs/api/phase5.md`（总设计第 10.2 节）。

## 12. 诊断

| 码 | 常数 | 何时 | `codes::hint` 的决定 |
| -- | ---- | ---- | -------------------- |
| `W0050` | `W_SCRIPT_LINE_REJECTED` | 第 3.4 节表里的前四种 | 每处自带：没有名字 `start the line with a name and an equals sign`；缺 `script-path` `give the script a script-path`；不认识的类型 `use http-request, http-response, rule, dns, event, cron or generic`；缺必填的参数 `add the parameter this type of script needs` |
| `W0051` | `W_SCRIPT_DUPLICATE_NAME` | 同名的第二行 | 缺省：`give each script a name of its own` |
| `W0052` | `W_SCRIPT_UNAVAILABLE` | 本机的脚本读不成（第 6.1 节） | 每处自带：不在 `a relative path starts at the folder of the profile`；太大 `a script may be at most 16 MiB`；不是 UTF-8 `save the script as UTF-8`；别的读错 `check that rurge may read the file` |
| `I0007` | `I_SCRIPT_CRON_FREQUENT` | cron 一小时多于 10 次（第 5.2 节） | 缺省：`rurge runs it as written; on iOS, Surge warns that it costs battery` |

- 沿用的码（`W0001`、`W0012`、`W0028`、`W0033`）照它们在 `codes::hint` 里已有的决定；`W0033` 的两句提示在第 6.1 节。
- 消息照现有的写法：英文、小写开头、不带句号；脚本名、参数名用反引号；值不进消息（第 3.4 节）。提示照 `codes::hint` 的规矩：一句 ASCII、小写开头、无句号、无花括号；`every_code_is_decided_once` 的表各加进去。

## 13. 凭据与日志（总设计 P5-D24 的落实）

- `argument`：类型里是 `Secret<String>`（第 4 节）；`GET /v1/scripting` 不给它的值，也不给有没有；诊断的消息不复述任何参数的值（第 3.4 节）；rurge 的日志不写（第 9.4 节）；脱敏遮两种写法里的 `argument=`（第 3.5 节）。
- 脚本的 URL：`ScriptSource` 手写 `Debug`，URL 只显示 `rurge_config::remote::origin` 给的源站——脚本的 URL 常把令牌放在查询里；资源的标签同样只有源站（第 6.2 节），`GET /v1/scripting` 的 `path` 用标签。
- `ScriptText` 的 `Debug` 只有长度（第 4 节）。
- `$persistentStore` 的值与脚本的日志只在数据目录里它们自己的文件里（Unix 上只属主可读写，第 7.2、8 节），不进 rurge 的日志、API 与诊断。脚本写进自己日志的东西由脚本负责（同 Surge）。
- `crates/rurge-config/tests/secrets.rs` 里现有的那一行 `[Script]`（第 2 节）从此真的被类型化，原有的断言照旧要过。另加：两种写法的 `argument` 值是 `MARKER` 时，载入之后的 `Debug`、诊断与脱敏视图里都没有它；URL 的用户名、密码与查询里是 `MARKER` 时，`Debug` 与诊断里没有它（脱敏视图对查询里的令牌照它已有的做法，不去追更多的拼法，`CLAUDE.md`「凭据」）。`rurge-api` 的用例：`GET /v1/scripting` 的答复里没有这两种 `MARKER`。

## 14. 测试

- **`[Script]` 的读法**：分法的四步（`My Script = …`、`cron job = …`、旧形式的 `cron` 带引号的表达式、旧形式余下的第一项不是参数）；名字的三种来处与空的名字；15 个参数各自的缺省与读不出；不认识的键、不适用、同键两次；第 3.4 节表里每一行；同名；`W0016` 不再有 `[Script]`；语料库快照。
- **cron**：段数、各段的范围、英文缩写、`a/n`、星期的 0 与 7、日与周的两种组合、读不出时的说明；`I0007` 的界（10 次不给、12 次给）；`next_after`：五段与六段、月末、闰年的 2 月 29 日跨过 2100 年、永不到的、夏令时开始与结束（用例自己写的 `TimeZone`，第 5.3 节）；`Schedule`：`due` 的次序、60 秒的界、重算。
- **来源**：本机路径相对与绝对、BOM、16 MiB 的界、不是 UTF-8、不在；`Reach` 的两种拒绝（托管配置的副本、已安装的模块）；URL 的资源登记、`Check`、标签；`fromModule`。
- **存放**：键的规则、两种身份不撞、文件名（Windows 的保留名、只差大小写的两个键）、`null` 删除、32 MiB 的界、原子写、几个线程同时写同一项；Unix 上的权限（只有 CI 编、跑）。
- **日志文件**：前缀、512 KiB 截断在字符的边界上、2 MiB 轮转、几个线程同时写不交错。
- **运行器**（替身执行者）：占满 N 个工作线程时第 N + 1 个在队列里到了时限、以 `Timeout` 结束、执行者没有被调用；并发不超过 N；开关的三种时刻（提交时关着、排队时被关、跑着时被关）；`submit_exclusive`；执行者 panic 之后是 `Failed`、工作线程还在；`close`；计数。会停住工作线程的用例在用例自己的线程上按系统时钟等，不等运行时的定时器；新写的计时用例单独循环跑二十次以上（`CLAUDE.md`「测试约定」）。
- **开关与 API**：`GET` / `POST /v1/features/scripting`、`state.json` 里的值与重启；`GET /v1/scripting` 的形状与次序、`fromModule`、不出 `argument`。
- **凭据**：第 13 节的用例。
- **M2b**：冒烟五条（第 11.1 节）；执行者：`$done`、没接住的异常与日志里的栈、超内存、打断死循环、深递归、`NoDone` 立刻结束、定时器的次序与三个上限、`$persistentStore` 的绑定、`console.log` 的接法与截断、`$environment` 的五个值、`$argument` 有与没有、`$trigger` 与 `Egern` 等不定义；接线：三种事件各一次（启动、重载、经文件后端的网络变化）、六段的每秒 cron（有界地等）、`debug` 重读、两个命令行参数、停止。
- 测试用的脚本为测试而写（总设计 P5-D25），不抄社区的脚本。

## 15. 计划的切法

### 15.1 M2a 不要引擎的部分

| 任务 | 内容 |
| ---- | ---- |
| 0 | 核对与基线；`[Script]` 的分法与名字（第 3.1、3.3 节）；凭据用例先行与脱敏（第 3.5 节） |
| 1 | 15 个参数、不合的行与类型（第 3.2、3.4、4 节）；`W0050`、`W0051`；`[Script]` 从 `W0016` 拿掉与语料库快照（第 3.6 节） |
| 2 | cron 表达式的读法与 `I0007`（第 5.1、5.2 节） |
| 3 | 脚本的来源（第 6 节）：本机读入与 `W0052`、`Reach`、`ResourceKind::Script` 与登记、`fromModule` |
| 4 | 新 crate `rurge-script`：`chrono`、下一次与时间表（第 5.3、5.4 节）、`$persistentStore` 的存放（第 7 节）、日志文件（第 8 节） |
| 5 | 运行器（第 9 节） |
| 6 | `scripting` 开关与 `GET /v1/scripting`（第 10 节）；第 13 节的 API 用例 |
| 7 | 收尾：`docs/api/phase5.md` 的 M2a 一节、兼容性清单、`docs/testing.md`、`docs/status.md`、`CLAUDE.md` |

### 15.2 M2b 引擎与运行（等 Q1）

| 任务 | 内容 |
| ---- | ---- |
| 0 | 冒烟（第 11.1 节）：加 rquickjs、五条硬要求；不过就停下 |
| 1 | 执行者（第 11.2 节） |
| 2 | M2 的全局与输入（第 11.3、11.4 节）；`surge-version` 的表 |
| 3 | 引擎的接线（第 11.5 节）：两个命令行参数、三种事件、cron 的驱动、`debug`、`runs`、停止 |
| 4 | 端到端与收尾：`docs/api/phase5.md`、兼容性清单、`docs/acceptance/phase5-manual.md`、`docs/testing.md`、`docs/status.md`、`CLAUDE.md`、两份 README |

每个任务结束跑全量门禁（`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`）。

## 16. 已决事项（M2-D1 ～ D24）

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| M2-D1 | 两种写法怎样分 | 第一个 `=` 的左半没有空白是现代形式；有空白、第一个词是类型、余下像参数时是旧形式；否则是现代形式、名字带空格（第 3.1 节） |
| M2-D2 | 15 个参数 | 第 3.2 节的表；不认识的键 `W0001`、不适用的 `W0028`、同一个键取第一个 |
| M2-D3 | 名字 | 现代形式是左半；旧形式 `rule` / `dns` / `generic` 是值、别的取 `script-path` 的最后一段；区分大小写；同名的第二行不认（第 3.3 节） |
| M2-D4 | 不合的行 | 告警、不认这一行，不让载入失败；消息不复述值（第 3.4 节） |
| M2-D5 | 切法与脱敏 | 沿用 `split_fields`；先写凭据用例，没遮住的与读法同一个提交改（第 3.5 节） |
| M2-D6 | `W0016` | `[Script]` 拿掉，`[Panel]` 留着（第 3.6 节） |
| M2-D7 | cron 的读法 | 在 `rurge-config`；五段或六段，收 `a/n`，日与周照 Vixie cron（第 5.1 节） |
| M2-D8 | 一小时多于 10 次 | 提示 `I0007`，不是告警（第 5.2 节） |
| M2-D9 | 下一次与时间表 | 本地的墙上时间；不存在的跳过、出现两次的只认第一次；至多往后找 9 年；迟于 60 秒的不跑（第 5.3、5.4 节） |
| M2-D10 | 本机路径 | 只在 `Reach::Anywhere` 的行里、照 `-c` 文件的目录；载入时读，16 MiB、去掉 BOM、严格的 UTF-8，读不成是缺失（第 6.1 节） |
| M2-D11 | URL 的脚本 | `ResourceKind::Script`，标签只有源站，`get_checked` 查 UTF-8 与 16 MiB；启动不等下载（第 6.2 节） |
| M2-D12 | `fromModule` | `url_uses` 在 Map Local 之后收 `[Script]` 的 URL（第 6.3 节） |
| M2-D13 | 存储的键 | 键的规则与两种身份（第 7.1 节） |
| M2-D14 | 存储的文件 | `scripts/store/`，文件名是可读的部分加身份的哈希；原子写；32 MiB；Unix 上只属主可读写（第 7.2 节） |
| M2-D15 | 日志文件 | `scripts/logs/`；一条至多 512 KiB；到 2 MiB 轮转一份（第 8 节） |
| M2-D16 | 运行器的接口 | `Executor` 与 `Submission`，运行器不认识引擎（第 9.1 节） |
| M2-D17 | 队列与工作线程 | N 个系统线程、8 MiB 的栈、一个先进先出的队列；时限从进队列算，排队时就到了的不运行（第 9.2 节） |
| M2-D18 | 开关与只许一个在途 | 提交时与开始前各看一次开关；cron 同名的还在途就跳过（第 9.3 节） |
| M2-D19 | 结局、日志与计数 | 十种结局；每次一行 DEBUG、五种另有 WARN；按脚本名计数、只在内存里（第 9.4 节） |
| M2-D20 | `scripting` 开关 | 照 `rewrite`；没设过是开（第 10.1 节） |
| M2-D21 | `GET /v1/scripting` | 第 10.2 节的形状，不给 `argument` |
| M2-D22 | 执行者 | 每次运行新的 `Runtime` 与 `Context`；JS 的栈 1 MiB；结局的认法；没接住的 Promise 拒绝不结束运行；字节码不复用（第 11.2 节） |
| M2-D23 | M2 的全局 | 第 11.3、11.4 节；`surge-build` 照 FR-CFG-08 的编码；`language` 与 `device-model` 同 `#!requirement` |
| M2-D24 | 接线 | 每个进程一个运行器；两个命令行参数；三种事件的位置；cron 的驱动；停止时至多等 2 秒（第 11.5 节） |

## 17. 留给项目所有者的

- 总设计 Q1：M2b 等它。冒烟不过时是换引擎还是放宽哪一条，也归所有者（第 11.1 节）。
- `surge-build` 是照 FR-CFG-08 的编码算出的（`5007000`），不是 Surge 自己的构建号：手册没有写构建号的样子，拿它与 Surge 的构建号比大小的脚本可能得到与 `surge-version` 不一致的结论（第 11.3 节）。
- 夏令时结束时重复的那一小时里，比一小时更密的 cron（例如每 5 分钟）停一小时（第 5.3 节）；要不要像 cronie 那样让这类表达式照常跑，归所有者。
- 机器睡过、时钟往前跳，迟于 60 秒才发现的 cron 不跑（第 5.4 节）。
- `$persistentStore` 的键不分脚本（手册的语义）：任何脚本——包括装上的模块里的脚本——给出同一个键就读写同一项。
- `console` 上只有 `log`（总设计第 9.3 节）：调 `console.error` 等的脚本会抛 `TypeError`。

## 18. 对总设计正文的订正

写本文时改了总设计正文意思的地方。总设计第 18 节加一行指到这里。

1. 第 1.4 节 M2 的拆法：改成按要不要 JavaScript 引擎拆，M2a 不要引擎、不等 Q1，M2b 引擎与运行、等 Q1（第 1.1 节）。
2. 第 4 节 `rurge-script` 一行"cron 的表达式与时间表"：表达式的读法在 `rurge-config`（载入时报读不出的），`rurge-script` 算下一次与时间表（第 5.1 节）。
3. 第 8.6 节"一小时多于 10 次的表达式载入时告警"：是提示 `I0007`，不是告警（第 5.2 节）。
4. 第 6.1、7.7、9.3、9.4 节写的 KB、MB（`max-size` 10 MB、一行 512 KB、`$persistentStore` 32 MB）都按 KiB、MiB 算：10485760 字节、512 KiB、32 MiB。

## 19. 需同步的文档

| 文档 | 改动 | 时机 |
| ---- | ---- | ---- |
| `docs/README.md` | 本文一项 | 随本文 |
| `CLAUDE.md` | 「现在在哪里」阶段 5 那一条记下本文 | 随本文 |
| 总设计 | 第 18 节加一行，指到本文第 18 节 | 随本文 |
| M2a 的计划 | 新建 | 开工之前 |
| M2b 的计划 | 新建 | 所有者回答 Q1 之后 |
| `docs/api/phase5.md` | M2a：`scripting` 开关、`GET /v1/scripting`、诊断；M2b：`runs`、两个命令行参数、事件与日志行 | M2a、M2b 收尾 |
| `docs/surge-compatibility-matrix.md` | 第 8 节脚本各行：两种写法的分法、cron 的读法与夏令时、`$persistentStore` 的文件名、日志文件、`surge-build`、`console` 只有 `log` | M2a、M2b 收尾 |
| `docs/acceptance/phase5-manual.md` | 三个平台上跑 cron 与事件脚本 | M2b 收尾 |
| `docs/testing.md` | `[Script]`、cron 与运行器的过滤词；冒烟 | M2a、M2b |
| `docs/status.md`、两份 README | M2a 一节（照实写"还没有脚本会运行"）；M2 做完时的状态 | M2a、M2b 收尾 |

## 20. 写计划与执行时对正文的订正

写计划与执行时改了本文正文意思的地方从第 1 条往下编号，计划里标着"订正设计第 20 节第 N 条"的指到这里。第 1 ～ 8 条是写 M2a 的计划（`docs/superpowers/plans/2026-11-13-phase5-m2a-script-no-engine-plan.md`）时改的。

1. 第 15.1 节的任务切法：cron 的读法提到参数之前（计划的任务 1），因为类型化 `cron` 的一行与 `I0007` 都要它；原来的任务 4（新 crate、下一次与时间表、存放、日志文件）拆成计划的任务 4、5，各自一个评审的关口，运行器随之是任务 6；收尾多 `docs/requirements.md` 与两份 README（计划 P10）。
2. 第 3.3 节"本机路径取文件名"：改成取最后一个 `/` 或 `\` 之后的部分，两种分隔符在三个平台上都认。`Path::file_name` 在 Linux 与 macOS 上不认 `\`，同一行在三个平台上会得到不同的名字（计划 P3 ③）。
3. 第 4 节的 `ScriptSource::Local { path, text }` 与第 6.1 节"载入时读"：`ScriptSource::Local` 不带文字，只带这一行写的 `script-path` 与解析之后的路径；本机脚本的文字放进 `Config` 里一张按路径的表，在一次载入的类型化都做完之后、每个不同的路径读一次。M1a 之后一次载入要类型化好几遍（每叠一个模块一遍），在类型化时读，同一个文件会被读好几遍、`W0052` 会说好几次（计划 P6 ①）。
4. 第 4、6.1、12 节的 `Missing` 多一种 `NotAFile`：`script-path` 指到一个目录时，三个平台上读文件的错误说明各不相同，先看是不是文件，统一成这一种（`{why}` 是 `it is not a file`，计划 P6 ③）。
5. 第 9.1 节 `Runner::new` 交回 `std::io::Result<Runner<J>>`，不是 `Runner<J>`：系统不给线程时起工作线程会失败，失败时先把已经起了的关掉，再交回这个错误（计划 P8 ①）。
6. 第 9.1 节说 `Failed` 写 ``script `{name}` failed inside rurge``，第 9.4 节说 WARN 的几种另写 ``script `{name}` ({kind}) ended without effect: {outcome}``，两句合起来 `Failed` 会有两行 WARN：`Failed` 只写前一行（计划 P8 ⑦）。
7. 第 8 节的日志文件：一条记录的 512 KiB 量在文字上（不含 `[{sessionID}] ` 与换行）；"写到 2 MiB 时改名"改成写之前看——现有的文件不空、加上这一条会超过 2 MiB，就先改名再写，于是每个文件不大于 2 MiB（一条记录本身不大于它时）（计划 P7 ④）。
8. 第 10.1 节 `POST /v1/features/scripting` "答新的状态"：同已经生效的五个开关，答 `{}`（计划 P9 ④）。
9. 第 11.3 节 `$script.sessionID` "用工作区已有的 `rand` 取"：M4a 已把 `ring` 接进 `rurge-script`，改用 `ring::rand::SystemRandom` 取 4 字节格式化为 8 位小写十六进制，不多加一条 `rand` 依赖边（M2b 计划 P1）。
10. 第 11.5 节"运行器……随 `EngineShared` 走"：`EngineShared` 以 `Arc<OnceLock<Arc<ScriptRuntime>>>` 持有，仅在调用 `Engine::start_scripts` 时起工作线程与 cron 任务，避免非脚本测试每例多起 3 条 8 MiB 系统线程；未启动时 `GET /v1/scripting` 仍输出 `"runs": { "queuedMs": 0, "ranMs": 0 }`（M2b 计划 P3）。

## 21. 后来的设计对本文的订正

- M3（HTTP、规则与 DNS 的挂接）：[`2026-11-15-phase5-m3-script-hooks-design.md`](2026-11-15-phase5-m3-script-hooks-design.md) 第 17 节第 7 条：第 9.1 节说 M3 要请求与应答的结果时给 `Outcome::Done` 加上结果；`Outcome` 不改，结果经 `ScriptJob::report` 交回（那份设计第 10.2 节）。
