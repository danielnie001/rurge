# 阶段 5 调研：JavaScript 引擎

| 项       | 内容 |
| -------- | ---- |
| 日期     | 2026-11-12 |
| 对应     | 需求文档 FR-SCR-01（"引擎选型在阶段 5 设计文档确定"）与第 8 节风险 R4（"阶段 5 设计文档用脚本样本集对比候选引擎"）；阶段 5 总设计（[`docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md`](../superpowers/specs/2026-11-12-phase5-scripting-modules-design.md)，下面写"总设计"）第 3.1 节 |
| 结论     | 用 **rquickjs 0.14.0**（MIT，QuickJS-NG 的绑定）。它是候选里唯一同时满足五条硬要求的：ES2020 及以上、能中断正在跑的同步代码、能给一次运行设内存上限、`rust_version` 不高于 CI 钉的 1.89、不在构建时下载预编译的二进制；缺省特性只多三个新包（`rquickjs`、`rquickjs-core`、`rquickjs-sys`），别的依赖锁文件里已有。代价与风险：要编一份 C 的引擎（`cc`），QuickJS 一栏把 `x86_64-pc-windows-msvc` 标成"experimental"；从类型化数组里读出字节的接口 0.13 起是 `unsafe fn`，本工作区禁用 `unsafe_code`，`binary-body-mode` 要走一条慢一些的安全的路（第 3.4 节）；QuickJS-NG 不打算做 `Intl` |

只读：crates.io 的公开 API 与稀疏索引、GitHub 上各项目公开的文件（README、`Cargo.toml`、CHANGELOG、构建脚本与几页源码）。**没有下载、编译或运行任何一个引擎**（这台开发机上不下载、不安装东西），所以 R4 说的"用脚本样本集对比候选引擎"没有做：样本集只在总设计 M2 的第一个任务里对选定的引擎跑（总设计第 13 节），别的候选只凭公开的事实比。社区脚本的事实取自公开的仓库（GPL-3.0 的代码只读、只取事实，不抄）。

## 1. 要求

从需求文档与本项目的规矩来：

1. **语言**：ES2020 及以上（FR-SCR-01）；社区脚本大量用 `Promise`、`async` / `await`、箭头函数、模板字符串、解构。
2. **超时能打断同步代码**（FR-SCR-01："超时可中断同步代码"）：一个死循环的脚本不能占住一个工作线程。手册（`scripting/overview.html`）说 JSC 引擎能这样做、WebView 只按墙钟计时；清单 8.1 节 `timeout` 一行建议照前一种。
3. **内存上限**（FR-SCR-01）。
4. **每次运行独立的上下文**（FR-SCR-01）。
5. **工具链**：`rust_version` 不高于 1.89（CI 钉在 1.89.0，`CLAUDE.md`「架构」）；三个平台都能编（CI 是 `windows-latest` 上的 MSVC、`ubuntu-latest`、`macos-latest`）；构建时不下载东西。
6. **许可**在 NFR-11 的白名单里（MIT / Apache-2.0 / BSD / ISC / MPL-2.0 等）。
7. **新包少**：每个新包在提交说明与 `docs/status.md` 里逐个写出名字、版本、许可与传递依赖（阶段 4 总设计第 3 节的原则）。
8. **`unsafe_code` 在全工作区是 `forbid`**：要用到的接口最好都是安全的。
9. **字节**：`binary-body-mode` 与 `$httpClient` 的 `binary-mode` 要在 Rust 与脚本之间传 `Uint8Array`。
10. **维护**：有人在修、发版。

## 2. 候选

| | rquickjs（QuickJS-NG） | Boa | V8（`v8`，rusty_v8） | Nova |
| -- | -- | -- | -- | -- |
| 最新版本（crates.io） | 0.14.0（2026-09-18） | 0.22.0（2026-08-28）；0.21.1（2026-03-29） | 152.2.0（2026-08-20） | 1.0.0（2026-03-15） |
| `rust_version` | 1.87 | 0.22.0 是 **1.91.0**（高于 1.89）；0.21.1 是 1.88 | 没有声明 | 没有声明 |
| 许可 | MIT（QuickJS-NG 也是 MIT） | Unlicense OR MIT | MIT（V8 本身 BSD-3-Clause） | MPL-2.0 |
| 语言 | README："Almost complete ES2020 support"；QuickJS-NG 跟进新的版本，test262 已知失败的清单 64 行 | README：超过 90% 的最新规范，自称"experimental" | 完整 | 在做；README 说对象多的时候可能慢得多、占内存多 |
| 打断同步代码 | 有：`Runtime::set_interrupt_handler`，回调返回 `true` 就抛一个脚本**接不住**的异常 | 没有按时间的中断；`RuntimeLimits` 只有循环次数、递归深度、栈与回溯的上限 | 有（`terminate_execution`） | 没有找到 |
| 内存上限 | 有：`Runtime::set_memory_limit`（自定义分配器时不生效，不开 `rust-alloc`） | 没有 | 有（堆的上限） | 没有找到 |
| 构建 | `cc` 编 QuickJS-NG 的 C 源（随 `rquickjs-sys` 带着，crate 2.1 MB）；三个平台都随附绑定，不要 `bindgen` | 纯 Rust | **缺省从 GitHub 下载预编译的静态库**（crate 36 MB），`V8_FROM_SOURCE=1` 才从源码编、要很久 | 纯 Rust |
| 新包 | 3 个（第 3.2 节） | 几十个（`boa_*` 一族与它们的依赖），没有逐个数 | 几个，另加下载的静态库 | 几个，没有逐个数 |
| 维护（GitHub） | DelSkayn/rquickjs，1069 星，2026-11-10 还有推送 | boa-dev/boa，7681 星，2026-11-10 还有推送 | denoland/rusty_v8 | 下载量 2003 |

另看过、没有列进表的：`javy`（Apache-2.0 WITH LLVM-exception，面向编成 WASM 的工具，不是给宿主嵌入的引擎）、`llrt_modules`（AWS LLRT 的模块，beta）、`rquickjs-extra`（Apache-2.0，定时器等现成的模块，`rust_version` 1.88；总设计自己写这几样，不用它）、`mozjs`（SpiderMonkey，要编整个 SpiderMonkey）、`deno_core`（基于 V8，同 V8 的问题）。

**取舍**：V8 违反"构建时不下载"、二进制大、新的供应链大，否决。Boa 没有按时间的中断与内存上限（第 2、3 条），最新版又要 1.91，否决。Nova 不成熟、没有这两样，否决。rquickjs 满足全部硬要求，剩下的问题在第 3 节。

## 3. rquickjs 0.14.0

### 3.1 引擎

- 0.9.0（2025-01-29）起从 Bellard 的 QuickJS 换成 QuickJS-NG（CHANGELOG："Switching to quickjs-ng from quickjs as base engine"）；0.13.0 把随带的源码更新到 quickjs-ng 0.16.2 附近的提交。
- QuickJS-NG 的文档：跟进 ECMAScript 的新特性；test262 已知失败的清单 64 行（它的仓库里的 `test262_errors.txt`）；**"unlikely QuickJS will ever support the Intl APIs"**——依赖 `Intl.DateTimeFormat`、`Intl.NumberFormat` 的脚本在 rurge 上会失败，`Date.prototype.toLocaleString` 一类只有不按地区的写法（总设计第 15 节的风险）。
- 没有 JIT（与 JSC 在 iOS 网络扩展里的情形一样）；CPU 重的脚本比 WebView 慢。

### 3.2 依赖

稀疏索引里 0.14.0 的依赖（缺省特性只有 `std`）：

| 包 | 非可选的依赖 | 锁文件里 |
| -- | ------------ | -------- |
| `rquickjs` 0.14.0 | `rquickjs-core` ^0.14.0 | 新 |
| `rquickjs-core` 0.14.0 | `hashbrown` ^0.17、`rquickjs-sys` ^0.14.0 | `hashbrown` 已有 0.17.1；`rquickjs-core` 新 |
| `rquickjs-sys` 0.14.0 | 构建依赖 `cc` ^1（`bindgen` 可选，不开） | `cc` 已有 1.4.4；`rquickjs-sys` 新 |

所以只多三个包，都是 MIT。不开的特性：`futures`（异步运行时的那一套，要 `async-lock`，锁文件里没有——总设计自己写事件循环）、`parallel`（让 `Runtime` 能跨线程，不需要：一次运行从头到尾在一个线程上）、`loader` / `dyn-load`（ES 模块与原生模块的装载，脚本是普通脚本）、`bindgen`、`rust-alloc`（会让内存上限不生效）、`macro` 等。

### 3.3 接口

`Runtime`（`core/src/runtime/base.rs`）：`set_interrupt_handler`、`set_memory_limit`、`set_max_stack_size`（缺省 256 KiB）、`set_gc_threshold`、`run_gc`、`memory_usage`、`is_job_pending` / `execute_pending_job`（Promise 的任务队列由宿主推着跑）。没有 `parallel` 时 `Runtime` 不能跨线程，与"每次运行一个新的 `Runtime` 与 `Context`、在一个工作线程上跑完"（总设计第 3.3 节）合得上。

### 3.4 字节

- Rust 到脚本：`TypedArray::<u8>::new(ctx, Vec<u8>)`、`ArrayBuffer::new`，安全。
- 脚本到 Rust：`TypedArray::as_bytes`、`TypedArray::as_slice`、`ArrayBuffer::as_bytes`、`ArrayBuffer::as_slice` 在 **0.13.0 起是 `unsafe fn`**（CHANGELOG 0.13.0，rquickjs 的 issue 736：原来安全的 `AsRef<[T]>` 不健全——借出的切片指着引擎的内存，再跑脚本就可能被改写、分离或重新分配——被删掉了）；`as_raw` 只给指针。`FromJs for Vec<T>` 只收 JS 的 `Array`（`Array::from_value`），不收类型化数组。
- 不写 `unsafe` 的办法：在脚本一侧把 `Uint8Array` 按块变成每个字符不超过 0xFF 的字符串（`String.fromCharCode.apply(null, u8.subarray(i, i + n))`，各块收进数组再 `join`），Rust 取出字符串、逐个字符转回字节；或 `Array.from(u8)` 再取 `Vec<u8>`（每个元素一次转换，更慢）。前一种是 O(n) 的、多两次拷贝，10 MB 的正文估计几十毫秒（没有量过，M2 的基准量）。
- 另一条路是给新 crate 一个像 `rurge-platform` 那样的 `unsafe` 例外（拷贝字节的一个函数，拷完之前不跑任何脚本）：要改 `CLAUDE.md`「架构」里"只有 `rurge-platform` 放宽"那一条，归项目所有者（总设计第 16 节 Q2）。

### 3.5 平台

rquickjs 的 README 的平台表：`x86_64-unknown-linux-gnu`、`x86_64-pc-windows-msvc`、`x86_64-apple-darwin` 都随附绑定、都测过；`aarch64-apple-darwin` 随附绑定、没有测（QuickJS 支持）；**`x86_64-pc-windows-msvc` 在"supported by quickjs"一栏是"❌ experimental!"**。它的构建脚本给 MSVC 设 `/std:c11 /experimental:c11atomics`；QuickJS-NG 自己的平台表写 Windows 要 VS 2022 或更新（或 Clang）、要 `<stdatomic.h>`。这台开发机与 CI 的 Windows 都是 MSVC：能不能编、编出来的对不对，要 M2 的第一个任务在这台机器上编一次、推送之后看 CI 三个平台（总设计第 15 节）。

## 4. 社区脚本要的环境

取自 chavyleung/scripts（GPL-3.0，5529 星，2026-10-22 还有推送）里很多脚本共用的 `Env.js`，只取事实：它判断运行环境的次序是 `typeof Egern` → `$environment` 存在且 `$environment['surge-version']` 为真 → `$environment['stash-version']` → `typeof module` 且 `module.exports`（Node.js）→ `typeof $task`（Quantumult X）→ `typeof $loon` → `typeof $rocket`（Shadowrocket）。所以要被认成 Surge：`$environment['surge-version']` 要有一个为真的值，`Egern`、`module`、`$task`、`$loon`、`$rocket` 都不能有。它在 Surge 一支用的是 `$persistentStore.read` / `write`、`$httpClient` 的方法、`$notification.post` 与 `$done`。

## 5. 结论与风险

用 rquickjs 0.14.0，只开缺省特性（总设计 P5-D1）；所有者可以撤回（总设计 Q1）。风险：MSVC 上的 QuickJS-NG 是 experimental；C 的引擎的内存安全（沙箱里没有文件与进程的接口，靠上限与及时升级）；没有 `Intl`；`binary-body-mode` 读字节的那一条慢路。

## 6. 这份报告不能说明的

- 没有编译、运行过任何候选，没有量过任何数（启动开销、内存、速度、二进制的大小）。
- 各候选的规范符合度只看了它们自己的文档，没有自己跑 test262。
- Boa、Nova 的新包数没有逐个数；V8 的"有"两格是凭 V8 公开的接口写的，没有在 rusty_v8 的源码里逐个核对。
