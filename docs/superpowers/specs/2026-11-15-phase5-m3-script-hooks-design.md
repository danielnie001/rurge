# 阶段 5 / M3「HTTP、规则与 DNS 的挂接」细化设计

| 项 | 内容 |
| -- | ---- |
| 日期 | 2026-11-15 |
| 状态 | 草案。已决事项（第 15 节 M3-D1 ～ D37）是在项目所有者"自己决定、继续做"的常设授权下定的，所有者可以改 |
| 上位设计 | [阶段 5 总设计](2026-11-12-phase5-scripting-modules-design.md) 第 1.4 节 M3 一行、第 6.2 节、第 8.1 ～ 8.4 节（P5-D16 ～ D19）、第 2.3 节第 19 ～ 22、27 条、第 13 节第 5 条；[M2 细化设计](2026-11-13-phase5-m2-script-runtime-design.md) 第 9 节（运行器）与第 11 节（执行者与接线）。本文第 17 节是对这两份设计正文的订正 |
| 对应需求 | FR-SCR-03、FR-SCR-07 的规则与 DNS、FR-RULE-01 的 `SCRIPT`、FR-DNS-05 的 `script:` |
| 手册 | 2026-11-12 取的 `scripting/http-request.html`、`scripting/http-response.html`、`scripting/rule.html`、`scripting/dns.html`、`rules/script.html`，与总设计读的是同一份文本 |
| 代码 | 读的是 `ad0e58c`（阶段 5 / M2a 做完的那一个提交）；`rurge-http`、`rurge-rules`、`rurge-dns` 三个 crate 在 `aaf97ea` 之后没有改过 |
| 分支 | `phase5-m3`，从 `ad0e58c` 起 |
| 计划 | 两份：M3a 不要引擎的挂接 → M3b 接上引擎（第 14 节）。M3a 不等 Q1、不等 M2b，先写、先做；M3b 在 M2b 做完之后写。都由协调的会话逐个任务调 Pi 做、逐个任务评审 |

本文把总设计第 8.1 ～ 8.4 节已经定了的做法（四种挂接脚本在流水线里的位置、匹配、缓冲与上限、输入与结果、缓存、回退）落到三个 trait、它们的输入与结果、HTTP 引擎的两个挂点、规则求值的驱动与 `[Host]` 的查找上，再定总设计留给 M3 的几件：引用脚本名的诊断码、同名的头怎样交给脚本、`dns` 脚本的结果在缓存里怎样放、没带 `ttl` 时缓存多久、与 fake-ip 怎样相处、`rurge rule match` 怎样对待 `SCRIPT`。写本文时改了总设计与 M2 细化设计正文意思的地方列在第 17 节。写计划与执行时对本文正文的订正在第 19 节，读正文之前先看它。

## 1. 范围与产出

### 1.1 为什么这样拆

总设计第 1.4 节说"M3 也可能把 HTTP 一侧与规则、DNS 两侧拆开"。本文改成**按要不要 JavaScript 引擎拆**，理由同 M2（M2 细化设计第 1.1 节）：项目所有者回答 Q1 之前没有引擎，M2b 在 Q1 之后；M3 里要引擎的只有"把输入变成脚本里的值、把脚本交回的值读成结果"与"把这些接到运行器上"，其余——规则求值里怎样等一个脚本、`[Host]` 的哪一步问脚本、HTTP 引擎在哪里停下来交给脚本、缓冲多少、结果怎样套用、怎样失败——对任何引擎都一样，用替身的宿主就能测。总设计第 1.4 节本来就写了 Q1 没有回答之前"M3 的挂接……可以先接一个测试替身的脚本宿主、用替身测"。

所以每一处挂接在用它的 crate 里定一个 trait（第 4 节）。M3a 在三个 crate 里写好挂接与它们的用例，用替身实现 trait；生产里不注入（没有宿主），行为与 M2a 之后的一样。M3b 在引擎里实现这三个 trait、接到 M2b 的运行器上、在守护进程里注入，补端到端的用例。

### 1.2 M3a：不要引擎的挂接

- 引用脚本名的检查：`SCRIPT` 规则与 `[Host] script:` 引用不存在或类型不对的脚本名是错误（第 3 节）。
- `rurge-rules`：`SCRIPT` 的匹配器、求值时"要先跑一个脚本"、一次求值里按脚本名的缓存、`requires-resolve`、注入的 trait（第 5 节）。
- `rurge-dns`：`[Host]` 的 `script:` 成为查找的一支、注入的 trait、结果的缓存与回退、`server` / `servers`、同一个名字同时在途的合并（第 6 节）。
- `rurge-http`：请求与应答的两个挂点、匹配、为脚本缓冲正文与上限、结果的检查与套用、记录的备注、经 `Routed::Go` 注入的 trait（第 7、8、9 节）。
- 新的诊断码（第 11 节）；`docs/api/phase5.md` 的 M3a 一节；兼容性清单的登记。

M3a 做完时**还没有任何脚本会运行**：守护进程不注入宿主，`SCRIPT` 照旧不匹配并带 M2a 之后的那一条备注，`[Host] script:` 照旧给 `W0027`、整条跳过，HTTP 引擎里没有挂点会停下来。M3a 在生产里唯一看得见的变化是第 3 节的两个错误码。这些照实写进 `docs/status.md`。

### 1.3 M3b：接上引擎（等 M2b）

- `rurge-script`：脚本与宿主之间的值 `Value`（第 10.1 节），`ScriptJob` 多四种输入与交回结果的地方（第 10.2 节），执行者里 `Value` 与 JavaScript 的值互换、字节的 latin1 往返（第 10.3 节）。
- `rurge-engine`：三个 trait 的实现，把输入变成 `Value`、提交给运行器、把交回的 `Value` 读成结果、结局变成备注（第 10.4 节）；守护进程注入，离线的命令不注入（第 10.5 节）；`W0013` 的名单拿掉 `SCRIPT`、`W0027` 退役（第 10.6 节）。
- 端到端与收尾。

### 1.4 不在 M3 的

`$httpClient`、`$network`、`$utils`、`$surge`、`$notification` 与 `notification` 事件、WebAPI 子集（M4）；`POST /v1/scripting/evaluate` 与手动、面板的触发（阶段 6）；`br` 与 `zstd` 的解压（阶段 4 的 M3c，等阶段 4 的 Q4；在那之前这两种编码的应答跳过 `requires-body` 的应答脚本，第 8.2 节）；把脚本改过的正文压回去（P4-D13 不压回）。

## 2. 现状（`ad0e58c`）

- **`SCRIPT` 规则**：解析成 `RuleKind::Script(String)`（`crates/rurge-config/src/rule.rs`，名字原样，空名也收），与别的规则共用 `parse_kind`，所以 `AND` / `OR` / `NOT` 与规则集里都收。`requires-resolve` 是 `RuleParams` 的字段，所有规则类型都收、没有诊断，没有代码读它；`AND` / `OR` / `NOT` 的子规则不带参数，写了是 `W0003`。`pre-matching` 与 `SCRIPT` 一起写是错误 `E0014`（`` `SCRIPT` does not support pre-matching ``，同文件）。载入时 `SCRIPT` 给 `W0013`（可执行文件的 `INACTIVE_RULE_TYPES`，`crates/rurge/src/capabilities.rs`）；编译成 `Matcher::Unsupported("SCRIPT")`（`crates/rurge-rules/src/matcher.rs`），求值时不匹配，备注 `SCRIPT rules are not supported in this version; treated as no match`。`NOT,((SCRIPT,s))` 因此是匹配（`NOT` 把不匹配反过来）。
- **规则求值**：`Matcher::eval` 是同步的，交回 `Verdict`（`Match`、`NoMatch`、`NeedsResolve`、`NeedsProcess`、`NeedsConnection`）；驱动 `RuleEngine::run`（`crates/rurge-rules/src/engine.rs`）在顶层的规则上满足了"需要"之后再求一次（进程问一次、解析一次），需要经 `AND` / `OR` / `NOT` 与规则集往上传。`LazyResolver` 与 `LazyProcess` 两个 trait 是现成的注入办法。`EvalCtx` 里有整次求值共用的解析结果、进程、GeoIP 的缓存与备注，没有按名字的缓存。引擎里调求值的只有 `Engine::choose_policy_with`（TCP 的会话、HTTP 引擎的每个请求、UDP、内部的 DNS 会话都经它）；`rurge rule match` 自己建 `RuleEngine`，不经引擎；`pre_match` 是同步的，不跑规则之外的东西。
- **`[Host]`**：`script:` 的值解析成 `HostValue::Script(String)`（`crates/rurge-config/src/host.rs`，`script:` 不分大小写、去掉两头的空白、空名也收）。`rurge-dns` 的 `HostMap::build`（`crates/rurge-dns/src/hosts.rs`）建解析器时给 `W0027`（`` [Host] `{key}`: script `{name}` is not supported in this version; entry skipped ``）、跳过整条；所以 `rurge check` 看不到这条告警。查找（`crates/rurge-dns/src/resolver.rs` 的 `lookup_inner`）：字面的 IP → 规范化 → **`[Host]`**（`localhost`；`Ips` 不进缓存、`Alias` 再查、`Servers` 去问那些服务器且不进缓存、`System`）→ `.local` 与单标签 → `follow-interface` → 主缓存（LRU 2000 条，否定的答案 30 秒）→ 问上游并记进缓存。`[Host]` 在缓存之前。
- **fake-ip**：增强模式的应答器（`rurge-tun`）不调 `lookup`：`always-real-ip` 的名字只经 `TunDns::mapped`（同步，只给 `[Host]` 的 IP）找映射，其余直接给假地址；假地址背后的名字由引擎拨号时 `lookup`。
- **HTTP 引擎**：每个请求经 `Requests::serve`（`crates/rurge-http/src/engine.rs`）一个函数：求规则 → Header Rewrite → URL Rewrite（`302` / `307` / `reject` 短路，`header` 经 `Upstreams::retarget` 换目标、不重选策略，`retarget_request` 同时改 `Host`）→ Map Local（命中就短路）→ 请求的 Body Rewrite → 取上游连接 → 发出 → 应答的 Header Rewrite → 应答的 Body Rewrite → 交给客户端。为正文缓冲的判定与读法在 `crates/rurge-http/src/rewrite/body.rs`（`request_buffer`、`response_buffer`、`read_ahead`，上限 `REQUEST` 32 MiB、`RESPONSE` 10 MiB）；请求超限终止（HTTP/1.1 关连接、HTTP/2 重置这个流），应答超限退回直通（`ReadAhead::resumed`）；解压只认 `gzip`、`x-gzip`、`deflate`（`decode`），改过的正文去掉 `Content-Encoding` 与 `Transfer-Encoding`、设 `Content-Length`，不压回。每一代的东西经 `Routed::Go { route, key, pages, rewrite, capture }` 交给 `rurge-http`；嗅探的连接上的 `CONNECT` 与 HTTP/1.1 的绝对形式请求不过重写（`rewrite` 置成 `None`）。没有为脚本留的挂点。
- **脚本**（M2a）：`Config::scripts` 是认下来的 `Script` 的表（`crates/rurge-config/src/script.rs`），`ScriptKind` 的 `HttpRequest` / `HttpResponse` 带 `HttpScript { pattern, requires_body, max_size, binary_body_mode, full_header_mode }`，`Rule` 与 `Dns` 不带参数。不合的行（`W0050`）与被 `Reach` 拒绝的行（`W0033`）不进这张表、不占名字。运行器（`crates/rurge-script/src/runner.rs`）的 `Outcome::Done` 不带结果。没有任何东西把脚本接到守护进程上。
- **引用脚本名的检查**：没有。引用不存在的策略是 `E0007`（`crates/rurge-config/src/config.rs` 的 `validate`），只看 `[Rule]` 顶层规则的策略，不进规则集与子规则。M1 的叠加先对 Profile 单独类型化一遍，有错误就一个模块都不叠（M1 细化设计第 7.1 节第 3 步），所以 Profile 里引用只在模块里定义的策略，会让所有模块都叠不上。

## 3. 引用脚本名的检查（M3-D1 ～ D4）

### 3.1 两个错误（M3-D1）

- `SCRIPT,<名字>,…` 与 `[Host]` 的 `… = script:<名字>`：名字不是 `Config::scripts` 里任何一个脚本的名字，是 `E0025`；是，而它的类型不对（`SCRIPT` 要 `rule`，`script:` 要 `dns`），是 `E0026`。手册说引用不存在的名字让 Profile 校验失败（`scripting/rule.html`、`scripting/dns.html`），总设计第 6.2 节把类型不对也定成错误。
- 名字区分大小写，同 `[Script]` 的名字（M2 细化设计第 3.3 节）；空的名字也报 `E0025`。
- 错误是 `E` 级：照 `E0007` 的后果，`rurge check` 失败、`rurge run` 不起、重载保留旧的一代。
- 消息与提示在第 11 节：引用的名字照 `E0007` 的写法，认得出是一个名字的才写出来，没有别的值。

### 3.2 查哪些地方（M3-D2）

- `[Rule]` 的每一条与内联规则集（`[Ruleset <名字>]` 一节，`Config::rulesets`）的每一行，连同 `AND` / `OR` / `NOT` 里各层的子规则（照 `collect_rule_types` 递归的办法）；`[Host]` 的每一条。内联规则集的一行没有自己的位置，诊断落在这一节的位置上（同 `E0024` 对内联规则集的写法）。
- 规则集文件（`RULE-SET` 的外部资源与本地文件）里的 `SCRIPT` 不查：它们在运行时下载、编译，载入时看不到里面（同 `E0007` 不进规则集）。那里引用的名字在这一代里没有 `rule` 脚本时，运行时不匹配、带备注（第 5.7 节）。
- 与模块：照 `E0007` 的先例，Profile 单独类型化的那一遍也查——Profile 自己引用的脚本要自己定义；模块里的引用在叠了它之后的那一遍查，有错就是这个模块的错误，模块不叠、带 `load-error`（M1 细化设计第 7.1 节第 4 步）。模块里同名的脚本叠在最前、盖过 Profile 的（总设计第 6.2 节）：它的类型与 Profile 的引用不合时，那一遍有 `E0026`，这个模块不叠——一个模块不能悄悄地让 Profile 的 `SCRIPT` 规则永不匹配。

### 3.3 被 `Reach` 拒绝的行（M3-D3）

`[Script]` 的一行若只因为 `Reach` 被拒（下载到的文本里的本机路径，`W0033`，M2 细化设计第 6.1 节），名字检查把它当作定义了的：那一行的名字与类型记下来，引用它不报 `E0025`，类型不对照样报 `E0026`；这个脚本在运行时当作缺失（`SCRIPT` 不匹配，`script:` 回退）。理由是兼容性原则：拒绝本机路径是 rurge 自己的安全规矩，Surge 里这样的 Profile 是好的；若因此报 `E0025`，一份托管配置的副本会整个载不进来，使用者又改不了它。不合的行（`W0050`）不这样：手册说 Surge 拒绝这一行，引用它就是引用不存在的名字。

记下的名字只用于这项检查，不进 `Config::scripts`、`GET /v1/scripting` 与名字的重复检查（M2a 的"被拒的行不占名字"不变）。

### 3.4 `pre-matching`（M3-D4）

`SCRIPT` 与 `pre-matching` 一起写照旧是错误 `E0014`。总设计第 8.3 节写的是"给告警、这个参数不起作用"；手册 `rules/script.html` 只说 "The SCRIPT rule does not support the pre-matching flag"，而 rurge 对所有不支持 `pre-matching` 的规则类型都报 `E0014`（`crates/rurge-config/src/rule.rs`），`SCRIPT` 不另立一种。订正在第 17 节第 2 条。

## 4. 三个接口（M3-D5 ～ D7）

### 4.1 各在用它的 crate 里（M3-D5）

| crate | trait | 谁调 | 输入 | 交回 |
| ----- | ----- | ---- | ---- | ---- |
| `rurge-rules` | `RuleScripts` | 求值的驱动（第 5.3 节） | 会话、进程、目标的地址 | 匹配与否，或没有效果 |
| `rurge-dns` | `DnsScripts` | `[Host]` 的 `script:` 一支（第 6.2 节） | 域名 | 地址、服务器，或回到标准的解析 |
| `rurge-http` | `HttpScripts` | 请求与应答的两个挂点（第 7、8 节） | URL、方法、头、正文、状态 | 改法、直接答复、中止，或没有效果 |

- 输入与结果用这三个 crate 自己的类型（`SessionInfo`、`ProcessInfo`、`ResolvedAddrs`、`HeaderMap`、`Bytes`、`IpAddr`），不用脚本里的值。把输入变成脚本里的值、把脚本交回的值读成结果是引擎的事（M3b，第 10.4 节）。所以这三个 crate 不依赖 `rurge-script`，M3a 不加依赖的边。
- 三个方法都交回 `rurge_net::BoxFuture`，同 `LazyResolver`。挂接一律等到答复，不另设时限：宿主的答复由脚本自己的 `timeout` 限住（运行器的时限从进队列算起，M2 细化设计第 9.2 节）。
- "没有效果"的答复带一个字符串说为什么：运行器的结局名（`timeout`、`exception`、`out-of-memory`、`no-done`、`missing`、`disabled`、`cancelled`、`failed`，M2 细化设计第 9.4 节），或结果读不出的原因（第 10.4 节）。挂接只把它写进备注，不看它的内容。
- 宿主是一代一份：它要按名字找这一代的脚本，随一代建（第 10.4 节）。规则的随 `RuleEngine`，DNS 的随 `Resolver`，HTTP 的随每个请求的 `Routed::Go`。没有宿主时，三处的行为都与 M2a 之后的一样（第 1.2 节）。

### 4.2 签名（M3-D6）

```rust
// crates/rurge-rules/src/scripts.rs（新文件）
pub struct RuleScriptInput<'a> {
    pub session: &'a SessionInfo,
    pub process: Option<&'a ProcessInfo>,    // 问过之后的进程；没找到是 None
    pub resolved: Option<&'a ResolvedAddrs>, // 只在带 requires-resolve 时（第 5.4 节）
}
pub enum RuleAnswer { Matched(bool), NoEffect(String) }
pub trait RuleScripts: Send + Sync {
    fn run<'a>(&'a self, name: &'a str, input: RuleScriptInput<'a>) -> BoxFuture<'a, RuleAnswer>;
}

// crates/rurge-dns/src/scripts.rs（新文件）
pub enum DnsAnswer {
    Addresses { addrs: Vec<IpAddr>, ttl: Option<Duration> }, // 至少一个地址
    Servers(Vec<IpAddr>),                                     // 至少一个
    Standard(String),                                         // 回到标准的解析，字符串说为什么
}
pub trait DnsScripts: Send + Sync {
    fn run<'a>(&'a self, name: &'a str, domain: &'a str) -> BoxFuture<'a, DnsAnswer>;
}

// crates/rurge-http/src/scripts.rs（新文件）
pub type Fields = Vec<(String, Vec<u8>)>;  // 脚本交回的头：名字与值的字节，次序照它给的
pub struct RequestInput { pub id: u64, pub url: String, pub method: Method,
                          pub headers: HeaderMap, pub body: Option<Bytes> }
pub struct ResponseInput { pub id: u64, pub url: String, pub method: Method,
                           pub request_headers: HeaderMap,
                           pub status: StatusCode, pub headers: HeaderMap, pub body: Option<Bytes> }
pub struct Reply { pub status: Option<u16>, pub headers: Option<Fields>, pub body: Option<Bytes> }
pub enum RequestAnswer {
    Change { url: Option<String>, headers: Option<Fields>, body: Option<Bytes> }, // 三者都没有：原样继续
    Respond(Reply),
    Abort,
    NoEffect(String),   // 原样继续
    Invalid(String),    // 结果读不出：失败就关（第 9.2 节）
}
pub enum ResponseAnswer {
    Change { status: Option<u16>, headers: Option<Fields>, body: Option<Bytes> },
    Abort,
    NoEffect(String),
    Invalid(String),
}
pub struct Answered<A> { pub answer: A, pub log: Vec<String> } // log：debug = true 时 console 的输出
pub trait HttpScripts: Send + Sync {
    fn request<'a>(&'a self, script: &'a Arc<Script>, input: RequestInput)
        -> BoxFuture<'a, Answered<RequestAnswer>>;
    fn response<'a>(&'a self, script: &'a Arc<Script>, input: ResponseInput)
        -> BoxFuture<'a, Answered<ResponseAnswer>>;
}
pub struct HttpScripting {           // 一代一份，经 Routed::Go 交给每个请求（第 7.1 节）
    pub requests: Vec<Arc<Script>>,  // 认下来的 http-request 脚本，照 Config::scripts 的次序
    pub responses: Vec<Arc<Script>>, // 认下来的 http-response 脚本，同上
    pub host: Arc<dyn HttpScripts>,
}
```

- 规则与 DNS 的脚本按名字交给宿主，HTTP 的交 `Script` 本身：HTTP 的挂点要先用 `pattern`、`requires-body`、`max-size` 等参数选脚本、定缓冲，再交给宿主；规则与 DNS 的引用只有名字。
- 头的值在输入里是 `HeaderMap`（名字小写），交回时是字节：宿主按 latin1 把脚本里的字符串变成字节（第 10.4 节），挂点再检查名字与值合不合法（第 9.2 节）。这样头的检查与帧的检查都在 M3a，用替身就能测。
- 正文在输入里是解压之后、改写之后的字节（第 7.3、8.3 节）；文本模式的正文不是 UTF-8 时挂点不给（第 9.4 节），所以宿主可以放心地把它当 UTF-8 读。

### 4.3 结果的先后（M3-D7）

宿主读脚本交回的对象时（第 10.4 节）：`abort` 为真就是 `Abort`，别的键都不看；否则有 `response`（只请求脚本）就是 `Respond`，`url`、`headers`、`body` 不看；否则是 `Change`。`$done()` 与 `$done({})` 都是三者全空的 `Change`（手册：两者都原样继续，`$done()` 不中止）。手册没有说一个结果同时带 `abort` 与 `response` 怎样，这个先后是本设计定的：中止最强，直接答复次之。

## 5. `SCRIPT` 规则（`rurge-rules`，M3-D8 ～ D13）

### 5.1 匹配器（M3-D8）

`RuleKind::Script(名字)` 编译成新的 `Matcher::Script(Arc<str>)`，不再是 `Matcher::Unsupported("SCRIPT")`。求值时依次看：

1. 这次求值没有宿主（`RuleEngine` 没有 `with_scripts`）：不匹配，备注照旧是 `SCRIPT rules are not supported in this version; treated as no match`。M3a 的守护进程就是这样，看得见的行为不变。
2. 这次求值已经跑过这个名字（第 5.5 节）：照那一次的答复，`Matched(true)` 是匹配，`Matched(false)` 与 `NoEffect` 是不匹配。
3. 否则交回新的 `Verdict::NeedsScript`，并把名字记进 `EvalCtx` 的"要跑的脚本"（只记第一个：同一条规则里有几个要跑时一次跑一个）。

`Verdict` 多一种 `NeedsScript`。`AND` / `OR` / `NOT` 与规则集照传别的三种需要的办法往上传它；`still_needs` 的先后改成连接、进程、解析、脚本——脚本最贵，排在最后，前面的答复可能让它不必跑（`AND,((SCRIPT,a),(DOMAIN,b))` 在目标不是 `b` 时不跑 `a`）。`NOT` 照旧不把"还不知道"变成匹配。

### 5.2 宿主怎样交给求值（M3-D9）

`RuleEngine::with_scripts(self, scripts: Arc<dyn RuleScripts>) -> RuleEngine`，照 `with_network` 的样子。没有调它的 `RuleEngine`（`rurge rule match`、规则的各种用例、M3a 的守护进程）不跑脚本。`EvalCtx` 多两样：有没有宿主（只给匹配器第 1 步看）与按名字的答复（第 5.5 节）。

### 5.3 驱动（M3-D10）

`RuleEngine::run` 的每一条规则：求值，交回需要就满足它、再求一次，直到不再要什么。脚本那一种：

1. 求值之前清掉"要跑的脚本"；交回 `NeedsScript` 时取出它（取不到是代码的错：`debug_assert`，在发布版里当作不匹配）。
2. 进程还没问过就先问一次（同 `PROCESS-NAME`：会话的进程槽至多等 200 毫秒，总设计第 8.3 节），脚本的 `processPath` 要它。
3. 这条规则带 `requires-resolve`、目标是域名、这次求值还没有解析过：先解析，同 `NeedsResolve`——答案整次求值共用，解析失败照 IP 规则的做法走 `dns-failed`（第 5.4 节）。
4. 调宿主，答复记进按名字的答复，备注一条（第 5.6 节），再求这条规则。

进程至多问一次、解析至多一次、每个名字至多跑一次，所以一条规则的循环有界。规则的跟踪（`--explain` 用的 `TraceStep`）照旧每条规则一步，它的 `verdict` 是最后一次求值的。

### 5.4 `requires-resolve`（M3-D11）

- 写在顶层的规则上（子规则不带参数，同 `no-resolve`），作用于这条规则里所有的 `SCRIPT`；写在别的类型的规则上照旧没有效果、没有诊断。
- 带它的规则跑脚本之前先解析目标（第 5.3 节第 3 步），脚本的 `$request.dnsResult` 是这次解析的结果；目标本身是 IP 时不解析，`dnsResult` 是这个地址。不带它的不解析，`dnsResult` 是 `null`，即使这次求值前面的规则已经解析过（手册：缺省像 `no-resolve`）。
- 解析失败：同一条 IP 规则解析失败（`FINAL` 带 `dns-failed` 就用它，否则这个会话失败），脚本不跑。

### 5.5 一次求值里按名字只跑一次（M3-D12）

同一次求值里引用同一个名字的规则只跑这个脚本一次（手册；清单 L294），后面的规则直接用第一次的答复——即使后面那条带 `requires-resolve` 而第一次没带。缓存只活在这次求值里（`EvalCtx`），不跨会话、不跨请求：同一条连接上的每个 HTTP 请求各自求值（P4-D5），各自跑。

### 5.6 备注

每跑一次一条，写在这次会话的请求记录上：`` SCRIPT `{name}`: matched ``、`` SCRIPT `{name}`: not matched `` 或 `` SCRIPT `{name}`: ended without effect ({why}), treated as no match ``。`{why}` 是答复带的字符串（第 4.1 节）。答复取自缓存的不再记。

### 5.7 规则集里的 `SCRIPT`（M3-D13）

规则集（内联的、外部的与本地文件的）里的 `SCRIPT` 与 `[Rule]` 里的一样跑：手册的规则集页只说规则集里不能有 `FINAL` 与 `pre-matching`（`rules/ruleset.html`）。它要跑脚本时，照 `Matcher::Set` 往上传别的需要的办法传到驱动（第 5.3 节）。`requires-resolve` 只看 `[Rule]` 的顶层规则（第 5.4 节），所以规则集里的 `SCRIPT` 不为脚本解析，`dnsResult` 是 `null`。规则集文件载入时看不到（第 3.2 节）：它引用的名字在这一代里没有 `rule` 脚本时，宿主答没有效果（`missing`），这一行不匹配、带第 5.6 节的备注，同手册"脚本缺失时当作不匹配"。这种引用不报 `E0025` 是与 Surge 可能不同的地方（手册没说规则集文件里引用不存在的名字怎样），登记进兼容性清单 L265。

规则集文件里的 `SCRIPT` 并不让下载到的文本多出权力：它只能引用 Profile 自己 `[Script]` 里定义的脚本，决定的只是这个脚本在哪些会话上被问一次，同规则集本来就能决定这些会话走哪个策略。

### 5.8 `$request`

脚本看到的各键从哪里来（M3b 照这张表转，第 10.4 节）：

| 键 | 来处 | 没有时 |
| -- | ---- | ------ |
| `hostname` | `dst_host`（域名，或 IP 的文字） | — |
| `destPort` | `dst_port` | — |
| `sourcePort`、`sourceIP` | `src` | — |
| `protocol` | `protocol` 是 `HTTP`、`HTTPS`、`QUIC`、`STUN` 之一时就是它，否则按传输层写 `TCP` 或 `UDP`（手册只列这六种） | — |
| `processPath` | 问过之后的进程的完整路径 | `null` |
| `userAgent`、`url` | 经 HTTP 引擎的请求的 `User-Agent` 与 URL | `null` |
| `listenPort` | `in_port`，与请求记录的 `listenPort` 相同 | — |
| `dnsResult` | `{v4Addresses, v6Addresses}`，第 5.4 节 | `null` |

`processPath` 三个平台都给（总设计第 8.3 节；手册写的是 Mac）。

## 6. `[Host]` 的 `script:`（`rurge-dns`，M3-D14 ～ D18）

### 6.1 成为查找的一支（M3-D14）

- `ResolverDeps` 多一项 `scripts: Option<Arc<dyn DnsScripts>>`，照 `system` 的样子注入。`HostMap::build` 有宿主时把 `HostValue::Script(名字)` 读成新的 `HostAction::Script(Arc<str>)`；没有宿主时照旧给 `W0027`、跳过整条（第 1.2 节）——跳过意味着后面的条目还能匹配这个名字，所以要在建表时定，不能等到查找时。
- `HostAction` 多这一种之后，匹配它的四处：
  - `lookup_inner` 的 `[Host]` 链：新的一支（第 6.2 节）。
  - `Resolver::forward`（应答器转发 A / AAAA 之外的查询与池不收的名字）：落进 `_`，问主服务器，不跑脚本——脚本只给地址。
  - 引擎的 `use-local-host-item-for-proxy`（`Engine` 拨号前钉住地址的那一段）：落进 `_`，名字原样交给代理。手册 `dns/local-dns-mapping.html`："It only works for local DNS mapping records using IP addresses; `server:` and `script:` items are not affected."
  - `rurge-tun` 的 `TunDns::mapped`：那个 `match` 是穷尽的，加一支交回 `None`（不是地址，第 6.5 节）。
- 代理服务器的主机名照旧不看 `[Host]`（`proxy_hostnames`），所以从不为它们跑脚本。

### 6.2 这一支怎样查（M3-D15）

`lookup_inner` 走到 `HostAction::Script(名字)` 时，`current` 是规范化之后、跟过别名之后的名字：

1. 不带 `bypass_cache` 时先看主缓存里 `current` 的条目：新鲜、来源是 `script:<名字>` 的照它答（来源 `Source::Cache { stale: false }`）；过期的、来源不同的、没有的都不用，往下。
2. 跑脚本，`$domain` 是 `current`；同时在途的合并（第 6.4 节）。
3. 照答复：
   - `Addresses { addrs, ttl }`：照 `[Host]` 的地址交给调用方（`from_ips`，来源新的 `HostKind::Script`，显示成 `host(script)`）。`ttl` 大于 0 时记进主缓存（第 6.3 节），否则不记。
   - `Servers(地址)`：问这些服务器，每一个是 53 号端口上的明文 DNS（`UpstreamSpec::Udp`，手册：server "must be a valid IPv4/IPv6 address in string form"）；照 `[Host] server:` 的一支经 `query_coalesced` 去问，来源 `host(script)`，不进缓存。这些上游每次现建，不放进 `host_upstreams` 那张表：那张表按 `[Host]` 写死的列表留着、一代里不清，脚本的列表每次可以不同，放进去会一直长。
   - `Standard(为什么)`：回到标准的解析——从 `.local` 与单标签那一步往下（`follow-interface`、主缓存、问主服务器并记进缓存），不再看别的 `[Host]` 条目与系统的 hosts 文件（两者都在 `[Host]` 链上，这一支已经是链上命中的那一条）。手册：`$done({})` "makes Surge fall back to standard DNS resolution for the domain"。
4. 每跑一次一条 DEBUG 日志（`rurge_dns::resolver`，`rurge dns lookup --trace` 看得到）：名字、脚本名、交回的是哪一种、回到标准解析时为什么。名字只进 DEBUG，同别的 DNS 日志。

### 6.3 缓存（M3-D16）

- 脚本的答案与标准的解析共用主缓存（手册："to add the result to the DNS cache"）：`GET /v1/dns` 列出它们，`server` 一栏是 `script:<名字>`；`POST /v1/dns/flush` 与网络的变化清掉它们；每一代的解析器各建一份缓存，换代时随旧的一代去掉。
- 两条规矩，让脚本的答案只由脚本那一支给出：
  - 脚本那一支只认新鲜的、来源是 `script:<这个名字>` 的条目；过期的不给，也不"先给旧的、在后台刷新"——脚本没有可以刷新的上游。
  - 标准解析的主缓存那一步不认来源以 `script:` 开头的条目，新鲜的、过期的都当作没有，问过上游之后 `record` 换掉它。不然脚本交回 `Standard` 时，主缓存那一步会把这个脚本过期的答案当作旧答案给出去，再在后台问上游。上游的名字（`UpstreamSpec` 的 `name()`）都是地址或 URL，不会以 `script:` 开头。
- 记进缓存的条目：`CachedAddrs { v4, v6, ttl, v6_queried: true, source: "script:<名字>" }`。`v6_queried` 为真：脚本被问的是整个名字，不分地址族，它没给 IPv6 地址就是没有。
- `ttl` 至多 `2147483647` 秒（2^31 − 1，RFC 2181 第 8 节 TTL 的上界），大的照它记。缓存的 `put` 把 TTL 加到当前时刻（`Instant::now() + ttl`），不设上界时一个很大的数会让加法溢出、panic。
- 没带 `ttl`（或是 0）：不进缓存，每次查找都跑一次脚本。这是总设计第 8.4 节留给 M3 的"没带 `ttl` 时缓存多久"的答案：手册说带 `ttl` 是为了"avoid repeated lookups"，反过来说不带就不缓存，同 `[Host]` 的 IP（TTL 0，不进缓存）。

### 6.4 同时在途的合并（M3-D17）

同一个（脚本名，名字）同时只跑一次，后来的调用方等第一个的答复。照 `query_coalesced` 的办法（`watch` 与在途的表）：另一张表，键是这一对，不与 `inflight` 共用（脚本名里可以有任何字符，拼成一个字符串的键可能撞上）；第一个调用方消失了（它的会话被取消），等的那一个自己去跑；带 `bypass_cache` 的调用方不等别人的。理由：打开一个页面时许多会话同时解析同一个名字，不合并就各自排进运行器的队列，每一次都可能用满脚本的 `timeout`。

### 6.5 fake-ip 与增强模式（M3-D18）

- 增强模式的应答器不调 `lookup`：映射到脚本的名字照别的名字拿假地址，脚本在引擎拨号、解析假地址背后的名字时跑——直连的会话会跑；走代理的会话把名字交给代理、不在本机解析，不跑（同手册说的 `[Host]` 对走代理的请求不起作用）。
- `always-real-ip` 的名字：应答器只经同步的 `TunDns::mapped` 认 `[Host]` 的 IP。映射到脚本的，`mapped` 交回 `None`，应答器照旧把查询转发给主服务器，脚本不跑，客户端拿到的是主服务器的答案。这是限制：手册说 `[Host]` 也作用于 fake-IP 的应答器，让应答器为这样的名字跑脚本要在 `rurge-tun` 里另加一条异步的路，不在 M3 的三个 crate 里。登记进兼容性清单 L544 与 M3a 计划的延后事项，去向以后的里程碑。

### 6.6 脚本缺失与开关

有宿主而这一代没有这个名字的 `dns` 脚本——只可能是被 `Reach` 拒绝的那一行（第 3.3 节；别的缺失在载入时是 `E0025`）——宿主答 `Standard("missing")`；`scripting` 开关关着时答 `Standard("disabled")`（第 10.4 节）。两者都回到标准的解析。

## 7. `http-request` 脚本（`rurge-http`，M3-D19 ～ D23）

### 7.1 载体与不跑的请求（M3-D19）

- `Routed::Go` 多一个字段 `scripts: Option<Arc<HttpScripting>>`（第 4.2 节），照 `rewrite` 的样子由引擎每个请求给一次。它是 `None`：`scripting` 开关关着；这一代没有 `http-request` 与 `http-response` 脚本；规则选的策略是 REJECT 一族（同 `rewrite`，阶段 4 M3 设计第 8.4 节）；没有宿主（M3a 的守护进程总是这样，第 1.2 节）。
- `Requests::serve` 里，`rewrite` 被置成 `None` 的两种请求——嗅探的连接上的 `CONNECT`、嗅探的 HTTP/1.1 连接上带绝对形式请求行的——`scripts` 也置成 `None`：前者是客户端自己的隧道，后者是客户端已经发给它自己的代理的请求，都不是这个引擎处理的 URL（阶段 4 M3 设计第 8.1 节、M3-D29）。
- 升级与隧道（`needs_h1`）不跑脚本，同 Body Rewrite：它们的正文不是一个 HTTP 消息的正文，应答也不经应答一侧的处理。没有 URL 的请求（`url` 是 `None`）不跑。
- Map Local、`302` / `307` / `reject` 短路了的请求不跑：它们在挂点之前就答复了。手册的次序（`http/overview.html`：URL Rewrite、Map Local、脚本）也是这样。

### 7.2 选哪一个脚本（M3-D20）

- 比的是 URL Rewrite 之后的 URL（`header` 改过目标的是新的 URL）——手册说脚本在 URL Rewrite 之后，所以它看到的是改写之后的请求。
- 照 URL Rewrite 的三个候选（`rewrite::url::candidates`：请求的 URL、主机换成 `Host` 头的、主机换成连接的目标的）各比一次，任何一个匹配就算匹配。手册写的第三个是"SNI 的主机名"；解密的连接上目标就是 SNI 的主机名，明文的连接上是嗅探到的或客户端请求的目标——同阶段 4 对 URL Rewrite 的读法（阶段 4 M3 设计第 6.2 节），两处不另立一种。
- 按 `HttpScripting::requests` 的次序（就是 `[Script]` 里认下来的次序，模块的在 Profile 的之前，M2 细化设计第 3.3 节）第一个匹配的运行，每个请求至多一个（手册："the first enabled http-request script in the profile whose pattern matches wins"）。rurge 没有停用单个脚本的写法，认下来的都是"启用的"。
- 选在 Map Local 之后、请求的 Body Rewrite 读正文之前，因为缓冲在那时一次定下来（第 7.3 节）；这两步之间 URL 不变。

### 7.3 为脚本缓冲请求正文（M3-D21）

选中的脚本带 `requires-body` 时，请求正文要整个读进来。与请求的 Body Rewrite 共用一次读：

1. 能不能读整个：照 `request_buffer`——chunked（有 `Transfer-Encoding`）、带 `Expect: 100-continue`、HTTP/2 上没有长度的，`Buffer::Skip`。这样的请求不为脚本缓冲：脚本照跑、没有 `$request.body`，头的改动照样生效，交回的 `body` 不套用、记一条备注（手册："正文不能改"）。HTTP/2 上没有长度的请求手册没有提，它是 HTTP/2 上的 chunked，照阶段 4 对 Body Rewrite 的做法一起算进来。
2. 读多少：脚本的上限是 `max-size`，`-1` 与大于 32 MiB 的都是 32 MiB（总设计第 2.3 节第 20 条：硬上限请求一侧 32 MiB）；Body Rewrite 也要读时，一次读到两者中大的那一个（Body Rewrite 的是 `REQUEST`，32 MiB）。超过就照阶段 4 终止这个请求：HTTP/1.1 关连接、HTTP/2 重置这个流，不拨号（手册："the connection is rejected with an error"）。
3. Body Rewrite 照旧先做（第 7.4 节）。脚本拿到的是 Body Rewrite 之后的正文；它比脚本的上限长（Body Rewrite 可能把正文改长）也终止这个请求——脚本的上限说的是"为脚本缓冲的正文"。
4. 请求一侧不为脚本解压：脚本拿到的正文与它看到的头相合。Body Rewrite 改过的正文已经解开、去掉了 `Content-Encoding`；没改的照原样，带着原来的 `Content-Encoding`。手册只对应答说了"decompressed"。
5. 正文是空的：`$request.body` 没有（手册："Only present when ... the body is not empty"）。

不带 `requires-body` 的脚本不读正文，正文在脚本跑完之后照旧流向上游。

### 7.4 挂点与次序（M3-D22）

挂点在请求的 Body Rewrite 之后、取上游连接之前（`Requests::serve` 里 Body Rewrite 交回 `Request<ReadAhead<Incoming>>` 的那一处，阶段 4 设计第 6.2 节给脚本留的位置）。总设计第 8.1 节已经定了：手册一处说请求脚本"在规则匹配之前"，rurge 照阶段 4 的 P4-D5 每个请求先求规则——脚本改了 URL 也不重选策略，同 URL Rewrite 的 `header`。

脚本看到的：

- `url`：URL Rewrite 之后的 URL；`method`。
- `headers`：此刻的请求头去掉逐跳的头之后的那些——`HOP_BY_HOP` 的九个与 `Connection` 点名的（`crates/rurge-http/src/headers.rs` 的 `strip`，照 `Keep::NONE` 算）。所以 `Proxy-Authorization` 从不交给脚本：经 rurge 的代理来的是给 rurge 的凭据，嗅探的连接上的是客户端给它自己的代理的（发出之前去逐跳头的那一步照旧按 `Keep` 决定发不发，阶段 4 M1 设计第 8.7 节、M3 设计第 8.1 节），都不是交给源站的请求的一部分。HTTP/2 的请求另有一个 `host`，值是请求目标的 authority（HTTP/2 的请求没有 `Host` 头；发给 HTTP/1.1 的上游时 rurge 也是这样拼出 `Host` 的），让脚本在两个版本上一样地读 `Host`。同名的头怎样交给脚本在第 9.3 节。
- `body`：第 7.3 节。
- `id`：这个请求的记录的 id（`handle.id()`）写成十进制的字符串；同一个请求的应答脚本拿到同一个（手册："stable between the http-request script and the paired http-response script"）。重发的请求用同一个记录，所以 id 不变。

宿主答复之前这个请求停在挂点上，不另设时限（第 4.1 节）；等待时这个请求被取消（客户端走了、停止、杀掉）就照阶段 4 结束它。

### 7.5 结果的套用（M3-D23）

宿主交回 `Answered<RequestAnswer>`。先把 `log` 记进备注（第 9.5 节），再照答复：

- `NoEffect(为什么)`：原样继续，备注一条（第 9.5 节）。
- `Invalid(为什么)`：失败就关（第 9.2 节）。
- `Abort`：结束记录（`Failed`，`` aborted by http-request script `{name}` ``），HTTP/1.1 关连接、HTTP/2 重置这个流，不拨号。
- `Respond(Reply)`：照 Map Local 的直接答复写——状态缺省 200，头照第 9.2 节检查，正文照 `Content-Length` 写出；记录 `Completed`，备注 `` answered by http-request script `{name}` ``。不连上游，不过应答一侧的 Header Rewrite、Body Rewrite 与应答脚本（总设计第 2.3 节第 22 条）。`HEAD` 的请求不写正文。
- `Change { url, headers, body }`，三者都没有时原样继续：
  - `url`：解析成新的 URL，scheme 只能是 `http` 或 `https`、要有主机，否则是 `Invalid`。照 URL Rewrite 的 `header` 换拨号的目标与对上游的 TLS（`Upstreams::retarget`、`origin`、`retargeted` 的记账），换请求目标的路径与查询；不重选策略。**不改 `Host`**：不用 `retarget_request` 里插入 `Host` 的那一步，HTTP/2 的请求保留客户端给的 authority（手册："this does not update the `Host` header field"）。这个请求因此算换过目标，嗅探的连接上的 `Proxy-Authorization` 照阶段 4 不再发出（阶段 4 M3 设计第 8.1 节）。应答脚本与应答一侧的重写之后看到的是这个新的 URL（阶段 4 对 URL Rewrite 的做法）。
  - `headers`：换掉全部端到端的头（第 9.1 节）。逐跳的头不归脚本：输入里没有它们，交回里写了的丢掉；请求原有的逐跳的头留着，发出之前照旧由去逐跳头的那一步按 `Keep` 处理。`Host` 改了照 Header Rewrite 改 `Host` 的办法（阶段 4 M3 设计第 7.4 节：HTTP/1.1 的上游照写的发、HTTP/2 的上游成为请求目标的 authority，`HostChange::Changed`）；`Host` 去掉了照 Header Rewrite 保留原来的、备注一条（"Host cannot be removed"）。
  - `body`：只在为脚本缓冲了正文时套用（第 7.3 节）；没有缓冲的不套用、备注一条。
  - 帧照第 9.1 节；不合就是 `Invalid`。
  - 套用之后记录的 URL 照阶段 4：记录留请求来时的 URL，请求离开时的样子进抓包的"发出"一侧（`slot.leaving`）。

## 8. `http-response` 脚本（`rurge-http`，M3-D24 ～ D27）

### 8.1 选哪一个（M3-D24）

- 应答头到了之后、在应答的 Body Rewrite 之后跑（第 8.3 节）。比的是这个请求最终的 URL：URL Rewrite 与请求脚本的 `url` 改过的是改过的（同阶段 4 应答一侧的重写比的那一个）。候选同第 7.2 节；手册的应答页只说"比请求的 URL"，没有说换 `Host` 与 SNI 再比，rurge 两种脚本用同一个比法。
- 按 `HttpScripting::responses` 的次序第一个匹配的，每个应答至多一个。
- 不跑的请求同第 7.1 节；另外：请求脚本直接答复或中止了的、Map Local 答复的、rurge 自己答复的（错误页、拒绝）都没有上游的应答，不跑；`101` 升级成功之后没有应答脚本（它在第 7.1 节就不跑）。
- 选在应答的 Body Rewrite 读正文之前，因为缓冲一次定下来（第 8.2 节）。

### 8.2 为脚本缓冲应答正文（M3-D25）

选中的脚本带 `requires-body`、这个应答能带正文（`response_buffer`：不是 `HEAD` 的应答，不是 1xx、204、304）时，应答正文要整个读进来。与应答的 Body Rewrite 共用一次读：

1. 读多少：脚本的上限是 `max-size`，`-1` 与大于 32 MiB 的都是 32 MiB（总设计第 2.3 节第 20 条）；Body Rewrite 也要读时，一次读到两者中大的那一个（Body Rewrite 的是 `RESPONSE`，10 MiB）。超过就照阶段 4 退回直通（`ReadAhead::resumed`）：读到的与没读的照原样交给客户端，Body Rewrite 与脚本都跳过，各一条备注（手册："falls back to passthrough mode: the script is skipped for this request and a note is attached"）。
2. 读到的不超过总的上限而比 10 MiB 长：Body Rewrite 跳过，备注同阶段 4 的超限备注；脚本照下面几步。
3. Body Rewrite 照旧先做；脚本看到它改写之后的正文（清单 L576）。
4. 解压：Body Rewrite 改过的已经解开；没改的照 `Content-Encoding` 用 `decode` 解开（同 Body Rewrite 的三种：`gzip`、`x-gzip`、`deflate`），上限是脚本的上限。解不了（`br`、`zstd`、别的编码、坏的数据）或解开之后超过上限：跳过脚本、备注一条，应答照 Body Rewrite 之后的样子交付（总设计第 2.3 节第 21 条）。
5. 正文是空的：`$response.body` 没有。

不能带正文的应答（`HEAD` 的应答、1xx、204、304）不缓冲：带 `requires-body` 的脚本照跑、没有 `$response.body`，交回的 `body` 丢掉、备注一条（这些应答写不出正文）。这是总设计第 8.2 节"HTTP/2 上没有正文的应答同时命中应答脚本与 Body Rewrite 要对"的做法：两者都不读正文、都不写正文，应答的帧不动（第 13 节有一条用例）。

不带 `requires-body` 的脚本不读正文：应答头一到就跑（Body Rewrite 不读正文时），正文在脚本跑完之后照旧流向客户端。

### 8.3 挂点（M3-D26）

挂点在应答的 Body Rewrite 之后、交给客户端之前（`Requests::serve` 里应答的 Body Rewrite 之后、设状态与 `Tail` 之前，阶段 4 设计第 6.2 节的位置）。`101` 在应答一侧的处理之前就交回了，不到这里。

脚本看到的：

- `$request`：`url`（第 8.1 节比的那一个）、`method`、`headers`（请求离开时的端到端的头：请求脚本与 Header Rewrite 改过之后、去掉逐跳的头，同第 7.4 节）、`id`（同第 7.4 节）。请求的头在请求发出之前克隆一份留给应答脚本，只在这个请求选中了应答脚本时才留（第 8.1 节的选法只看 URL，发出之前就能定）。
- `$response`：`status`；`headers`（此刻的应答头去掉逐跳的头）；`body`（第 8.2 节）。应答头里 `Content-Encoding` 照原样给，即使正文已经为脚本解开：脚本看到的是上游说的编码，它交回正文时 rurge 照第 9.1 节处理这个头。

### 8.4 结果的套用（M3-D27）

- `NoEffect`、`Invalid`：同第 7.5 节（`Invalid` 在应答一侧是 502 错误页）。
- `Abort`：结束记录（`Failed`，`` aborted by http-response script `{name}` ``），HTTP/1.1 关连接、HTTP/2 重置这个流，应答不交给客户端（手册："aborts the connection instead of delivering the response"）。
- `Change { status, headers, body }`：
  - `status`：100 ～ 599 之外是 `Invalid`；改成 1xx 或 101 是 `Invalid`——1xx 不是一个应答的终点，rurge 不替脚本走升级。改成 204、304 而应答带着正文：正文丢掉、备注一条（帧照第 9.1 节重算）。记录的 `statusCode` 是改过的。
  - `headers`：换掉全部端到端的头，同第 7.5 节。
  - `body`：只在为脚本缓冲了正文时套用。不带 `requires-body` 的脚本交回 `body`：中止这个连接，同 `Abort`，备注说为什么（手册："A script running without `requires-body` must not return a body; doing so aborts the connection"）。带 `requires-body` 而这一次没有缓冲（超限退回直通的不会跑到这里；不能带正文的应答）：丢掉、备注一条。
  - 帧照第 9.1 节。

## 9. 结果的检查（`rurge-http`，M3-D28 ～ D31）

### 9.1 帧（M3-D28）

脚本改的头与正文要与发出去的正文相合。规矩分两种情形，看 rurge 手里有没有整个正文：

- **rurge 手里有整个正文**（为脚本或为 Body Rewrite 缓冲了，或脚本交回了正文）：rurge 照它手里的正文自己定帧——`Content-Length` 是它的长度，没有 `Transfer-Encoding`；应答一侧另外，正文为脚本解开过（第 8.2 节第 4 步）而交回了正文时，去掉 `Content-Encoding`（同 Body Rewrite，P4-D13 不压回）。脚本交回的头里写了这几个：`Content-Length` 恰好一行、等于正文的长度，照写；别的（几行、不等于、`Transfer-Encoding`）在请求一侧是 `Invalid`——手册要请求脚本不写与正文不一致的头（"such as a wrong `Content-Length`"）——在应答一侧照 rurge 定的帧换掉、备注一条。应答一侧宽一些，是因为手册的例子就是把 `$response.headers` 整个拿来改了再交回（"`let headers = $response.headers; ...; $done({headers})`"），而 `$response.headers` 里的 `Content-Length` 是上游压缩之后的长度，交回解开、改写之后的正文时它必然不对；手册的应答页也没有"拒绝"那一句。
- **rurge 手里没有整个正文**（正文在脚本跑完之后照旧流过去）：脚本交回的头里 `Content-Length` 与 `Transfer-Encoding` 两个名字的行要与脚本跑之前的完全相同（同 Header Rewrite 的比法，阶段 4 M3 设计第 7.3 节）；不同就是 `Invalid`——此时 rurge 不知道正文有多长，改了的帧必然与正文对不上。

两种情形里，正文与帧都由 rurge 写出：脚本的头不能让一个请求或应答带着两种互相矛盾的长度离开 rurge。

### 9.2 失败就关（M3-D29）

`Invalid` 的情形：`url` 读不出、不是 `http` 或 `https`、没有主机；头的名字不是合法的头名（RFC 9110 的 token）或值里有 CR、LF、NUL（`HeaderName` / `HeaderValue` 收不下的）；第 9.1 节的帧不合；`status` 不合；`response` 里的这几样不合；宿主读脚本交回的值时类型不对（M3b，第 10.4 节：`url` 不是字符串、`body` 既不是字符串也不是字节、`headers` 两种形式都不是……）。

照阶段 4 Header Rewrite 改到帧的做法：请求一侧不拨号，给 502 错误页（这一代没有错误页时 HTTP/1.1 关连接、HTTP/2 重置这个流）；应答一侧不交付上游的应答，给 502 错误页。记录 `Failed`，备注 `` http-request script `{name}` failed: {为什么} ``（应答一侧是 `http-response`）。`{为什么}` 只说哪一样不合，不带值：头的值、正文可能是凭据。

理由：脚本交回的东西 rurge 读不懂时，任何"尽量用"的办法都可能把一个改了一半的请求发出去；关掉是看得见的失败，悄悄地发出去不是。

### 9.3 同名的头交给脚本（M3-D30）

- 名字一律小写（`HeaderMap` 只存小写的名字；客户端发的大小写在 rurge 收下时就没有了）。
- 对象形式（缺省）：同名的几行接成一个值，中间是 `", "`；`cookie` 用 `"; "`（RFC 9113 第 8.2.3 节把几个 `cookie` 接起来的写法）。`set-cookie` 不接：它的值里有逗号，接起来就拆不开了；对象形式只给它的第一行（要全部的用 `full-header-mode`）。这是总设计第 2.3 节第 19 条留给 M3 的答案。
- `full-header-mode`：`{field, value}` 的数组，一行一项。同一个名字的几行照到达的次序；不同名字之间的次序没有留下来（`HeaderMap` 按名字分组），数组照 `HeaderMap` 的次序给。总设计第 8.1 节写的"保留重复与次序"因此只做到了同名之间的次序，订正在第 17 节。
- 值按 latin1 交给脚本：每个字节成为一个码位相同的字符（同 Fetch 标准的 ByteString），脚本交回时再变回字节，所以非 ASCII 的值原样往返。这件事在 M3b 的宿主里做（第 10.4 节），M3a 的输入是 `HeaderMap`、交回是 `Fields`（字节）。
- 交回的头：两种形式都收（手册：`full-header-mode` 时"may then also be either form"；不带它时也收数组，rurge 不另立一种拒绝）。名字不分大小写地看作同一个；数组里同名的几项成为几行；对象里一个名字一个值。

### 9.4 文本模式的正文（M3-D31）

不带 `binary-body-mode` 时正文以 UTF-8 的字符串交给脚本。正文不是合法的 UTF-8（二进制的、或没有解开的编码）：不给 `body`，当作没有缓冲——脚本照跑，交回的 `body` 不套用，备注一条（`` http-request script `{name}`: the body is not UTF-8, so it was not given to the script ``，应答一侧同样）。不把它用替换字符读成字符串：那样交回时正文被悄悄改坏。`binary-body-mode` 时正文以字节交给脚本，不检查。

### 9.5 备注

每次运行至少一条，写在这个请求的记录上（阶段 4 的 `add_note`），只有脚本名、结局与原因，不带头、正文、URL 的查询与 `argument`：

| 情形 | 备注 |
| ---- | ---- |
| 原样继续（`Change` 三者都没有） | 不记 |
| 套用了改动 | `` http-request script `{name}` changed the {url, headers, body 里改了的} `` |
| 直接答复 | `` answered by http-request script `{name}` `` |
| 中止 | `` aborted by http-request script `{name}` ``（应答一侧多一种：不带 `requires-body` 交回了正文） |
| 没有效果 | `` http-request script `{name}` ended without effect ({why}) `` |
| 读不懂 | `` http-request script `{name}` failed: {why} `` |
| 正文没有交给脚本、交回的正文没有套用、超限跳过、解不开跳过 | 各一条，说原因 |

应答一侧把 `http-request` 换成 `http-response`。`debug = true` 时宿主交回脚本里 `console.log` 的输出（总设计第 7.7 节），挂点把它们接在这次运行的备注之前：至多 16 行，每行照日志文件的截断（M2 细化设计第 8 节，512 KiB 之外截断），多的再记一条 `` … {n} more lines `` ——一个请求的备注不能被一个脚本写满。

## 10. M3b：接上引擎（等 M2b，M3-D32 ～ D37）

本节在 M2b 做完之后才做：它要 M2b 的执行者（`QuickJs`）与引擎的接线（M2 细化设计第 11.2、11.5 节）。函数与类型的名字照 M2b 落下的代码定，M3b 的计划核对它们；这里定的是做法。

### 10.1 脚本与宿主之间的值（`rurge-script`，M3-D32）

```rust
// crates/rurge-script/src/value.rs（新文件）
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Bytes(Bytes),                  // 脚本里的 Uint8Array（与 ArrayBuffer）
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),  // 照脚本里 Object.keys 的次序
}
```

- 引擎把四种挂接的输入写成 `Value`，执行者把它变成脚本里的值；脚本交给 `$done` 的值，执行者在 `$done` 被调的那一刻变成 `Value`（之后运行时就丢掉了，第 10.3 节），引擎再把它读成第 4.2 节的答复。`rurge-script` 因此不认识 HTTP、规则、DNS 的类型，第 4.1 节"这三个 crate 不依赖 `rurge-script`"的另一半：`rurge-script` 也不依赖它们（总设计第 4 节）。
- 只有这七种。脚本里的值变成 `Value` 时：`undefined` 的属性不收（对象里没有这个键），数组里的 `undefined` 是 `Null`（同 `JSON.stringify`）；`$done()` 与 `$done(undefined)`、`$done(null)` 都是空的 `Object`（手册：`$done()` 同 `$done({})`）；函数、`Symbol`、`BigInt`，与 `Date`、`Map`、`Set` 这类不是普通对象、数组、`Uint8Array`、`ArrayBuffer` 的对象，没有对应的种类，变不成——这次的结果读不出（第 10.4 节）。
- 层数至多 32：更深的变不成。这也挡住了自己引用自己的对象。大小不另设上限：脚本能造出的值受它的内存上限限住（`--script-memory-limit`），变出来的 `Value` 至多同样大。

### 10.2 `ScriptJob` 的输入与交回的结果（`rurge-script`，M3-D33）

```rust
pub enum Input {
    Cron { cronexp: String },                  // M2
    Event { name: String },                    // M2
    Rule { request: Value },                   // $request（第 5.8 节）
    Dns { domain: String },                    // $domain
    HttpRequest { request: Value },            // $request（第 7.4 节）
    HttpResponse { request: Value, response: Value }, // $request、$response（第 8.3 节）
}
pub struct ScriptJob {
    pub script: Arc<Script>,
    pub text: Option<Arc<str>>,
    pub input: Input,
    pub report: Arc<Report>,   // M3 加的：执行者写，提交它的一方读
}
pub struct Report {
    pub result: Mutex<Option<Result<Value, String>>>, // $done 的值；Err 是它为什么变不成 Value
    pub log: Mutex<Lines>,                            // debug = true 的 http-* 脚本的 console.log
}
```

- **运行器的 `Outcome` 不改**：`Done` 照旧不带结果。M2 细化设计第 9.1 节写的是"M3 要请求与应答的结果时给它加上"；本设计改成经 `ScriptJob::report` 交回——运行器对 `J` 一无所知（第 9.1 节），结果的种类随输入变（四种挂接各要各的），放进 `Outcome` 就要让运行器认识它们，或让 `Outcome` 带一个运行器不懂的值。提交的一方留一份 `Arc<Report>`，等到 `RunHandle` 交回之后读：执行者在返回之前写完，运行器在执行者返回之后才送出结局，所以读的时候已经写好了。订正在第 17 节。
- `result`：调过 `$done` 才有（结局是 `Done`）。没有调就结束的（`Timeout`、`NoDone`……）是 `None`，引擎只看结局。
- `log`：只给 `debug = true` 的 `http-request` 与 `http-response` 脚本（总设计第 7.7 节），至多 16 行、每行照日志文件的截断（M2 细化设计第 8 节），多的只数个数（第 9.5 节）。日志文件照旧全写：这一份是给请求的备注的。别的类型与不带 `debug` 的不收。

### 10.3 执行者里的互换（M3-D34）

M2b 的执行者（M2 细化设计第 11.2 节第 3 步）装输入时：

- `Rule`、`HttpRequest`：`$request` 是 `request` 变成的对象；`HttpResponse` 另有 `$response`；`Dns`：`$domain` 是字符串。各种的 `$script.type` 是它的类型名；`$script.binaryBodyMode` 是 `http-*` 脚本的 `binary-body-mode`，别的总是 `false`（M2 细化设计第 11.3 节）。
- **字节**：`Value::Bytes` 变成 `Uint8Array`（安全的接口，总设计第 3.4 节）。脚本交回的 `Uint8Array` 与 `ArrayBuffer` 经总设计第 3.4 节的 latin1 往返变回字节：rurge 自己的一段 JavaScript 按块把它写成每个字符不超过 `0xFF` 的字符串，Rust 逐个字符取回字节（P5-D6）；这段代码随全局装进每次运行，脚本看不到它的名字（装在一个闭包里，不挂在 `globalThis` 上）。
- **头的对象**：`$request.headers` 与 `$response.headers`（对象形式）按名字不分大小写地读写：`headers["Content-Type"]` 与 `headers["content-type"]` 是同一个，写入一个已有的名字换掉它的值，`delete` 同样；`Object.keys` 给的是小写的名字（第 9.3 节）。rurge 给的名字都是小写的，而社区的脚本照 HTTP/1.1 的写法读 `headers["User-Agent"]`，不这样就读不到。做法是一个 `Proxy`，由同一段 rurge 自己的 JavaScript 建。`full-header-mode` 的数组照原样，不做这件事。
- **`$done`**：第一次调用时就把值变成 `Value`，写进 `report.result`（变不成就写 `Err`，说为什么），然后照 M2 结束这次运行。之后的调用照旧什么也不做。
- **`console.log`**：`debug = true` 的 `http-*` 脚本，每一行同时写进日志文件与 `report.log`。

### 10.4 引擎的宿主（`rurge-engine`，M3-D35）

一个 `ScriptHost` 实现第 4.2 节的三个 trait，一代一份：它持有进程共有的运行器（M2 细化设计第 11.5 节）、这一代按名字的脚本与它们的文字（M2b 建的那张表）、`scripting` 开关。一次运行：

1. 按名字找这一代的脚本，种类要合（规则要 `rule`、DNS 要 `dns`；HTTP 的挂点交来的就是 `Script`）。找不到：规则答 `NoEffect("missing")`，DNS 答 `Standard("missing")`。载入时的检查（第 3 节）之后，只有被 `Reach` 拒绝的那一行会这样（第 3.3 节）。
2. 开关关着：答 `NoEffect("disabled")` / `Standard("disabled")`，不提交（运行器也会答 `Disabled`，这里只是省一次排队）。HTTP 的挂点在开关关着时根本没有宿主（第 7.1 节），不到这里。
3. 把输入写成 `Value`：规则照第 5.8 节的表；HTTP 照第 7.4、8.3 节与第 9.3 节（对象形式或 `full-header-mode` 的数组，值按 latin1 写成字符串，`binary-body-mode` 时正文是 `Bytes`、否则是 UTF-8 的字符串）；`$request.id` 是十进制的字符串。
4. `submit`（不是 `submit_exclusive`：同一个脚本同时给几个请求跑是平常的），等 `RunHandle`。不另设时限（第 4.1 节）；等待中调用方被取消，`RunHandle` 随之丢掉，脚本照旧跑完、结果没人看（运行器不因为没人等就停下它）。
5. 结局不是 `Done`：`NoEffect(结局名)` / `Standard(结局名)`（第 4.1 节）。是 `Done`：读 `report.result`，`Err` 当作读不出；再照下面的表读成答复。

| 种类 | 读法 | 读不出时 |
| ---- | ---- | -------- |
| `rule` | `matched` 为 `true` 是 `Matched(true)`、为 `false` 是 `Matched(false)` | 不是对象、没有 `matched`、它不是布尔值：`NoEffect("the result has no boolean matched")`，当作不匹配 |
| `dns` | 先看 `addresses`（字符串的数组），没有再看 `address`（字符串）：每一项都要是 IP 地址，至少一个，`Addresses`；`ttl` 是有限的、不小于 0 的数，取整到秒（第 6.3 节的上界）；都没有时看 `servers` / `server`，同样，`Servers`；四个键都没有（`$done({})`）：`Standard("no address")` | 类型不对、有一项不是 IP 地址、数组是空的：`Standard("the result is not usable: …")`，回到标准的解析 |
| `http-request` | 第 4.3 节的先后：`abort` 为真；`response` 是对象（`status` 是 0 ～ 65535 的整数，没有时挂点用 200；`headers`；`body`）；否则 `url`（字符串）、`headers`、`body`（字符串照 UTF-8 写成字节，或 `Bytes`） | `Invalid(为什么)`：失败就关（第 9.2 节） |
| `http-response` | `abort` 为真；否则 `status`（0 ～ 65535 的整数）、`headers`、`body` | 同上 |

- `headers` 的两种写法（第 9.3 节）：对象，每个值是字符串，或绝对值不大于 2^53 的整数（写成十进制：脚本常写 `headers["Content-Length"] = body.length`）；名字只差大小写的几个键，照对象里的次序后写的盖过先写的。或 `{field, value}` 的数组，同样的值。字符串里每个字符都要不超过 `U+00FF`（latin1 写回字节），否则读不出——Fetch 标准对头的值也是这样拒绝的；不把它改写成 UTF-8，因为那样同一个字符串往返两次会变成别的字节。
- 不认识的键不看。`null` 的键当作没有给（脚本常写 `body: null`）。
- 宿主不检查名字与值合不合 HTTP 的写法、状态在不在 100 ～ 599、帧对不对：那些是挂点的事（第 8.4、9 节），M3a 就能用替身测。
- `log` 照 `report.log` 交给 HTTP 的挂点（`Answered::log`）。

### 10.5 注入（M3-D36）

- **守护进程**：建运行时的一代时建它的 `ScriptHost`，交给 `RuleEngine::with_scripts`、`ResolverDeps::scripts` 与每个请求的 `Routed::Go::scripts`。`scripts` 按请求定（第 7.1 节）：开关关着、这一代没有 `http-*` 脚本或规则选了 REJECT 一族时是 `None`。规则与 DNS 的宿主总是注入的，开关关着时由宿主答"没有效果"（第 10.4 节第 2 步）——开关能在运行中切换，`RuleEngine` 与 `Resolver` 却是一代一份的。
- **离线的命令不注入**（总设计第 2.3 节第 27 条）：`rurge rule match` 遇到 `SCRIPT` 当作不匹配，`--explain` 的备注换成 `` SCRIPT rules run only in the rurge daemon; treated as no match ``；`rurge dns lookup` 遇到 `script:` 回到标准的解析，`--trace` 多一行 `` [Host] `{key}`: scripts run only in the rurge daemon; resolved without the script ``。所以 M3b 之后，"没有宿主"在 `rurge-dns` 里也读成 `HostAction::Script`，查找时没有宿主就答 `Standard`，不再在建表时跳过整条（第 6.1 节是 M3a 的做法）：这样离线命令给的答案与守护进程里脚本交回 `$done({})` 时的一样，不会让后面的 `[Host]` 条目替它答。
- `rurge check` 不跑任何脚本（第 3 节的检查只看名字）。

### 10.6 两条旧告警（M3-D37）

- `W0013`：`SCRIPT` 从可执行文件的 `INACTIVE_RULE_TYPES` 拿掉（`crates/rurge/src/capabilities.rs`），`SCRIPT` 规则载入时不再告警。M3a 不动它：M3a 之后脚本还不会跑，这条告警照实。
- `W0027`：退役，照 `E0009` 的先例——常数留着、注释写退役于哪个里程碑，`codes::hint` 的 `WITHOUT` 一栏里它与 `E0009` 并在"没有地方再报它"那一条。`HostMap::build` 不再报它（第 10.5 节）。`crates/rurge-dns/src/hosts.rs` 的 `server_system_and_script_values` 改断言：`script:` 的条目在表里、不再有 `W0027`。

## 11. 诊断（M3a）

| 码 | 常数 | 何时 | 消息 | `codes::hint` 的决定 |
| -- | ---- | ---- | ---- | -------------------- |
| `E0025` | `E_UNKNOWN_SCRIPT_REF` | 第 3.1 节：引用的名字没有脚本 | 规则：`` rule references unknown script `{name}` ``；`[Host]`：`` [Host] `{key}` references unknown script `{name}` `` | 缺省：`` define the script in `[Script]`, or correct the name `` |
| `E0026` | `E_SCRIPT_TYPE_MISMATCH` | 第 3.1 节：引用的脚本类型不对 | 规则：`` rule references script `{name}` of type `{type}`, not `rule` ``；`[Host]`：`` [Host] `{key}` references script `{name}` of type `{type}`, not `dns` `` | 缺省：`` a SCRIPT rule uses a script of type `rule`, and `script:` in `[Host]` one of type `dns` `` |

- `{name}` 照 `E0007` 的写法：`is_name` 认作名字的才加反引号写出来（`crates/rurge-config/src/policy.rs` 的 `named`），否则消息写 `an unknown script` / `a script`，不复述那段文字——同 `E0007` 的理由，写错的一行可能把别的东西写在名字的位置上。`{type}` 是 `ScriptKind::name()`，`{key}` 是 `[Host]` 的键，同 `W0027`。
- 诊断的位置：规则是这一行；`[Host]` 是这一条；内联规则集的一行是这一节（第 3.2 节）。
- `every_code_is_decided_once` 的表各加进去；`W0027` 在 M3b 退役（第 10.6 节）。M3a 没有新的告警码：第 5 ～ 9 节的情形都写在请求记录的备注与 DEBUG 日志里，不是载入时的诊断。

## 12. 凭据与日志（总设计 P5-D24 的落实）

- **引用的名字**：`E0025`、`E0026` 照 `E0007` 的写法，只复述能是一个名字的文字（第 11 节）。`crates/rurge-config/tests/secrets.rs` 加：`SCRIPT` 规则与 `[Host]` 的 `script:` 在名字的位置上写一个带 `MARKER` 的链接（`https://u:MARKER@h/x`）时，诊断里没有它。
- **交给脚本的东西**：HTTP 的两种脚本看得到请求与应答的头与正文，规则脚本看得到进程的路径，`dns` 脚本看得到名字——这是脚本的用处（手册）。rurge 自己不把它们写进日志、诊断、API 与 `Debug`：
  - 第 4.2 节里带头、正文或 URL 的类型（`RequestInput`、`ResponseInput`、`Reply`、`RequestAnswer`、`ResponseAnswer`、`Answered`）手写 `Debug`：头只有名字，正文只有长度，URL 只有 `rurge_config::remote::origin` 给的源站。M3b 的 `Value` 与 `Report` 同样，字符串与字节只有长度、对象只有键（第 10.1、10.2 节）。
  - 请求记录的备注只有脚本名、结局与原因（第 5.6、9.5 节），原因不带值（第 9.2 节）。
  - `[Host]` 那一支的日志只在 DEBUG（第 6.2 节），同别的 DNS 日志；规则脚本收到的进程路径不进 rurge 的日志（`CLAUDE.md`「日志的分级」）。
  - `Proxy-Authorization` 不交给脚本（第 7.4 节）：经 rurge 的代理来的是给 rurge 的凭据，嗅探的连接上的是客户端给它自己的代理的，都不是交给源站的请求的一部分。
- **`debug = true`**：`http-*` 脚本里 `console.log` 的输出进这个请求的记录的备注（总设计第 7.7 节，手册），`GET /v1/requests/recent` 等端点看得到它。写进去的是什么由脚本决定，同脚本自己的日志文件；只有写了 `debug = true` 的脚本这样，每次至多 16 行（第 9.5 节）。
- 本阶段的 `SCRIPT` 与 `script:` 两种写法都不带凭据，脱敏的读法不改。

## 13. 测试

M3a 的用例不起 JavaScript：三个 crate 各写一个替身宿主，按名字（HTTP 按脚本）给预先定好的答复，记下被调用了几次与收到的输入，能把答复扣住、等用例放行（测在途的合并、取消与等待）。HTTP 的用例在 `crates/rurge-http/src/engine.rs` 的 `mod tests` 里，`Fake` 多一个注入 `HttpScripting` 的办法，照它注入 `Rewrite` 的样子。

- **名字检查**（`rurge-config`）：`E0025` 出在 `[Rule]`、`AND` / `OR` / `NOT` 的各层、内联规则集与 `[Host]`（通配的键与 `DOMAIN-SET` 的键）；`E0026` 的两种；空的名字；大小写；被 `Reach` 拒绝的那一行（不报 `E0025`，照报 `E0026`）；`W0050` 的那一行（报 `E0025`）；规则集文件不查；模块里的引用有错时模块不叠、带 `load-error`；模块里同名而类型不对的脚本让 Profile 的引用报 `E0026`、这个模块不叠；消息照 `named`；`pre-matching` 照旧 `E0014`。
- **`SCRIPT` 规则**（`rurge-rules`）：没有宿主时照旧不匹配、照旧的备注；有宿主时三种答复与它们的备注；一次求值里同名只跑一次（数调用），两次求值各跑一次；`AND` 前一项不中时不跑、`OR` 前一项中了时不跑；`NOT`；规则集里的 `SCRIPT` 照跑、宿主答缺失时不匹配；先问过进程（替身收到进程）；`requires-resolve`：先解析、`dnsResult` 是这次的结果，目标是 IP 时是这个地址，不带它的规则即使前面解析过也收不到，解析失败照 `dns-failed`、脚本不跑；`--explain` 的跟踪每条规则一步。
- **`[Host]` 的 `script:`**（`rurge-dns`）：没有宿主时照旧 `W0027`、后面的条目接着匹配；有宿主时四种答复——带 `ttl` 的进缓存（缓存的快照里来源是 `script:<名字>`，下一次不跑）、不带 `ttl` 的每次都跑、`Servers` 问回环上测试自己的 DNS 服务器（`rurge_dns::testing::tcp_and_udp_on_one_port()`）而不进缓存、`Standard` 回到标准的解析而不看后面的 `[Host]` 条目；过期的脚本条目不给；标准解析不认来源是 `script:` 的条目；极大的 `ttl` 不 panic；同一个名字同时两次查找只跑一次，第一个被取消时第二个自己跑，`bypass_cache` 的不等；`forward` 不跑；`use-local-host-item-for-proxy` 不受影响；`TunDns::mapped` 对脚本的条目交回 `None`。
- **`http-request`**：三个候选各比一次、第一个匹配的、每个请求至多一个；第 7.1 节不跑的几种；缓冲与 Body Rewrite 共用一次读，`max-size` 的界与 `-1`（HTTP/1.1 关连接、HTTP/2 重置这个流），Body Rewrite 改长之后超过，chunked 与 `Expect` 不给正文而头的改动生效，空的正文；五种答复；`url` 换了目标而 `Host` 与 HTTP/2 的 authority 不变；换头、逐跳的头、`Host` 的改与去掉；帧的两种情形与 502；两种连接上的 `Proxy-Authorization` 都不交给脚本，嗅探的连接上照旧发给上游、脚本换了 `url` 之后不发；HTTP/2 的 `host`；`id` 在两种脚本里相同。明文与解密之后、HTTP/1.1 与 HTTP/2 都有。
- **`http-response`**：比的是请求脚本改过的 URL；缓冲与 Body Rewrite 共用，长于 10 MiB 而在脚本的上限之内（Body Rewrite 跳过、脚本照跑），长于两者（直通、两条备注）；`gzip` 与 `deflate` 解开，`br` 跳过，解开之后超过上限跳过；`HEAD`、204、304；**HTTP/2 上没有正文的应答同时命中应答脚本与 Body Rewrite**（总设计第 13 节第 5 条）；`status` 的界、改成 1xx、改成 204；不带 `requires-body` 交回正文就中止；应答一侧的帧换掉并带备注；`Content-Encoding` 去掉。
- **头与正文**：对象形式的接法、`cookie` 与 `set-cookie`；`full-header-mode` 的数组与同名的次序；交回的两种形式；不合法的名字与值给 502；文本模式下不是 UTF-8 的正文。
- **备注**：第 9.5 节的表里每一行；`debug` 的 16 行、截断与多出的行数。
- **等待**：替身扣住答复时请求停在挂点上；客户端这时断开，记录照阶段 4 结束，替身放行之后什么也不发出。
- **M3b**：
  - 值的互换（`rurge-script`，真的引擎）：七种、`undefined`、32 层、变不成的几种、`$done` 被调时当场变；字节的 latin1 往返（256 个字节值都走一遍，另有一个大的正文）；头的对象按名字不分大小写；`console.log` 进 `report.log`。
  - 宿主（`rurge-engine`）：第 10.4 节表里每一行读得出与读不出的；`missing`、`disabled`。
  - 端到端（经 M2b 的执行者跑为测试写的脚本）：总设计第 13 节第 5 条里 M3 的几样——两种 HTTP 脚本的直接答复、中止、请求一侧 `Content-Length` 不一致给 502、`max-size` 的两种结局与 `-1`、chunked 与 `Expect`、Body Rewrite 与应答脚本的次序；`SCRIPT` 带 `requires-resolve` 与一次求值里的缓存（数运行的次数）；`[Host]` 脚本的四种结果与回退——`server` 只验到宿主读出的地址：宿主配上的端口是 53，用例不用固定的端口，真的去问那一步在 M3a 的用例里（替身给的是测试服务器的地址，第 4.2 节）；`rurge rule match --explain` 与 `rurge dns lookup --trace` 的说明；`W0013` 不再有 `SCRIPT`，`W0027` 不再报。
- 会停住的用例与新写的计时用例照 `CLAUDE.md`「测试约定」：有界地等，提交前单独循环跑二十次以上。测试用的脚本为测试而写（总设计 P5-D25），不抄社区的脚本；`[Host]` 与 HTTP 的用例里写了主机名的照规矩另给第二道防线。

## 14. 计划的切法

### 14.1 M3a 不要引擎的挂接

| 任务 | 内容 |
| ---- | ---- |
| 0 | 核对与基线；引用脚本名的检查（第 3 节）、`E0025` 与 `E0026`（第 11 节）、凭据用例（第 12 节） |
| 1 | `SCRIPT` 规则：`RuleScripts`（第 4.2 节）与第 5 节 |
| 2 | `[Host]` 的 `script:`：`DnsScripts`（第 4.2 节）与第 6 节 |
| 3 | HTTP 的类型与请求脚本：`HttpScripts`（第 4.2 节）、第 7 节、第 9 节里请求一侧的 |
| 4 | 应答脚本：第 8 节、第 9 节里应答一侧的 |
| 5 | 收尾：`docs/api/phase5.md` 的 M3a 一节、兼容性清单、`docs/testing.md`、`docs/status.md`、`CLAUDE.md`、`docs/requirements.md` 与两份 README |

### 14.2 M3b 接上引擎（等 M2b）

| 任务 | 内容 |
| ---- | ---- |
| 0 | 核对 M2b 落下的名字；`Value`、`Input`、`Report`（第 10.1、10.2 节） |
| 1 | 执行者里的互换（第 10.3 节） |
| 2 | 引擎的宿主与读法（第 10.4 节） |
| 3 | 注入、离线的命令、两条旧告警（第 10.5、10.6 节） |
| 4 | 端到端与收尾：`docs/api/phase5.md`、兼容性清单、`docs/acceptance/phase5-manual.md`、`docs/testing.md`、`docs/status.md`、`CLAUDE.md`、`docs/requirements.md` 与两份 README |

每个任务结束跑全量门禁（`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`）。

## 15. 已决事项（M3-D1 ～ D37）

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| M3-D1 | 引用的名字不对 | 没有这个脚本 `E0025`，类型不对 `E0026`；区分大小写，空名也报（第 3.1 节） |
| M3-D2 | 查哪些地方 | `[Rule]`、`AND` / `OR` / `NOT` 各层、内联规则集、`[Host]`；规则集文件不查；Profile 单独那一遍也查，模块里的错让模块不叠（第 3.2 节） |
| M3-D3 | 被 `Reach` 拒绝的行 | 名字检查当作定义了，运行时当作缺失；`W0050` 的行不算（第 3.3 节） |
| M3-D4 | `pre-matching` | 照旧 `E0014`（第 3.4 节） |
| M3-D5 | 三个接口 | 各在用它的 crate 里，用那个 crate 的类型；三个 crate 不依赖 `rurge-script`；挂接不另设时限；宿主一代一份（第 4.1 节） |
| M3-D6 | 签名 | 第 4.2 节；规则与 DNS 交名字，HTTP 交 `Script`；头的值交回时是字节 |
| M3-D7 | 结果的先后 | `abort` 最强，`response` 次之，否则是改动（第 4.3 节） |
| M3-D8 | 匹配器 | `Matcher::Script`；没有宿主时照旧不匹配；`Verdict::NeedsScript` 排在别的需要之后（第 5.1 节） |
| M3-D9 | 宿主交给求值 | `RuleEngine::with_scripts`（第 5.2 节） |
| M3-D10 | 驱动 | 先问进程，带 `requires-resolve` 时先解析，再跑、记下答复、再求这条规则（第 5.3 节） |
| M3-D11 | `requires-resolve` | 只在顶层规则上；不带时 `dnsResult` 是 `null`；解析失败照 IP 规则（第 5.4 节） |
| M3-D12 | 一次求值里的缓存 | 按名字，第一次的答复为准，只活在这次求值里（第 5.5 节） |
| M3-D13 | 规则集里的 `SCRIPT` | 照样跑；规则集文件里引用缺失的不匹配、带备注（第 5.7 节） |
| M3-D14 | `script:` 成为查找的一支 | `ResolverDeps::scripts`；没有宿主时照旧 `W0027` 跳过；四处匹配 `HostAction` 的地方各定（第 6.1 节） |
| M3-D15 | 这一支怎样查 | 先看来源相合的新鲜缓存，再跑；`Standard` 从 `.local` 那一步往下，不再看别的 `[Host]`（第 6.2 节） |
| M3-D16 | 缓存 | 与标准解析共用主缓存，来源 `script:<名字>`，两边互不认对方的条目；不带 `ttl` 不进缓存；`ttl` 上界 2^31 − 1（第 6.3 节） |
| M3-D17 | 在途的合并 | 按（脚本名，名字）另一张表（第 6.4 节） |
| M3-D18 | fake-ip | 拨号时解析才跑；`always-real-ip` 的名字不跑，登记为限制（第 6.5 节） |
| M3-D19 | 载体与不跑的请求 | `Routed::Go::scripts`，开关关着、没有 `http-*` 脚本、REJECT 一族时是 `None`；第 7.1 节的几种不跑 |
| M3-D20 | 选请求脚本 | URL Rewrite 之后的 URL，三个候选，第一个匹配的（第 7.2 节） |
| M3-D21 | 缓冲请求正文 | 与 Body Rewrite 共用一次读，读到两者中大的上限；超过就终止；`Skip` 的不给正文；不解压（第 7.3 节） |
| M3-D22 | 请求的挂点 | Body Rewrite 之后、取上游连接之前；去掉逐跳的头与 `Proxy-Authorization`；HTTP/2 给 `host`；`id` 是记录的 id（第 7.4 节） |
| M3-D23 | 请求结果的套用 | 五种答复；`url` 照 URL Rewrite 的 `header` 换目标、不改 `Host`；头换掉全部端到端的（第 7.5 节） |
| M3-D24 | 选应答脚本 | 请求最终的 URL，同样的候选（第 8.1 节） |
| M3-D25 | 缓冲应答正文 | 与 Body Rewrite 共用；超过就直通；照 `Content-Encoding` 解开，解不了跳过（第 8.2 节） |
| M3-D26 | 应答的挂点 | 应答的 Body Rewrite 之后、交给客户端之前；`Content-Encoding` 照原样给（第 8.3 节） |
| M3-D27 | 应答结果的套用 | `status` 的界；不带 `requires-body` 交回正文就中止（第 8.4 节） |
| M3-D28 | 帧 | rurge 手里有整个正文就自己定帧；请求一侧不合给 502，应答一侧换掉、备注；没有整个正文时帧的头不许改（第 9.1 节） |
| M3-D29 | 失败就关 | 读不懂的结果给 502、不发出，原因不带值（第 9.2 节） |
| M3-D30 | 同名的头 | 小写；对象形式用 `", "` 接、`cookie` 用 `"; "`、`set-cookie` 只给第一行；数组保留同名的次序；值按 latin1（第 9.3 节） |
| M3-D31 | 文本模式的正文 | 不是 UTF-8 就不给，交回的不套用（第 9.4 节） |
| M3-D32 | 脚本与宿主之间的值 | `Value` 七种，至多 32 层（第 10.1 节） |
| M3-D33 | 结果怎样交回 | `ScriptJob::report`；`Outcome` 不改（第 10.2 节） |
| M3-D34 | 执行者里的互换 | latin1 往返的代码装在闭包里；头的对象经 `Proxy` 不分大小写；`$done` 当场变（第 10.3 节） |
| M3-D35 | 引擎的宿主 | 一代一份，`submit`，第 10.4 节的读法表 |
| M3-D36 | 注入 | 守护进程注入，离线的命令不注入；M3b 之后没有宿主时 `script:` 答 `Standard`（第 10.5 节） |
| M3-D37 | 两条旧告警 | `W0013` 拿掉 `SCRIPT`，`W0027` 退役（第 10.6 节） |

## 16. 留给项目所有者的

- 总设计 Q1：M3b 等 M2b，M2b 等 Q1。M3a 不等。
- 规则集文件里的 `SCRIPT` 引用不存在或类型不对的名字时，rurge 不报错、运行时不匹配（第 5.7 节）；手册没有说 Surge 怎样。
- 被 `Reach` 拒绝的 `[Script]` 行在名字检查里当作定义了（第 3.3 节）：托管配置的副本因此载得进来，而引用它的 `SCRIPT` 规则永不匹配、`[Host]` 条目回到标准的解析，只有载入时的 `W0033` 说过一次。
- `always-real-ip` 的名字映射到脚本时，增强模式的应答器不跑脚本，客户端拿到主服务器的答案（第 6.5 节）。
- `dns` 脚本的结果不带 `ttl` 就不进缓存，每次解析都跑一次脚本（第 6.3 节）；手册没有说 Surge 这时缓存多久。
- `full-header-mode` 的数组里不同名字之间的次序没有保留；对象形式只给 `set-cookie` 的第一行（第 9.3 节）。
- 应答脚本交回的帧与正文不合时，rurge 换掉帧、备注一条，不给 502；请求一侧照手册给 502（第 9.1 节）。

## 17. 对上位设计正文的订正

写本文时改了总设计与 M2 细化设计正文意思的地方。总设计第 18 节加一行、M2 细化设计加第 21 节，都指到这里。

1. 总设计第 1.4 节"M3 也可能把 HTTP 一侧与规则、DNS 两侧拆开"：改成按要不要 JavaScript 引擎拆，M3a 不要引擎、不等 Q1，M3b 接上引擎、在 M2b 之后（第 1.1 节）。
2. 总设计第 8.3 节"`SCRIPT` 不支持 `pre-matching`……带它的 `SCRIPT` 规则给告警、这个参数不起作用"与 P5-D18 的"`pre-matching` 不起作用并告警"：照旧是错误 `E0014`（第 3.4 节）。
3. 总设计第 8.1 节 `headers` 的"`full-header-mode` 时是 `{field, value}` 的数组，保留重复与次序"：重复的都给，同名的几行保留到达的次序，不同名字之间的次序不保留（第 9.3 节）。
4. 总设计第 8.2 节应答脚本的"`headers`（换掉全部；帧的规则同上）"与第 13 节第 5 条的"`Content-Length` 不一致给 502"：应答一侧不给 502，rurge 照它手里的正文换掉帧、备注一条；请求一侧照旧给 502（第 9.1 节）。
5. 总设计第 8.4 节"与增强模式的 fake-ip 怎样相处，照 `[Host]` 的 IP 映射在那里的做法"：不是 `always-real-ip` 的名字照它；`always-real-ip` 的名字应答器不跑脚本，客户端拿到主服务器的答案（第 6.5 节）。
6. 总设计第 7.7 节"`debug = true` 的 `http-*` 脚本，`console.log` 的输出另进这个请求的记录的备注"：每次至多 16 行，每行照日志文件的截断，多的只记行数（第 9.5 节）。
7. M2 细化设计第 9.1 节"M3 要请求与应答的结果时给它加上"（`Outcome::Done` 带结果）：`Outcome` 不改，结果经 `ScriptJob::report` 交回（第 10.2 节）。

## 18. 需同步的文档

| 文档 | 改动 | 时机 |
| ---- | ---- | ---- |
| `docs/README.md` | 本文一项 | 随本文 |
| `CLAUDE.md` | 「现在在哪里」阶段 5 那一条记下本文 | 随本文 |
| 总设计 | 第 18 节加一行，指到本文第 17 节 | 随本文 |
| M2 细化设计 | 加第 21 节「后来的设计对本文的订正」，一行指到本文第 17 节第 7 条 | 随本文 |
| M3a 的计划 | 新建 | 开工之前 |
| M3b 的计划 | 新建 | M2b 做完之后 |
| `docs/api/phase5.md` | M3a：`E0025`、`E0026`，照实写还没有脚本会运行；M3b：四种挂接的行为与备注、`GET /v1/dns` 里来源 `script:<名字>` 的条目、离线命令的说明 | M3a、M3b 收尾 |
| `docs/surge-compatibility-matrix.md` | L265、L280、L294（`SCRIPT`、`requires-resolve`、一次求值里的缓存）；L544（`script:`，`always-real-ip` 的限制）；L576、L577（流水线里脚本的位置、每个请求与应答至多一个脚本）；L703、L704（两种 HTTP 脚本：帧、同名的头、`set-cookie`、文本模式的正文）；L705、L706（`rule` 与 `dns` 的输入与结果） | M3a、M3b 收尾 |
| `docs/acceptance/phase5-manual.md` | 真的浏览器经 MITM 跑两种 HTTP 脚本；`SCRIPT` 规则与 `[Host]` 脚本 | M3b 收尾 |
| `docs/testing.md` | 三个 crate 的过滤词 | M3a、M3b |
| `docs/status.md`、`docs/requirements.md`、两份 README | M3a 一节（照实写"还没有脚本会运行"）；M3 做完时的状态 | M3a、M3b 收尾 |

## 19. 写计划与执行时对正文的订正

写计划与执行时改了本文正文意思的地方从第 1 条往下编号，计划里标着"订正设计第 19 节第 N 条"的指到这里。

写 M3a 的计划（`docs/superpowers/plans/2026-11-16-phase5-m3a-script-hooks-plan.md`）时的订正：

1. 第 11 节：`{name}` 是空的（`[Host]` 的 `x = script:`）时也用不带名字的那一句。`is_name("")` 是真，照正文会写出一对空的反引号（计划 P2 ⑤）。
2. 第 5.6 节：`SCRIPT` 的备注里的 `{name}` 照 `E0007` 收窄——规则集文件里的 `SCRIPT` 载入时不查（第 3.2 节），名字的位置上可能写着别的东西；不是名字时备注写 `SCRIPT: matched` 等不带名字的三句（计划 P3 ⑥）。
3. 第 1.2、6.1 节：没有宿主时的 `W0027` 照旧报，但名字的位置上不是名字时消息不复述它（计划 P4 ⑨）。现代写法的 `[Script]` 名字不经 `is_name`，可以是一段带口令的链接。
4. 第 4.2 节：`DnsAnswer::Servers` 带 `SocketAddr`，不是 `IpAddr`。端口由宿主配上（M3b 的宿主写 53，第 10.4 节）；M3a 的用例要让解析器去问测试自己的服务器，它不在 53 号端口上（计划 P4 ①）。
5. 第 7.2、8.1 节："照三个候选"只对没有换过目标的请求。URL Rewrite 的 `header` 或请求脚本的 `url` 换过目标的，只比新的 URL：第三个候选是连接原来的目标，不是这个请求去的地方（计划 P5 ②、P6 ①）。
6. 第 7.2、8.1 节补一种情形：脚本的 `pattern` 撞上回溯上限时这个脚本跳过、备注一条、接着看下一个脚本，同阶段 4 对重写规则的做法（计划 P5 ②）。
7. 第 7.5 节补：直接答复的状态要在 200 ～ 999 之内（同 Map Local 的 `status-code`）；状态是 204 或 304 时不写正文与 `Content-Length`，带了不是空的正文是 `Invalid`（计划 P5 ⑥）。
8. 第 7.5、9.1 节：请求一侧脚本交回的头里有 `Transfer-Encoding` 一律是 `Invalid`，不管手里有没有整个正文，而且在丢逐跳的头之前查。交给脚本的头里从来没有它，写了就是改了帧（计划 P5 ⑦）。
9. 第 9.2 节补一种 `Invalid`：脚本交回的正文超过 32 MiB（两侧一样）。读进来的有上限，交回的也要有（计划 P5 ⑦、P6 ⑥）。
10. 第 7.5 节：请求脚本的 `url` 换了目标的请求不转给上游的 HTTP 代理（`retarget` 的 `forwardable` 总是假）。它的 `Host` 与拨号的目标不是同一个，绝对形式的请求行表达不了（计划 P5 ⑧）。
11. 第 7.5 节：`Host` 写回的条件从"没有换过目标"改成"URL Rewrite 没有把 `Host` 换成新的 authority"（一个新的局部记号）。脚本的 `url` 换目标而不动 `Host`，脚本或 Header Rewrite 改过的 `Host` 仍要写回（计划 P5 ⑧）。
12. 第 8.4 节：应答脚本的 `status` 合法的范围写成一句：200 ～ 599（原文把 100 ～ 599 之外与 1xx 分开说，结局相同）（计划 P6 ⑥）。
13. 第 8.2 节第 2 步写明怎样跳过：读到的比 10 MiB 长时不调 Body Rewrite 的改写，每条匹配的规则记与超限相同的备注（计划 P6 ③）。
14. 第 8.4 节补：原来不能带正文的应答（204、304）被脚本改成能带正文的状态时写 `Content-Length: 0`（请求是 `HEAD` 的除外），否则 HTTP/1.1 的客户端会一直等到连接关（计划 P6 ⑥）。

另有一处 M3a 里的限制，不是订正：这一代没有重写的各节时，请求脚本把 `url` 改成 `https` 的请求没有对上游的 TLS 配置可用，M3a 里是 `Invalid`；M3b 注入宿主时带上（计划延后事项第 1 行）。
