# 阶段 5 / M3a「不要引擎的挂接」实施计划

> **执行方式**：交给 Pi，由协调的会话逐个任务派工、逐个任务评审（M3 设计第 14 节；做法同 M1、M2a）。
>
> - 协调的会话每个任务开一个 Pi 会话，交给它这个任务的全文与要用的接口（派工文件）。Pi 做完把报告写进派工文件指定的路径，在本地提交。
> - 协调者读改动、重跑门禁、评审。有问题回到同一个 Pi 会话修正，再评审；过了才派下一个任务。
> - 每个任务：先写失败的用例、看到红；再实现到绿；跑门禁；对照本任务的「判据」与「全局约束」逐条自查；最后提交（**只在本地，不推送**）。钉住现有行为的用例（任务里写明"不要求先红"的）可以一写就绿，但任务里写了"改坏验证"的要照做。**红的日志在实现之前跑出来**：不要实现之后再临时改坏代码补跑。
> - 与计划的出入记进末尾的「执行期修正记录」，**不改计划的正文**。
>
> **停点**：M3a 做完之后，M3b（接上引擎）在 M2b 之后写、之后做；M2b 等项目所有者回答阶段 5 总设计 Q1（rquickjs 的三个包要从 crates.io 下载）。推送也归所有者。**M3a 做完时还没有任何脚本会运行**（设计第 1.2 节）：守护进程不注入宿主，`SCRIPT` 照旧不匹配、带 M2a 之后的那一条备注，`[Host] script:` 照旧给 `W0027`、整条跳过，HTTP 引擎里没有挂点会停下来；生产里唯一看得见的变化是 `E0025` 与 `E0026` 两个错误码。文档照实写。

**目标**：FR-SCR-03、FR-SCR-07 的规则与 DNS 两种、FR-RULE-01 的 `SCRIPT`、FR-DNS-05 的 `script:` 里不要 JavaScript 引擎的部分——M3 设计第 1.2 节：

- 引用脚本名的检查：`SCRIPT` 规则与 `[Host]` 的 `script:` 引用不存在的脚本是 `E0025`、类型不对是 `E0026`；被 `Reach` 拒绝的 `[Script]` 行算作定义了的（设计第 3、11、12 节）。
- `rurge-rules`：`SCRIPT` 的匹配器、求值时"要先跑一个脚本"、一次求值里按脚本名的缓存、`requires-resolve`、注入的 trait `RuleScripts`（设计第 4、5 节）。
- `rurge-dns`：`[Host]` 的 `script:` 成为查找的一支、注入的 trait `DnsScripts`、结果的缓存与回退、`server` / `servers`、同一个名字同时在途的合并（设计第 4、6 节）。
- `rurge-http`：请求与应答两个挂点、匹配、为脚本缓冲正文与上限、结果的检查与套用、记录的备注、经 `Routed::Go` 注入的 `HttpScripting`（设计第 4、7 ～ 9 节）。
- 三个 trait 在用例里用替身实现；生产里不注入（设计第 1.1 节）。
- 收尾：`docs/api/phase5.md` 的 M3a 一节、兼容性清单、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、两份 README（设计第 14.1 节任务 5）。

**架构**：

- `rurge-rules`、`rurge-dns`、`rurge-http` 各多一个新文件 `scripts.rs`，放它的 trait 与输入、结果的类型（设计第 4.2 节）。三个 crate 都已依赖 `rurge-config` 与 `rurge-net`（`BoxFuture`）：**不加依赖的边**，三个都不依赖 `rurge-script`（设计第 4.1 节）。
- `rurge-config`：`config.rs` 里引用脚本名的检查；`script::parse` 多交回被 `Reach` 拒绝的行的名字与类型；两个错误码（任务 0）。
- `rurge-rules`：`Matcher` 多一种 `Script`，求值多一种"需要"，`RuleEngine` 带一个可选的宿主（任务 1）。
- `rurge-dns`：`HostMap` 的 `script:` 一支、`Resolver` 带一个可选的宿主、缓存条目的来源（任务 2）。
- `rurge-http`：`Routed::Go` 多一个可选的 `HttpScripting`，`Requests::serve` 里请求与应答两个挂点（任务 3、4）。
- `rurge-engine` 与 `rurge`（可执行文件）：只在建这些东西的地方补上"没有宿主"（`None`），不改行为；`W0013` 的名单与 `W0027` 不动（M3b，设计第 10.6 节）。

**技术栈**：都已在 `Cargo.lock` 里。**不下载、不加新包，不改任何 `Cargo.toml`**。

**依据**：

- M3 细化设计（下面写"设计"指它）：`docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md`。
  - M3a 用到第 1 ～ 9、11 ～ 15 节；第 10 节（M3b）只在定接口时参照。
  - **先读它第 19 节**：写本计划时改的地方。
  - 设计与本计划的「计划期决定」不一致的，以计划为准。
- M2 细化设计 `docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md` 第 3 节（`[Script]` 的读法与名字）、第 6.1 节（`Reach`）、第 9.4 节（运行器的结局名）。
- M2a 的计划 `docs/superpowers/plans/2026-11-13-phase5-m2a-script-no-engine-plan.md`：`Config::scripts` 与 `script.rs` 的名字以它的「执行期修正记录」为准。
- 阶段 4 的 M3b 计划 `docs/superpowers/plans/2026-10-31-phase4-m3b-body-rewrite-map-local-plan.md`：正文的缓冲、`read_ahead`、解压与上限（任务 3、4 与 Body Rewrite 共用这一套）。
- 手册的五页（`scripting/http-request.html`、`http-response.html`、`rule.html`、`dns.html`、`rules/script.html`，2026-11-12 取的）：要用的事实设计里都写了，本计划不要求读手册，也不联网。
- `CLAUDE.md`「必须遵守的规矩」的凭据、诊断、日志的分级三条与「测试约定」整节。

## 全局约束

**依赖**

- **不改任何 `Cargo.toml`**；`Cargo.lock` 一个字不变（521 个 `[[package]]`）。`cargo` 要下载任何东西就停下报告。
- 依赖方向不变：`rurge-rules`、`rurge-dns`、`rurge-http` 不依赖 `rurge-script` 与 `rurge-engine`；`rurge-config` 不依赖任何工作区 crate；`rurge-api` 只依赖 `rurge-engine` 与 `rurge-config`。
- `unsafe_code`：不加放开的函数，`crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 仍是 23 项。
- `crates/rurge/tests/sockets.rs` 的 `LISTED` 仍是 26 行：M3a 的生产代码不建套接字、不问解析库、不建不带钩子的连接器。`[Host]` 的 `server` / `servers` 一支用解析器已有的问上游的办法（任务 2）；用例里的测试 DNS 服务器在测试代码里，不进那张名单。
- 不写平台特定的代码。

**生产里不注入，行为不变**

- 守护进程、`rurge check`、`rurge rule match`、`rurge dns lookup` 与 API 都不注入宿主（三处都是 `None`）。没有宿主时，三个 crate 的行为与 `ad0e58c` 的一样：`SCRIPT` 不匹配、备注照旧，`[Host] script:` 照旧 `W0027`、整条跳过，HTTP 引擎不缓冲、不停下来。**除 `E0025`、`E0026` 之外，现有的用例、语料库与模块例子的快照一个字不变**（P8 的表点了名的除外）。
- `W0013` 的名单里照旧有 `SCRIPT`（`crates/rurge/src/capabilities.rs` 的 `INACTIVE_RULE_TYPES`）；`W0027` 照旧（M3b 退役，设计第 10.6 节）。

**缺省的 `cargo test` 不碰系统、不离开回环**

- 不建网卡，不改系统的任何设置；不执行 `netsh`、`route`、`ipconfig`、`ip`、`resolvectl`、`networksetup`。
- 用例不起 JavaScript、不起子进程：三个宿主都是用例自己写的替身（设计第 13 节）。
- DNS 的用例问的服务器是回环上测试自己的（`rurge_dns::testing::tcp_and_udp_on_one_port()`）；HTTP 的用例只连回环上的上游。Profile 与用例里写了主机名的，照规矩另给第二道防线（`CLAUDE.md`「测试约定」第一条）。
- 规则、Profile 与脚本文件都在用例自己的临时目录里，或只在内存里；`[Script]` 的 `script-path` 在用例里写成回环上的 URL（`http://127.0.0.1/…`，载入时不下载）或临时目录里的文件，不写临时目录之外的本机路径。

**测试的约定**

`CLAUDE.md`「测试约定」整节适用。与本计划直接相关的：

- 等待都有时限。"断言什么都没发生"的等待是仅有允许的固定等待，注释写它等的是什么、余量多大。
- 替身扣住答复、等用例放行的用例（在途的合并、取消、挂点上的等待）：放行与断言都有界地等（`tokio::time::timeout`，或 `CLAUDE.md` 说的在用例自己的线程上按系统时钟等），提交前单独循环跑二十次以上，次数与结果写进报告。
- **测试用的脚本与 Profile 为测试而写**（总设计 P5-D25）：不抄社区的脚本与模块。
- 凭据的标记统一用 `S3CR3T`（`crates/rurge-config/tests/secrets.rs` 的 `MARKER`）：用例断言它不出现在诊断、`Debug`、请求记录的备注与 rurge 的日志里。
- 抓日志的用例用 `LogCapture`，跑在当前线程运行时（普通的 `#[tokio::test]`）。测试里手写的 HTTP 客户端把每个请求（请求头与正文）在一次写里发出。
- **内联的测试模块放在文件的末尾**：`crates/rurge/tests/sockets.rs` 读生产代码，读到第一个 `#[cfg(test)] mod … {` 为止。

**门禁与这台开发机**（每个任务末尾一次；说"通过"之前必跑）

- 门禁：`cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test -j 4 --workspace --no-fail-fast`。
- 本机 msvc 工具链没有 rustfmt。跑 `cargo fmt` 之前让环境变量 `RUSTFMT` 指向 gnu 工具链里同版本的 rustfmt：用户目录下的 `.rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\rustfmt.exe`。不要为此安装或升级工具链。
- **门禁的日志用重定向写、再追加退出码，不用 `Tee-Object`**；单独重跑的结果也写进日志再引，引之前先看它在、看它写的是什么。**重跑写进新的文件**（`…-rerun.log`、`…-rerun-2.log`），第一遍的日志留着。
- 聚焦地跑用例也经整个工作区：
  - 库的单元测试：`cargo test -j 4 --workspace --lib -- <过滤词>`（如 `script_ref`、`rules::scripts`、`hosts::`、`engine::tests::script`）；
  - 集成测试：`cargo test -j 4 --workspace --test <名字> -- <过滤词>`（如 `--test secrets -- script`）；
  - 语料库与模块例子的快照：`INSTA_UPDATE=always` 跑一次生成，读过新的 `.snap` 再提交（本机没有 `cargo insta`）。M3a 不应该改任何快照：变了就停下报告。
- **不用 `-p`**：它另编一份依赖，`target/` 涨得很快，写满过 D: 盘。**也不用 `--release`**。
- 跑全量之前 `df -h /d`：剩余不足约 15 GiB 就停下报告。
- 测试二进制以 `STATUS_HEAP_CORRUPTION`（本机管控软件注入的钩子 DLL）或 `STATUS_ACCESS_VIOLATION` 退出：只单独重跑那一个二进制，报告里写明（M2a 计划延后第 1 行）。
- `cli` 的用例偶发 `give_up` 20 秒超时或连 API 被拒绝（M2a 计划延后第 2 行）、`tests/external` 的 `a_program_that_exits_ends_its_whole_tree` 偶发失败（M1b 计划延后第 1 行）：只单独重跑那一个二进制，把输出原样抄进报告。
- rustc 在增量编译里报内部编译器错误：删掉出错的那个目标在 `target/debug/incremental/` 下的目录再编。
- 门禁停在一个测试二进制上、久久没有新的输出：先看系统日志（System，来源 `Application Popup`，事件 26）有没有「损坏的映像」那一条（`CLAUDE.md`「这台开发机」）。
- 结果照实记：本机的全量运行是"一台机器上的一次运行，不是 CI"；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里，要说出来。
- 结果行的数：M3a 不加测试二进制（不新建 `tests/` 下的文件，新用例都写在已有的测试模块与测试文件里），各任务之后都是 97 行（P1 ④）。

**仓库的规矩**（`CLAUDE.md`「必须遵守的规矩」整节适用；与本计划直接相关的）

- **凭据**（设计第 12 节）：
  - `E0025`、`E0026` 照 `E0007` 的写法，只复述能是一个名字的文字（P2 ⑤）；`[Host]` 的键用 `HostEntry::raw_key`（集合的 URL 里的用户名与口令已换成 `***`），同 `W0027`。
  - 带头、正文或 URL 的类型（`RequestInput`、`ResponseInput`、`Reply`、`RequestAnswer`、`ResponseAnswer`、`Answered`）手写 `Debug`：头只有名字，正文只有长度，URL 只有 `rurge_config::remote::origin` 给的源站（任务 3、4）。
  - 请求记录的备注只有脚本名、结局与原因，原因不带值（设计第 5.6、9.5 节）；`debug = true` 的脚本的 `console` 输出是例外，照设计第 9.5 节进备注（替身给的 `log`）。
  - `Proxy-Authorization` 不交给脚本（设计第 7.4 节）。
- **日志的分级**：`[Host]` 那一支的日志只在 DEBUG（设计第 6.2 节）；规则脚本收到的进程路径不进 rurge 的日志。M3a 只加设计写了的日志行，级别照设计；要加别的停下来问。
- **诊断**：两个新码在 `codes::hint` 的表里各做一个决定（设计第 11 节：都是缺省的提示），否则 `every_code_is_decided_once` 变红。M3a 没有新的告警码。
- 文档与报告用写文件 / 改文件的工具改。**永远不要用把一个文件的内容经管道写回同一个文件的命令**（2026-10-27 这样写满过 D: 盘）。
- 计划末尾两张表里已写下的行不改写、不删除。追加新行时**不要把已有的行当成锚点替换掉**。

**写法**

- 注释、错误文本、诊断与日志用英文，照所在文件的写法：文档注释写"为什么"与前提，句子完整。注释里提到设计或计划，写 `phase 5 M3 design 5.3`、`the phase 5 / M3a plan's P3`。
- 诊断的消息与提示、备注与日志行照「表后的原文」**一字不改**：小写开头、不带句号。
- 提交说明照 `git log` 的样子写，标题用中文：`feat(config): …`、`feat(rules): …`、`feat(dns): …`、`feat(http): …`、`test(…): …`、`docs: …`。正文说做了什么、改了哪些现有用例的期望、为什么。Pi 的提交不带署名行。
- 只在本地提交：不 `push`、不 `pull`、不 `fetch` 远端、不 `amend`、不改写历史。

**不做的事**

- 只运行本仓库构建出来的二进制与 Pi 自己。不下载、不安装任何东西。不手动跑 `rurge run`、`rurge dns lookup`；`rurge service` 只用 `--dry-run`。
- 不实现三个 trait 的生产宿主，不注入，不把脚本接到运行器上，不加 `Value`、`ScriptJob` 的新输入（都是 M3b，设计第 10 节）。
- 不动 `W0013` 的名单与 `W0027`；不改 `rurge rule match` 与 `rurge dns lookup` 的输出（离线的命令不注入宿主，设计第 10.5 节；它们在 M3a 里照旧）。
- 不做 `$httpClient` 等 M4 的全局；不做 `POST /v1/scripting/evaluate` 与手动的触发（阶段 6）；不解压 `br` 与 `zstd`（阶段 4 的 M3c）；不把脚本改过的正文压回去。
- 不改 M1 的读与叠加、M2a 的 `[Script]` 读法：任务 0 只让 `script::parse` 多交回一张表，`Config::scripts` 与它的诊断一个字不变。

**计划没有写到、要做决定的地方**

- 能按设计与总设计的原则定的：自己定，记进修正记录，写"执行者的裁定"。
- 要停下来列出、交给协调者的：去向写着"项目所有者"的（设计第 16 节）；会改变 M3-D1 ～ D37 或本计划 P1 ～ P8 的。
- 现有用例变红：P8 的表点了名的，照计划改，在提交说明里说；没点名的，停下来，记进修正记录，不顺手改期望值。

## 评审要点

计划的用例没有走到、而最可能咬人的五样，各自落在哪条用例上：

1. **引用的名字的位置上写着凭据**：`SCRIPT` 规则、`[Host] script:` 与现代写法的 `[Script]` 名字都可以是一段带口令的链接。诊断、备注与日志只在 `is_name` 认它是名字时写它（任务 0 的凭据用例、任务 1 第 14 条、任务 2 第 3 条、任务 3 第 24 条、任务 4 第 19 条）。
2. **宿主不答**：挂接不设自己的时限，一个不答的宿主让会话停住。三处都要在会话被取消时结束，并丢掉宿主的 future（任务 1 的取消那一条、任务 2 的在途合并那几条、任务 3 第 7 条、任务 4 第 6 条）。
3. **脚本交回的头与正文对不上**：请求一侧失败就关，应答一侧由 rurge 换掉帧；一个请求或应答不能带着两种长度离开（任务 3 第 16、20 ～ 22 条，任务 4 第 17、18 条）。
4. **没有正文可读的情形**：chunked、`Expect: 100-continue`、HTTP/2 上没有长度的请求，`HEAD`、204、304 的应答，超限的、解不开的、不是 UTF-8 的正文——脚本照跑还是跳过、交回的正文怎样，各有一条（任务 3 第 9、10、12 条，任务 4 第 8、10 ～ 12 条）。
5. **没有宿主时一个字不变**：生产里三处都是 `None`。现有的用例、语料库与模块例子的快照除 P8 的表之外不该动；动了就是这一条破了。

---

## 文件结构

| 文件 | 任务 | 职责 |
| --- | --- | --- |
| `crates/rurge-config/src/{script.rs,config.rs,diagnostic.rs}`；`crates/rurge-config/tests/secrets.rs`；`crates/rurge-dns/src/hosts.rs`（两条现有用例） | 0 | 被 `Reach` 拒绝的行；引用脚本名的检查；`E0025`、`E0026` |
| `crates/rurge-rules/src/{scripts.rs（新）,matcher.rs,engine.rs,set.rs,lib.rs}`；`crates/rurge-config/src/policy.rs`（`is_name` 公开） | 1 | `RuleScripts`；`Matcher::Script`、求值里的"需要"、一次求值里的缓存、备注 |
| `crates/rurge-dns/src/{scripts.rs（新）,hosts.rs,resolver.rs,lib.rs}`；`crates/rurge-tun/src/hooks.rs`；`crates/rurge-engine/src/{stack.rs,engine.rs}`；`crates/rurge-engine/tests/tun.rs`；`ResolverDeps` 的其余字面量 | 2 | `DnsScripts`；`[Host] script:` 的一支、缓存、在途的合并 |
| `crates/rurge-http/src/{scripts.rs（新）,engine.rs,lib.rs}`，`rewrite/url.rs`（`candidates` 的可见性）；`crates/rurge-engine/src/http.rs`（`scripts: None`） | 3 | HTTP 的类型与 `HttpScripts`；请求一侧的挂点 |
| `crates/rurge-http/src/{engine.rs,scripts.rs}` | 4 | 应答一侧的挂点 |
| `docs/api/phase5.md`、`docs/surge-compatibility-matrix.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md` | 5 | 收尾文档 |

模块的名字与拆法可以照实际调整，调了记进修正记录。

---

## Task 0：开工前核对与基线，引用脚本名的检查

**做什么**：

1. **核对**（P1）：对着开工时的 `HEAD` 核对本计划引的名字、签名、行号与数，把对不上的逐条记进「执行期修正记录」（写"核对"），**单独提交一次**（`docs: 阶段 5 / M3a 任务 0：开工前核对（修正记录第 1 ～ N 行）`），再写代码。核对之前先跑一遍全量门禁，结果是 M3a 的基线，写进报告与第一行记录。报告里照 P1 ② 把后面各任务要用的现有代码按任务分节抄出来。
2. **`rurge-config`**：`script::parse` 多交回被 `Reach` 拒绝的行的名字与类型（P2 ①）；`config.rs` 里新的检查（P2 ② ～ ⑤）；两个错误码与它们的提示（P2 ⑥）。
3. **现有用例**：P8 的表里任务 0 的三条，照表改。

**接口**：

```rust
// crates/rurge-config/src/script.rs

/// What the reader of `[Script]` gives: the scripts it kept, and the lines it
/// dropped only because `Reach` refuses their local path (phase 5 M3 design
/// 3.3). `refused` serves the check of the names `SCRIPT` rules and
/// `[Host]` entries reference and nothing else: it takes no name and is in no
/// list of scripts.
#[derive(Debug)]
pub struct Parsed {
    pub scripts: Vec<Script>,
    pub refused: Vec<Refused>,
}

/// A `[Script]` line dropped for its local path alone (`W0033`): its name and
/// its type as `SCRIPT_TYPES` writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub name: String,
    pub kind: &'static str,
}

pub fn parse<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    base_dir: &Path,
    diags: &mut Diagnostics,
) -> Parsed;

// crates/rurge-config/src/config.rs（私有）

/// `E0025` and `E0026`: the scripts the `SCRIPT` rules — at any depth of
/// `AND` / `OR` / `NOT`, in `[Rule]` and in the inline sets — and the
/// `script:` values of `[Host]` reference (phase 5 M3 design 3.1, 3.2, 11).
fn script_references(config: &Config, refused: &[script::Refused], diags: &mut Diagnostics);

// crates/rurge-config/src/diagnostic.rs（`codes`，接在 `E_SET_KIND_CONFLICT` 之后）
pub const E_UNKNOWN_SCRIPT_REF: &str = "E0025";
pub const E_SCRIPT_TYPE_MISMATCH: &str = "E0026";
```

**用例**（文字照「表后的原文」；`config.rs` 的新用例放在它已有的测试模块里，名字都以 `script_ref` 开头，好用一个过滤词选中）：

- `crates/rurge-config/src/config.rs` 的测试模块（先红：`script_references` 先写成什么也不做，看用例红在期望上）。每条用 `from_text` 载入一段 Profile，`[Script]` 的 `script-path` 写回环上的 URL（`http://127.0.0.1/<名>.js`），载入时不读文件、不下载；断言 `E0025`、`E0026` 的码、消息与行号：
  1. `script_refs_name_scripts_that_exist`：`[Rule]` 的 `SCRIPT,nope,DIRECT` → `E0025`、消息 R1、在这一行；`[Script]` 有 `nope` 而类型是 `dns` → `E0026`、消息 R3 带 `dns`；有 `nope` 而类型是 `rule` → 没有这两个码，载入没有错误。
  2. `script_refs_are_looked_for_at_every_depth`：`AND,((SCRIPT,a),(DEST-PORT,443)),DIRECT`、`OR,((DOMAIN,x.test),(NOT,((SCRIPT,b)))),DIRECT` 与 `NOT,((SCRIPT,c)),DIRECT` 三行、三个名字都没有定义 → 三条 `E0025`，各在自己那一行，名字各是 `a`、`b`、`c`；一段 `[Ruleset Inline]`（内联规则集）里一行 `SCRIPT,d` 而 `d` 没有定义 → 一条 `E0025`，位置是这一节的位置（同 `E0024` 对内联规则集的写法）。
  3. `script_refs_in_host_name_dns_scripts`：`[Host]` 的 `*.x.test = script:nope` → `E0025`、消息 H1 带键 `*.x.test`；`nope` 是 `rule` 类型 → `E0026`、消息 H3 带 `rule`；`DOMAIN-SET:http://127.0.0.1/d.txt = script:nope` 的键照 `raw_key` 写出；`nope` 是 `dns` 类型 → 没有这两个码。
  4. `script_refs_compare_names_as_written`：`[Script]` 有 `Probe`（`rule`），`SCRIPT,probe,DIRECT` → `E0025`（区分大小写）；`[Host]` 的 `x.test = script:` → 一条 `E0025`，消息是 H2（空的名字不写出来，P2 ⑤）。
  5. `script_refs_count_a_line_refused_by_reach`：模块的叠加之外，经已有的帮手让一段 `[Script]` 的 `Origin` 是下载到的文本（`Reach` 拒绝本机路径，P2 ④ 说怎样造）：一行 `r = type=rule, script-path=r.js` 被拒（`W0033`），`SCRIPT,r,DIRECT` 不报 `E0025`；同样被拒的 `d = type=dns, script-path=d.js`，`SCRIPT,d,DIRECT` 照报 `E0026`、消息带 `dns`；`Config::scripts` 里没有 `r` 与 `d`。
  6. `script_refs_do_not_count_a_line_that_was_not_kept`：`[Script]` 一行 `w = type=nope, script-path=http://127.0.0.1/w.js`（类型不认，`W0050` 一类的不合的行，P2 ③）→ `SCRIPT,w,DIRECT` 报 `E0025`。
  7. `script_refs_leave_rule_set_files_alone`：临时目录里一个规则集文件 `local.list`，内容 `SCRIPT,nope`；`RULE-SET,local.list,DIRECT` → 载入没有 `E0025`。
  8. `script_refs_keep_e0014_for_pre_matching`：`SCRIPT,s,REJECT,pre-matching` 而 `s` 定义了（`rule`）→ 照旧 `E0014`，没有 `E0025`、`E0026`（设计第 3.4 节；不要求先红）。
- 模块（同一个测试模块或 `crates/rurge-config/src/module/load.rs` 已有的测试模块，照那里叠模块的帮手写）：
  9. `script_refs_in_a_module_keep_it_unlaid`：模块里一行 `SCRIPT,nope,DIRECT`（`[Rule]`）、`nope` 哪里都没有 → 这个模块不叠、报告里带 `load-error`，Profile 照常载入、没有错误。
  10. `script_refs_see_a_module_script_that_shadows_one_of_the_profile`：Profile 有 `s`（`rule`）与 `SCRIPT,s,DIRECT`；模块的 `[Script]` 有同名的 `s`（`dns`）→ 叠这个模块的那一遍有 `E0026`，模块不叠、带 `load-error`；Profile 单独那一遍没有错误，载入的结果里 `s` 是 Profile 的 `rule`。
  11. `script_refs_of_the_profile_alone_need_its_own_scripts`：Profile 的 `SCRIPT,m,DIRECT` 引用只在模块里定义的 `m` → Profile 单独的那一遍报 `E0025`（同 `E0007` 的先例，设计第 3.2 节），载入失败。
- `crates/rurge-config/tests/secrets.rs`：
  12. `a_script_reference_that_is_no_name_shows_no_secret`：`SCRIPT,https://u:S3CR3T@h.test/x,DIRECT` 与 `[Host]` 的 `x.test = script:https://u:S3CR3T@h.test/y`（名字的位置上写一个带 `MARKER` 的链接）→ 各一条 `E0025`，消息是 R2 与 H2；`leaks` 在全部诊断的文字里找不到 `S3CR3T`（照文件里 `a_name_that_is_none_is_neither_quoted_nor_shown` 的写法；不要求先红，但做一次改坏验证：临时让消息照写名字，看它红在 `leaks` 上，再改回来）。

**判据**：

- 上面十二条绿；`config.rs`、`script.rs`、`host.rs`、`module/` 的现有用例照旧绿（P8 的三条除外，照表改）。
- 语料库与模块例子的快照一个字不变（`kitchen-sink.conf` 的 `SCRIPT,ssid-rule` 与 `script:dnspod` 引的名字与类型都对）。
- `Config::scripts`、`[Script]` 的诊断与 `GET /v1/scripting` 一个字不变：`parse` 只多交回 `refused`。
- 门禁过，结果行数同基线（97），通过的数比基线多 12。

**提交**：先是核对的 `docs:` 提交；之后 `feat(config): SCRIPT 规则与 [Host] 的 script: 引用的脚本名要存在、类型要对（E0025、E0026）`。

---

## Task 1：`SCRIPT` 规则（`rurge-rules`）

**做什么**：`SCRIPT` 规则编译成自己的匹配器；有宿主的求值在它要跑的时候停下来、由驱动跑脚本、把答复记进这次求值的缓存再求一次；没有宿主时与 `ad0e58c` 一样（设计第 4.2、5 节，P3）。

1. 新文件 `crates/rurge-rules/src/scripts.rs`：trait 与它的输入、答复（P3 ①），`lib.rs` 加 `pub mod scripts;` 并把三个名字转出。
2. `matcher.rs`：`Verdict::NeedsScript`、`Matcher::Script`、`EvalCtx` 的三样、`still_needs` 多一个参数（P3 ② ～ ④）；`AND` / `OR` / `NOT` 与 `set.rs` 照传别的需要的样子传它。
3. `engine.rs`：`RuleEngine::with_scripts`；`run` 里每一条规则的求值改成循环（P3 ⑤），脚本的备注（P3 ⑥）；`verdict_name` 多一种。
4. `crates/rurge-config/src/policy.rs`：`is_name` 改成 `pub`（P3 ⑦）。只改可见性。

**接口**：

```rust
// crates/rurge-rules/src/scripts.rs（新文件）

/// What a `SCRIPT` rule's script is given (phase 5 M3 design 4.2, 5.8): the
/// session, the process that opened it once the evaluation knows it, and the
/// addresses of the destination only for a rule written with
/// `requires-resolve` (design 5.4). Holds the session's URL and the process
/// path, so it has no `Debug`.
pub struct RuleScriptInput<'a> {
    pub session: &'a SessionInfo,
    pub process: Option<&'a ProcessInfo>,
    pub resolved: Option<&'a ResolvedAddrs>,
}

/// What the host says of one run: matched or not, or no effect with why
/// (a runner's outcome name or why the result could not be read).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleAnswer {
    Matched(bool),
    NoEffect(String),
}

/// Runs the `rule` script of a name for an evaluation; the engine's host in
/// phase 5 M3b, a test double before. No time limit of its own: the
/// script's `timeout` bounds it (design 4.1).
pub trait RuleScripts: Send + Sync {
    fn run<'a>(&'a self, name: &'a str, input: RuleScriptInput<'a>) -> BoxFuture<'a, RuleAnswer>;
}

// crates/rurge-rules/src/matcher.rs
pub enum Verdict { Match, NoMatch, NeedsResolve, NeedsProcess, NeedsConnection,
                   /// The rule cannot be decided before a script has run.
                   NeedsScript }
pub enum Matcher { /* 已有的各种 */ Script(Arc<str>), /* … */ }
pub(crate) fn still_needs(connection: bool, process: bool, resolve: bool, script: bool)
    -> Option<Verdict>;

// crates/rurge-rules/src/engine.rs
impl RuleEngine {
    /// Makes the `SCRIPT` rules run their scripts through `scripts`. An
    /// engine never given one does not run them: a `SCRIPT` rule does not
    /// match and says so in a note, as before phase 5 M3 (design 5.1 step 1).
    pub fn with_scripts(self, scripts: Arc<dyn RuleScripts>) -> RuleEngine;
}

// crates/rurge-config/src/policy.rs
pub fn is_name(name: &str) -> bool; // 原来是 pub(crate)，函数体不变
```

**用例**（`crates/rurge-rules/src/engine.rs` 的测试模块；名字都以 `script_` 开头，好用 `engine::tests::script` 选中；先红：`Matcher::Script` 的求值先写成照旧交回不匹配、`with_scripts` 先只存不用，看用例红在期望上）。替身照 P3 ⑧ 写在同一个测试模块里；Profile 照这个模块的 `load` 帮手载入（它断言没有错误，所以每个被引用的名字都要在 `[Script]` 里定义成 `type=rule`，`script-path` 写 `http://127.0.0.1/<名>.js`）：

1. `script_rules_without_a_host_do_not_match`（不要求先红，钉住现状）：没有 `with_scripts` 的引擎，`SCRIPT,s,REJECT` 在前、`FINAL,DIRECT` → 落到 `FINAL`；备注里恰好有 N4 一条；第二次求值的备注里没有它（同已有的"每条规则一次"）。
2. `script_rules_take_the_hosts_answer`：替身对 `s` 答 `Matched(true)` → 这条规则命中（`matched` 是它的下标），备注有 N1；换成 `Matched(false)` → 落到下一条，备注 N2；换成 `NoEffect("timeout")` → 落到下一条，备注 N3、`{why}` 是 `timeout`。三种都没有 N4。
3. `script_rules_run_a_name_once_per_evaluation`：`SCRIPT,s,P1` 与 `SCRIPT,s,P2` 两行、替身答 `Matched(false)` → 一次求值里替身被调一次，备注里 N2 只一条；同一个引擎再求一次 → 替身共被调两次，第二次的备注里也有 N2（脚本的备注每次求值都写，不受"每条规则一次"的限制）。
4. `script_rules_skip_what_another_part_decides`：`AND,((SCRIPT,a),(DOMAIN,b.test)),P` 对目标 `c.test` → 替身没有被调、这条不中；`OR,((SCRIPT,a),(DOMAIN,b.test)),P` 对目标 `b.test` → 替身没有被调、这条命中。
5. `script_rules_run_each_script_of_a_rule_in_turn`：`OR,((SCRIPT,a),(SCRIPT,b)),P`、替身都答 `Matched(false)` → 先 `a` 后 `b` 各被调一次，两条 N2，这条不中；`b` 答 `Matched(true)` → 命中。
6. `script_rules_under_not`：`NOT,((SCRIPT,a)),P`：`Matched(true)` → 不中；`Matched(false)` → 命中；`NoEffect("missing")` → 命中（不匹配取反，设计第 5.1 节第 2 步）。
7. `script_rules_in_a_rule_set_run_too`：`[Ruleset Inline]` 里一行 `SCRIPT,a`、`RULE-SET,Inline,P`：`Matched(true)` → 命中，`sub_rule` 是 `Inline` 的那一行；`NoEffect("missing")` → 不中、备注 N3 带 `missing`。
8. `script_rules_ask_for_the_process_first`：`evaluate_with_process`，进程的替身数被问的次数并交回一个带 `path` 的 `ProcessInfo`；`SCRIPT,a,P1`、`PROCESS-NAME,x,P2`、`SCRIPT,b,P3` 三行都不中 → 进程只被问一次，替身两次收到的 `process` 都是它；会话自己带着进程（`SessionInfo::process` 有值）时进程的替身没有被问，替身收到的是会话的那个。
9. `script_rules_with_requires_resolve_get_the_addresses`：目标 `x.test`，`SCRIPT,a,P,requires-resolve`，解析的替身用这个模块已有的 `Counting` → 解析一次，替身收到的 `resolved` 是那个答案，`Decision::resolved` 也是；目标是 `192.0.2.7`（只写进会话，不拨号）→ 解析器是已有的 `Panicking`、没有被调，替身收到的 `resolved` 是只有这个地址的 `ResolvedAddrs`。
10. `script_rules_without_requires_resolve_get_no_addresses`：`IP-CIDR,10.0.0.0/8,P1` 在前（让这次求值解析过）、`SCRIPT,a,P2` 在后 → 解析一次，替身收到的 `resolved` 是 `None`；`SCRIPT,a,P2` 在前、`SCRIPT,a,P3,requires-resolve` 在后、`a` 答 `Matched(false)` → 替身只被调一次（第二行用这次求值的缓存），解析器一次也没被调；`[Ruleset Inline]` 里一行 `SCRIPT,a`、`RULE-SET,Inline,P,requires-resolve`，解析器是 `Panicking` → 没有被调，替身收到的 `resolved` 是 `None`（规则集里的 `SCRIPT` 不为脚本解析，设计第 5.7 节、P3 ④）。
11. `script_rules_with_requires_resolve_follow_dns_failed`：解析器是已有的 `NoResolve`（答 `DNS disabled`）→ 替身没有被调；`FINAL,P,dns-failed` 时决定是它、`reason` 是 `DnsFailedFallback`；`FINAL` 不带 `dns-failed` 时 `outcome` 是 `DnsFailed`；跟踪里这条规则一步、`verdict` 是 `dns-failed`；备注里有已有的 `DNS lookup for x.test failed: …` 一条。
12. `script_rules_leave_the_trace_one_step_a_rule`：`evaluate_traced` 不能注入进程，用 `with_scripts` 的引擎：`SCRIPT,a,P1`（答 `Matched(false)`）、`SCRIPT,b,P2`（答 `Matched(true)`）→ 跟踪恰好两步，`verdict` 依次是 `no-match`、`match`。
13. `script_rules_do_not_run_in_the_pre_pass`：`[Ruleset Inline]` 里一行 `SCRIPT,a`、`RULE-SET,Inline,REJECT,pre-matching`、替身答 `Matched(true)` → `pre_match(&s, PreMatchLayer::Syn)` 与 `pre_match(&s, PreMatchLayer::Dns)` 都是 `None`、替身没有被调；`evaluate` → 替身被调一次，命中这条，`reason` 是 `Rule`（写的位置上命中，不是 `PreMatching`），备注里有 N1、没有 N4（有宿主时预匹配那一遍不推 N4，P3 ⑤）。
14. `script_rule_notes_show_no_text_that_is_no_name`：规则集文件里的 `SCRIPT` 载入时不查（任务 0）：用例里写一个 `SetLookup`，把 `RULE-SET,http://127.0.0.1/s.list,P` 的集合交成一段文字 `SCRIPT,https://u:S3CR3T@h.test/x` 经 `set_format::parse_set` 读出、`CompiledSet::compile` 编译的集合（照这个模块 `InlineSets` 里内部集合的写法）；替身对任何名字答 `NoEffect("missing")` → 备注里有 N7（不带名字），全部备注的文字里没有 `S3CR3T`；替身答 `Matched(true)` 时备注是 N5，答 `Matched(false)` 时是 N6（P3 ⑥）。

**判据**：

- 十四条绿；`rurge-rules` 已有的用例照旧绿（没有要改期望的：P8 的表里任务 1 没有行）。
- `rurge-dns`、`rurge-engine`、`rurge` 不改一行就编得过、用例照旧绿（它们不调 `with_scripts`）。
- 循环跑二十遍：`cargo test -j 4 --workspace --lib -- engine::tests::script`，二十遍全过（这些用例不计时，循环是为了确认没有依赖调度的次序），结果写进报告。
- 门禁过，结果行数 97，通过的数比任务 0 之后多 14。

**提交**：`feat(rules): SCRIPT 规则经注入的宿主跑脚本（还没有宿主：照旧不匹配）`。

---

## Task 2：`[Host]` 的 `script:`（`rurge-dns`，另有 `rurge-tun` 的一支）

**做什么**：注入了宿主的解析器把 `[Host]` 的 `script:` 读成查找的一支：跑脚本、照三种答复交回，带 `ttl` 的记进主缓存，同一对（脚本名，名字）同时只跑一次；没有宿主时与 `ad0e58c` 一样给 `W0027`、跳过整条，只是 `W0027` 里的名字照 `E0007` 的写法（设计第 4.2、6 节，P4）。

1. 新文件 `crates/rurge-dns/src/scripts.rs`：`DnsAnswer` 与 `DnsScripts`（P4 ①）；`lib.rs` 加 `pub mod scripts;` 并转出这两个名字。
2. `hosts.rs`：`HostAction::Script(Arc<str>)`；`HostMap::build` 多一个参数 `scripts: bool`（P4 ②），两处调用（`resolver.rs` 的 `Resolver::new` 与 `hosts.rs` 测试模块的 `build()` 帮手）照改；`W0027` 的名字（P4 ⑨）。
3. `resolver.rs`：`ResolverDeps::scripts`、`HostKind::Script`（P4 ③）；`lookup_inner` 的新一支（P4 ④）；主缓存那一步不认脚本的条目（P4 ⑤）；在途的合并（P4 ⑥）；`forward` 不改（它的 `match` 已有 `_`，脚本的条目落进去、问主服务器，设计第 6.1 节）。
4. 八处 `ResolverDeps {` 字面量加 `scripts: None`（P4 ⑦）。
5. `crates/rurge-tun/src/hooks.rs`：`TunDns for rurge_dns::Resolver` 的 `mapped` 里那个 `match` 加 `HostAction::Script(_)`，交回 `None`；同一行的注释改成 `// an alias, a server, the system's or a script: not an address`。引擎的 `use-local-host-item-for-proxy`（`crates/rurge-engine/src/engine.rs` 里 `rurge_dns::hosts::HostAction::Ips(ips) =>` 那一段）已有 `_ => None`，不改。

**接口**：

```rust
// crates/rurge-dns/src/scripts.rs（新文件）

/// What the host says of one run of the script a `[Host]` `script:` entry
/// names (phase 5 M3 design 4.2, 6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DnsAnswer {
    /// At least one address. Kept in the cache for `ttl` when it is given and
    /// more than zero (design 6.3).
    Addresses { addrs: Vec<IpAddr>, ttl: Option<Duration> },
    /// Plain DNS servers to ask, at least one: the engine's host puts each
    /// address the script gives on port 53 (design 10.4), a test its own
    /// server's.
    Servers(Vec<SocketAddr>),
    /// Back to the standard resolution, with why.
    Standard(String),
}

/// Runs the `dns` script of a name for a domain; the engine's host in phase 5
/// M3b, a test double before. No time limit of its own: the script's
/// `timeout` bounds it (design 4.1).
pub trait DnsScripts: Send + Sync {
    fn run<'a>(&'a self, name: &'a str, domain: &'a str) -> BoxFuture<'a, DnsAnswer>;
}

// crates/rurge-dns/src/hosts.rs
pub enum HostAction { /* 已有的四种 */
    /// `script:<name>`: kept only when the resolver has a host to run
    /// scripts (design 6.1); without one the entry is skipped with W0027.
    Script(Arc<str>),
}
impl HostMap {
    pub fn build(entries: &[HostEntry], sets: &SetRegistry, scripts: bool, diags: &mut Diagnostics) -> HostMap;
}

// crates/rurge-dns/src/resolver.rs
pub struct ResolverDeps { /* 已有的五项 */
    /// Runs the scripts `[Host]` `script:` entries name; `None` skips those
    /// entries with W0027 (phase 5 M3 design 6.1).
    pub scripts: Option<Arc<dyn DnsScripts>>,
}
pub enum HostKind { /* 已有的五种 */ Script } // Source::Host(HostKind::Script) 显示成 host(script)
```

**用例**（名字都以 `script_` 开头；`hosts.rs` 与 `resolver.rs` 的测试模块里原来没有以 `script` 开头的用例，所以 `hosts::tests::script` 与 `resolver::tests::script` 恰好选中新的这些）。Profile 照两个模块已有的帮手载入，它们断言没有错误，所以被引用的名字都要在 `[Script]` 里定义成 `type=dns`，`script-path` 写 `http://127.0.0.1/<名>.js`；名字都是 `.test` 结尾的，`[Host]` 的条目之外另有 `dns-server` 指到测试自己的 `MockDns`（回环上），没有一个查询会离开回环。替身与带宿主的解析器的建法照 P4 ⑧。先红：`HostMap::build` 收下 `scripts` 而照旧给 `W0027`、跳过整条，`lookup_inner` 里新的一支先写成 `break`（当作没有这一条），看用例红在期望上：

`hosts.rs` 的测试模块：

1. `script_entries_without_a_host_are_skipped`（不要求先红，钉住现状）：`scripts` 为假，`[Host]` 里 `a.test = script:s` 在前、`*.test = 10.0.0.1` 在后 → 恰好一条 `W0027`，消息是 D2；`a.test` 查到的是后一条的 `Ips`（跳过之后后面的条目接着匹配，设计第 6.1 节）。
2. `script_entries_with_a_host_are_kept`：同样的 Profile、`scripts` 为真 → 没有 `W0027`；`a.test` 查到 `HostAction::Script("s")`，`b.test` 查到后一条的 `Ips`；`DOMAIN-SET:…` 的键写 `script:` 时同样是 `Script`（用这个模块已有的那个 `DOMAIN-SET` 的写法）。
3. `script_names_that_are_not_names_are_not_shown`（凭据）：`[Script]` 里定义一个名字是 `https://u:MARKER@h.test/x` 的 `dns` 脚本（现代写法，名字是 `=` 之前的整段），`[Host]` 里 `a.test = script:https://u:MARKER@h.test/x`，`scripts` 为假 → 恰好一条 `W0027`，消息是 D3，全部诊断的文字里没有 `MARKER`（P4 ⑨）。

`resolver.rs` 的测试模块：

4. `script_entries_answer_with_addresses`：替身对 `s` 答 `Addresses { addrs: [10.0.0.1, fd00::1], ttl: None }` → `lookup("a.test")` 得到这两个地址，`source` 是 `Source::Host(HostKind::Script)`、它的 `to_string()` 是 `host(script)`；再查一次 → 替身共被调两次（不带 `ttl` 不进缓存）、`cache_snapshot()` 里没有 `a.test`；`ttl: Some(Duration::ZERO)` 同样两次、不进缓存；`host_lookup("a.test")` 的 `action` 是 `HostAction::Script("s")`（引擎的 `use-local-host-item-for-proxy` 只认 `Ips`，所以不受影响，设计第 6.1 节）。
5. `script_answers_with_a_ttl_are_cached`（`#[tokio::test(start_paused = true)]`）：`ttl: Some(60 秒)`、地址 `10.0.0.1` → 第一次 `source` 是 `host(script)`；第二次 `source` 是 `Source::Cache { stale: false }`、替身仍只被调一次；`cache_snapshot()` 里 `a.test` 一项的 `source` 是 `script:s`、`v4` 是 `[10.0.0.1]`、`v6` 是空的；`tokio::time::advance(61 秒)` 之后第三次 → 替身被调第二次，`source` 是 `host(script)`（过期的不给、也不先给旧的再刷新，设计第 6.3 节）。
6. `script_answers_with_servers_ask_them`：`MockDns` 设 `a.test` → `10.0.0.9`（TTL 60），替身答 `Servers(vec![mock.addr()])` → 得到 `10.0.0.9`，`source` 是 `host(script)`，`mock` 被问了 `a.test`；`cache_snapshot()` 里没有 `a.test`；再查一次 → `mock` 对 `a.test` 的 A 查询共两次（不进缓存）。
7. `script_answers_standard_fall_back`：Profile 的 `dns-server` 是 `mock`、`mock` 设 `a.test` → `10.0.0.9`，`[Host]` 里 `a.test = script:s` 在前、`*.test = 10.0.0.1` 在后，替身答 `Standard("missing")` → 得到 `10.0.0.9`（问了主服务器，不是后一条的 `10.0.0.1`），`source` 是 `Source::Upstream(..)`；`cache_snapshot()` 里 `a.test` 一项的 `source` 不以 `script:` 开头（标准的解析照常记进缓存）。
8. `script_entries_out_of_date_are_not_served`（`start_paused`）：`dns-server` 是 `mock`（设 `a.test` → `10.0.0.9`），替身先答 `Addresses { [10.0.0.1], ttl: 60 秒 }` → 查一次、进缓存；`advance(61 秒)`，替身改答 `Standard("disabled")` → 再查得到 `10.0.0.9`、`source` 是 `Source::Upstream(..)`，不是 `Cache { stale: true }`（标准解析的主缓存那一步不认来源是 `script:` 的条目，P4 ⑤）；`cache_snapshot()` 里 `a.test` 的 `source` 换成了主服务器的名字。
9. `script_ttls_too_large_do_not_panic`（`start_paused`）：`ttl: Some(Duration::MAX)` 与 `Some(Duration::from_secs(u64::MAX))` 各一次（两个名字）→ 都得到地址、不 panic；`cache_snapshot()` 里两项的 `expires_in` 都不大于 `2147483647` 秒（P4 ④ 第 3 步）。
10. `script_runs_are_coalesced`：替身扣住 `s` 的答复；同时起两次 `lookup("a.test")`（`tokio::spawn`）→ 等替身说开始跑了，再等 200 毫秒（"断言什么都没发生"的固定等待，注释写它等的是第二次查找排进在途的表）→ 替身只被调一次；放行（答 `Addresses { [10.0.0.1], ttl: None }`）→ 两次都得到 `10.0.0.1`，替身仍只被调一次。每一步的等待都有上限（`tokio::time::timeout` 5 秒）。
11. `script_runs_after_a_cancelled_first`：替身扣住；起查找甲，等替身说开始跑了；起查找乙，等 200 毫秒（同上）；`abort()` 甲 → 乙自己去跑：在 5 秒之内替身被调第二次；放行 → 乙得到答复（设计第 6.4 节：第一个调用方消失了，等的那一个自己去跑）。
12. `script_runs_bypassing_the_cache_do_not_wait`：替身扣住；起普通的查找甲，等替身说开始跑了；起带 `bypass_cache: true` 的查找乙 → 在 5 秒之内替身被调第二次（乙不等甲）；放行 → 两次都得到答复。
13. `script_entries_are_not_forwarded`（不要求先红，钉住设计第 6.1 节）：`dns-server` 是 `mock`、`mock` 设 `a.test` → `10.0.0.9`，`forward(&query_wire(7, "a.test", 1, None))` → 答复来自 `mock`（`mock` 被问了 `a.test`），替身没有被调。
14. `script_lookups_ask_for_the_name_after_aliases`：`[Host]` 里 `b.test = a.test`、`a.test = script:s` → `lookup("B.Test.")` 时替身收到的 `domain` 是 `a.test`（规范化、跟过别名之后的名字，设计第 6.2 节）；替身收到的 `name` 是 `s`。
15. `script_lookups_log_at_debug`：照这个模块已有的抓事件的写法（`rurge_net::testing::Events`、`events.of("rurge_dns::resolver")`），三种答复各查一次 → 每次恰好一个 DEBUG 事件，消息是 D1，`host` 是 `a.test`、`script` 是 `s`、`answer` 依次是 `addresses`、`servers`、`standard`，`standard` 那一次另有 `why` 是 `missing`、前两次没有 `why`；名字是 `https://u:MARKER@h.test/x` 的脚本那一次 `script` 是 `-`，事件的文字里没有 `MARKER`。

`crates/rurge-engine/tests/tun.rs`：

16. `script_entries_are_not_mapped`（不要求先红：不写那一支就编不过）：照 `crates/rurge-dns/tests/resolver.rs` 的 `resolver_saying` 在 `tempfile::tempdir()` 里建一个解析器，`ResolverDeps::scripts` 是一个对任何名字都答 `Addresses { [10.0.0.1], ttl: None }` 的替身（写在这个文件里，几行），`[Host]` 里 `a.test = script:s`、`b.test = 10.0.0.2` → `rurge_tun::TunDns::mapped(&*resolver, "a.test")` 是 `None`，`mapped("b.test")` 是 `Some(vec![10.0.0.2])`；替身没有被调（`mapped` 不跑脚本，设计第 6.5 节）。

**判据**：

- 十六条绿；`rurge-dns` 已有的用例照旧绿，P8 的表里任务 2 的行照改（只有 `HostMap::build` 多的那个参数）。
- `rurge-tun`、`rurge-engine`、`rurge` 与 `tests/interop` 只多 `scripts: None` 与 `mapped` 的一支，用例照旧绿。
- 循环跑二十遍：`cargo test -j 4 --workspace --lib -- resolver::tests::script`，二十遍全过（第 10 ～ 12 条会扣住、等待，照 `CLAUDE.md`「测试约定」提交前循环），每一遍的用时写进报告。
- 门禁过，结果行数 97，通过的数比任务 1 之后多 16。

**提交**：`feat(dns): [Host] 的 script: 经注入的宿主跑脚本（还没有宿主：照旧 W0027）`。

---

## Task 3：HTTP 的类型与 `http-request` 脚本（`rurge-http`，另有引擎的一个字段）

**做什么**：`rurge-http` 多一个 `scripts` 模块（设计第 4.2 节的类型与 `HttpScripts`；应答一侧的类型也在这里定，任务 4 用），`Routed::Go` 多一个 `scripts`。注入了宿主的请求在 URL Rewrite 与 Map Local 之后选一个 `http-request` 脚本、为它缓冲正文，在请求的 Body Rewrite 之后、取上游连接之前交给宿主，照答复原样继续、中止、直接答复或套用改动；套用之前检查头与帧，读不懂的失败就关（设计第 4.2、4.3、7、9 节，P5）。引擎在 M3a 里总给 `scripts: None`，所以这一切只有用例的替身走到。

1. 新文件 `crates/rurge-http/src/scripts.rs`：接口块里的类型（六个带头、正文或 URL 的手写 `Debug`，P5 ⑫）、`HttpScripts`、`HttpScripting` 与它的 `new`；另有把脚本交回的头读成 `HeaderMap` 的函数与帧的检查（P5 ⑦），是 `pub(crate)`。`lib.rs` 加 `pub mod scripts;`。
2. `engine.rs`：`Routed::Go` 多 `scripts: Option<Arc<HttpScripting>>`（P5 ①）；`serve` 解构它，两种把 `rewrite` 置成 `None` 的请求同样把它置成 `None`；选脚本（P5 ②）、缓冲（P5 ③）、挂点与输入（P5 ④）、套用（P5 ⑤ ～ ⑧）、备注（P5 ⑨）。
3. `crates/rurge-engine/src/http.rs` 建 `Routed::Go` 的那一处加 `scripts: None`，同一行注释 `// no script host until phase 5 M3b`；`crates/rurge-http/src/engine.rs` 测试模块的 `Fake` 多一个设置与替身（P5 ⑩）。

**接口**：

```rust
// crates/rurge-http/src/scripts.rs（新文件）

/// Headers a script gives back: each name with its value's bytes, in the
/// order it gave them (phase 5 M3 design 4.2, 9.3).
pub type Fields = Vec<(String, Vec<u8>)>;

/// What an `http-request` script is given (design 7.4). Its `Debug` is
/// written by hand, as for every type here that holds headers, a body or a
/// URL: header names only, a body's length only, a URL only as
/// `rurge_config::remote::origin` shows it (design 12).
#[derive(Clone)]
pub struct RequestInput {
    /// The request's record id; its response script gets the same.
    pub id: u64,
    /// The URL after URL Rewrite.
    pub url: String,
    pub method: Method,
    /// The end-to-end headers; an HTTP/2 request's authority as `host`.
    pub headers: HeaderMap,
    /// Only when the script requires the body and it was buffered, is not
    /// empty and, unless the script is in binary mode, is UTF-8.
    pub body: Option<Bytes>,
}

/// What an `http-response` script is given (design 8).
#[derive(Clone)]
pub struct ResponseInput {
    pub id: u64,
    pub url: String,
    pub method: Method,
    pub request_headers: HeaderMap,
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Option<Bytes>,
}

/// A direct answer from an `http-request` script.
#[derive(Clone)]
pub struct Reply {
    pub status: Option<u16>,
    pub headers: Option<Fields>,
    pub body: Option<Bytes>,
}

/// What the host read from one run of an `http-request` script (design 4.3).
#[derive(Clone)]
pub enum RequestAnswer {
    /// All three `None`: go on unchanged.
    Change { url: Option<String>, headers: Option<Fields>, body: Option<Bytes> },
    Respond(Reply),
    Abort,
    /// Go on unchanged, with why.
    NoEffect(String),
    /// What it gave cannot be read: fail closed (design 9.2).
    Invalid(String),
}

/// The same for an `http-response` script.
#[derive(Clone)]
pub enum ResponseAnswer {
    Change { status: Option<u16>, headers: Option<Fields>, body: Option<Bytes> },
    Abort,
    NoEffect(String),
    Invalid(String),
}

/// An answer with the script's `console` lines when it runs with `debug`.
#[derive(Clone)]
pub struct Answered<A> {
    pub answer: A,
    pub log: Vec<String>,
}

/// Runs the HTTP scripts; the engine's host in phase 5 M3b, a test double
/// before. No time limit of its own: the script's `timeout` bounds it
/// (design 4.1).
pub trait HttpScripts: Send + Sync {
    fn request<'a>(&'a self, script: &'a Arc<Script>, input: RequestInput)
        -> BoxFuture<'a, Answered<RequestAnswer>>;
    fn response<'a>(&'a self, script: &'a Arc<Script>, input: ResponseInput)
        -> BoxFuture<'a, Answered<ResponseAnswer>>;
}

/// One generation's HTTP scripts and their host, handed to each request in
/// `Routed::Go` (design 7.1).
pub struct HttpScripting {
    pub requests: Vec<Arc<Script>>,
    pub responses: Vec<Arc<Script>>,
    pub host: Arc<dyn HttpScripts>,
}

impl HttpScripting {
    /// Keeps the `http-request` and `http-response` scripts in their order;
    /// `None` when there is neither.
    pub fn new(scripts: impl IntoIterator<Item = Arc<Script>>, host: Arc<dyn HttpScripts>)
        -> Option<HttpScripting>;
}

/// At most this many `console` lines of one run become notes, each cut at
/// `LOG_LINE_MAX` bytes on a character's boundary and ending with `CUT`
/// (design 9.5; the same values as `rurge-script`'s log file, which this
/// crate does not depend on).
pub(crate) const LOG_LINES: usize = 16;
pub(crate) const LOG_LINE_MAX: usize = 512 * 1024;
pub(crate) const CUT: &str = " [truncated]";

// crates/rurge-http/src/engine.rs（不派生 Debug，照旧）
pub enum Routed<R, K> {
    Go {
        /* 已有的 route、key、pages、rewrite、capture 照旧 */
        /// The generation's HTTP scripts and their host; `None` when there is
        /// no host, no such script, or the request is one that is not scripted
        /// (phase 5 M3 design 7.1).
        scripts: Option<Arc<HttpScripting>>,
    },
    /* Refused 照旧 */
}
```

**用例**（第 6 条在 `crates/rurge-http/src/scripts.rs` 的测试模块里，其余都在 `crates/rurge-http/src/engine.rs` 的测试模块里；名字里都有 `request_script`，原有的用例名里没有这个词，所以过滤词 `request_script` 恰好选中新的这些）。Profile 的文字由帮手 `scripting` 载入（P5 ⑩），脚本都写成 `type=http-request`、`script-path=http://127.0.0.1/<名>.js`（URL 的脚本，载入时不读文件）；连接、上游都是测试自己的回环上的，名字都以 `.test` 结尾，`Fake` 的 `dial` 总是连到用例给的那一个回环地址，没有一个请求会离开回环。缺省的 Profile：`s = type=http-request, pattern=^http://a\.test/, script-path=http://127.0.0.1/s.js`，请求 `GET /x HTTP/1.1` 带 `Host: a.test`（URL 是 `http://a.test/x`），经 `connected(Entry::Sniffed, addr)`（连接的目标是 `target.test:80`）。替身的答复缺省是三者都没有的 `Change`。

分四组做，每组先写这一组的用例、跑出红的日志，再写这一组的实现（P5 ⑪ 写了每组实现的范围）。骨架：`scripts.rs` 的类型与 `HttpScripting::new` 写好（那六个类型在骨架里先 `#[derive(Debug)]`，第 6 条因此红在 `MARKER` 上，(a) 的实现换成手写的），`Routed::Go` 多了字段、`serve` 解构了它却不用（宿主从不被调）。

(a) 选脚本与不跑的请求：

1. `request_scripts_see_the_request`：脚本带 `requires-body=true`；客户端发 `POST /x`，头里有 `Host: a.test`、`Content-Length: 3`、`X-E2e: 1`、`Proxy-Authorization: Basic MARKER`、`Connection: keep-alive, X-Hop`、`X-Hop: 1`、`Keep-Alive: timeout=5`，正文 `abc` → 替身恰好被调一次，脚本名 `s`；输入的 `url` 是 `http://a.test/x`、`method` 是 `POST`、`id` 等于这个请求的记录的 `id()`、`body` 是 `abc`；`headers` 里有 `host`、`content-length`、`x-e2e`，没有 `proxy-authorization`、`connection`、`keep-alive`、`x-hop`（P5 ④）；上游收到的请求与没有脚本时一样（`Proxy-Authorization` 照阶段 4 在嗅探的连接上照发）；记录 `Completed`，备注里没有以 `http-request script` 开头的。
2. `only_the_first_matching_request_script_runs`：三个脚本依次是 `s1`（`pattern=^http://nothing\.test/`）、`s2`（`pattern=^http://target\.test/`，只有第三个候选——连接的目标拼出的 URL——匹配）、`s3`（`pattern=^http://a\.test/`）→ 替身只被调一次、脚本名 `s2`（设计第 7.2 节）。
3. `request_scripts_match_the_url_after_url_rewrite`：Profile 另有 `[URL Rewrite]` 一行 `^http://a\.test/ http://c.test/ header`；两个脚本 `sa`（`pattern=^http://a\.test/`）在前、`sc`（`pattern=^http://c\.test/`）在后 → 替身只被调一次、脚本名 `sc`，输入的 `url` 是 `http://c.test/x`（换过目标之后只比新的 URL，P5 ②）。
4. `requests_that_are_not_scripted`（不要求先红；做完 (a) 的实现之后做改坏验证：临时去掉 `CONNECT` 与绝对形式请求行那两处把 `scripts` 置成 `None`，看它红在那两种请求上，再改回）：脚本 `s` 的 `pattern=.`（任何 URL 都匹配）；嗅探的连接上的 `CONNECT a.test:443`、带绝对形式请求行的 `GET http://a.test/x HTTP/1.1`、带 `Connection: Upgrade` 与 `Upgrade: websocket` 的 `GET /x`、Map Local 命中的请求（`[Map Local]` 一行 `^http://a\.test/m data-type=text data="m"`）、URL Rewrite `302` 命中的请求（`^http://a\.test/r http://c.test/ 302`）各一个 → 替身一次也没有被调。
5. `a_request_script_pattern_hitting_the_backtracking_limit_is_skipped`：`s1` 的 `pattern` 是一个让 fancy-regex 撞上回溯上限的表达式、URL 照它构造（照阶段 4 Body Rewrite 撞上回溯上限的那条用例的写法，Pi 在任务 0 的核对里抄出），`s2` 的 `pattern=^http://` → 替身只被调一次、脚本名 `s2`；备注里恰好一条 Q10（名字 `s1`）。
6. `request_script_values_are_debugged_without_their_values`（`scripts.rs`）：一个 `RequestInput`（`url` 是 `http://a.test/x?q=MARKER`，头里 `authorization: MARKER`，`body` 是 `MARKER`）、一个 `ResponseInput`（同样的写法、应答头里 `set-cookie: MARKER`）、一个 `Reply`（头里 `x-a: MARKER`、正文 `MARKER`）、`RequestAnswer::Change`（`url` 带 `MARKER` 的查询、头、正文都带 `MARKER`）、`ResponseAnswer::Change`（同样）、一个 `Answered`（`log` 里一行 `MARKER`）各 `format!("{:?}")` 一次 → 六段文字里都没有 `MARKER`；`RequestInput` 的那段里有 `authorization`、有 `http://a.test/…`，有正文的长度 `6`（P5 ⑫）。
7. `requests_wait_for_their_request_script_and_end_when_stopped`：替身对 `s` 扣住、永远不答（P5 ⑩ 的 `held`）→ 两秒之内替身被调了一次；此时上游没有被拨（`dials()` 是 0）；`rig.stop()` 之后两秒之内 `served` 结束、这个请求的记录结束（`finished(0)` 在两秒之内回来）、替身那个 future 被丢掉（`dropped` 是 1）。等待都有上限（P5 ⑩）。

(b) 为脚本缓冲正文：

8. `request_bodies_are_buffered_only_when_a_request_script_requires_them`：`s` 不带 `requires-body`，`POST /x` 正文 `abc` → 输入的 `body` 是 `None`，上游收到的正文是 `abc`；带 `requires-body=true` 而正文是空的（`Content-Length: 0`）→ `body` 是 `None`、没有备注。
9. `unbufferable_request_bodies_are_not_given_to_request_scripts`：`s` 带 `requires-body=true`；替身交回 `Change { headers: 客户端的端到端头加一行 x-a: 1, body: "zzz" }`。chunked 的请求（`Transfer-Encoding: chunked`、正文 `abc`）与带 `Expect: 100-continue` 的请求（`Content-Length: 3`）各一个 → 两次输入的 `body` 都是 `None`；上游收到的头里有 `x-a: 1`、正文照原来的；每个请求的备注里有 Q6 与 Q8 各一条、有 Q1（`changed the headers`）。
10. `request_bodies_over_the_request_script_limit_end_before_the_dial`：`s` 带 `requires-body=true, max-size=16`。① 只发头、`Content-Length: 17` → 连接被关（`until_eof()`），`dials()` 是 0，替身没有被调，备注有 Q13（`{limit}` 是 16）；② `Content-Length: 16` → 照常，替身拿到 16 字节；③ Profile 另有 `[Body Rewrite]` 一行把 `a` 换成 `aaaaaaaa`，正文 `aaa`（3 字节，改写之后 24 字节）→ 连接被关、`dials()` 是 0、替身没有被调、备注有 Q13（设计第 7.3 节第 3 步）。
11. `request_scripts_get_the_body_after_body_rewrite`：Profile 另有 `[Body Rewrite]` 一行把 `value` 换成 `abc`，`s` 带 `requires-body=true`，正文 `key=value` → 输入的 `body` 是 `key=abc`。
12. `request_bodies_that_are_not_utf8_reach_request_scripts_only_in_binary_mode`：正文是 `[0xff, 0xfe, 0x00]`。`s` 带 `requires-body=true` → `body` 是 `None`，备注有 Q7；替身交回的 `body` 不套用，备注有 Q8，上游收到原来的三个字节。另一个 Profile 里同样的脚本再带 `binary-body-mode=true` → `body` 是这三个字节、没有 Q7。

(c) 答复：

13. `request_scripts_without_effect_leave_the_request_alone`：替身交回 `NoEffect("the script timed out")` → 上游收到原样的请求，记录 `Completed`，备注恰好一条 Q4（`{why}` 是 `the script timed out`）。
14. `aborting_request_scripts_end_without_a_dial`：替身交回 `Abort` → 连接被关、`dials()` 是 0，记录 `Failed`，备注有 Q3。
15. `request_scripts_answer_directly`：上游用 `guarded_origin()`。替身交回 `Respond(Reply { status: Some(201), headers: Some([("x-a", "1"), ("content-length", "2"), ("connection", "close")]), body: Some("ok") })` → 客户端收到 `201`、`x-a: 1`、`content-length: 2`、正文 `ok`，应答里没有脚本给的 `connection: close`（逐跳的头丢掉，P5 ⑥）；上游没有被连过（`accepted` 是 0）；记录 `Completed`，备注有 Q2。再一个 `HEAD /x`、同样的答复 → 应答头里 `content-length: 2`、没有正文。再一个 `status: None, headers: None, body: None` → `200`、`content-length: 0`。
16. `request_script_direct_answers_that_cannot_be_written_fail_closed`：`Fake` 设了错误页（`go_pages`）。`Respond` 的五种：`status: Some(199)`、`Some(1000)`、头里 `content-length: 3` 而正文是 `ok`、头里有 `transfer-encoding: chunked`、`status: Some(204)` 而正文是 `ok` → 各给 502 错误页（页面的文字是 X1），上游没有被连过，记录 `Failed`，备注分别是 Q5 带 W9、W9、W7、W6、W3。
17. `request_scripts_change_the_url`：替身交回 `Change { url: Some("http://c.test/y?q=1") }` → `retargets()` 恰好一项，目标是 `c.test:80`；上游收到的请求行是 `GET /y?q=1 HTTP/1.1`、`Host` 仍是 `a.test`（脚本的 `url` 不改 `Host`）；记录的 URL 仍是 `http://a.test/x`；备注有 Q1（`changed the url`）。再一个 `https://c.test/y`（这个 Profile 另有一行不会匹配的 `[URL Rewrite]`——`^http://nothing\.test/ http://n.test/ header`——并用 `rewrite_of` 建出这一代的重写交给 `Fake::rewrite`，这样有对上游的 TLS 可用，P5 ⑧）→ 目标是 `c.test:443`，`retargets()` 记的那一项要对上游讲 TLS（照 URL Rewrite `header` 的那条用例怎样断言 TLS，Pi 在任务 0 的核对里抄出）。
18. `request_script_urls_that_are_not_http_fail_closed`：`Fake` 设了错误页。`url` 是 `ws://c.test/`、`not a url`、`http:///x`、没有重写的一代里的 `https://c.test/y` → 各给 502 错误页，`dials()` 是 0，`retargets()` 是空的，记录 `Failed`，备注分别是 Q5 带 W2、W1、W1、X2。
19. `request_scripts_replace_the_headers`：替身交回 `Change { headers: Some([("x-a", "1"), ("X-A", "2"), ("host", "b.test"), ("keep-alive", "timeout=1")]) }` → 上游收到的头里 `x-a` 恰好两行、依次是 `1` 与 `2`，`Host: b.test`，客户端原来的 `X-E2e` 没有了，脚本给的 `keep-alive` 没有发出；备注有 Q1（`changed the headers`）。再一个交回的头里没有 `host` → 上游收到 `Host: a.test`，备注有 Q9 与 Q1。
20. `request_script_headers_that_are_not_valid_fail_closed`：替身交回的头里依次有一行名字是 `bad name`、一行值是 `x\r\nMARKER: 1`、一行值里有 NUL → 有错误页时各给 502、没有错误页（不设 `go_pages`）时连接被关；`dials()` 都是 0，记录 `Failed`，备注分别是 Q5 带 W4、W5、W5，全部备注里没有 `MARKER`。
21. `request_scripts_change_the_body`：`s` 带 `requires-body=true`，`POST /x` 正文 `abc`。① 交回 `body: "zzzz"` → 上游收到 `Content-Length: 4` 与 `zzzz`，备注有 Q1（`changed the body`）；② 交回 `headers` 里 `content-length: 4` 与 `body: "zzzz"` → 同样照发；③ 交回 `headers` 里 `content-length: 3` 与 `body: "zzzz"` → 502，备注 Q5 带 W7；④ 交回的头里有 `transfer-encoding: chunked` → 502，W6；⑤ 交回一个 32 MiB 加一字节的 `body` → 502，W10。
22. `request_framing_without_the_whole_body_must_not_change`：`s` 不带 `requires-body`，`POST /x` 带 `Content-Length: 3`、正文 `abc`。① 交回的头照原来的端到端头、只多一行 `x-a: 1` → 照发，上游收到 `abc`；② 交回的头里 `content-length: 4` → 502，W8；③ 交回的头里没有 `content-length` → 502，W8；④ 交回的头里有 `transfer-encoding: chunked` → 502，W6。

(d) `debug` 的输出、不是名字的脚本名与 HTTP/2：

23. `request_script_debug_lines_are_noted_and_bounded`：替身交回 `Answered { answer: Change { 三者都没有 }, log: 18 行 }`，第 1 行是 `"é".repeat(300_000)`（600_000 字节）、其余是 `line 2` ～ `line 18` → 备注依次是 16 条 Q11（第 1 条的 `{line}` 是这一行在 524_288 字节之内、落在字符边界上的最长的开头接上 ` [truncated]`，其余是原样的 `line 2` ～ `line 16`）与一条 Q12（`{n}` 是 2）；`Change` 三者都没有，所以没有 Q1。再一次交回 `NoEffect("x")` 与两行 → 两条 Q11 在 Q4 之前。
24. `request_script_names_that_are_not_names_are_not_noted`（凭据）：`[Script]` 里定义一个名字是 `https://u:MARKER@h.test/x` 的 `http-request` 脚本（现代写法，名字是 `=` 之前的整段），`pattern=^http://a\.test/`；替身交回 `NoEffect("x")`、`log` 一行 `l` → 备注恰好两条：`an http-request script: l` 与 `an http-request script ended without effect (x)`，全部备注里没有 `MARKER`（P5 ⑨ 的 `{label}`）。
25. `h2_request_scripts`：`rig_h2` 的连接上 `GET http://a.test/x`（HTTP/2 的请求没有 `Host` 头）→ 输入的 `headers` 里 `host` 是 `a.test`（请求目标的 authority，P5 ④）；替身对 `/abort` 交回 `Abort` → 这个流被重置（`h2_reason_of` 是 `Some`），同一条连接上的下一个请求照常完成；替身对 `/answer` 交回 `Respond(status 201, body "ok")` → 客户端收到 `201` 与 `ok`；替身对 `/host` 交回的头里 `host: b.test` → 上游（HTTP/1.1）收到 `Host: b.test`。

**判据**：

- 二十五条绿；`rurge-http` 已有的用例照旧绿，P8 的表里任务 3 的行照改（只有 `Routed::Go` 多的那个字段）。
- `rurge-engine` 只多 `scripts: None` 一处，用例照旧绿。
- 循环跑二十遍：`cargo test -j 4 --workspace --lib -- request_script`，二十遍全过（第 7、25 条有等待，照 `CLAUDE.md`「测试约定」提交前循环），每一遍的用时写进报告。
- 门禁过，结果行数 97，通过的数比任务 2 之后多 25。

**提交**：`feat(http): http-request 脚本的挂点与结果的套用（还没有宿主）`。

---

## Task 4：`http-response` 脚本（`rurge-http`）

**做什么**：注入了宿主的请求在发出之前选一个 `http-response` 脚本、留一份请求离开时的头；上游的应答头到了、应答的 Body Rewrite 做完之后，为脚本缓冲并解开正文、交给宿主，照答复原样交付、中止或套用改动（设计第 8、9 节，P6）。类型与 trait 任务 3 已经写好；这个任务只动 `engine.rs`（与 `scripts.rs` 里共用的小函数）。引擎仍给 `scripts: None`。

1. `engine.rs` 请求一侧：任务 3 的挂点之后、取上游连接之前选应答脚本（P6 ①）；去逐跳头的那一步之后留请求的头（P6 ②）。
2. `engine.rs` 应答一侧：应答的 Body Rewrite 那个 `match` 改成两样共用一次读（P6 ③），之后是挂点、输入与套用（P6 ④ ～ ⑦）。
3. 测试模块的 `FakeHttp::response` 从 `unimplemented!()` 补成与 `request` 对称的（P6 ⑧）。

**接口**：不加公开的类型。`scripts.rs` 里任务 3 的 `fields` 与 `label` 照用；帧的检查多应答一侧的一支（P6 ⑥）。

**用例**（都在 `crates/rurge-http/src/engine.rs` 的测试模块里；名字里都有 `response_script`，过滤词 `response_script` 恰好选中它们）。写法同任务 3：缺省的 Profile 是 `s = type=http-response, pattern=^http://a\.test/, script-path=http://127.0.0.1/s.js`，请求 `GET /x HTTP/1.1` 带 `Host: a.test`，经 `connected(Entry::Sniffed, addr)`；上游是测试自己的回环上的（`origin_answering`、`recording_origin`、`guarded_origin` 等已有的帮手），缺省的应答是 `200`、`Content-Length: 3`、`X-R: 1`、正文 `abc`。替身的答复缺省是三者都没有的 `Change`。

分三组做，每组先写用例、跑出红的日志，再写实现（P6 ⑨）。

(a) 选脚本与输入：

1. `response_scripts_see_the_response`：脚本带 `requires-body=true`；请求另带 `X-E2e: 1` 与 `Proxy-Authorization: Basic MARKER`；上游的应答另带 `Connection: close` → `response` 恰好被调一次、脚本名 `s`；输入的 `url` 是 `http://a.test/x`、`method` 是 `GET`、`id` 等于这个请求的记录的 `id()`、`status` 是 200、`body` 是 `abc`；`request_headers` 里有 `host`、`x-e2e`，没有 `proxy-authorization`；`headers` 里有 `x-r`、`content-length`，没有 `connection`；客户端收到的应答与没有脚本时一样；备注里没有以 `http-response script` 开头的。
2. `only_the_first_matching_response_script_runs`：三个脚本 `s1`（不匹配）、`s2`（`pattern=^http://target\.test/`，只有连接的目标拼出的候选匹配）、`s3`（`^http://a\.test/`）→ 只调一次、脚本名 `s2`。另一个 Profile 里 `s1` 的 `pattern` 撞上回溯上限（同任务 3 第 5 条的表达式）→ 跑的是下一个，备注一条 Q10（`{label}` 是 `` http-response script `s1` ``）。
3. `response_scripts_match_the_url_the_request_went_to`：① `[URL Rewrite]` 一行 `^http://a\.test/ http://c.test/ header`，应答脚本 `sa`（`^http://a\.test/`）在前、`sc`（`^http://c\.test/`）在后 → 跑的是 `sc`，输入的 `url` 是 `http://c.test/x`；② 没有 URL Rewrite，另有一个 `http-request` 脚本，替身的 `request` 交回 `Change { url: Some("http://c.test/y") }` → 跑的是 `sc`，`url` 是 `http://c.test/y`。
4. `responses_that_are_not_scripted`（不要求先红；(a) 做完之后做改坏验证：临时把 Map Local 与请求脚本直接答复这两处返回之前各加一次对应答脚本的调用是做不到的，所以改坏的是"选应答脚本"那一处的 `!needs_h1` 条件——去掉它，看升级的那个请求红，再改回）：`pattern=.` 的应答脚本；Map Local 命中的请求、请求脚本 `Respond` 的、请求脚本 `Abort` 的、上游拒绝连接而由 rurge 给 502 错误页的（`closing_origin` 或关着的端口，照已有的那类用例）、带 `Upgrade: websocket` 而上游答 `101` 的各一个 → `response` 一次也没有被调。
5. `request_and_response_scripts_share_the_id`：一个 `http-request` 与一个 `http-response` 脚本都匹配 → 两次输入的 `id` 相等、等于记录的 `id()`；`ResponseInput::request_headers` 里有请求脚本加的 `x-a: 1`（替身的 `request` 交回的头是原来的加这一行）。
6. `responses_wait_for_their_response_script_and_end_when_stopped`：替身扣住 `response` → 两秒之内被调一次；`rig.stop()` 之后两秒之内 `served` 结束、记录结束、`dropped` 是 1。

(b) 为脚本缓冲与解开正文：

7. `response_bodies_are_buffered_only_when_a_response_script_requires_them`：不带 `requires-body` → `body` 是 `None`，客户端收到 `abc`；带它而上游的正文是空的（`Content-Length: 0`）→ `body` 是 `None`、没有备注。
8. `response_bodies_over_the_response_script_limit_stream_through`：`requires-body=true, max-size=16`。① 上游的正文 17 字节 → `response` 没有被调，客户端收到完整的 17 字节与原来的头，记录 `Completed`，备注有 A1（`{limit}` 是 16）；② 16 字节 → 被调、`body` 是那 16 字节；③ 另有 `[Body Rewrite]` 一行 `http-response ^http://a\.test/ a aaaaaaaa`，正文 `aaa` → 客户端收到 24 个 `a`，`response` 没有被调，备注有 A1。
9. `response_scripts_get_the_decoded_body_after_body_rewrite`：上游的应答是 `gzipped(b"key=value")` 带 `Content-Encoding: gzip`，脚本带 `requires-body=true`。① 没有 Body Rewrite → 输入的 `body` 是 `key=value`，输入的 `headers` 里 `content-encoding` 仍是 `gzip`；替身不改 → 客户端收到的字节与头同上游给的（仍是 gzip）。② 另有 `[Body Rewrite]` 一行把 `value` 换成 `abc` → 输入的 `body` 是 `key=abc`，输入的头里没有 `content-encoding`。
10. `undecodable_response_bodies_skip_the_response_script`：`requires-body=true`。`Content-Encoding: br`、坏的 gzip 数据（`Content-Encoding: gzip` 而正文是 `abc`）→ 各自 `response` 没有被调、客户端收到上游给的原样、备注有 A2；`max-size=16` 而上游给 `gzipped(&[b'a'; 100])` → 没有被调、备注有 A1。
11. `response_bodies_that_are_not_utf8_reach_response_scripts_only_in_binary_mode`：正文 `[0xff, 0xfe, 0x00]`。文本模式 → `body` 是 `None`、备注有 Q7（`{label}` 是应答一侧的）；`binary-body-mode=true` → `body` 是这三个字节。
12. `bodyless_responses_run_response_scripts_without_a_body`：`requires-body=true`；`HEAD /x`（上游答 `200`、`Content-Length: 3`、没有正文）、上游答 `204` 的、答 `304` 的各一个，替身交回 `Change { body: Some("zzz") }` → 三次都被调、`body` 都是 `None`；客户端收到的头与上游给的一样（`HEAD` 的 `Content-Length: 3` 还在，`204` 没有 `Content-Length`）；备注各有一条 A3，没有 Q1。

(c) 答复：

13. `response_scripts_without_effect_leave_the_response_alone`：`NoEffect("the script timed out")` → 客户端收到原样的应答，备注恰好一条 Q4。
14. `aborting_response_scripts_end_without_the_response`：① `Abort` → 客户端什么都没收到、连接被关（`until_eof()` 是空的），记录 `Failed`，备注有 Q3；② 脚本不带 `requires-body` 而替身交回 `Change { body: Some("zzz") }` → 同样被关，记录 `Failed`，备注有 A4。
15. `response_scripts_change_the_status`：① `Change { status: Some(404) }` → 客户端收到 `404`、正文 `abc`，记录的状态是 404，备注有 Q1（`changed the status`）；② `status` 是 99、600、101、150 → `Fake` 设了错误页时各给 502（页面的文字是 X3），记录 `Failed`，备注是 Q5 带 Y1；③ `Some(204)`（上游的应答带正文 `abc`）→ 客户端收到 `204`、没有 `Content-Length`、没有正文，同一条连接上的下一个请求照常，备注有 A5（`{status}` 是 204）与 Q1；④ 上游答 `204`、脚本改成 `Some(200)` → 客户端收到 `200` 与 `Content-Length: 0`。
16. `response_scripts_replace_the_headers`：① 交回 `[("x-a", "1"), ("X-A", "2"), ("content-length", "3"), ("keep-alive", "timeout=1")]` → 客户端收到 `x-a` 两行（`1`、`2`），原来的 `X-R` 没有了，没有 `keep-alive`，正文 `abc`；备注有 Q1（`changed the headers`）。② 名字是 `bad name` 的、值是 `x\r\nMARKER: 1` 的 → 各给 502，备注 Q5 带 W4、W5，全部备注里没有 `MARKER`。
17. `response_scripts_change_the_body`：`requires-body=true`。① `body: "zzzz"` → 客户端收到 `Content-Length: 4` 与 `zzzz`，Q1（`changed the body`）；② 上游给 gzip 的正文（同第 9 条），交回 `headers`（照输入的，里面有 `content-encoding: gzip` 与上游的 `content-length`）与 `body: "plain"` → 客户端收到 `plain`、`Content-Length: 5`、没有 `Content-Encoding`，备注有 A6 与 Q1（`changed the headers, body`）；③ 交回的头里有 `transfer-encoding: chunked`、`body: "zzzz"` → 客户端收到 `Content-Length: 4` 与 `zzzz`、没有 `Transfer-Encoding`，备注有 A6；④ 交回 32 MiB 加一字节的 `body` → 502，W10。
18. `response_framing_without_the_whole_body_must_not_change`：脚本不带 `requires-body`。① 交回的头照输入的、多一行 `x-a: 1` → 客户端收到它与 `abc`；② `content-length: 4` → 502，W8；③ 没有 `content-length` → 502，W8；④ 有 `transfer-encoding: chunked` → 502，W6。
19. `response_script_debug_lines_and_unnamed_scripts_are_noted`：① `log` 两行、`NoEffect("x")` → 两条 Q11 在 Q4 之前，`{label}` 是 `` http-response script `s` ``；② 名字是 `https://u:MARKER@h.test/x` 的应答脚本、同样的答复 → 备注是 `an http-response script: …` 两条与 `an http-response script ended without effect (x)`，没有 `MARKER`。
20. `h2_response_scripts`：`rig_h2`。① `/abort`：`Abort` → 这个流被重置（`h2_reason_of` 是 `Some`），同一条连接上的下一个请求照常；② `/body`：`requires-body=true`，交回 `body: "zzzz"` → 客户端收到 `zzzz`；③ `/empty`：上游答 `204`，Profile 另有 `[Body Rewrite]` 一行 `http-response ^http://a\.test/empty ^$ x`，脚本带 `requires-body=true`、交回 `body: "zzz"` → 客户端收到 `204`、流以没有正文结束，备注有 A3（设计第 8.2 节末段、第 13 节的那一条）。

**判据**：

- 二十条绿；任务 3 的二十五条与 `rurge-http` 已有的用例照旧绿。
- 循环跑二十遍：`cargo test -j 4 --workspace --lib -- response_script`，二十遍全过（第 6、20 条有等待），每一遍的用时写进报告。
- 门禁过，结果行数 97，通过的数比任务 3 之后多 20。

**提交**：`feat(http): http-response 脚本的挂点与结果的套用（还没有宿主）`。

---

## Task 5：收尾文档

**做什么**：把 M3a 做了什么、没做什么照实写进文档（P7）。只改文档，不跑门禁（没有用例读这些文件）。新文由协调者在派工单里给、Pi 照抄（做法同 M2a 的任务 8）；协调者写新文之前逐句对代码。

**文件**：`docs/api/phase5.md`（新的一节「M3a 不要引擎的挂接」）、`docs/surge-compatibility-matrix.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`（阶段 5 下新的一节「阶段 5 / M3a」）、`CLAUDE.md`（只改「现在在哪里」）、`README.md` 与 `README_en.md`、本计划的修正记录。

**判据**：派工单给的逐字节比对脚本答 `RESULT: OK`；`git diff --check` 没有输出；新行里没有弯引号、控制字符与相对的时间词；兼容性清单附录的重数与表一致；各文件的行尾不变；带本机账户名的文件仍是 26 个。

**提交**：`docs: 阶段 5 / M3a 的收尾（API 参考、兼容性清单、测试命令、状态与 README；还没有脚本会运行）`。

---

## 计划期决定

### P1 核对、基线与数

① **核对的条目**（任务 0 开工时；对不上的逐条记进修正记录，写"核对"）：

- `rurge-config`：`script::parse`（`crates/rurge-config/src/script.rs` 约第 466 行）与它唯一的调用处（`config.rs` 的 `from_profile`，约第 1094 行）；`read_script` 里 `Reach` 拒绝本机路径的那一支（约第 868 行，`script_refusal()`）；`validate` 的调用（约第 1194 行）与定义（约第 1486 行）；`set_kind_conflicts`（约第 1443 行）、`collect_set_uses`（约第 1418 行）、`collect_rule_types`（约第 1856 行）；`Config` 的 `rules`、`rulesets`、`hosts`、`scripts` 四个字段；`policy.rs` 的 `is_name` 与 `named`（约第 231、237 行）；`host.rs` 的 `HostEntry::raw_key`（约第 50 行）与 `HostValue::Script`；`diagnostic.rs` 里 `E_SET_KIND_CONFLICT`（约第 202 行）、`codes::hint` 里它那一支（约第 449 行）、测试模块的 `WITH_DEFAULT`（约第 517 行起）与 `every_code_is_decided_once`（约第 634 行）；测试模块里的 `from_text`、`load_with_remote`（约第 4643 行）、`refusals`、`refused`（约第 5968、5984 行）与 `local_scripts_in_downloaded_text_are_refused`（约第 6064 行）。
- `rurge-rules`：`Matcher`（`matcher.rs`）里 `SCRIPT` 在 `f20698e` 上编成的那一支与它的备注（`{kind} rules are not supported in this version` 的那一句）、`Verdict` 的各支、`EvalCtx` 与它的两个构造函数、`RuleEngine::run` 里每条规则求值的那一段与 `still_needs`、`Rule::requires_resolve`、`set.rs` 里规则集的求值；`engine.rs` 测试模块的帮手（从文本建 `RuleEngine` 的、建会话的、计数的解析与进程替身）。
- `rurge-dns`：`HostMap::build` 与它的调用处、`HostAction`、`HostKind` 与 `Source` 的 `Display`、`lookup_inner` 里 `[Host]` 链与主缓存那一步、`query_coalesced` 与 `Inflight`、`DnsCache::{get, put}`、`CachedAddrs`、`CacheHit`、`from_cached`、`from_ips`、`from_answers`、`build_upstream`、`UpstreamSpec`；`git grep -n 'ResolverDeps {'` 的全部结果（写计划时是八处，P4 ⑦）；`crates/rurge-tun/src/hooks.rs` 里 `TunDns` 的 `mapped`；`crates/rurge-engine/src/engine.rs` 里 `HostAction::Ips(ips) =>` 的那个 `match`；`resolver.rs` 测试模块的 `Env`、`env`、`resolver`、`resolver_in_memory`、`MockDns`。
- `rurge-http`（行号见 P5、P6）：`Routed` 与建它、解构它的三处；`serve` 里把 `rewrite` 置成 `None` 的那个 `if`、URL Rewrite 换目标的那一段、Map Local 那一步、`request_body_rules` 与它后面的 `match`、取上游连接之前的那一处、去逐跳头的那一步、定 `rewritten_host` 的 `match` 与 `write_host`、应答的 Body Rewrite 那一段与 `handle.set_status`；`Requests::map_local`、`Requests::failed`；`rewrite/url.rs` 的 `candidates`、`NewUrl`、`retarget_request`；`rewrite/body.rs` 的 `request_buffer`、`response_buffer`、`read_ahead`、`Ahead`、`REQUEST`、`RESPONSE`、`Limit`、`decode`、`undo`、`Undo`；`headers.rs` 的 `HOP_BY_HOP`、`Keep`、`strip`；`rewrite/header.rs` 的 `HostChange`；`rurge-http` 的 `Cargo.toml` 里已有 `rurge-config`（`is_name`、`remote::origin` 要用）。
- 数：基线门禁的结果（③）；`Cargo.lock` 的 `[[package]]` 是 521 个；两份名单 23 项与 26 行；带本机账户名的文件 26 个（`git grep -l <账户名> | wc -l`，报告里只写 `<账户名>`）。

② **抄进报告的代码**：核对时把后面各任务要用的现有代码按任务分节抄进报告（函数的签名与要改的那几行，带文件与行号），任务 1 ～ 4 的派工单引它：

- 任务 1：上面 `rurge-rules` 一条列的各样的签名与要改的那几行；一条现有的"规则要先解析"的用例全文（任务 1 的用例照它的写法）。
- 任务 2：上面 `rurge-dns` 一条列的各样；`lookup_inner` 里 `HostAction::Servers` 的那一支全文；一条用暂停的时钟测缓存过期的现有用例全文；`crates/rurge-engine/tests/tun.rs` 里问 `mapped` 的那条用例。
- 任务 3、4：上面 `rurge-http` 一条列的各样的签名与那几段代码；测试模块的 `Fake`（字段、`rewrite` 的设置、`route` 里建 `Routed::Go` 的那一处）、`connected`、`rig_h2`、`h2_client`、`h2_request`、`h2_reason_of`、`recording_origin`、`guarded_origin`、`origin_answering`、`closing_origin`、`gzipped`、`rewrite_of`、`rewrite_notes` 的签名；这几条现有用例的全文——Body Rewrite 撞上回溯上限的那一条（它的表达式与 URL）、URL Rewrite `header` 改到 `https` 的那一条（它怎样断言对上游讲 TLS）、`a_request_whose_length_is_over_the_limit_closes_before_the_dial`、`map_local_answers_without_a_dial`、`a_rejected_h2_request_without_a_page_resets_only_its_stream`、一条上游答 `101` 的、一条上游连不上而给 502 错误页的；`NewUrl` 的公开方法（怎样问出 scheme 是不是 `ws` / `wss`）。

③ **基线**：任务 0 改代码之前跑一遍全量门禁，结果是 M3a 的基线，写进报告与修正记录第 1 行。写计划时以为是 97 / 5680 / 0 / 33（M2a 做完时 `ad0e58c` 的门禁；`f20698e` 只加了设计，这个数应当不变），量出来不同就以量的为准。

④ **各任务之后的数**：见「各任务之后的数」一节。

### P2 引用脚本名的检查（任务 0）

① **被 `Reach` 拒绝的行**：`read_script` 交回三种之一——认下的 `Script`、只因 `Reach` 被拒的那一行、别的不认的行。被拒的那一支照旧给 `W0033`，另交回 `Refused { name, kind }`，`kind` 是这一行的类型（`ScriptType::name()`，与 `SCRIPT_TYPES` 的写法相同）。`parse` 把认下的照旧放进 `scripts`（重名与 `I0007` 照旧只看认下的），被拒的按行的次序放进 `refused`，交回 `Parsed`；`from_profile` 把 `scripts` 放进 `Config::scripts`，`refused` 留给 ②。`read_script` 内部怎样交回（例如一个私有的枚举）由执行者定。

② **查哪些、次序**：`script_references` 在 `from_profile` 里、`validate(...)` 那一次调用之后调。先查 `config.rules` 的每一条，再查 `config.rulesets` 每一节的每一行，最后查 `config.hosts` 的每一条，各照表里的次序：

- 规则：照 `collect_set_uses` 的递归写一个 `collect_script_refs`，收 `RuleKind::Script(name)`，`AND` / `OR` / `NOT` 的各层都进；位置是顶层这一条规则的 `span`。
- 内联规则集：每一行照同样收，位置是这一节的 `span`（同 `E0024`）。
- `[Host]`：值是 `HostValue::Script(name)` 的条目，位置是这一条的 `span`，键是它的 `raw_key`。
- 规则集文件里的 `SCRIPT` 不查：载入时 `Config` 里没有它们的行（设计第 3.2 节）。

③ **找名字**：先用 `config.scripts` 建一张名字 → 类型的表，再把 `refused` 里表中还没有的名字加进去（认下的优先：被拒的行不占名字，M2 设计第 3.3 节）；只建一次，每个引用查一次。一个模块可以带很多 `[Script]` 行与规则，逐个引用地在列表里找会让载入在它们的数上是平方级的。名字照写的样子比（区分大小写）。没有这个名字 → `E0025`；有，而类型不是要的（`SCRIPT` 要 `rule`，`script:` 要 `dns`）→ `E0026`，`{type}` 是表里的类型。不认的行（`W0050`、读不出参数的 `W0012`、`W0051` 等）不在 `scripts` 也不在 `refused`：引用它们是 `E0025`。

④ **用例里造被拒的行**：照 `local_scripts_in_downloaded_text_are_refused` 的写法，用 `load_with_remote` 与 `Fake` 的一段远程 include：`[Script]` 的那几行在下载到的文本里，`SCRIPT` 规则写在主 Profile 里。

⑤ **消息**：照「表后的原文」R1 ～ R4、H1 ～ H4。名字只在它不是空的、而且 `is_name` 认它是一个名字时写出来（加反引号）；否则用不带名字的那一句（R2、R4、H2、H4）。`is_name("")` 是真，空的名字照它会写成一对空的反引号、什么也没说：本计划定成不写（订正设计第 19 节第 1 条）。空的名字只会出在 `[Host]`（`x.test = script:`）：规则的两种读法（`split_fields`、`split_list`）都丢掉空的项，名字的位置上什么也没写的一行读不成 `SCRIPT` 规则（`SCRIPT,,DIRECT` 读成缺策略的一行，报的是语法错误）。`{type}` 是 ③ 里的类型，`{key}` 是 `raw_key`。诊断不自带提示，用 `codes::hint` 的缺省（同 `E0007`）。

⑥ **两个码**：`E_UNKNOWN_SCRIPT_REF = "E0025"`、`E_SCRIPT_TYPE_MISMATCH = "E0026"`，接在 `E_SET_KIND_CONFLICT` 之后；`codes::hint` 各一支，文字是「表后的原文」R5、R6；测试模块的 `WITH_DEFAULT` 各加一行。先只加常数、不加 `hint` 的两支，看 `every_code_is_decided_once` 红，再补。

### P3 `SCRIPT` 规则（任务 1）

① **新文件 `crates/rurge-rules/src/scripts.rs`**：任务 1 接口块里的 `RuleScriptInput`、`RuleAnswer`、`RuleScripts` 三样，照写。`RuleAnswer` 派生 `Clone, Debug, PartialEq, Eq`（它只带宿主给的原因，没有会话里的东西）；`RuleScriptInput` 不派生 `Debug`（它借着会话的 URL 与进程的路径）。`BoxFuture` 是 `rurge_net::BoxFuture`（`engine.rs` 已经这样引）。`lib.rs` 加 `pub mod scripts;` 与 `pub use scripts::{RuleAnswer, RuleScriptInput, RuleScripts};`。

② **`Verdict::NeedsScript`**：接在 `NeedsConnection` 之后。`verdict_name` 给它 `"needs-script"`（正常的求值不会把它留到跟踪里：驱动跑完脚本再求，见 ⑤；只为 `match` 齐全）。`Matcher::Not` 像别的三种需要一样原样交回它。`still_needs` 改成 `still_needs(connection, process, resolve, script)`，先后是连接、进程、解析、脚本（设计第 5.1 节：脚本最贵，排在最后）；三处调用——`matcher.rs` 的 `And`、`Or` 与 `set.rs` 的 `CompiledSet::eval`——各多一个 `needs_script`，在 `Verdict::NeedsScript` 那一支设成真。`rurge-rules` 之外没有穷举 `Verdict` 的 `match`（只有 `rurge-dns/src/hosts.rs` 的 `== Verdict::Match`），所以别的 crate 不用改。

③ **`Matcher::Script(Arc<str>)`**：放在 `Unsupported` 之前；`Matcher::compile` 里 `RuleKind::Script(name)` 编成 `Matcher::Script(Arc::from(name.as_str()))`。求值照设计第 5.1 节，三步依次看：

1. `!ctx.scripts_on`：往 `ctx.notes` 推 N4、交回 `NoMatch`——与 `ad0e58c` 上 `Matcher::Unsupported("SCRIPT")` 推的是同一句话、走同一条路（`collect_notes` 每条规则只记一次、在 WARN 记一行），所以没有宿主时看得见的行为一个字也不变。
2. `ctx.script_answers` 里有这个名字：`Matched(true)` 交回 `Match`，`Matched(false)` 与 `NoEffect(_)` 交回 `NoMatch`；不写备注。
3. 否则：`ctx.pending_script` 是空的才写进 `PendingScript { name, in_set: ctx.set_depth > 0 }`（只记第一个），交回 `NeedsScript`。

`needs_the_connection` 的名单不加它：在 DNS 那一层的预匹配（`first_pre_hit` 自己建的 `EvalCtx`，`scripts_on` 是假）里它照第 1 步不匹配，同 `ad0e58c`。

④ **`EvalCtx` 的三样**（都是 `pub(crate)`，两个构造函数都给缺省值）：`scripts_on: bool`（缺省假）、`script_answers: HashMap<Arc<str>, RuleAnswer>`（这次求值里各名字的答复，设计第 5.5 节；名字照写的样子作键，区分大小写）、`pending_script: Option<PendingScript>`。`PendingScript` 是 `matcher.rs` 里新的 `pub(crate) struct PendingScript { pub(crate) name: Arc<str>, pub(crate) in_set: bool }`。`in_set` 是这一行出在规则集里（`Matcher::Set` 求值的途中）：设计第 5.7 节，规则集里的 `SCRIPT` 不为脚本解析，驱动看它决定（⑤ 第 3 步）。

⑤ **驱动**：`RuleEngine` 多一个字段 `scripts: Option<Arc<dyn RuleScripts>>`，`build` 里是 `None`，`with_scripts` 设上（照 `with_network`）。`run` 建好 `ctx` 之后、预匹配那一遍（`pre_pass`）之前设 `ctx.scripts_on = self.scripts.is_some()`：有宿主时预匹配那一遍里的 `SCRIPT` 交回 `NeedsScript`（`pre_matches` 只认 `Match`，所以不预匹配，也不推 N4），没有宿主时照旧推 N4。每一条规则改成一个循环：

1. 每次求值之前 `ctx.pending_script = None`。
2. `NeedsProcess`：问一次进程（同 `ad0e58c`：`ctx.process = ProcessState::Asked(process.process().await)`），再求。
3. `NeedsResolve`：解析一次（同 `ad0e58c`），成功写进 `ctx.resolved` 再求；失败走 `ad0e58c` 那一段（推 `DNS lookup for {host} failed: {e}`、`collect_notes`、跟踪一步 `dns-failed`、`self.dns_failed(...)` 交回），两处要用它（这里与第 4 步），抽成一个函数，次序与文字不变。
4. `NeedsScript`：取出 `ctx.pending_script`（取不到是代码的错：`debug_assert!`，发布版把这条规则当作不匹配、结束循环）。会话自己不带进程（`s.process` 是 `None`）而这次求值还没问过（`ProcessState::NotAsked`）时先问一次，写进 `ctx.process`。这条规则 `rule.params.requires_resolve` 为真、`!pending.in_set`、目标是域名、`ctx.resolved` 还是 `None` 时先解析：失败走第 3 步那个函数（脚本不跑、不写脚本的备注）。再建输入调宿主：`session` 是 `s`；`process` 是 `s.process` 有就用它，否则 `ctx.process` 里问到的；`resolved` 只在 `requires_resolve && !pending.in_set` 时有——目标是域名时是 `ctx.resolved`，目标是 IP 时是只有这个地址的 `ResolvedAddrs`（在 `v4` 或 `v6` 里；不写进 `ctx.resolved`，所以也不进 `Decision::resolved`），否则是 `None`。答复写备注（⑥），记进 `ctx.script_answers`，再求。
5. 别的（`Match`、`NoMatch`）结束循环；之后与 `ad0e58c` 一样（`NeedsConnection` 的 `debug_assert_ne!`、`collect_notes`、跟踪一步、命中就交回）。

循环有界：进程、解析各至多满足一次，每个名字至多跑一次。同一种需要满足过之后又交回（进程问过了又是 `NeedsProcess`、解析过了又是 `NeedsResolve`）是代码的错：`debug_assert!`，发布版当作不匹配、结束循环。跟踪照旧每条规则一步，`verdict` 是循环结束时的那一个。

⑥ **脚本的备注**：每跑一次（宿主被调一次）写一条，取自 `ctx.script_answers` 的不写（设计第 5.6 节）。文字是「表后的原文」：`rurge_config::policy::is_name` 认它时用 N1 ～ N3（加反引号写出名字），否则用 N5 ～ N7（不写名字）——与任务 0 的 `E0025`、`E0026` 是同一条（P2 ⑤；规则的名字不会是空的）。规则集文件里的 `SCRIPT` 载入时不查（设计第 3.2 节），名字的位置上可能写着别的东西；设计第 5.6 节总写 `{name}`，本计划照 `E0007` 收窄（订正设计第 19 节第 2 条）。这条备注直接推进这次求值的 `notes`（交回的 `Decision::notes`，引擎把它写进请求记录），不经 `ctx.notes`：不受 `collect_notes` 每条规则只记一次的限制，也不在 WARN 记；另在 DEBUG 记一行同样的文字（设计第 11 节）。`rurge-rules` 没有抓日志的帮手，DEBUG 那一行不写用例，评审读代码。交给脚本的进程路径与解析结果不进任何日志（设计第 12 节）。

⑦ **`is_name` 公开**：`crates/rurge-config/src/policy.rs` 的 `pub(crate) fn is_name` 改成 `pub fn is_name`，函数体与文档注释不变；`named` 不动。`rurge-rules` 已经依赖 `rurge-config`，`policy` 是公开的模块。

⑧ **替身**（`engine.rs` 的测试模块）：

```rust
/// A host that answers each name with what the test gave it, else
/// `otherwise`, and writes down every run it was asked for.
struct Scripted {
    answers: Mutex<HashMap<String, RuleAnswer>>,
    otherwise: RuleAnswer,
    runs: Mutex<Vec<Run>>,
}
struct Run {
    name: String,
    process: Option<ProcessInfo>,
    resolved: Option<ResolvedAddrs>,
}
```

`run` 在交回 future 之前同步地记下 `Run`（`std::sync::Mutex`，锁不跨 `await`），future 只交回答复。帮手由执行者定，至少能：建一个带若干名字的答复与 `otherwise` 的 `Arc<Scripted>`、改一个名字的答复、按次序取出被跑的名字、取出每一次的 `Run`。有宿主的引擎是 `engine(text).with_scripts(scripted.clone())`。解析与进程用这个模块已有的：`Counting`（数解析的次数）、`Panicking`（被调就 panic）、`NoResolve`（`engine.rs` 公开的，答 `DNS disabled`）、`CountedProcess`（数被问的次数；要带 `path` 的进程就直接写它的两个字段）、`decide_with`。用例的 Profile 经这个模块的 `load` 载入，它断言没有错误：任务 0 之后，`[Rule]` 与内联规则集里引用的名字都要在 `[Script]` 里定义成 `type=rule`，`script-path` 写 `http://127.0.0.1/<名字>.js`（URL 的脚本只登记成外部资源，不读文件、不下载）。

### P4 `[Host]` 的 `script:`（任务 2）

① **新文件 `crates/rurge-dns/src/scripts.rs`**：任务 2 接口块里的 `DnsAnswer` 与 `DnsScripts`，照写。`DnsAnswer` 派生 `Clone, Debug, PartialEq, Eq`：在途的合并要把它交给等着的调用方（⑥），它只带地址与宿主给的原因，没有凭据。`BoxFuture` 是 `rurge_net::BoxFuture`。`lib.rs` 加 `pub mod scripts;` 与 `pub use scripts::{DnsAnswer, DnsScripts};`。`Servers` 带 `SocketAddr` 而不是设计第 4.2 节写的 `IpAddr`：手册说 `server` 只能是一个地址，端口总是 53，可是 M3a 的用例要让解析器真的去问一个服务器（设计第 13 节），测试自己的服务器不在 53 号端口上；端口由宿主配上（M3b 的宿主写 53，设计第 10.4 节"宿主配上的端口是 53"），解析器照它给的去问（订正设计第 19 节第 4 条）。

② **`HostMap::build` 多一个参数 `scripts: bool`**（放在 `sets` 与 `diags` 之间）：为真时 `HostValue::Script(name)` 编成 `HostAction::Script(Arc::from(name.as_str()))`，不给诊断；为假时照旧给 `W0027`（文字照 ⑨）、跳过整条。函数的文档注释改成 `script:` 值在没有宿主时才以 W0027 跳过。`Resolver::new` 传 `deps.scripts.is_some()`；`hosts.rs` 测试模块的 `build()` 帮手传 `false`（它的已有用例都是没有宿主的）。新的两条用例（任务 2 第 1、2 条）直接调 `HostMap::build`，Profile 照 `build()` 帮手的写法载入。

③ **`ResolverDeps::scripts` 与 `HostKind::Script`**：`ResolverDeps` 的新一项放在最后；`Resolver` 多一个字段 `scripts: Option<Arc<dyn DnsScripts>>`，`Resolver::new` 照 `system` 的样子从 `deps` 拿。`HostKind::Script` 接在 `EtcHosts` 之后；`Source` 的 `Display` 给它 `host(script)`（照 `host(server)` 的写法）。`rurge-dns` 之外没有穷举 `HostKind` 的 `match`（`crates/rurge-dns/tests/resolver.rs` 只比较相等），别的 crate 不用改。

④ **`lookup_inner` 的新一支**（`[Host]` 链里 `HostAction::Servers` 之后；`hit.action` 是 `HostAction::Script(name)` 时；有这一种动作就一定有宿主，取 `self.scripts` 用 `expect("a script entry exists only with a host")`）：
  1. 不带 `bypass_cache` 时问 `self.cache.get(&current)`：`Some(CacheHit::Fresh(a))` 而 `a.source` 等于 `script:<name>` 时交回 `from_cached(&a, Source::Cache { stale: false }, started)`；别的（过期的、来源不同的、否定的、没有的）都往下。
  2. 跑脚本：`run_script(host, &name, &current, &opts)`（⑥），`domain` 是 `current`。
  3. 照答复：
     - `Addresses { addrs, ttl }`：`ttl` 取 `ttl.unwrap_or_default()` 再截到 `MAX_SCRIPT_TTL`（新常数，`Duration::from_secs(2_147_483_647)`，文档注释写 RFC 2181 第 8 节与"`DnsCache::put` 把它加到当前时刻，大了会溢出"）；不是 0 时 `self.cache.put(&current, CachedAddrs { v4, v6, ttl, v6_queried: true, source: format!("script:{name}") })`（`v4`、`v6` 从 `addrs` 分出，次序照它给的）；交回 `from_ips(&addrs, ttl, Source::Host(HostKind::Script), started)`。
     - `Servers(addrs)`：每个地址经 `self.build_upstream(&UpstreamSpec::Udp(addr))` 建一个上游，现建现用，不放进 `host_upstreams`（设计第 6.2 节）；`self.query_coalesced(&ups, &current, want_v6, &opts)`，交回 `from_answers(&answers, Source::Host(HostKind::Script), started)`，不记进缓存。
     - `Standard(_)`：`break`，从 `.local` 与单标签那一步往下（设计第 6.2 节：不再看别的 `[Host]` 条目与 hosts 文件）。
  4. 这次是它自己跑的（不是等别人的）时记一个 DEBUG 事件（D1）：`tracing::debug!(target: "rurge_dns::resolver", host = %current, script = %shown, answer = "addresses" | "servers" | "standard", …, "[Host] script answered")`，`standard` 另带 `why = %why`；`shown` 在 `rurge_config::policy::is_name(&name)` 时是名字，否则是 `-`（同 ⑨ 的理由）。名字只进 DEBUG（设计第 6.2 节）。

⑤ **主缓存那一步不认脚本的条目**：`lookup_inner` 里标准解析的那个 `match self.cache.get(&current)`（`// Cache.` 注释下面）最前面加一支：`Some(CacheHit::Fresh(a) | CacheHit::Stale(a)) if a.source.starts_with(SCRIPT_SOURCE) => {}`，往下问上游，`record` 换掉这一项（设计第 6.3 节）。`SCRIPT_SOURCE` 是新常数 `"script:"`，④ 第 1、3 步拼来源也用它。`lookup_on`（`dns-follow-interface`）问的是它自己的缓存，脚本的答案不进那里，不改。

⑥ **在途的合并**：`Resolver` 多一个字段 `script_inflight: Mutex<HashMap<(Arc<str>, String), watch::Sender<Option<DnsAnswer>>>>`（键是脚本名与名字，不拼成字符串，设计第 6.4 节），`Resolver::new` 给空的表。新的 `async fn run_script(&self, host: &dyn DnsScripts, name: &Arc<str>, domain: &str, opts: &LookupOpts) -> (DnsAnswer, bool)`，第二项是这次是不是自己跑的（④ 第 4 步只在为真时记事件），写法照 `query_coalesced`：表里已有这个键而不带 `bypass_cache` 时订阅、等第一个的答复，发送端没了（第一个调用方被取消）就自己跑；否则把自己的发送端放进表、跑 `host.run(name, domain)`、把答复交给等着的。表里的项由一个新的守卫 `ScriptFlight` 拿着，照 `Inflight` 写（`publish` 交出并拿掉，`Drop` 只拿掉没交出的）；不把 `Inflight` 改成泛型，已有的代码不动。

⑦ **八处 `ResolverDeps {` 字面量**加 `scripts: None`：`crates/rurge-dns/benches/dns.rs`（L67）、`crates/rurge-dns/src/resolver.rs` 的测试模块（L1509 的那一处照 ⑧ 写 `e.scripts.clone()`，L4069、L4116、L4165 写 `None`）、`crates/rurge-dns/tests/resolver.rs`（L64）、`crates/rurge-engine/src/stack.rs`（L169，生产：M3a 不注入，设计第 1.2 节）、`tests/interop/tests/dns.rs`（L113）。行号是 `f20698e` 上的；Pi 在任务 0 的核对里重数一遍（`git grep -n 'ResolverDeps {'`），多了少了写进报告。

⑧ **替身与带宿主的解析器**（`resolver.rs` 的测试模块）：
  - `FakeHost`：`answers: Mutex<HashMap<String, DnsAnswer>>`（按脚本名；没有的名字答 `Standard("missing")`，同宿主，设计第 6.6 节）、`calls: Mutex<Vec<(String, String)>>`（脚本名与 `domain`）、扣住与放行（`watch::Sender<bool>`：扣着时 `run` 等到放行再答）与开始跑了的信号（`Notify`，每次 `run` 开始时 `notify_one`）。方法：`new() -> Arc<FakeHost>`、`answer(&self, name, DnsAnswer)`、`hold(&self)`、`release(&self)`、`async started(&self)`、`calls(&self) -> Vec<(String, String)>`。
  - `Env` 多一项 `scripts: Option<Arc<dyn DnsScripts>>`，`env()` 给 `None`；L1509 那个建解析器的帮手写 `scripts: e.scripts.clone()`。带宿主的用例 `let mut e = env(..); e.scripts = Some(fake.clone());`，再用已有的 `resolver` / `resolver_in_memory`。已有的用例都不设它，照旧。
  - 任务 2 第 16 条在 `crates/rurge-engine/tests/tun.rs` 里另写一个几行的替身，不与这个共用（它在别的 crate 的测试里）。

⑨ **`W0027` 的名字照 `E0007` 的写法**：`rurge_config::policy::is_name(name)`（任务 1 公开了它，P3 ⑦；`rurge-dns` 已经依赖 `rurge-config`）认作名字时消息是 D2（与 `ad0e58c` 相同），否则是 D3，不复述名字的位置上写的那段文字。理由：现代写法的 `[Script]` 名字是 `=` 之前的整段、不经 `is_name`，`[Host]` 引用一个恰好这样定义的名字时 `E0025` 不报、`W0027` 会把它写出来，而那里可以是一个带口令的链接。设计第 1.2、6.1 节说没有宿主时"照旧 `W0027`"，本计划照旧报、只收窄名字（订正设计第 19 节第 3 条）。凭据用例是任务 2 第 3 条；`[Host]` 的键（`raw_key`）照旧，`DOMAIN-SET:` 的键已经是脱敏的写法。

### 原文（任务 0 ～ 2）

各任务的「原文」小节合起来就是全局约束里说的「表后的原文」。任务 3 的在 P5 之后，任务 4 的在 P6 之后。

任务 0（诊断，设计第 11 节）：

| 号 | 文字 |
| --- | --- |
| R1 | `` rule references unknown script `{name}` `` |
| R2 | `rule references an unknown script` |
| R3 | `` rule references script `{name}` of type `{type}`, not `rule` `` |
| R4 | `` rule references a script of type `{type}`, not `rule` `` |
| H1 | `` [Host] `{key}` references unknown script `{name}` `` |
| H2 | `` [Host] `{key}` references an unknown script `` |
| H3 | `` [Host] `{key}` references script `{name}` of type `{type}`, not `dns` `` |
| H4 | `` [Host] `{key}` references a script of type `{type}`, not `dns` `` |
| R5 | `` define the script in `[Script]`, or correct the name ``（`E0025` 的提示） |
| R6 | `` a SCRIPT rule uses a script of type `rule`, and `script:` in `[Host]` one of type `dns` ``（`E0026` 的提示） |

任务 1（备注）：

| 号 | 文字 |
| --- | --- |
| N1 | `` SCRIPT `{name}`: matched `` |
| N2 | `` SCRIPT `{name}`: not matched `` |
| N3 | `` SCRIPT `{name}`: ended without effect ({why}), treated as no match `` |
| N4 | `SCRIPT rules are not supported in this version; treated as no match`（没有宿主时，与 `ad0e58c` 相同） |
| N5 | `SCRIPT: matched` |
| N6 | `SCRIPT: not matched` |
| N7 | `SCRIPT: ended without effect ({why}), treated as no match` |

任务 2：

| 号 | 文字 |
| --- | --- |
| D1 | DEBUG 事件的消息 `[Host] script answered`，字段 `host`、`script`（不是名字时是 `-`）、`answer`（`addresses` / `servers` / `standard`）、`why`（只在 `standard` 时） |
| D2 | `` [Host] `{key}`: script `{name}` is not supported in this version; entry skipped ``（`W0027`，与 `ad0e58c` 相同） |
| D3 | `` [Host] `{key}`: a script is not supported in this version; entry skipped ``（`W0027`，名字的位置上不是名字时） |

### P5 `http-request` 脚本（任务 3）

行号是 `f20698e` 上 `crates/rurge-http/src/engine.rs` 的（`rurge-http` 从阶段 4 收尾起没有改过）；Pi 在任务 0 的核对里对一遍，对不上的写进报告。

① **`Routed::Go` 的 `scripts`**：字段接在 `capture` 之后。三处要动：`crates/rurge-engine/src/http.rs` 建它的那一处（约第 161 行，写 `scripts: None`）、`serve` 解构它的那一处（约第 540 行）、测试模块的 `Fake` 建它的那一处（约第 4104 行，给 `Fake::scripts` 设的那一个，⑩）。`serve` 里紧接着 `rewrite = None` 的那个 `if`（约第 565 行：嗅探的连接上的 `CONNECT`、嗅探的 HTTP/1.1 连接上带绝对形式请求行的）在同一个 `if` 里把 `scripts` 也置成 `None`。

② **选脚本**（Map Local 那一步之后、`request_body_rules` 之前；`scripts` 是 `Some`、`url` 是 `Some`、`!needs_h1` 时才选）：

- 候选的 URL：这个请求没有被 URL Rewrite 换过目标（`retargeted == false`）时是 `rewrite::url::candidates(scheme, text, req.headers().get(header::HOST), path_and_query(req.uri()), &session.dst_host, session.dst_port)` 的那几个（`candidates` 改成 `pub(crate)`，如果还不是）；换过目标的只有新的 URL 一个——`candidates` 的第三个是连接原来的目标，换过目标之后它不是这个请求去的地方（设计第 7.2 节说"照三个候选"，没有说换过目标的；订正设计第 19 节第 5 条）。
- 按 `scripting.requests` 的次序，每个脚本的 `pattern.regex.is_match(候选)` 依次比各个候选：第一个 `Ok(true)` 就选它、不再看后面的脚本；`Err(_)`（撞上回溯上限）时这个脚本跳过、记备注 Q10、接着看下一个脚本（照 URL Rewrite 的 `first_match` 对错误的处理；设计没有写这种情形，订正第 19 节第 6 条）。脚本的种类一定是 `ScriptKind::HttpRequest(http)`（`HttpScripting::new` 分好的），参数从 `http` 取。
- 选中的记成 `Option<(Arc<Script>, HttpScript 的引用或克隆)>`，后面三步都用它。一个也没选中：这个请求照 `ad0e58c` 的样子走，宿主不被调。

③ **缓冲**（改 `request_body_rules` 之后的那个 `match`，约第 722 ～ 854 行）：读不读由两样定——Body Rewrite 匹配了的规则（照旧，要 `rewrite` 是 `Some`）与"选中的脚本带 `requires-body`"。两样都没有：`req.map(ReadAhead::through)`，照旧。

- `request_buffer` 是 `Buffer::Skip(reason)`：Body Rewrite 那一半照旧（每条规则的备注与告警）；脚本那一半记备注 Q6（`{reason}` 就是 `Skip` 带的那句），这次运行"没有为它缓冲"。正文照旧流过去。
- `Buffer::Yes`：`read_ahead` 的上限是——Body Rewrite 要读时 `REQUEST.bytes`（脚本的上限不会比它大，见下），只有脚本要读时是脚本的上限。脚本的上限：`MaxSize::Bytes(n)` 是 `min(n, REQUEST.bytes)`，`MaxSize::Unlimited` 是 `REQUEST.bytes`（设计第 7.3 节第 2 步）。
- `Ahead::Over`：Body Rewrite 要读时照旧（它的备注、计数与 `Failed` 的文字不变），另外脚本要读时再记 Q13；只有脚本要读时记 Q13、`handle.finish(SessionOutcome::Failed(Q13 的文字))`、`return Err(Close)`。`Stalled`、`Failed`、`Cancelled` 照旧。
- `Ahead::Whole`：Body Rewrite 有规则时照旧先做；之后脚本要读而此刻的正文比脚本的上限长（Body Rewrite 改长了，或一次读到了 32 MiB 而脚本的上限更小）：Q13、`Failed`、`Err(Close)`，宿主不被调。`{limit}` 都是脚本的上限的字节数。
- 交给脚本的正文（④ 的 `body`）：为它缓冲了、不是空的、并且脚本带 `binary-body-mode` 或正文是合法的 UTF-8（`std::str::from_utf8`）。缓冲了、不是空的、文本模式而不是 UTF-8：不给，记 Q7，这次运行同样算"没有为它缓冲"（设计第 9.4 节）。空的正文：不给、不记备注，但算缓冲了（交回的 `body` 可以套用）。
- 只为脚本缓冲、Body Rewrite 没有规则时，头不动（`Content-Encoding` 照旧，设计第 7.3 节第 4 步），请求体是 `ReadAhead::whole(data, trailers)`。

④ **挂点与输入**（约第 854 行那个 `match` 结束之后、`// 5. an upstream connection` 之前；选中了脚本才到这里）：

- `RequestInput { id: handle.id(), url: 此刻的 url, method: req.method().clone(), headers, body }`。`headers` 是 `req.headers()` 的克隆经 `headers::strip(&mut h, Keep::NONE)` 之后的；这个请求的客户端讲 HTTP/2（`self.shared.conn.h2`）而克隆里没有 `host` 时，插一行 `host`，值是 `req.uri()` 的 authority（没有 authority 就不插）。请求自己的头不动：逐跳的头留在 `req` 里，发出之前照旧由 `strip` 按 `Keep` 处理。
- `let answered = tokio::select! { biased; _ = handle.token().cancelled() => return Err(Close), a = scripting.host.request(&script, input) => a };`——等待时这个请求被取消就照阶段 4 结束（记录由 `Guard` 结束），宿主的 future 被丢掉。不另设时限（设计第 4.1 节）。
- 先记 `answered.log`（⑨），再照 `answered.answer`（⑤ ～ ⑧）。

⑤ **`NoEffect`、`Invalid`、`Abort`**：

- `NoEffect(why)`：记 Q4，原样继续。
- `Invalid(why)`：`return self.failed(&guard, pages, Q5 的文字, X1)`——有错误页时 502、没有时关连接或重置流，记录 `Failed`、文字是 Q5（`failed` 自己做，约第 1695 行）；之前先 `handle.add_note(Q5 的文字)`。挂点自己查出的不合（⑥ ～ ⑧ 的 W1 ～ W10）走同一条路，`{why}` 是那一句 W。
- `Abort`：`handle.add_note(Q3)`、`handle.finish(SessionOutcome::Failed(Q3 的文字))`、`return Err(Close)`。

⑥ **`Respond(Reply)`**（照 `Requests::map_local` 不读文件的那一支写，约第 1432 行起；不调它，另写一个私有的函数）：

1. 状态：`reply.status.unwrap_or(200)`，要在 200 ～ 999 之内（同 Map Local 的 `status-code`），否则 W9。
2. 正文：`reply.body.unwrap_or_default()`；比 `REQUEST.bytes` 长是 W10。状态是 204 或 304 而正文不是空的：W3（设计没有写，订正第 19 节第 7 条；Map Local 对这两种状态不读数据、不写长度）。
3. 头：`reply.headers` 照 ⑦ 读成 `HeaderMap` 并查帧（"手里有整个正文"的那一种，长度是正文的长度）；之后 `headers::strip(&mut h, Keep::NONE)` 丢掉脚本写的逐跳的头。状态不是 204、304 时写 `Content-Length`（正文的长度，空的写 0）；是 204、304 时不写，脚本给了 `Content-Length` 的是 W7。
4. 写出：`Response::builder().status(..)`，`HEAD` 的请求与 204、304 用 `responses::empty()`，别的用 `responses::full(body)`；`handle.add_note(Q2)`、`handle.set_status(..)`、`Self::own_body(..)`、`handle.finish(SessionOutcome::Completed)`，同 `map_local`。不拨号，不过应答一侧的任何处理（它在那之前就返回了）。

⑦ **交回的头怎样读、帧怎样查**（`scripts.rs` 里的 `pub(crate)` 函数；任务 4 也用）：

- `fn fields(given: &Fields) -> Result<HeaderMap, &'static str>`：逐项 `HeaderName::from_bytes(name.as_bytes())`（失败是 W4）、`HeaderValue::from_bytes(value)`（失败是 W5）、`append`。同名的几项成为几行，次序照它给的。错误只说哪一样，不带名字与值。
- 帧（请求一侧）：读出的头里有 `transfer-encoding` 就是 W6，不管手里有没有正文——交给脚本的头里从来没有它（它是逐跳的），脚本写了就是改了帧；这一条在丢逐跳的头之前查（设计第 9.1 节把它与 `Content-Length` 并排写、第 7.5 节又说逐跳的丢掉，本计划定先查后丢；订正第 19 节第 8 条）。
- `Content-Length`：
  - 手里有整个正文（这个请求的正文缓冲了——为脚本或为 Body Rewrite——或脚本交回的 `body` 要套用，或是 `Reply`）：交回的头里没有它，照最后要发的正文的长度写上；有它，要恰好一行、值去掉首尾空白后是那个长度的十进制，否则 W7。
  - 手里没有整个正文：交回的头里 `content-length` 的各行（`get_all` 的值，按次序）要与交给脚本的头里的完全相同，否则 W8。
- 正文：交回的 `body` 比 `REQUEST.bytes` 长是 W10（设计只写了读进来的上限，订正第 19 节第 9 条：一个 32 MiB 之内读进来的请求不该带着更大的正文离开）。

⑧ **`Change { url, headers, body }`**（三者都没有：原样继续、不记备注）。次序：先把三样都查完（任何一样不合就是 ⑤ 的 `Invalid`，什么都不套用），再依次套用 `url`、`headers`、`body`，最后记一条 Q1，`{parts}` 是套用了的那几样的名字，照 `url`、`headers`、`body` 的次序用 `, ` 接起来；一样也没套用（只给了没被套用的 `body`）就不记 Q1。

- `url`：`NewUrl::parse` 读不出是 W1；读出了而不是 `http` / `https`（它也认 `ws` / `wss`；怎样问出 scheme，Pi 在任务 0 的核对里抄出 `NewUrl` 的方法）是 W2。套用照 URL Rewrite `header` 的那一段（约第 625 ～ 651 行），有三处不同：
  - 不调 `retarget_request`。另写一个只换路径与查询的：`req.uri()` 带 scheme 的（监听器的请求、HTTP/2 的请求）保留原来的 scheme 与 authority、只换 path-and-query；origin-form 的整个换成新的 path-and-query。`Host` 头不动。
  - `self.shared.upstreams.retarget(route, key, new.target(), false)`：`forwardable` 总是 `false`。能转给上游 HTTP 代理的请求是把绝对形式的请求行交给它、由它照那一行去连；这个请求的 `Host` 与拨号的目标不是同一个，那种形式表达不了（订正第 19 节第 10 条）。
  - `retargeted = true`、`url = Some(new.url().to_string())`、`origin` 照那一段原样算（解密的连接沿用它自己的 TLS、换名字；别的用这一代的）。这一代没有 `rewrite`（Profile 里只有脚本）而新的 URL 是 `https` 时没有现成的 TLS 配置可用：`Rewrite::origin_tls` 要一个 `Rewrite`。M3a 里这种情形是 W1 的同一条路，文字用 X2（`Invalid`）；M3b 注入宿主时把这一代的 TLS 配置带进 `HttpScripting`，那时改掉（记进本计划的延后事项第 1 行）。
- `headers`：`fields` 读、查帧（⑦）；`strip(&mut 新的头, Keep::NONE)` 丢掉脚本写的逐跳的头；`req` 里原有的逐跳的头（`HOP_BY_HOP` 的九个与 `Connection` 点名的，从 `req.headers()` 的克隆上算出名单）搬进新的头；新的头里没有 `host` 而交给脚本的头里有：把原来的 `host` 放回去、记 Q9。然后整个换掉 `req.headers_mut()`。`host` 的值与交给脚本的不同：`host_change = HostChange::Changed(新的值)`，并把 ⑧ 末尾说的记号清掉；相同就不动 `host_change`。HTTP/2 的客户端：换好之后把插进去给脚本看的那一行 `host` 拿掉（它本来不在 `req` 里），值变了的照上一句记进 `host_change`。
- `body`：为这个脚本缓冲了（③）才套用：`ReadAhead::whole(body, None)`（尾部的头不留，同 Body Rewrite），`Content-Length` 照 ⑦ 写上，去掉 `Transfer-Encoding`；`Content-Encoding` 不动（请求一侧脚本拿到的正文没有解开过，它交回的照它看到的头算）。没有为它缓冲：不套用，记 Q8。
- **`Host` 的记号**：`write_host` 之前的那个 `match (&host_change, retargeted, &forward)`（约第 1013 行）在 `f20698e` 上用 `retargeted` 表示"URL Rewrite 已经把 `Host` 换成新的 authority"。脚本的 `url` 也置 `retargeted`（`Proxy-Authorization` 因此不再发出，设计第 7.5 节），可是它不动 `Host`。所以另立一个局部变量 `host_replaced`：URL Rewrite `header` 那一段置真，脚本改了 `host` 时置假（脚本在它之后，以脚本的为准），那个 `match` 改成看 `host_replaced`。别处的 `retargeted` 不动（订正第 19 节第 11 条）。

⑨ **备注**（`handle.add_note`，不经 `note_rewrites`：脚本不是重写规则，不动 `rewrite` 的计数）：

- `{label}`：`rurge_config::policy::is_name(&script.name)` 时是 `` http-request script `{name}` ``，否则是 `an http-request script`（理由同 P4 ⑨：现代写法的名字不经检查，可以是带口令的链接）。一个私有的函数 `label(kind: &str, name: &str) -> String`，`kind` 是 `http-request` / `http-response`，任务 4 也用。
- `answered.log`：前 `LOG_LINES` 行各记一条 Q11，`{line}` 比 `LOG_LINE_MAX` 字节长时截到不超过它的、落在字符边界上的最长的开头再接 `CUT`；多出的 `n` 行记一条 Q12。它们在这次运行别的备注之前。
- 备注不带头的名字与值、正文、URL 的查询、`argument`；W1 ～ W10 都是固定的句子。

⑩ **替身与帮手**（`engine.rs` 的测试模块）：

- `struct FakeHttp`：`calls: Mutex<Vec<(String, RequestInput)>>`（脚本名与输入）、`answer: Mutex<Box<dyn Fn(&RequestInput) -> Answered<RequestAnswer> + Send>>`（缺省交回三者都没有的 `Change`、空的 `log`）、`held: AtomicBool` 与 `dropped: AtomicUsize`。扣住时 `request` 的 future 永远不答，它里面一个带 `Drop` 的守卫在被丢掉时给 `dropped` 加一。方法：`new() -> Arc<FakeHttp>`、`answer(&self, f)`、`hold(&self)`、`calls(&self)`、`dropped(&self) -> usize`、`async called(&self, n: usize)`（至多等两秒到第 n 次调用出现，超时就 panic）。`response` 在任务 3 里 `unimplemented!()`，任务 4 补。
- `fn scripting(profile: &str, fake: &Arc<FakeHttp>) -> Arc<HttpScripting>`：`profile` 是 `[Script]` 一节的各行（需要别的节的用例把整段文字给它）；帮手在后面接上 `[Rule]` 与 `FINAL,DIRECT`，照 mitm 测试的写法用 `rurge_config::config::from_text(text, Path::new("t.conf"), &LoadOptions::for_tests())` 载入，`HttpScripting::new(config.scripts.into_iter().map(Arc::new), fake.clone())` 的 `expect`。
- `Fake::scripts(&self, Arc<HttpScripting>) -> &Fake`：照 `Fake::rewrite` 的写法存、在 `route` 里交回。
- 用例里写的 `MARKER` 是凭据用例统一的那个字面量 `S3CR3T`（全局约束）。
- 所有等待有上限：读应答用已有的 `Client` 方法（它们在连接关了时返回），"宿主被调了"用 `called`，"记录结束了"用 `tokio::time::timeout(Duration::from_secs(2), rig.fake.finished(0))`。

⑪ **四组各自实现的范围**：

- (a)：②、④（`body` 先总是 `None`）与 ⑤ 里的原样继续；`CONNECT` 与绝对形式的两处置 `None`；六个类型手写的 `Debug`（⑫）。宿主被调、它的答复除了三者都没有的 `Change` 之外先一律当作原样继续。
- (b)：③ 的全部与 ④ 的 `body`、Q6、Q7、Q13。交回的 `body` 的套用与 Q8 在 (c)，所以第 9、12 条里说 Q8 与"头套用了"的断言在 (c) 做完才绿：这两条在 (b) 里先只写到输入的 `body` 与 Q6 / Q7 为止，(c) 里补上其余的断言（补之前先看它们红）。
- (c)：⑤ ～ ⑧ 与 Q1 ～ Q5、Q8、Q9。
- (d)：⑨ 的 `log` 与 `{label}` 不是名字的那一支（(a) ～ (c) 里 `{label}` 先只写是名字的那一支）、HTTP/2 上的 `host`。

⑫ **手写的 `Debug`**（设计第 12 节）：`RequestInput`、`ResponseInput`、`Reply`、`RequestAnswer`、`ResponseAnswer`、`Answered<A>`。头只写名字（`HeaderMap` 的键、`Fields` 的第一项，去重不去重都行），正文只写长度，URL 写 `rurge_config::remote::origin` 给的样子（读不成 URL 的写 `…`），`NoEffect` / `Invalid` 的字符串照写（它们是宿主给的固定原因），`Answered` 的 `log` 只写行数。`HttpScripting` 不派生 `Debug`。

#### 原文（任务 3）

备注与记录的文字（`{label}` 见 ⑨）：

| 号 | 文字 |
| --- | --- |
| Q1 | `{label} changed the {parts}` |
| Q2 | `answered by {label}` |
| Q3 | `aborted by {label}` |
| Q4 | `{label} ended without effect ({why})` |
| Q5 | `{label} failed: {why}` |
| Q6 | `{label}: {reason}, so the body was not given to the script` |
| Q7 | `{label}: the body is not UTF-8, so it was not given to the script` |
| Q8 | `{label}: the body it gave back was not applied, because the body was not buffered for it` |
| Q9 | `{label}: Host cannot be removed` |
| Q10 | `{label} skipped: the regular expression hit its backtracking limit` |
| Q11 | `{label}: {line}` |
| Q12 | `{label}: … {n} more lines` |
| Q13 | `{label}: the request body is over {limit} bytes` |

`Invalid` 的原因（Q5 的 `{why}`）：

| 号 | 文字 |
| --- | --- |
| W1 | `the url cannot be read` |
| W2 | `the url is not http or https` |
| W3 | `a 204 or 304 answer cannot have a body` |
| W4 | `a header name is not valid` |
| W5 | `a header value is not valid` |
| W6 | `the headers have Transfer-Encoding` |
| W7 | `Content-Length does not match the body` |
| W8 | `Content-Length changed without the whole body` |
| W9 | `the status is not between 200 and 999` |
| W10 | `the body is over 32 MiB` |

错误页的文字：X1 `An http-request script gave back something that cannot be sent, so the request was not sent.`；X2（`Invalid` 的原因）`the url needs TLS, which this version cannot set up for a script without a rewrite section`。

### P6 `http-response` 脚本（任务 4）

行号同 P5，是 `f20698e` 上 `crates/rurge-http/src/engine.rs` 的。

① **选应答脚本**（任务 3 的挂点之后、`// 5. an upstream connection` 之前；`scripts` 是 `Some`、`url` 是 `Some`、`!needs_h1` 时才选）：候选与比法同 P5 ②，按 `scripting.responses` 的次序，回溯上限照样跳过、记 Q10（`{label}` 是应答一侧的）。"换过目标的只比新的 URL"里的换过目标包括请求脚本的 `url`。选在这里而不在应答到了之后：此刻 URL 已经定了，请求的头还在手里（②）。直接答复、中止、Map Local、`302` / `307` / `reject` 在这之前就返回了，自然不选；rurge 自己答复的（错误页、拒绝、407）在应答一侧的挂点之前返回，自然不跑。

② **留请求的头**（选中了才留）：去逐跳头的那一步（`headers::strip(req.headers_mut(), Keep { .. })`，约第 945 行）之后克隆 `req.headers()`，再对克隆 `strip(.., Keep::NONE)`。克隆里的 `host`：这个请求将带着走的那一个——那个定 `rewritten_host` 的 `match` 给的值（P5 ⑧ 的记号）优先，其次是已有的 `host`，都没有（HTTP/2 的客户端）时是 `req.uri()` 的 authority。重发的请求不再克隆，用第一次留的。

③ **缓冲与解开**（改应答的 Body Rewrite 那一段，约第 1293 ～ 1408 行）：读不读由两样定——Body Rewrite 匹配了的规则（照旧）与"选中的脚本带 `requires-body`"；两样都要 `response_buffer(&method, parts.status)` 为真。脚本的上限同 P5 ③（`min(n, REQUEST.bytes)`，`Unlimited` 是 `REQUEST.bytes`：应答一侧的硬上限也是 32 MiB，设计第 8.2 节第 1 步）。

- `read_ahead` 的上限：只有 Body Rewrite 读是 `RESPONSE.bytes`（照旧）；只有脚本读是脚本的上限；两样都读是两者中大的。
- `Ahead::Over`：照旧退回直通（`ReadAhead::resumed`）；Body Rewrite 的规则照旧各记它的备注，脚本要读的记 A1，脚本不跑。
- `Ahead::Whole`：
  1. Body Rewrite 有规则：读到的不超过 `RESPONSE.bytes` 时照旧做；超过时不调 `rewrite_body`，每条匹配的规则记与 `Over` 那一支相同的备注（"the body is over 10 MiB" 的那一句；设计第 8.2 节第 2 步只说跳过，订正第 19 节第 13 条写明怎样跳过）。
  2. 脚本要读：此刻的正文（Body Rewrite 改过的，或原样的）是空的——不给 `body`、算缓冲了。不是空的而 Body Rewrite 没有改它、应答头里有 `Content-Encoding`：在 `spawn_blocking` 上 `decode(&encodings, &data, Limit { bytes: 脚本的上限, .. })`，与 `handle.token().cancelled()` 抢（同 Body Rewrite 的那个 `select!`）；解不开是 A2、解开之后超过上限是 A1（`decode` 的错误怎样分出这两种，Pi 在任务 0 的核对里抄出 `decode` / `undo` 的签名与 `Undo` 的各支），两种都不跑脚本、应答照此刻的样子交付。没有 `Content-Encoding` 或 Body Rewrite 改过的：就是此刻的正文，比脚本的上限长是 A1、不跑。
  3. 文本模式而（解开之后的）正文不是 UTF-8：不给 `body`、记 Q7，算"没有为它缓冲"。
  4. 手里留两样：要交付的正文（Body Rewrite 之后、没有为脚本解开的原样字节与尾部的头）与给脚本看的正文（解开的）。脚本没有交回 `body` 时交付前者，应答的头与帧不动。
- `Stalled`、`Failed`、`Cancelled` 照旧。
- 不能带正文的应答（`response_buffer` 为假）：不读；带 `requires-body` 的脚本照跑、`body` 是 `None`，交回的 `body` 丢掉、记 A3。

④ **挂点与输入**（约第 1408 行那个 `match` 结束之后、`handle.set_status(..)` 之前；选中了脚本、而且 ③ 没有说"不跑"才到这里）：`ResponseInput { id: handle.id(), url, method, request_headers: ② 留的, status: parts.status, headers: parts.headers.clone(), body }`（应答的头在这之前已经去掉了逐跳的头，约第 1264 行；`Content-Encoding` 照原样在里面）。等待同 P5 ④：`select!` 与 `handle.token().cancelled()` 抢，取消了 `return Err(Close)`。先记 `log`，再照答复。

⑤ **`NoEffect`、`Invalid`、`Abort`**：同 P5 ⑤，`{label}` 是应答一侧的，错误页的文字是 X3。`Invalid` 与 `Abort` 返回时上游的应答连同它的正文被丢掉（同 Header Rewrite 改到帧的那一支）。

⑥ **`Change { status, headers, body }`**（三者都没有：照 ③ 第 4 条交付）。先查后套用，同 P5 ⑧；Q1 的 `{parts}` 照 `status`、`headers`、`body` 的次序。

- 不带 `requires-body` 的脚本交回了 `body`：`handle.add_note(A4)`、`handle.finish(SessionOutcome::Failed(A4 的文字))`、`return Err(Close)`，别的都不看（设计第 8.4 节）。
- `status`：要在 200 ～ 599 之内，否则 Y1（设计第 8.4 节把 100 ～ 599 之外与 1xx 分开说，两种都是 `Invalid`，本计划合成一句；订正设计第 19 节第 12 条）。套用是 `parts.status = ..`；后面的 `handle.set_status` 记的就是它。
- `headers`：`fields` 读（W4、W5）。帧：
  - 手里有整个正文（③ 里缓冲了——为脚本或为 Body Rewrite——或这次要套用交回的 `body`）：交回的头里的 `transfer-encoding` 与 `content-length` 一律拿掉，由 rurge 照要交付的正文写 `Content-Length`；拿掉的不是"恰好一行、等于要交付的正文的长度的 `content-length`"时记一条 A6（设计第 9.1 节：应答一侧换掉、备注一条）。
  - 手里没有整个正文：有 `transfer-encoding` 是 W6；`content-length` 的各行与交给脚本的不完全相同是 W8。
  - 之后 `strip(.., Keep::NONE)`，整个换掉 `parts.headers`（应答的头里此刻没有逐跳的头要保留）。
- `body`：为它缓冲了才套用——要交付的正文换成它（`ReadAhead::whole(body, None)`），比 `REQUEST.bytes` 长是 W10（订正第 19 节第 9 条，两侧一样）；`Content-Length` 照它写、去掉 `Transfer-Encoding`；正文为脚本解开过（③ 第 2 条）时去掉 `Content-Encoding`（设计第 9.1 节）。没有为它缓冲（不是 UTF-8）：不套用、记 Q8。不能带正文的应答：丢掉、记 A3。
- 状态改了之后的帧：
  - 新的状态是 204 或 304 而要交付的正文不是空的（或正文还没读、不知道空不空）：正文换成空的（没读完的上游正文丢掉），去掉 `Content-Length` 与 `Transfer-Encoding`，记 A5。
  - 原来的应答不能带正文、新的状态能带（并且请求不是 `HEAD`）：写 `Content-Length: 0`（否则 HTTP/1.1 的客户端会一直等到连接关；设计没有写，订正第 19 节第 14 条）。
- 只给了 `status` 或 `headers` 而正文为脚本解开过：交付的仍是没解开的原样字节，`Content-Encoding` 不动。

⑦ **备注**：同 P5 ⑨，`label("http-response", ..)`。

⑧ **替身**：`FakeHttp` 多 `response_calls: Mutex<Vec<(String, ResponseInput)>>` 与 `response_answer`（缺省三者都没有的 `Change`）；`held` 对两个方法都管，`dropped` 共用；`async response_called(&self, n)` 同 `called`。

⑨ **三组各自实现的范围**：(a) 是 ①、②、④（`body` 先总是 `None`）与原样交付；(b) 是 ③ 的全部与 A1、A2、Q7，第 12 条里 A3 的断言留到 (c) 补（补之前先看它红）；(c) 是 ⑤、⑥ 与其余的备注。

#### 原文（任务 4）

应答一侧沿用任务 3 的 Q1 ～ Q5、Q7、Q8、Q10 ～ Q12 与 W4 ～ W6、W8、W10，`{label}` 换成应答一侧的；另有：

| 号 | 文字 |
| --- | --- |
| A1 | `{label} skipped: the body is over {limit} bytes` |
| A2 | `{label} skipped: the body cannot be decoded` |
| A3 | `{label}: the body it gave back was dropped, because this response cannot have a body` |
| A4 | `aborted: {label} gave back a body without requires-body` |
| A5 | `{label}: the body was dropped, because the status is now {status}` |
| A6 | `{label}: the framing headers it gave back were replaced` |
| Y1 | `the status is not between 200 and 599` |
| X3 | `An http-response script gave back something that cannot be sent, so the response was not passed on.` |

### P7 收尾文档（任务 5）

① 每一份都要照实说的三件事：**M3a 做完时还没有任何脚本会运行**（三处宿主都不注入）；三个 trait 的行为只由用例里的替身走到，没有经过真的脚本，也没有经过真的浏览器；M3a 的提交都在本地、CI 没有见过，门禁的数是一台机器上的一次运行。

② `docs/api/phase5.md` 的新一节写：`E0025`、`E0026` 两个诊断（原文、什么时候报、被 `Reach` 拒绝的行算定义了的）；`SCRIPT` 规则、`[Host] script:` 与 HTTP 两个挂点在注入宿主之后会怎样（各一小段，写明"M3b 起"），M3a 做完时各是什么样（`SCRIPT` 不匹配与它的备注、`W0027`、HTTP 引擎不停下来）；`W0027` 的名字收窄（P4 ⑨）。备注与日志的原文只列没有宿主时就能出现的（两个诊断与 `W0027`）；任务 1 ～ 4 的备注原文留给 M3b 的收尾，这里只说它们在本计划的哪几条。

③ 兼容性清单：`SCRIPT` 规则、`[Host] script:`、`http-request`、`http-response`、`rule`、`dns` 各行的备注加一句 M3a 做了哪一半、还不会运行；标记不动（标记说的是兼容的目标）。与手册不同而由设计定的几处登记进备注：请求脚本在求规则之后（总设计已登记的不重复）、换过目标的只比新的 URL、应答一侧的帧由 rurge 换掉、`set-cookie` 在对象形式里只给第一行（M3b 才生效，写明）。附录的重数照改。

④ `docs/testing.md`：四个过滤词（`script_ref`、任务 1 与 2 的、`request_script`、`response_script`）与各自选中的条数；替身的三个名字与它们在哪个测试模块；循环二十遍的两条命令。

⑤ `docs/status.md` 的一节照 M2a 一节的样子：做了什么、没做的与不要当成已经有的、以后的会话必须知道的事（`host_replaced` 的记号、脚本的 `url` 不转给上游 HTTP 代理、X2 的限制与它的去向、`W0013` 的名单与 `W0027` 留给 M3b）、去向写着项目所有者的事（设计第 16 节）、提交与门禁的数、偶发。`docs/requirements.md` 第 7 节阶段 5 的状态一句、两份 README 的状态与路线图各一句、`CLAUDE.md`「现在在哪里」接一段。

### P8 现有用例的改法

除这张表点了名的之外，现有的用例、语料库与模块例子的快照不该变；变了就停下来、记进修正记录。

| 任务 | 用例或地方 | 为什么变 | 改法 |
| --- | --- | --- | --- |
| 0 | `crates/rurge-config/src/config.rs` 的 `rule_types_that_never_match_are_reported_inside_logical_rules` | 它的 Profile 里 `NOT,((SCRIPT,s)),P` 引的 `s` 没有定义，任务 0 之后多一条 `E0025` | Profile 里加一个 `type=rule` 的 `s`（`script-path` 用 `http://127.0.0.1/s.js`，载入时不读文件）；它断言的那几条告警不变。帮手写不进 `[Script]` 时改帮手的参数或另写这一条的 Profile，怎样改写进报告 |
| 0 | `crates/rurge-dns/src/hosts.rs` 的 `server_system_and_script_values` | `d.com = script:my-script` 引的名字没有定义 | Profile 里加 `[Script]` 一行 `my-script = type=dns, script-path=http://127.0.0.1/s.js`；断言的 `W0027` 不变 |
| 0 | 同一个文件的 `an_entry_keyed_by_a_set_url_is_named_without_its_user_info` | 同上 | 同上 |
| 2 | `HostMap::build` 的各个调用处 | 多一个参数 | 测试模块的帮手传 `false`（P4 ②） |
| 2 | 八处 `ResolverDeps {` 字面量 | 多一个字段 | 加 `scripts: None`（P4 ⑦） |
| 3 | 建 `Routed::Go` 的各处 | 多一个字段 | 加 `scripts`（P5 ①） |

任务 1、4 没有行：`RuleEngine` 的宿主经新的方法给，原有的建法不变（P3）；任务 4 不加字段。

## 各任务之后的数

基线照任务 0 量出来的；下面按写计划时以为的 97 / 5680 / 0 / 33 算，量出来不同就各行同样平移。结果行数都是 97（不加测试二进制），失败 0，忽略 33。

| 任务 | 新加的用例 | 通过 |
| --- | --- | --- |
| 0 | 12 | 5692 |
| 1 | 14 | 5706 |
| 2 | 16 | 5722 |
| 3 | 25 | 5747 |
| 4 | 20 | 5767 |
| 5 | 0 | 5767 |

---

## 执行期修正记录

| 行 | 任务 | 内容 | 提交 |
| --- | --- | --- | --- |
| 1 | 0 | 开工时的门禁（`HEAD` `9b43537`，`ad0e58c` 之后只有文档提交）：97 个结果行、5680 通过、0 失败、33 忽略，与 P1 ③ 的数相同；一台机器上的一次运行，不是 CI，需要参照服务端的互操作用例在本机立刻返回、算在通过的数里。数也对得上：`Cargo.lock` 521 个 `[[package]]`，两份名单 23 项与 26 项，带本机账户名的文件 26 个，`df -h /d` 剩 50 GiB。三个 `scripts.rs` 都还没有；`E0025`、`E0026` 没有用过（最大的错误码是 `E0024`，最大的告警码是 `W0052`） | 本提交 |
| 2 | 0 | 核对对得上的项：P1 ① 列的 `script::parse`（`script.rs:466`）与它唯一的调用处（`config.rs:1094`）、`read_script` 里 `Reach` 的那一支（`script.rs:869`，此刻手上已有名字与类型）、`validate` 的调用与定义（`1194`、`1486`）、`set_kind_conflicts`（`1443`）、`collect_set_uses`（`1418`）、`collect_rule_types`（`1856`）、`policy.rs` 的 `is_name` 与 `named`（`231`、`237`）、`host.rs` 的 `raw_key`（`50`）、`diagnostic.rs` 的 `E_SET_KIND_CONFLICT`（`202`）与 `hint` 里那一支（`449`）、`WITH_DEFAULT`（`515`）、`every_code_is_decided_once`（`634`）、测试模块的 `from_text`、`load_with_remote`、`refusals`、`refused`、`local_scripts_in_downloaded_text_are_refused`（`596`、`4643`、`5968`、`5984`、`6064`）。行号偏了的只有三处：`rewrite = None` 在 `engine.rs:569`（计划约 565）、`request_body_rules` 在 `709`（它后面的 `match` 在 `723` 到 `853`，计划约 722 到 854）、第 5 步的注释在 `855`（计划 854）；`rewrite::url::candidates` 已经是 `pub(crate)`（`193`）；`is_name` 现在是 `pub(crate)`，`is_name("")` 是真 | 本提交 |
| 3 | 2 | 核对：`git grep -n 'ResolverDeps {'` 是八处，其中 `crates/rurge-dns/src/resolver.rs:103` 是定义，字面量七处（`benches/dns.rs:67`、`resolver.rs:1509`、`4069`、`4116`、`4165`、`tests/resolver.rs:64`、`crates/rurge-engine/src/stack.rs:169`）。P4 ⑦ 与 P8 写八处字面量，按定义一处加字面量七处做 | 本提交 |
| 4 | 3、4 | 核对：`git grep -n 'Routed::Go {'` 是四处，`engine.rs:513` 是带 `..` 的模式、不用改；要动的是 `crates/rurge-engine/src/http.rs:161`、`engine.rs:540`、`engine.rs:4104` 三处，与 P5 ① 相同 | 本提交 |
| 5 | 3 | 核对：`NewUrl` 只有 `url()`、`tls()`、`target()`、`server_name()`、`note()`，没有问 scheme 的方法，而 `tls()` 把 `https` 与 `wss` 归成一类，P5 ⑧ 的 W2 分不出来。执行者的裁定：任务 3 给 `NewUrl` 加一个 `pub(crate) fn scheme(&self) -> &str`（`Parts.scheme` 已按 URL 里写的、小写存着），W2 用它，不加别的接口 | 本提交 |
| 6 | 4 | 核对：`rewrite/body.rs` 的 `decode` 交回 `Result<Bytes, String>`，那句 String 是备注的原文，分不出超过上限与解不开；同一文件的 `undo` 交回 `Undo`（`Unsupported`、`Corrupt`、`Over`），分得出。任务 4 要分开时用 `layers` 加 `undo`（或照 `reason` 的写法），P6 ③ 的意思不变。`Limit` 是 `bytes: u64` 与 `text: &'static str`，与 P6 ③ 写的一样 | 本提交 |
| 7 | 0 | 核对：`validate` 只在 `from_profile`（`config.rs:1194`）里调一次，而 `from_profile` 每次类型化调一遍——Profile 单独一遍（`module/load.rs:144`）、叠一个模块各一遍（`:155`）。一遍的错让那个模块进 `Laid::Failed`、不叠、报 `W0043`；Profile 单独那遍有错就一个模块也不叠。所以 `E0025`、`E0026` 放在 `from_profile` 里时，第 9 到 11 条用例照计划 | 本提交 |
| 8 | 0 | P8 表里任务 0 的三条怎样改：`config.rs:3325` 的 `rule_types_that_never_match_are_reported_inside_logical_rules` 的 `never` 帮手里有 `assert!(!has_errors())`，加 `[Script]` 之前红在那一句；`[Script]` 那一段接在 `FINAL,DIRECT` 之后写，规则仍在第 4 行（用例断言的行号不变）。`hosts.rs:297`、`346` 两条经模块里的 `build(dir, host_section)` 帮手拼出 `[Host]` 与 `[Rule]`：帮手改成再多带一段 `[Script]`，两条的断言都不动。URL 的 `script-path` 载入时不下载，也不多出诊断（`I0007` 只给一小时跑过十次的 `cron`） | 本提交 |
| 9 | 0 | 核对：`tests/corpus/valid/kitchen-sink.conf` 第 143 行的 `SCRIPT,ssid-rule` 与第 105 行的 `script:dnspod` 引的 `ssid-rule`（第 177 行，`type=rule`）与 `dnspod`（第 178 行，`type=dns`）都在、类型都对，语料库快照应当不变 | 本提交 |
| 10 | 0 | 协调者评审任务 0（第 1 ～ 9 行的 `b27c99f` 与代码的 `5825089`）。**核过的**：两遍门禁的日志重数——开工时 97 个结果行、5680 通过、0 失败、33 忽略，要提交的树 97 / 5693 / 0 / 33，fmt 与 clippy 的退出码都是 0（一台机器上的一次运行，不是 CI）；`5825089` 只改 `crates/rurge-config/` 的五个文件与 `crates/rurge-dns/src/hosts.rs`，`Cargo.lock` 与各 `Cargo.toml` 没有动；`script_references` 逐行读过：名字只建一次表、认下的脚本优先于被 `Reach` 拒绝的行、逻辑规则的每一层与内联规则集都查、规则集文件不查、消息照「原文」R1 ～ R4、H1 ～ H4，名字是空的或不是名字时用不带名字的那一句；提交说明没有弯引号与署名行，带本机账户名的文件 26 个，`git diff --check` 没有输出。**订正第 3 行**：`ResolverDeps {` 的字面量是八处，第 3 行漏了 `tests/interop/tests/dns.rs:113`（`git grep` 的结果里它排在 `docs/` 之后），计划 P4 ⑦ 与 P8 写的八处是对的，任务 2 照八处做。**协调者的裁定**：① 接受任务 0，不进修正轮。② 通过的数比基线多 13、不是计划写的 12：多的一条是 `script.rs` 里钉住 `Parsed.refused` 的用例（任务说明把它算在第 5 条里，执行者单独写了一条），「各任务之后的数」一节的各行因此都加 1（5693、5707、5723、5748、5768）。③ 第 5 行（任务 3 给 `NewUrl` 加 `scheme()`）与第 6 行（任务 4 用 `layers` 与 `undo` 分出超过上限与解不开）照执行者的裁定。④ 照实记两处：三条模块的用例（`module/load.rs`）是实现之后才写的，执行者临时关掉检查看过它们变红；`red-task-0-refused.log` 与凭据用例的第一遍日志被重跑盖掉了，派工规矩要求重跑写新的文件。⑤ 执行者的顾虑（`SCRIPT` 规则的值与 `script:` 的值在 `Config` 的 `Debug` 与 `Rule::raw` 里照写）是开工之前就有的，设计第 12 节写明不在 M3 改脱敏的读法；要不要遮掉归项目所有者，记进延后事项第 2 行 | 本提交 |
| 11 | 1 | 核对 P3：`still_needs` 在（改之前）`matcher.rs:518`；`EvalCtx::with_network` 用 `..EvalCtx::new(geo)` 建，所以 P3 ④ 说的「两个构造函数都给缺省值」只写在 `new` 里就够，`rurge-dns/src/hosts.rs:174` 与 `benches/rules.rs` 的 `EvalCtx::new` 因此不改，`rurge-dns` 不改一行；`run` 里要动的是 `engine.rs` 的 `:344` 起那一段（`SCRIPT` 的插入位置 `:373` 到 `:404`），与抄进任务 0 报告的一致 | 本提交 |
| 12 | 1 | 任务 1 第 4 条用例的写法改了：原稿把 `AND` 与 `OR` 两条规则写在同一个 Profile 里，对 `c.test` 求值时第二条 `OR` 的 `SCRIPT` 合法地要跑脚本、命中 `Rule`，原稿断言的 `FINAL` 不对；改成一个 `AND`、一个 `OR` 各一个 Profile（判的是同一个行为：另一部分先决定了就不跑脚本）。这条在 `red-task-1.log` 里也是绿的，原因与第 1 条不同：骨架从不跑脚本，`fake.names()` 空着通过，不是行为对；改过之后它在骨架上会红（`OR` 那一半的 `notes` 非空）。红的样子用改坏验证补：把 `Matcher::Or` 里 `NeedsScript` 那一支临时改成立刻交回（`broken-task-1.log`），红在 `assertion failed: fake.names().is_empty()` | 本提交 |
| 13 | 1 | 执行者的裁定：`run` 里失败查找的那一段抽成 `dns_failed_on` 时是八个参数（算 `self`），撞 clippy 的 `too_many_arguments`（7）；把失败的查找包成 `FailedLookup { host, error, started }`，签名少一个参数，备注、`collect_notes`、跟踪一步与 `dns_failed` 的次序与文字都不变 | 本提交 |
| 14 | 1 | 照实记：骨架（`Matcher::Script` 照旧交回不匹配并推 N4、`with_scripts` 只存不用）编得过，但 `EvalCtx` 的 `script_answers`、`pending_script` 与 `PendingScript` 的两个字段那时没人读，有两个 `dead_code` 警告；实现之后没有警告，门禁三步的退出码都是 0 | 本提交 |
| 15 | 1 | 任务 1 之后的门禁：97 个结果行、5707 通过、0 失败、33 忽略（比任务 0 之后多 14，与第 10 行 ② 平移之后的一致），一台机器上的一次运行、不是 CI；循环二十遍 `engine::tests::script` 全过；`--test corpus` 与 `--test modules` 的快照不变 | 本提交 |
| 16 | 1 | 协调者评审任务 1（`8619828`，第 11 ～ 15 行）。**核过的**：门禁的日志重数 97 个结果行、5707 通过、0 失败、33 忽略，没有以 `STATUS_` 退出的二进制（一台机器上的一次运行，不是 CI）；两份循环日志各二十遍、每遍 14 条全过；提交只改 `crates/rurge-rules/src/` 的五个文件、`policy.rs` 的一行与计划；协调者自己跑的 `cargo fmt --all --check` 退出 0；N1 ～ N7 的文字在 `engine.rs` 与 `matcher.rs` 里对得上；提交说明没有弯引号与署名行，带本机账户名的文件 26 个。驱动的循环逐行读过：每转一圈多知道一样（进程、目标的地址、一个脚本的答复），重复要同一样的三处各有 `debug_assert!` 并以不匹配收场；等宿主的地方是 `await`、没有另起任务，调用方丢掉求值时宿主的等待跟着丢掉；没有宿主时 `Matcher::Script` 照旧交回不匹配、推原来的那一条备注。**协调者的裁定**：① 接受任务 1，不进修正轮。② 派工单第 6 条提示写错了：它说逻辑规则里嵌着的 `SCRIPT` 不为脚本解析；设计第 5.4 节写的是顶层规则的 `requires-resolve` 作用于这条规则里所有的 `SCRIPT`，只有规则集里的不解析。执行者照设计做的（`rule.params.requires_resolve && !pending.in_set`），是对的。③ 第 12 行（第 4 条用例拆成两个 Profile、红用改坏验证补）与第 13 行（`FailedLookup`）照执行者的裁定。④ 执行者的顾虑：一条规则里脚本的备注排在这条规则别的备注之前、脚本备注的 DEBUG 行没有用例——都不改，前者没有宿主时不出现，后者只带规则的下标与备注的文字（名字不是名字时不带名字） | 本提交 |
| 17 | 2 | 核对：`git grep -n 'ResolverDeps {'` 仍是八处（定义一处、字面量七处），与第 3、10 行一致；`HostMap::build` 的调用处两处（`hosts.rs` 测试模块的帮手、`resolver.rs` 的 `Resolver::new`），与第 8 行抄的一致。执行者的裁定：① `hosts.rs` 测试模块新增 `build_map(dir, script_section, host_section, scripts)`，原来的 `build` 与 `build_with_scripts` 照旧、传 `false`，两条现有用例的 Profile 与断言一个字不改（P8 表里任务 2 的两行因此只剩帮手一处改动）。② `W0027` 与 D1 的 `script` 字段都不写空的名字（`is_name("")` 是真），同 `config.rs` 里 `E0007` 的 `shown` 与订正第 19 节第 1 条。③ `MAX_SCRIPT_TTL` 与 `SCRIPT_SOURCE` 是 `resolver.rs` 的私有常数；D1 的事件由 `script_answered` 写，`why` 只在 `standard` 时带上（两条 `tracing::debug!`），`script` 字段经 `script_shown`。④ 第 8 条用例断言缓存条目的来源是 `memory://<地址>`（那个用例的解析器把主服务器换成了内存里的 `MockDns`），不是字面上的`"主服务器的名字"` | 本提交 |
| 18 | 2 | 照实记红：`hosts.rs` 的三条里第 1、13、16 条按任务说明不要求先红（第 1 条钉住现状，第 13 条钉住设计第 6.1 节，第 16 条不写那一支就编不过）；第 2 条在骨架上一次跑是红的，但红的原因是执行者自己把 `DOMAIN-SET` 的键写在 `*.test` 后面、被 `*.test` 盖住了，改好键之后才红在 `diags.is_empty()`；第 3 条红在消息把名字重复了出来。这两条的真红日志被执行者自己的两次重跑盖掉了（先 `red-task-2-hosts-first.log`、再 `red-task-2-hosts-link.log`，后者是一次 `LNK1104`），留下的红日志只是 `red-task-2-hosts-first.log`（2 通过、1 失败），绿的是 `green-task-2-hosts.log`。另外 `hosts.rs` 的骨架一开始就把 `is_name` 的收窄写进去了，跑红之前拿了出来（骨架照派工单只收下 `scripts`、照旧给 D2），实现时才加回去 | 本提交 |
| 19 | 2 | 任务 2 之后的门禁：97 个结果行、5723 通过、0 失败、33 忽略（比任务 1 之后多 16，与「各任务之后的数」一节平移之后的一致），一台机器上的一次运行、不是 CI；`--test resolver` 11 条、`--test secrets` 35 条、`--test corpus` 2 条与 `--test modules` 1 条都过，两份快照不变；循环二十遍 `resolver::tests::script` 全过（每遍 12 条，2.2 ～ 4.5 秒）。第一遍 `cargo fmt --all --check` 红在新写的几行格式上（`hosts.rs` 的 `format!`、`resolver.rs` 的 `filter_map` 与一条 `assert_eq!`、`tun.rs` 的 import 次序），`cargo fmt --all` 之后重跑退出 0；clippy 第一次就退出 0 | 本提交 |
| 20 | 2 | 协调者评审任务 2（`7b9ad33`，第 17 ～ 19 行）。**核过的**：门禁的日志重数 97 个结果行、5723 通过、0 失败、33 忽略，没有以 `STATUS_` 退出的二进制（一台机器上的一次运行，不是 CI）；循环二十遍全过；提交只改任务说明列的文件与计划，`Cargo.lock`、各 `Cargo.toml` 与 `crates/rurge/tests/sockets.rs` 没有动；协调者自己跑的 `cargo fmt --all --check` 退出 0；提交说明没有弯引号与署名行，带本机账户名的文件 26 个。`resolver.rs` 与 `hosts.rs` 的改动逐行读过：没有宿主时 `script:` 的条目照旧给 `W0027`、跳过（消息照 D2 / D3）；脚本的答案只在带不是 0 的 `ttl` 时进主缓存、来源是 `script:` 加名字，标准解析的那一步不认这样的条目；`Servers` 的上游现建现用、不进缓存；`Standard` 从 `[Host]` 链之后往下；D1 只进 DEBUG，名字不是名字时写 `-`。**订正第 17 行的一句**：`ResolverDeps {` 的字面量是八处（第 10 行），这个提交改的也是八处（`resolver.rs` 四处、`benches/dns.rs`、`tests/resolver.rs`、`rurge-engine/src/stack.rs`、`tests/interop/tests/dns.rs`）。**协调者的裁定**：① 接受任务 2，不进修正轮。② 第 17 行的三条裁定（帮手 `build_map`、空的名字不写、两个私有常数）照执行者的。③ 照实记：`hosts.rs` 两条用例真红的日志又被重跑盖掉了（第 18 行），红的样子只在报告里。④ `run_script` 照计划 P4 ⑥ 照搬了 `query_coalesced` 的写法，也就带着它原有的一个窗口：查表与放进自己的发送端是两次拿锁，两个查询同时到达时可能各跑一次；带 `bypass_cache` 的查询放进去的发送端会顶掉在途的那一个，等着它的查询转而各自跑一次。结果都还是对的（多跑的只是次数），`query_coalesced` 从阶段 1 起就是这样；记进延后事项第 3 行，不在这个任务里改 | 本提交 |
| 21 | 3 | 核对 P5：`Routed::Go {` 仍是四处（`engine.rs:513` 带 `..`、`crates/rurge-engine/src/http.rs:161`、`engine.rs:540`、`engine.rs:4104`），要动的三处与第 4 行一致；`rewrite = None` 在 `engine.rs:569`、`request_body_rules` 在 `709`（它后面的 `match` 到 `853`）、第 5 步的注释在 `855`，与第 2 行一致；`rewrite::url::candidates` 已经是 `pub(crate)` | 本提交 |
| 22 | 3 | 执行者的裁定：`rurge-http` 没有直接依赖 `url` 这个包，`rurge_config::remote::origin` 要一个 `Url`，`rurge_config` 也没有收字符串的入口（`redact::url_without_credentials` 留着路径与查询），所以六个类型手写的 `Debug` 用 `scripts.rs` 私有的 `shown_url`：切到第三个 `/` 之前、去掉 authority 里最后一个 `@` 之前的部分，读不成 `scheme://authority` 的写 `…`。`NewUrl::scheme()` 照第 5 行加；P5 ⑧ 的"另写一个只换路径与查询的"落在 `rewrite/url.rs` 的 `retarget_path`，`NewUrl` 与它经 `rewrite/mod.rs` 的 `pub(crate) use` 重导出（`mod url` 是私有的），所以那个文件多改一行 | 本提交 |
| 23 | 3 | 执行者的裁定：P5 ⑩ 的帮手 `scripting` 收的是整段 Profile 文字（含 `[Script]` 这一行的头）。只给各节里的行时那些行落在没有节的 Profile 里，`Config::scripts` 是空的，帮手在 `expect` 上红——第一遍 (a) 的红就是这么来的，抄在 `red-task-3-a.log` 里 | 本提交 |
| 24 | 3 | 照实记先红与红的处所：骨架（`scripts.rs` 的类型、`HttpScripting::new`、`Routed::Go` 的字段与三处、`FakeHttp` 与 `scripting`、`Fake::scripts`）编过；(a) 的 `red-task-3-a.log` 六条红（`Debug` 把 `MARKER` 写出来一条，其余五条是"宿主从不被调"），第 4 条按任务说明不要求先红、实现之后用改坏验证补（`broken-task-3-a-unscripted.log`：去掉 `scripts = None` 之后红在绝对形式请求行那一半，隧道那一半因 `needs_h1` 也不选脚本，照实记）；(b) 的 `red-task-3-b.log` 三条红，第 8 条在骨架上就是绿的（(a) 从不缓冲正文，它钉的正是"不读"那一半，第 1 条的 `body` 断言在 (a) 的红里、在 (b) 的绿里补回）；(c) 的 `red-task-3-c.log` 八条红，第 13 条在 (a) 就绿（`NoEffect` 的备注在 (a) 那一组里）；(d) 的 `red-task-3-d.log` 两条红（`console` 的两行没有记），第 25 条在 (c) 之后就是绿的（HTTP/2 的 `host` 与流的重置随 (a)、(c) 的代码一起来了），`{label}` 不是名字的那一支用改坏验证补（`broken-task-3-d-label.log`：`label` 改成只看名字非空，备注里写出整段链接） | 本提交 |
| 25 | 3 | 执行者的裁定：第 4 条用例的名字是任务说明写的 `requests_that_are_not_scripted`，它不含 `request_script`，所以过滤词选不中它；循环二十遍与聚焦跑时它单跑（`green-task-3-a-unscripted.log`）。任务说明里"名字里都有 `request_script`、过滤词恰好选中新的这些"因此不实。`label()` 与 `W0027` 一样不写空的名字（`is_name("")` 是真），同第 17 行 ② | 本提交 |
| 26 | 3 | 任务 3 之后的门禁：97 个结果行、5748 通过、0 失败、33 忽略（比任务 2 之后多 25），一台机器上的一次运行、不是 CI。第一遍全量里 `rurge_dns` 的 lib 测试二进制以 `STATUS_HEAP_CORRUPTION` 退出（0xc0000374，本机终端管控软件注入的钩子 DLL，`CLAUDE.md`「这台开发机」那一条），单独重跑那个二进制 303 条全过（`gate-task-3-rerun-dns-lib.log`），上面那组数按重跑的结果合成。`--test rewrite`（52）、`--test http`（39）、`--test mitm`（60）、`--test capture`（16）、`--test corpus`（2）与 `--test modules`（1）都过，两份快照不变；循环二十遍 `request_script` 全过（每遍 23 条，2.0 ～ 2.9 秒）。第一遍 `cargo fmt --all --check` 红在 import 与几处换行上（`gate-task-3-fmt.log`），`cargo fmt --all` 之后重跑退出 0（`gate-task-3-fmt-rerun.log`）；clippy 第一遍红在未用的 import、四处可折叠的 `if`、`manual_pattern_char_comparison` 与一个 `type_complexity` 上，改好之后退出 0 | 本提交 |
| 27 | 3 | 修正第 1 轮。协调者的裁定：评审 `8ea5767` 的生产代码，四处与 P5 不合。A：`Change` 的 `headers` 没有丢掉脚本写的逐跳的头（P5 ⑧），脚本写的 `proxy-authorization` 在嗅探的连接上会发给上游、脚本写的 `connection` 会让发出之前的那一步丢掉它点名的端到端的头；改成先拿掉脚本写的 `connection`、再照 `Keep::NONE` 去逐跳的头、再搬回请求原有的。B：`Ahead::Over` 对不带 `requires-body` 的脚本也记了 Q13（P5 ③）；改成只在脚本读正文时记。C：HTTP/2 的客户端自己带的 `host` 头在套用 `headers` 时被拿掉；改成只拿掉为脚本插的那一行，没有用例（测试里造不出这样的请求）。D：带 `requires-body` 的脚本遇到没有正文的请求、交回的头里没有 `content-length` 时，请求被添上 `Content-Length: 0`；改成原来没有、脚本也没写时不添。A、B、D 各在已有的一条用例末尾加一段先红的断言 | 本提交 |
| 28 | 3 | 协调者评审任务 3（`8ea5767` 与修正第 1 轮的 `dbebcfd`，第 21 ～ 27 行）。**核过的**：`8ea5767` 的门禁重数——第一遍全量 96 个结果行、5445 通过，`rurge-dns` 的库测试二进制以 `STATUS_HEAP_CORRUPTION` 退出，单独重跑它 303 条全过，合起来 97 / 5748 / 0 / 33；循环二十遍全过；提交只改 `crates/rurge-http/src/` 的五个文件、`crates/rurge-engine/src/http.rs` 的一处与计划。`engine.rs` 与 `scripts.rs` 的生产代码逐段读过（选脚本、共用一次读的缓冲、挂点与等宿主的 `select!`、直接答复、三样先查后套用、`host_replaced`），找到四处与 P5 不合，进了修正第 1 轮（第 27 行）。修正第 1 轮之后：改动与派工单一致（先拿掉脚本写的 `connection` 再去逐跳的头、Q13 只在脚本读正文时记、`host_added`、长度是 0 而两边都没有 `content-length` 时不添），三份红的日志各红在新加的那一段（上游收到了脚本写的 `proxy-authorization`、备注多出一句超限、上游收到 `content-length: 0`），全量 97 / 5748 / 0 / 33，fmt 与 clippy 退出 0；都是一台机器上的一次运行，不是 CI。两份提交说明没有弯引号与署名行。**协调者的裁定**：① 接受任务 3。② 第 22 行（`Debug` 里 URL 的写法、`retarget_path`、`rewrite/mod.rs` 多改一行）、第 23 行（帮手 `scripting` 收整段 Profile）、第 25 行（空的名字不写）照执行者的。③ 任务说明里「名字里都有 `request_script`、过滤词恰好选中新的这些」不实（第 25 行）：`requests_that_are_not_scripted` 与 `request_framing_without_the_whole_body_must_not_change` 不含这个词；任务 5 的 `docs/testing.md` 照实际的两条过滤词写。④ 照实记：`8ea5767` 的几份红、绿日志被重跑盖掉了第一遍（执行者的报告逐份写了第一遍的样子），这是阶段 5 里第三次，派工规矩要求重跑写新的文件；修正第 1 轮的 C 没有用例守着（测试里造不出同时带 `:authority` 与不同的 `host` 头的 HTTP/2 请求） | 本提交 |
| 29 | 4 | 核对（按名字找，任务 3 加了 2506 行，行号都是本提交上的）：`pick_script` 在 `engine.rs:3368`（任务 3 的 `pick_request_script` 在 `dbebcfd:2894`，改成两种共用）；去逐跳头的那一步是 `Requests::serve` 里的 `headers::strip(req.headers_mut(), Keep { .. })`（`engine.rs:1410`，P6 ② 写的「约第 945 行」是 `f20698e` 上的号）；应答的 Body Rewrite 自 `let (mut parts, body) = resp.into_parts();` 起（`engine.rs:1785`）；`decode` 分不出超过上限与解不开，照记录第 6 行用 `layers` 与 `undo`（交回 `Undo` 的三支）；`ResponseInput`、`ResponseAnswer`、`HttpScripting::responses` 与 `script_limit` 都在 `scripts.rs`，不用新类型 | 本提交 |
| 30 | 4 | 执行者的裁定：P6 ⑥ 的 A6 只在脚本写了 `Content-Length` 或 `Transfer-Encoding` 而 rurge 要换掉时记；一个帧头也没写的不记（照「拿掉的不」读：没写就没拿掉；设计第 9.1 节的「别的」是几行、不等于、`Transfer-Encoding` 三种） | 本提交 |
| 31 | 4 | 执行者的裁定：`pick_request_script` 改成 `pick_script(scripts, kind, urls, handle)`，请求与应答两侧共用，回溯上限的备注按 `kind` 拼；`label(kind, ..)` 因此对两种脚本都成立 | 本提交 |
| 32 | 4 | 照实记先红：(a) 六条里五条红在「宿主从不被调」（`red-task-4-a.log`），第 4 条按任务说明不要求先红（单跑 `green-task-4-a-unscripted.log`），第 1 条的 `body` 断言照 P6 ⑨ 留到 (b) 补回（`green-task-4-a-2.log`）。(b) 六条里五条红（`red-task-4-b.log`：第 1 条红在 `body`，第 8、9、10、11 条红在有没有跑与备注），第 7 条一开始就绿（(a) 从不缓冲，两半都成立）。(c) 的第 12 条先补上 A3 的断言、看它红，与第 13 ～ 17、19、20 条一同红（`red-task-4-c.log`）。第 8、10 条第一次跑绿时红在 `Ahead::Over` 那一支忘了置 `script_skips`，补上之后绿（`green-task-4-b-2.log`）；绿的两份另是 `green-task-4-c.log`、`green-task-4-c-2.log`（第 18 条单跑） | 本提交 |
| 33 | 4 | 改坏验证（第 4 条）：照派工说的去掉应答选脚本那一处的 `!needs_h1` 之后第 4 条没有红（`broken-task-4-a-unscripted.log`）——101 在应答一侧的挂点之前就交给了 `promote`，选中的脚本不会被调；另做一次，连同 `switching` 的那一条早退一起短路，第 4 条红在 `an upgrade runs no script`（`broken-task-4-a-unscripted-2.log`），改回之后绿（`green-task-4-a-unscripted-2.log`） | 本提交 |
| 34 | 4 | 执行者的裁定：第 4 条 `responses_that_are_not_scripted` 与第 18 条 `response_framing_without_the_whole_body_must_not_change` 不含 `response_script`，过滤词选不中它们（同第 25 行）；循环二十遍与聚焦跑各选中 18 条，两条单跑 | 本提交 |
| 35 | 4 | 任务 4 之后的门禁：97 个结果行、5768 通过、0 失败、33 忽略（比任务 3 之后多 20），一台机器上的一次运行、不是 CI。第一遍全量里 `rurge-external-tests --test engine` 以 `STATUS_HEAP_CORRUPTION` 退出（登记的那一条），单跑 8 条全过（`gate-task-4-rerun-external-engine.log`）；fmt 第一遍红在折行（`gate-task-4-fmt.log`，重跑 `gate-task-4-fmt-rerun.log`），clippy 第一遍红在一处 `useless_format`（`gate-task-4-clippy.log`），改后按要提交的树重跑三步（`gate-task-4-final-*`）全绿、97 / 5768 / 0 / 33；循环二十遍 18 条全过、每遍 2.7 ～ 10.5 秒（`loop-task-4.log`） | 本提交 |
| 36 | 4 | P8 表里任务 4 没有行：现有用例与快照一个字没改（`engine::tests` 184 条、`--test rewrite` 52、`--test http` 39、`--test mitm` 60、`--test capture` 16、`--test corpus` 2、`--test modules` 1 全过，`git status` 里没有 `.snap`） | 本提交 |
| 37 | 4 | 修正第 1 轮。协调者的裁定：评审 `ce9aed1` 的生产代码没有找到要改的地方；执行者的顾虑 ① 是对的——应答一侧文本模式、正文不是 UTF-8 而脚本交回了 `body` 的那一支（P6 ⑥ 的 `body` 一条：不套用、记 Q8）没有用例走到，第 11 条没有让替身交回正文。只补用例：第 11 条的文本模式那一半让替身交回 `body`，断言客户端收到的还是上游原来的三个字节、`Content-Length` 是 3、备注是 Q7 与 Q8 两条；一写就绿（生产代码已经这样做），改坏验证是临时让记 Q7 的那一支同时算「缓冲了」、看它红，改回之后绿。生产代码没有改 | 本提交 |
| 38 | 4 | 协调者评审任务 4（`ce9aed1`）与修正第 1 轮（第 37 行的 `3a9f5f9`）。**核过的**：门禁的日志重数——第一遍全量 96 个结果行、5760 通过（`rurge-external-tests --test engine` 以 `STATUS_HEAP_CORRUPTION` 退出、没有结果行，单独重跑 8 条通过），改过 fmt 与 clippy 报的两处之后按要提交的树重跑的一遍 97 个结果行、5768 通过、0 失败、33 忽略，比任务 3 之后多 20 条，一台机器上的一次运行、不是 CI；提交只改 `crates/rurge-http/src/engine.rs`、`scripts.rs` 与计划；`engine.rs` 测试模块之前的改动逐段读过，与 P6 的八步对得上：应答的头在挂点之前已经去过逐跳的头，脚本交回的头先拿掉 `connection` 再去逐跳的头，超限的备注只在脚本读正文时记，脚本没有交回 `body` 时交付的是上游原样的字节，`Content-Encoding` 只在套用了脚本读过解开的正文时去掉；原文表的 A1 ～ A6、Y1、X3 与代码里的字面一致；任务说明的 19 个用例名都在；重跑的日志都另存了新文件；提交说明没有控制字符、弯引号与署名行，带本机账户名的文件 26 个。修正第 1 轮：只改 `mod tests` 里第 11 条与计划第 37 行，第 37 行照抄；断言一写就绿，改坏验证红在 `Content-Length` 的断言（`left: Some("5")`、`right: Some("3")`），改回之后绿；fmt 与 clippy 退出 0。**协调者的裁定**：① 接受任务 4。② 第 30 行（A6 只在脚本写了帧头而被换掉时记）、第 31 行（`pick_script` 两侧共用）收下。③ 执行者的顾虑照实记：请求的 `Host` 取法在 `Requests::serve` 里有两份（给请求脚本看的与给应答脚本留的），照 P6 ② 的字面写的，改一处要改两处；第 4 条里「升级不跑脚本」由 `needs_h1` 与 101 的早退两处守着，只拿掉一处用例不红（第 33 行）。④ 第 25、34 行说的过滤词选不全，任务 5 的 `docs/testing.md` 照实际选中的写 | 本提交 |
| 39 | 5 | 收尾文档（P7）：照协调者在派工单里给的新文改八份文件——`docs/api/phase5.md`（开头两处，与接在末尾的「M3a 不要引擎的挂接」一节）、`docs/surge-compatibility-matrix.md`（开头一行，第 3 节 `SCRIPT` 一行、第 6 节 `script:` 一行与第 8 节五行的备注；状态标记与阶段一栏都不动，附录的重数照旧相符）、`docs/testing.md`（M3a 的五组过滤词、各自选中的条数、三个替身与二十遍循环怎样跑）、`docs/requirements.md`（第 7 节阶段 5 多一行状态）、`docs/status.md`（新的「阶段 5 / M3a」一节）、`CLAUDE.md`「现在在哪里」阶段 5 一条的末尾、`README.md` 与 `README_en.md` 的当前状态一段与路线图第 6 条。新文由协调者写，逐句对过代码，先在模拟出的文档上跑过检查；执行者照抄、不自己措辞，提交之后 `tools/m3a_t5_check.py post` 逐字节比对了这九个文件（八份加本计划）。只改文档，没有跑门禁（没有用例读这些文件）。 | 本提交 |
| 40 | 5 | 协调者评审任务 5（第 39 行的 `3308b48`）。**核过的**：`tools/m3a_t5_check.py post a1417a9 3308b48` 是 `RESULT: OK`——九个文件都等于基线加上派给它的 23 步与第 39 行，没有派工单之外的文件，工作树里 CRLF 的七个文件 CR 数等于 LF 数、`docs/api/phase5.md` 与计划的 CR 是 0；`git diff --check` 没有输出，`curly.py`、`ctrl.py` 都是 0，兼容性清单附录的重数相符、状态标记与行数没有变，带本机账户名的文件 26 个；提交说明没有控制字符、弯引号与署名行。新文是协调者写的：`E0025`、`E0026` 与 `W0027` 的原文、提示、查哪里与模块的三种情形逐句对过 `crates/rurge-config/src/config.rs`、`diagnostic.rs`、`module/load.rs` 与 `crates/rurge-dns/src/hosts.rs`；`docs/testing.md` 五组过滤词的条数是协调者派工之前各跑一遍量出来的（12、14、19、23、18，一台机器上的一次运行、不是 CI；第三组多选中的 3 条是 `rurge-http` 的，照实写了）。**协调者的裁定**：① 接受任务 5，M3a 至此做完。② 执行者的顾虑照实记：清单第 5 行与 API 参考新的一节里各有读起来重复的话（「没有任何脚本会运行」在几小节里各说一遍），是有意的、不改；二十遍循环的命令是 Git Bash 的写法，同 M2a 的那一条。③ 下一步：`main` 快进到这个提交；M2b 与它之后的 M3b 等项目所有者回答总设计 Q1，推送归项目所有者 | 本提交 |

## 延后事项

| 行 | 来自 | 内容 | 去向 |
| --- | --- | --- | --- |
| 1 | 计划 P5 ⑧ | 这一代没有重写的各节（Profile 里只有脚本）时，`http-request` 脚本把 `url` 改成 `https` 的请求没有对上游的 TLS 配置可用，M3a 里答 `Invalid`（X2）。M3b 注入宿主时把这一代对上游的 TLS 配置带进 `HttpScripting`，去掉 X2 与它的用例 | 阶段 5 / M3b |
| 2 | 任务 0 的评审（记录第 10 行） | `SCRIPT` 规则的值与 `[Host]` 的 `script:` 值在 `Config` 的 `Debug` 与 `Rule::raw` 里照写；现代写法的脚本名可以是一段带口令的链接，引用它的规则就把它带进这两处。开工之前就是这样，M3 没有改 | 项目所有者（同 M8c 计划延后第 51 行：脱敏的视图要不要换一种做法） |
| 3 | 任务 2 的评审（记录第 20 行） | `Resolver` 的两处在途合并（`query_coalesced` 与照它写的 `run_script`）查表与登记是两次拿锁，同时到达的查询可能各跑一次；带 `bypass_cache` 的查询登记时会顶掉在途的那一个。对脚本来说多跑一次就是多占一次运行器的名额 | 阶段 5 / M3b（接上引擎时一起看：两处改成一次拿锁里查与登记，绕过缓存的不登记） |
