# 阶段 5 / M2b「脚本引擎与运行」实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在项目所有者批准阶段 5 总设计 Q1 后，引入 `rquickjs` `0.14.0`（QuickJS-NG）完成 M2 的 JavaScript 引擎执行者、M2 全局 API 与事件/定时输入、引擎与守护进程接线及端到端验证，使 `cron` 与 `event`（`engine-started`、`profile-reloaded`、`network-changed`）脚本首次真实运行。

**Architecture:** `rurge-script` 新增 `engine`（`QuickJs` 实现 `Executor<ScriptJob>`、事件循环与定时器）和 `globals`（M2 全局对象与 `$cronexp` / `$event` 绑定），并由 `rurge-script::schedule` 提供本机墙上时钟的 cron 驱动辅助，保持 `rurge-engine` 不直接依赖 `chrono`；`rurge-engine` 在 `EngineShared` 上以 `OnceLock` 持有进程级 `ScriptRuntime`（仅在 `Engine::start_scripts` 时起工作线程，不给非脚本测试引入额外系统线程），经 `watch` 通道随 `swap_runtime` 原子切换 cron 时间表并在 `GET /v1/scripting` 返回每条脚本的 `runs` 计数；`rurge` 接入 `--script-concurrency` / `--script-memory-limit`、版本映射表、三类事件触发与停机收尾。

**Tech Stack:** Rust 2024 / MSRV 1.89，`rquickjs = "0.14.0"`（缺省特性，MIT，经 `cc` 编译随包附带的 QuickJS-NG C 源码），以及锁文件已有依赖 `chrono`、`ring`、`tokio`、`serde_json`、`tracing`、`clap`。

**Spec:**
- M2 细化设计：`docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`（正文第 1.3、5.3、5.4、6.1、6.2、7 ～ 11、13 ～ 15、17 节，以及第 20、21 节订正；与本计划「计划期决定」不一致处以本计划为准）
- 阶段 5 总设计：`docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md`（第 3、7、8.5 ～ 8.7、9.1 ～ 9.4、10、12、13、16 节，以及第 18 节订正）
- 前向兼容接口参照：`docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md` 第 10.2 节（`Outcome` 不带结果，M3b 经 `ScriptJob::report` 交回）与 `docs/superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md` 第 10 节（M4b 接入 `ScriptHost` 与事件循环异步收件箱）
- 仓库规矩：`CLAUDE.md`「必须遵守的规矩」「测试约定」「这台开发机」

---

## Global Constraints

- **依赖与 Q1 边界**：仅在任务 0 向根 `Cargo.toml` 的 `[workspace.dependencies]` 与 `crates/rurge-script/Cargo.toml` 加入 `rquickjs = "0.14.0"`（**仅缺省特性**），并在任务 3 向 `crates/rurge/Cargo.toml` 加入 `rurge-script.workspace = true`。`Cargo.lock` 只允许新增 `rquickjs`、`rquickjs-core`、`rquickjs-sys` 三个 MIT 包（`521 -> 524`），不得修改任何已有共用依赖的 `features`；若 `rquickjs-sys/build.rs` 下载外部文件、引入预期外的包、编译失败或五条冒烟有一条不过，**立刻停下汇报项目所有者**，不得自行换引擎或放宽硬要求。
- **不变量**：`crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 维持 **23** 项（零新增 `#[allow(unsafe_code)]`，工作区全量维持 `unsafe_code = "forbid"`）；`crates/rurge/tests/sockets.rs` 的 `LISTED` 维持 **26** 行（M2b 零新增自建套接字）。
- **依赖方向**：`rurge-config` 与 `rurge-platform` 不依赖任何工作区 crate；`rurge-script` 只依赖 `rurge-config`；`rurge-engine` 不直接依赖 `chrono`；`rurge-api` 只依赖 `rurge-engine` 与 `rurge-config`。
- **凭据与日志**：`argument`、URL 查询串、`$persistentStore` 键值与脚本日志正文绝不进入 rurge 日志、`Debug`、`GET /v1/scripting` 与诊断；凭据测试统一使用标记 `S3CR3T`。
- **测试约定**：测试全部在回环与临时目录内完成，测试脚本为测试自写、不抄社区代码；计时/并发/取消新用例提交前单独循环跑 20 次以上；新增 `crates/rurge-script/tests/smoke.rs` 使全工作区测试结果行数由 **97** 变为 **98**，忽略数维持 **33**。
- **门禁与开发机**：每个代码任务结束跑完整三步门禁（先核对 D 盘剩余空间不少于 15 GiB）：`$env:RUSTFMT` 指到 gnu 工具链同版本 `rustfmt.exe` 跑 `cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test -j 4 --workspace --no-fail-fast`（不用 `-p`、不用 `--release`）；遇终端管控软件导致的偶发 `STATUS_HEAP_CORRUPTION` 仅单独重跑该二进制并照实记录。
- **文本卫生与提交**：代码注释、日志、错误消息与断言一律英文；文档与提交标题用中文；禁用弯引号与控制字符；只在本地 `phase5-m2b` 分支提交，通过 `git commit -F <file>` 提交、不带 `Co-Authored-By`、**绝不 push / amend / rebase / reset**。

---

## Review Focus

以下五类设计隐含但容易在真实使用中咬到用户的边界条件，必须在对应任务的用例中钉死：

1. **`$done()` 之后紧跟死循环或重复调用 `$done()`（任务 1、2）**：脚本调用 `$done()` 后若同步代码继续执行 `while (true) {}` 或将其包在 `try { $done(); } catch {}` 中，打断回调因已调过 `$done` 立即返回真，QuickJS 不可捕获地退出且结局判为 `Outcome::Done` 而非 `Timeout`；二次调用 `$done()` 为无副作用空操作。
2. **定时器同 tick 互相取消与边界参数（任务 1、2）**：同一事件循环时刻有两个定时器到期，第一个回调里 `clearTimeout(id2)` 时第二个不得执行；挂满 64 个定时器后第一个到期触发时槽位先释放，回调内新建定时器不误抛 `Error`；第 65 个挂起定时器抛 `Error`；非函数回调抛 `TypeError`；`NaN` / `-1` / `Infinity` / `-Infinity` 的 `delay` 当 `0`，`86400001` 抛 `RangeError`；`clearTimeout` 对未知或非数字参数静默忽略。
3. **`console.log` 非常规值格式化与 OOM / 打断异常不误吞（任务 1、2）**：循环引用对象、`BigInt(42)`、`undefined`、`Symbol("x")`、函数与 `Object.create(null)` 传给 `console.log` 时均安全写入日志行不崩溃；但在 `console.log` 或用户代码触发 OOM 或打断时，异常不被回退逻辑吞掉，准确归类为 `Outcome::OutOfMemory` / `Outcome::Timeout` / `Outcome::Cancelled`。
4. **未启用脚本子系统的引擎零额外线程，且 `debug=true` 热重读覆盖全部缺失情形（任务 1、3）**：`Engine::new` 不起脚本工作线程，仅 `Engine::start_scripts` 启动工作线程与 cron 任务；`debug=true` 本地脚本载入时有效、运行前被删除/改成目录/超 16 MiB/写入非法 UTF-8 时当次结为 `Outcome::Missing` 且不回退旧缓存，恢复合法文件后下一次运行立刻生效。
5. **并发重载切换 cron 与停机期间打断在途脚本不卡死 tokio 运行时（任务 3、4）**：`Engine::swap_runtime` 换代后旧 cron 不再触发、新 cron 从换代时刻起重算；守护进程停机时先取消 cron 驱动，再在 `spawn_blocking` 中调用 `runner.close(Duration::from_secs(2))`，在途死循环脚本在 2 秒内被打断结为 `Cancelled`、队列中项结为 `Cancelled`，不阻塞 tokio 线程且全程不泄漏凭据 `S3CR3T`。

---

## File Structure

| 文件 | 变更 | 任务 | 职责 |
| ---- | ---- | ---- | ---- |
| `Cargo.toml` | 修改 | 0 | `[workspace.dependencies]` 增加 `rquickjs = "0.14.0"`（缺省特性） |
| `crates/rurge-script/Cargo.toml` | 修改 | 0 | `[dependencies]` 增加 `rquickjs.workspace = true` |
| `Cargo.lock` | 修改 | 0 | 仅新增 `rquickjs`、`rquickjs-core`、`rquickjs-sys` 三个包（`521 -> 524`） |
| `crates/rurge-script/tests/smoke.rs` | 新建 | 0 | 五条硬要求冒烟测试（8 MiB 栈线程）与 OOM / 中断 / Promise 拒绝探测 |
| `crates/rurge-config/src/script.rs` | 修改 | 1 | 公开 `pub fn read_local` 与 `ScriptText::as_arc` 供 `debug=true` 重读复用 |
| `crates/rurge-script/src/runner.rs` | 修改 | 1 | `RunControl` 增加 `pub fn cancelled(&self) -> bool` 区分 `Cancelled` 与 `Timeout` |
| `crates/rurge-script/src/engine.rs` | 新建 | 1, 2 | `Environment`、`Input`、`ScriptJob`、`QuickJs`（`Executor<ScriptJob>`）、定时器表与事件循环、异常/OOM/打断归类与 1 MiB 编译耗时测量 |
| `crates/rurge-script/src/globals.rs` | 新建 | 2 | M2 全局对象（`$environment`、`$script`、`$argument`、`$done`、`console.log`、`setTimeout`/`clearTimeout`、`$persistentStore`）与 `$cronexp`/`$event` 绑定 |
| `crates/rurge-script/src/lib.rs` | 修改 | 1, 2 | 导出 `pub mod engine;` 与内部 `mod globals;`、更新模块注释 |
| `crates/rurge/src/capabilities.rs` | 修改 | 2 | `SurgeVersion` 表与 `surge_version_for(CORE_VERSION)`（`22 -> ("5.7.0", "5007000")`）及缺失守护测试 |
| `crates/rurge-script/src/schedule.rs` | 修改 | 3 | 新增 `CronDriver` / `run_cron_driver` 本机墙上时钟 tokio 驱动（睡 `min(next_wake, 60s)`、watch 换代、`late` 与无 9 年触发 DEBUG 日志） |
| `crates/rurge-engine/src/scripting.rs` | 修改 | 3 | `ScriptOptions`、`ScriptRuntime`、`ScriptStatus.runs`、`Engine::start_scripts` / `stop_scripts` / `fire_script_event` / `submit_cron` 与脚本正文解析 |
| `crates/rurge-engine/src/shared.rs` | 修改 | 3 | `EngineShared` 持有 `Arc<OnceLock<Arc<ScriptRuntime>>>` 跨重载共享运行器与计数 |
| `crates/rurge-engine/src/engine.rs`、`reload.rs`、`lib.rs` | 修改 | 3 | `network_changed` 触发 `NetworkChanged`、`swap_runtime` 推送新 cron 列表、导出 `ScriptOptions` |
| `crates/rurge-api/src/routes/misc.rs`、`tests/api.rs` | 修改 | 3 | `GET /v1/scripting` 每项输出 `"runs"` 计数对象并更新对应 API 测试 |
| `crates/rurge/Cargo.toml`、`src/cli/run.rs` | 修改 | 3 | 引入 `rurge-script`；新增 `--script-concurrency` / `--script-memory-limit`；启动 `start_scripts`、触发 `engine-started` / `profile-reloaded`、停机 `stop_scripts` |
| `crates/rurge/tests/cli.rs` | 修改 | 4 | 真实守护进程端到端集成测试（三类事件、每秒 cron、`debug` 重读、`runs`、脱敏、参数校验、优雅停止） |
| `docs/api/phase5.md`、`docs/surge-compatibility-matrix.md`、`docs/acceptance/phase5-manual.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md` | 修改 | 4 | M2b 收尾文档与阶段 5 手工验收清单新增 M2b 项 |

---

### Task 0: 依赖接线与 `rquickjs 0.14.0` 五条硬要求冒烟（设计 11.1）

**Files:**
- Modify: `Cargo.toml:125-130`
- Modify: `crates/rurge-script/Cargo.toml:10-21`
- Modify: `Cargo.lock`
- Create: `crates/rurge-script/tests/smoke.rs`

**Interfaces:**
- Produces: workspace 级 `rquickjs = "0.14.0"` 依赖、经过 MSVC 实测验证的 5 条冒烟用例、确认后的 `rquickjs` 0.14.0 OOM/中断/栈溢出/Promise 拒绝回调实况（写入本计划「执行期修正记录」供任务 1 使用）。

- [ ] **Step 1: 核对 D 盘空间并配置依赖**

在根 `Cargo.toml` 的 `[workspace.dependencies]` 末尾加：
```toml
# scripts (phase 5 M2b): embedded QuickJS-NG engine (default features only, MIT)
rquickjs = "0.14.0"
```
在 `crates/rurge-script/Cargo.toml` 的 `[dependencies]` 加 `rquickjs.workspace = true`。

- [ ] **Step 2: 拉取依赖并审计 `Cargo.lock` 与 `rquickjs-sys/build.rs`**

Run: `cargo fetch`（或 `cargo metadata --format-version 1`）并运行审计脚本核对：
1. `Cargo.lock` 的 `[[package]]` 仅新增 `rquickjs`、`rquickjs-core`、`rquickjs-sys`（总数 `521 -> 524`，许可均为 MIT），未改任何已有共用依赖的 `features`。
2. 直接阅读本地 cargo registry 源码中 `rquickjs-sys-0.14.0/build.rs`，确认只通过 `cc` 编译随包附带的 C 源，无任何网络下载。
3. 同时查阅 `rquickjs-core-0.14.0` 中 `Runtime` 的公开 API（确认 `set_memory_limit`、`set_max_stack_size`、`set_interrupt_handler`、`set_host_promise_rejection_tracker` 是否存在及精确签名）。

若以上任一项不满足：立刻停止并向项目所有者汇报，不继续后续步骤。

- [ ] **Step 3: 编写 `crates/rurge-script/tests/smoke.rs` 五条硬要求用例**

每条用例都在 `std::thread::Builder::new().stack_size(8 * 1024 * 1024)` 线程上执行：
1. `language_features_work`: 验证 `?.`、`??`、`BigInt(2) ** 64n`、`Promise.allSettled`、`globalThis`、`String.prototype.matchAll`、`async`/`await` 全部按预期求值并驱动 job queue 完成。
2. `interrupt_stops_plain_and_try_catch_infinite_loops`: 验证 `while (true) {}` 与 `try { while (true) {} } catch (e) {}` 在打断回调（约 20 ms 后返回 `true`）触发后均迅速结束、脚本无法捕获，并记录实际错误形状。
3. `memory_limit_stops_allocation_without_crashing`: `set_memory_limit(16 * 1024 * 1024)` 下分配 64 MiB（如 `new Uint8Array(64 * 1024 * 1024)` 与字符串增长循环），验证以 `out of memory` 失败且进程不崩溃，记录实际 `rquickjs::Error` 与 `ctx.catch()` 文本。
4. `stack_limit_turns_infinite_recursion_into_catchable_error`: `set_max_stack_size(1024 * 1024)` 下 `try { (function f() { return f(); })(); } catch (e) { e.name }` 被脚本捕获且返回 `"InternalError"`，进程不崩溃。
5. `promise_rejection_tracker_probe`: 核对 `rquickjs 0.14.0` 是否暴露 unhandled promise rejection tracker（有则验证未捕获拒绝触发回调且不中止运行；无则在计划「执行期修正记录」记明）。

- [ ] **Step 4: 运行冒烟测试与全量门禁**

Run:
- `cargo test --workspace --test smoke` → Expected: 全部通过（0 failed）。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `fmt=0`、`clippy=0`、`98 / 5874+ / 0 / 33`（`unsafe_functions.rs` 23、`sockets.rs` 26）。

- [ ] **Step 5: 在本地提交任务 0 并记入修正记录**

将 `Cargo.lock` 变更明细、`rquickjs-sys/build.rs` 核查结论及 OOM/中断/rejection tracker 实测结论记入本计划「执行期修正记录」，用 `git commit -F <file>` 在 `phase5-m2b` 分支本地提交（`feat(script): 引入 rquickjs 0.14.0 并通过五条硬要求冒烟`）。

---

### Task 1: `QuickJs` 执行者、定时器与事件循环（设计 11.2）

**Files:**
- Modify: `crates/rurge-config/src/script.rs:338-355,448-467`
- Modify: `crates/rurge-script/src/runner.rs:345-378`
- Create: `crates/rurge-script/src/engine.rs`
- Modify: `crates/rurge-script/src/lib.rs`

**Interfaces:**
- Consumes: `rurge_config::script::{Script, ScriptSource, ScriptText, read_local}`、`crate::logs::Logs`、`crate::store::Store`、`crate::runner::{Executor, Outcome, RunControl}`。
- Produces:
  - `rurge_config::script::read_local(path: &Path) -> Result<ScriptText, Missing>`、`ScriptText::as_arc(&self) -> &Arc<str>`
  - `rurge_script::runner::RunControl::cancelled(&self) -> bool`
  - `rurge_script::engine::{Environment, Input, ScriptJob, QuickJs, JS_STACK_LIMIT, MAX_TIMERS, MAX_TIMER_DELAY_MS}`:
    - `Environment { pub system: String, pub surge_version: String, pub surge_build: String, pub language: String, pub device_model: String }`
    - `Input::Cron { cronexp: String } | Input::Event { name: String }`
    - `ScriptJob { pub script: Arc<Script>, pub text: Option<Arc<str>>, pub input: Input }`
    - `QuickJs::new(store: Arc<Store>, logs: Arc<Logs>, env: Environment, memory_limit: usize) -> QuickJs`
    - `impl Executor<ScriptJob> for QuickJs`
    - 内部暴露给任务 2 `globals.rs` 的运行状态 `RunState`（`done: Arc<AtomicBool>`、`timers: Rc<RefCell<TimerTable>>`、`session_id: String`、`start_time_secs: f64`、`script: Arc<Script>`、`store: Arc<Store>`、`logs: Arc<Logs>`、`env: Environment`、`ctl: ...`）

- [ ] **Step 1: 先写失败的单元测试（TDD 红）**

在 `crates/rurge-script/src/engine.rs` 末尾 `#[cfg(test)] mod tests` 编写覆盖设计 11.2 与评审要点 1、2、4 的用例：
1. `missing_text_returns_missing_without_creating_runtime`: `text: None` 返回 `Outcome::Missing`。
2. `debug_local_script_rereads_file_and_handles_missing_variants`: `debug=true` 的本地脚本每次运行现读磁盘（修改内容后立刻看到新内容；删除/变目录/超 16 MiB/非 UTF-8 均返回 `Missing` 且不读旧缓存；恢复后再次返回 `Done`）。
3. `done_stops_immediately_even_with_trailing_infinite_loop_and_try_catch`: `$done(); while (true) {}` 与 `try { $done(); while (true) {} } catch {}` 均迅速返回 `Outcome::Done`；连续调用两次 `$done()` 无报错。
4. `no_pending_work_without_done_returns_no_done_immediately`: 空脚本及同步执行完毕且无定时器/Promise 的脚本在数毫秒内返回 `Outcome::NoDone`（不等 `timeout`）。
5. `uncaught_exception_returns_exception_and_writes_message_and_stack_to_log`: 顶层抛 `Error("boom")`、定时器回调抛异常、抛非 Error 值（`throw "plain"`）均返回 `Outcome::Exception`，并验证脚本日志文件中出现 `[{sessionID}]` 前缀、异常消息与栈帧；rurge 引擎日志不含异常消息。
6. `oom_and_stack_overflow_are_classified_correctly`: 小内存上限（如 4 MiB）下大分配返回 `Outcome::OutOfMemory`；深递归未捕获返回 `Outcome::Exception`，被脚本 `try/catch` 捕获并调 `$done()` 返回 `Outcome::Done`。
7. `timeout_and_cancel_interrupt_running_and_waiting_scripts`: `while (true) {}` 超时返回 `Outcome::Timeout`、等待长定时器时超时返回 `Outcome::Timeout`、运行器 `close()` 取消返回 `Outcome::Cancelled`（区分 `ctl.cancelled()` 与 deadline）。
8. `timers_fire_in_order_and_clear_in_same_tick_skips_cancelled`: 两个定时器同 tick 到期按先建先跑；第一个回调里 `clearTimeout(id2)` 后第二个不跑；`setTimeout(fn, delay, a, b)` 传参正确；`Promise` 微任务在每个定时器回调之后全部排空；第 64 个触发释放槽位后回调内可再建新定时器；第 65 个抛 `Error`。
9. `unhandled_promise_rejection_does_not_end_run_before_done`: `Promise.reject(new Error("late"))` 后经 `setTimeout(() => $done(), 10)` 仍以 `Outcome::Done` 结束（若 0.14.0 支持 rejection tracker 则同时断言日志记下原因）；若无后续定时器则以 `Outcome::NoDone` 结束。

- [ ] **Step 2: 跑测试确认先红**

Run: `cargo test --workspace engine::tests` → Expected: FAIL（编译失败或未实现）。

- [ ] **Step 3: 实现 `read_local` / `as_arc`、`RunControl::cancelled` 与 `crates/rurge-script/src/engine.rs`**

要点：
- `JS_STACK_LIMIT = 1024 * 1024`（1 MiB）；`MAX_TIMERS = 64`；`MAX_TIMER_DELAY_MS = 86_400_000.0`。
- `session_id` 用 `ring::rand::SystemRandom` 取 4 字节格式化为 8 位小写十六进制；`start_time_secs` 取 `SystemTime::now().duration_since(UNIX_EPOCH)` 的 `as_secs_f64()`。
- 每次 `QuickJs::run`：
  1. 解析正文：`debug == true` 且为 `ScriptSource::Local { path, .. }` 时现场调 `rurge_config::script::read_local(path)`，失败返 `Outcome::Missing`；否则取 `job.text`，`None` 返 `Outcome::Missing`。
  2. 建 `Runtime::new()`：`set_memory_limit(self.memory_limit)`、`set_max_stack_size(JS_STACK_LIMIT)`、`set_interrupt_handler`（`done.load(Relaxed) || ctl.interrupted()`）；建 `Context::full(&rt)`。
  3. 注册最小运行期原语（任务 1 先装 `$done` / `setTimeout` / `clearTimeout`，任务 2 补齐 `globals.rs` 全部 M2 全局与输入）。
  4. 以 `script.name` 为文件名求值经典脚本；接着跑事件循环：
     - 循环 `while rt.is_job_pending() { rt.execute_pending_job() ... }`（遇到中断/OOM/异常按第 5 步归类）；
     - 若 `done` 为真，返 `Outcome::Done`；
     - 从 `TimerTable` 弹出最早一个 `fire_at <= Instant::now()` 的定时器（一次弹一个、先移出再调用，确保同 tick 被 `clearTimeout` 删掉的不执行，且槽位先释放）；若有则调用之并回到循环头；
     - 若 `TimerTable` 为空（且无挂起 Promise 任务），立刻返 `Outcome::NoDone`；
     - 否则 `ctl.wait(next_fire_at)`；醒来后若 `ctl.cancelled()` 返 `Outcome::Cancelled`，若 `Instant::now() >= ctl.deadline()` 返 `Outcome::Timeout`，否则继续循环。
  5. 错误分类顺序（绝不先在 OOM 的 Context 里分配字符串）：
     - 先判 `done` → `Outcome::Done`；
     - 再判 `ctl.cancelled()` → `Outcome::Cancelled`；
     - 再判 `Instant::now() >= ctl.deadline()` → `Outcome::Timeout`；
     - 再判 `OOM`（按任务 0 实测的 `rquickjs::Error` 与消息判法）→ `Outcome::OutOfMemory`；
     - 其余异常取消息与 `stack` 经 `logs.write(&script.name, &session_id, &text)` 写入脚本日志 → `Outcome::Exception`。
  6. 离开函数时自然 drop `Context` 与 `Runtime`。
- 另写一条单测或基准测量编译 1 MiB 经典脚本的耗时（设计 11.2 末段），将本机读数记入本计划「执行期修正记录」。

- [ ] **Step 4: 跑测试、循环计时测试与全量门禁**

Run:
- `cargo test --workspace engine::tests` → Expected: 全部通过。
- 对 `timeout_and_cancel_interrupt_running_and_waiting_scripts` 与 `timers_fire_in_order_and_clear_in_same_tick_skips_cancelled` 单独循环跑 20 次全过。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `0 / 0 / 98 / ... / 0 / 33`。

- [ ] **Step 5: 本地提交任务 1**

`git commit -F <file>`（`feat(script): 实现 QuickJs 执行者、定时器与事件循环`）。

---

### Task 2: M2 全局对象、输入与版本表（设计 11.3、11.4）

**Files:**
- Create: `crates/rurge-script/src/globals.rs`
- Modify: `crates/rurge-script/src/engine.rs`
- Modify: `crates/rurge-script/src/lib.rs`
- Modify: `crates/rurge/src/capabilities.rs`

**Interfaces:**
- Consumes: `crate::engine::{Environment, Input, RunState}`、`crate::store::{Store, Identity}`、`crate::logs::Logs`、`rurge_config::script::{Script, ScriptSource}`。
- Produces:
  - `rurge_script::globals::install(ctx: &rquickjs::Ctx<'_>, state: &RunState) -> rquickjs::Result<()>`
  - `rurge::capabilities::SurgeVersion { pub version: &'static str, pub build: &'static str }` 与 `pub fn surge_version_for(core_version: u64) -> Option<SurgeVersion>`

- [ ] **Step 1: 先写失败的单元测试（TDD 红）**

在 `crates/rurge-script/src/globals.rs`（经 `QuickJs` 跑真实 JS 脚本）与 `crates/rurge/src/capabilities.rs` 编写用例：
1. `environment_and_script_globals_match_design`: 断言 `$environment` 的 `system`、`surge-version`、`surge-build`（字符串）、`language`、`device-model` 与 `$script` 的 `name`、`type`、`startTime`（数字且靠近当前 UNIX 秒）、`sessionID`（8 位小写十六进制）、`binaryBodyMode === false`。
2. `argument_present_and_absent_and_redaction`: 写了 `argument` 时 `$argument` 为精确字符串（测试含 `S3CR3T` 且断言引擎日志/Debug 不含 `S3CR3T`）；未写时 `typeof $argument === "undefined"`。
3. `forbidden_and_unimplemented_globals_are_undefined`: 断言 `typeof $trigger`、`typeof Egern`、`typeof module`、`typeof $task`、`typeof $loon`、`typeof $rocket`、`typeof $environment["stash-version"]`、`typeof $httpClient`、`typeof $network`、`typeof $utils`、`typeof $surge`、`typeof $notification` 全部为 `"undefined"`。
4. `console_only_exposes_log_and_formats_all_value_kinds`: 断言 `Object.keys(console)` 只有 `["log"]`、`typeof console.error === "undefined"`；验证字符串原样、数字/布尔/对象/数组走 `JSON.stringify`、`undefined` / 函数 / `Symbol("s")` / `BigInt(42)` / 循环引用对象回退 `String(x)`、`Object.create(null)` 回退 `"[unprintable]"`、参数以单空格拼接写入日志文件并带 `[{sessionID}] ` 前缀；超 512 KiB 时由 `Logs` 截断并附 ` [truncated]`。
5. `set_timeout_and_clear_timeout_boundary_inputs`: `setTimeout("1+1", 0)` / `setTimeout(null, 0)` 抛 `TypeError`；`delay` 为 `NaN` / `-5` / `Infinity` / `-Infinity` / `undefined` 均按 `0` 毫秒触发；`86400001` 抛 `RangeError`；`86400000` 被接受并返回正整数 ID；`clearTimeout(undefined)` / `clearTimeout(-1)` / `clearTimeout(999999)` 静默无事。
6. `persistent_store_bindings_enforce_key_and_value_rules`: 写字符串读回一致；省略键（`undefined` 或 `null`）共用 `script-path` 身份；写 `null` 删除；写数字/对象/布尔返回 `false` 不覆盖原值；键为 `""` / `"a/b"` / `"a\\b"` / `"."` / `".."` / 非字符串（如 `123`）时写返回 `false`、读返回 `null`。
7. `cron_and_event_inputs_are_bound_by_input_kind`: `Input::Cron { cronexp }` 设 `$cronexp` 字符串且 `typeof $event === "undefined"`；`Input::Event { name }` 设 `$event = { name, data: {} }` 且 `typeof $cronexp === "undefined"`。
8. `current_core_version_is_in_surge_version_table`（`crates/rurge/src/capabilities.rs`）: 断言 `surge_version_for(CORE_VERSION)` 为 `Some`（`22 -> SurgeVersion { version: "5.7.0", build: "5007000" }`），并验证未知版本返回 `None`。

- [ ] **Step 2: 跑测试确认先红**

Run: `cargo test --workspace globals::tests` 与 `cargo test --workspace capabilities::tests` → Expected: FAIL。

- [ ] **Step 3: 实现 `crates/rurge-script/src/globals.rs` 与 `crates/rurge/src/capabilities.rs`**

要点：
- `$persistentStore` 省略键时的 `script-path` 取 `ScriptSource::Local { written, .. } => written.as_str()`、`ScriptSource::Remote { url, .. } => url.as_str()`（与设计 7.1 一致）。
- `console.log` 格式化优先用 QuickJS 自身的 `JSON.stringify` 与 `String` 构造函数，确保 `BigInt` / 循环对象 / `toJSON()` / `Symbol` 与标准 JS 语义 100% 一致；捕获 `JSON.stringify` / `String` 抛出的普通异常时，必须先检测 `ctl.interrupted()` 与 OOM，绝不吞掉中断或 OOM！
- `setTimeout` 在 Rust 层校验 `fn.is_function()`（否则抛 `TypeError`）、校验 `delay`（`!d.is_finite() || d < 0.0 => 0`，`d > 86_400_000.0 => RangeError`）、校验 `timers.len() >= 64 => Error`，保存回调与 `...args`（使用 `rquickjs::Persistent` 存在 `TimerTable` 中，触发或清理或 drop 时释放）。
- 显式删除 QuickJS `Context::full` 可能自带的无关全局（验证 `console` 替换为仅有 `log` 的对象，并验证不存在 `Egern` / `module` / `$task` / `$loon` / `$rocket`）。

- [ ] **Step 4: 跑测试与全量门禁**

Run: `cargo test --workspace globals::tests`、`cargo test --workspace capabilities::tests` 与完整三步门禁 → Expected: 全部绿。

- [ ] **Step 5: 本地提交任务 2**

`git commit -F <file>`（`feat(script): 实现 M2 全局对象、输入绑定与 CORE_VERSION 版本表`）。

---

### Task 3: 引擎、API 与守护进程接线（设计 10.2、11.5）

**Files:**
- Modify: `crates/rurge-script/src/schedule.rs`
- Modify: `crates/rurge-engine/src/scripting.rs`
- Modify: `crates/rurge-engine/src/shared.rs`
- Modify: `crates/rurge-engine/src/engine.rs`
- Modify: `crates/rurge-engine/src/reload.rs`
- Modify: `crates/rurge-engine/src/lib.rs`
- Modify: `crates/rurge-api/src/routes/misc.rs`
- Modify: `crates/rurge-api/tests/api.rs`
- Modify: `crates/rurge/Cargo.toml`
- Modify: `crates/rurge/src/cli/run.rs`

**Interfaces:**
- Consumes: `rurge_script::engine::{Environment, Input, QuickJs, ScriptJob}`、`rurge_script::runner::{Counts, Runner, Submission}`、`rurge_script::schedule::Schedule`、`rurge_script::{logs::Logs, store::Store}`、`rurge::capabilities::surge_version_for`。
- Produces:
  - `rurge_script::schedule::run_cron_driver<F>(rx: tokio::sync::watch::Receiver<Vec<(Arc<str>, CronSpec)>>, stop: tokio::sync::oneshot::Receiver<()>, on_due: F)`（内部使用 `chrono::Local` 与 `Utc::now()`，只用已有 `tokio`，保持 `rurge-engine` 不依赖 `chrono`、`rurge-script` 不新增 `tokio-util`）
  - `rurge_engine::ScriptOptions { pub data_dir: PathBuf, pub environment: rurge_script::engine::Environment, pub concurrency: NonZeroUsize, pub memory_limit: usize }`
  - `Engine::start_scripts(self: &Arc<Self>, opts: ScriptOptions) -> std::io::Result<()>`
  - `Engine::fire_script_event(&self, event: EventName) -> Vec<rurge_script::runner::RunHandle>`
  - `Engine::stop_scripts(&self)`（async，发 oneshot 停 cron 任务并等待其退出，再在 `spawn_blocking` 中调 `runner.close(Duration::from_secs(2))`）
  - `ScriptStatus.runs: rurge_engine::ScriptCounts`（即 `rurge_script::runner::Counts` 的重导出，保持 `rurge-api` 仍只依赖 `rurge-engine` 与 `rurge-config`）
  - `GET /v1/scripting` 每项新增 `"runs": { "<outcome>": N, ..., "queuedMs": M, "ranMs": K }`
  - `rurge run` 新增 `--script-concurrency <N>`（`RURGE_SCRIPT_CONCURRENCY`，1..=64，缺省 3）与 `--script-memory-limit <SIZE>`（`RURGE_SCRIPT_MEMORY_LIMIT`，`>= 1 MiB`，缺省 `256 MiB`）

- [ ] **Step 1: 先写失败的单元测试（TDD 红）**

1. `crates/rurge-engine/src/scripting.rs`（或 `crates/rurge-engine/tests/` 已有测试文件，不新建测试二进制以维持 98 结果行！）：
   - `engine_new_spawns_no_script_threads_until_start_scripts`（核对不调 `start_scripts` 时 `scripts()` 仍返回 `Counts::default()`）。
   - `engine_fires_events_in_config_order_and_respects_scripting_switch`: `EngineStarted`、`ProfileReloaded`、`NetworkChanged`（由 `engine.network_changed(...)` 触发）均按 `Config::scripts` 次序运行、更新 `$persistentStore` 与 `runs`；`set_scripting(false)` 后提交直接得 `Disabled`。
   - `reload_swaps_cron_schedule_and_keeps_run_counts`: `swap_runtime` 后旧 cron 停止、新 cron 生效，已有脚本名的 `runs` 计数跨重载保留。
   - `remote_script_text_comes_from_resource_manager_with_bom_stripped`: 指向回环 `TestServer` 的 URL 脚本在资源可用后可运行，不可用时为 `Missing`。
   - `stop_scripts_interrupts_running_script_within_two_seconds`: 在途死循环脚本在 `stop_scripts().await` 后迅速以 `Cancelled` 结束，不卡死 tokio 运行时。
2. `crates/rurge-api/tests/api.rs`:
   - 更新 `scripting_lists_the_scripts_in_order` 断言 `"runs": { "queuedMs": 0, "ranMs": 0 }`；
   - 新增 `scripting_reports_run_counts_without_leaking_secrets`：运行一次脚本后 `GET /v1/scripting` 展示 `"done": 1` 与 `"queuedMs"` / `"ranMs"`，未出现的结局键不列出，且不含 `S3CR3T`。
3. `crates/rurge/src/cli/run.rs` 单元测试：
   - `script_concurrency_and_memory_limit_parsers`: 验证 `1`、`3`、`64` 合法，`0`、`65`、非数字拒绝；`1m`、`256m`、`1048576` 合法，`1048575`、`0`、`512k`、坏串拒绝。

- [ ] **Step 2: 跑测试确认先红**

Run: `cargo test --workspace scripting` 与 `cargo test --workspace script_concurrency` → Expected: FAIL。

- [ ] **Step 3: 实现引擎、API 与 CLI 接线**

要点：
- `rurge-script::schedule::run_cron_driver`：
  - 启动时以当前 `rx.borrow().clone()` 建 `Schedule::new(..., Utc::now(), Local)`，对 `next_after` 为 `None` 的项写 DEBUG 日志 `cron script `{name}` has no upcoming run within 9 years`。
  - 循环中：无 `next_wake` 时只等 `&mut stop` 或 `rx.changed()`；有 `next_wake(at)` 时睡 `(at - Utc::now()).to_std().unwrap_or(Duration::ZERO).min(Duration::from_secs(60))`（若 `at > Utc::now()` 且不足 1ms 则睡 1ms 避免忙等）。
  - 醒来调用 `schedule.due(Utc::now())`：对 `due.late` 逐条写 DEBUG `cron script `{name}` skipped: overdue by more than 60 s`；对 `due.run` 逐条调 `on_due(name)`。
  - 收到 `rx.changed()` 时用新列表与当前 `Utc::now()` 重建 `Schedule`；通道关闭或收到 `stop` 时退出。
- `EngineShared` 加 `pub(crate) scripts: Arc<OnceLock<Arc<ScriptRuntime>>>`。
- `Engine::start_scripts(self: &Arc<Self>, opts: ScriptOptions)`：
  - 以 `data_dir.join("scripts/store")` 与 `data_dir.join("scripts/logs")` 打开 `Store` 与 `Logs`，构建 `QuickJs` 与 `Runner::new(opts.concurrency, executor, self.scripting_on.clone())`。
  - 建 `watch::channel(cron_entries(&self.runtime().config))` 与 `oneshot::channel::<()>()`，在 tokio 上 `tokio::spawn` 运行 `run_cron_driver`，回调经 `Weak<Engine>` 调 `engine.submit_cron(&name)`（`runner.submit_exclusive`）。
- `Engine::swap_runtime` 在 `store_runtime` 后若 `scripts` 已启动则向 `watch::Sender` 发送新一代的 cron 列表。
- `Engine::network_changed` 末尾若 `scripts` 已启动则调 `self.fire_script_event(EventName::NetworkChanged)`（不改变 `refresh_network_facts` 的静默语义：隐私地址轮换绝不触发 `network-changed` 脚本！）。
- `crates/rurge-api/src/routes/misc.rs` 的 `script_json` 增加 `"runs"`：含 `status.runs.outcomes` 中所有已发生结局键值对加上 `"queuedMs"` 与 `"ranMs"`。
- `crates/rurge/src/cli/run.rs`：
  - `RunArgs` 加 `script_concurrency: Option<NonZeroUsize>`（1..=64，缺省 3）与 `script_memory_limit: Option<usize>`（`>= 1 MiB`，缺省 `256 MiB`）。
  - 在 `engine.restore_switches(&state.features)` 之后调 `engine.start_scripts(...)`（使用 `capabilities::surge_version_for(CORE_VERSION)` 与 `cli::environment(Platform::current(), CORE_VERSION)` 构造 `rurge_script::engine::Environment`）。
  - 在 `tracing::info!(..., "rurge running")` 之后立刻调 `engine.fire_script_event(EventName::EngineStarted)`。
  - 在 `tracing::info!("profile reloaded")` 之后立刻调 `engine.fire_script_event(EventName::ProfileReloaded)`。
  - 在停机流程监听器 drain 完成之后、`engine.stop_external_programs().await` 之前调 `engine.stop_scripts().await`。

- [ ] **Step 4: 跑测试、循环计时测试与全量门禁**

Run:
- 新计时/重载/停机用例单独循环跑 20 次全过。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ Expected: `0 / 0 / 98 / ... / 0 / 33`，`unsafe_functions.rs` 23、`sockets.rs` 26。

- [ ] **Step 5: 本地提交任务 3**

`git commit -F <file>`（`feat(engine): 接入 QuickJs 运行器、事件、cron 驱动、API 计数与命令行参数`）。

---

### Task 4: 真实守护进程端到端用例与 M2b 收尾文档（设计 14、15.2、19）

**Files:**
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
- Consumes: `rurge` 可执行文件全部 M2b 功能与 `crates/rurge/tests/cli.rs` 的 `rurge_command()` / `rurge_process()`。
- Produces: 覆盖全部 M2b 端到端行为的守护进程集成测试 + 完整 M2b 收尾文档（明确写出：现在 `cron` 与三种 `event` 脚本会真实运行；`http-*` / `rule` / `dns` 挂接在 M3b、`$httpClient` 等全局绑定在 M4b）。

- [ ] **Step 1: 在 `crates/rurge/tests/cli.rs` 编写真实守护进程端到端用例**

全部使用 `rurge_process()` / `rurge_command()`、回环与临时目录，不碰真实网络与系统设置：
1. `daemon_runs_started_reloaded_network_cron_and_debug_scripts`:
   - 起一个带 `http-api`、文件网络后端（`RURGE_NETWORK_BACKEND`）与临时数据目录的 `rurge run`：
     - `on-start`（`event-name=engine-started`）：写 `$persistentStore` 并 `console.log` `$environment` / `$script.type` / `$event.name`；
     - `on-reload`（`event-name=profile-reloaded`、`debug=true`）：读取本地脚本，在首次重载前修改磁盘脚本文件并触发 `POST /v1/profiles/reload`，断言读到修改后的新内容并写入 `$persistentStore`；
     - `on-net`（`event-name=network-changed`）：修改文件网络后端 JSON 的 SSID/网关，断言触发并写入 `$persistentStore`；
     - `tick`（`type=cron, cronexp="* * * * * *"`）：有界轮询等待其运行（最多 5 秒），断言 `$cronexp` 与 `$persistentStore` 生效、脚本日志文件含 `[{sessionID}]` 前缀；
     - 调用 `GET /v1/scripting`，断言各项 `"runs"` 计数大于 0 且无 `argument` / `S3CR3T` 泄漏；
     - 调用 `POST /v1/stop` 优雅退出，验证退出码 0。
2. `script_cli_flags_reject_out_of_range_values`: 用 `rurge_command()` 验证 `--script-concurrency 0`、`--script-concurrency 65`、`--script-memory-limit 512k` 均以非 0 退出并给出清晰报错。

- [ ] **Step 2: 跑端到端用例（循环 20 次验证稳定）与全量门禁**

Run:
- 端到端用例单独循环跑 20 次确认无时序抖动。
- 完整三步门禁（`fmt`、`clippy`、`cargo test -j 4 --workspace --no-fail-fast`）→ 记录最终 4 个数（结果行 98 / 通过 / 0 / 33），核对 `Cargo.lock` 524 包、`unsafe_functions.rs` 23、`sockets.rs` 26。

- [ ] **Step 3: 本地提交端到端测试（代码提交与纯文档收尾分开）**

`git commit -F <file>`（`test(cli): 新增 M2b 守护进程脚本端到端与参数校验用例`）。

- [ ] **Step 4: 撰写 M2b 收尾文档并跑卫生检查**

逐份更新（严格保持历史段落不被篡改、用后写段落订正，且遵守零弯引号、零控制字符、零相对时间词、零用户名、表格列数不变）：
- `docs/api/phase5.md`：新增 M2b 一节（`GET /v1/scripting` 的 `runs`、`--script-concurrency` / `--script-memory-limit` 与环境变量、`$environment` / `$script` / `$done` / `console.log` / `setTimeout` / `$persistentStore`、三种事件触发时机、cron 驱动新 DEBUG 日志行、`debug=true` 重读、1 MiB 编译耗时读数）。
- `docs/surge-compatibility-matrix.md`：更新文首进度与第 8 节相关行的备注（不改状态标记、不增删行、附录五个数不变）。
- `docs/acceptance/phase5-manual.md`：追加 `M2/1` ～ `M2/6` 六项真机手工验收项（三平台上跑 `engine-started` / `profile-reloaded` / 真实网络切换 `network-changed` / `cron` 与 `debug` 热重读 / `scripting` 开关与日志轮转）。
- `docs/testing.md`：补 M2b 测试过滤词（`smoke`、`engine::tests`、`globals::tests`、端到端用例名）。
- `docs/requirements.md`（阶段 5 状态追加 M2b 行）、`docs/status.md`（新增阶段 5 / M2b 一节，逐个列出新增的 3 个 MIT 包与版本、1 MiB 编译耗时、本地门禁四数、明确说明 M3b / M4b 尚未接线）、`CLAUDE.md`（更新「现在在哪里」阶段 5 一条）、`README.md` 与 `README_en.md`（对齐 M2b 完成状态，明确说明目前仅 `cron` 与三种 `event` 脚本运行，`http-*` / `rule` / `dns` 挂接与 `$httpClient` 等全局绑定在 M3b / M4b）。

- [ ] **Step 5: 卫生复核并本地提交收尾文档**

核对弯引号 0、控制字符 0、相对时间词 0、用户名 0、兼容性清单表格行数与统计不变；用 `git commit -F <file>` 本地提交（`docs: 阶段 5 / M2b 收尾（API 参考、兼容性清单、手工清单、测试、状态与 README）`）。

---

## 计划期决定

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| P1 | `$script.sessionID` 随机数来源 | 使用 `crates/rurge-script/Cargo.toml` 在 M4a 已引入的 `ring::rand::SystemRandom` 取 4 字节格式化为 8 位小写十六进制，不再向 `rurge-script` 多加一条 `rand` 依赖边（效果与设计 11.3 一致；订正 M2 设计第 20 节第 9 条） |
| P2 | 区分 `Cancelled` 与 `Timeout` | 在 `rurge_script::runner::RunControl` 上新增 `pub fn cancelled(&self) -> bool`，使 `QuickJs` 在 `ctl.interrupted()` 触发时无需用时钟猜区分取消与超时 |
| P3 | `Engine` 持有脚本运行时 | 在 `EngineShared` 上以 `Arc<OnceLock<Arc<ScriptRuntime>>>` 持有，仅在调用 `Engine::start_scripts` 时启动工作线程与 cron 任务，避免非脚本测试每例多起 3 条 8 MiB 系统线程；未启动时 `GET /v1/scripting` 仍照常返回 `"runs": { "queuedMs": 0, "ranMs": 0 }`（订正 M2 设计第 20 节第 10 条） |
| P4 | cron 驱动所在 crate | 把使用 `chrono::Local` 的 `run_cron_driver` 放在 `rurge-script::schedule`，维持 `rurge-engine` 不直接依赖 `chrono` |
| P5 | `debug=true` 重读复用 | 公开 `rurge_config::script::read_local` 与 `ScriptText::as_arc`，使 `debug=true` 的运行期重读与载入期共用同一套 16 MiB / BOM / 严格 UTF-8 / `NotAFile` 规则 |
| P6 | 测试结果行数 | 按设计 11.1 新增 `crates/rurge-script/tests/smoke.rs`，全工作区门禁结果行数由 97 变为 98（忽略数维持 33）；其余测试均放进既有测试模块或 `tests/cli.rs` |
| P7 | `$persistentStore.write` 非字符串值 | M2b 按 M2 设计 7.2 / 11.3 只收字符串与 `null`（非字符串返 `false`）；2026-12-15 手册新增的 Mac 6.13.0+ 非字符串自动 JSON 化维持留给项目所有者（M4 设计第 15 节） |

---

## 执行期修正记录

| # | 日期 | 阶段/任务 | 事项 | 决定与依据 |
| - | ---- | --------- | ---- | ---------- |
| 1 | 2026-12-17 | 阶段 5 / M2b 任务 0 | `Cargo.lock` 新增包数、`build.rs` 审计与 `rquickjs` 0.14.0 实测异常/回调形态 | (1) `Cargo.lock` 由 521 增至 525: 除 `rquickjs` / `rquickjs-core` / `rquickjs-sys` 0.14.0 (均为 MIT) 外, 因 `rquickjs-core` 缺省特性 `std = ["relative-path?/std"]` 弱依赖语法解析写入未激活的 `relative-path` 2.1.0 (`MIT OR Apache-2.0`), `cargo tree -i relative-path` 确认未参与编译且共用依赖无特性变更, 经协调裁定接收。(2) `rquickjs-sys-0.14.0/build.rs` 在 Windows/Linux/macOS 仅经 `cc` 编译随包 C 源并复用 `src/bindings/<target>.rs`, 无网络下载 (`download_wasi_sdk` 仅限 `wasi`)。(3) `Runtime` 具备 `set_memory_limit`、`set_max_stack_size`、`set_interrupt_handler` 与 `set_host_promise_rejection_tracker` (`Box<dyn for<'a> Fn(Ctx<'a>, Value<'a>, Value<'a>, bool) + 'static>`); 未捕获 Promise 拒绝触发回调 (`is_handled == false`) 且不中止后续求值。(4) 实测 `rquickjs::Error` 与 `ctx.catch()` 形态: 打断为 `Error::Exception` + `InternalError("interrupted")` 且 `try/catch` 无法捕获; 16 MiB 内存上限下 `new Uint8Array(64 MiB)` 与 `arr.push("x".repeat(1024 * 1024))` 均抛 `Error::Exception` + `InternalError("out of memory")`, 而 `s = s + s` 因 QuickJS-NG 惰性字符串绳 (`JS_STRING_ROPE_SHORT_LEN 512`) 未耗尽堆即触及 `JS_STRING_LEN_MAX` 抛 `"string too long"`。(5) `set_max_stack_size(1 MiB)` 下 QuickJS-NG (`quickjs.c:8567` `JS_ThrowStackOverflow`) 抛可捕获的 `"RangeError"` (`"Maximum call stack size exceeded"`) 而非 `"InternalError"`, 经协调裁定 `smoke.rs` 断言改为 `"RangeError"` (满足设计 11.1 第 4 条)。 |
| 2 | 2026-12-17 | 阶段 5 / M2b 任务 1 | 1 MiB 经典脚本编译耗时实测与 `rquickjs` 求值/队列约束 | (1) 1 MiB 经典脚本实测 (`engine::tests::script_job_debug_redacts_secrets_and_one_mib_compile_measurement`, Windows MSVC debug 未开优化, 1048619 字节重复函数体+`$done()`): `ctx.eval_with_options` 为 192.20 ms (前次 207.07 ms), 完整 `QuickJs::run` (含运行器调度与运行时创建) 为 222.03 ms (前次 217.44 ms), 非 ignore 用例即可快速完成, 保持全工作区 33 个忽略数不变。(2) `rquickjs 0.14.0` 的 `EvalOptions` 为 `#[non_exhaustive]` 且默认 `strict = true`, 经典脚本需按字段赋 `global = true`、`strict = false`、`promise = false`、`filename = Some(script.name)` (剔除 `\0`) 以保持非严格经典语义并让异常栈显示脚本名。(3) `Runtime::execute_pending_job` 不可在 `Context::with` 内调用 (默认特性下会重入 `RefCell`), 而 `Ctx::execute_pending_job` 会吞掉任务异常, 故事件循环必须在 `ctx.with` 之外调用 `rt.execute_pending_job()`, 并在 `ctx.with` 内显式清空 `TimerTable` 全部 `Persistent` 句柄且辅以 `TimerCleanup` Drop 守卫, 确保 `Context` 与 `Runtime` 析构前无泄漏对象。 |

---

## 延后事项

| # | 事项 | 原因 | 去向 |
| - | ---- | ---- | ---- |
