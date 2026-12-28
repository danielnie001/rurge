# 阶段 5 / M4「其余的全局 API」细化设计

| 项 | 内容 |
| -- | ---- |
| 日期 | 2026-12-15 |
| 状态 | 草案。已决事项（第 14 节 M4-D1 ～ D33）是在项目所有者"自己决定、继续做"的常设授权下定的，所有者可以改 |
| 上位设计 | [阶段 5 总设计](2026-11-12-phase5-scripting-modules-design.md) 第 1.4 节 M4 一行、第 2.3 节第 23 ～ 26 条、第 3.6 节、第 4 节、第 8.5 节（`notification`）、第 9.5 ～ 9.10 节（P5-D22、D23）、第 10.2 节、第 13 节第 5 条；[M2 细化设计](2026-11-13-phase5-m2-script-runtime-design.md) 第 9、11 节；[M3 细化设计](2026-11-15-phase5-m3-script-hooks-design.md) 第 10 节。本文第 16 节是对总设计正文的订正 |
| 对应需求 | FR-SCR-04 的其余部分（`$httpClient` `$network` `$utils` `$surge`）、FR-SCR-05（WebAPI 子集，P1）、FR-SCR-07 的 `notification` 事件、FR-SCR-10（`$notification.post` 与 `notification` 事件内禁止调用） |
| 手册 | 总设计基线为 2026-11-12 取的 `scripting/api.html`、`scripting/event.html`；写本文时（2026-12-15）重查这两页：`scripting/event.html` 未变，`scripting/api.html` 新增两处（`$httpClient` 应答带 `trailers`（iOS 6.0.0+ Mac 6.12.0+）、每次运行并发上限由 20 提高到 64），另有 `$persistentStore.write` 非字符串值转 JSON（iOS 6.1.0+ Mac 6.13.0+，属 M2b 范围、记进第 15 节留给所有者） |
| 代码 | 读的是 `63d6411`（阶段 5 / M3a 做完、本地 `main` 所在的提交） |
| 分支 | `phase5-m4`，从 `63d6411` 起 |
| 计划 | 两份：M4a 不要引擎的后端与纯 Rust 实现 → M4b 接上引擎（第 13 节）。M4a 不等 Q1、不等 M2b，先写、先做；M4b 在 M2b 做完之后写。都由协调的会话逐个任务调 Pi 做、逐个任务评审 |

本文把阶段 5 总设计第 8.5 节（`notification`）与第 9.5 ～ 9.10 节已经定了的六块全局 API——`$network`、`$utils`、`$surge`、`$notification`（连同 `notification` 事件）、`$httpClient` 与 WebAPI 子集（P1）——落到平台层、配置层、`rurge-script` 的宿主接口与纯 Rust 实现、以及 `rurge-engine` 的真实宿主实现上，再定总设计留给 M4 的细则：IPv6 主网卡与主地址在三平台的取法与防隐私地址误报、`$httpClient` 的重定向次数与 Cookie 罐上限、`policy-descriptor` 的校验与凭据隔离、请求记录的脚本归属、`Engine::attach_control` 的无环接线、通知的 `identifier` 与防环错误、WebAPI 密码学子集的精确算法与边界。写本文时改了总设计正文意思的地方列在第 16 节。写计划与执行时对本文正文的订正在第 18 节，读正文之前先看它。

## 1. 范围与产出

### 1.1 为什么这样拆（M4-D1）

总设计第 1.4 节写着 "M3、M4 在 M2 之后"、"WebAPI 子集是 P1，M4 拖长时可以单独成一份计划"。与 M2、M3 相同，项目所有者尚未答复总设计 Q1（从 crates.io 下载 `rquickjs` 0.14.0 三个包），因此没有 JavaScript 引擎，M2b 与 M3b 均卡在 Q1。

盘点 M4 的六块内容可见，真正依赖 `rquickjs` 的只是薄薄一层绑定代码（把 JS 参数转成 Rust 结构、把 Rust 结果转回 JS 对象/回调/Promise、在事件循环中收宿主异步答复），其余全部核心逻辑都是纯 Rust、不认识任何 JS 引擎：

- 平台层采集 IPv6 主网卡与完整 IPv6 主地址、扩展 `Snapshot` 与 `NetworkFacts`、避免 IPv6 隐私地址轮换触发假网络变更；
- `$utils.ungzip`（128 MiB 流式上限）与 GeoIP / ASN / ASO 查询；
- `$surge` 九个操作的引擎实现、`Script.reach` 权限检查、`Engine::attach_control` 弱引用接线与 `logbook` 日志；
- `$notification` 的防环校验（FR-SCR-10）、日志文件写入、分级日志、唯一 `identifier` 生成与通知分派钩子；
- `$httpClient` 的内存 Cookie 罐、七种方法与选项校验、`policy-descriptor` 解析与 `external`/`wireguard` 禁用、三条路由路径（`policy-descriptor` > `policy` > 规则）、经 `hyper` 与 `origin_client_config`（含 `insecure`）的 HTTP/1.1 与 HTTP/2 发包、10 次重定向、每运行 64 并发上限、256 MiB 正文上限、`trailers` 收集与逐跳请求记录；
- WebAPI 子集（P1）的纯 Rust 核心：`atob` / `btoa`、`TextEncoder` / `TextDecoder`、`URL` / `URLSearchParams`、`crypto.getRandomValues` 与 `crypto.subtle`（SHA-1/256/384/512、HMAC、AES-128/256-GCM）以及 `fetch` 到 `$httpClient` 的适配。

因此本文**按要不要 JavaScript 引擎拆成 M4a 与 M4b**（订正总设计第 1.4 节，第 16 节第 1 条）：M4a 不加新的第三方包（`Cargo.lock` 仍是 521 个 `[[package]]`）、不加 `unsafe`、不等 Q1，把全部后端与纯 Rust 实现做完并在真实 `Engine`、回环 `TestServer`、文件网络后端与替身 `Control` 上端到端测透；M4b 在 M2b 落地之后补 JS 全局绑定、事件循环宿主通道与 JS 端到端用例。

### 1.2 M4a：不要引擎的后端与纯 Rust 实现

- **`$network` 数据通道**（第 3 节）：`rurge-platform::netenv` 保留三平台已经读到的 IPv6 默认路由网卡与完整 128 位 IPv6 主地址、精确的 IPv4 主网卡与主地址，扩展 `Snapshot`（含文件后端）与 `rurge-config::NetworkFacts`，隐私地址轮换只刷新值不触发 `Engine::network_changed`。
- **`$utils`**（第 4 节）：`rurge-script::utils::ungzip`（128 MiB 流式上限）；`Engine` 经 `GeoDb::describe(ip.to_canonical())` 提供国家码、ASN 与 ASO。
- **`$surge`**（第 5 节）：`rurge-config::Script` 记录 `reach: Reach`；`Engine::attach_control(Weak<dyn Control>)` 在 `rurge run` 接线；`EngineScriptHost` 实现全部九个方法（`setSelectGroupPolicy` 限 `select` 组、`selectGroupDetails` 列全部 `select` 组、`retestGroup` 限自动组、`setOutboundMode` 认 `"direct"` / `"global-proxy"` / `"rule"`、`setHTTPCaptureEnabled`、`setRewriteEnabled`、`setEnhancedModeEnabled` 查 `Reach::Anywhere`、`setCellularModeEnabled` 恒假、`logbook` 512 KiB 截断 INFO）。
- **`$notification` 与 `notification` 事件钩子**（第 6 节）：`ScriptCaller::is_notification_event` 为真时返回 `NotifyError::ForbiddenInNotificationEvent`（FR-SCR-10）；否则生成单调 `identifier`、写脚本日志文件（若已挂载）、写 rurge INFO（仅脚本名）与 DEBUG（内容）日志、送入 `NotificationSink` 钩子。
- **`$httpClient`**（第 7 节）：`rurge-script::cookies::CookieJar`（按脚本名隔离的内存 RFC 6265 子集，带容量上限）；`EngineScriptHost` 实现七种方法、`policy-descriptor`（禁 `external` 与 `wireguard`、按 `Reach` 限制引用 Profile 凭据/配置、错误与记录零凭据泄漏）> `policy`（先查 `policy_known`）> 规则路由（`route_session`）、HTTP/1.1 与 HTTP/2、`insecure`、10 次重定向、每运行 64 并发上限、256 MiB 请求与应答正文上限、`trailers` 收集、逐跳 `RequestRecord`（`ListenerKind::Internal`）。
- **WebAPI 纯 Rust 核心**（第 8 节，P1）：`rurge-script::webapi` 实现 `atob` / `btoa`、`TextEncoder` / `TextDecoder`、`ParsedUrl` / `UrlSearchParams`、`crypto`（`ring`）与 `fetch` 适配层。
- **宿主接口与引擎实现**（第 9 节）：`rurge-script::host::ScriptHost` trait 与类型；`rurge-engine::script_host::EngineScriptHost` 实现它，生产中仅挂载 `Engine::attach_control` 与 `NetworkFacts` 扩展，**没有任何 JavaScript 会被执行**。

### 1.3 M4b：接上引擎（等 M2b）

- `rurge-script` 执行者持 `Arc<dyn ScriptHost>` 与 tokio 运行时句柄，把 `$network`、`$utils`、`$surge`、`$notification`、`$httpClient` 与 WebAPI 全局对象（含 `fetch`）装进每次运行的 QuickJS `Context`；异步宿主调用（`$httpClient`、`fetch`、`$surge.retestGroup`）经通道交给 tokio，结果回收到运行事件循环收件箱，`$done()` 或超时时取消在途宿主请求。
- `Engine` 安装真正的 `NotificationSink`，把每条通知分派给当前一代配置中全部 `event-name=notification` 的脚本，传入 `$event = { name: "notification", data: { title?, subtitle?, body?, identifier, script-options? } }`。
- JS 端到端用例（含社区常见用法、FR-SCR-10 抛异常、WebAPI 样本）与手工清单条目。

### 1.4 不在 M4 的

- `$httpAPI`、`$input`、`[Panel]`、`POST /v1/scripting/evaluate`、手动触发事件（阶段 6）。
- 桌面通知弹出、通知点击动作（`open-url` / `clipboard`）、媒体附件下载、Logbook 持久化存储（阶段 6）。
- `$intent`、`$network["cellular-data"]`（iOS 专有，不提供）。
- `setInterval`、Node.js 全局（`require` / `module` / `exports` / `process`）、`Intl`（总设计第 9.11 节）。
- `$httpClient` 响应正文自动解压（`gzip`/`deflate`）或写入 `CaptureStore`（`/v1/rurge/capture/...`）：`$httpClient` 进 `GET /v1/requests/recent` 与 `/active`（总设计第 10.2 节），正文原样交给调用方（手册未要求自动解压，脚本可用 `$utils.ungzip`）；是否也写入 `CaptureStore` 留给阶段 6 或所有者（第 15 节）。
- `$persistentStore.write` 非字符串值自动 JSON 化（2026-12-15 手册新增的 Mac 6.13.0+ 行为，属 M2b 范围，第 15 节）。

## 2. 现状（`63d6411`）

- **`rurge-script`**（`crates/rurge-script/`）：已有 `logs.rs`（`Logs`、`RECORD_MAX = 512 KiB`、`LOG_MAX = 2 MiB`）、`store.rs`（`Store`、`Identity`、`VALUE_MAX = 32 MiB`）、`schedule.rs`（`Schedule`、`next_after`）、`runner.rs`（`Runner<J>`、`Executor<J>`、`RunControl`、`Outcome`、`Counts`）、`files.rs`（私有，`0o600`/`0o700`）。依赖只有 `rurge-config`、`chrono`、`sha2`、`tracing`、`tokio`。根 `Cargo.toml` 的 `[workspace.dependencies]` 与 `crates/rurge-engine/Cargo.toml` 尚未引入 `rurge-script`。
- **网络环境**（`crates/rurge-platform/src/netenv/`、`crates/rurge-config/src/network.rs`、`crates/rurge/src/cli/network.rs`）：
  - `netenv::Snapshot` 有 `primary: Option<Primary>`（无 IPv4 默认路由时退回 IPv6 默认路由）、`wifi: Option<Wifi>`、`dns: Vec<IpAddr>`（已经 `without_rurge_space` 过滤）、`addresses: Vec<IpAddr>`（`primary` 的 IPv4 与 `/64` 掩码后的 IPv6 前缀，排序去重）。
  - 三个平台（`windows.rs` 经 `ipconfig::get_adapters()`、`linux.rs` 经 `/proc/net/route` + `/proc/net/ipv6_route` + `if_addrs::get_if_addrs()`、`macos.rs` 经 `route -n get [-inet6] default` + `if_addrs::get_if_addrs()`）在 `quick()` 里**都已经读出了 IPv6 默认路由网卡与完整的 128 位 IPv6 地址**，只是当存在 IPv4 默认路由时把 IPv6 网卡丢掉了、并把 IPv6 地址掩成了 `/64`。
  - `NetworkFacts` 只有 `primary: Option<Primary>` 与 `wifi: Option<WifiLink>`；`cli/network.rs` 的 `facts_of` 把 `dns` 与 `addresses` 都丢掉了。
  - `netenv/watch.rs:251` 比较 `quick != self.last`，`cli/network.rs:297` 比较 `snapshot != told`。
- **GeoIP / ASN**（`crates/rurge-rules/src/geoip.rs`）：`GeoDb::describe(&self, ip: IpAddr) -> GeoAnswer` 已经同时查国家库与 ASN 库并返回 `{ country: Option<String>, asn: Option<u32>, organization: Option<String> }`（不打缺库告警）；`crates/rurge-api/src/routes/geoip.rs:41` 查前调 `ip.to_canonical()`。`Engine::geoip_view` 在 `crates/rurge-engine/src/views.rs:106-118`。
- **策略组、出站模式、开关与 `Control`**：
  - `Engine::select_group`（`views.rs:170-214`）同时允许 `Select` 组与自动/子网组的临时覆盖（空串清覆盖）；`PolicyRegistry::group`（`registry.rs:792`）给出 `GroupInfo { kind, hidden, members }`，`current_member`（`registry.rs:838`）给只读的当前选择（不触发测试、不改状态）。
  - `Engine::test_group`（`auto.rs:202-208`）测组并返回 `Vec<String>` 可用成员名。
  - `Engine::set_mode`（`engine.rs:749-757`）接受 `Mode::{Direct, Proxy, Rule}` 并持久化到 `state.json`，但不校验 `global_policy().is_some()`（`POST /v1/outbound` 在 `routes/outbound.rs:39-43` 校验）。
  - `Engine::set_capture`、`Engine::set_rewrite` 已持久化到 `state.json`。
  - `Control` trait（`crates/rurge-engine/src/control.rs:99-111`）只有 `crates/rurge/src/cli/run.rs:374-456` 的 `LoopControl` 实现，`Engine` 当前没有指向 `Control` 的引用；增强模式开启时 `LoopControl -> EnhancedMode -> EngineTun` 持有 `Arc<Engine>`。
- **脚本配置**（`crates/rurge-config/src/script.rs`）：`Script` 的字段为 `name`、`kind`、`source`、`timeout`、`argument`、`debug`、`span`。`Span` 只带 `file` 与 `line`，没有 `Origin` 或 `Reach`；`read_script` 校验完 `entry.origin.reach()` 后没有存进 `Script`。`EventName::Notification` 已解析。
- **路由、拨号、TLS 与请求记录**：
  - `Engine::route_session`（`engine.rs:1806-1901`）与 `Engine::dial_route`（`engine.rs:1906-2022`；当前硬编码 10 秒 `CONNECT_TIMEOUT`）封装了规则匹配、自动组就绪等待、`use-local-host-item-for-proxy`、`smart` 重试与 `Trail` 追踪。
  - `rurge_config::policy::parse_policy` 与 `rurge_config::spec::to_spec` 解析并校验单条 `[Proxy]` 定义；`Runtime.factory: Arc<EngineFactory>` 实现 `OutboundFactory`（`direct_connector`、`build`）；`rurge_proto::transport::tls::origin_client_config` 支持标准校验与 `insecure`（跳过证书链与域名校验但仍验握手签名）；`rurge_net::tls::union_root_store()` 合并系统根证书与 `webpki-roots`；`rurge_net::http::take_basic_authorization(&mut url)` 抽出 URL 用户名口令并脱去 URL 里的 userinfo。
  - `ListenerKind::Internal` 已在 `crates/rurge-config/src/session.rs:15-16` 为脚本请求预留；`Engine::new_handle` 登记 `active` 与 `on_finish` 观测，`Counting::new` 计线缆字节与首字节时刻。
  - `crates/rurge-platform/tests/unsafe_functions.rs` 钉住 23 项 `unsafe` 名单；`crates/rurge/tests/sockets.rs` 钉住 26 项套接字名单。

## 3. `$network`（M4-D2 ～ D6）

### 3.1 数据模型与向后兼容（M4-D2）

保持现有 `primary: Option<Primary>` 与 `wifi` 语义不动（`SubnetExpr::matches`、`[SSID Setting]`、增强模式的 `Wanted::primary`、`http.rs::gateway()`、`ipv6_usable()` 全部照旧）。

在 `crates/rurge-platform/src/netenv/mod.rs` 新增两个 `Serialize + Deserialize` 结构体并加进 `Snapshot`（均带 `#[serde(default)]`）：

```rust
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct V4 {
    pub interface: String,
    pub address: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct V6 {
    pub interface: String,
    pub address: Option<Ipv6Addr>,
}
```

`Snapshot` 多 `pub v4: Option<V4>` 与 `pub v6: Option<V6>`（`dns: Vec<IpAddr>` 已有）。

在 `crates/rurge-config/src/network.rs` 对称新增 `Ipv4Facts`（`interface: String`, `address: Option<Ipv4Addr>`, `router: Option<Ipv4Addr>`）与 `Ipv6Facts`（`interface: String`, `address: Option<Ipv6Addr>`），`NetworkFacts` 多三个字段：

```rust
pub struct NetworkFacts {
    pub primary: Option<Primary>,
    pub wifi: Option<WifiLink>,
    pub v4: Option<Ipv4Facts>,
    pub v6: Option<Ipv6Facts>,
    pub dns: Vec<IpAddr>,
}
```

`NetworkFacts::default()` 的新字段都是 `None` / 空 `Vec`。

### 3.2 地址挑选规则（M4-D3）

为指定网卡上的地址列表写统一的平台无关选择函数（`crates/rurge-platform/src/netenv/mod.rs`）：

- **IPv4 主地址**：取该网卡第一个满足 `!a.is_loopback() && !a.is_unspecified() && !a.is_link_local()`（排除 APIPA `169.254.0.0/16`，同 `socket/mod.rs::routable`）的 `Ipv4Addr`。
- **IPv6 主地址**：在 `netenv/mod.rs` 内写专用私有判定 `is_global_unicast_v6(a: Ipv6Addr) -> bool`（`a.segments()[0] >> 13 == 0b001`，即严格的 `2000::/3`，同 `cli/network.rs:92-97` 的 `is_global`；不动公开的 `crate::dns::is_global_v6`，避免改变 `has_global_ipv6()` 的行为，也避免 `64:ff9b::/96` 或 `::ffff:0:0/96` 排在 ULA 之前）。先取第一个满足 `is_global_unicast_v6` 的地址；没有时退回第一个 ULA（`a.is_unique_local()`，`fc00::/7`）；绝不返回链路本地 `fe80::/10`、回环、未指定或组播地址。

### 3.3 三平台实现与限制（M4-D4）

零新依赖、零新 `unsafe`：

- **Windows**（`netenv/windows.rs`）：把 `pick_primary` 拆成 `pick_primary_v4`（已有，按 `metric_v4` 选带非全零 IPv4 网关的物理网卡）与 `pick_primary_v6`（已有，按 `metric_v6` 选带非全零 IPv6 网关的物理网卡），`primary` 仍为 `v4.or(v6)`；从 `v4` 网卡的 `addresses` 与 `gateways` 取 `V4`，从 `v6` 网卡的 `addresses` 取 `V6`（完整 128 位地址）。
  - 已知限制（照实登记）：`ipconfig` 0.3.4 不暴露 `DadState` / `PreferredLifetime` / `SuffixOrigin`，多地址时按 `GetAdaptersAddresses` 顺序取第一个全局单播（次之 ULA），无法区分临时隐私地址、弃用地址或试探地址；默认路由取网卡级网关与 metric，不读逐前缀路由表；双栈异网卡时 `dns` 仍只读 `primary` 网卡。
- **Linux**（`netenv/linux.rs`）：`quick()` 已经同时读 `/proc/net/route`（得 `v4`）与 `/proc/net/ipv6_route`（得 `v6`），不再在 `v4` 存在时丢弃 `v6`；只调一次 `host.addresses()`，分别按 `v4` 网卡与 `v6` 网卡选主地址，并继续为 `primary` 生成 `addresses`。
  - 已知限制（照实登记）：`if-addrs` 0.15 不暴露 netlink `IFA_F_*` 标志，无法区分临时/弃用/试探地址；`/proc/net/ipv6_route` 只读主路由表，且 `parse::proc_ipv6_route` 要求非 `::` 下一跳，点对点/直连型 IPv6 默认路由得 `None`。
- **macOS**（`netenv/macos.rs`）：`quick()` 已经同时跑 `route -n get default`（得 `v4`）与 `route -n get -inet6 default`（得 `v6`），不再在 `v4` 存在时丢弃 `v6`；复用已有的 `host.addresses()` 分别选 `v4`、`v6` 主地址。
  - 已知限制（照实登记）：`if-addrs` 0.15 不暴露 Darwin `IN6_IFF_*` 标志；`route -n get -inet6 default` 命中排除列表时看不到次优路由，且 `gateway: link#N` 无数值网关时得 `None`；`dns` 读 `/etc/resolv.conf`，非每接口 `scutil --dns`。

### 3.4 IPv6 隐私地址轮换不触发假网络变更（M4-D5）

RFC 4941 / 8981 隐私 IPv6 地址每几小时轮换低 64 位接口标识，不是网络切换（已有 `netenv/mod.rs:87-91` 约定），但 `$network.v6.primaryAddress` 仍要拿到轮换后的完整地址。

- `Quick`（`netenv/mod.rs`）保存 `v4: Option<V4>` 与完整 `v6: Option<V6>`（含 128 位 `address`）。因为隐私地址仅每几小时轮换一次，在 Windows / Linux 有线与 Wi-Fi 上 `watch_polling` 因此都会及时发出一次提示，不会出现有线网卡上 `v6.primaryAddress` 永久陈旧的问题。
- `Snapshot` 提供 `pub fn same_network(&self, other: &Snapshot) -> bool`：逐项比较 `primary`、`wifi`、`dns`、`addresses`、`v4`、`v6.interface` 与 `v6.address.map(mask_v6_64)`（低 64 位清零后的 `/64` 前缀）。
- `crates/rurge/src/cli/network.rs` 的 `NetworkChange` 多一个布尔字段 `pub silent: bool`（缺省 `false`）：
  - 当 `!snapshot.same_network(&told)`（真实网络变化：主网卡、网关、DNS、IPv4 地址、IPv6 网卡或 `/64` 前缀、Wi-Fi 任一改变）时，经 `cmd_tx` 发 `NetworkChange { facts, ipv6_usable, silent: false }`；
  - 当 `snapshot.same_network(&told)` 为真但 `snapshot != told`（仅 IPv6 主地址低 64 位变化）时，经**同一个 `cmd_tx` FIFO 通道**发 `NetworkChange { facts, ipv6_usable, silent: true }`，避免绕过通道与在途的 `Command::NetworkChanged` 发生乱序覆盖。
- `crates/rurge/src/cli/run.rs` 主循环收到 `Command::NetworkChanged(change)` 时：若 `change.silent == true`，仅调用 `engine.refresh_network_facts(change.facts)`（只更新 `EngineShared.network` `NetworkCell`，不调 `Engine::network_changed`，不清 DNS 缓存、不重置 WireGuard 与自动组、不触发 `network-changed` 事件脚本、不打 INFO 日志）；否则照旧走完整的 `network_changed(...)`。

### 3.5 文件后端与兼容旧夹具（M4-D6）

- 文件后端（`RURGE_NETWORK_BACKEND=file:<path>`）解析 `Snapshot`：因为 `v4` / `v6` 带 `#[serde(default)]`，现有 JSON 夹具全部无缝通过；新用例可直接写 `v4`、`v6`、`dns` 精确控制 `$network` 的每一个字段。
- **旧夹具兼容只落在 `netenv::file_snapshot`（不落在 `facts_of`）**：`file_snapshot` 检查 JSON 对象里是否显式写了 `"v4"` 键；仅当 JSON 未写 `"v4"` 键、且 `primary` 带有至少一个 IPv4 网关时，才从 `primary` 与 `addresses` 派生 `snapshot.v4 = Some(V4 { interface: primary.interface, address: pick_primary_v4_addr(&snapshot.addresses), router: first_v4(&primary.routers) })`（`pick_primary_v4_addr` 照第 3.2 节排除 APIPA `169.254.0.0/16`）。旧夹具的 `addresses` 里 IPv6 可能是 `/64` 前缀，不从它派生 `v6`。
- `cli/network.rs::facts_of(&Snapshot) -> NetworkFacts` 只做原样字段映射（拷贝 `dns`、`v4`、`v6`），不做猜测——因此真实纯 IPv6 网络上平台给出 `v4: None` 时，绝不会因为网卡上偶有本地 IPv4 / APIPA 地址而伪造出 `$network.v4`。
- `knows_nothing(&Snapshot)` 扩展为 `primary.is_none() && wifi.is_none() && v4.is_none() && v6.is_none()`。

### 3.6 `$network` 视图形状（`rurge-script::host::NetworkView`）

```rust
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkView {
    pub wifi: WifiView,
    pub v4: V4View,
    pub v6: V6View,
    pub dns: Vec<String>,
}
pub struct WifiView { pub ssid: Option<String>, pub bssid: Option<String> }
pub struct V4View {
    pub primary_address: Option<String>,
    pub primary_interface: Option<String>,
    pub primary_router: Option<String>,
}
pub struct V6View {
    pub primary_address: Option<String>,
    pub primary_interface: Option<String>,
}
```

无 Wi-Fi / 无 v4 / 无 v6 时对应子对象仍存在、内部各字段为 `None`（JS 侧映射为 `{ ssid: null, bssid: null }` 等，避免社区脚本写 `$network.wifi.ssid` 或 `$network.v4.primaryAddress` 时抛 `TypeError`）；`dns` 无服务器时为空数组 `[]`；不提供 `cellular-data`。

## 4. `$utils`（M4-D7、D8）

### 4.1 `geoip(ip)`、`ipasn(ip)`、`ipaso(ip)`（M4-D7）

- 输入：`&str`（JS 侧不是字符串时返回 `null`）。
- 解析：去掉首尾 ASCII 空白后 `str::parse::<IpAddr>()`；解析失败（含域名、空串、非法文本）返回 `None`（JS `null`），**不触发任何 DNS 查找**。
- 规范化：调 `ip.to_canonical()`（让 `::ffff:1.2.3.4` 命中 IPv4 记录，与 `GET /v1/geoip` 一致），再调 `self.runtime().stack.geo.describe(ip)`。
- 返回：
  - `geoip`：`answer.country`（ISO 3166-1 alpha-2 字符串，如 `"US"`，未知或未载库为 `None`）。
  - `ipasn`：`answer.asn`（`Option<u32>`；M4b 在 JS 侧返回数字或 `null`，遵循手册与 `scripting/api.html`）。
  - `ipaso`：`answer.organization`（`Option<String>`，未知或未载库为 `None`）。
- 三个查询均纯内存、同步完成，不打缺库告警、不写日志。

### 4.2 `ungzip(bytes)`（M4-D8）

放在 `crates/rurge-script/src/utils.rs`（纯 Rust，不经宿主）：

- 常量 `pub const UNGZIP_MAX: usize = 128 * 1024 * 1024;`（128 MiB，按 M2 设计第 18 节第 4 条的 MiB 口径）。
- 函数 `pub fn ungzip(input: &[u8]) -> Option<Vec<u8>>` 与带上限的 `pub(crate) fn ungzip_limited(input: &[u8], limit: usize) -> Option<Vec<u8>>`（后者供单测在不分配 128 MiB 的前提下测精确边界，另配一条真实 128 MiB 边界或流式炸弹拦截用例）。
- 用 `flate2::read::MultiGzDecoder`（兼容拼接的多成员 gzip 流）配合 `.take((limit as u64) + 1)` 逐块读入：
  - 读到超过 `limit` 字节时立即停止并返回 `None`（防 gzip 炸弹打爆内存）；
  - 任何解压错误（空输入、坏头、坏 CRC、截断）返回 `None`（JS `null`，手册："Returns a Uint8Array, or null on failure"）。

## 5. `$surge`（M4-D9 ～ D15）

### 5.1 `Script.reach` 字段（M4-D9）

在 `crates/rurge-config/src/script.rs` 的 `Script` 结构体加 `pub reach: Reach`，由 `read_script` 从 `entry.origin.reach()` 填入。这样任意脚本（含 `ScriptSource::Remote`）在运行时都知道自己声明在用户本地文本（`Reach::Anywhere`）还是下载文本（`Reach::ManagedCopy` / `Reach::Nowhere`）。不改变任何配置语法与诊断。

### 5.2 `Engine::attach_control` 无环接线（M4-D10）

`crates/rurge-engine/src/engine.rs` 在 `Engine` 上加 `control: OnceLock<Weak<dyn Control>>`（紧邻 `state: OnceLock<Arc<StateStore>>`）与公开方法：

```rust
pub fn attach_control(&self, control: Weak<dyn Control>)
```

- **为何存 `Weak<dyn Control>`**：增强模式开启期间 `LoopControl -> EnhancedMode -> EngineTun` 持有 `Arc<Engine>`；若 `Engine` 持有强引用 `Arc<dyn Control>` 会形成引用环。`rurge run` 主循环在进程整个生命周期持有 `control: Arc<dyn Control>`，传入 `Arc::downgrade(&control)` 即可安全升级且无环。
- `crates/rurge/src/cli/run.rs` 在构造 `control` 之后、`ApiContext` 之前调 `engine.attach_control(Arc::downgrade(&control))`。
- **停机挂死与超时竞态防范**：
  - `crates/rurge/src/cli/run.rs` 在主 `loop` 退出后、调用 `enhanced.disable()` 之前**立刻 `drop(cmd_rx)`**，确保关闭通道，避免停机期间进来的 `Command::EnhancedMode` 塞进缓冲为 4 的通道后一直挂死在 `reply.await` 上；
  - 主循环的 `Command::EnhancedMode(enabled, reply)` 分支在执行 `switch_enhanced` 之前先查 `if reply.is_closed() { continue; }`，避免已超时或被取消的脚本残留在通道里的命令继续误切增强模式；
  - 异步调用的取消通过丢弃 `ScriptHost::set_enhanced_mode_enabled` 返回的 `BoxFuture` 完成（M4b 在工作线程上按 `RunControl` 剩余时限 `timeout`）。

### 5.3 九个方法的精确语义（M4-D11 ～ D15）

| 方法 | 签名（`ScriptHost`） | 语义与差异 |
| ---- | -------------------- | ---------- |
| `setSelectGroupPolicy(group, policy)` | `async fn set_select_group_policy(&self, group: &str, policy: &str) -> bool` | **M4-D11**：照手册只改 `GroupKind::Select` 组（先查 `registry.group(group)` 须存在且 `kind == GroupKind::Select`，再调 `Engine::select_group`，成员不合或不是 `select` 组返回 `false`；不接受空串清覆盖，与 `POST /v1/policy_groups/select` 对自动组的覆盖区分开）。成功时持久写进 `state.json` |
| `selectGroupDetails()` | `fn select_group_details(&self) -> SelectGroupDetails` | **M4-D12**：照手册只列 `GroupKind::Select` 组（按 `registry.group_names()` 顺序，`BTreeMap` 或保序列表）：`groups: BTreeMap<String, Vec<String>>`（每组的子策略名列表），`decisions: BTreeMap<String, String>`（取 `registry.current_member(&name)`，空 `select` 组返回 `None` 时 `decisions` 中省略该键，不填假策略名） |
| `retestGroup(group)` | `async fn retest_group(&self, group: &str) -> Result<Vec<String>, String>` | **M4-D13**：查 `registry.group(group)` 须存在且为自动测试组（`UrlTest`、`Fallback`、`LoadBalance`、`Smart`）；非自动组或不存在返回 `Err`（JS 回调收到 `{}` 或报错，见第 10 节）；否则调 `Engine::test_group(group).await`，返回 `availablePolicyNames: Vec<String>` |
| `setOutboundMode(mode)` | `async fn set_outbound_mode(&self, mode: &str) -> bool` | **M4-D14**：只认精确小写 `"direct"` → `Mode::Direct`、`"global-proxy"` → `Mode::Proxy`、`"rule"` → `Mode::Rule`（与 HTTP API 的 `"proxy"` 不同，清单 L692）。`"global-proxy"` 时先查 `self.global_policy().is_some()`，未配置全局策略返回 `false`（同 `POST /v1/outbound` 400）；其余未知串返回 `false`。成功时持久化到 `state.json` 并返回 `true` |
| `setHTTPCaptureEnabled(b)` | `async fn set_http_capture_enabled(&self, enabled: bool) -> bool` | 调 `self.set_capture(enabled).await`，返回 `true` |
| `setRewriteEnabled(b)` | `async fn set_rewrite_enabled(&self, enabled: bool) -> bool` | 调 `self.set_rewrite(enabled).await`，返回 `true` |
| `setEnhancedModeEnabled(b)` | `async fn set_enhanced_mode_enabled(&self, caller: &ScriptCaller, enabled: bool) -> bool` | **M4-D15**：先查 `caller.reach == Reach::Anywhere`；否则写一条 WARN（只写脱敏脚本名，不写其它数据）并返回 `false`（总设计 P5-D12、Q3）。再升级 `self.control`；未挂接返回 `false`；调用 `control.set_enhanced_mode(enabled).await`，`Ok(())` 返回 `true`，`Err(_)` 写一条 WARN（只写脚本名，不把可能含路径的系统错误放大）并返回 `false` |
| `setCellularModeEnabled(b)` | `fn set_cellular_mode_enabled(&self, _enabled: bool) -> bool` | 恒返回 `false`（清单 L694） |
| `logbook(content)` | `fn logbook(&self, caller: &ScriptCaller, content: &str)` | 截断 `content` 至 `512 KiB`（`rurge_script::logs::RECORD_MAX`，落在 UTF-8 字符边界并接 ` [truncated]`），写一行 `tracing::info!(script = %safe_name(&caller.name), message = %truncated, "script logbook")`（总设计第 9.8 节；阶段 6 再进 Logbook）。`safe_name` 遵循 M3a 规则：`is_name` 为假时写 `"<script>"`，避免把现代写法里带口令的 URL 当脚本名打进日志 |

## 6. `$notification` 与 `notification` 事件（M4-D16 ～ D19）

### 6.1 防循环（FR-SCR-10，M4-D16）

`ScriptCaller` 携带 `pub is_notification_event: bool`（当脚本类型为 `ScriptKind::Event(Some(EventName::Notification))` 时为真）。

`ScriptHost::post_notification(&self, caller: &ScriptCaller, note: Notification) -> Result<String, NotifyError>` 的第一步就是检查 `caller.is_notification_event`：

- 为真时**什么也不写、什么也不发**，立刻返回 `Err(NotifyError::ForbiddenInNotificationEvent)`（固定英文消息 `calling $notification.post inside a notification event script is not allowed`）。
- M4b 在 JS 绑定里把该错误转成抛出的 JS `Error`；脚本未捕获时按 `Outcome::Exception` 中止、无效果（满足 FR-SCR-10 与手册约束）。

### 6.2 通知数据结构、选项与 `identifier`（M4-D17）

```rust
#[derive(Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    /// Echoed verbatim as `$event.data["script-options"]` when passed.
    pub script_options: Option<serde_json::Map<String, serde_json::Value>>,
}
```

- `Notification` 手写 `Debug`：只显示各字段有无及长度（不输出正文与 `script_options` 内容），遵循 P5-D24。
- 缺省或空串语义：手册写 `absent fields are omitted`；调用方传 `None` 的字段在 `NotificationEvent` 中为 `None`（M4b 构 `$event.data` 时省略该键），显式传入的字段保留（包括空字符串 `Some("")`）。
- `script_options`：接受对象形式（包含手册的 8 个键 `action`、`url`、`text`、`media-url`、`media-base64`、`media-base64-mime`、`auto-dismiss`、`sound`，并照手册 "the options object passed to it is echoed back as the `script-options` field" 保留调用方传入的 JSON 对象；M4a 限制单次通知正文各段与序列化后的 `script_options` 合计不超过 4 MiB，超限返回 `Err(NotifyError::TooLarge)`，防内存滥用）。
- `identifier`：**M4-D18**：由 `EngineShared` 上的单调原子计数器 `AtomicU64` 生成 `rurge-script-{n}`（从 1 开始），进程内唯一、可预测且不含敏感信息。

### 6.3 日志分级与脚本日志文件（M4-D19）

每次合规的 `$notification.post` 依次执行三步：

1. **脚本日志文件**：若 `EngineScriptHost` 挂了 `Arc<Logs>`，向该脚本的日志文件写一行（前缀为 `caller.session_id`）：`notification [{identifier}]: {title} | {subtitle} | {body}`（只拼存在且非空的段，受 `Logs::write` 既有 512 KiB 截断与 2 MiB 轮转约束）。
2. **rurge 自身日志**（总设计第 9.9 节）：
   - `INFO` 一行**只写脚本名与 `identifier`**（`tracing::info!(script = %safe_name(&caller.name), identifier = %id, "script posted a notification")`，绝不写 title / subtitle / body / script-options）；
   - `DEBUG` 一行才带 `title` / `subtitle` / `body`（仍不打印 `media-base64` 等大字段或整个 `script_options`）。
3. **通知分派钩子 `NotificationSink`**：

```rust
#[derive(Clone, PartialEq, Eq)]
pub struct NotificationEvent {
    pub identifier: String,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    pub script_options: Option<serde_json::Map<String, serde_json::Value>>,
    pub source_script: Option<String>,
}

pub trait NotificationSink: Send + Sync {
    fn on_notification(&self, event: NotificationEvent);
}
```

- `EngineShared` 持有 `pub notifications: Arc<RwLock<Option<Arc<dyn NotificationSink>>>>`（或 `ArcSwapOption<Arc<dyn NotificationSink>>`，与 `ResolverCell` 同风格，默认 `None`）。
- M4a 里 `EngineScriptHost` 每次成功发通知后调用已注册的 `NotificationSink::on_notification`；测试注入记录用替身即可验证完整载荷与 FR-SCR-10 拦截不触发分派。
- M4b（M2b 之后）由守护进程注册真正的 `NotificationSink`，遍历当前一代 `Config::scripts` 中 `ScriptKind::Event(Some(EventName::Notification))` 的脚本，按配置次序逐个 `Runner::submit`（异步入队，不阻塞调用方）。
- 阶段 6 在同一 `NotificationSink` 管线上接入桌面通知弹出与 rurge 自身通知源。

## 7. `$httpClient`（M4-D20 ～ D29）

### 7.1 方法、请求与应答类型（M4-D20）

在 `crates/rurge-script/src/host.rs` 定义：

- `HttpMethod`：七种 `Get`, `Post`, `Put`, `Delete`, `Head`, `Options`, `Patch`。
- `HttpBody`：
  - `Empty`
  - `Bytes(Vec<u8>)`（字符串 UTF-8 或 `TypedArray` 字节）
  - `Json(Vec<u8>)`（来自 JS 对象序列化后的 JSON 字节：当调用方未在 `headers` 中提供 `Content-Type`（不分大小写）时，发送层自动补 `Content-Type: application/json`）
- `HttpRequest`：
  - `method: HttpMethod`
  - `url: String`
  - `headers: Option<Vec<(String, Vec<u8>)>>`（`Some` 时视为调用方显式给出头表，**覆盖全部缺省头**，不补默认 `User-Agent`，照手册 "If the headers field exists, it overwrites all existing header fields"；`None` 时仅发 HTTP 协议必需头与默认 `User-Agent: rurge/<version>`）。**头校验与帧处理**：任一头名或头值通不过 `http::HeaderName::from_bytes` / `HeaderValue::from_bytes`（含 `:pseudo` 头、CR/LF/NUL、非法空格）一律失败关闭返回 `HttpError::InvalidHeader`（固定消息、不复述头值）；对调用方显式传入的逐跳/帧头（`transfer-encoding`、`content-length`、`connection`、`keep-alive`、`proxy-connection`、`upgrade`）予以剥离并由 `hyper` 按 `HttpBody` 重新定帧，但**保留 `te: trailers`**（gRPC 必须，手册 `scripting/api.html` 示例明确发送 `TE: trailers`）
  - `body: HttpBody`
  - `timeout: Duration`（缺省 5 秒，下限 > 0，上限 300 秒防无界挂死，超限或 `<= 0` 拒绝）
  - `policy: Option<String>`
  - `policy_descriptor: Option<String>`（优先于 `policy`，手册）
  - `insecure: bool`（缺省 `false`）
  - `auto_redirect: bool`（缺省 `true`）
  - `auto_cookie: bool`（缺省 `true`）
  - `binary_mode: bool`（缺省 `false`；透传给 M4b 解码成 `Uint8Array` 或 UTF-8 字符串）
  - `full_header_mode: bool`（缺省 `false`；M4b 按它决定以数组还是对象交付 `headers` 与 `trailers`）
- `HttpResponse`：
  - `status: u16`
  - `headers: Vec<(String, Vec<u8>)>`（保留全部重复字段与原始字节，名字小写；M4b 按 `full_header_mode` 折叠或保留数组，规则同 M3 设计第 9.3 节）
  - `trailers: Option<Vec<(String, Vec<u8>)>>`（**M4-D21**：照 2026-12-15 手册 Mac 6.12.0+，当 chunked HTTP/1.1 或 HTTP/2 应答带非空 trailer section 时为 `Some`，否则 `None`；M4b 在 `None` 时省略 `response.trailers` 键）
  - `body: Vec<u8>`
- `HttpRequest` 与 `HttpResponse` 全部**手写 `Debug`**：URL 仅用 `rurge_config::remote::origin`、头只写个数、正文只写字节数、`policy_descriptor` 永远只写 `"<redacted>"`（P5-D24）。

### 7.2 并发上限与正文上限（M4-D22）

- **每运行并发上限**：**64**（`pub const HTTP_MAX_CONCURRENT: usize = 64;`，照 2026-12-15 手册 `scripting/api.html`；订正总设计第 9.5 节的 20，第 16 节第 2 条）。
  - 通过 `HttpRunBudget`（包装 `Arc<tokio::sync::Semaphore>`，初始许可数默认 64，单测可构造小上限如 2）随单次脚本运行传入。
  - 采用 `try_acquire_owned()`：超过上限立刻返回 `Err(HttpError::TooManyConcurrent)`，不排队阻塞。
- **正文上限**：请求正文与应答正文各自上限 `pub const HTTP_BODY_MAX: usize = 256 * 1024 * 1024;`（256 MiB，按 MiB 口径）。
  - 请求正文在发包前检查长度，超限立刻返回 `Err(HttpError::RequestBodyTooLarge)`。
  - 应答正文流式读取，先看 `body.size_hint().lower() > limit` 提前拒绝，再逐帧累加并在超过 `limit` 时立刻中止连接返回 `Err(HttpError::ResponseBodyTooLarge)`（测试辅助可注入小上限测精确边界）。

### 7.3 URL 校验与凭据头（M4-D23）

- 用 `url::Url::parse` 解析，只允许 `http` 与 `https` 方案且须有非空主机名；其它方案（`file://`、`ftp://`、`data:` 等）返回 `Err(HttpError::InvalidUrl)`（不复述原 URL 的路径/查询/口令）。
- 调用 `rurge_net::http::take_basic_authorization(&mut url)` 剥离 URL 里的用户名口令：
  - 若调用方未显式给出 `Authorization` 头，则作为敏感 `Authorization: Basic ...` 发出；
  - 跨域重定向（scheme / host / port 任一变化）时自动丢弃该由 URL 派生的 `Authorization` 头，绝不发给第三方。

### 7.4 三种路由路径、`policy-descriptor` 安全门与防递归（M4-D24、D25）

三条路径共用同一套前置检查（`self.is_suspended()`——`strict` 托管配置暂停时一律以 `REFUSED_STRICT` 拒绝，任何路由方式包括 `policy-descriptor: "direct"` 都不能绕过）与 `[General] use-local-host-item-for-proxy` 逻辑。优先级：`policy-descriptor` > `policy` > 规则。

1. **`policy-descriptor`（临时策略）**：
   - 调用 `rurge_config::policy::parse_policy("policy-descriptor", descriptor, &synthetic_span)` 解析。
   - **所有脚本一律禁止 `PolicyKind::External` 与 `PolicyKind::WireGuard`**：
     - 禁 `external`：它会起操作系统进程（总设计 P5-D23、第 2.3 节第 26 条），返回固定错误 `Err(HttpError::Policy("external policies are not allowed in policy-descriptor"))`；
     - 禁 `wireguard`：`rurge-proto-wireguard` 的 `WireGuardOutbound::new` 使用进程全局单调 `GENERATION` 与静态 `TUNNELS` 表，临时构造一个 WireGuard 出站会顶掉并关闭 Profile 正在运行的同节 WireGuard 隧道（`Ending::Superseded`）或与热重载竞态；要走 WireGuard 的脚本须用 `policy: "<已定义的策略名>"`，返回固定错误 `Err(HttpError::Policy("wireguard policies are not allowed in policy-descriptor"))`。
   - **Profile 引用安全门（M4-D25）**：检查 `client-cert`、`private-key`、`section-name`、`underlying-proxy` 四个键（与订阅安全门 `crates/rurge-policy/src/assemble.rs:146-210` 一致）：
     - 若 `caller.reach != Reach::Anywhere`（下载文本里的脚本）：出现任一该键即拒绝，返回固定错误（禁止引用用户的 `[Keystore]`、`[WireGuard *]` 与主配置策略）；
     - 若 `caller.reach == Reach::Anywhere`（用户本地文本里的脚本）：允许引用当前一代 `rt.config.keystore` 与运行中 `PolicyRegistry` 里的策略/组（`SpecEnv::lookup` 对接 `PolicyRegistry`——依次查 `PolicyRef::Builtin`、`registry.group(n)` 与 `registry.line(n)` 的协议关键词——所以同时涵盖主配置、订阅导入与派生的 `M (via R)` 策略；`wireguard` 传空片 `&[]` 因 `PolicyKind::WireGuard` 已禁）；有 `underlying-proxy` 时经 `ChainConnector::new(rt.shared.cell.clone(), name)` 链式拨号，否则经 `rt.factory.direct_connector(&spec.common)` 拨号。
   - 调用 `rurge_config::spec::to_spec(&parsed, &env)` 校验：
     - `spec` 为 `None` 或含 `E` 级诊断时拒绝；
     - `ProtoSpec::Reject(b)` 直接按拒绝结局处理（记录 `RecordStatus::Rejected`，不调 `EngineFactory::build`）；
     - 其余经 `rt.factory.build(&spec, connector)` 构造一次性的 `OutboundRef`（仅活在本次请求，不进入 `PolicyRegistry`、不复用、用完即丢），并对代理出站（非 `Direct`）同样套用 `use-local-host-item-for-proxy`。
   - **凭据防泄漏**：`spec.name` 永远是固定字面 `"policy-descriptor"`（绝不用原始字符串）；`parse_policy` / `to_spec` / `EngineFactory::build` 的失败一律映射为**不复述描述符任何子串的固定英文错误**（挡住 `wireguard.rs:73`、`tls.rs:117`、`reader.rs:88-105` 可能的短口令复述）。
2. **`policy`（已有策略、策略组或内置策略）**：
   - 先查 `self.is_suspended()`；再用 `PolicyRef::parse(name)` 与 `policy_known(&registry, name)` 校验存在性（避免 `PolicyRegistry::named` 静默回退成 `REJECT`）；不存在返回 `Err(HttpError::Policy("unknown policy"))` 并把记录结为 `Failed`。
   - 用 `crate::auto::resolve_ready(&registry, &policy_ref, &SelectCtx { host: Some(dst_host) }).await` 解析策略链，照 `route_session` 同样处理 `[General] use-local-host-item-for-proxy` 与 `smart` 重试列表。
3. **均未提供（照规则选，P5-D23 / Q4）**：
   - 构造 `SessionInfo`（`ListenerKind::Internal`，`dst_host`、`dst_port`、`protocol: Http | Https`、`sni`、`http_host`、`user_agent`、`url`（已剥 userinfo），无 `process`、无 `device`），走 `engine.route_session(&rt, &registry, &handle, forwardable)`。
   - `$httpClient` 经拨出的出站直接发 `hyper` 客户端请求，**不经过 `rurge-http` 的代理服务流水线**（不触发 MITM、Rewrite、`http-request` / `http-response` 脚本）。
   - **防 `SCRIPT` 规则与 `[Host] script:` 递归死锁**：在 `rurge-engine` 的 `script_host` 模块定义 `tokio::task_local! { static IN_SCRIPT_HTTP: bool; }` 与 `pub(crate) fn in_script_http() -> bool`，整次 `$httpClient` 执行包裹在 `IN_SCRIPT_HTTP.scope(true, ...)` 中。M3b 注入 `RuleScripts` 与 `DnsScripts` 宿主实现时，第一行先查 `in_script_http()`：为真则立刻返回 `RuleAnswer::NoEffect("skipped inside script request")` / `DnsAnswer::Standard("skipped inside script request")`，彻底消除 `--script-concurrency=1` 或规则/DNS 脚本调用 `$httpClient` 时的线程池互锁，且 M4a 无需改动 `rurge-rules` 或 `rurge-dns`。
   - `Engine::dial_route` 抽一个带自定义连接时限的内部版本 `dial_route_with_timeout(&self, handle, way, timeout)`，用调用方剩余截止时间替代硬编码的 10 秒 `CONNECT_TIMEOUT`。

### 7.5 内存 Cookie 罐（M4-D26）

放在 `crates/rurge-script/src/cookies.rs`（零新依赖，纯 Rust，RFC 6265 最小子集）：

- **隔离与生命周期**：`CookieJar` 存在 `EngineShared` 上，按脚本名（`caller.name`）分桶，仅存内存，重启清空、重载保留，绝不写磁盘、绝不进日志与 `Debug`（手写 `Debug` 仅打印桶数与总条数）。
- **容量上限**（防恶意服务端/脚本撑爆内存）：
  - 单条 Cookie（`name.len() + value.len()`）至多 **4096 字节**（超限丢弃，RFC 6265 §6.1）；
  - 每个域至多 **50 条**、每个脚本至多 **1000 条**、全进程至多 **256 个脚本桶**（超限按最久未用/最早插入淘汰）。
- **解析与存储（`Set-Cookie`）**：
  - 拆首段 `name=value`（空名拒绝）与分号分隔属性（不分大小写）：`Domain`、`Path`、`Max-Age`、`Expires`、`Secure`、`HttpOnly`（忽略，脚本 HTTP 客户端不区分 JS DOM）。
  - `Domain`：去掉首部 `.`、转 ASCII 小写；拒绝单标签域（不含 `.`，如 `com`，`localhost` 仅精确主域匹配）；请求主机为 IP 字面量时忽略非精确匹配的 `Domain`；要求请求主机与 `Domain` 域匹配（相等或以 `.domain` 结尾），不匹配则丢弃整条 `Set-Cookie`（防跨站种 Cookie）。未给 `Domain` 时为 host-only（仅精确匹配当前请求主机）。
  - `Path`：未给或不以 `/` 开头时取 RFC 6265 §5.1.4 默认路径。
  - 过期：`Max-Age`（纯可选符号+ASCII 数字秒数，优先于 `Expires`），`<= 0` 立刻删除已有同名同域同路径条目；`Expires` 解析 HTTP-date（IMF-fixdate / RFC 850 / asctime，使用已有的 `chrono` 解析，解析不出视为会话 Cookie）；两者皆无则作为会话 Cookie 存至进程退出。
- **发送匹配（`Cookie` 头）**：
  - 按 `now` 懒清理过期条目；过滤域匹配、路径匹配（等于或以 `path/` 为前缀，或 `path == "/"`）与 `Secure`（仅 `https` 发送）；按路径更长优先、同长按创建早优先排序。
  - 当 `auto_cookie == true`：若调用方未手动设 `Cookie` 头，直接用罐内结果；若调用方同时手动设了 `Cookie` 头，把罐内条目拼在手动头之前（或跳过与手动头同名的键，保留手动覆盖）。
  - 当 `auto_cookie == false`：既不读罐也不存 `Set-Cookie`，`Cookie` 与 `Set-Cookie` 当普通头透传。

### 7.6 HTTP/1.1 与 HTTP/2 发包、TLS 与重定向（M4-D27、D28）

- **TLS**：
  - `https` 请求用 `rurge_proto::transport::tls::origin_client_config(roots, req.insecure, &[b"h2", b"http/1.1"])`：
    - `roots` 取 `engine.shared().roots`（若测试注入了自定义 CA），否则取缓存的 `rurge_net::tls::union_root_store()`（`EngineShared` 上用 `OnceLock<Arc<RootCertStore>>` 惰性初始化一次，避免每次请求重读 OS 证书库）。
    - `insecure == true` 跳过证书链与主机名校验，仍校验 TLS 1.2/1.3 握手签名。
  - `ServerName` 对域名做 IDNA ASCII 转换，对 IP 字面量用 `ServerName::IpAddress`（不发 SNI）。
- **发包、帧与自定义 `Host`**：
  - 拨出的 `BoxedStream` 先套 `rurge_inbound::Counting::new(stream, handle.clone())` 再做 TLS 与 `hyper` 握手，保证 `up` / `down` 与 `first_byte_ms` 准确。
  - 连接驱动任务一律放进 future 内部持有的 `tokio_util::task::AbortOnDropHandle`（**绝不**挂到 `engine.tracker()` 上脱离生命周期），以便超时或调用方丢弃 `BoxFuture` 时立刻中止连接驱动。
  - `http` 明文走 `hyper::client::conn::http1`（若 `connect_through` 返回了 `forward: Some(proxy_headers)`，发绝对 URI 并带代理头，否则发 origin-form + `Host`；调用方显式给了 `Host` 时以调用方的为准，否则取 URL authority）；`https` 按 ALPN 协商走 `hyper::client::conn::http2` 或 `http1`——走 `http2` 时，若调用方显式给了合法的 `Host` 头，把它映射到 HTTP/2 请求 URI 的 `:authority` 并去掉 `Host` 头（同 `rurge-http::version::fit`，避免 ALPN 选到 `h2` 时悄悄丢掉显式 `Host`），否则用 URL 的 authority；逐跳头按第 7.1 节剥离（保留 `TE: trailers`）。
  - 应答体按帧读（`http_body_util::BodyExt::frame`），同时收集 `data`（累计校验 `<= HTTP_BODY_MAX` 并记 `handle.add_response_body`）与 `trailers`（若有非空 trailer 帧，记入 `HttpResponse::trailers`）。`HEAD`、204、304 不读正文。
  - **取消与超时契约**：`ScriptHost` 的异步方法采用 Rust 标准的 **drop 即取消**（不需要在 `rurge-script` 引入 `tokio-util`）：`http_client.rs` 内部把每一阶段（`route_session`、`dial_route_with_timeout`、TLS 握手、HTTP 握手、`send_request`、读帧）统一包在 `tokio::time::timeout_at(deadline, ...)` 并与 `handle.token().cancelled()`（引擎停机信号）竞争；`HttpRunBudget` 许可与 `AbortOnDropHandle` 均活在该 future 栈帧内，调用方丢弃 future 时立即释放许可、中止连接任务，并由 `SessionHandle` 的 `Drop` 守卫把记录结为 `Failed("cancelled")`。
- **重定向（M4-D28，`auto_redirect == true`）**：
  - 上限 **10** 跳（`pub const HTTP_MAX_REDIRECTS: usize = 10;`），超过返回 `Err(HttpError::TooManyRedirects)`。
  - 每一跳收到响应后，若 `auto_cookie == true`，**先处理该跳的 `Set-Cookie`** 再决定是否重定向。
  - 识别 `301`、`302`、`303`、`307`、`308` 且带合法 `Location` 头：
    - 用当前 `Url::join(location)` 解析相对地址，只允许 `http` / `https` 目标，否则返回 `Err(HttpError::InvalidUrl)`；
    - `303`（非 `GET`/`HEAD`）与 `301` / `302`（`POST`）改方法为 `GET`，丢弃请求正文与 `Content-Type` / `Content-Length`；
    - `307` / `308` 保留原方法与请求正文；
    - 跨源（scheme / host / port 任一变化）剥离 `Authorization`、`Proxy-Authorization`、手动 `Cookie` 头与**显式 `Host` 头**（下一跳使用新目标的 authority 并重新从罐取 Cookie）；`https` 降级到 `http` 同样剥离 `Authorization` 与 `Cookie`。

### 7.7 请求记录（M4-D29）

每一跳（含单跳请求及重定向的每一跳）各自建一条 `SessionHandle`（`engine.new_handle(session)`），用 `Drop` 守卫保证必调 `handle.finish(...)`：

- `listener`: `ListenerKind::Internal`；`listen_port`: `0`（API 序列化为 `null`）；`process`: `ProcessSlot::unknown()`。
- `protocol`: `Http` / `Https`；`method`: HTTP 方法；`url`: 剥离 userinfo 后的当前跳 URL；`status_code`: 应答状态码；`request_body_bytes` / `response_body_bytes`: 实际字节数；`remote_addr` / `dns_ms`: 经 `handle.trail().follow(...)` 自动采集。
- `rule` 与 `policy`：
  - 照规则选：由 `route_session` 填入命中的规则与策略链；
  - 显式 `policy`：`rule = Some("script policy")`，`policy = resolution.chain`；
  - `policy-descriptor`：`rule = Some("script policy-descriptor")`，`policy = vec!["policy-descriptor"]`（绝不写描述符原文）。
- `notes`：加一条 `script: `<name>``（仅当 `rurge_config::policy::is_name(&caller.name)` 为真，否则写 `script`）；重定向的第 2 跳起另加一条 `redirect`。
- 遵守 `crates/rurge/tests/sockets.rs`：全路径走 `Engine` 既有拨号通道，**零新增直接建套接字**（名单仍是 26 项）。

## 8. WebAPI 子集（P1，M4-D30 ～ D32）

放在 `crates/rurge-script/src/webapi/`（`mod.rs`、`base64.rs`、`encoding.rs`、`url.rs`、`crypto.rs`、`fetch.rs`），全部基于锁文件已有依赖（`base64`、`url`、`ring`、`serde_json`），不改任何共用依赖的 feature：

### 8.1 `atob` / `btoa`（`webapi/base64.rs`）

- `btoa_bytes(bytes: &[u8]) -> String` 与 `btoa_str(s: &str) -> Result<String, WebApiError>`：后者先核每个 Unicode 标量值 `<= 0xFF`（latin1），超出返回 `InvalidCharacterError`（对应浏览器 `DOMException`），再标准 Base64 编码（含 `=` 填充）。
- `atob(input: &str) -> Result<Vec<u8>, WebApiError>`：照 WHATWG forgiving-base64：先去掉 ASCII 空白（`U+0009`, `U+000A`, `U+000C`, `U+000D`, `U+0020`）；若长度 `mod 4 == 0` 去掉末尾至多两个 `=`；若余长 `mod 4 == 1` 或含标准表以外字符返回 `InvalidCharacterError`；余长 2/3 时补齐并解码返回原始字节（M4b 转为 latin1 JS 字符串）。

### 8.2 `TextEncoder` / `TextDecoder`（`webapi/encoding.rs`）

- `TextEncoder`：仅 UTF-8，`encode(s: &str) -> Vec<u8>` 直接返回 UTF-8 字节。
- `TextDecoder`：标签只认 UTF-8 家族（不区分大小写且去首尾空白：`"utf-8"`、`"utf8"`、`"unicode-1-1-utf-8"`、`"unicode11utf8"`、`"unicode20utf8"`、`"x-unicode20utf8"`，其余返回 `RangeError`）；支持选项 `fatal: bool`（缺省 `false`）与 `ignore_bom: bool`（缺省 `false`）：
  - `!ignore_bom` 时剥离开头 UTF-8 BOM（`0xEF 0xBB 0xBF`）；
  - `fatal == true` 时遇到非法 UTF-8 序列返回 `TypeError`；`fatal == false` 时按 WHATWG / Rust `String::from_utf8_lossy` 替换为 `U+FFFD`。

### 8.3 `URL` / `URLSearchParams`（`webapi/url.rs`）

- `UrlSearchParams`：内部存 `Vec<(String, String)>`（保留插入顺序与重复键），从查询串（可带前导 `?`）经 `url::form_urlencoded::parse` 解析，序列化经 `url::form_urlencoded::Serializer`（`application/x-www-form-urlencoded`）；支持 `append`、`delete(name, value?)`、`get`、`get_all`、`has(name, value?)`、`set`、`sort`（按 UTF-16 code unit 序稳定排序，与 WHATWG 一致）、`entries`、`to_string`、`size`。
- `ParsedUrl`：包装 `url::Url`，支持 `parse(input, base?)` 以及读取/修改 `href`、`origin`、`protocol`、`username`、`password`、`host`、`hostname`、`port`、`pathname`、`search`、`hash` 与同步 `search_params`；`Debug` 手写，不输出 `username`/`password`/`search` 原文。

### 8.4 `crypto`（`webapi/crypto.rs`，M4-D31）

全部基于 `ring`（已在根 `Cargo.toml` 锁死，零新包、零特性改动）：

- `get_random_values(buf: &mut [u8]) -> Result<(), WebApiError>`：若 `buf.len() > 65536` 返回 `QuotaExceededError`（WebCrypto 规范上限），否则用 `ring::rand::SystemRandom::new().fill(buf)` 填充。
- `HashAlgorithm`：`Sha1`, `Sha256`, `Sha384`, `Sha512`（名称匹配不分大小写，接受 `"SHA-1"` / `"SHA-256"` / `"SHA-384"` / `"SHA-512"`）。
- `subtle::digest(alg: HashAlgorithm, data: &[u8]) -> Vec<u8>`：`ring::digest::digest`。
- `subtle::hmac`:
  - `HmacKey::import_raw(alg: HashAlgorithm, raw: &[u8]) -> HmacKey`（`ring::hmac::Key`）；
  - `sign(&self, data: &[u8]) -> Vec<u8>`；
  - `verify(&self, sig: &[u8], data: &[u8]) -> bool`（常时间校验 `ring::hmac::verify`）。
- `subtle::aes_gcm`:
  - `AesGcmKey::import_raw(raw: &[u8]) -> Result<AesGcmKey, WebApiError>`：支持 **16 字节（AES-128-GCM）与 32 字节（AES-256-GCM）**；24 字节（AES-192-GCM）返回 `NotSupportedError`（与 Chromium WebCrypto 一致，`ring::aead` 亦不提供 192 位；其余长度返回 `DataError`）。
  - `encrypt(&self, iv: &[u8], aad: &[u8], plaintext: &[u8], tag_bits: Option<u32>) -> Result<Vec<u8>, WebApiError>` 与 `decrypt(...)`：
    - `iv` 要求 **12 字节（96 位）**（其它长度返回 `NotSupportedError`，因 `ring::aead::Nonce` 固定 96 位）；
    - `tag_bits` 缺省或为 `Some(128)`（16 字节认证标签；其它合法标签长度返回 `NotSupportedError`，非法值返回 `OperationError`）；
    - 密文格式同 WebCrypto：密文字节紧接 16 字节认证标签；解密校验失败返回 `OperationError`（不泄露细节）。
- 已知限制（192 位 AES-GCM、非 12 字节 IV、非 128 位 tag 返回 `NotSupportedError`）登记进兼容性清单与第 15 节。

### 8.5 `fetch` 适配（`webapi/fetch.rs`，M4-D32）

纯 Rust 请求/应答适配层，复用 `ScriptHost::http_request` 同一条通道：

- 把 `FetchRequest { url, method (默认 GET), headers, body, redirect (follow/manual/error, 默认 follow), timeout }` 转为 `HttpRequest`（`auto_redirect = (redirect == Follow)`，`auto_cookie = false` —— Fetch 默认 `credentials: "same-origin"` 且无浏览器源站概念，脚本要 Cookie 罐用 `$httpClient`，此差异登记；`binary_mode = true`，`full_header_mode = true`）。
- `FetchResponse` 包装 `HttpResponse`，提供 `status`、`ok`（`200..=299`）、`headers`（不区分大小写查询 `get` / `has`，同名按 `", "` 合并）、`bytes()`、`text()`（UTF-8 lossy）、`json()`（`serde_json::from_slice`）。
- 若 `redirect == Error` 且收到 3xx 带 `Location` 返回 `FetchError::RedirectDisallowed`。

## 9. 宿主接口、引擎实现与依赖边界（M4-D33）

### 9.1 `rurge-script::host` 接口

`rurge-script` 继续**不依赖** `rurge-engine`、`rurge-http`、`rurge-rules`、`rurge-dns`、`rurge-policy`、`rurge-net`、`rurge-platform`（总设计第 4 节、P5-D7）：

```rust
// crates/rurge-script/src/host.rs
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Debug)]
pub struct ScriptCaller {
    pub name: Arc<str>,
    pub session_id: Arc<str>,
    pub reach: Reach,
    pub is_notification_event: bool,
}

pub trait ScriptHost: Send + Sync {
    fn network(&self) -> NetworkView;
    fn geoip(&self, ip: &str) -> GeoInfo;
    fn select_group_details(&self) -> SelectGroupDetails;
    fn set_select_group_policy<'a>(&'a self, group: &'a str, policy: &'a str) -> BoxFuture<'a, bool>;
    fn retest_group<'a>(&'a self, group: &'a str) -> BoxFuture<'a, Result<Vec<String>, String>>;
    fn set_outbound_mode<'a>(&'a self, mode: &'a str) -> BoxFuture<'a, bool>;
    fn set_http_capture_enabled<'a>(&'a self, enabled: bool) -> BoxFuture<'a, bool>;
    fn set_rewrite_enabled<'a>(&'a self, enabled: bool) -> BoxFuture<'a, bool>;
    fn set_enhanced_mode_enabled<'a>(&'a self, caller: &'a ScriptCaller, enabled: bool) -> BoxFuture<'a, bool>;
    fn set_cellular_mode_enabled(&self, enabled: bool) -> bool;
    fn logbook(&self, caller: &ScriptCaller, content: &str);
    fn post_notification(&self, caller: &ScriptCaller, note: Notification) -> Result<String, NotifyError>;
    fn http_request<'a>(
        &'a self,
        caller: &'a ScriptCaller,
        budget: &'a HttpRunBudget,
        request: HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>>;
}
```

### 9.2 `EngineScriptHost`（`crates/rurge-engine/src/script_host/`）

拆为四个小文件（避免单文件过长）：

- `mod.rs`：`EngineScriptHost` 结构体（持 `Weak<Engine>` 或 `Arc<Engine>`、可选 `Arc<Logs>`，由 `Engine::script_host(&self, logs: Option<Arc<Logs>>) -> Arc<EngineScriptHost>` 构造）与 `ScriptHost` trait 实现（含 `$network`、`$utils`、`$surge`）。
- `notify.rs`：`NotificationSink`、`NotificationEvent`、单调 `identifier`、FR-SCR-10 守卫与分级日志。
- `policy.rs`：`policy-descriptor` 解析、禁用 `external`、按 `Reach` 检查四项 Profile 引用、无泄漏错误映射与一次性 `OutboundRef` 构造。
- `http_client.rs`：三种路由（`policy-descriptor` > `policy` > 规则）、`origin_client_config` + `union_root_store`、HTTP/1.1 & HTTP/2 `hyper` 客户端、10 跳重定向、Cookie 罐读写、256 MiB 流式正文上限、`trailers` 收集与逐跳 `RequestRecord`。

`EngineShared` 新增三项（均不破坏现有构造器 `EngineShared::new` 与 `Default`）：
- `pub script_cookies: Arc<rurge_script::cookies::CookieJar>`（内存 Cookie 罐，跨重载保留、重启清空）；
- `pub notifications: Arc<NotificationHub>`（含原子 `identifier` 计数与 `ArcSwapOption<Arc<dyn NotificationSink>>`）；
- `pub http_client_roots: Arc<OnceLock<Arc<RootCertStore>>>`（懒加载 `union_root_store()`，有 `shared.roots` 时优先用 `shared.roots`）。

### 9.3 依赖账本（零新第三方包、`Cargo.lock` 仍是 521 个包）

| 文件 | 新增依赖边 | 是否新包 / 是否改特性 |
| ---- | ---------- | --------------------- |
| 根 `Cargo.toml` | `[workspace.dependencies]` 加 `rurge-script = { path = "crates/rurge-script" }` | 否（工作区已有成员） |
| `crates/rurge-script/Cargo.toml` | `flate2`、`base64`、`url`、`ring`、`serde_json`（全部 `.workspace = true`） | 否（锁文件已有、零特性变化） |
| `crates/rurge-engine/Cargo.toml` | `[dependencies]` 加 `rurge-script`、`hyper`、`hyper-util`、`http-body-util`、`http`、`bytes`、`tokio-rustls`（全部 `.workspace = true`；其中四个原本已在 `rurge-engine` 的 `[dev-dependencies]`） | 否（锁文件已有、零特性变化） |
| `crates/rurge-config/Cargo.toml`、`crates/rurge-platform/Cargo.toml`、`crates/rurge-api/Cargo.toml`、`crates/rurge/Cargo.toml` | 不改 | — |

依赖方向保持完全符合 `CLAUDE.md`「架构」与总设计第 4 节：
`rurge (bin) → { rurge-engine → { rurge-script → rurge-config, rurge-http, … }, rurge-api, rurge-platform }`；`rurge-script` 不依赖其它工作区 crate（`rurge-config` 除外）；`rurge-api` 仍只依赖 `rurge-engine` 与 `rurge-config`；`rurge-platform` 仍不依赖任何工作区 crate。

## 10. M4b：接上引擎（等 M2b）

本节在 M2b（`rquickjs` 运行时与事件循环）落地后实施：

1. **事件循环的宿主通道**：在 M2b 的 `QuickJs` 执行者里加一个无界/有界收件箱（`std::sync::mpsc` + 唤醒 `RunControl` 的条件变量或独立信号），当脚本调用异步全局（`$httpClient.*`、`fetch`、`$surge.retestGroup`）时，工作线程经 `tokio::runtime::Handle::spawn` 派发给 `Arc<dyn ScriptHost>`，把 `CancellationToken`（或 `AbortHandle`）挂在本次运行的在途表里；完成时把结果送回收件箱并唤醒事件循环；`$done()`、超时或关闭时立刻取消全部在途任务。
2. **同步全局**：`$network`（按调用或运行开始读 `host.network()`，构出只读普通 JS 对象）、`$utils`（`geoip` / `ipasn` / `ipaso` / `ungzip`，字节经 M3b 的 latin1 往返辅助）、`$surge` 的同步方法与 `setSelectGroupPolicy` / `setOutboundMode` / `setHTTPCaptureEnabled` / `setRewriteEnabled` / `setEnhancedModeEnabled`（在工作线程上 `tokio_handle.block_on` 短异步调用，受 `RunControl` 剩余时间限制）、`$notification.post`（遇到 `NotifyError::ForbiddenInNotificationEvent` 抛 JS `Error`）。
3. **`$httpClient` 与 `fetch` 绑定**：
   - `$httpClient.{get,post,put,delete,head,options,patch}(options, callback)`：第一参为字符串或对象；`body` 为对象时 `JSON.stringify` 并标 `HttpBody::Json`，为 `TypedArray` 时按 latin1 往返取字节；应答 `headers` 与 `trailers`（仅 `Some` 时设键）按 `full-header-mode` 构数组或经 `Proxy` 不分大小写的对象（同 M3b）；`data` 按 `binary-mode` 给 `Uint8Array` 或 UTF-8 字符串；出错时 `callback(errorString, null, null)`。
   - `atob` / `btoa`、`TextEncoder` / `TextDecoder`、`URL` / `URLSearchParams`、`crypto.getRandomValues` / `crypto.subtle`、`fetch` 直接绑定 `rurge-script::webapi` 并在 `fetch` 上返回 Promise。
4. **`notification` 事件分派**：守护进程注册 `NotificationSink`，收到 `NotificationEvent` 时遍历当前一代 `Config::scripts` 中 `Event(Some(Notification))` 的脚本，按序提交 `Runner::submit`，注入 `$event = { name: "notification", data }`（缺的键省略）。

## 11. 凭据、脱敏与日志（总设计 P5-D24 的落实）

- **`policy-descriptor`**：绝不进入 `spec.name`、`RequestRecord.policy`、rurge 日志、错误字符串与 `Debug`。`HttpRequest::Debug` 固定打印 `<redacted>`。测试以 `S3CR3T` 构造含密码的 HTTP / SOCKS5 / Shadowsocks / Trojan 坏描述符与好描述符，断言错误文本、日志（`LogCapture`）、`RequestRecord` 与 `Debug` 均不含 `S3CR3T`。
- **`$httpClient` URL / 头 / 正文 / Cookie**：`SessionInfo.url` 与 `RequestRecord.url` 经 `take_basic_authorization` 剥除 `user:pass@`；`HttpRequest` / `HttpResponse` / `CookieJar` 均手写 `Debug`；rurge 日志绝不打印请求/应答头、正文、Cookie 与 URL 的口令/查询串。
- **`$notification`**：`INFO` 只打印脚本名（经 `is_name` 过滤）与 `identifier`，绝不打印 title / subtitle / body / `script-options`；`Notification` 与 `NotificationEvent` 手写 `Debug` 隐藏正文与选项。
- **`$network`**：`dns`、`v4.address`、`v6.address` 遵守 `CLAUDE.md`「日志的分级」，绝不进入 `INFO` 及以上日志。
- **`$surge.logbook`**：按总设计第 9.8 节写一行 `INFO`（内容截断至 512 KiB），脚本名经 `is_name` 过滤。
- **不变量守卫**：`crates/rurge-platform/tests/unsafe_functions.rs` 仍是 23 项；`crates/rurge/tests/sockets.rs` 仍是 26 项；`Cargo.lock` 仍是 521 个包。

## 12. 测试

所有测试严格遵守 `CLAUDE.md`「测试约定」：只用回环与端口 0、失败也不离开回环与临时目录、为测试自写样例不抄社区代码、计时用例单独循环 20 次以上。

- **`$network`**（`rurge-platform`、`rurge-config`、`rurge`）：
  - 三平台 `FakeHost` 单测：Windows / Linux / macOS 的 IPv4 + IPv6 同网卡与异网卡双栈、纯 IPv6、仅链路本地 IPv6（不返回 `fe80::`）、严格 `2000::/3` 全局单播优先于 ULA（`64:ff9b::1` 不抢占 ULA）、IPv4 跳过 `169.254.0.0/16`；
  - IPv6 隐私地址低 64 位轮换时 `Quick` 感知变化唤醒 `follow`，`same_network` 为真、经 `cmd_tx` 发 `NetworkChange { silent: true }`，只刷新 `NetworkCell` 不触发 `Engine::network_changed`；`/64` 前缀或网卡变化时正常触发；
  - 文件后端新旧 JSON 兼容（JSON 省略 `"v4"` 且 `primary` 含 IPv4 网关时在 `file_snapshot` 内派生 `v4` 且排除 APIPA；真实纯 IPv6 快照 `v4: None` 经 `facts_of` 不伪造 `v4`；完整写 `v4`/`v6`/`dns` 精确透传）。
- **`$utils`**（`rurge-script`、`rurge-engine`）：
  - `ungzip`：正常单成员与多成员 gzip、空/坏数据/截断返回 `None`、恰好等于上限通过、超过上限 1 字节返回 `None`、高压缩比 gzip 炸弹在上限处截停不耗尽内存；
  - `geoip` / `ipasn` / `ipaso`：IPv4、IPv6、IPv4 映射 IPv6（`::ffff:…`）、非法串/域名返回 `None`、未载库返回 `None` 且不打 WARN。
- **`$surge`**（`rurge-config`、`rurge-engine`、`rurge`）：
  - `Script.reach` 对主配置、本地 include、本地模块是 `Anywhere`，对托管配置副本、远程 include、已安装模块是 `ManagedCopy` / `Nowhere`；
  - `setSelectGroupPolicy`：改 `select` 组成功并持久化到 `state.json`，未知组/非成员/自动组返回 `false`；
  - `selectGroupDetails`：只列 `select` 组、含默认首成员、空 `select` 组省略 `decisions`；
  - `retestGroup`：自动组返回可用成员，非自动组/未知组返回 `Err`；
  - `setOutboundMode`：`"direct"` / `"global-proxy"` / `"rule"`、未配全局策略时 `"global-proxy"` 返回 `false`、未知值返回 `false`；
  - `setHTTPCaptureEnabled` / `setRewriteEnabled` 生效并持久化；
  - `setEnhancedModeEnabled`：`Anywhere` 调到替身 `Control` 并反映成败，`ManagedCopy` / `Nowhere` 返回 `false` + WARN 且不触达 `Control`；`Engine` 持弱引用不造成引用环（`Arc::strong_count` 校验）；
  - `setCellularModeEnabled` 恒 `false`；`logbook` 正常与超 512 KiB 截断。
- **`$notification`**（`rurge-engine`、`rurge-script`）：
  - 正常发通知写入脚本日志文件、rurge INFO 不含正文、DEBUG 含正文、`identifier` 单调递增、`NotificationSink` 收到完整 `title` / `subtitle` / `body` / `identifier` / `script_options`；
  - `is_notification_event == true` 时返回 `ForbiddenInNotificationEvent`、不写日志、不触发 `NotificationSink`（FR-SCR-10）；超 4 MiB 载荷拒绝。
- **Cookie 罐**（`rurge-script`）：
  - 主机限定 vs `Domain=` 域匹配、拒绝单标签与不匹配域、IP 字面量、默认路径与路径匹配、`Max-Age` 优先于 `Expires`、`Max-Age=0` 删除、`Secure` 只发 HTTPS、跨脚本隔离、单条 4096 字节与单域/单脚本/全进程上限淘汰。
- **`$httpClient`**（`rurge-engine`）：
  - 回环 `TestServer` 测全部 7 种方法、显式 `headers` 覆盖默认头、`HttpBody::Json` 自动补 `Content-Type`、URL 含 `user:pass@` 发 Basic 认证且跨源重定向不带出；
  - 三种路由：规则匹配（`MODE=rule`）、显式 `policy`（已知与未知）、`policy-descriptor`（HTTP / SOCKS5 假代理、`DIRECT`、`REJECT`、禁 `external` 与 `wireguard`、下载脚本禁四项 Profile 引用、本地脚本支持经 `PolicyRegistry` 解析 `underlying-proxy`、`strict` 托管暂停拒绝、`S3CR3T` 凭据防泄漏）；
  - 头与协议：非法头名/值报 `InvalidHeader`、保留 `TE: trailers`、显式 `Host` 在 HTTP/1.1 与 HTTP/2（`:authority`）均生效且跨源重定向剥离；HTTPS（自定义 CA `shared.roots` 校验通过、自签名证书未设 `insecure` 失败、设 `insecure = true` 通过）、HTTP/2 与 `trailers`（chunked HTTP/1.1 与 HTTP/2 trailer）；
  - 重定向：301/302 POST→GET、303→GET、307/308 保留方法与正文、相对路径、跨源剥认证、Cookie 与显式 `Host`、重定向链中写并回放 Cookie、超 10 跳报错、`auto_redirect = false` 原样返回 3xx；
  - 并发上限（超过立即报 `TooManyConcurrent`，释放后恢复）、正文上限（请求与应答超限）、超时与 drop future 取消（释放预算、中止驱动任务、记录结为 `Failed`）、`IN_SCRIPT_HTTP` `task_local!` 在执行期间为真；
  - `RequestRecord` 核对：`GET /v1/requests/recent`（及引擎 `recent_requests`）出现每一跳，带 `listener: "internal"`、`method`、`url`（无 userinfo）、`status_code`、`request_body_bytes`、`response_body_bytes`、`remote_addr`、脚本备注；
  - `sockets.rs` 与 `unsafe_functions.rs` 照旧通过。
- **WebAPI 纯 Rust 核心**（`rurge-script`）：
  - `atob` / `btoa`（含空白、省略 `=`、非法字符、> U+00FF）；`TextEncoder` / `TextDecoder`（BOM、`fatal`、替换字符、标签）；`URL` / `URLSearchParams`（相对解析、重复键、顺序、`sort`、编码）；`crypto`（随机数与 65536 上限、SHA-1/256/384/512 标准向量、HMAC 签验与篡改拒绝、AES-128/256-GCM 加解密/AAD/错密钥/错标签/192 位与非 12 字节 IV 返回 `NotSupportedError`）；`fetch` 适配（`ok`、不区分大小写头、`json()`、`redirect=error/manual/follow`）。
- **M4b**：待 M2b 之后补 JS 端到端用例与样本集。

## 13. 计划的切法

### 13.1 M4a 不要引擎的后端与纯 Rust 实现

| 任务 | 内容 |
| ---- | ---- |
| 0 | 核对与基线；`Cargo.toml` 依赖接线（根工作区、`rurge-script`、`rurge-engine`，验证 `Cargo.lock` 仍是 521 包）；`Script.reach`（`rurge-config`） |
| 1 | `$network` 三平台 IPv6、`Snapshot` / `NetworkFacts` 扩展、隐私地址防误触发与文件后端（`rurge-platform`、`rurge-config`、`rurge`） |
| 2 | `rurge-script` 纯 Rust 基础：`host` trait 与类型、`utils::ungzip`、`cookies::CookieJar` |
| 3 | `rurge-script` WebAPI 纯 Rust 核心：`base64`、`encoding`、`url`、`crypto`、`fetch` 适配 |
| 4 | `Engine::attach_control`（`rurge-engine`、`rurge`）与 `EngineScriptHost` 的 `$network`、`$utils`、`$surge`、`$notification` |
| 5 | `EngineScriptHost` 的 `$httpClient`（`policy-descriptor` 安全门、三种路由、HTTP/1.1 & HTTP/2 + `trailers`、重定向、Cookie 罐、并发与正文上限、请求记录与凭据用例） |
| 6 | 收尾文档：`docs/api/phase5.md` 的 M4a 一节、兼容性清单、`docs/testing.md`、`docs/status.md`、`CLAUDE.md`、`docs/requirements.md` 与两份 README |

### 13.2 M4b 接上引擎（等 M2b）

| 任务 | 内容 |
| ---- | ---- |
| 0 | 核对 M2b 落下的执行者接口；工作线程宿主异步通道与取消 |
| 1 | `$network`、`$utils`、`$surge`、`$notification` 与 `notification` 事件分派绑定 |
| 2 | `$httpClient` JS 绑定（七方法、选项、头与 `trailers`、二进制与文本、并发预算） |
| 3 | WebAPI 全局绑定（`atob`/`btoa`、`TextEncoder`/`TextDecoder`、`URL`/`URLSearchParams`、`crypto`、`fetch`） |
| 4 | JS 端到端与收尾文档（含 `docs/acceptance/phase5-manual.md` 新增项） |

每个任务结束跑全量门禁（`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test -j 4 --workspace --no-fail-fast`）。

## 14. 已决事项（M4-D1 ～ D33）

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| M4-D1 | M4 拆法 | 按要不要 JavaScript 引擎拆成 M4a（不要引擎，不等 Q1）与 M4b（接上引擎，在 M2b 之后）（第 1.1 节） |
| M4-D2 | `Snapshot` 与 `NetworkFacts` 扩展 | 保留既有 `primary`/`wifi`，新增可选 `v4`、`v6`（`Snapshot` 带 `#[serde(default)]`）并把 `dns` 传入 `NetworkFacts`（第 3.1 节） |
| M4-D3 | 主地址选择 | IPv4 排除回环/未指定/APIPA `169.254.0.0/16`；IPv6 用专用 `2000::/3` 全局单播判定（不动 `dns::is_global_v6`）优先于 ULA，绝不返链路本地（第 3.2 节） |
| M4-D4 | 三平台 IPv6 | 复用已有 `ipconfig` / `/proc/net/ipv6_route` / `route -n get -inet6 default` 与 `if-addrs`，零新依赖、零新 `unsafe`，限制照实登记（第 3.3 节） |
| M4-D5 | 隐私地址防误触发 | `Quick` 存完整 `v6`（有线/Wi-Fi 都能及时唤醒）；`Snapshot::same_network` 掩码比 `/64`；仅低 64 位变化经同一 `cmd_tx` 发 `NetworkChange { silent: true }` 只刷 `NetworkCell` 不触发 `Engine::network_changed`（第 3.4 节） |
| M4-D6 | 文件后端兼容 | 支持显式 `v4`/`v6`/`dns`；仅在 `file_snapshot` 里当 JSON 省略 `"v4"` 且 `primary` 含 IPv4 网关时派生 `v4`（排除 APIPA），`facts_of` 原样映射不猜（第 3.5 节） |
| M4-D7 | `$utils` GeoIP/ASN/ASO | 严格解析 `IpAddr` 不查 DNS、`to_canonical()` 后调 `GeoDb::describe`，无日志无告警（第 4.1 节） |
| M4-D8 | `$utils.ungzip` | `MultiGzDecoder` + 流式 128 MiB 上限，超限或损坏返回 `None`（第 4.2 节） |
| M4-D9 | 脚本来源权限 | `rurge_config::Script` 新增 `pub reach: Reach`，由 `entry.origin.reach()` 填入（第 5.1 节） |
| M4-D10 | `Engine` 到 `Control` | `Engine::attach_control(Weak<dyn Control>)` 弱引用防环；`run.rs` 退出主循环立刻 `drop(cmd_rx)` 并在 `Command::EnhancedMode` 前检查 `reply.is_closed()`（第 5.2 节） |
| M4-D11 | `setSelectGroupPolicy` | 严格只改 `GroupKind::Select` 组，不允许覆盖自动组或空串清覆盖（第 5.3 节） |
| M4-D12 | `selectGroupDetails` | 只列 `GroupKind::Select` 组；空 `select` 组在 `decisions` 中省略该键（第 5.3 节） |
| M4-D13 | `retestGroup` | 仅对自动测试组（`UrlTest`/`Fallback`/`LoadBalance`/`Smart`）生效，返回 `availablePolicyNames`（第 5.3 节） |
| M4-D14 | `setOutboundMode` | 精确认 `"direct"` / `"global-proxy"` / `"rule"`；无全局策略时 `"global-proxy"` 返回 `false`（第 5.3 节） |
| M4-D15 | `setEnhancedModeEnabled` | 仅 `Reach::Anywhere` 脚本允许；下载文本的脚本写 WARN 返回 `false`；`setCellularModeEnabled` 恒 `false`（第 5.3 节） |
| M4-D16 | FR-SCR-10 防环 | `caller.is_notification_event` 为真时返回 `NotifyError::ForbiddenInNotificationEvent`（M4b 抛 JS 异常），不写日志不分派（第 6.1 节） |
| M4-D17 | 通知载荷与选项 | `Notification` 手写 `Debug` 藏内容；`script_options` 原样回传 JSON 对象；总载荷上限 4 MiB（第 6.2 节） |
| M4-D18 | 通知 `identifier` | 进程内单调 `rurge-script-{n}`（第 6.2 节） |
| M4-D19 | 通知日志与分派 | 写脚本日志文件 + rurge INFO（仅脚本名与 id）+ DEBUG（内容）+ `NotificationSink` 钩子（第 6.3 节） |
| M4-D20 | `$httpClient` 形状与头 | 七种方法、`HttpBody::{Empty, Bytes, Json}`、显式 `headers` 覆盖全部默认头；非法头名/值失败关闭（`InvalidHeader`）；剥逐跳/帧头由 `hyper` 定帧但保留 `TE: trailers`；手写 `Debug` 藏凭据与正文（第 7.1 节） |
| M4-D21 | `trailers` | 照 2026-12-15 手册支持 chunked HTTP/1.1 与 HTTP/2 应答 `trailers`（无 trailer 时省略）（第 7.1 节） |
| M4-D22 | 并发与正文上限 | 每运行 64 并发（照 2026-12-15 手册，超限立刻拒）、请求与应答正文各 256 MiB（流式截停）（第 7.2 节） |
| M4-D23 | URL 与 Basic 认证 | 只收 `http`/`https`；`take_basic_authorization` 剥 userinfo 并在跨源重定向时丢弃（第 7.3 节） |
| M4-D24 | 三种路由、时限与防递归 | `policy-descriptor` > `policy`（先查 `policy_known`）> 规则，三条共享 `is_suspended()` 与 `use-local-host-item-for-proxy`；不经 `rurge-http` 代理流水线；`IN_SCRIPT_HTTP` `task_local!` 供 M3b 跳过递归 `SCRIPT`/`script:`；拨号受调用方 `timeout` 约束（第 7.4 节） |
| M4-D25 | `policy-descriptor` 安全门 | 所有脚本禁 `external` 与 `wireguard`；下载文本脚本禁 `client-cert`/`private-key`/`section-name`/`underlying-proxy`，本地脚本经 `PolicyRegistry` 解析 `underlying-proxy`；错误与记录不复述描述符原文（第 7.4 节） |
| M4-D26 | 内存 Cookie 罐 | 按脚本名分桶的 RFC 6265 最小子集，限 4096B/条、50 条/域、1000 条/脚本、256 桶，重启清空、不落盘不进日志（第 7.5 节） |
| M4-D27 | HTTP/1.1 & HTTP/2、TLS 与取消 | 经 `origin_client_config` + 缓存 `union_root_store()`（优先 `shared.roots`）+ `Counting` + `hyper`（`AbortOnDropHandle`）；HTTP/2 显式 `Host` 映射 `:authority`；drop `BoxFuture` 即取消，同时竞 `deadline` 与 `handle.token()`（第 7.6 节） |
| M4-D28 | 重定向 | 上限 10 跳，按 RFC 9110 处理 301/302/303/307/308，跨源剥认证、Cookie 与显式 `Host`，降级剥认证和 Cookie，每跳先收 `Set-Cookie`（第 7.6 节） |
| M4-D29 | 请求记录 | 每跳独立 `SessionHandle`（`ListenerKind::Internal`），`notes` 记脱敏脚本名（`is_name`）与 `redirect`（第 7.7 节） |
| M4-D30 | WebAPI 编码与 URL | WHATWG forgiving-base64、UTF-8 `TextEncoder`/`TextDecoder`、`url` 支持的 `ParsedUrl` 与保序 `UrlSearchParams`（第 8.1 ～ 8.3 节） |
| M4-D31 | WebAPI `crypto` | 基于 `ring`：`getRandomValues`（65536 上限）、SHA-1/256/384/512、HMAC、AES-128/256-GCM（12 字节 IV、128 位 tag；192 位与其它参数返回 `NotSupportedError`）（第 8.4 节） |
| M4-D32 | `fetch` 适配 | 经 `ScriptHost::http_request`，默认 `auto_cookie = false`、`redirect = follow`（第 8.5 节） |
| M4-D33 | 依赖边界 | `rurge-script` 仍只依赖 `rurge-config` 与锁文件已有第三方包；`rurge-engine` 依赖 `rurge-script` 实现 `ScriptHost`；`Cargo.lock` 仍是 521 包（第 9 节） |

## 15. 留给项目所有者的

- 总设计 Q1：M4b 等 M2b，M2b 等 Q1（下载 `rquickjs` 0.14.0 三个包）。M4a 不等。
- 总设计 Q3：下载文本里的脚本禁 `$surge.setEnhancedModeEnabled`、禁 `policy-descriptor` 引用主配置 `[Keystore]` / `[WireGuard *]` / 策略，是否够严或过严；另外 `policy-descriptor` 对所有脚本都禁止了 `wireguard`（避免顶掉主配置正在运行的同节隧道，要用请写 `policy: "<策略名>"`），要不要放开。
- 总设计 Q4：`$httpClient` 不给 `policy` 时照规则选（本设计做法）还是改走 `DIRECT`。
- 2026-12-15 手册新增、属 M2b 范围的变化：`$persistentStore.write` 在 Mac 6.13.0+ 把非字符串值序列化为 JSON 写入（M2 细化设计第 11.3 节写的是"不是字符串返回 `false`"），M2b 时要不要跟进。
- `$httpClient` 的请求进 `GET /v1/requests/recent` 与 `/active`，不进内存抓包 `CaptureStore`（`/v1/rurge/capture/...`）；要不要在抓包开关开着时也存进 `CaptureStore`。
- 三平台 IPv6 主地址挑选限制（第 3.3 节）：`ipconfig` / `if-addrs` 均不区分临时隐私地址与弃用/试探地址，且点对点无数值网关的 IPv6 默认路由得 `None`；若以后要精准区分需额外平台代码或系统接口。
- WebCrypto AES-GCM 限制（第 8.4 节）：基于 `ring` 仅支持 128/256 位密钥、12 字节 IV 与 128 位 tag（192 位与其他长度返回 `NotSupportedError`）；若社区脚本需要非 12 字节 IV 或 192 位密钥，可改用锁文件里已有的 `aes-gcm` 0.11.1。

## 16. 对上位设计正文的订正

写本文时改了阶段 5 总设计正文意思的地方。总设计第 18 节加一行指到这里：

1. 总设计第 1.4 节 "M3、M4 在 M2 之后"：M4 改成按要不要 JavaScript 引擎拆成 M4a（不要引擎，不等 Q1）与 M4b（接上引擎，在 M2b 之后）（第 1.1 节）。
2. 总设计第 9.5 节 `$httpClient` 的 "每次运行至多 20 个并发请求" 与响应对象不含 `trailers`：照 2026-12-15 手册（Mac 6.12.0+）改成每次运行至多 **64** 个并发请求，并支持 chunked HTTP/1.1 与 HTTP/2 应答的 `trailers` 字段（第 7.1、7.2 节）。
3. 总设计第 9.5 节与第 9.7 节写的 MB（256 MB、128 MB）以及第 9.8 节写的 512 KB：同 M2 细化设计第 18 节第 4 条，均按 MiB / KiB 算（256 MiB、128 MiB、512 KiB）（第 4.2、5.3、7.2 节）。

## 17. 需同步的文档

| 文档 | 改动 | 时机 |
| ---- | ---- | ---- |
| `docs/README.md` | 本文一项 | 随本文 |
| `CLAUDE.md` | 「现在在哪里」阶段 5 那一条记下本文 | 随本文 |
| 总设计 | 第 18 节加一行，指到本文第 16 节 | 随本文 |
| M4a 的计划 | 新建 | 开工之前 |
| M4b 的计划 | 新建 | M2b 做完之后 |
| `docs/api/phase5.md` | M4a：`$network` 字段与文件后端、`$httpClient` 请求记录的字段与备注、通知日志分级、照实写还没有脚本会运行；M4b：全局 API JS 行为与 `notification` 事件 | M4a、M4b 收尾 |
| `docs/surge-compatibility-matrix.md` | 第 8.1 节 WebAPI（L671）、第 8.2 节 `$network`（L680）、`$httpClient`（L686，并发 64 与 `trailers`）、`$notification`（L689、L690）、`$utils`（L691）、`$surge`（L692 ～ L694）、第 8.3 节 `event`（L707） | M4a、M4b 收尾 |
| `docs/acceptance/phase5-manual.md` | 真实网络上的 `$network`、`$httpClient`（含 HTTPS 与重定向）、`$surge`、`$notification` 与 WebAPI | M4b 收尾 |
| `docs/testing.md` | M4a 新增用例过滤词 | M4a、M4b |
| `docs/status.md`、`docs/requirements.md`、两份 README | M4a 一节（照实写"还没有脚本会运行"）；M4 做完时的状态 | M4a、M4b 收尾 |

## 18. 写计划与执行时对正文的订正

写计划与执行时改了本文正文意思的地方从第 1 条往下编号，计划里标着"订正设计第 18 节第 N 条"的指到这里。

1. **M4b 评审，订正第 7.4 节**。同名 DNS 查询可能在调用 `DnsScripts::run` 之前就合并到已有查询。解析器遇到 `[Host] script:` 时先问宿主 `skip_reason()`，处于脚本 HTTP 请求中则直接走标准解析，跳过脚本缓存和等待队列。普通请求仍按脚本名和域名合并。
2. **M4b 评审，补充第 10 节第 4 项**。进程为通知接收任务预留至多 1024 个名额和 32 MiB 的序列化数据。一条通知的所有接收脚本共用一份数据，最后一个任务退出或取消时释放整批额度。容量不足时保留发布日志、给出告警，跳过本次分派，避免单工作线程等待自身释放容量。单条通知原有的 4 MiB 限制仍然生效。
