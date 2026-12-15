# 阶段 5 / M4a「其余的全局 API（不要引擎的部分）」实施计划

> **执行方式**：交给 Pi，由协调的会话逐个任务派工、逐个任务评审（M4 设计第 13 节；做法同 M1、M2a、M3a）。
>
> - 协调的会话每个任务开一个 Pi 会话，交给它这个任务的全文与要用的接口（派工文件）。Pi 做完把报告写进派工文件指定的路径，在本地提交。
> - 协调者读改动、重核门禁日志、评审。有问题回到同一个 Pi 会话修正，再评审；过了才派下一个任务。
> - 每个任务：先写失败的用例、看到红；再实现到绿；跑门禁；对照本任务的「判据」与「全局约束」逐条自查；最后提交（**只在本地，不推送**）。钉住现有行为的用例（任务里写明"不要求先红"的）可以一写就绿，但任务里写了"改坏验证"的要照做。**红的日志在实现之前跑出来**：不要实现之后再临时改坏代码补跑。
> - 与计划的出入记进末尾的「执行期修正记录」，**不改计划的正文**。
>
> **停点**：M4a 做完之后，M4b（接上 JavaScript 引擎）在 M2b 之后写、之后做；M2b 等项目所有者回答阶段 5 总设计 Q1（rquickjs 的三个包要从 crates.io 下载）。推送也归所有者。**M4a 做完时还没有任何脚本会运行**（设计第 1.2 节）：没有 JavaScript 引擎，守护进程只在运行期多挂载了 `Engine::attach_control` 与扩展后的 `NetworkFacts`；`$utils`、`$surge`、`$notification`、`$httpClient` 与 WebAPI 纯 Rust 核心全部通过 Rust 单测与真实 `Engine` 端到端用例验证，没有经过真的 JavaScript 脚本。文档照实写。

**目标**：FR-SCR-04（`$httpClient`、`$network`、`$utils`、`$surge`）、FR-SCR-05（WebAPI 子集，P1）、FR-SCR-07 的 `notification` 事件与 FR-SCR-10 里不要 JavaScript 引擎的全部后端与纯 Rust 实现（M4 设计第 1.2 节）：

- 依赖接线（零新第三方包、`Cargo.lock` 仍是 521 个包）与 `Script.reach`（任务 0）。
- `$network` 三平台 IPv6、`Snapshot` / `NetworkFacts` 扩展、IPv6 隐私地址轮换静默刷新与文件后端兼容（任务 1）。
- `rurge-script` 纯 Rust 基础：`ScriptHost` trait 与 DTO（手写 `Debug`）、`HttpRunBudget`、`utils::ungzip`（128 MiB 流式上限）、`cookies::CookieJar`（内存 RFC 6265 子集带上限）（任务 2）。
- `rurge-script` WebAPI 纯 Rust 核心：`atob` / `btoa`、`TextEncoder` / `TextDecoder`、`ParsedUrl` / `UrlSearchParams`、`crypto`（`ring`）与 `fetch` 适配（任务 3）。
- `Engine::attach_control` 弱引用接线（含 `run.rs` 停机 `drop(cmd_rx)` 与 `reply.is_closed()` 守卫）与 `EngineScriptHost` 的 `$network`、`$utils`、`$surge`、`$notification`（含 FR-SCR-10 防环与 `NotificationHub` / `NotificationSink`）（任务 4）。
- `EngineScriptHost` 的 `$httpClient`（`policy-descriptor` 禁 `external` 与 `wireguard`、三条路由共用 `is_suspended()` 与 `use-local-host-item-for-proxy`、`IN_SCRIPT_HTTP` 防递归、HTTP/1.1 & HTTP/2 + `trailers` + 显式 `Host`、10 跳重定向、Cookie 罐、64 并发与 256 MiB 正文上限、逐跳请求记录、drop 取消与 `S3CR3T` 凭据用例）（任务 5）。
- 收尾文档：`docs/api/phase5.md` 的 M4a 一节、兼容性清单、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、两份 README（任务 6）。

**架构**：

- `rurge-config` 仍不依赖任何工作区 crate；`Script` 新增 `pub reach: Reach`，`NetworkFacts` 新增 `v4`、`v6`、`dns`。
- `rurge-platform` 仍不依赖任何工作区 crate，零新增 `unsafe`；`netenv::Snapshot` 与 `Quick` 保留三平台已读出的 IPv6 默认路由网卡与完整主地址，并提供 `Snapshot::same_network`。
- `rurge-script` 仍只依赖 `rurge-config` 与锁文件已有第三方包（新加 `flate2`、`base64`、`url`、`ring`、`serde_json`，全部 `.workspace = true`、零特性变化）；定义 `ScriptHost` trait、`cookies`、`utils`、`webapi`。
- `rurge-engine` 依赖 `rurge-script` 与已有 HTTP 客户端依赖（`hyper`、`hyper-util`、`http-body-util`、`http`、`bytes`、`tokio-rustls`，全部 `.workspace = true`、零特性变化），在 `src/script_host/` 实现 `EngineScriptHost`，全部出站拨号走既有 `Engine` / `EngineFactory` / `ChainConnector`，零直接建套接字。
- `rurge-api` 仍只依赖 `rurge-engine` 与 `rurge-config`。

**技术栈**：全部在 `Cargo.lock` 里。**不下载任何东西、不引入新第三方包、不改任何共用依赖的 feature**。

**依据**：

- M4 细化设计（下文简称"设计"）：`docs/superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md`。
  - M4a 用到第 1 ～ 9、11 ～ 16 节；第 10 节（M4b）作接口参照。
  - 设计与本计划「计划期决定」不一致的，以计划为准。
- 阶段 5 总设计：`docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md`（第 18 节含 M4 订正）。
- `CLAUDE.md`「必须遵守的规矩」「测试约定」「这台开发机」三节。

## 全局约束

**依赖与不变量**

- 只在任务 0 修改根 `Cargo.toml`、`crates/rurge-script/Cargo.toml` 与 `crates/rurge-engine/Cargo.toml`，全部使用 `.workspace = true` 且**不修改任何已有依赖的 `features`**；任务 1 ～ 6 不改任何 `Cargo.toml` 与 `Cargo.lock`。
- `Cargo.lock` 始终保持 **521 个 `[[package]]`**（不引入任何新的第三方 crate）。`cargo` 要下载任何东西就停下报告。
- `crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 仍是 **23 项**；不加任何 `#[allow(unsafe_code)]`。
- `crates/rurge/tests/sockets.rs` 的 `LISTED` 仍是 **26 行**；M4a 的生产代码不直接建套接字、不调 `lookup_host`、不建 `NoopSocketHook`。
- 依赖方向不变：`rurge-config` 与 `rurge-platform` 不依赖工作区 crate；`rurge-script` 只依赖 `rurge-config`；`rurge-api` 只依赖 `rurge-engine` 与 `rurge-config`。

**测试与平台**

- 缺省的 `cargo test` 不碰系统设置、不执行 `netsh` / `route` / `ipconfig` / `ip` / `nmcli` / `iw` / `networksetup`、不建网卡、不离开回环与临时目录。
- 所有网络测试只用 `127.0.0.1` / `[::1]` 回环与端口 0（或 `closed_tcp_port()`），Profile 写了主机名时另给第二道防线（`[Host]` 钉到 `127.0.0.1` 或拒绝连接器）。
- 测试用的 Profile、证书、脚本名、HTTP 样本全部为测试自写，不抄社区 GPL 代码。
- 凭据标记统一用 `S3CR3T`；断言它不出现在 `Debug`、错误文本、日志（`LogCapture`）与 `RequestRecord` 里。
- 新写的计时 / 取消 / 并发测试提交前单独循环跑 20 次以上并写进报告。
- 内联 `#[cfg(test)] mod tests {` 放在文件末尾（`sockets.rs` 规则）。
- 三个平台的 `netenv` 读者（`windows.rs`、`linux.rs`、`macos.rs`）都在本机编译并经 `FakeHost` 测，不新增 `#[cfg(unix)]` / `#[cfg(windows)]` 平台专属测试块。

**门禁与这台开发机**

- 门禁三步：`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test -j 4 --workspace --no-fail-fast`。
- 跑 `cargo fmt` 前设 `$env:RUSTFMT = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\rustfmt.exe"`。
- 每步日志用重定向写并追加 `exit=$LASTEXITCODE`，不用 `Tee-Object`；重跑另写 `…-rerun.log` / `…-final-*.log`，绝不覆盖前一遍日志。
- **不用 `-p`，不用 `--release`**；跑全量前先 `df -h /d`，剩余不足 15 GiB 就停下报告。
- 偶发 `STATUS_HEAP_CORRUPTION` / `STATUS_ACCESS_VIOLATION` 只单独重跑那一个测试二进制并补数照实记；`cli` 的 `rurge.exe` 孤儿进程按 `dispatch-rules.md` 清理并照实记。
- 不加新集成测试二进制（不新建 `tests/*.rs`），全量结果行数保持 **97** 行，忽略数保持 **33**。

**写法与提交流程**

- 代码注释、错误消息、日志、断言信息一律用英文；注释引用设计或计划写 `phase 5 M4 design 7.4`、`the phase 5 / M4a plan's P6`。
- 逐字给出的文本（各节「原文」）一字不改；表内与提交说明只用直引号 `"`，禁用弯引号。
- 文档与报告用写/改文件工具改，绝不用 shell 管道读出再写回同一文件；计划末尾两张表只追加、不改旧行。
- 提交只在本地 `phase5-m4` 分支，不 push / pull / fetch / amend；提交说明先写工作区文件再 `git commit -F <文件>`；Pi 提交不带署名行。

## 评审要点（Review Focus）

以下五类最容易在实际使用中咬到用户的边界情形，必须在对应任务的用例里钉住：

1. **真实纯 IPv6 网络下网卡残留 APIPA `169.254.x.x` 或本地 IPv4 地址（任务 1）**：平台无 IPv4 默认路由时 `Snapshot.v4` 为 `None`，即使 `Snapshot.addresses` 含 IPv4，`facts_of` 也不得伪造 `$network.v4`；仅文件后端在 JSON 显式省略 `"v4"` 且 `primary` 含 IPv4 网关时才派生 `v4` 并排除 `169.254.0.0/16`。
2. **gzip 炸弹与多成员 gzip（任务 2）**：极高压缩比输入在流式解压跨过 128 MiB（测试用小上限 + 一条高压缩比大展开样本）时立刻返回 `None`，不分配远超上限的内存。
3. **下载脚本试图通过 `$surge` 或 `policy-descriptor` 提权（任务 4、5）**：`Reach::ManagedCopy` / `Reach::Nowhere` 脚本调 `set_enhanced_mode_enabled` 返回 `false` + WARN 且不触达 `Control`；调 `$httpClient` 携带 `client-cert` / `private-key` / `section-name` / `underlying-proxy` 被拒绝；任意脚本携带 `external` 或 `wireguard` 的 `policy-descriptor` 被拒绝且凭据 `S3CR3T` 不出现在错误、日志、`Debug` 或 `RequestRecord` 中。
4. **`$httpClient` 显式 `Host`、跨源重定向凭据剥离与 drop 取消（任务 5）**：自定义 `Host` 在 HTTP/1.1 与 HTTP/2（`:authority`）均生效，跨源重定向时连同 `Authorization` / `Proxy-Authorization` / `Cookie` 一并剥离；drop 在途 `BoxFuture` 立刻释放 `HttpRunBudget` 许可、中止 hyper 驱动任务、把 `RequestRecord` 结为 `Failed`。
5. **`rurge run` 停机期间并发调 `set_enhanced_mode` 不挂死（任务 4）**：主循环退出后立刻 `drop(cmd_rx)`，停机中发来的 `Command::EnhancedMode` 立刻返回错误而不是挂死在缓冲通道上；调用方已取消/丢弃 `reply` 时主循环跳过 `switch_enhanced`。

---

## 文件结构

| 文件 | 变更 | 负责任务 | 职责 |
| ---- | ---- | -------- | ---- |
| `Cargo.toml` | 修改 | 0 | `[workspace.dependencies]` 加 `rurge-script = { path = "crates/rurge-script" }` |
| `crates/rurge-script/Cargo.toml` | 修改 | 0 | `[dependencies]` 加 `flate2`、`base64`、`url`、`ring`、`serde_json`（全部 `.workspace = true`） |
| `crates/rurge-engine/Cargo.toml` | 修改 | 0 | `[dependencies]` 加 `rurge-script`、`hyper`、`hyper-util`、`http-body-util`、`http`、`bytes`、`tokio-rustls`（全部 `.workspace = true`） |
| `crates/rurge-config/src/script.rs` | 修改 | 0 | `Script` 新增 `pub reach: Reach`（取自 `entry.origin.reach()`） |
| `crates/rurge-platform/src/netenv/{mod,windows,linux,macos,watch}.rs` | 修改 | 1 | `V4` / `V6`、`Snapshot::{v4, v6, same_network}`、`Quick::{v4, v6}`、严格 `2000::/3` 与排除 APIPA 的主地址选择、`file_snapshot` 兼容 |
| `crates/rurge-config/src/network.rs`（及测试字面量） | 修改 | 1 | `Ipv4Facts` / `Ipv6Facts`、`NetworkFacts::{v4, v6, dns}` |
| `crates/rurge-engine/src/engine.rs` | 修改 | 1, 4, 5 | `refresh_network_facts`（任务 1）；`attach_control`、`control`（任务 4）；`dial_route_with_timeout`（任务 5） |
| `crates/rurge/src/cli/{network,run}.rs` | 修改 | 1, 4 | `NetworkChange::silent` 与静默刷新路径（任务 1）；`attach_control`、`drop(cmd_rx)`、`reply.is_closed()`（任务 4） |
| `crates/rurge-script/src/{lib,host,utils,cookies}.rs` | 修改/新建 | 2 | `ScriptHost` trait 与 DTO、`HttpRunBudget`、`ungzip`、`CookieJar` |
| `crates/rurge-script/src/webapi/{mod,base64,encoding,url,crypto,fetch}.rs` | 新建 | 3 | WebAPI 纯 Rust 核心（P1） |
| `crates/rurge-engine/src/shared.rs` & `crates/rurge-engine/src/lib.rs` | 修改 | 4, 5 | `EngineShared` 挂 `NotificationHub`（任务 4）、`CookieJar` 与 `http_client_roots`（任务 5）；导出 `script_host` |
| `crates/rurge-engine/src/script_host/{mod,notify}.rs` | 新建 | 4 | `EngineScriptHost`（`$network` / `$utils` / `$surge` / `$notification`）与 `NotificationHub` / `NotificationSink` |
| `crates/rurge-engine/src/script_host/{policy,http_client}.rs` | 新建 | 5 | `policy-descriptor` 安全门与 `$httpClient` 完整实现 + 端到端测试 |
| `docs/api/phase5.md`、`docs/surge-compatibility-matrix.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md` | 修改 | 6 | M4a 收尾文档（新文由协调者核对代码给出） |

---

## 任务 0：开工前核对、依赖接线与 `Script.reach`

**文件**：
- 修改：`Cargo.toml`、`crates/rurge-script/Cargo.toml`、`crates/rurge-engine/Cargo.toml`、`crates/rurge-config/src/script.rs`
- 同步：`docs/superpowers/plans/2026-12-15-phase5-m4a-global-apis-no-engine-plan.md`（执行期修正记录）

**接口**：
- 产出：`rurge_config::script::Script` 多字段 `pub reach: Reach`（`rurge_config::Reach` 已在 `rurge-config` 顶层导出）；工作区 `[workspace.dependencies]` 有 `rurge-script`；`rurge-script` 与 `rurge-engine` 的 `[dependencies]` 具备任务 2 ～ 5 所需工作区依赖。

**步骤**：
- [ ] **步 1（开工前核对与基线提交）**：在动任何代码前，对照开工时的 `HEAD` 核对 P1 ① 的基线（`df -h /d`、`Cargo.lock` 的 `[[package]]` 数、`unsafe_functions.rs` 23、`sockets.rs` 26、带账户名文件数 26，跑一遍全量门禁确认基线 97 / 5768 / 0 / 33），并按 P1 ② 核对任务 0 ～ 5 将改动的行号与字面量数量，写入本计划「执行期修正记录」并单独提交 `docs: 阶段 5 / M4a 任务 0：开工前核对（修正记录第 … 行）`。
- [ ] **步 2（依赖接线）**：照 P2 ① 修改根 `Cargo.toml`、`crates/rurge-script/Cargo.toml`、`crates/rurge-engine/Cargo.toml`。跑 `cargo check --workspace --offline` 确认**零下载**且 `Cargo.lock` 的 `[[package]]` 仍为 521、没有共用依赖换特性。
- [ ] **步 3（先红测试）**：在 `crates/rurge-config/src/script.rs` 测试模块新增 3 条用例（见 P2 ②）：
  1. `script_reach_is_anywhere_for_profile_local_include_and_local_module`
  2. `script_reach_is_managed_copy_for_managed_profile_remote_script`
  3. `script_reach_is_nowhere_for_remote_include_and_installed_module`
  先在 `Script` 上加字段 `pub reach: Reach`（初始给占位值 `Reach::Nowhere` 让用例编得过），跑聚焦测试看到 1、2 条红并存 `red-task-0.log`。
- [ ] **步 4（实现到绿）**：`read_script`（`crates/rurge-config/src/script.rs:939`）填入 `reach: entry.origin.reach()`。跑聚焦测试至全绿存 `green-task-0.log`。
- [ ] **步 5（全量门禁与提交）**：核 `Cargo.lock` 仍是 521 个 `[[package]]`、语料库与模块快照未变；跑三步全量门禁（期望 97 / 5771 / 0 / 33），写执行期修正记录并提交 `feat(config): 接线 M4a 依赖并记录 Script.reach`。

---

## 任务 1：`$network` 三平台 IPv6、`Snapshot` / `NetworkFacts` 扩展与隐私地址静默刷新

**文件**：
- 修改：`crates/rurge-platform/src/netenv/{mod,windows,linux,macos,watch}.rs`
- 修改：`crates/rurge-config/src/network.rs`（以及 P8 列出的 18 处测试字面量）
- 修改：`crates/rurge-engine/src/engine.rs`（新增 `pub fn refresh_network_facts(&self, facts: NetworkFacts)`）
- 修改：`crates/rurge/src/cli/{network,run}.rs`

**接口**：
- 产出：
  - `rurge_platform::netenv::{V4, V6}`、`Snapshot::{v4: Option<V4>, v6: Option<V6>, same_network(&self, other: &Snapshot) -> bool}`
  - `rurge_config::network::{Ipv4Facts, Ipv6Facts}`（连同 `rurge-config` 顶层重导出）、`NetworkFacts::{v4: Option<Ipv4Facts>, v6: Option<Ipv6Facts>, dns: Vec<IpAddr>}`
  - `rurge_engine::Engine::refresh_network_facts(&self, facts: NetworkFacts)`
  - `rurge::cli::network::NetworkChange { pub facts: NetworkFacts, pub ipv6_usable: bool, pub silent: bool }`

**步骤**：
- [ ] **步 1（骨架与先红测试）**：按 P3 添加结构体字段（`V4`/`V6`、`Ipv4Facts`/`Ipv6Facts`、`NetworkChange::silent`、`Engine::refresh_network_facts` 骨架先返回桩/空实现）并更新 P8 所列既有字面量使全工作区编译通过；按 P3 ⑤ 写 14 条新用例（覆盖三平台 `FakeHost` 双栈/异网卡/纯 IPv6/仅链路本地/严选 `2000::/3` 优先于 ULA/跳过 APIPA `169.254.x.x`、`Quick` 感知隐私地址轮换、`Snapshot::same_network`、`file_snapshot` 旧 JSON 派生 `v4` 与真实纯 IPv6 `facts_of` 不伪造 `v4`、`follow` 发 `silent: true` 与 `Engine::refresh_network_facts` 不触发 DNS 清缓存）。跑聚焦测试看到红，存 `red-task-1.log`。
- [ ] **步 2（实现到绿）**：在 `netenv/{mod,windows,linux,macos}.rs`、`cli/{network,run}.rs` 与 `engine.rs` 实现 P3 ① ～ ④。跑聚焦测试至全绿存 `green-task-1.log`，其中 `follow` 异步测试循环 20 次全过存 `loop-task-1.log`。
- [ ] **步 3（全量门禁与提交）**：核 `Cargo.toml` / `Cargo.lock` 未动、`unsafe_functions.rs` 23、`sockets.rs` 26；跑全量门禁（期望 97 / 5785 / 0 / 33），提交 `feat(platform): 扩展网络快照 IPv6 与 DNS 并支持隐私地址静默刷新`。

---

## 任务 2：`rurge-script` 纯 Rust 基础（`host`、`utils::ungzip`、`cookies::CookieJar`）

**文件**：
- 修改：`crates/rurge-script/src/lib.rs`
- 新建：`crates/rurge-script/src/host.rs`、`crates/rurge-script/src/utils.rs`、`crates/rurge-script/src/cookies.rs`

**接口**：
- 产出：
  - `rurge_script::host`: `BoxFuture`, `ScriptCaller`, `NetworkView` (`WifiView`, `V4View`, `V6View`), `GeoInfo`, `SelectGroupDetails`, `HttpMethod`, `HttpBody`, `HttpRequest`, `HttpResponse`, `HttpError`, `HttpRunBudget` (`HTTP_MAX_CONCURRENT = 64`, `HTTP_BODY_MAX = 256 * 1024 * 1024`, `HTTP_MAX_REDIRECTS = 10`, `HTTP_DEFAULT_TIMEOUT = 5s`, `HTTP_MAX_TIMEOUT = 300s`), `Notification` (`NOTIFICATION_MAX_BYTES = 4 * 1024 * 1024`), `NotifyError`, `ScriptHost` trait。
  - `rurge_script::utils`: `UNGZIP_MAX = 128 * 1024 * 1024`, `ungzip(&[u8]) -> Option<Vec<u8>>`。
  - `rurge_script::cookies`: `CookieJar` (`new`, `store_from_headers(&self, script: &str, url: &Url, set_cookies: &[&[u8]], now: DateTime<Utc>)`, `header_for(&self, script: &str, url: &Url, now: DateTime<Utc>) -> Option<String>`, `len_for(&self, script: &str) -> usize`), 常量 `COOKIE_MAX_BYTES = 4096`, `COOKIES_PER_DOMAIN = 50`, `COOKIES_PER_SCRIPT = 1000`, `COOKIE_MAX_SCRIPTS = 256`。

**步骤**：
- [ ] **步 1（骨架与先红测试）**：在 `host.rs`、`utils.rs`、`cookies.rs` 写出完整公开类型签名与返回桩的实现，按 P4 ④ 写 20 条单元测试（`HttpRequest`/`HttpResponse`/`Notification`/`CookieJar` 的 `S3CR3T` 手写 `Debug` 隐藏、`HttpRunBudget` 并发许可申请与 drop 归还、`ungzip` 单成员/多成员/空与坏流/恰好上限/超 1 字节/高压缩比 gzip 炸弹、`CookieJar` 主机限定 vs `Domain=`/拒单标签与跨站域/IP 字面量/默认路径与路径匹配/最长路径优先/`Max-Age` 优先于 `Expires`/`Max-Age=0` 删除/三种 HTTP-date/`Secure` 仅 HTTPS/跨脚本隔离/单条与三层上限淘汰）。跑聚焦测试看红存 `red-task-2.log`。
- [ ] **步 2（实现到绿）**：实现 `host.rs`、`utils.rs`、`cookies.rs`。跑聚焦测试至全绿存 `green-task-2.log`。
- [ ] **步 3（全量门禁与提交）**：核 `Cargo.toml` / `Cargo.lock` 未动、`sockets.rs` 26；跑全量门禁（期望 97 / 5805 / 0 / 33），提交 `feat(script): 新增 ScriptHost 接口、ungzip 与内存 Cookie 罐`。

---

## 任务 3：`rurge-script` WebAPI 纯 Rust 核心（P1）

**文件**：
- 修改：`crates/rurge-script/src/lib.rs`
- 新建：`crates/rurge-script/src/webapi/{mod,base64,encoding,url,crypto,fetch}.rs`

**接口**：
- 消费：任务 2 的 `rurge_script::host::{ScriptHost, ScriptCaller, HttpRunBudget, HttpRequest, HttpResponse, HttpMethod, HttpBody, HttpError}`。
- 产出：
  - `rurge_script::webapi::WebApiError`（`InvalidCharacter`, `Range`, `Type`, `QuotaExceeded`, `NotSupported`, `Data`, `Operation`, `RedirectDisallowed`, `Http(HttpError)`）
  - `webapi::base64::{atob, btoa_bytes, btoa_str}`
  - `webapi::encoding::{TextEncoder, TextDecoder, TextDecoderOptions}`
  - `webapi::url::{ParsedUrl, UrlSearchParams}`
  - `webapi::crypto::{RANDOM_MAX_BYTES = 65536, get_random_values, HashAlgorithm, digest, HmacKey, AesGcmKey}`
  - `webapi::fetch::{FetchRedirect, FetchRequest, FetchResponse, fetch}`

**步骤**：
- [ ] **步 1（骨架与先红测试）**：搭建 `webapi/` 全部公开类型签名与桩，按 P5 ⑤ 写 22 条单元测试（`atob`/`btoa` 空白/缺 `=`/非法字符/超 `0xFF`、`TextEncoder`/`TextDecoder` UTF-8 别名/BOM/`fatal`/替换字符/非法标签、`ParsedUrl`/`UrlSearchParams` 相对解析/重复键/UTF-16 `sort`/手写 `Debug` 隐藏 `S3CR3T`、`crypto` 随机数与 65536 上限/SHA-1~512 RFC 标准向量/HMAC 签验与篡改/AES-128 & 256-GCM 加解密与 AAD 与错 tag 与 192 位和非 12 字节 IV 报 `NotSupported`、`fetch` 用替身 `ScriptHost` 测 `ok`/大小写无关 `headers.get`/`text()`/`json()`/`redirect=follow|manual|error` 与默认 `auto_cookie=false`）。跑聚焦测试看红存 `red-task-3.log`。
- [ ] **步 2（实现到绿）**：实现 `webapi/` 五个模块。跑聚焦测试至全绿存 `green-task-3.log`。
- [ ] **步 3（全量门禁与提交）**：核 `Cargo.toml` / `Cargo.lock` 未动、`sockets.rs` 26；跑全量门禁（期望 97 / 5827 / 0 / 33），提交 `feat(script): 实现 WebAPI 纯 Rust 核心（base64、编码、URL、crypto 与 fetch 适配）`。

---

## 任务 4：`Engine::attach_control` 与 `EngineScriptHost`（`$network`、`$utils`、`$surge`、`$notification`）

**文件**：
- 修改：`crates/rurge-engine/src/{lib,shared,engine}.rs`、`crates/rurge/src/cli/run.rs`
- 新建：`crates/rurge-engine/src/script_host/{mod,notify}.rs`

**接口**：
- 消费：任务 0 的 `Script.reach`、任务 1 的 `NetworkFacts`、任务 2 的 `rurge_script::host::*` 与 `rurge_script::logs::Logs`。
- 产出：
  - `rurge_engine::Engine::attach_control(&self, control: Weak<dyn Control>)`
  - `rurge_engine::Engine::script_host(self: &Arc<Self>, logs: Option<Arc<rurge_script::logs::Logs>>) -> Arc<EngineScriptHost>`
  - `rurge_engine::script_host::{EngineScriptHost, NotificationEvent, NotificationHub, NotificationSink}`（`EngineShared.notifications: Arc<NotificationHub>`，提供 `set_sink` / `clear_sink`）
  - `EngineScriptHost` 实现 `ScriptHost`（本任务中 `http_request` 暂返 `Err(HttpError::Other("not implemented"))`，由任务 5 实现）。

**步骤**：
- [ ] **步 1（骨架与先红测试）**：在 `engine.rs`、`shared.rs`、`script_host/{mod,notify}.rs`、`cli/run.rs` 写骨架；按 P6 ⑤ 在 `script_host/mod.rs`、`script_host/notify.rs` 与 `cli/run.rs` 写 18 条用例（`$network` 全字段映射；`$utils` GeoIP/ASN/ASO 含 IPv4 映射 IPv6 与非法串与缺库无告警；`$surge` 全部 9 个方法：只改 `select` 组并持久化、只列 `select` 组与空组省略 `decisions`、`retestGroup` 限自动组、`setOutboundMode` 三取值与无全局策略拒 `"global-proxy"`、`setHTTPCaptureEnabled`/`setRewriteEnabled` 持久化、`setEnhancedModeEnabled` `Anywhere` 调替身 `Control` vs `ManagedCopy`/`Nowhere` 拒并打 WARN 且不触达 `Control`、弱引用无环 `Arc::strong_count`、`setCellularModeEnabled` 恒假、`logbook` 512 KiB 截断与非 plain 名脚本脱敏；`$notification` 写脚本日志 + INFO 不含正文 + DEBUG 含正文 + 单调 `identifier` + `NotificationSink` 载荷 + FR-SCR-10 `is_notification_event` 拒绝且零副作用 + 超 4 MiB 拒绝；`run.rs` 停机 `drop(cmd_rx)` 不挂死与 `reply.is_closed()` 跳过切换）。跑聚焦测试看红存 `red-task-4.log`。
- [ ] **步 2（实现到绿）**：实现 `attach_control`、`run.rs` 接线与停机保护、`NotificationHub`、`EngineScriptHost` 的 `$network`/`$utils`/`$surge`/`$notification`。跑聚焦测试至全绿存 `green-task-4.log`，停机并发测试循环 20 次全过存 `loop-task-4.log`。
- [ ] **步 3（全量门禁与提交）**：核 `Cargo.toml` / `Cargo.lock` 未动、`unsafe_functions.rs` 23、`sockets.rs` 26；跑全量门禁（期望 97 / 5845 / 0 / 33），提交 `feat(engine): 实现 Engine::attach_control 与 ScriptHost（network、utils、surge、notification）`。

---

## 任务 5：`EngineScriptHost` 的 `$httpClient` 完整实现

**文件**：
- 修改：`crates/rurge-engine/src/{shared,engine}.rs`、`crates/rurge-engine/src/script_host/mod.rs`
- 新建：`crates/rurge-engine/src/script_host/{policy,http_client}.rs`

**接口**：
- 消费：任务 2 的 `CookieJar` / `HttpRunBudget` / `HttpRequest` / `HttpResponse` / `HttpError`，任务 4 的 `EngineScriptHost`。
- 产出：
  - `EngineShared.script_cookies: Arc<CookieJar>`、`EngineShared.http_client_roots: Arc<OnceLock<Arc<RootCertStore>>>`
  - `Engine::dial_route_with_timeout(&self, handle: &Arc<SessionHandle>, way: Way, timeout: Duration) -> Result<(BoxedStream, Option<Vec<(String, String)>>), Refused>`（`pub(crate)`）
  - `rurge_engine::script_host::in_script_http() -> bool`（`pub(crate)`，基于 `tokio::task_local! { static IN_SCRIPT_HTTP: bool; }`，供 M3b `RuleScripts`/`DnsScripts` 跳过递归）
  - `EngineScriptHost::http_request` 完整实现（含内部带 `body_limit` 测试入口以便不分配 256 MiB 测正文上限）。

**步骤**：
- [ ] **步 1（骨架与先红测试，分三组 (a)(b)(c)）**：
  - 组 (a) `policy-descriptor` 与路由安全门（8 条）：`DIRECT` / `REJECT` / 假 HTTP 代理 / 假 SOCKS5 代理、禁 `external`、禁 `wireguard`、下载脚本禁四项 Profile 引用、本地脚本经 `PolicyRegistry` 解析 `underlying-proxy`（含订阅导入策略）、`strict` 托管暂停拒全部三种路由、`policy` 已知与未知、规则路由（`MODE=rule`）与 `IN_SCRIPT_HTTP` 在途为真。
  - 组 (b) HTTP/1.1、HTTP/2、TLS、头、重定向与 Cookie（10 条）：全部 7 种方法、显式 `headers` 覆盖默认头与 `HttpBody::Json` 自动补 `Content-Type`、非法头名/值报 `InvalidHeader`、保留 `TE: trailers` 与剥逐跳/帧头、显式 `Host` 在 HTTP/1.1 与 HTTP/2（`:authority`）生效且跨源重定向剥离、HTTPS 自定义 CA 校验通过 / 自签名未设 `insecure` 失败 / 设 `insecure=true` 通过、chunked HTTP/1.1 与 HTTP/2 `trailers` 收集、301/302/303/307/308 重定向（含相对路径、跨源剥 `Authorization` 与 `Cookie`、重定向中读写 Cookie、超 10 跳报错、`auto_redirect=false` 原样返回）、URL 含 `user:pass@` 发 Basic 认证且跨源不带出。
  - 组 (c) 上限、取消、请求记录与凭据防泄漏（6 条）：并发预算（上限 2 时第 3 个立刻报 `TooManyConcurrent`，释放后恢复）、请求与应答正文超限、超时与 drop `BoxFuture` 取消（立即释放预算、中止驱动任务、记录结为 `Failed`）、`RequestRecord`（`ListenerKind::Internal`、`method`、`url` 无 userinfo、`status_code`、`request_body_bytes`、`response_body_bytes`、`remote_addr`、脚本备注与重定向逐跳记录）、`S3CR3T` 凭据用例（描述符/URL/头/正文/Cookie 均不进错误、日志、`Debug` 与 `RequestRecord`）。
  每组先写测试看到红存 `red-task-5-{a,b,c}.log`，再实现到绿存 `green-task-5-{a,b,c}.log`。
- [ ] **步 2（循环验证与全量门禁）**：超时、并发与 drop 取消用例单独循环跑 20 次全过存 `loop-task-5.log`；核 `Cargo.toml` / `Cargo.lock` 未动、`unsafe_functions.rs` 23、`sockets.rs` 26；跑全量门禁（期望 97 / 5869 / 0 / 33），提交 `feat(engine): 实现 ScriptHost 的 $httpClient（安全门、路由、重定向、Cookie 与请求记录）`。

---

## 任务 6：收尾文档

**文件**：
- 修改：`docs/api/phase5.md`、`docs/surge-compatibility-matrix.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md`、`docs/superpowers/plans/2026-12-15-phase5-m4a-global-apis-no-engine-plan.md`

**步骤**：
- [ ] **步 1**：由协调者逐句对照任务 0 ～ 5 落地代码写出全部文档新文与编辑脚本（照 M2a 任务 8 / M3a 任务 5 做法），在模拟树上跑过检查（直引号、控制字符、清单附录重数、过滤词实际用例数）后派给 Pi 照抄并逐字节比对提交。只改文档，不跑门禁。

---

## 计划期决定（P1 ～ P8）

### P1 开工前核对与基线（任务 0）

① 基线核对（在 `fa00aaa` 上量）：`df -h /d`、`Cargo.lock` 的 `[[package]]` 应为 521、`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26、全量门禁应为 97 / 5768 / 0 / 33（一台机器上的一次运行，不是 CI）。

② 源码行号核对（抄进任务 0 报告供后续任务用）：
- `crates/rurge-config/src/script.rs`: `Script` 定义与 `read_script` 构造处（写计划时第 199、939 行）；
- `crates/rurge-platform/src/netenv/{mod,windows,linux,macos,watch}.rs`: `Snapshot`、`Quick`、`file_snapshot`、`pick_primary`、`quick`；
- `crates/rurge-config/src/network.rs` 与全部 19 处 `NetworkFacts {` 字面量（1 处生产 + 18 处测试）；
- `crates/rurge/src/cli/{network,run}.rs`: `facts_of`、`NetworkChange`、`follow`、`tell`、`LoopControl`、`Command::EnhancedMode`、主循环退出处；
- `crates/rurge-engine/src/{engine,shared,outbounds}.rs`: `Engine` 字段、`attach_state`、`route_session`、`dial_route`、`EngineShared`。

### P2 依赖接线与 `Script.reach`（任务 0）

① `Cargo.toml` 变动严格限于设计第 9.3 节的三张表，全部 `.workspace = true`，不改任何已有依赖的特性；`cargo check --workspace --offline` 必须直接通过且 `Cargo.lock` 的 `[[package]]` 保持 521（仅包内依赖列表变化）。

② `Script.reach` 的 3 条用例在 `crates/rurge-config/src/script.rs`（或经 `module::load` / `load_with_remote` 在 `config.rs`）中验证：`Main`、`Include`、本地模块给出 `Reach::Anywhere`；托管配置副本里的远程 URL 脚本给出 `Reach::ManagedCopy`；远程 `#!include` 与已安装模块里的远程 URL 脚本给出 `Reach::Nowhere`。

### P3 `$network` 扩展与静默刷新（任务 1）

① `crates/rurge-platform/src/netenv/mod.rs`：
- `V4 { pub interface: String, pub address: Option<Ipv4Addr>, pub router: Option<Ipv4Addr> }` 与 `V6 { pub interface: String, pub address: Option<Ipv6Addr> }`（`#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]` + `#[serde(default)]`）。
- `pick_primary_v4_addr(addrs: &[IpAddr]) -> Option<Ipv4Addr>`：首个 `!a.is_loopback() && !a.is_unspecified() && !a.is_link_local()`。
- `pick_primary_v6_addr(addrs: &[IpAddr]) -> Option<Ipv6Addr>`：先找首个 `is_global_unicast_v6(a)`（`a.segments()[0] >> 13 == 0b001`，不动 `crate::dns::is_global_v6`）；没有再找首个 `a.is_unique_local()`。
- `Snapshot::same_network(&self, other: &Snapshot) -> bool`：比较 `primary`、`wifi`、`dns`、`addresses`、`v4`、`v6.as_ref().map(|v| (&v.interface, v.address.map(mask_v6_64)))`。
- `file_snapshot(path)`：先解析为 `serde_json::Value` 判断是否含 `"v4"` 键；反序列化为 `Snapshot` 后若不含 `"v4"` 键且 `primary` 含 IPv4 网关，派生 `v4 = Some(V4 { interface, address: pick_primary_v4_addr(&snapshot.addresses), router: first_v4(&primary.routers) })`。

② 三平台 `quick()`（`windows.rs`、`linux.rs`、`macos.rs`）：保留同时读到的 `v4` 与 `v6` 网卡及主地址，`Quick` 多 `pub(crate) v4: Option<V4>` 与 `pub(crate) v6: Option<V6>`（`Snapshot::quick()` 与 `read_on` 同步透传）。

③ `rurge-config/src/network.rs`：`Ipv4Facts`、`Ipv6Facts` 导出到 `rurge_config::{Ipv4Facts, Ipv6Facts}`，`NetworkFacts` 多 `v4`、`v6`、`dns`。

④ `cli/network.rs`、`cli/run.rs` 与 `rurge-engine/src/engine.rs`：
- `facts_of(&Snapshot)` 纯字段映射，不做 `v4` 猜派生；`knows_nothing` 检查四项全 `None`；
- `NetworkChange` 多 `pub silent: bool`；`follow` 当 `snapshot.same_network(&told)` 为假发 `silent: false`，为真且 `snapshot != told` 发 `silent: true`（不打 `"the network is not what it was"` 之外的 INFO，只记 DEBUG `ipv6_privacy_refresh = true`）；
- `Engine::refresh_network_facts(&self, facts: NetworkFacts)` 仅调 `self.shared.network.store(facts)`；`run.rs` 在 `change.silent` 为真时只调它，不调 `network_changed(...)`。

⑤ 14 条新用例涵盖：Windows / Linux / macOS 各 2 条（双栈异网卡 + 仅链路本地/纯 IPv6/地址优先级），地址选择边界 2 条（APIPA 排除、`64:ff9b::1` 不抢占 ULA），`same_network` 与 `Quick` 隐私轮换 2 条，`file_snapshot` 旧 JSON 派生与 `facts_of` 纯 IPv6 不伪造 2 条，`follow` 静默刷新与 `Engine::refresh_network_facts` 2 条。

### P4 `rurge-script` 纯 Rust 基础（任务 2）

① `host.rs`：严格按设计第 3.6、6.2、7.1、7.2、9.1 节定义类型与 trait。`HttpError` 至少包含 `InvalidUrl`、`InvalidHeader`、`InvalidTimeout`、`RequestBodyTooLarge`、`ResponseBodyTooLarge`、`TooManyConcurrent`、`TooManyRedirects`、`Policy(String)`、`Suspended`、`Timeout`、`Cancelled`、`Network(String)`、`Other(String)`；`NotifyError` 包含 `ForbiddenInNotificationEvent`、`TooLarge`。`HttpRequest`、`HttpResponse`、`Notification`、`CookieJar` 全部手写 `Debug`（URL 仅用 `rurge_config::remote::origin`）。

② `utils.rs`：`MultiGzDecoder` + `.take((limit as u64) + 1)`；保留 `pub(crate) fn ungzip_limited`。

③ `cookies.rs`：内部 `Mutex<HashMap<String, ScriptCookies>>`（配脚本桶 LRU/插入序淘汰），单条上限 `4096`（`name.len() + value.len()`），单域 `50`，单脚本 `1000`，全进程 `256` 桶；`Expires` 用 `chrono` 解析 RFC 2822 / IMF-fixdate、RFC 850 与 asctime，解析失败视为会话 Cookie；`Domain` 拒单标签与 IP 字面量。

④ 20 条新用例分布：`host.rs` 5 条（手写 `Debug` 藏 `S3CR3T` × 3、`HttpRunBudget` 并发与释放、超时边界），`utils.rs` 5 条（单/多成员、坏输入、恰好上限、超 1 字节、高压缩比炸弹），`cookies.rs` 10 条（host-only、domain 匹配与拒单标签/跨站/IP、默认路径与路径排序、`Max-Age` 与 `Expires` 删除、`Secure`、跨脚本隔离、4096B 与容量淘汰）。

### P5 WebAPI 纯 Rust 核心（任务 3）

① 全部实现在 `crates/rurge-script/src/webapi/`，仅使用 `base64`、`url`、`ring`、`serde_json`。

② `base64.rs`：WHATWG forgiving-base64（剥 `\t\n\x0c\r `，处理 0/1/2 个 `=`，余长 1 报错）；`btoa_str` 逐字符检查 `<= '\u{FF}'`。

③ `encoding.rs`：只收 6 个 UTF-8 标签别名（不区分大小写、去首尾空白），`!ignore_bom` 剥 `0xEF 0xBB 0xBF`，`fatal` 报错否则 `from_utf8_lossy`。

④ `url.rs`：`ParsedUrl` 手写 `Debug` 仅显 `origin`；`UrlSearchParams::sort` 按 UTF-16 code unit 序（`key.encode_utf16()`）稳定排序。

⑤ `crypto.rs` & `fetch.rs`：按设计第 8.4、8.5 节实现；22 条新用例覆盖各模块全部正常与错误路径。

### P6 `Engine::attach_control` 与 `EngineScriptHost` 前四块（任务 4）

① `Engine` 加 `control: OnceLock<Weak<dyn Control>>` 与 `pub fn attach_control(&self, control: Weak<dyn Control>)`；`run.rs` 建好 `control` 立刻调用；`run.rs` 退出主循环立刻 `drop(cmd_rx)`，`Command::EnhancedMode` 分支先查 `if reply.is_closed() { continue; }`。

② `NotificationHub` 放 `EngineShared.notifications`：`AtomicU64` 从 1 递增生成 `rurge-script-{n}`，`ArcSwapOption<Arc<dyn NotificationSink>>` 持钩子。

③ `safe_name(name: &str) -> &str`：当 `!name.is_empty() && rurge_config::policy::is_name(name)` 时返 `name`，否则返 `"<script>"`。

④ `selectGroupDetails` 与 `setSelectGroupPolicy` 严格只看 `GroupKind::Select`；`retestGroup` 只看 `UrlTest | Fallback | LoadBalance | Smart`；`setOutboundMode` 只认精确小写 `"direct"` / `"global-proxy"` / `"rule"` 且无全局策略时 `"global-proxy"` 返 `false`。

⑤ 18 条新用例覆盖设计第 12 节 `$surge`、`$utils`、`$network`、`$notification` 与 `run.rs` 停机保护。

### P7 `$httpClient` 完整实现（任务 5）

① `EngineShared` 加 `script_cookies: Arc<CookieJar>` 与 `http_client_roots: Arc<OnceLock<Arc<RootCertStore>>>`。

② `policy.rs`：
- `parse_policy("policy-descriptor", descriptor, &synthetic_span)`；
- 立即拒绝 `PolicyKind::External`（M1）与 `PolicyKind::WireGuard`（M2）；
- `caller.reach != Reach::Anywhere` 时若 `params` 含 `client-cert`、`private-key`、`section-name`、`underlying-proxy` 任一键立即拒绝（M3）；
- `caller.reach == Reach::Anywhere` 时 `SpecEnv::lookup` 查 `PolicyRef::Builtin`、`registry.group(n)`、`registry.line(n)`，有 `underlying-proxy` 用 `ChainConnector::new(rt.shared.cell.clone(), name)`；
- `spec.name` 永远为 `"policy-descriptor"`；所有解析/构建失败一律映射为不引用描述符原文的固定英文消息（M4）。

③ `http_client.rs`：
- 全程包在 `IN_SCRIPT_HTTP.scope(true, ...)` 中；
- 预算许可 `budget.try_acquire()` 放进 future 栈帧，drop 即释放；
- 每跳独立 `SessionHandle`（`ListenerKind::Internal`，带 `Drop` 守卫保证 `finish`）与 `handle.trail().follow(...)`；
- 共享 `is_suspended()` 检查（返 `HttpError::Suspended`）与 `use-local-host-item-for-proxy` 辅助；
- 拨号调 `dial_route_with_timeout(&handle, way, remaining)`，套 `Counting::new(stream, handle.clone())`；
- HTTPS 用 `origin_client_config(roots, req.insecure, &[b"h2", b"http/1.1"])`；连接驱动放 `AbortOnDropHandle` 持在 future 内；
- 显式 `Host` 在 HTTP/2 映射到 `:authority`、跨源重定向连同 `Authorization`/`Proxy-Authorization`/`Cookie` 剥离；`TE: trailers` 保留；
- 按帧读应答体并收集 `trailers`，提供 `pub(crate)` 测试入口覆盖 `body_limit` 以免测上限分配 256 MiB。

④ 24 条新用例按任务 5 的 (a) 8 条、(b) 10 条、(c) 6 条分组先红后绿。

#### 原文（任务 4、5）

| 号 | 位置 | 文字 |
| -- | ---- | ---- |
| M1 | `policy-descriptor` 含 `external` | `external policies are not allowed in policy-descriptor` |
| M2 | `policy-descriptor` 含 `wireguard` | `wireguard policies are not allowed in policy-descriptor` |
| M3 | 下载脚本的 `policy-descriptor` 引用 Profile | `downloaded scripts may not reference profile policies or keystore items in policy-descriptor` |
| M4 | `policy-descriptor` 其余解析/构建失败 | `invalid policy-descriptor` |
| M5 | `policy` 不存在 | `unknown policy` |
| M6 | FR-SCR-10 禁止在通知事件里发通知 | `calling $notification.post inside a notification event script is not allowed` |
| L1 | 下载脚本调 `setEnhancedModeEnabled`（WARN） | `script is not allowed to toggle enhanced mode`（结构化字段 `script = %safe_name(&caller.name)`） |
| L2 | `$surge.logbook`（INFO） | `script logbook`（结构化字段 `script = %safe_name(&caller.name), message = %truncated`） |
| L3 | `$notification.post`（INFO） | `script posted a notification`（结构化字段 `script = %safe_name(&caller.name), identifier = %id`） |
| N1 | 请求记录备注（合法脚本名） | `script: <name>`（非 plain 名写 `script`） |
| N2 | 重定向第 2 跳起备注 | `redirect` |

### P8 现有用例与字面量的改法

除本表点名的之外，现有的用例、语料库与模块例子的快照不该变；变了就停下来、记进修正记录。

| 任务 | 地方 | 为什么变 | 改法 |
| ---- | ---- | -------- | ---- |
| 0 | `crates/rurge-config/src/script.rs:939` | `Script` 多 `pub reach: Reach` | 填入 `reach: entry.origin.reach()`（全仓库仅此一处字面量） |
| 1 | 18 处测试里的 `NetworkFacts {` 字面量（11 个文件：`rurge-config/src/{config,network,policy}.rs`、`rurge-engine/src/stack.rs`、`rurge-engine/tests/{network,outbounds,pipeline,rewrite,subscriptions}.rs`、`rurge-policy/src/registry.rs`、`rurge-rules/src/{engine,matcher}.rs`） | `NetworkFacts` 多 `v4`、`v6`、`dns` | 补 `..NetworkFacts::default()`，原断言不动 |
| 1 | `crates/rurge-platform/src/netenv/{mod,watch}.rs` 与 `crates/rurge/src/cli/network.rs` 里共 7 处测试字面量（6 处 `Snapshot {` 与 1 处 `Quick {`） | `Snapshot` 与 `Quick` 多 `v4`、`v6` | 补 `v4`/`v6` 或 `..Snapshot::default()`，原断言不动 |
| 1 | `crates/rurge/src/cli/network.rs:354,398` 与 `crates/rurge/src/cli/run.rs:994` 的 `NetworkChange` 构造与解构 | `NetworkChange` 多 `pub silent: bool` | 补 `silent: false` 与解构字段，原断言不动 |

任务 2 ～ 5 没有破坏现有用例的改动。

## 各任务之后的数

基线照任务 0 量出来的；下面按写计划时 `63d6411` 上的 97 / 5768 / 0 / 33 算，量出来不同就各行同样平移。结果行数都是 97（不加测试二进制），失败 0，忽略 33。

| 任务 | 新加的用例 | 通过 |
| ---- | ---------- | ---- |
| 0 | 3 | 5771 |
| 1 | 14 | 5785 |
| 2 | 20 | 5805 |
| 3 | 22 | 5827 |
| 4 | 18 | 5845 |
| 5 | 24 | 5869 |
| 6 | 0 | 5869 |

---

## 执行期修正记录

| 行 | 任务 | 内容 | 提交 |
| --- | --- | --- | --- |
| 1 | 0 | 开工前核对：`git status --short` 为空，分支 `phase5-m4`，`HEAD` `0921275`，`git log --oneline 63d6411..HEAD` 恰为 `0921275` 与 `fa00aaa` 两个提交，`git diff --stat 63d6411 HEAD -- crates tests Cargo.toml Cargo.lock .github` 为空，D 盘剩 24.01 GiB | 本提交 |
| 2 | 0 | 基线数：`Cargo.lock` 的 `[[package]]` 521、`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行、带本机账户名的文件 26（只以 `git grep -l $env:USERNAME` 计数，账户名与带它的命令未写进任何文件） | 本提交 |
| 3 | 0 | 基线门禁在动代码之前跑：`gate-task-0-fmt.log` 退出 0、`gate-task-0-clippy.log` 退出 0；`gate-task-0.log` 第一次是 96 个结果行 / 5730 通过 / 8 失败 / 33 忽略，其中 `--test sniff` 以 `STATUS_HEAP_CORRUPTION` 退出（本机已知的注入 DLL 问题）；8 条失败与 `sniff` 单独重跑全绿，全量重跑 `gate-task-0-rerun.log` 为 97 / 5768 / 0 / 33，与基线预期一致 | 本提交 |
| 4 | 0 | P1 ② 核对 `crates/rurge-config/src/script.rs`：`Script` 第 199 行、`read_script` 第 579 行、`Script` 字面量第 939 行（与计划的 939 一致）、`entry.origin.reach()` 第 900 行；`Reach` 在 `crates/rurge-config/src/reach.rs:12`，`Origin::reach` 在 `crates/rurge-config/src/text/mod.rs:46` | 本提交 |
| 5 | 0 | P1 ② 核对 `crates/rurge-platform/src/netenv/`：`Snapshot` 在 `mod.rs:79`、`Quick` 在 `mod.rs:114`、`Snapshot::quick` 在 `mod.rs:96`、`quick_on` 在 `mod.rs:185`、`file_snapshot` 在 `mod.rs:213`、`read` 与 `read_quick` 在 `mod.rs:169,178`；三平台 `quick` 在 `linux.rs:35`、`macos.rs:71`、`windows.rs:91`，`pick_primary` 在 `windows.rs:55`；测试字面量 `Snapshot {` 3 处（`mod.rs:301,333,510`）、`Quick {` 1 处（`watch.rs:378`），加上 `cli/network.rs` 的 3 处 `Snapshot {` 共 6 处 `Snapshot` 与 1 处 `Quick`，与 P8 一致 | 本提交 |
| 6 | 0 | P1 ② 核对 `NetworkFacts {` 共 19 处：生产 1 处 `crates/rurge/src/cli/network.rs:47`；测试 18 处为 `rurge-config/src/config.rs:6793`、`network.rs:85`、`policy.rs:1062`、`rurge-engine/src/stack.rs:597,612`、`rurge-engine/tests/network.rs:16,32`、`outbounds.rs:592`、`pipeline.rs:573`、`rewrite.rs:36`、`subscriptions.rs:170`、`rurge-policy/src/registry.rs:3186,3202,3226,3258,3301`、`rurge-rules/src/engine.rs:1510`、`matcher.rs:799`，与 P8 的 11 个文件一致；`NetworkFacts` 定义在 `crates/rurge-config/src/network.rs:49` | 本提交 |
| 7 | 0 | P1 ② 核对 `crates/rurge/src/cli/`：`facts_of` 在 `network.rs:46`、`NetworkChange` 在 `network.rs:68`、`follow` 在 `network.rs:262`、`tell` 在 `network.rs:340`；`LoopControl` 在 `run.rs:374`，`control` 在 `run.rs:1982` 建好，`Command::EnhancedMode` 分支在 `run.rs:2217`，主循环退出处 `drop(following_the_network)` 在 `run.rs:2258`，其后的 `enhanced.disable()` 在 `run.rs:2266` | 本提交 |
| 8 | 0 | P1 ② 核对 `crates/rurge-engine/src/`：`Engine` 在 `engine.rs:178`、`attach_state` 在 `engine.rs:736`、`route_session` 在 `engine.rs:1806`、`dial_route` 在 `engine.rs:1906`、`EngineShared` 在 `shared.rs:173`、`EngineFactory` 在 `outbounds.rs:36`；`EngineShared.network` 是 `Arc<NetworkCell>`（`shared.rs:201`） | 本提交 |
| 9 | 0 | 任务 2 ～ 5 要建的东西在开工时都不存在：`crates/rurge-script/src/{host,utils,cookies}.rs`、`crates/rurge-script/src/webapi/`、`crates/rurge-engine/src/script_host/` 都没有（`Test-Path` 均为 false）；`rurge-script/src` 现有 `files.rs`、`lib.rs`、`log_capture.rs`、`logs.rs`、`runner.rs`、`schedule.rs`、`store.rs` | 本提交 |
| 10 | 0 | P2 ① 依赖接线：根 `Cargo.toml` 加 `rurge-script = { path = "crates/rurge-script" }`；`rurge-script` 的 `[dependencies]` 加 `flate2`、`base64`、`url`、`ring`、`serde_json`；`rurge-engine` 的 `[dependencies]` 加 `rurge-script`、`hyper`、`hyper-util`、`http-body-util`、`http`、`bytes`、`tokio-rustls`，全部 `workspace = true`，未改任何已有依赖的 `features`。`cargo check --workspace --offline` 退出 0（`check-task-0-offline.log`），`Cargo.lock` 仍是 521 个 `[[package]]`，`git diff Cargo.lock` 只改了 `rurge-engine` 与 `rurge-script` 两项的 `dependencies` 列表 | 本提交 |
| 11 | 0 | P2 ② `Script.reach`：`Script` 多 `pub reach: Reach`，`read_script` 填 `entry.origin.reach()`；3 条用例放在 `crates/rurge-config/src/config.rs` 的测试模块（紧接 `from_profile_reads_no_script` 之后，因为 `load_with_remote`、`load_copy`、`managed_line` 等夹具都在那里）。占位值 `Reach::Nowhere` 下先红：`red-task-0-rerun.log` 中第 1、2 条红、第 3 条绿（占位值就是 `Nowhere`）；改成 `entry.origin.reach()` 后 `green-task-0.log` 3 条全绿。`--test corpus` 与 `--test modules` 的快照零变动 | 本提交 |
| 12 | 0 | 代码后的门禁：`cargo fmt --all --check` 第一次在 `config.rs:6309`、`6332` 各报一处，`cargo fmt --all` 后重跑为 0；随后 `gate-task-0b.log` 的一次全量 `cargo test` 因 D 盘 `target/debug` 涨到 8.76 GiB 被协调者停掉，清理 `target/debug` 并重新预编后，按 `gate-task-0b-final-{fmt,clippy,}.log` 重跑，三步退出码均为 0，结果为 97 / 5771 / 0 / 33（基线 + 3） | 本提交 |
| 13 | 0 | 协调者评审任务 0（`91a5344`、`24f4cad`）：通过。逐行核过三个 `Cargo.toml`、`Cargo.lock`（521 个 `[[package]]`，仅增两条 crate 内部依赖边、零特性改动）、`script.rs` 与 `config.rs` 三条 `Script.reach` 用例；重数 `gate-task-0-rerun.log` 97 / 5768 / 0 / 33 与 `gate-task-0b-final.log` 97 / 5771 / 0 / 33（均无 `STATUS_`、均退出 0），`red-task-0-rerun.log` 先红于 `green-task-0.log`，`final` 门禁晚于末次改动；`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26、`curly.py` 0、`ctrl.py` 0、提交无署名行。附记：`gate-task-0b-fmt.log` 首跑失败曾被重跑覆盖，Pi 已在报告与第 12 行照实说明，`final` 三份日志完整无覆盖 | 本提交 |
| 14 | 1 | P8 之外改了一处既有用例：`a_change_of_the_dns_servers_or_the_addresses_alone_is_told` 的期望从 `told_of("start")` 改为 `told_of_snapshot` 的新快照，因为 `NetworkFacts` 多了 `dns`，只改 DNS 的网络变化现在确实带着新服务器；`facts_of` 的注释同步（执行者的裁定） | 本提交 |
| 15 | 1 | `Command::NetworkChanged` 改成 `Box<network::NetworkChange>`：多了 `dns`、`v4`、`v6` 之后 clippy 的 `large_enum_variant` 报了它；`network::spawn` 处传 `|change| Command::NetworkChanged(Box::new(change))`，主循环解引用（执行者的裁定） | 本提交 |
| 16 | 1 | `netenv/windows.rs` 的 `pick_primary` 现在只有测试用（生产走 `pick_primary_v4` / `pick_primary_v6`），标 `#[cfg(test)]`，否则 dead_code 警告让 clippy 变红（执行者的裁定） | 本提交 |
| 17 | 1 | 红阶段：`same_network` 与 `Snapshot::quick` 的 `v6` 按计划的桩（`false` / `None`）写；`red-task-1.log` 里这两条已经绿，因为搭结构体时先写了实现，随后改回桩重跑出 `red-task-1-rerun.log`（红）再实现，两处如实记在报告里 | 本提交 |
| 18 | 1 | 聚焦测试的分组：`cli::network` 的用例在二进制目标里，`cargo test --workspace --lib` 跑不到，这两条用 `--workspace --bins`；其余 11 条用 `--lib`，引擎的一条用 `--workspace --test network`（执行者的裁定） | 本提交 |
| 19 | 1 | 用例：14 条新用例即计划 P3 ⑤ 的 14 条，名字见报告；新增 `pick_primary_v4_addr` 与 `pick_primary_v6_addr` 的跳 APIPA 与严选 `2000::/3` 各一条，三平台各两条（双栈异网卡与纯 IPv6 / 仅链路本地），`same_network`、`Quick` 隐私轮换、旧 JSON 派生 `v4`、`facts_of` 不伪造 `v4`、`follow` 的静默与非静默各一条；`follow` 的异步用例单独循环 20 次全过（`loop-task-1.log`） | 本提交 |
| 20 | 1 | 门禁：`cargo fmt --all --check` 首跑 `gate-task-1-fmt.log` 退出 1（`format!` 的多行与 import 排布），`cargo fmt --all` 后 `gate-task-1-fmt-rerun.log` 与 `gate-task-1-final-fmt.log` 为 0；`cargo clippy --all-targets -- -D warnings` 首跑 `gate-task-1-clippy.log` 退出 1（`large_enum_variant`，见第 15 行），改后 `gate-task-1-clippy-rerun.log` 与 `gate-task-1-final-clippy.log` 为 0；全量 `gate-task-1.log` 退出 0，97 / 5785 / 0 / 33，无 `STATUS_`；`Cargo.toml` 与 `Cargo.lock` 零改动、`Cargo.lock` 521、`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26 | 本提交 |
| 21 | 1 | 协调者评审任务 1（`dfeb720`）：通过。逐行核过 `netenv/{mod,windows,linux,macos}.rs`、`rurge-config/src/{network,lib}.rs`、`engine.rs`、`cli/{network,run}.rs` 与 `tests/network.rs`：三平台各自取 IPv4 / IPv6 默认路由与地址、`pick_primary_v4_addr` 跳 APIPA、`pick_primary_v6_addr` 严格 `2000::/3` 优先于 ULA、`Snapshot::quick` 保留完整 128 位 `v6`、`same_network` 掩 `/64`、`file_snapshot` 仅在省略 `"v4"` 键且含 IPv4 网关时派生、`facts_of` 纯映射不伪造 `v4`、`run.rs` 静默刷新跳过 `network_changed`；认可第 14 ～ 16 行三项执行者裁定。重数 `gate-task-1.log` 97 / 5785 / 0 / 33（退出 0、无 `STATUS_`）、`loop-task-1.log` 20 / 20、`final-fmt` / `final-clippy` 均为 0；`Cargo.toml` / `Cargo.lock` 零改动、`Cargo.lock` 521、带账户名文件 26、`curly.py` 0、`ctrl.py` 0 | 本提交 |
| 22 | 2 | 新建 `crates/rurge-script/src/{host,utils,cookies}.rs`，`lib.rs` 加三行 `pub mod` 并改写模块注释：`host.rs` 是设计 9.1 的 13 个方法与 3.6、4.1、6.2、7.1 的类型，`HttpRequest`、`HttpResponse`、`Notification`、`HttpBody` 手写 `Debug`（URL 只走 `rurge_config::remote::origin`，`policy_descriptor` 只写 `"<redacted>"`），`HttpRunBudget` 包 `Arc<tokio::sync::Semaphore>`；`utils.rs` 是 `MultiGzDecoder` 加 `take(limit + 1)` 的 `ungzip_limited`；`cookies.rs` 是 RFC 6265 子集的内存罐。20 条新用例（5 / 5 / 10）在 `red-task-2.log` 全红、`green-task-2.log` 全绿（全量在 `gate-task-2.log`） | 本提交 |
| 23 | 2 | 执行者的裁定（cookies）：`with_limits(cookie_max_bytes, per_domain, per_script, max_scripts)` 的四参形式给单测用，标 `#[allow(dead_code)]`；`len_for` 的签名没有 `now`（派工如此），它在内部按 `Utc::now()` 懒清理过期条目；`Domain=` 的值为空时按派工的「为空则丢弃」拒绝整行（RFC 6265 5.2.3 只说忽略该属性，照 RFC 会存成 host-only），单标签域、跨站域、IP 主机上不等的 `Domain=` 与超过 4096 字节的条目同样拒绝整行 | 本提交 |
| 24 | 2 | 红阶段的桩与门禁：`ungzip_limited` 的桩返回 `Some(Vec::new())`，五条 utils 用例因此都红（返回 `None` 的桩会让第 8、10 条一写就绿）；`Notification` 的 `Debug` 三个长度印成 `Option<usize>`（`title_len: Some(6)`），用例照此断言；`HttpError` 的 `Display` 文字设计没有规定，由执行者写成固定英文。`cargo fmt --all --check` 首跑即为 0（`gate-task-2-fmt.log`），末次改动（`lib.rs` 的模块注释）后重跑 `gate-task-2-final-fmt.log` 也为 0；`cargo clippy --all-targets -- -D warnings` 首跑退出 1（`too_many_arguments`：构造 `Spec` 的辅助函数八个参数，`cookies.rs:424`），改成在 `read_set_cookie` 里直接写结构体，那一份失败日志被成功的重跑按原文件名覆盖（`gate-task-2-clippy.log` 现在记的是 exit=0），末次改动后再跑一份 `gate-task-2-final-clippy.log` 为 0；全量 `gate-task-2.log` 在末次代码改动之后跑，退出 0，97 / 5805 / 0 / 33，无 `STATUS_`；`Cargo.toml` 与 `Cargo.lock` 零改动、`Cargo.lock` 521、`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26 | 本提交 |
| 25 | 2 | 协调者评审任务 2（`cd3bed6`、修正第 1 轮 `8871589`）：通过。逐行核过 `host.rs`、`utils.rs`、`cookies.rs` 与 `lib.rs`：`host.rs` 13 个方法与手写 `Debug` / `HttpRunBudget` / M6 原文齐备、`utils.rs` 128 MiB 流式 `MultiGzDecoder` 防炸弹到位；首轮评审在 `cookies.rs` 查出 3 处边界缺陷（末尾带 `/` 的 `Path=` 匹配失败、覆盖既有 Cookie 未更新 `host_only`、超大 `Max-Age` 溢出未饱和），修正第 1 轮 `8871589` 先红（`red-task-2-fix-1.log`）后绿（`green-task-2-fix-1.log`）全部修齐；认可第 23 行三项执行者裁定。重数 `gate-task-2-fix-1-fmt.log` / `clippy.log` 退出 0，`gate-task-2-fix-1.log` 因 `rurge-config` 既有用例 `the_debug_of_map_local_shows_no_data_or_value` 临时目录名偶含 `"q1"` 失败 1 条，重跑 `gate-task-2-fix-1-rerun.log` 为 97 / 5805 / 0 / 33（退出 0、无 `STATUS_`）；`Cargo.toml` / `Cargo.lock` 零改动（521）、带账户名文件 26、`curly.py` 0、`ctrl.py` 0 | 本提交 |
| 26 | 3 | 新建 `crates/rurge-script/src/webapi/{mod,base64,encoding,url,crypto,fetch}.rs` 六件，`lib.rs` 加 `pub mod webapi;` 并改模块注释：`WebApiError` 九个变体、`Display` / `Error` / `From<HttpError>`；`base64` 的 `atob` 用 `GeneralPurposeConfig`（`Indifferent` 填充与 `allow_trailing_bits`）照 WHATWG forgiving-base64 读（执行者的裁定，替代提示里的 `STANDARD_NO_PAD`）；`ParsedUrl::host` 取 `url::Position::BeforeHost..url::Position::AfterPort`，IPv6 带方括号、默认端口自然省略（执行者的裁定）；`fetch` 的 `json()` 把非 JSON 正文报成 `WebApiError::Type("invalid JSON body")`，本子集没有 `SyntaxError`（执行者的裁定）；红阶段的桩是六个文件里的空值或 `Err`，22 条新用例在 `red-task-3.log` 全红、在 `green-task-3-rerun.log` 与 `green-task-3-rerun2.log` 22 / 22 | 本提交 |
| 27 | 3 | 两头是执行者自己把用例写错、改的是用例不是实现：`atob("Zg=")` 在 WHATWG 里非法（`=` 只在一格四位的末尾），改成 `atob("Zg==")`；`btoa_str("abcÿ")` 的期望 `YWJjw78=` 是 `ÿ` 的 UTF-8 两字节，latin1 下应是单字节 `0xFF`，改成 `YWJj/w==`。`green-task-3.log` 记的是改之前那一次（20 / 22） | 本提交 |
| 28 | 3 | 门禁：`cargo fmt --all --check` 首跑 `gate-task-3-fmt.log` 退出 1（四处排版），`cargo fmt --all` 后 `gate-task-3-fmt-rerun.log` 与改完用例后的 `gate-task-3-fmt-rerun2.log` 均为 0；`cargo clippy --all-targets -- -D warnings` 首跑 `gate-task-3-clippy.log` 退出 101（用例里的 `unused_mut` 与 `default_constructed_unit_structs`），改后 `gate-task-3-clippy-rerun.log` 为 0；全量 `gate-task-3.log` 在末次改动之后跑，退出 0，97 / 5827 / 0 / 33，无 `STATUS_`；`Cargo.toml` 与 `Cargo.lock` 零改动、`Cargo.lock` 521、`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26 | 本提交 |
| 29 | 3 | 协调者评审任务 3（`82dbe23`）：通过。逐行核过 `webapi/{mod,base64,encoding,url,crypto,fetch}.rs` 与 `lib.rs`：`atob` 符合 WHATWG forgiving-base64、`TextDecoder` 严收 6 个 UTF-8 别名并按选项剥 BOM、`UrlSearchParams::sort` 按 UTF-16 码元序稳定排序、`ParsedUrl` / `HmacKey` / `AesGcmKey` / `FetchRequest` / `FetchResponse` 全部手写 `Debug` 隐藏 `S3CR3T`、`crypto` 按设计覆盖 `ring` 的 4 种摘要 / HMAC / AES-128 & 256-GCM 并对 192 位与非 12 字节 IV 报 `NotSupported`、`fetch` 缺省 `auto_cookie = false` 与三种 `redirect` 语义齐备；认可第 26 行三项执行者裁定。重数 `red-task-3.log`（0 / 22 红）→ `green-task-3-rerun2.log`（22 / 22 绿）→ `gate-task-3.log` 97 / 5827 / 0 / 33（退出 0、无 `STATUS_`、所有首跑失败日志均未覆盖）；`Cargo.toml` / `Cargo.lock` 零改动（521）、带账户名文件 26、`curly.py` 0、`ctrl.py` 0 | 本提交 |
| 30 | 4 | 新建 `crates/rurge-engine/src/script_host/{mod,notify}.rs` 并在 `lib.rs` 加 `pub mod script_host;`：`EngineScriptHost`（`Arc<Engine>` 与可选 `Arc<Logs>`）实现 `ScriptHost` 的 `$network`、`$utils`（`geoip` 只认地址、走 `to_canonical` 与 `GeoDb::describe`）、`$surge`（`selectGroupDetails` 与 `setSelectGroupPolicy` 限 `GroupKind::Select`、`retestGroup` 限四个自动组、`setOutboundMode` 只认精确小写三串、`setEnhancedModeEnabled` 先看 `Reach::Anywhere` 再升级 `Control`、`setCellularModeEnabled` 恒 `false`、`logbook` 按 `RECORD_MAX` 截断）、`$notification`（`post_notification` 交 `EngineShared.notifications`）；`http_request` 仍返 `Err(HttpError::Other("not implemented"))`，留任务 5。`Engine` 加 `control: OnceLock<Weak<dyn Control>>` 与 `attach_control`、`control()`、`script_host()`，`EngineShared` 加 `notifications: Arc<NotificationHub>`；`run.rs` 在 `control` 建好后 `attach_control(Arc::downgrade(&control))`，主循环退出处 `drop(cmd_rx)`，`Command::EnhancedMode` 抽成 `switch_enhanced_for` 并先查 `reply.is_closed()` | 本提交 |
| 31 | 4 | 执行者的裁定：`EngineScriptHost::engine()` 本任务没有调用方，标 `#[allow(dead_code)]` 并在文档注释里写明是 M4a 任务 5 的 `$httpClient` 读它；不标则 `cargo clippy --all-targets -- -D warnings` 因 `dead_code` 变红 | 本提交 |
| 32 | 4 | 执行者的裁定：`logbook` 的 `tracing::info!(script = %safe_name(&caller.name), message = %truncated, "script logbook")` 在 tracing 的 fmt 层里 `message` 是保留字段，实际印成 `INFO script logbook script=<名字> <正文>`（正文以裸值印出）；源码逐字照原文表 L2，用例照实际印出的形状断言 | 本提交 |
| 33 | 4 | 红与绿：`red-task-4.log` 为 1 绿 15 红——`set_cellular_mode_enabled_always_returns_false` 在桩下即绿（它钉的是恒 `false`，没有可实现的形状，照实记）；`red-task-4-bins.log` 中 `enhanced_mode_command_skips_switch_when_caller_dropped_reply` 红、`loop_control_enhanced_mode_does_not_hang_when_shutdown_drops_cmd_rx` 一写即绿（它钉的是既有 `LoopControl` 在接收端关掉之后立刻返 `Err` 的行为，本任务没有要改的实现，主循环的 `drop(cmd_rx)` 与它是对称的一步）；`green-task-4.log` 16 / 16、`green-task-4-bins.log` 2 / 2、`loop-task-4.log` 20 / 20 | 本提交 |
| 34 | 4 | 门禁：`gate-task-4-fmt.log` 首跑退出 1（用例里三处排版），`cargo fmt --all` 后 `gate-task-4-fmt-rerun.log` 与末次改动后的 `gate-task-4-final-fmt.log` 均为 0；`gate-task-4-clippy.log` 首跑退出 101（第 31 行的 `dead_code`），加上属性后 `gate-task-4-clippy-rerun.log` 与 `gate-task-4-final-clippy.log` 均为 0；全量 `gate-task-4.log` 在末次代码改动之后跑，退出 0，97 / 5845 / 0 / 33，无 `STATUS_`；`Cargo.toml` 与 `Cargo.lock` 零改动、`Cargo.lock` 521、`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26 | 本提交 |
| 35 | 4 | 协调者评审任务 4（`a8a53c6`、修正第 1 轮 `d5cae65`）：通过。逐行核过 `engine.rs`、`shared.rs`、`lib.rs`、`script_host/{mod,notify}.rs` 与 `cli/run.rs`：`attach_control` 弱引用无环、`run.rs` 停机立刻 `drop(cmd_rx)` 与 `switch_enhanced_for` 先查 `reply.is_closed()`、`$network` / `$utils` / `$surge` 9 个方法 / `$notification`（FR-SCR-10 零副作用、4 MiB 上限、单调 ID、分层日志、sink 分派）均按设计落实，原文 M6 / L1 / L2 / L3 逐字核对通过；认可第 31 ～ 33 行执行者说明。首轮评审发现 `NotificationEvent::Debug` 直接打印原始 `source_script` 隐患，修正第 1 轮 `d5cae65` 经 `safe_name` 脱敏并先红（`red-task-4-fix-1.log`）后绿（`green-task-4-fix-1-rerun.log`）。重数 `loop-task-4.log` 20 / 20、`gate-task-4-fix-1-fmt.log` 与 `clippy.log` 均为 0、`gate-task-4-fix-1.log` 因 `outbounds_snell` 偶发 `STATUS_HEAP_CORRUPTION` 重跑 `gate-task-4-fix-1-rerun.log` 为 97 / 5845 / 0 / 33（退出 0、无 `STATUS_`）；`Cargo.toml` / `Cargo.lock` 零改动（521）、带账户名文件 26、`curly.py` 0、`ctrl.py` 0 | 本提交 |
| 36 | 5 | 新建 `crates/rurge-engine/src/script_host/{policy,http_client}.rs`（另加仅测试用的 `{testing,refusals}.rs`）：`policy.rs` 是 `policy-descriptor` 的三道门（`PolicyKind::External` M1、`PolicyKind::WireGuard` M2、非 `Reach::Anywhere` 的 `client-cert` / `private-key` / `section-name` / `underlying-proxy` M3）与一次性 `OutboundRef` 的构造（`Reject` 不构建、`underlying-proxy` 走 `ChainConnector`、其余失败一律 M4、`spec.name` 恒为 `policy-descriptor`）；`http_client.rs` 是 `execute` 与逐跳的 `run`：`IN_SCRIPT_HTTP` 包住整次请求、`HttpRunBudget::try_acquire` 的许可活在 future 栈帧、每跳一条 `ListenerKind::Internal` 的记录与 `FinishGuard`、三条路由共用 `is_suspended` 与 `pin_local_host_for_proxy`、`dial_route_with_timeout` 到 deadline、`Counting` 包流、`origin_client_config` 与 ALPN 选 HTTP/1.1 或 HTTP/2、`AbortOnDropHandle` 持连接驱动、显式 `Host` 映射为 H2 `:authority`、逐跳头剥离与 `TE: trailers` 保留、按帧读正文与 `trailers`、10 跳重定向与方法改写与跨源凭据剥离、内存 Cookie 罐的读写、`handle.add_request_body` / `add_response_body` 与 `within` 的 deadline 与停机令牌竞争；`EngineShared` 加 `script_cookies` 与 `http_client_roots`，`Engine::dial_route` 抽为 `dial_route_with_timeout`（单次尝试也套时限），`route_session` 的 `[Host]` 钉地址抽为 `pub(crate) fn pin_local_host_for_proxy` 共用 | 本提交 |
| 37 | 5 | 执行者的裁定与与提示的差异：一是 `rurge-engine` 的依赖里没有 `chrono`（`Cargo.toml` 本任务冻结），所以不给引擎加时钟，而在 `crates/rurge-script/src/cookies.rs` 加 `header_for_now` 与 `store_from_headers_now` 两个薄包装，用罐自己的 `Utc::now()`；二是 M3 的四项里 `section-name` 在 `wireguard` 行上测不到（M2 先拒），用例改用 `http, 127.0.0.1, 1, section-name=...` 钉住这道门读的是键、不是协议；三是记录的 `url` 按设计 7.7 保留 path 与 query，所以放在 query 里的 `S3CR3T` 会留在 `RequestRecord.url` 里（代理自己的记录也一样），凭据用例把记录的 `url` 单独只断言无 userinfo，日志、`Debug`、错误文本与记录的其余字段一律不含它；四是 `in_script_http()` 的置位只能从 future 内部读到（task-local 的作用域只在轮询期间有效），用例钉住的是请求外为 `false`、`IN_SCRIPT_HTTP.scope(true, ...)` 内为 `true` 且整次执行只有这一处 `scope`；五是拨号被拒的固定措辞：`Refused::Reject` 记 `Rejected` 并返 `HttpError::Policy("rejected")`，`Refused::Fail` 按 `FailKind` 映射为 `Timeout` / `Network("the name lookup failed")` / `Network("the connection failed")`，记录里保留引擎自己的消息 | 本提交 |
| 38 | 5 | 红与绿：组 (a) 的 8 条在 `red-task-5-a.log` 里 6 过 1 红 1 未运行（`wireguard` 行先撞 M2 而不是 M3，见第 37 行第二条；两条用例的 `#[tokio::test]` 一度被写进文档注释，修好后的首绿在 `green-task-5-a.log` 8 / 8）；组 (b) 的 10 条在 `red-task-5-b.log` 里 7 红（TLS、HTTP/2、重定向、Cookie 全未实现）后 `green-task-5-b.log` 15 / 15（含组 (a) 的 5 条 HTTP 侧用例）；组 (c) 的 6 条在 `red-task-5-c.log` 里 3 红（无 `trail().follow` 时 `remote_addr` 为空、无 length 的流式应答悬住、记录的 `url` 断言过宽）后 `green-task-5-c.log` 21 / 21；循环 `loop-task-5.log` 三条计时与取消用例各 20 次、共 60 次全过 | 本提交 |
| 39 | 5 | 门禁：`cargo fmt --all --check` 首跑 `gate-task-5-fmt.log` 退出 1（本机 msvc 工具链没有 `rustfmt.exe`，按派工指到的 gnu 工具链的 `rustfmt.exe` 设 `RUSTFMT` 后 `cargo fmt --all` 再跑为 0）；`cargo clippy --all-targets -- -D warnings` 首跑 `gate-task-5-clippy.log` 退出 101（`#![cfg(test)]` 重复、let 链、`async fn` 化简、`inspect_err`、`expect_err`、`EngineShared` 字面量、`EphemeralPolicy` 缺 `Debug` 等），逐项改后为 0；全量 `gate-task-5.log` 里 `resolver` 测试二进制偶发 `STATUS_HEAP_CORRUPTION`（96 行、5858 过），单独重跑该二进制 `gate-task-5-crash-rerun.log` 11 / 11，另一次全量 `gate-task-5-rerun.log` 为 97 / 5869 / 0 / 33（退出 0、无 `STATUS_`）；`Cargo.toml` 与 `Cargo.lock` 零改动、`Cargo.lock` 521、`unsafe_functions.rs` 23、`sockets.rs` 26、带本机账户名文件 26；原文 M1 ～ M5、N1、N2 经 `git grep -nF` 逐字核对并由用例逐字断言 | 本提交 |
| 40 | 5 | 协调者评审任务 5（`cdf3b57`、修正第 1 轮 `6fc1dd8`）：通过。逐行核过 `policy.rs`、`http_client.rs`、`mod.rs`、`engine.rs`、`shared.rs` 与 `cookies.rs`：`policy-descriptor` 三道门（禁 `external` / `wireguard`、非 `Anywhere` 禁四项 Profile 引用、其余错误统一 M4、`spec.name` 恒为 `"policy-descriptor"`）与 `IN_SCRIPT_HTTP` / `HttpRunBudget` / `AbortOnDropHandle` / `Counting` / `trail().follow` / 10 跳重定向 / `trailers` 均落实，原文 M1 ～ M5、N1、N2 逐字核对通过；认可第 37 行五项执行者裁定。首轮评审在 `http_client.rs` 查出 4 处缺陷（手动 `Cookie` 与罐内合并发重复头、`resolve_ready` / `route_session` / `dial_route_with_timeout` 未全部包 `within`、`within` 超时未结记录且 `set_status` 晚于读体、HTTP/2 `TE` 规范化），修正第 1 轮 `6fc1dd8` 先红（`red-task-5-fix-1.log`，18 / 21）后绿（`green-task-5-fix-1.log`，24 / 24）全部修齐。重数 `loop-task-5-fix-1.log` 60 / 60、`gate-task-5-fix-1-fmt.log` 与 `clippy.log` 为 0、`gate-task-5-fix-1.log` 为 97 / 5869 / 0 / 33（退出 0、无 `STATUS_`、未覆盖任何旧日志）；`Cargo.toml` / `Cargo.lock` 零改动（521）、`unsafe` 23、`sockets` 26、带账户名文件 26、`curly.py` 0、`ctrl.py` 0 | 本提交 |
| 41 | 6 | 收尾文档：照协调者在派工单里给的新文改八份文件——`docs/api/phase5.md`（开头两处，与接在末尾的「M4a 其余的全局 API（不要引擎的部分）」一节）、`docs/surge-compatibility-matrix.md`（开头一行与第 8 节十行的备注；状态标记与阶段一栏都不动，附录的重数照旧相符）、`docs/testing.md`（M4a 的七组过滤词、各自选中的条数与二十遍循环怎样跑）、`docs/requirements.md`（第 7 节阶段 5 多一行状态）、`docs/status.md`（新的「阶段 5 / M4a」一节）、`CLAUDE.md`「现在在哪里」阶段 5 一条的末尾、`README.md` 与 `README_en.md` 的当前状态一段与路线图第 6 条。新文由协调者写，逐句对过代码，先在模拟出的文档上跑过检查；执行者照抄、不自己措辞，提交之后 `tools/m4a_t6_check.py post` 逐字节比对了这九个文件（八份加本计划）。只改文档，没有跑门禁（没有用例读这些文件）。 | 本提交 |
| 42 | 6 | 协调者评审任务 6（`3ccec46`）：通过，M4a 做完。独立重跑 `m4a_t6_check.py post 2dd26ba 3ccec46` 九个文件全 `same` 与 `ends ok`、`files changed outside the plan of edits: none`、`RESULT: OK`；`git diff --check 2dd26ba 3ccec46` 无输出、`curly.py` 0、`ctrl.py` 0、`count_matrix_file.py` 589 行与五个数（388 / 149 / 32 / 14 / 6）`APPENDIX MATCHES`、`pipes.py` 四份与基线逐字节一致、九个文件索引均为 `i/lf`、提交无署名行；`Cargo.lock` 521、`unsafe` 23、`sockets` 26、带账户名文件 26。只改文档未重跑门禁（M4a 最后一次全量仍是任务 5 修正第 1 轮 `6fc1dd8` 的 97 / 5869 / 0 / 33，一台 Windows 开发机上的一次运行，不是 CI）；提交后将本地 `main` 快进至 `phase5-m4`（不推送） | 本提交 |

## 延后事项

| 行 | 来自 | 内容 | 去向 |
| --- | --- | --- | --- |
