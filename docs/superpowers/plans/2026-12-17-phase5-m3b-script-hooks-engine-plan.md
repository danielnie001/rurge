# 阶段 5 / M3b「HTTP、规则与 DNS 的挂接上引擎」实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 将 M3a 已经实现的四处脚本挂接（`http-request`、`http-response`、`SCRIPT` 规则、`[Host] script:`）接到 M2b 的 `QuickJs` 引擎与 `Runner` 上，补齐 M3a 延后的无重写节 HTTPS 目标 TLS（去 `X2`）与 `Resolver` 单锁在途合并，完成守护进程注入、离线命令提示、`W0013`/`W0027` 清理、真实脚本端到端用例与收尾文档。

**Architecture:** 在 `rurge-script` 中新增 `value`（七种互换值 `Value`、32 层限制与 latin1 辅助）与 `convert`（不挂上 `globalThis` 的私有闭包，负责 `Value` 与 JS 互换、8192 字节分块 latin1 字节往返、对象形式头的大小写无关 `Proxy`），并将 `Input` 扩至六种、`ScriptJob` 附带 `Arc<Report>`（`result` 与 `debug=true` `http-*` 的 16 行受限 `log`）而不改动 `Runner` 的 `Outcome`；在 `rurge-engine` 中新增 `script_hooks::ScriptHooks`（避免与 M4a 的 `EngineScriptHost` / `rurge_script::host::ScriptHost` 重名），一代一份实现 `RuleScripts`、`DnsScripts` 与 `HttpScripts`，经共享的 `EngineShared::{scripts, scripting_on}` 解决首代 `Runtime::build` 早于 `Engine::start_scripts` 的时序约束，并在规则与 DNS 入口先检 `in_script_http()` 防止 `$httpClient` 递归死锁；同时给 `HttpScripting` 携带上游 TLS 配置以移除 `X2`，重构 `Resolver` 两处在途合并为单锁 `HashMap::entry`，并退役 `W0027` 与移出 `W0013` 的 `SCRIPT`。

**Tech Stack:** Rust 2024 / MSRV 1.89，`rquickjs 0.14.0`（QuickJS-NG，已有），以及工作区已有依赖 `bytes`、`http`、`rustls`、`tokio`、`tracing`、`rurge-config`、`rurge-rules`、`rurge-dns`、`rurge-http`、`rurge-script`、`rurge-engine`、`rurge`（**零新增第三方包，`Cargo.lock` 保持 525 包**）。

**Spec:**
- M3 细化设计：`docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md`（重点第 1.3、4.2、4.3、5.8、6.1 ～ 6.6、7 ～ 9、10.1 ～ 10.6、12、13、14.2、15、17、18、19 节）
- 阶段 5 总设计：`docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md`（第 2.3 节第 19 ～ 22、27 条，第 3.4 节 P5-D6，第 4、7.7、8.1 ～ 8.4、13 节第 5 条）
- M3a 计划与延后事项：`docs/superpowers/plans/2026-11-16-phase5-m3a-script-hooks-plan.md`（延后第 1 行去 `X2`、第 3 行单锁在途合并，以及表后原文供 `docs/api/phase5.md` 收尾）
- M4 细化设计（防递归接线约定）：`docs/superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md` 第 7.4 节（`IN_SCRIPT_HTTP` / `in_script_http()` 跳过递归 `SCRIPT` 与 `[Host] script:`）
- 仓库规矩：`CLAUDE.md`「必须遵守的规矩」「测试约定」「这台开发机」

---

## Global Constraints

- **零新第三方包**：仅在任务 0 向 `crates/rurge-script/Cargo.toml` 增加 `bytes.workspace = true`（`bytes 1.12.1` 已在根 `Cargo.toml` 与 `Cargo.lock` 中）；不得修改任何已有共用依赖的 `features`；`Cargo.lock` 的 `[[package]]` 总数维持 **525**。
- **不变量**：`crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 维持 **23** 项（全工作区维持 `unsafe_code = "forbid"`，字节读取严守总设计 P5-D6 无 `unsafe` latin1 往返）；`crates/rurge/tests/sockets.rs` 的 `LISTED` 维持 **26** 行（M3b 零新增自建套接字）。
- **依赖方向**：`rurge-script` 只依赖 `rurge-config` 与第三方包，**绝不依赖** `rurge-rules`、`rurge-dns`、`rurge-http`、`rurge-engine`、`rurge-net`、`rurge-platform`；`rurge-rules`、`rurge-dns`、`rurge-http` **绝不依赖** `rurge-script`；`rurge-api` 只依赖 `rurge-engine` 与 `rurge-config`。
- **凭据与日志**：`Value`、`Report`、`ScriptJob` 均手写脱敏 `Debug`（字符串与字节仅打字节长度，对象仅打键名与脱敏值，日志仅打行数与丢弃数）；备注与失败原因绝不复述头的值、正文、URL 查询串、`argument` 与非合法名称的脚本名（`is_name`）；凭据测试统一使用标记 `S3CR3T`。
- **测试约定**：测试全部在回环与临时目录内完成，测试脚本为测试自写、不抄社区代码；计时/并发/在途合并/端到端新用例提交前单独循环跑 20 次以上；**不新建独立 `tests/*.rs` 测试二进制**，全工作区测试结果行数维持 **98**、忽略数维持 **33**。
- **门禁与开发机**：每个代码任务结束跑完整三步门禁（先核对 D 盘剩余空间不少于 15 GiB）：`$env:RUSTFMT` 指到 gnu 工具链同版本 `rustfmt.exe` 跑 `cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test -j 4 --workspace --no-fail-fast`（不用 `-p`、不用 `--release`）；遇终端管控软件偶发 `STATUS_HEAP_CORRUPTION` 仅单独重跑该二进制并照实记录。
- **文本卫生与提交**：代码注释、日志、错误消息与断言一律英文；文档与提交标题用中文；禁用弯引号、控制字符、相对时间词与本机账户名；只在本地 `phase5-m3b` 分支经 `git commit -F <file>` 提交、不带 `Co-Authored-By`、**绝不 push / amend / rebase / reset**。

---

## Review Focus

以下五类设计隐含但容易在真实使用中咬到用户的边界条件，必须在对应任务的用例中钉死：

1. **`$done` 值转换与打断处理器及重入 getter 的时序（任务 1）**：`QuickJs` 的中断回调检查 `done.load(Relaxed)`，若在调用 JS 辅助函数提取 `$done(val)` 之前就把 `done` 置真，提取本身会被立即中断；同时自定义 getter 内重入调 `$done` 不得覆盖或二次转换，且转换期触及 OOM/超时/取消不得误结为 `Outcome::Done`（必须传出致死错误归类为 `OutOfMemory`/`Timeout`/`Cancelled`）。
2. **脚本篡改内建对象与对象头 `Proxy` 往返（任务 1）**：脚本在调 `$done` 前改写 `String.fromCharCode` / `Object.keys` / `Uint8Array` 时，初始化期私有闭包捕获的原版引用仍能正确提取字节与对象；将 `$request.headers`（`Proxy`）直接传给 `$done({ headers: $request.headers })` 必须被当作普通对象接受，且大小写无关的读写/`delete`/`in` 不会留下重复的混合大小写键。
3. **`debug=true` 备注日志的 16 行封顶、多字节截断与防 OOM（任务 0、2、4）**：脚本在循环中打印上万行日志时，`Report::log` 仅以 O(1) 内存保存前 16 行与 `dropped: usize`（经 `Answered::dropped` 传给 `rurge-http` 的 `note_log`）；超过 512 KiB 的多字节 UTF-8 日志行在 `Report::log` 按字符边界截断并附 `" [truncated]"` 后，经 `rurge-http` 的 `cut()` 不得二次截断破坏 `" [truncated]"` 后缀。
4. **首代启动/重载时序与 `$httpClient` 防递归死锁（任务 2、3、4）**：`Runtime::build` 构造首代 `Resolver` 与 `RuleEngine` 早于 `Engine::new` 与 `Engine::start_scripts`，`ScriptHooks` 必须共享 `EngineShared::{scripts, scripting_on}` 使首代在 `start_scripts` 后立即可用且动态感知 `set_scripting` / `restore_switches` / `swap_runtime`；`$httpClient` 在 `IN_SCRIPT_HTTP` 作用域内执行时，`RuleScripts::run` 与 `DnsScripts::run` 必须立即返回 `"skipped inside script request"`，在 `--script-concurrency=1` 下亦绝不死锁。
5. **`Resolver` 单锁在途合并、`bypass_cache` 隔离与离线 `[Host] script:` 回退（任务 3）**：并发解析同一 `(script, domain)` 时 `HashMap::entry` 在单次持锁内完成检查与登记，确保脚本仅跑一次；带 `bypass_cache` 的请求跳过在途表（既不等待也不顶掉已有在途发送端）；离线 `rurge dns lookup` 遇到 `[Host] script:` 不报 `W0027`、不落到后面的 `[Host]` 条目，而是打印 `--trace` DEBUG 提示后回退标准解析。

---

## File Structure

| 文件 | 变更 | 任务 | 职责 |
| ---- | ---- | ---- | ---- |
| `crates/rurge-script/Cargo.toml` | 修改 | 0 | 增加 `bytes.workspace = true`（`Cargo.lock` 保持 525 包） |
| `crates/rurge-script/src/value.rs` | 新建 | 0 | `Value` 七种变体、`MAX_VALUE_DEPTH = 32`、脱敏 `Debug`、latin1 编解码辅助 |
| `crates/rurge-script/src/logs.rs` | 修改 | 0 | 抽出 `pub const CUT` / `pub(crate) fn truncate_record` 供 `Report::log` 复用 |
| `crates/rurge-script/src/engine.rs` | 修改 | 0, 1 | `Input` 新增四变体、`Lines`、`Report`（脱敏 `Debug`）、`ScriptJob::report`、`RunState` 持 `report`/`done_entered`/私有 JS 转换辅助句柄 |
| `crates/rurge-script/src/lib.rs` | 修改 | 0, 1 | 导出 `pub mod value;` 与私有 `mod convert;` |
| `crates/rurge-script/src/convert.rs` | 新建 | 1 | 私有 JS 辅助闭包（`wrapHeaders` `Proxy`、`bytesToLatin1` 8192 字节分块、`isPlainObject`、`objectKeys`）与 `value_to_js` / `js_to_value` |
| `crates/rurge-script/src/globals.rs` | 修改 | 0, 1 | `$script.binaryBodyMode`、`install_input` 绑四类新输入与头 `Proxy`、`$done` 重入/打断安全采集、`debug=true` `http-*` `console.log` 写入 `report.log` |
| `crates/rurge-http/src/scripts.rs` | 修改 | 2, 3 | `Answered<A>` 增加 `pub dropped: usize`；`HttpScripting` 增加 `OriginTlsConfig` / `with_tls` / `origin_tls`，移除 `X2` |
| `crates/rurge-http/src/engine.rs` | 修改 | 2, 3 | `note_log` 合并 `answered.dropped` 且 `cut()` 防二次截断；脚本 `url` 切 `https://` 时优先 `conn.origin` 再 `rewrite.origin_tls` 再 `scripting.origin_tls`，移除 `X2` 检查与旧断言 |
| `crates/rurge-engine/src/scripting.rs` | 修改 | 0, 2 | 适配 `ScriptJob::report`；暴露 `ScriptRuntime::runner()` 与脚本正文查找辅助给 `script_hooks` |
| `crates/rurge-engine/src/script_hooks.rs` | 新建 | 2 | `ScriptHooks` 实现 `RuleScripts`、`DnsScripts`、`HttpScripts`，含 §5.8/§7.4/§8.3/§9.3/§10.4 全套输入构造、结果解析与 `in_script_http()` 守卫 |
| `crates/rurge-engine/src/script_host/mod.rs` | 修改 | 2 | 移除 `in_script_http()` 上的 `#[allow(dead_code)]` |
| `crates/rurge-engine/src/lib.rs` | 修改 | 2 | 注册 `mod script_hooks;` |
| `crates/rurge-engine/src/shared.rs`、`engine.rs` | 修改 | 3 | `scripting_on: Arc<AtomicBool>` 迁至 `EngineShared`；`Engine` 委托读写同一份标志 |
| `crates/rurge-engine/src/stack.rs`、`runtime.rs`、`http.rs` | 修改 | 3 | `build_stack_with_scripts` 注入 `DnsScripts`；`Runtime::build` 建一代 `ScriptHooks`、注入 `RuleEngine`、回填 `remote_scripts`、单次懒加载 `roots` 构造 `http_scripts`；`Routed::Go::scripts` 按开关/运行器/非 REJECT 注入 |
| `crates/rurge-dns/src/hosts.rs`、`resolver.rs`、`scripts.rs` | 修改 | 3 | `HostMap::build` 恒保留 `HostAction::Script` 不报 `W0027`；无宿主时打印 `--trace` DEBUG 提示并回退标准解析；`query_coalesced` 与 `run_script` 改为单锁 `HashMap::entry` 且 `bypass_cache` 跳过在途表 |
| `crates/rurge-rules/src/matcher.rs`、`engine.rs` | 修改 | 3 | 无宿主 `SCRIPT` 备注改为 `SCRIPT rules run only in the rurge daemon; treated as no match` |
| `crates/rurge-config/src/diagnostic.rs` | 修改 | 3 | `W_HOST_SCRIPT_SKIPPED`（`W0027`）照 `E0009` 先例标为 M3b 退役 |
| `crates/rurge/src/capabilities.rs` | 修改 | 3 | `INACTIVE_RULE_TYPES` 移除 `"SCRIPT"`（不再报 `W0013`） |
| `crates/rurge-engine/tests/http.rs`、`crates/rurge/tests/cli.rs` | 修改 | 4 | 真实 `QuickJs` 引擎与守护进程/离线命令全套端到端用例（不新建测试二进制） |
| `docs/api/phase5.md`、`docs/surge-compatibility-matrix.md`、`docs/acceptance/phase5-manual.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md` | 修改 | 4 | M3b 收尾文档与阶段 5 手工验收清单新增 M3 项 |

---

### Task 0: `rurge-script` 互换值 `Value`、`Input` 扩展与 `Report`（设计 10.1、10.2、12）

**Files:**
- Modify: `crates/rurge-script/Cargo.toml:10-22`
- Create: `crates/rurge-script/src/value.rs`
- Modify: `crates/rurge-script/src/logs.rs:10-20,97-118`
- Modify: `crates/rurge-script/src/engine.rs:41-80,571-715`
- Modify: `crates/rurge-script/src/globals.rs:98-117,507-524`
- Modify: `crates/rurge-script/src/lib.rs:15-27`
- Modify: `crates/rurge-engine/src/scripting.rs:215-260`

**Interfaces:**
- Consumes: `bytes::Bytes`（已有工作区依赖）、`crate::logs::{RECORD_MAX, CUT, truncate_record}`。
- Produces:
  - `rurge_script::value::{Value, MAX_VALUE_DEPTH, encode_latin1, decode_latin1}`:
    - `pub const MAX_VALUE_DEPTH: usize = 32;`
    - `pub enum Value { Null, Bool(bool), Number(f64), String(String), Bytes(Bytes), Array(Vec<Value>), Object(Vec<(String, Value)>) }`（`Clone`, `PartialEq`, 手写脱敏 `fmt::Debug`）
    - `pub fn encode_latin1(bytes: &[u8]) -> String`（每字节映为 `char::from(b)`）
    - `pub fn decode_latin1(text: &str) -> Option<Vec<u8>>`（若含 `> '\u{FF}'` 返回 `None`）
  - `rurge_script::logs::{CUT, truncate_record}`（`pub const CUT: &str = " [truncated]";`、`pub(crate) fn truncate_record(text: &str) -> std::borrow::Cow<'_, str>`）
  - `rurge_script::engine::{Input, Lines, Report, REPORT_LOG_LINES, ScriptJob}`:
    - `pub const REPORT_LOG_LINES: usize = 16;`
    - `Input` 六变体：`Cron { cronexp: String }`、`Event { name: String }`、`Rule { request: Value }`、`Dns { domain: String }`、`HttpRequest { request: Value }`、`HttpResponse { request: Value, response: Value }`
    - `pub struct Lines { pub lines: Vec<String>, pub dropped: usize }`（含 `pub fn push(&mut self, line: &str)` 与 `pub fn take(&mut self) -> (Vec<String>, usize)`）
    - `pub struct Report { pub result: Mutex<Option<Result<Value, String>>>, pub log: Mutex<Lines> }`（`Default`, 手写脱敏 `fmt::Debug`）
    - `ScriptJob` 新增 `pub report: Arc<Report>`（现有构造处传 `Arc::new(Report::default())`）

- [ ] **Step 1: 在 `crates/rurge-script/Cargo.toml` 增加 `bytes.workspace = true` 并先写失败的单元测试（TDD 红）**

在 `crates/rurge-script/src/value.rs` 与 `crates/rurge-script/src/engine.rs` 的 `#[cfg(test)] mod tests` 中编写用例：
1. `value_debug_redacts_strings_bytes_and_object_values`：构造包含 `S3CR3T` 的 `Value::String`、`Value::Bytes`、`Value::Array` 与嵌套 `Value::Object`，断言 `{val:?}` 包含键名与字节长度，绝不包含 `S3CR3T`。
2. `latin1_round_trip_covers_all_256_byte_values_and_rejects_above_u00ff`：验证 `0u8..=255u8` 经 `encode_latin1` 再 `decode_latin1` 逐字节相等，且含 `'中'`（`U+4E2D`）或 `'\u{0100}'` 时 `decode_latin1` 返回 `None`。
3. `report_debug_redacts_result_and_log_lines`：在 `Report` 中放入含 `S3CR3T` 的 `result` 与 `log`、在 `ScriptJob` 中放入含 `S3CR3T` 的 `Input::HttpRequest`/`HttpResponse`/`Rule`/`Dns`，断言 `{report:?}` 与 `{job:?}` 绝不包含 `S3CR3T`。
4. `report_lines_caps_at_sixteen_truncates_at_record_max_and_counts_dropped`：向 `Lines` 写入 20 行（含一条超过 `RECORD_MAX` 512 KiB 的 3 字节多字节 UTF-8 行 `"中".repeat(200_000)`），断言 `lines.len() == 16`、`dropped == 4`、该多字节行合法 UTF-8 且以 `" [truncated]"` 结尾且前缀字节数不超过 `RECORD_MAX`。

- [ ] **Step 2: 跑测试确认先红**

Run: `cargo test --workspace value::tests` 与 `cargo test --workspace report_` → Expected: FAIL（模块或类型尚未实现）。

- [ ] **Step 3: 实现 `value.rs`、`logs.rs` 复用、`engine.rs` 的 `Input`/`Lines`/`Report`/`ScriptJob` 与现有调用点适配**

要点：
- `crates/rurge-script/src/logs.rs` 抽出 `truncate_record(text: &str) -> Cow<'_, str>`，让 `record()` 与 `Lines::push()` 共用同一套 `RECORD_MAX` 字符边界截断与 `CUT` 逻辑。
- `crates/rurge-script/src/globals.rs` 的 `install_input` 先无 panic 地覆盖四个新 `Input` 变体（清除其余触发全局，待任务 1 补全完整 JS 互换与头 `Proxy`）。
- 同步更新 `crates/rurge-script/src/engine.rs`、`globals.rs` 与 `crates/rurge-engine/src/scripting.rs` 的 `ScriptJob` 字面量加上 `report: Arc::new(Report::default())`。
- 核对 `Cargo.lock` 的 `[[package]]` 仍为 525（仅 `rurge-script` 依赖列表加了已有的 `bytes`）。

- [ ] **Step 4: 跑测试与完整三步门禁**

Run:
- `cargo test --workspace value::tests`、`cargo test --workspace engine::tests` → Expected: 全部通过。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `fmt=0`、`clippy=0`、`98 / 5907+ / 0 / 33`、`Cargo.lock=525`、`unsafe_functions.rs=23`、`sockets.rs=26`。

- [ ] **Step 5: 本地提交任务 0**

`git commit -F <file>`（`feat(script): 新增 M3b 互换值 Value、四类挂接 Input 与 Report`）。

---

### Task 1: 执行者里的 JS 互换、latin1 往返、头 `Proxy`、`$done` 采集与 `debug` 备注日志（设计 10.3、12）

**Files:**
- Create: `crates/rurge-script/src/convert.rs`
- Modify: `crates/rurge-script/src/lib.rs`
- Modify: `crates/rurge-script/src/engine.rs`
- Modify: `crates/rurge-script/src/globals.rs`

**Interfaces:**
- Consumes: `crate::value::{Value, MAX_VALUE_DEPTH, decode_latin1}`、`crate::engine::{Input, Report, RunState, is_oom_value}`、`crate::globals::propagate_if_fatal`。
- Produces:
  - `crates/rurge-script/src/convert.rs`:
    - `pub(crate) struct JsHelpers<'js>`（仅存活于单次 `ctx.with` 或以 `Persistent<Function<'static>>` 存于 `RunState` 并在 `ctx.with` 内于 `Context` drop 前统一释放！持有四个来自私有 IIFE 的 `Function`：`wrap_headers`、`bytes_to_latin1`、`is_plain_object`、`object_keys`，**绝不挂到 `globalThis`**）
    - `pub(crate) fn init_helpers<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<JsHelpers<'js>>`
    - `pub(crate) fn value_to_js<'js>(ctx: &Ctx<'js>, val: &Value) -> rquickjs::Result<rquickjs::Value<'js>>`（`Value::Bytes` 用安全 API `TypedArray::<u8>::new_copy`）
    - `pub(crate) fn wrap_headers_field<'js>(ctx: &Ctx<'js>, helpers: &JsHelpers<'js>, obj: &rquickjs::Object<'js>, key: &str) -> rquickjs::Result<()>`（当字段值为普通对象而非 `Array` 时套上大小写无关 `Proxy`）
    - `pub(crate) enum JsConvertError { Unusable(String), Fatal(rquickjs::Error) }`
    - `pub(crate) fn js_to_done_value<'js>(ctx: &Ctx<'js>, helpers: &JsHelpers<'js>, val: Option<rquickjs::Value<'js>>, state: &RunState) -> Result<Value, JsConvertError>`
  - `crates/rurge-script/src/globals.rs`:
    - `$script.binaryBodyMode` 反映 `HttpScript.binary_body_mode`（非 HTTP 脚本恒 `false`）
    - `install_input` 完整绑定 `Rule`（`$request`）、`Dns`（`$domain`）、`HttpRequest`（`$request` 含对象头 `Proxy`）、`HttpResponse`（`$request` + `$response` 均含对象头 `Proxy`）并移除无关触发全局
    - `install_done` 用 `done_entered: Rc<Cell<bool>>` 守卫首次调用与重入，在 `done == false` 时执行 `js_to_done_value`，遇 `Fatal` 传出致死错误、否则写入 `state.report.result` 再置 `state.done.store(true)`
    - `install_console` 在 `state.script.debug && matches!(state.script.kind, ScriptKind::HttpRequest(_) | ScriptKind::HttpResponse(_))` 时同步推入 `state.report.log`

- [ ] **Step 1: 先写失败的单元测试（TDD 红）**

在 `crates/rurge-script/src/convert.rs`（或 `globals.rs`）的 `#[cfg(test)] mod tests` 编写经 `QuickJs` 真实跑 JS 的 6 条测试（覆盖设计 10.3、13 与评审要点 1、2）：
1. `value_round_trip_covers_all_seven_kinds_and_undefined_rules`：覆盖 `Null`、`Bool`、`Number`、`String`、`Bytes`（`Uint8Array`、带非零 `byteOffset` 的 `subarray`、`ArrayBuffer`）、`Array`（含 `undefined` 转 `Null`）、`Object`（跳过 `undefined` 属性、保留 `Object.keys` 次序、`Object.create(null)`），以及 `$done()` / `$done(undefined)` / `$done(null)` 均落为 `Ok(Value::Object(vec![]))`。
2. `js_to_value_rejects_depth_over_32_cycles_and_unsupported_types`：32 层嵌套成功、33 层返回 `Err`；自引用循环对象返回 `Err`；函数、`Symbol("x")`、`BigInt(1)`、`new Date()`、`new Map()`、`new Set()`、`new RegExp("a")`、`new Error("e")`、`Promise.resolve(1)`、`new Int32Array(2)`、`new DataView(new ArrayBuffer(2))` 与已 `transfer`/detached 的 `ArrayBuffer`（若 QuickJS 支持）均返回 `Err`（结果可读出原因为英文固定描述）。
3. `bytes_latin1_round_trip_preserves_all_256_bytes_and_large_body_without_leaking_helpers`：经 `Input::HttpRequest` 传入含 `0..=255` 与 128 KiB 随机分布字节的 `Value::Bytes`，脚本读取 `Uint8Array` 并回传 `Uint8Array` 与 `ArrayBuffer`，断言逐字节一致；断言 `Object.getOwnPropertyNames(globalThis)` 不含任何内部辅助名；断言脚本在 `$done` 前覆盖 `String.fromCharCode = () => "hacked"`、`Object.keys = () => []`、`Uint8Array = null` 仍能正常往返！
4. `http_headers_proxy_is_case_insensitive_and_survives_done_round_trip`：验证对象形式 `$request.headers` / `$response.headers` 读 `"Content-Type"` / `"content-type"` 相同，写 `"X-Foo"` 再写 `"x-foo"` 覆盖同一小写键，`delete $request.headers["User-Agent"]` 删除小写键、`"User-Agent" in $request.headers` 为假，`Object.keys($request.headers)` 全小写，且 `$done({ headers: $request.headers })` 往返无错；验证 `full-header-mode` 数组不套 `Proxy`（`Array.isArray($request.headers) === true`）；验证 `$script.binaryBodyMode` 在 `binary-body-mode=true` 时为 `true`、否则为 `false`。
5. `done_conversion_respects_first_call_reentrancy_and_fatal_interrupts`：二次 `$done({ b: 2 })` 被忽略保留第一次结果；`$done({ get url() { $done({ abort: true }); return "http://a.test"; } })` 不覆写也不误中断，结果为 `{ url: "http://a.test" }`；`$done({ ok: true }); while (true) {}` 仍迅速结为 `Outcome::Done` 且拿到 `{ ok: true }`；在 4 MiB 内存上限下 `$done({ get boom() { let a = []; while (true) a.push("x".repeat(1024 * 1024)); } })` 结为 `Outcome::OutOfMemory` 而非 `Outcome::Done`。
6. `debug_http_script_captures_console_log_in_report_only_for_debug_http`：`debug=true` 的 `http-request` 与 `http-response` 打印 20 行（含超 512 KiB 行）后，完整 20 行进入脚本日志文件，`report.log` 恰好 16 行且 `dropped == 4`、超长行按字符边界截断；`debug=false` 的 `http-request` 及 `debug=true` 的 `rule` / `dns` / `cron` 运行后 `report.log` 保持为空。

- [ ] **Step 2: 跑测试确认先红**

Run: `cargo test --workspace convert::tests` → Expected: FAIL。

- [ ] **Step 3: 实现 `convert.rs` 并更新 `engine.rs`、`globals.rs`、`lib.rs`**

要点：
- 私有 IIFE 在 `init_helpers` 仅求值一次，捕获所有内建引用（`Uint8Array`、`ArrayBuffer`、`ArrayBuffer.isView`、`String.fromCharCode`、`Object.keys`、`Object.getPrototypeOf`、`Object.prototype`、`Object.prototype.toString`、`Array.isArray`、`Proxy`、`Reflect.*`、`String.prototype.toLowerCase`、`Uint8Array.prototype.subarray`、`byteLength` getter 等），返回包含 4 个函数的数组并由 `Persistent` 句柄保存（务必同 `TimerTable` 一样在 `ctx.with` 内清除并通过 Drop 守卫防 unwind 泄漏！）。
- `wrapHeaders` `Proxy` 处理字符串键一律经 `_toLowerCase.call(prop)` 归一化（`Symbol` 键透传给 `_Reflect.*`），覆盖 `get`、`set`、`has`、`deleteProperty`、`ownKeys`、`getOwnPropertyDescriptor`、`defineProperty`。
- `bytesToLatin1` 对 `Uint8Array`（含带 `byteOffset` 的 subarray）或 `ArrayBuffer` 按 `8192` 字节分块调用 `_fromCharCode.apply(null, chunk)` 存入数组再 `_arrayJoin.call(parts, "")`，最后在 Rust 中经 `decode_latin1` 取回 `Bytes`。
- `js_to_value` 递归深度从 0 计到 `MAX_VALUE_DEPTH`（32 层合法，超过 32 层返回 `Unusable("value exceeds maximum depth of 32")`）；遇到 JS 异常或分配错误先经 `propagate_if_fatal` 检查是否 OOM / 中断，若是则返回 `JsConvertError::Fatal(err)`，否则返回 `Unusable`。
- `globals.rs` 的 `propagate_if_fatal` 提升为 `pub(crate)` 供 `convert.rs` 复用，避免重复维护两套致命异常检测逻辑。

- [ ] **Step 4: 跑测试、循环跑致命/重入测试 20 次与完整三步门禁**

Run:
- `cargo test --workspace convert::tests` 与 `cargo test --workspace globals::tests` → Expected: 全部通过。
- 对 `done_conversion_respects_first_call_reentrancy_and_fatal_interrupts` 循环跑 20 次全过。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `fmt=0`、`clippy=0`、`98 / ... / 0 / 33`、`unsafe_functions.rs=23`、`sockets.rs=26`。

- [ ] **Step 5: 本地提交任务 1**

`git commit -F <file>`（`feat(script): 实现 JS 互换、latin1 字节往返、头 Proxy 与 $done 采集`）。

---

### Task 2: 引擎宿主 `ScriptHooks`、四种挂接输入构造与结果解析（设计 10.4、5.8、9.3、M4 设计 7.4）

**Files:**
- Modify: `crates/rurge-http/src/scripts.rs:92-100,276-295`
- Modify: `crates/rurge-http/src/engine.rs:1040-1046,2094-2100,3325-3360`（以及 `rurge-http` 测试中 `Answered { ... }` 字面量）
- Modify: `crates/rurge-engine/src/scripting.rs:29-40,280-305`
- Modify: `crates/rurge-engine/src/script_host/mod.rs:273-281`
- Create: `crates/rurge-engine/src/script_hooks.rs`
- Modify: `crates/rurge-engine/src/lib.rs:20-30`

**Interfaces:**
- Consumes: `rurge_script::value::{Value, encode_latin1, decode_latin1}`、`rurge_script::engine::{Input, Report, ScriptJob}`、`rurge_script::runner::{Outcome, Submission}`、`rurge_rules::{RuleAnswer, RuleScriptInput, RuleScripts}`、`rurge_dns::{DnsAnswer, DnsScripts}`、`rurge_http::scripts::{Answered, Fields, HttpScripts, Reply, RequestAnswer, RequestInput, ResponseAnswer, ResponseInput}`、`crate::script_host::in_script_http`。
- Produces:
  - `rurge_http::scripts::Answered<A>` 增加 `pub dropped: usize`（`Debug` 打印 `log` 与 `dropped` 计数；`note_log` 把 `answered.dropped + lines.count()` 合并输出 `… {more} more lines`，且 `cut()` 对已截断至 `<= LOG_LINE_MAX + CUT.len()` 且以 `CUT` 结尾的行不再二次截断）
  - `rurge_engine::scripting::ScriptRuntime::runner(&self) -> &Arc<Runner<ScriptJob>>` 与 `pub(crate) fn resolve_script_text_from(...)`
  - `rurge_engine::script_hooks::ScriptHooks`:
    - `pub(crate) fn new(config: &Config, scripts: Arc<OnceLock<Arc<ScriptRuntime>>>, scripting_on: Arc<AtomicBool>) -> ScriptHooks`
    - `pub(crate) fn set_remote_scripts(&self, remote: HashMap<String, RemoteScript>)`
    - `impl RuleScripts for ScriptHooks`
    - `impl DnsScripts for ScriptHooks`
    - `impl HttpScripts for ScriptHooks`

- [ ] **Step 1: 先更新 `Answered<A>` 增加 `dropped: usize` 与防二次截断，再写 `script_hooks.rs` 失败的单元测试（TDD 红）**

在 `crates/rurge-engine/src/script_hooks.rs` 的 `#[cfg(test)] mod tests` 编写 4 组经真实 `QuickJs` + `Runner` 执行的用例（覆盖设计 5.8、9.3、10.4、13 与评审要点 3、4）：
1. `rule_host_converts_request_and_reads_matched_or_unusable_results`：验证 `$request` 全部 10 个键（`hostname`、`destPort`、`sourcePort`、`sourceIP`、6 种 `protocol` 映射、`processPath` 有/无、`userAgent` 有/无、`url` 有/无、`listenPort`、`dnsResult` `{v4Addresses, v6Addresses}` / `null`）；验证 `matched: true/false`、非对象/缺 `matched`/非布尔返回 `NoEffect("the result has no boolean matched")`、`$done()` 返回 `NoEffect(...)`、缺失脚本返回 `NoEffect("missing")`、开关关闭返回 `NoEffect("disabled")`、超时/异常/`no-done` 返回 `NoEffect(outcome.name())`、在 `IN_SCRIPT_HTTP.scope(true, ...)` 中立即返回 `NoEffect("skipped inside script request")` 且不提交运行器。
2. `dns_host_reads_addresses_servers_ttl_and_rejects_unusable_results`：验证 `$domain` 输入；`addresses` 优先于 `address`、IPv4 与 IPv6 混合、`ttl` 浮点向下取整、`ttl: 0` / 缺省返回 `ttl: None`、超大 `ttl` 截顶至 `2_147_483_647` 秒、负或 `NaN` / `Infinity` `ttl` 判为不可用；`servers` 优先于 `server` 并统一配端口 `53`（`SocketAddr::new(ip, 53)`）；四键皆无（`$done({})` / `$done()`）返回 `Standard("no address")`；非法 IP / 空数组 / 错误类型返回 `Standard("the result is not usable: ...")`；`missing`、`disabled` 与 `IN_SCRIPT_HTTP.scope(true, ...)` 返回 `Standard("skipped inside script request")`。
3. `http_request_host_reads_all_answers_and_header_forms`：验证结果优先级 `abort > response > change`；`response` 对象（`status` 0..=65535 或缺省 `None`、`headers`、`body`）；`Change`（`url`/`headers`/`body`，全空为原样继续，`null` 当省略，未知键忽略）；对象头输入按 §9.3 折叠（普通 `, `、`cookie` `; `、`set-cookie` 只给第一行、值按 latin1 保留非 ASCII 字节）、`full-header-mode` 给 `{field, value}` 数组保留同名次序；交回头支持对象形式（大小写仅差时按对象次序后写盖先写、绝对值不超过 `2^53` 的安全整数转十进制，拒绝超 `2^53`、小数与含 `> U+00FF` 的字符串）与数组形式（保留重复行）；`binary-body-mode` 传 `Value::Bytes` 并收回 `Uint8Array`/`ArrayBuffer`；`debug=true` 时 `Answered { log, dropped }` 准确带出 16 行与溢出数；并在 `rurge-http` 中加一条单测验证多字节已截断行过 `note_log` 不二次截断且合并 `dropped`。
4. `http_response_host_reads_all_answers_and_rejects_bad_types`：验证 `$request`（`id` 字符串、`url`、`method`、`headers`）与 `$response`（`status`、`headers`、`body`）输入；`abort`、`Change { status, headers, body }`；坏类型（如 `status: "200"` / `-1` / `1.5` / `70000`、非法 `headers`、`body: 123`）返回 `Invalid(why)` 且 `why` 不含头值/正文；非 `Done` 结局返回 `NoEffect(outcome.name())`。

- [ ] **Step 2: 跑测试确认先红**

Run: `cargo test --workspace script_hooks::tests` → Expected: FAIL。

- [ ] **Step 3: 实现 `crates/rurge-engine/src/script_hooks.rs` 并接线 `scripting.rs` / `script_host/mod.rs`**

要点：
- `ScriptHooks` 持有按名字索引的 `HashMap<String, Arc<Script>>`（只存 `Rule`/`Dns` 或全部认下的脚本，按 `Config::scripts` 顺序首次出现即唯一，同载入期规则）、`script_texts: Arc<HashMap<PathBuf, Result<ScriptText, Missing>>>`、`remote_scripts: OnceLock<HashMap<String, RemoteScript>>`、`scripts: Arc<OnceLock<Arc<ScriptRuntime>>>`、`scripting_on: Arc<AtomicBool>`。
- `RuleScripts::run` 与 `DnsScripts::run` 开头严格按顺序检查：
  1. `if crate::script_host::in_script_http() { return ...("skipped inside script request"); }`
  2. `if !self.scripting_on.load(Ordering::Relaxed) { return ...("disabled"); }`
  3. 查 `self.scripts.get()`（未启动返回 `"disabled"`）与按名查对应类型脚本（找不到返回 `"missing"`，覆写 `Reach` 被拒行）。
- `HttpScripts::request` / `response` 按传入 `script: &Arc<Script>` 直接构造 `ScriptJob`，`scripting_on` 为假或运行器未启动时返回 `Answered { answer: NoEffect("disabled"), log: vec![], dropped: 0 }`；一律用 `runner.submit(...)`（非 `submit_exclusive`）。
- HTTP `headers` 对象模式大小写后写盖先写：按 `Object.keys` 顺序迭代，维护小写键索引，若已存在同名小写键则原地替换为新值（或移至末位，保留最终有效值且不留重复）。
- 严格遵守安全整数判断：`n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0`（`2^53`，格式化为整数字符串且 `-0.0` 归为 `"0"`）。
- `dns` `ttl` 截顶：`2_147_483_647` 秒（RFC 2181 §8），`0` 视为 `None`（不缓存）。
- `Invalid` / `NoEffect` / `Standard` 原因文本全英文且绝不包含任何用户输入值。

- [ ] **Step 4: 跑测试与完整三步门禁**

Run:
- `cargo test --workspace script_hooks::tests` → Expected: 全部通过。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `fmt=0`、`clippy=0`、`98 / ... / 0 / 33`、`unsafe_functions.rs=23`、`sockets.rs=26`。

- [ ] **Step 5: 本地提交任务 2**

`git commit -F <file>`（`feat(engine): 实现 M3b 引擎宿主 ScriptHooks 及四类脚本输入输出解析`）。

---

### Task 3: 守护进程注入、去 `X2`、单锁在途合并、离线命令与退役 `W0027`/`W0013`（设计 10.5、10.6、M3a 延后第 1、3 行）

**Files:**
- Modify: `crates/rurge-http/src/scripts.rs:115-150,350-380`
- Modify: `crates/rurge-http/src/engine.rs:1090-1110,1204-1225,5475-5495,13950-14040`
- Modify: `crates/rurge-dns/src/hosts.rs:55-140,275-295,350-430,610-695`
- Modify: `crates/rurge-dns/src/resolver.rs:120-130,245-315,510-525,865-905,1190-1290,5080-5210`
- Modify: `crates/rurge-dns/src/scripts.rs:1-10`
- Modify: `crates/rurge-rules/src/matcher.rs:515-530`
- Modify: `crates/rurge-rules/src/engine.rs:2319-2338`
- Modify: `crates/rurge-config/src/diagnostic.rs:248-255,383-398`
- Modify: `crates/rurge/src/capabilities.rs:44-53`
- Modify: `crates/rurge-engine/src/shared.rs:235-266`
- Modify: `crates/rurge-engine/src/engine.rs:214-218,312-315,855-916`
- Modify: `crates/rurge-engine/src/stack.rs:110-185`
- Modify: `crates/rurge-engine/src/runtime.rs:55-215,315-419`
- Modify: `crates/rurge-engine/src/http.rs:155-180`
- Modify: `crates/rurge-engine/src/scripting.rs:140-146`

**Interfaces:**
- Consumes: `crate::script_hooks::ScriptHooks`、`rurge_proto::transport::tls::origin_client_config`、`rurge_http::mitm::decrypt::OriginTls`。
- Produces:
  - `rurge_http::scripts::OriginTlsConfig`（含 `pub fn build(mitm: &MitmConfig, roots: Arc<RootCertStore>) -> Result<OriginTlsConfig, BuildError>` 与 `pub(crate) fn origin_tls(&self, name: ServerName<'static>) -> OriginTls`）及 `HttpScripting::with_tls(scripts, host, tls: Option<OriginTlsConfig>) -> Option<HttpScripting>`（`X2` 彻底删除；`HttpScripting::new` 保留供纯明文单测兼容或统一走 `with_tls`）
  - `rurge_dns::hosts::HostMap::build(entries: &[HostEntry], sets: &SetRegistry, diags: &mut Diagnostics)`（移除 `scripts: bool`，恒保留 `HostAction::Script`，不再发 `W0027`）
  - `rurge_dns::resolver::Resolver`：无 `scripts` 宿主时发 DEBUG ``[Host] `{}`: scripts run only in the rurge daemon; resolved without the script`` 并 `break` 回退标准解析；`query_coalesced` 与 `run_script` 均改为单锁 `HashMap::entry` 且 `bypass_cache` 不读不写表
  - `rurge_rules`: 无宿主 `SCRIPT` 备注改为 `"SCRIPT rules run only in the rurge daemon; treated as no match"`
  - `rurge_config::codes::W_HOST_SCRIPT_SKIPPED` 标为 M3b 退役（常数留存、列在 `WITHOUT` 与 `E0009` 同组）
  - `rurge::capabilities::INACTIVE_RULE_TYPES` 移除 `"SCRIPT"`
  - `rurge_engine::EngineShared::scripting_on: Arc<AtomicBool>`、`stack::build_stack_with_scripts`、`Runtime::http_scripts: Option<Arc<HttpScripting>>`、`Routed::Go::scripts` 按条件注入

- [ ] **Step 1: 先写失败测试覆盖五项改动（TDD 红）**

1. `crates/rurge-http/src/engine.rs`: 新增 `request_script_retargets_to_https_without_any_rewrite_section`（Profile 无 `[URL Rewrite]` / `[Header Rewrite]` / `[Body Rewrite]` / `[Map Local]`，仅配 `http-request` 脚本把明文 `http://` 改写至回环 `https://` 测试服务器，传入 `OriginTlsConfig`，断言请求经 HTTPS 到达上游并返回 200）；移除 `request_script_urls_that_are_not_http_fail_closed` 中的 `X2` 用例。
2. `crates/rurge-dns/src/hosts.rs` & `resolver.rs`:
   - 更新 `hosts.rs` 现有测试断言不再报 `W0027` 且 `script:` 条目进入表；
   - 新增 `resolver::tests::script_entry_without_host_falls_back_to_standard_and_logs_offline_note`（验证无宿主时不看后续 `[Host]` 条目、回到标准解析、且 `rurge_dns::resolver` DEBUG 捕获含 ``[Host] `a.test`: scripts run only in the rurge daemon; resolved without the script``）；
   - 新增 `resolver::tests::script_coalescing_single_lock_and_bypass_cache_does_not_evict_inflight`（启动两个并发正常查询与一个并发 `bypass_cache` 查询，断言两个正常查询严格合并为 1 次脚本运行、`bypass_cache` 独立跑 1 次且不顶掉在途等待者，合计恰好 2 次调用）。
3. `crates/rurge-rules/src/engine.rs`: 更新 `script_rules_without_a_host_do_not_match` 断言备注为 `"SCRIPT rules run only in the rurge daemon; treated as no match"`。
4. `crates/rurge-engine/src/script_hooks.rs`（或 `scripting.rs` 测试）: 新增 `runtime_build_wires_first_generation_hooks_before_start_scripts_and_respects_switch`（先 `Runtime::build` → `Engine::new` → `engine.start_scripts(...)`，验证首代的 `RuleEngine` 与 `Resolver` 均运行真实脚本，`set_scripting(false)` 立即切换为跳过，热重载后新代脚本生效）。
5. `crates/rurge/src/capabilities.rs`: 新增 `script_is_not_in_inactive_rule_types` 断言 `rurge_capabilities().rule_types.contains("SCRIPT")` 为真。

- [ ] **Step 2: 跑目标测试确认先红**

Run: `cargo test --workspace request_script_retargets_to_https_without_any_rewrite_section`、`cargo test --workspace script_entry_without_host`、`cargo test --workspace script_is_not_in_inactive_rule_types` → Expected: FAIL。

- [ ] **Step 3: 实施五项代码修改**

要点：
- `crates/rurge-http/src/scripts.rs`：抽取 `OriginTlsConfig`（直接复用 `rurge_proto::transport::tls::origin_client_config`，与 `Rewrite::build` 相同 ALPN 规则及 30 秒 `REWRITE_HANDSHAKE`），在 `crates/rurge-http/src/engine.rs` 中将 `X2` 守卫移除，当 `new.tls()` 且 `self.shared.conn.origin.is_none()` 时依次取 `rewrite.origin_tls(name)` 或 `scripting.origin_tls(name)`（仅当两者均无 TLS 配置——即单测故意未配——仍可保留显式 fallback 或在 `HttpScripting::with_tls` 保证生产中 `http_scripts` 始终带 `OriginTlsConfig`；若构建 TLS 失败则照 `build_rewrite` 记录 `tracing::warn!` 并关闭该代 `http_scripts`）。
- `crates/rurge-dns/src/resolver.rs`：`query_coalesced` 与 `run_script` 均按以下模式重构：
  - `if opts.bypass_cache`：直接执行不碰 map；
  - 否则 `loop`：单次 `lock` 下 `match map.entry(key.clone()) { Entry::Occupied(e) => { let rx = e.get().subscribe(); drop(map); ... }, Entry::Vacant(e) => { let (tx, _keep) = watch::channel(None); e.insert(tx); drop(map); ... } }`。
- `crates/rurge-engine/src/runtime.rs`：
  - 在 `build_stack_with_scripts` 之前建 `hooks = Arc::new(ScriptHooks::new(&config, opts.shared.scripts.clone(), opts.shared.scripting_on.clone()))`；
  - 传入 `build_stack_with_scripts(&config, &opts.stack, Some(hooks.clone()))`（保持 `build_stack` / `build_stack_with` 为 `scripts: None`，离线命令 `rurge rule match` / `rurge dns lookup` 与既有 16 处 `StackOptions` 字面量零破坏！）；
  - `RuleEngine::build_with_registry(...).with_network(...).with_scripts(hooks.clone())`；
  - `register_scripts` 之后立即 `hooks.set_remote_scripts(remote_scripts.clone())`；
  - 仅在 `mitm` / `rewrite` / `config.scripts` 含 `http-*` 之一需要时最多加载一次 `roots`，用它构造 `OriginTlsConfig` 与 `HttpScripting::with_tls` 存入 `Runtime::http_scripts`。
- `crates/rurge-engine/src/http.rs`：`Routed::Go::scripts` 在 `self.engine.scripting_on() && self.engine.shared.scripts.get().is_some() && first.terminal != TerminalKind::Reject` 时给 `rt.http_scripts.clone()`，否则 `None`。

- [ ] **Step 4: 跑测试、循环并发测试 20 次与完整三步门禁**

Run:
- 对 `resolver::tests::script_coalescing_single_lock_and_bypass_cache_does_not_evict_inflight` 与 `resolver::tests::script` 循环跑 20 次全过。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `fmt=0`、`clippy=0`、`98 / ... / 0 / 33`、`unsafe_functions.rs=23`、`sockets.rs=26`、`every_code_is_decided_once` 通过。

- [ ] **Step 5: 本地提交任务 3**

`git commit -F <file>`（`feat(engine): 注入 M3b 脚本宿主、去 X2、单锁在途合并并退役 W0027/W0013 SCRIPT`）。

---

### Task 4: 真实脚本端到端用例与 M3b 收尾文档（设计 13、14.2、18）

**Files:**
- Modify: `crates/rurge-engine/tests/http.rs`
- Modify: `crates/rurge/tests/cli.rs`
- Modify: `docs/api/phase5.md`
- Modify: `docs/surge-compatibility-matrix.md`
- Modify: `docs/acceptance/phase5-manual.md`
- Modify: `docs/testing.md`
- Modify: `docs/requirements.md`
- Modify: `docs/status.md`
- Modify: `CLAUDE.md`
- Modify: `README.md`
- Modify: `README_en.md`

**Interfaces:**
- Consumes: 完整的 `rurge-script`、`rurge-rules`、`rurge-dns`、`rurge-http`、`rurge-engine` 与 `rurge` 可执行文件 M3b 能力。
- Produces: 覆盖设计 13 与总设计 13 第 5 条全部场景的真实 `QuickJs` 端到端用例（`crates/rurge-engine/tests/http.rs` + `crates/rurge/tests/cli.rs`，不新增测试二进制）+ 完整 M3b 收尾文档（9 份）。

- [ ] **Step 1: 在 `crates/rurge-engine/tests/http.rs` 编写引擎级真实 JS 端到端用例**

全部在回环与临时目录内、真实运行 `QuickJs`（调用 `engine.start_scripts(...)` 并以 `engine.stop_scripts().await` 干净收尾）：
1. `m3b_http_request_script_respond_abort_retarget_https_headers_body_and_limits`:
   - `http-request` 直接 `response`（自定义状态/头/正文，不连上游）；
   - `abort`（中止连接、请求记录标 `Failed` 与备注）；
   - `url` 改写至回环 `https://` 上游且 **Profile 不含任何重写节**（证明 `X2` 已消除且 `Host` 保持不变）；
   - 对象头大小写无关修改 + `body` 文本与 `binary-body-mode` `Uint8Array` 改写；
   - 不一致 `Content-Length` 失败就关给 502；
   - `max-size` 超限拒连与 `max-size=-1` 放行；
   - chunked 与 `Expect: 100-continue` 跳过正文而头修改生效；
   - `debug=true` 脚本 `console.log` 18 行在 `recent_requests` 备注中出现 16 行 + `… 2 more lines`。
2. `m3b_http_response_script_body_rewrite_order_gzip_abort_and_h2_empty_body`:
   - `[Body Rewrite]` 先于 `http-response` 脚本运行，脚本看到改写后正文；
   - 上游 `gzip` 压缩应答自动解开供脚本改写，返回后去掉 `Content-Encoding`；
   - `status`/`headers`/`body` 改写与 `abort`；
   - `requires-body=false` 的 `http-response` 脚本交回 `body` 时中止连接；
   - HTTP/2 经 MITM 的 `204 No Content` 无正文应答同时命中 `[Body Rewrite]` 与 `http-response` 脚本不挂死、不报错（总设计 13 第 5 条）。
3. `m3b_rule_and_dns_scripts_with_cache_requires_resolve_and_reentrancy_guard`:
   - `SCRIPT` 规则带 `requires-resolve` 读 `$request.dnsResult` 并按规则命中切换策略；
   - 一次求值中同名 `SCRIPT` 规则出现两次仅运行一次（用 `$persistentStore` 计数验证）；
   - `[Host] script:` 返回带 `ttl` 地址进缓存（`GET /v1/dns` / `resolver.cache_snapshot()` 显示 `source == "script:<name>"` 且二次解析命中缓存不再运行脚本）、不带 `ttl` 每次运行、返回 `{}` 回退标准解析；
   - 在 `--script-concurrency=1`（并发度 1）下通过 `EngineScriptHost::http_request` 触发路由与解析，验证 `IN_SCRIPT_HTTP` 跳过 `SCRIPT` 与 `[Host] script:` 绝不死锁。

- [ ] **Step 2: 在 `crates/rurge/tests/cli.rs` 编写真实守护进程与离线命令端到端用例**

新增 `daemon_runs_http_rule_and_dns_scripts_and_offline_cli_behaviors`：
1. `rurge check` 检查含 `SCRIPT` 规则、`[Host] script:`、`http-request`、`http-response` 的配置，断言退出码 0 且输出不含 `W0013` 与 `W0027`；
2. `rurge rule match --explain` 对 `SCRIPT` 规则输出 `SCRIPT rules run only in the rurge daemon; treated as no match`；
3. `rurge dns lookup --trace` 对 `[Host] script:` 输出 ``[Host] `...`: scripts run only in the rurge daemon; resolved without the script`` 并回退标准解析；
4. 启动真实 `rurge run` 守护进程（回环 HTTP 监听 + `http-api` + 回环上游），通过代理发请求同时经由 `[Host] script:`（返回 `127.0.0.1` + `ttl`）、`SCRIPT` 规则、`http-request`（改头、带 `argument=S3CR3T`）与 `http-response`（改正文与响应头）；断言客户端收到改写后的应答、`GET /v1/requests/recent` 含脚本备注、`GET /v1/dns` 含 `script:<name>`、`GET /v1/scripting` 各项 `"runs"` 含 `"done": 1`，检查全部按日轮转 `rurge.log*`、API 响应与进程 `stdout`/`stderr` 均不含 `S3CR3T`，最后 `POST /v1/stop` 退出码 0。

- [ ] **Step 3: 跑端到端用例（循环 20 次验证稳定）与完整三步门禁，并提交代码**

Run:
- 端到端新用例循环跑 20 次确认零抖动。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ 记录最终 4 个数（`98 / <N> / 0 / 33`），核对 `Cargo.lock=525`、`unsafe_functions.rs=23`、`sockets.rs=26`。
- 本地提交测试代码：`git commit -F <file>`（`test(engine,cli): 新增 M3b 真实脚本引擎与守护进程端到端用例`）。

- [ ] **Step 4: 撰写 M3b 收尾文档并做 UTF-8 卫生与兼容清单复核**

逐份更新 9 份文档（严守历史段落不篡改、由后写段落订正；零弯引号、零控制字符、零相对时间词、零本机账户名）：
- `docs/api/phase5.md`：新增「M3b 挂接上引擎（2026-12-17）」一节，补齐 M3a 延后的全部固定备注与 DEBUG 日志原文（N1 ～ N7、D1、Q1 ～ Q13、W1 ～ W10、A1 ～ A6、Y1、X1、X3，去掉 X2）、`GET /v1/dns` 的 `script:<name>` 条目、离线 `rule match` / `dns lookup` 说明、`W0013` 移除 `SCRIPT` 与 `W0027` 退役、`IN_SCRIPT_HTTP` 防递归说明，并照实写明 M4b 与手工验收未做、M3b 提交仅在本地分支 `phase5-m3b` 尚未经 CI 验证。
- `docs/surge-compatibility-matrix.md`：更新第 5 行文首进度与设计第 18 节指定的第 3/6/7/8 节相关行备注（L265、L280、L294、L544、L576、L577、L703、L704、L705、L706 对应行）；**不改状态标记、不增删行**，总行数维持 960、表项维持 589、附录五个数不变。
- `docs/acceptance/phase5-manual.md`：追加 `M3/1` ～ `M3/6` 六项真机手工验收项（真浏览器经 MITM 跑 `http-request` 与 `http-response`、含 `binary-body-mode` 与 `debug=true`；`SCRIPT` 规则 `requires-resolve` 与 `processPath`；`[Host] script:` 与 `GET /v1/dns` / `flush`；离线 `rule match` / `dns lookup` 与 `rurge check`）。
- `docs/testing.md`：补 M3b 过滤词（`value::tests`、`convert::tests`、`script_hooks::tests`、`m3b_`、`daemon_runs_http_rule_and_dns_scripts`）。
- `docs/requirements.md`（阶段 5 状态追加 M3b 行）、`docs/status.md`（新增阶段 5 / M3b 一节，含逐任务提交、单机门禁四数、未做边界与交接事项）、`CLAUDE.md`（更新「现在在哪里」阶段 5 一条）、`README.md` 与 `README_en.md`（对齐 M3b 完成状态，明确现在 `cron`、三种 `event`、`http-request`、`http-response`、`SCRIPT` 规则与 `[Host] script:` 均会真实运行，M4b 全局与 WebAPI JS 绑定及 `notification` 分派、阶段 6 `generic`、CI 验证与手工验收仍待做）。

- [ ] **Step 5: 复核卫生检查并本地提交收尾文档**

核对 `curly=0 ctrl=0 user=0 rel=0`、兼容清单 `960` 行且 5 类状态标记零增量；本地提交：`git commit -F <file>`（`docs: 阶段 5 / M3b 收尾（API 参考、兼容性清单、手工清单、测试、状态与 README）`）。

---

## 计划期决定

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| P1 | 引擎宿主命名与模块 | M4a 已占用 `rurge_script::host::ScriptHost` 与 `rurge_engine::script_host::EngineScriptHost`；M3b 每代挂接宿主命名为 `rurge_engine::script_hooks::ScriptHooks`（放在新文件 `crates/rurge-engine/src/script_hooks.rs`），避免重名 |
| P2 | `rurge-script` 字节类型 | 在 `crates/rurge-script/Cargo.toml` 加入 `bytes.workspace = true`（`bytes 1.12.1` 已在 `Cargo.lock` 中，零新增包，包数维持 525），使 `Value::Bytes(bytes::Bytes)` 与 `rurge-http` 零拷贝衔接 |
| P3 | 首代注入时序与 `scripting_on` 位置 | `Runtime::build` 早于 `Engine::new` 与 `Engine::start_scripts`；将 `scripting_on: Arc<AtomicBool>` 迁至 `EngineShared`（缺省 `true`），`ScriptHooks` 持有 `EngineShared::{scripts, scripting_on}` 与 `OnceLock<HashMap<String, RemoteScript>>`，首代构建完成后在 `start_scripts` 后自动生效且跨 `set_scripting`/`restore_switches` 动态同步；离线命令经 `build_stack`（`scripts: None`）不注入 |
| P4 | `Answered<A>` 的溢出日志计数与防二次截断 | `rurge_http::scripts::Answered<A>` 增加 `pub dropped: usize`，使 `Report::log` 仅以 O(1) 内存保存前 16 行与溢出数；`rurge-http` 的 `note_log` 合并 `dropped + lines.count()`，且 `cut()` 对已截断至 `<= LOG_LINE_MAX + CUT.len()` 并以 `CUT` 结尾的行不再二次截断 |
| P5 | `$done` 转换与中断处理器隔离 | `RunState` 新增 `done_entered: Rc<Cell<bool>>`；`$done` 在 `done` 仍为 `false` 时转换值（使私有 JS 辅助闭包不被 `done` 提前打断、且重入 `$done` 成为空操作），转换遇 OOM/超时/取消传出致死错误，转换完成后才置 `done = true` |
| P6 | `X2` 移除与无重写节 HTTPS 目标 | 在 `rurge_http::scripts` 抽出 `OriginTlsConfig` 挂到 `HttpScripting`，`Runtime::build` 最多加载一次 `roots` 同时供给 `mitm`/`rewrite`/`http_scripts`，彻底移除 `X2`（关闭 M3a 延后第 1 行） |
| P7 | `Resolver` 单锁在途合并 | 将 `Resolver::{query_coalesced, run_script}` 均改为单次持锁 `HashMap::entry` 原子检查与登记，且 `bypass_cache` 跳过在途表不读不写（关闭 M3a 延后第 3 行） |
| P8 | `$httpClient` 递归防护接线 | `ScriptHooks` 的 `RuleScripts::run` 与 `DnsScripts::run` 入口先查 `crate::script_host::in_script_http()`，为真时按 M4 设计 7.4 立即返回 `"skipped inside script request"`，并去掉 `in_script_http()` 上的 `#[allow(dead_code)]` |

---

## 执行期修正记录

| # | 日期 | 阶段/任务 | 事项 | 决定与依据 |
| - | ---- | --------- | ---- | ---------- |
| 1 | 2026-12-17 | 阶段 5 / M3b 任务 0（`6136bf2`） | `rurge-script` 互换值 `Value`、`Input` 扩展与 `Report` | 在 `crates/rurge-script/Cargo.toml` 接入工作区已有依赖 `bytes.workspace = true`（`Cargo.lock` 保持 525 包、零新第三方包）；新增 `value.rs`（7 变体 `Value`、`MAX_VALUE_DEPTH = 32`、脱敏 `Debug`、latin1 编解码）、抽出 `logs::{CUT, truncate_record}`、`engine.rs` 扩 6 变体 `Input` 与 `Lines`/`Report`/`ScriptJob.report`。单机全量三步门禁 `98 / 5907 / 0 / 33`（`fmt=0`、`clippy=0`、`unsafe_functions.rs=23`、`sockets.rs=26`）。 |
| 2 | 2026-12-18 | 阶段 5 / M3b 任务 1（`7feb613`） | 私有 JS 互换闭包、头 `Proxy`、`$done` 采集与 QuickJS-NG 边界加固 | `convert.rs` 落地不挂 `globalThis` 的私有辅助闭包与 8192 字节分块无 `unsafe` latin1 往返；按 QuickJS-NG 实测加固边界：`array_len` 安全读长度、检测已 detached 的 `ArrayBuffer`（容错 `TypeError` 判定）、关键内建调用统一经 `Reflect.apply`、`PersistentHelpers` 在 `ctx.with` 内配 Drop 守卫统一清理、`decode_latin1` 按精确容量分配。`done_conversion_respects_first_call_reentrancy_and_fatal_interrupts` 循环 `20/20`，单机全量三步门禁 `98 / 5913 / 0 / 33`。 |
| 3 | 2026-12-18 | 阶段 5 / M3b 任务 2（`0c9adad`） | `ScriptHooks` 四类挂接实现与 `Answered::dropped` 防二次截断 | `resolve_script_text_from` 改收 `&BTreeMap` 以直接匹配 `Config` 侧脚本表；`rurge-http` 的 `Answered<A>` 新增 `pub dropped: usize`，`note_log` 合并溢出计数且 `cut()` 对已截断至 `<= LOG_LINE_MAX + CUT.len()` 并以 `CUT` 结尾的行不再二次截断；`ScriptHooks` 入口先检 `in_script_http()`。单机全量三步门禁 `98 / 5918 / 0 / 33`（全量测试期间 `rewrite` 测试二进制出现 1 次终端管控软件偶发 `STATUS_HEAP_CORRUPTION`，单独重跑该二进制 `52/52` 全过；`script_hooks::tests` 循环 `20/20`）。 |
| 4 | 2026-12-18 | 阶段 5 / M3b 任务 3（`5965c45`） | 守护进程首代/重载注入、去 `X2`、单锁在途合并与 `W0027`/`W0013` 清理 | `EngineShared` 持 `scripting_on: Arc<AtomicBool>` 解决首代 `Runtime::build` 早于 `start_scripts` 的时序约束；`rurge-http::scripts::OriginTlsConfig` 彻底移除 `X2`（关闭 M3a 延后第 1 行）；`Resolver::{query_coalesced, run_script}` 均重构为单锁 `HashMap::entry` 且 `bypass_cache` 跳过在途表（关闭 M3a 延后第 3 行）；`W0027` 退役、`W0013` 移除 `"SCRIPT"`。相关并发测试循环 `20/20`，单机全量三步门禁 `98 / 5923 / 0 / 33`。 |
| 5 | 2026-12-18 | 阶段 5 / M3b 任务 4（`8cab3c8`、`8dc8e10`、`bfe6a4d`） | 真实脚本 E2E 暴露 `decision.notes` 漏接、收尾文档与评审第 1 轮修正 | 编写真实 `SCRIPT` 规则 E2E 时发现并修复 `crates/rurge-engine/src/engine.rs` 的 `Engine::choose_policy_with` 未转发 `decision.notes` 到 `handle.add_note`（+5 行）；4 条新端到端用例循环 `20/20`，单机全量三步门禁 `98 / 5927 / 0 / 33`；收尾文档（`8dc8e10`）实作日期为 `2026-12-18`（计划 Step 4 原草稿写作 `2026-12-17`）；评审修正第 1 轮（`bfe6a4d`）收紧 `raw_http_exchange` 超时 `unwrap` 断言并修 3 处文档细节。 |
| 6 | 2026-12-18 | 阶段 5 / M3b 终审修正波（`e44f240` + 本终审文档同步提交） | 终审 4 项代码/测试修正与计划账本/索引/状态同步 | `crates/rurge-script/src/convert.rs` 的 `wrapHeaders` Proxy 处理器改为无原型对象 `_ObjectCreate(null)` 并新增原型污染单测、`done_getter_cancel` 将 `console.log('ready')` 移入 `get hang()` 内严格证明 `$done` 转换进行中触发 `runner.close()`；`crates/rurge-dns/src/resolver.rs` 新增多线程多等待者领跑取消接管单测 `script_multiple_waiters_coalesce_after_cancelled_first`；`crates/rurge-engine/src/script_hooks.rs` 抽出 `parse_optional_dns_ttl` 去重。稳定性循环 `done_conversion_respects_first_call_reentrancy_and_fatal_interrupts` `20/20`、`resolver::tests::script`（15 条用例）`20/20`；在 `e44f240` 上新跑单机全量三步门禁 `98 / 5929 / 0 / 33`（`fmt=0`、`clippy=0`、`Cargo.lock=525`、`unsafe_functions.rs=23`、`sockets.rs=26`）；随后纯文档提交同步本表、`docs/README.md` 与 `docs/status.md`。 |

---

## 延后事项

| 行 | 来自 | 内容 | 去向 |
| -- | ---- | ---- | ---- |
| 1 | 任务 0 评审（轻微） | `Report::fmt` 中 `try_lock` 争用回退显示 `"<locked>"` 分支未设专门并发单元测试（逻辑简明、风险低） | 下次动到时 / 低优先级 |
| 2 | 任务 1 评审（轻微） | `$done` 值物化遇到稀疏数组或共享引用 DAG 时的宿主堆放大（符合 M3 设计第 10.1 节"大小不另设上限"，受 QuickJS 内存上限与每 256 步中断检查约束） | M4b / 加固阶段评估 |
| 3 | 终审发现 #6 | 在 `--script-concurrency 1` 下，若外部请求先在 `Resolver::run_script` 的 `script_inflight` 为同一 `(script, domain)` 登记排队，而唯一活跃工作线程中的 `$httpClient`（`bypass_cache == false`）又解析同一域名，`$httpClient` 会命中已有在途表并在 `watch` 上等待直至 `deadline` 才返回，而非直接落入 `ScriptHooks::run` 的 `in_script_http()` 快速跳过（受 M4 设计第 7.4 节将 `IN_SCRIPT_HTTP` 留在 `rurge-engine`、不引入 `rurge-dns` 的边界约束） | M4b / 加固阶段评估 |
