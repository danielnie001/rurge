# 阶段 5 / M2a「脚本里不要引擎的部分」实施计划

> **执行方式**：交给 Pi，由协调的会话逐个任务派工、逐个任务评审（M2 设计第 15 节；做法同 M1a、M1b）。
>
> - 协调的会话每个任务开一个 Pi 会话，交给它这个任务的全文与要用的接口（派工文件）。Pi 做完把报告写进派工文件指定的路径，在本地提交。
> - 协调者读改动、重跑门禁、评审。有问题回到同一个 Pi 会话修正，再评审；过了才派下一个任务。
> - 每个任务：先写失败的用例、看到红；再实现到绿；跑门禁；对照本任务的「判据」与「全局约束」逐条自查；最后提交（**只在本地，不推送**）。钉住现有行为的用例（任务里写明"不要求先红"的）可以一写就绿，但任务里写了"改坏验证"的要照做。**红的日志在实现之前跑出来**：不要实现之后再临时改坏代码补跑。
> - 与计划的出入记进末尾的「执行期修正记录」，**不改计划的正文**。
>
> **停点**：M2a 做完之后，M2b（引擎与运行）等项目所有者回答总设计 Q1（rquickjs 的三个包要从 crates.io 下载）；推送也归所有者。M2a 里有只在 CI 上编译的代码（Unix 上 `$persistentStore` 与脚本日志的文件与目录权限，P7 ⑥），本机编译不到，照实记。**M2a 做完时还没有任何脚本会运行**（设计第 1.2 节），文档照实写。

**目标**：FR-SCR-02 整条；FR-SCR-01、04、06、07、09 里不要 JavaScript 引擎的部分——M2 设计第 1.2 节：

- `[Script]` 认得现代与旧两种写法、15 个参数，类型化成 `Config::scripts`；不合的行告警、不认，不让载入失败（`W0050`、`W0051`，沿用 `W0001`、`W0012`、`W0028`）；`[Script]` 不再在 `W0016` 的名单里（设计第 3、4 节）。
- cron 表达式在载入时读：五段或六段、名字与步进、日与周照 Vixie cron；一小时多于 10 次给提示 `I0007`；"下一次"与时间表照本地的墙上时间，夏令时的两种情形各有定法（设计第 5 节）。
- 脚本的来源：本机路径在载入时读（16 MiB、去掉 BOM、严格的 UTF-8，读不成给 `W0052`），只在 `Reach::Anywhere` 的行里认（别的给 `W0033`）；URL 的脚本是资源管理器的新一类 `script`，`GET /v1/external_resources` 里带 `fromModule`（设计第 6 节）。
- 新 crate `rurge-script` 里不碰引擎的四块：下一次与时间表、`$persistentStore` 的存放、脚本的日志文件、运行器（队列、工作线程、从进队列算起的时限、开关、只许一个在途、十种结局与计数）（设计第 5.3、5.4、7 ～ 9 节）。
- `scripting` 开关生效：读、写、存进 `state.json`、重启照用；`GET /v1/scripting` 列出认下来的脚本（设计第 10 节）。
- 收尾：`docs/api/phase5.md` 的 M2a 一节、兼容性清单、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、两份 README（设计第 19 节）。

**架构**：

- 工作区多一个成员 `crates/rurge-script`，只依赖 `rurge-config`；M2a 里没有别的 crate 依赖它（M2b 起 `rurge-engine` 依赖它）。工作区依赖多一行 `chrono`（P2）。
- `rurge-config`：新文件 `script.rs`（`[Script]` 的读法与类型）与 `cron.rs`（表达式的读法与一小时几次）；`Config::scripts`；`reach.rs` 的 `script_refusal`；`Config::url_uses` 收脚本的 URL；`deferred.rs` 去掉 `Script`；四个诊断码（任务 0 ～ 3）。
- `rurge-net`：`ResourceKind::Script`（任务 3）。
- `rurge-engine`：建运行时时为 URL 的脚本登记资源；外部资源的类型名 `script`；`scripting` 开关；`GET /v1/scripting` 要的列表（任务 3、7）。
- `rurge-api`：`/v1/features/scripting` 的两个分支；`GET /v1/scripting`（任务 7）。
- `rurge`（可执行文件）：不改。它启动时已把 `state.json` 里存下的整张开关表交给引擎的 `restore_switches`（`crates/rurge/src/cli/run.rs` 约第 1916 行），`scripting` 在引擎那一侧接上（任务 7）。

**技术栈**：都已在 `Cargo.lock` 里。**不下载、不加新包**。`chrono` 0.4.45（锁文件里已有，只开 `clock` 与 `std`）成为 `rurge-script` 的直接依赖，它要的包都已在锁文件里、版本相同；SHA-256 用工作区已有的 `sha2`；`RunHandle` 用 `tokio::sync::oneshot`；正则经 `rurge-config` 的 `Pattern`（`fancy-regex`）；URL 用 `url`。

**依据**：

- M2 细化设计（下面写"设计"指它）：`docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`。
  - M2a 用到第 1 ～ 10、12 ～ 15、19 节；第 11 节（M2b）只在定接口时参照。
  - **先读它第 20 节**：写本计划时改的地方。
  - 设计与本计划的「计划期决定」不一致的，以计划为准。
- 阶段 5 总设计 `docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md` 第 6 ～ 9 节（P5-D14 ～ D21、D24、D25）与第 2.3 节（收尾时改清单用）。
- M1a 的计划 `docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md` 任务 6（`url_uses` 与 `fromModule`）；M1b 的计划 `docs/superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md` 的 P4（数据目录里只属主可读写的文件与目录的写法）。两份计划的「执行期修正记录」里改了名字或做法的行，以那些行为准。
- 手册的五页（`scripting/overview.html`、`api.html`、`cron.html`、`event.html`、`generic.html`，2026-11-12 取的）：要用的事实设计里都写了，本计划不要求读手册，也不联网。
- `CLAUDE.md`「必须遵守的规矩」的凭据、下载到的文本、诊断、一行怎样拆成各项四条。

## 全局约束

**依赖**

- **只改两处 `Cargo.toml`**：根的 `[workspace.dependencies]`（加 `chrono` 一行，P2；`members` 是 `crates/*` 的通配，新 crate 不用登记），与新建的 `crates/rurge-script/Cargo.toml`。别的 crate 的 `Cargo.toml` 一个字不改。
- `Cargo.lock` 的 `[[package]]` 从 520 个变成 521 个，多的只有 `rurge-script` 自己；已有的包一个字不变（`chrono` 那一项的 `dependencies` 也不变）。`cargo` 要下载任何东西就停下报告。
- 加 `chrono` 不给已经在编的共用依赖加特性（加了会换哈希、几乎全部重编，`CLAUDE.md`「这台开发机」）。写计划时用 `cargo tree --offline -e features -f '{p} [{f}]' -i <包> --depth 0` 量过：`windows-core v0.62.2 [std]`、`windows-link v0.2.1 []`、`num-traits v0.2.19 [default,i128,std]`。任务 4 加了 `chrono` 之后再量这三个，一个字不变；变了就停下报告。
- 依赖方向：`rurge-config` 不依赖任何工作区 crate；`rurge-script` 只依赖 `rurge-config`；`rurge-api` 只依赖 `rurge-engine` 与 `rurge-config`；M2a 里没有 crate 依赖 `rurge-script`。
- `unsafe_code`：`rurge-script` 用工作区的 lint（`[lints] workspace = true`，`forbid`）；不加放开的函数，`crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 仍是 23 项。
- `crates/rurge/tests/sockets.rs` 的 `LISTED` 仍是 26 行：M2a 的生产代码不建套接字、不问解析库、不新调 `resource_client(`；URL 的脚本经资源管理器已有的下载取（P6）。
- 平台特定的代码只有文件与目录的权限（`#[cfg(unix)]`），照 `crates/rurge-dns/src/fakeip/file.rs` 与 `crates/rurge-engine/src/modules.rs` 已有的写法；别的平台差别一律不写。

**缺省的 `cargo test` 不碰系统、不离开回环**

- 不建网卡，不改系统的任何设置；不执行 `netsh`、`route`、`ipconfig`、`ip`、`resolvectl`、`networksetup`。
- 下载只对回环上的 `TestServer`（`rurge_net::testing`）；URL 只写 `http://127.0.0.1:<端口>/…`，不写主机名。
- 数据目录、Profile、脚本文件、存储与日志的目录都在用例自己的临时目录里。
- 运行器的用例不起 JavaScript、不起子进程：执行者是用例自己写的替身。

**测试的约定**

`CLAUDE.md`「测试约定」整节适用。与本计划直接相关的：

- 等待都有时限。"断言什么都没发生"的等待是仅有允许的固定等待，注释写它等的是什么、余量多大。
- **会停住工作线程的用例在用例自己的线程上按系统时钟等**（`std::thread::sleep`、`Instant`），不等 tokio 运行时的定时器；运行器的用例都是普通的 `#[test]`，不起运行时（P8 ⑨）。
- 新写的、带等待或计时的用例（任务 6 的运行器、任务 5 的并发写）提交前单独循环跑二十次以上，次数与结果写进报告。
- **测试用的脚本与 Profile 为测试而写**（总设计 P5-D25）：不抄社区的脚本与模块。脚本文件的内容不必是能跑的 JavaScript（M2a 不运行它们），写明是测试用的文字即可。
- 凭据的标记统一用 `S3CR3T`：用例断言它不出现在 `Debug`、诊断、脱敏视图、API 的答复与 rurge 的日志里。
- 时区相关的用例给自己写的 `TimeZone`（P4 ⑤），不依赖跑用例的机器的时区与夏令时。
- **内联的测试模块放在文件的末尾**：`crates/rurge/tests/sockets.rs` 读生产代码，读到第一个 `#[cfg(test)] mod … {` 为止。

**门禁与这台开发机**（每个任务末尾一次；说"通过"之前必跑）

- 门禁：`cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test -j 4 --workspace --no-fail-fast`。
- 本机 msvc 工具链没有 rustfmt。跑 `cargo fmt` 之前让环境变量 `RUSTFMT` 指向 gnu 工具链里同版本的 rustfmt：用户目录下的 `.rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\rustfmt.exe`。不要为此安装或升级工具链。
- **门禁的日志用重定向写、再追加退出码，不用 `Tee-Object`**；单独重跑的结果也写进日志再引，引之前先看它在、看它写的是什么。**重跑写进新的文件**（`…-rerun.log`、`…-rerun-2.log`），第一遍的日志留着。
- 聚焦地跑用例也经整个工作区：
  - 库的单元测试：`cargo test -j 4 --workspace --lib -- <过滤词>`（如 `script::`、`cron::`、`schedule::`、`runner::`）；
  - 集成测试：`cargo test -j 4 --workspace --test <名字> -- <过滤词>`（如 `--test secrets -- script`、`--test api -- scripting`）；
  - 语料库与模块例子的快照：`INSTA_UPDATE=always` 跑一次生成，读过新的 `.snap` 再提交（本机没有 `cargo insta`）。
- **不用 `-p`**：它另编一份依赖，`target/` 涨得很快，写满过 D: 盘。**也不用 `--release`**。
- 跑全量之前 `df -h /d`：剩余不足约 15 GiB 就停下报告。
- 测试二进制以 `STATUS_HEAP_CORRUPTION`（本机管控软件注入的钩子 DLL）或 `STATUS_ACCESS_VIOLATION` 退出：单独重跑那一个二进制，报告里写明。
- `cli` 的用例偶发 `give_up` 20 秒超时、`tests/external` 的 `a_program_that_exits_ends_its_whole_tree` 偶发失败（M1b 延后第 1 行）：单独重跑那一个二进制，把输出原样抄进报告。
- rustc 在增量编译里报内部编译器错误：删掉出错的那个目标在 `target/debug/incremental/` 下的目录再编。
- 门禁停在一个测试二进制上、久久没有新的输出：先看系统日志（System，来源 `Application Popup`，事件 26）有没有「损坏的映像」那一条（`CLAUDE.md`「这台开发机」）。
- 结果照实记：本机的全量运行是"一台机器上的一次运行，不是 CI"；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里，要说出来；`#[cfg(unix)]` 的代码与用例本机编译不到，要说出来。
- 结果行的数：新的库 crate 多两行（它的单元测试与文档测试），任务 4 之后是基线加 2；别的任务不加测试二进制（不新建 `tests/` 下的文件，P1 ③）。

**仓库的规矩**（`CLAUDE.md`「必须遵守的规矩」整节适用；与本计划直接相关的）

- **凭据**（设计第 13 节）：
  - `argument` 的值在类型里是 `Secret<String>`；不进诊断、`Debug`、rurge 的日志与 API 的答复（`GET /v1/scripting` 连"有没有写 `argument`"也不给）。
  - 脚本的 URL 当凭据看（它常把令牌放在查询里）：`Debug`、诊断、资源的标签与 `GET /v1/scripting` 的 `path` 里最多到 `rurge_config::remote::origin(&url)`（`scheme://host[:port]/…`）。
  - 诊断的消息不复述任何参数的值（设计第 3.4 节）；`$persistentStore` 的键与值、脚本日志的文字不进 rurge 的日志、API 与诊断。
- **下载到的文本**：本机路径的脚本只在 `Reach::Anywhere` 的行里认（`Origin::reach()`）；托管配置的副本、远程 include、已安装的模块里的本机路径一律 `W0033`、不认这一行；下载到的文本里相对的路径也不照下载的地址解析成 URL（设计第 6.1 节）。
- **一行怎样拆成各项**：`[Script]` 的旧写法是新的切法。脱敏（`redact.rs`）要是遮不住它，与读法在同一个提交里改（任务 0，P3 ④）。
- **诊断**：四个新码在 `codes::hint` 的表里各做一个决定（设计第 12 节），否则 `every_code_is_decided_once` 变红；沿用的码照它们已有的决定。
- **日志的分级**：M2a 只加设计写了的那几行（运行器的结局，设计第 9.4 节；存放与日志文件的写失败，第 7.2、8 节；开关的切换，第 10.1 节），级别照设计；要加别的停下来问。
- 文档与报告用写文件 / 改文件的工具改。**永远不要用把一个文件的内容经管道写回同一个文件的命令**（2026-10-27 这样写满过 D: 盘）。
- 计划末尾两张表里已写下的行不改写、不删除。追加新行时**不要把已有的行当成锚点替换掉**。

**写法**

- 注释、错误文本、诊断与日志用英文，照所在文件的写法：文档注释写"为什么"与前提，句子完整。注释里提到设计或计划，写 `phase 5 M2 design 9.2`、`the phase 5 / M2a plan's P7`。
- 诊断的消息与提示、日志行照「表后的原文」**一字不改**：小写开头、不带句号。
- 提交说明照 `git log` 的样子写，标题用中文：`feat(config): …`、`feat(script): …`、`feat(engine): …`、`feat(api): …`、`test(config): …`、`docs: …`。正文说做了什么、改了哪些现有用例的期望、为什么。Pi 的提交不带署名行。
- 只在本地提交：不 `push`、不 `pull`、不 `fetch` 远端、不 `amend`、不改写历史。

**不做的事**

- 只运行本仓库构建出来的二进制与 Pi 自己。不下载、不安装任何东西。不手动跑 `rurge run`、`rurge dns lookup`；`rurge service` 只用 `--dry-run`。
- 不加 JavaScript 引擎，不写执行者，不把运行器接进引擎，不起 cron 的定时、不发三种事件，不加 `--script-concurrency` 与 `--script-memory-limit`（都是 M2b，设计第 11 节）。
- 不碰 `SCRIPT` 规则与 `[Host]` 的 `script:`（M3）；不做 `$httpClient` 等 M4 的全局；不做 `POST /v1/scripting/evaluate` 与手动的触发（阶段 6）。
- 不改 M1 的读与叠加、管理的做法：`[Script]` 在叠加里仍是 `Treatment::Front`；M2a 只在叠加之后的整节上读它。

**计划没有写到、要做决定的地方**

- 能按设计与总设计的原则定的：自己定，记进修正记录，写"执行者的裁定"。
- 要停下来列出、交给协调者的：去向写着"项目所有者"的（设计第 17 节）；会改变 M2-D1 ～ D24 或本计划 P1 ～ P11 的。
- 现有用例变红：P11 的表点了名的，照计划改，在提交说明里说；没点名的，停下来，记进修正记录，不顺手改期望值。

## 评审要点

设计没写透、而最可能咬到使用者的几种输入，与负责它们的任务和用例：

1. **从别处抄来的 `[Script]` 一行带着凭据**：`argument` 里带逗号、`=` 与引号（`argument="token=S3CR3T,x=1"`），`script-path` 是带令牌的 URL（`https://user:S3CR3T@…`、`…/s.js?token=S3CR3T`）。
   - 期望：这一行照常认下；`S3CR3T` 不出现在 `Debug`、诊断、脱敏视图、资源的标签、`GET /v1/scripting` 的答复里。
   - 用例（任务 0、2、3、7）：`crates/rurge-config/tests/secrets.rs` 的 `a_script_argument_is_redacted_in_both_forms`、`a_script_argument_is_never_shown`、`a_script_url_shows_only_its_origin`；`crates/rurge-api/tests/api.rs` 的 `scripting_never_shows_an_argument_or_a_token`。
2. **别的配置里写惯了的写法**：名字里有空格（`My Script = type=cron,…`）、旧写法的 `cron "0 9 * * 1-5" script-path=…`、参数的键大小写不一（`Script-Path=`）、别的应用才有的键（`img-url=`）、crontab 的宏（`@daily`）。
   - 期望：前三种照 Surge 认；别的应用的键一项一条 `W0001`、这一行照常；`@daily` 不认这一行，`W0012` 说出段数不对。一行的错不让载入失败。
   - 用例（任务 0、1、2）：`a_line_is_split_in_the_four_steps`、`a_macro_is_not_a_cron_expression`、`an_unknown_key_is_ignored_and_the_line_stays`。
3. **脚本名与存储的键不适合当文件名**：`a/b`、`..`、`CON`、只差大小写的两个名字、中文名、几百个字符长的名字。
   - 期望：日志与存储的文件都落在各自的目录里，文件名两两不同，在 Windows 上建得出来，使用者认得出是哪一个。
   - 用例（任务 5）：`file_names_are_safe_and_distinct`、`two_keys_that_differ_only_in_case_are_two_files`。
4. **本机的脚本文件不合适**：从别的目录起 `rurge`（相对路径）、记事本存的带 BOM 或 UTF-16 的文件、指到一个目录、超过 16 MiB、`HTTPS://` 大写开头的 URL。
   - 期望：相对路径照 Profile 所在的目录；BOM 去掉；UTF-16 与目录各给一条 `W0052`、说出原因，这一行照常认下、标成不可用；大写的 `HTTPS://` 当 URL。
   - 用例（任务 3）：`a_local_script_is_read_at_load_time`、`a_local_script_that_cannot_be_used_is_reported_once`。
5. **运行器在忙或在关**：N 个工作线程都占着时又来了一批；排着队时被关掉开关；执行者 panic；守护进程停止时有脚本卡住。
   - 期望：排队的从进队列算时限、到了就以 `timeout` 结束、不交给执行者；被关的是 `disabled`；panic 之后工作线程还在、并发不少一个；`close` 有界地返回。
   - 用例（任务 6）：`a_queued_run_times_out_without_running`、`a_panic_is_failed_and_the_worker_lives_on`、`close_cancels_and_returns_in_time`。

---

## 文件结构

| 文件 | 任务 | 职责 |
| --- | --- | --- |
| `crates/rurge-config/src/{script.rs（新）,lib.rs}`；`crates/rurge-config/tests/secrets.rs`；要时 `crates/rurge-config/src/redact.rs` | 0 | 一行怎样分成写法、名字与参数；脱敏的用例 |
| `crates/rurge-config/src/{cron.rs（新）,lib.rs}` | 1 | cron 表达式的读法；一小时跑几次 |
| `crates/rurge-config/src/{script.rs,config.rs,deferred.rs,diagnostic.rs}`；`crates/rurge-config/tests/secrets.rs`；语料库与模块例子的快照 | 2 | 15 个参数、不合的行、类型与 `Config::scripts`；`W0050`、`W0051`、`I0007`；`W0016` 不再有 `[Script]` |
| `crates/rurge-config/src/{script.rs,reach.rs,config.rs,diagnostic.rs}`；`crates/rurge-net/src/resource/mod.rs`；`crates/rurge-engine/src/{runtime.rs,external_resources.rs}`；快照；`crates/rurge-config/tests/secrets.rs` | 3 | 来源：本机读入与 `W0052`、`Reach`、`ResourceKind::Script` 与登记、`url_uses` 与 `fromModule` |
| `Cargo.toml`；`Cargo.lock`；`crates/rurge-script/{Cargo.toml,src/lib.rs,src/schedule.rs}`（新） | 4 | 新 crate；下一次与时间表 |
| `crates/rurge-script/src/{files.rs,store.rs,logs.rs}`（新） | 5 | 文件名与只属主可读写的写法；`$persistentStore` 的存放；脚本的日志文件 |
| `crates/rurge-script/src/runner.rs`（新） | 6 | 运行器 |
| `crates/rurge-engine/src/…`；`crates/rurge-api/src/{lib.rs,routes/features.rs,routes/misc.rs}`；`crates/rurge-api/tests/api.rs`；`crates/rurge-engine/tests/capture.rs` | 7 | `scripting` 开关；`GET /v1/scripting` |
| `docs/api/phase5.md`、`docs/surge-compatibility-matrix.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md` | 8 | 收尾 |

模块的名字与拆法可以照实际调整，调了记进修正记录。

任务的切法与设计第 15.1 节不同（订正设计第 20 节第 1 条）：cron 的读法提到参数之前（任务 1），因为任务 2 类型化 `cron` 的一行要用它、`I0007` 也要它；设计的任务 4（新 crate、下一次与时间表、存放、日志文件）拆成任务 4、5，各自一个评审的关口，运行器随之是任务 6；收尾多 `docs/requirements.md` 与两份 README（P10）。

## Task 0：开工前核对，`[Script]` 一行的分法与名字，脱敏

**做什么**：

1. **核对**（P1）：对着开工时的 `HEAD` 核对本计划引的名字、签名、行号与数，把对不上的逐条记进「执行期修正记录」（写"核对"），**单独提交一次**（`docs: 阶段 5 / M2a 任务 0：开工前核对（修正记录第 1 ～ N 行）`），再写代码。核对之前先跑一遍全量门禁，结果是 M2a 的基线，写进报告与第一行记录。
2. **`rurge-config`**：新文件 `script.rs` 里一行的分法（设计第 3.1 节）与旧形式的名字从 `script-path` 怎样取（第 3.3 节）（P3 ① ～ ③）。这一步只有分法，参数在任务 2 读。
3. **凭据用例先行**（设计第 3.5 节）：`crates/rurge-config/tests/secrets.rs` 加一条只经 `redact_profile` 的用例，跑它；照代码读，旧形式里参数部分以 `argument=` 开头的两种写法在开工时的 `redact.rs` 上漏（P3 ④）。红了就在**同一个提交里**改 `redact.rs`，用 `script.rs` 的同一个函数找参数部分（`CLAUDE.md`「一行怎样拆成各项」）。

**接口**：

```rust
// crates/rurge-config/src/script.rs（`pub mod script;` 按字母序放在 `rule` 与 `session` 之间）

/// How a `[Script]` line is written (phase 5 M2 design 3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// `name = key=value, …`
    Modern,
    /// `<type> <value> key=value, …`
    Legacy,
}

/// A `[Script]` line cut into its parts; nothing of it is read yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitLine {
    pub form: Form,
    /// `Modern`: the name, the left half of the first `=`, trimmed.
    /// `Legacy`: the first word, the type as written.
    pub head: String,
    /// `Legacy`: the value, its quotes taken off; `None` for `Modern`.
    pub value: Option<String>,
    /// Where the parameters start in the line, in bytes: the right half of
    /// the first `=` for `Modern`, what follows the value for `Legacy`.
    pub params_at: usize,
}

/// The seven types the manual names, lower-case (phase 5 M2 design 3.2).
pub const SCRIPT_TYPES: [&str; 7] =
    ["http-request", "http-response", "rule", "dns", "event", "cron", "generic"];

/// Cuts a line the way design 3.1 says, in its four steps. `None` when the
/// line has no `=`, or nothing before its first `=` (`W0050`, task 2).
pub fn split_line(raw: &str) -> Option<SplitLine>;

/// Where the parameters of a line in the legacy form start, the one place
/// that decides whether a line is in it: `split_line` and the redaction
/// (`redact.rs`) both ask it. `None` when the line is not in the legacy form.
pub(crate) fn legacy_params_at(raw: &str) -> Option<LegacyParts>;

/// The legacy form's parts: the type word ends at `kind_end`, the value
/// (quotes off) is `value`, the parameters start at `params_at`.
pub(crate) struct LegacyParts { pub kind_end: usize, pub value: String, pub params_at: usize }

/// The name a legacy `http-*`, `cron` or `event` line takes from its
/// `script-path` (phase 5 M2 design 3.3, the plan's P3 ③). `None` when it
/// gives an empty one.
pub fn name_of_path(script_path: &str) -> Option<String>;
```

`LegacyParts` 不派生 `Debug` 之外的东西也行，名字与可见性照实际调整（记进修正记录）；要的是"一个函数决定一行是不是旧形式"，`split_line` 与 `redact.rs` 都经它。

**用例**（文字照「表后的原文」；`script.rs` 的测试模块放在文件末尾）：

- `crates/rurge-config/src/script.rs` 的测试模块（先红：`split_line`、`name_of_path` 先写成 `todo!()` 之外的空实现，例如 `None`，看用例红在期望上）：
  1. `a_line_is_split_in_the_four_steps`（评审要点 2），每一行断言 `form`、`head`、`value` 与 `&raw[params_at..]`：
     - `Cookie = type=http-response, pattern=^https?://x\.test/, script-path=s.js` → `Modern`、`Cookie`、`None`、`type=http-response, pattern=^https?://x\.test/, script-path=s.js`（右半去掉开头的空白）；
     - `My Script = type=cron, cronexp="0 9 * * *", script-path=s.js` → `Modern`、`My Script`（第一个词 `My` 不是类型，第 4 步）；
     - `cron job = type=cron, cronexp="0 9 * * *", script-path=s.js` → `Modern`、`cron job`（第 3 步试旧形式：值是 `job`，余下 `= type=cron, …` 的第一项的键是空的，不成立）；
     - `cron "0 9 * * 1-5" script-path=s.js, timeout=10` → `Legacy`、`cron`、`Some("0 9 * * 1-5")`、`script-path=s.js, timeout=10`；
     - `http-response ^http://example.com script-path=x.js,requires-body=true`（手册的例子）→ `Legacy`、`http-response`、`Some("^http://example.com")`、`script-path=x.js,requires-body=true`；
     - `HTTP-Request ^http://x\.test/ script-path=x.js` → `Legacy`、`HTTP-Request`（类型不分大小写，`head` 是写的样子）；
     - `http-request ^http://x\.test/\?a=b script-path=s.js` → `Legacy`，值是 `^http://x\.test/\?a=b`（第一个 `=` 在值里，第 1 步的左半有空白）；
     - `generic my panel script-path=p.js` → `Modern`、`generic my panel script-path`（旧形式余下的第一项 `panel script-path=p.js` 的键带空白，不成立）；
     - `cron "0 9 * * * script-path=s.js` → `Modern`（引号没有闭合，旧形式不成立）；
     - `generic panel` 与 `generic "my panel"` 之后没有参数、整行没有 `=` → `None`；`= type=cron, script-path=s.js` → `None`；`http-request ^http://x\.test/\?a=b`（有 `=`、旧形式成立、余下是空的）→ `Legacy`、`&raw[params_at..]` 是空的。
  2. `a_legacy_line_takes_its_name_from_the_script_path`（`name_of_path`，P3 ③）：
     - `https://example.com/a/b/s.js?token=S3CR3T#x` → `s.js`；`HTTPS://example.com/s.js` → `s.js`；
     - `scripts/x.js` → `x.js`；`scripts\x.js` → `x.js`（两种分隔符在各平台上都认）；`x.js` → `x.js`；
     - `https://example.com/dir/` → `None`；`dir/` → `None`；空的 → `None`；
     - 返回的名字不解百分号编码：`https://example.com/a%20b.js` → `a%20b.js`。
- `crates/rurge-config/tests/secrets.rs`：`a_script_argument_is_redacted_in_both_forms`（评审要点 1；只经 `redact_profile`，不载入）。一段 `[Script]`，六行：
  ```text
  A = type=generic, script-path=a.js, argument="token=S3CR3T,x=1"
  B = type=generic, argument=S3CR3T-b, script-path=b.js
  http-response ^http://x\.test/ script-path=c.js,argument=S3CR3T-c
  generic d argument=S3CR3T-d,script-path=d.js
  http-request ^http://x\.test/\?a=b argument=S3CR3T-e,script-path=e.js
  cron "0 9 * * *" argument="S3CR3T-f,x",script-path=f.js
  ```
  之后另有一段 `[Proxy]`，一行 `event proxy hk = http, 127.0.0.1, 80, user, S3CR3T-p`（它照旧形式也读得通，P3 ④）。
  断言：`leaks(&redact_profile(&text))` 是空的；行数不变；`a.js` ～ `f.js` 六个名字都还在（脱敏只遮 `argument` 的值，不多遮）；`[Script]` 的第 1、2、3、5 行与开工时 `redact_profile` 的结果逐字节相同（只有第 4、6 行变，P3 ④）；`[Proxy]` 那一行不漏（`S3CR3T-p` 不在，已含在 `leaks` 里；它开工时就不漏，挡的是只照旧形式脱敏的改法，不要求与开工时逐字节相同）。
  - 照代码读，开工时漏的是第 4、6 行（P3 ④ 说为什么）：用例先红在这两行上。照代码读错了、六行都已经遮住：不改 `redact.rs`，把实际结果记进修正记录（写"核对"），用例照样留着。

**判据**：

- 上面的三条用例绿；`redact.rs` 的现有用例不改一个字照旧绿（`cargo test -j 4 --workspace --lib -- redact::`），`secrets` 的其余用例照旧绿。
- `redact.rs` 的改动只有 P3 ④ 那一处，经 `script::legacy_params_at` 找参数部分；旧形式脱敏之后再走一遍 `redact_entry`。
- 门禁过，结果行数同基线，通过的数比基线多 3。

**提交**：先是核对的 `docs:` 提交；之后 `feat(config): [Script] 一行的两种写法怎样分、旧形式的名字，脱敏照同一种分法`。

---

## Task 1：cron 表达式的读法

**做什么**：新文件 `crates/rurge-config/src/cron.rs`：读一个表达式（设计第 5.1 节）与"一小时跑几次"（第 5.2 节的算法）（P4 ① ～ ③）。诊断在任务 2 读 `[Script]` 时给，这里只交回结果与说明。

**接口**：

```rust
// crates/rurge-config/src/cron.rs（`pub mod cron;` 按字母序放在 `config` 与 `deferred` 之间）

/// A cron expression as read at load time (phase 5 M2 design 5.1). Each
/// field is the set of the values it allows, one bit each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSpec {
    /// As written, its outer white space trimmed: `$cronexp` and
    /// `GET /v1/scripting` show it.
    pub source: String,
    /// Bits 0 to 59. A five-field expression has bit 0 only.
    pub seconds: u64,
    /// Bits 0 to 59.
    pub minutes: u64,
    /// Bits 0 to 23.
    pub hours: u32,
    /// Bits 1 to 31.
    pub days: u32,
    /// Bits 1 to 12.
    pub months: u16,
    /// Bits 0 to 6, 0 being Sunday; a 7 that was written is bit 0.
    pub weekdays: u8,
    /// The day field starts with `*`.
    pub any_day: bool,
    /// The weekday field starts with `*`.
    pub any_weekday: bool,
}

/// Reads `text`. `Err` is why it cannot be read, in the words of design 5.1;
/// it quotes the field and the item, never anything else of the line.
pub fn parse(text: &str) -> Result<CronSpec, String>;

impl CronSpec {
    /// How many times it fires in an hour in which it fires at all: the
    /// number of second bits times the number of minute bits (design 5.2).
    pub fn fires_per_hour(&self) -> u32;
    /// Whether a day of a month and a day of the week satisfy the day and
    /// weekday fields together, the way Vixie cron reads them (design 5.1).
    pub fn day_matches(&self, day: u32, weekday: u32) -> bool;
}
```

**用例**（`cron.rs` 的测试模块，文件末尾；每条先红：`parse` 先交回 `Err(String::new())`、两个方法先交回 0 与 `false`）：

1. `five_and_six_fields`：`0 9 * * 1-5` → `seconds` 只有第 0 位、`minutes` 只有第 0 位、`hours` 只有第 9 位、`days` 与 `months` 全满、`weekdays` 是第 1 ～ 5 位、`any_day` 真、`any_weekday` 假；`*/15 0 9 * * *` 的 `seconds` 是第 0、15、30、45 位；`source` 是去掉首尾空白的原文（`"  0 9 * * *  "` → `"0 9 * * *"`）；段之间是多个空格或制表符也读得出。
2. `the_number_of_fields_is_five_or_six`：`0 9 * *`、`0 0 9 * * * *`、空的、只有空白 → `Err`，文字是 C1（`expected 5 or 6 fields, found 4` 等）。
3. `each_field_has_its_range`：秒与分 `60`、时 `24`、日 `0` 与 `32`、月 `0` 与 `13`、周 `8` → `Err`，文字是 C2，`{field}` 与 `{item}` 对；周的 `0` 与 `7` 都是星期日（`weekdays` 都是第 0 位）。
4. `names_steps_and_ranges`：`jan`、`JAN`、`Dec` 与 `sun` ～ `sat` 读得出、能用在区间里（`mon-fri` 同 `1-5`，`MON-FRI` 也是）；`a-b/n` 在区间里每 `n` 个取一个（`10-20/5` → 10、15、20）；`*/n` 从这一段的最小值起（日 `*/10` → 1、11、21、31）；`a/n` 当作 `a-最大值/n`（分 `5/20` → 5、25、45）；逗号分开的几项取并集（`1,3-4,*/30`）。
5. `items_that_cannot_be_read`：`a > b`（`5-1`）、空的项（`1,,2`、`1,`）、`/0`、`/x`、`*/`、`-1`、`1-`、`foo`、`jan` 写在周一段、`mon` 写在月一段 → `Err`，C2 的文字说是哪一段、哪一项。
6. `day_and_weekday_are_read_the_vixie_way`（`day_matches`）：
   - `0 0 1 * 1`（两段都不以 `*` 开头）：1 号（不论星期几）与每个星期一都满足，2 号的星期二不满足；
   - `0 0 1 * *`：只有 1 号；`0 0 * * 1`：只有星期一；`0 0 * * *`：每天；
   - `0 0 */2 * 1`（日一段以 `*` 开头）：两段都要满足——3 号的星期一满足，3 号的星期二与 2 号的星期一都不满足。
7. `fires_per_hour_counts_seconds_and_minutes`：`* * * * *` → 60；`0 * * * *` → 1；`*/6 * * * *` → 10；`*/5 * * * *` → 12；`0 9 * * *` → 1；`*/30 * * * * *` → 120；`0 0 31 2 *`（永不到）→ 1（这个数只看秒与分）。
8. `a_date_that_never_comes_is_read`：`0 0 31 2 *` 与 `0 0 30 2 *` 读得出（`Ok`），载入时不告警（任务 2 不给它诊断）。

**判据**：

- 上面八条用例绿（`cargo test -j 4 --workspace --lib -- cron::`）。
- `cron.rs` 不依赖 `chrono`，不读时钟（"下一次"在任务 4）。
- 门禁过，结果行数同基线，通过的数比任务 0 多 8。

**提交**：`feat(config): cron 表达式的读法`。

---

## Task 2：15 个参数、不合的行与类型，`[Script]` 不再是"解析了但不生效"

**做什么**：

1. **`rurge-config`**：`script.rs` 里读一行的参数、定名字、给不合的行告警，类型化成 `Config::scripts`（设计第 3.2 ～ 3.4、4 节；P5 ① ～ ⑥）。这一步不读文件、不看 `Reach`（任务 3）：`ScriptSource::Local` 只有写的样子与解析之后的路径。
2. 诊断码 `W0050`、`W0051`、`I0007`（设计第 12 节；P5 ⑦）。
3. `deferred.rs` 的 `DEFERRED` 去掉 `"Script"`；`W0016` 的三条现有用例改用 `[Panel]`；语料库与模块例子的两份快照随之改（P5 ⑧，P11 的表）。

**接口**：

```rust
// crates/rurge-config/src/script.rs

/// One `[Script]` line that was kept (phase 5 M2 design 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    pub kind: ScriptKind,
    pub source: ScriptSource,
    /// `timeout`, 5 seconds when it is not written.
    pub timeout: Duration,
    /// `argument`; `Debug` does not show it.
    pub argument: Option<Secret<String>>,
    pub debug: bool,
    /// The line; a module's line names its module through the span's origin.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptKind {
    HttpRequest(HttpScript),
    HttpResponse(HttpScript),
    Rule,
    Dns,
    /// `None`: no `event-name`, so it never runs (the manual).
    Event(Option<EventName>),
    Cron(CronSpec),
    Generic,
}

impl ScriptKind {
    /// The type as the manual writes it (`http-request` …): the one place
    /// that names a type for messages, `GET /v1/scripting` and the logs.
    pub fn name(&self) -> &'static str;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpScript {
    pub pattern: Pattern,
    pub requires_body: bool,
    pub max_size: MaxSize,
    pub binary_body_mode: bool,
    pub full_header_mode: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaxSize {
    Bytes(u64),
    /// `-1`: only the hard limit of phase 5 M3.
    Unlimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventName { EngineStarted, ProfileReloaded, NetworkChanged, Notification }

impl EventName {
    /// As the manual writes it (`engine-started` …).
    pub fn name(self) -> &'static str;
}

#[derive(Clone, PartialEq, Eq)]
pub enum ScriptSource {
    /// A file on this machine: `script-path` as written (trimmed), and that
    /// path joined to the folder of the profile when it is relative.
    Local { written: String, path: PathBuf },
    /// A URL rurge downloads; `update_interval` in seconds, 86400 when it is
    /// not written.
    Remote { url: Url, update_interval: i64 },
}
/// `Local` in full; `Remote` shows only `rurge_config::remote::origin(url)`
/// and the interval: a script's URL often carries a token in its query
/// (phase 5 M2 design 13).
impl fmt::Debug for ScriptSource { /* … */ }

/// Reads the section's active lines in order, the way `parse_map_local` does;
/// `base_dir` is the folder of the main profile. Reads no file.
pub fn parse<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    base_dir: &Path,
    diags: &mut Diagnostics,
) -> Vec<Script>;

// crates/rurge-config/src/config.rs
pub struct Config {
    // … after `rewrite`:
    /// `[Script]`: the lines that were kept, in the order of the section
    /// after the modules are laid (phase 5 M2 design 4).
    pub scripts: Vec<Script>,
    // …
}
```

`script.rs` 用 `crate::spec::Secret`（照 `crates/rurge-config/src/spec/secret.rs` 实际导出的路径）、`crate::rule::Pattern`、`crate::cron::{self, CronSpec}`、`crate::value::{split_fields, ParamMap, parse_bool}`、`crate::spec::reader::is_plain_name`。`lib.rs` 加 `pub use script::{Script, ScriptKind, ScriptSource, HttpScript, MaxSize, EventName};`（与别的 `pub use` 同样按字母序）。

**用例**（`script.rs` 的测试模块，经 `crate::config::from_text(text, Path::new("/profiles/t.conf"), &LoadOptions::for_tests())` 载入；每条先红：`parse` 先交回空的 `Vec`、不给诊断；文字照「表后的原文」，诊断断言码、整句消息、`hint` 与 `span.line`）：

1. `each_type_and_its_defaults`：七种类型各一行（现代形式，只写必填的）→ 七个 `Script`；`timeout` 5 秒、`debug` 假、`argument` 无；`http-*` 的 `requires_body`、`binary_body_mode`、`full_header_mode` 假、`max_size` 是 `Bytes(10485760)`；`event` 没写 `event-name` → `Event(None)`；没写 `type` → `Generic`；URL 的 `update_interval` 是 86400；本机的相对路径 `s.js` → `written` 是 `s.js`、`path` 是 `/profiles/s.js` 照 `Path::join` 的结果（断言写 `Path::new("/profiles").join("s.js")`，不写分隔符）；`ScriptKind::name()` 七个都对。
2. `every_parameter_is_read`：每个参数写成非缺省的值（`timeout=30`、`debug=true`、`argument="a,b"`、`engine=JSC`、`requires-body=1`、`max-size=-1`、`binary-body-mode=yes`、`full-header-mode=true`、`script-update-interval=600`、`event-name=network-changed`、`wake-system=true` 等）→ 类型里的值都对；`argument` 是 `a,b`；`max-size=0` → `Bytes(0)`；`Type=CRON`、`Script-Path=` 这样大小写不一的键照样认（评审要点 2）。
3. `values_that_cannot_be_read`：P5 ⑤ 表里每个参数一行写一个读不出的值 → 各一条 `W0012`（S5，`{reason}` 是那一格的说明），这一行不进 `scripts`；一行写了两个读不出的值 → 两条 `W0012`、按 P5 ⑤ 的表的次序；`timeout=0`、`max-size=-2`、`script-update-interval=1.5`、`pattern=(`、`cronexp="0 9 * *"`（说明是 C1）、`script-path=https://exa mple.com/s.js`（URL 读不出）都在里面。
4. `an_unknown_key_is_ignored_and_the_line_stays`（评审要点 2）：`img-url=x` → `W0001` 的 S7（`img-url`），`Img-Url=x` → S8（键不是普通的名字），没有 `=` 的一项 `foo` → S8；`argument=a,b`（没有引号）→ 值是 `a`、`b` 是没有 `=` 的一项 → S8，消息里没有 `b`；这些行都照常进 `scripts`。
5. `a_parameter_for_another_type_is_ignored`：`cron` 写了 `pattern` → `W0028` 的 S9（`` `pattern` does not apply to `cron` scripts ``），它的值不读（写一个编不过的正则，也只有这一条）；`rule` 写了 `cronexp`、`generic` 写了 `event-name`、`http-request` 写了 `wake-system` 同理；本机路径的脚本写了 `script-update-interval` → S10；这些行都照常进 `scripts`。
6. `the_first_of_a_key_counts`：同一个键写两次（`timeout=10, timeout=x`）→ 取第一个、没有诊断；旧形式的值与参数里又写的同一个键（`cron "0 9 * * *" cronexp="0 10 * * *", script-path=s.js`）→ 以值为准（`source` 是 `0 9 * * *`）、没有诊断。
7. `lines_that_are_not_scripts`：设计第 3.4 节表的前四行，每种一行 → `W0050`，消息是 S1 ～ S4、提示是 H1 ～ H4，这一行没有别的诊断（例如缺 `script-path` 的行另有一个不认识的键，也只有 S2）；S4 的 `{type}` 是 `ScriptKind::name()` 的写法（写的是 `HTTP-Request` 时消息里是 `http-request`）。
8. `names_of_legacy_lines`：旧形式 `generic my-panel script-path=p.js` 的名字是 `my-panel`；`cron "0 9 * * *" script-path=https://h.test/a/n.js?t=1` 的名字是 `n.js`；`event network-changed script-path=dir/e.js` 的名字是 `e.js`、`event-name` 是 `NetworkChanged`；`http-request ^http://x\.test/ script-path=https://h.test/dir/` → S1。
9. `a_second_script_of_a_name_is_ignored`：同名的第二行 → `W0051`（S6、缺省提示 H5），第一行留着；`A` 与 `a` 两个都留着（区分大小写）；第一行被别的原因拒掉时，第二行照常留着（重名只在留下的行之间比）。
10. `a_frequent_cron_is_a_hint`：`*/6 * * * *` 没有 `I0007`；`*/5 * * * *` 有一条 `I0007`（`Severity::Info`，S11，缺省提示 H6）；`*/30 * * * * *` 有；`0 0 31 2 *` 没有。
11. `a_macro_is_not_a_cron_expression`（评审要点 2）：`cronexp=@daily` → `W0012`，S5 的 `{reason}` 是 `expected 5 or 6 fields, found 1`，这一行不进 `scripts`。
12. `scripts_keep_the_order_of_the_section`：三行 → `scripts` 的名字与 `span.line` 照写的次序；`[Script]` 一节没有了 `W0016`、`config.deferred.get("Script")` 是 `None`。

另：`crates/rurge-config/src/deferred.rs` 的 `prefix_and_membership_matching` 加一句 `assert!(!is_deferred("Script"));`（注释 `// typed since phase 5 M2a`），`assert!(is_deferred("Panel"));` 也加上。

`crates/rurge-config/tests/secrets.rs`：`a_script_argument_is_never_shown`（评审要点 1）——载入一段 Profile（另起一段，不改 `profile()`），`[Script]` 里：现代形式 `argument="token=S3CR3T,x=1"`；旧形式 `generic g argument=S3CR3T-g,script-path=g.js`；`argument=S3CR3T-u,x`（没有引号，`x` 成了没有 `=` 的一项）；一行带 `argument=S3CR3T-t` 又写了 `timeout=0`（`W0012`，这一行不认）→ `format!("{:#?}", loaded.config)` 与 `format!("{:#?}", loaded.diagnostics)` 经 `leaks` 都是空的；四个名字里留下的三个在 `scripts` 里、`argument` 的 `expose()` 是写的值。

**判据**：

- 上面的用例绿；`secrets` 的现有用例照旧绿（`profile()` 里那一行 `[Script]` 从此被类型化，`the_profile_loads` 仍然没有错误）。
- `cargo test -j 4 --workspace --lib -- config::` 里 P11 点名的三条照表改过之后绿，别的不改一个字照旧绿。
- 两份快照只改 P5 ⑧ 说的那几行；读过新的 `.snap` 再提交。
- `Config` 的结构体字面量只有 `config.rs` 一处（任务 0 核对过），加了 `scripts`。
- 门禁过，结果行数同基线，通过的数比任务 1 多 13（`script.rs` 的 12 条与 `secrets` 的 1 条）。

**提交**：`feat(config): [Script] 的 15 个参数与不合的行，类型化成 Config::scripts，不再是"解析了但不生效"`。

---

## Task 3：脚本的来源

**做什么**（设计第 6 节；P6）：

1. **本机路径只在 `Reach::Anywhere` 的行里认**：`reach.rs` 加 `script_refusal()`；`script::parse` 里读完参数之后，`Local` 的脚本在 `entry.origin.reach().script_refusal()` 有值时给 `W0033`、不认这一行（P6 ④）。
2. **本机的脚本在一次载入里读一遍**：`script.rs` 加 `ScriptText`、`Missing`、`script_text`、`check_text`、`read_texts`；`Config` 多一个字段 `script_texts`；`from_profile` 不读文件，整份类型化完之后由 `read_texts` 读（`finish` 与 `module::load::lay` 两处，P6 ①）；读不成的给 `W0052`（新码，P6 ②、③）。
3. **URL 的脚本是资源管理器的 `script`**：`ResourceKind::Script`；引擎建运行时时登记（`get_checked`，`Check` 是 `script::check_text`），运行时留着每个 URL 脚本的标签与句柄（任务 7 用）；外部资源的类型名 `script`（P6 ⑤）。
4. **`fromModule`**：`Config::url_uses` 在 `[Map Local]` 之后收 `[Script]` 的 URL（设计第 6.3 节）。

**接口**：

```rust
// crates/rurge-config/src/script.rs（加）

/// The most a script may be, as it is stored (phase 5 M2 design 6.1).
pub const SCRIPT_MAX: u64 = 16 * 1024 * 1024;

/// The text of a script as rurge hands it on: `Debug` shows only its length
/// (`ScriptText(<n> bytes)`), since a script may hold a token.
#[derive(Clone, PartialEq, Eq)]
pub struct ScriptText(Arc<str>);
impl ScriptText {
    pub fn as_str(&self) -> &str;
}

/// Why a script cannot be used (design 6.1; `NotAFile` is the plan's P6 ③).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    NotFound,
    NotAFile,
    TooLarge,
    NotUtf8,
    /// The system's description of the error; never anything of the file.
    Unreadable(String),
}
impl Missing {
    /// `{why}` of `W0052`, and what a download that fails the check says.
    pub fn why(&self) -> String;
    /// The hint of `W0052` for it.
    pub fn hint(&self) -> &'static str;
}

/// What `bytes` are as a script: at most `SCRIPT_MAX` as stored, one BOM at
/// the start taken off, strict UTF-8. The one reading of a script's bytes:
/// the local file at load time and the check of a download both ask it.
pub fn script_text(bytes: &[u8]) -> Result<ScriptText, Missing>;

/// The check the resource manager runs on a downloaded script (design 6.2);
/// `Err` is `Missing::why()`.
pub fn check_text(bytes: &[u8]) -> Result<(), String>;

/// Reads each local script of `scripts` once (the plan's P6 ① and ②): by the
/// path it is read from; every line whose script cannot be used gets a
/// `W0052`.
pub(crate) fn read_texts(
    scripts: &[Script],
    diags: &mut Diagnostics,
) -> BTreeMap<PathBuf, Result<ScriptText, Missing>>;

// crates/rurge-config/src/config.rs
pub struct Config {
    // … after `scripts`:
    /// The text of each local script, by the path it was read from: read once
    /// a load, after the profile is typed with its modules (the phase 5 / M2a
    /// plan's P6 ①). A URL script's text is the resource manager's.
    pub script_texts: BTreeMap<PathBuf, Result<ScriptText, Missing>>,
    // …
}

// crates/rurge-config/src/reach.rs
impl Reach {
    /// What is said when text of this reach names a local file as a script,
    /// if it may not; the line is ignored (phase 5 M2 design 6.1).
    pub(crate) fn script_refusal(self) -> Option<Refusal>;
}

// crates/rurge-net/src/resource/mod.rs：`MapLocal` 与 `System` 之间
pub enum ResourceKind {
    // …
    /// A script a `[Script]` line names by a URL (phase 5 M2 design 6.2).
    Script,
    // …
}

// crates/rurge-engine/src/runtime.rs
/// A URL script of a generation (phase 5 M2 design 6.2): how
/// `GET /v1/scripting` calls it, and the resource its text comes from.
pub(crate) struct RemoteScript {
    pub(crate) label: String,
    pub(crate) handle: ResourceHandle,
}
pub struct Runtime {
    // … after `rewrite`:
    /// The URL scripts of this generation, by the script's name.
    pub(crate) remote_scripts: HashMap<String, RemoteScript>,
}
/// Registers the resource of each URL script (design 6.2): after the stack is
/// built, so that the first downloads of the stack are not waited for these.
fn register_scripts(config: &Config, resources: &ResourceManager) -> HashMap<String, RemoteScript>;
```

`lib.rs` 的 `pub use script::{…}` 加上 `ScriptText`、`Missing`。`ScriptText` 与 `Missing` 的派生与 `Debug` 照上面；`Config` 的派生不变。

**用例**（每条先红；文字照「表后的原文」）：

- `crates/rurge-config/src/script.rs` 的测试模块：
  1. `script_bytes_are_read_one_way`：`script_text` 对 `EF BB BF` 加 `// a test script\n` 交回不带 BOM 的文字；两个 BOM 只去掉第一个（文字以 `\u{FEFF}` 开头）；`FF FE 61 00`（UTF-16 LE）是 `NotUtf8`；`SCRIPT_MAX` 个 `a` 是 `Ok`、多一个是 `TooLarge`（上限按存着的字节数算，BOM 也算，P6 ②）；`check_text` 对后两种交回的 `Err` 是 W4、W3（`it is not UTF-8`、`it is larger than 16 MiB`）；五种 `Missing` 的 `why()` 与 `hint()` 照表后的 W1 ～ W5、H7 ～ H11（`Unreadable("x")` 的 `why()` 是 `x`）；`format!("{:?}", text)` 是 `ScriptText(17 bytes)` 这样只有长度。
  2. `a_local_script_is_read_at_load_time`（评审要点 4；临时目录 `dir`，`crate::config::from_text(text, &dir.join("t.conf"), &LoadOptions::for_tests())`，Profile 不必写到磁盘）：`a.js`（带 BOM）、`sub/b.js`（相对路径，在子目录里）与一个绝对路径的 `c.js`（`script-path=` 后写 `dir.join("c.js")` 的 `display()`）三个文件；四行脚本，其中两行都写 `a.js` → 诊断是空的；四行都在 `scripts`；`script_texts` 恰好三项，键是 `dir.join("a.js")`、`dir.join("sub/b.js")`、`dir.join("c.js")`，值都是 `Ok`，`a.js` 的文字没有 BOM；用例的当前目录不是 `dir`（相对路径照 Profile 所在的目录，不照当前目录）。
  3. `a_local_script_that_cannot_be_used_is_said`（评审要点 4；临时目录）：`missing.js` 不在、`d.js` 是一个目录、`u16.js` 是 UTF-16 LE 的文字（`FF FE` 开头）、`big.js` 是 `SCRIPT_MAX + 1` 个字节 → 四条 `W0052`，消息是 S12、`{path}` 是这一行写的样子（`missing.js` 等，不是解析之后的路径）、`{why}` 依次是 W1、W2、W4、W3，提示依次是 H7、H8、H10、H9，`span.line` 是那一行；四行都还在 `scripts`；`script_texts` 里四项都是对应的 `Missing`。不能读的文件（`Unreadable`）在三个平台上造不出同一种，不写用例（`why()` 由用例 1 钉住）。
- `crates/rurge-config/src/reach.rs` 的测试模块：`only_the_users_own_text_runs_a_local_script`，照 `only_the_users_own_text_names_a_local_file_for_map_local` 的样子：`Anywhere` 是 `None`，`ManagedCopy` 与 `Nowhere` 是 S13、S14 与 H12、H13。
- `crates/rurge-config/src/config.rs` 的测试模块：
  4. `local_scripts_in_downloaded_text_are_refused`，照 `map_local_paths_in_a_remote_include_are_refused` 与 `load_copy` 的写法：远程 include 里的 `[Script]` 一行 `inc = type=generic, script-path={PATH_MARK}.js` → `W0033`，消息是 `` [Script] `inc`: `` 接 S14、提示 H13；托管配置的副本里 `copy = type=generic, script-path={PATH_MARK}.js` → `` [Script] `copy`: `` 接 S13、提示 H12；这两行不在 `scripts`，同一段文字里写 URL 的另一行在；`assert_no_path_is_shown(&l)`。
  5. `from_profile_reads_no_script`：临时目录里有 `a.js`，Profile 写它；`from_profile(…)` 交回的 `script_texts` 是空的、没有 `W0052`；`from_text` 载入同一段文字时 `script_texts` 有它（P6 ①：读只在类型化之后做一次）。
  6. `url_uses_follows_the_order_of_design_13`（现有用例，P11）：Profile 末尾加 `[Script]\ns = type=generic, script-path=https://sets.example/s.js\n`，期望末尾加 `("https://sets.example/s.js", 13)`；文档注释的次序里加上 `[Script]`。
- `crates/rurge-config/src/module/load.rs` 的测试模块（用它已有的 `write`、`load_with`、`enabled`、`installed`）：
  7. `a_local_script_is_said_once_with_its_argument_masked`：本地模块 `m.sgmodule` 的头写 `#!arguments=dir:scripts`、`[Script]` 里 `x = type=generic, script-path={{{dir}}}/x.js`，设置给 `dir` 的值是 `S3CR3T-dir`；另一个本地模块 `n.sgmodule` 只加一条规则（于是有三遍类型化）；Profile 的 `[Script]` 写 `p = type=generic, script-path=gone.js` → 恰好两条 `W0052`（`p` 一条、`x` 一条）；`x` 那一条的消息里是 `{{{dir}}}/x.js`，`S3CR3T` 不在任何诊断的 `to_string()` 与 `Debug` 里。
  8. `an_installed_module_cannot_run_a_local_script`：已安装的模块（启用）的 `[Script]` 写 `l = type=generic, script-path=l.js` 与 `u = type=generic, script-path=http://127.0.0.1:1/u.js` → `l` 一条 `W0033`（S14、H13）、不在 `scripts`；`u` 在、是 `Remote`；模块照常叠上。
- `crates/rurge-config/tests/secrets.rs`：`a_script_url_shows_only_its_origin`（评审要点 1）：`[Script]` 里 `t = type=generic, script-path=https://user:S3CR3T-pw@h.test/s.js?token=S3CR3T-q`，与一行读不出的 URL `v = type=generic, script-path=https://exa mple.test/S3CR3T-v.js` → 载入之后 `format!("{:#?}", loaded.config)` 与 `format!("{:#?}", loaded.diagnostics)` 经 `leaks` 都是空的；`t` 的 `Debug` 里有 `https://h.test/…`；`v` 是一条 `W0012`（V1）。脱敏视图对查询里的令牌照它已有的做法，这条用例不断言（设计第 13 节）。
- `crates/rurge-engine/src/external_resources.rs` 的测试模块：`only_a_rule_set_and_a_domain_set_are_read_as_sets`（现有用例，P11）的列表加上 `ResourceKind::Script`。
- `crates/rurge-engine/tests/external_resources.rs`：`url_scripts_are_listed_as_scripts`（照 `generation_with_module` 另写一个夹具，不改它）：
  - 服务端给 `/s.js`（`// a test script\n`）、`/m.js`（同样的文字）与 `/bad.js`（字节 `FF FE 61 00`）；Profile 的 `[Script]` 写 `s = type=generic, script-path=<url /s.js>?token=S3CR3T` 与 `bad = type=generic, script-path=<url /bad.js>`；启用的本地模块 `m` 写 `m = type=generic, script-path=<url /m.js>`。
  - `wait_until` 三项都下载过（`ready` 或 `error` 有值）之后：外部资源里恰好三项的 `kind` 是 `script`；每项的 `path` 以 `script ` 开头、以 `(<origin>)` 结尾（`origin` 是 `rurge_config::remote::origin`），没有一项的 `path` 与 `format!("{listing:?}")` 里有 `S3CR3T`；`/m.js` 那一项的 `from_module` 是 `Some("m")`，另两项是 `None`；`/bad.js` 那一项 `ready` 是假、`error` 是 `Some("it is not UTF-8")`；另两项 `ready` 是真。
- 快照（P11）：语料库 `kitchen-sink` 多四条 `W0052`（`ssid-rule.js`、`dnspod.js`、`cron.js`、`panel.js` 不在 `tests/corpus/valid/` 里）；模块例子 `script-and-rules` 多两条（`x.js`、`y.js`）。读过新的 `.snap` 再提交。

**判据**：

- 上面的用例绿；P11 点名的现有用例照表改过之后绿，别的不改一个字照旧绿。
- `from_profile` 不读脚本文件；`read_texts` 只在 `finish`（不叠模块的那一支）与 `lay`（逐个叠加之后、遮挡之前）两处调（P6 ①）。
- `W0052` 与 `W0033` 的消息里没有参数的值，只有名字与写的路径（设计第 3.4 节）；代换进去的值在 `W0052` 里遮回（用例 7）。
- `crates/rurge/tests/sockets.rs` 的 `LISTED` 仍是 26 行（登记用资源管理器已有的下载，不新建客户端）。
- 门禁过，结果行数同基线，通过的数比任务 2 多 10（`script.rs` 3 条、`reach.rs` 1 条、`config.rs` 2 条、`load.rs` 2 条、`secrets` 1 条、引擎 1 条；`url_uses…` 与 `only_a_rule_set…` 是改的现有用例，不算新的）。

**提交**：`feat(config): 脚本的来源：本机的在载入时读一遍（W0052）、只在用户自己的文字里认（W0033），URL 的是资源管理器的 script`。

---

## Task 4：新 crate `rurge-script`，下一次与时间表

**做什么**（设计第 5.3、5.4 节；P2、P4 ④ ～ ⑥）：

1. 根 `Cargo.toml` 的 `[workspace.dependencies]` 加 `chrono` 一行；新建 `crates/rurge-script/{Cargo.toml,src/lib.rs}`（P2）。
2. `crates/rurge-script/src/schedule.rs`：`next_after`、`Schedule`、`Due`、`LATE_LIMIT`（P4 ④、⑥）；测试模块里的 `TestZone`（P4 ⑤）。

**先量、再编**（P2 ③）：改完两个 `Cargo.toml` 之后，第一条 cargo 命令是 `cargo tree --offline -e features -f '{p} [{f}]' -i windows-core --depth 0`（它离线地解析并写好 `Cargo.lock`）；它要联网或报错就停下报告。接着量全局约束「依赖」里的三个包，与写计划时的一字不差；再看 `git diff Cargo.lock`：只多了 `rurge-script` 一项（`dependencies` 是 `chrono` 与 `rurge-config`），`chrono` 一项不变，`[[package]]` 521 个。都对了才编译。

**接口**：

```rust
// crates/rurge-script/src/lib.rs
//! (P2 ② 的文档注释)
pub mod schedule;

// crates/rurge-script/src/schedule.rs
use chrono::{DateTime, TimeZone, Utc};
use rurge_config::cron::CronSpec;

/// How late a due script may be found and still run (phase 5 M2 design 5.4).
pub const LATE_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// When `spec` is next due after `after`, on the wall clock of `zone`
/// (design 5.3); `None` when it is not due within nine years.
pub fn next_after<Tz: TimeZone>(spec: &CronSpec, after: DateTime<Utc>, zone: &Tz) -> Option<DateTime<Utc>>;

/// The cron scripts of a generation and when each is next due (design 5.4):
/// pure — the caller gives the time; nothing here reads a clock.
pub struct Schedule<Tz: TimeZone> { /* entries: Vec<(Arc<str>, CronSpec, Option<DateTime<Utc>>)>, zone: Tz */ }
impl<Tz: TimeZone> Schedule<Tz> {
    pub fn new(entries: Vec<(Arc<str>, CronSpec)>, now: DateTime<Utc>, zone: Tz) -> Self;
    pub fn next_wake(&self) -> Option<DateTime<Utc>>;
    pub fn due(&mut self, now: DateTime<Utc>) -> Due;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Due {
    pub run: Vec<Arc<str>>,
    pub late: Vec<Arc<str>>,
}
```

**用例**（`schedule.rs` 的测试模块；先红：`next_after` 先交回 `None`、`due` 先交回空的 `Due`、`next_wake` 先交回 `None`；`CronSpec` 经 `rurge_config::cron::parse` 得来；时刻都用 `TestZone`（P4 ⑤），下面写本地时间时括号里是它的 UTC；2027 年 3 月 28 日之前与 10 月 31 日之后、别的年份都是 UTC+1）：

1. `next_after_five_and_six_fields`：`*/15 * * * *` 在本地 2028-01-05 10:07:30 之后是 10:15:00；恰好在 10:15:00 时是 10:30:00（严格地之后）；`*/20 * * * * *` 在 10:07:30 之后是 10:07:40；`0 9 * * mon-fri` 在 2028-01-07（星期五）10:00 之后是 2028-01-10（星期一）09:00。
2. `next_after_crosses_months_and_years`：`0 0 31 * *` 在本地 2028-04-01 00:00 之后是 2028-05-31 00:00（四月没有 31 日）；`0 12 1 1 *` 在 2028-06-01 之后是 2029-01-01 12:00。
3. `february_29_across_2100`：`0 0 29 2 *` 在本地 2096-03-01 00:00 之后是 2104-02-29 00:00（2100 年不闰，间隔将近八年，在九年之内）。
4. `a_time_that_never_comes_is_none`：`0 0 30 2 *` 与 `0 0 31 4 *` 都是 `None`。
5. `a_day_and_a_weekday_are_either_or`（Vixie cron）：在本地 2028-01-01（星期六）00:00 之后连取四次——`0 0 13 * 5` 是 01-07（星期五）、01-13（星期四）、01-14、01-21；`0 0 13 * *` 是 01-13、02-13；`0 0 * * 5` 是 01-07、01-14。
6. `the_skipped_hour_is_skipped`（夏令时开始）：`30 2 * * *` 在 2027-03-27 12:00 UTC 之后是本地 2027-03-29 02:30（00:30 UTC），28 日的 02:30 不存在、跳过；`*/15 * * * *` 在本地 2027-03-28 01:50（00:50 UTC）之后是本地 03:00（01:00 UTC）。
7. `the_repeated_hour_runs_once`（夏令时结束）：`30 2 * * *` 在 2027-10-30 12:00 UTC 之后是 2027-10-31 00:30 UTC（重复的 02:30 里早的那一个）；在 00:30 UTC 之后是 2027-11-01 01:30 UTC（晚的那个 02:30，即 10-31 01:30 UTC，不跑）；`*/5 * * * *` 在 2027-10-31 00:57 UTC 之后是 02:00 UTC（重复的那一小时里不跑，设计第 5.3 节）。
8. `due_runs_in_order_and_recomputes`：项 `a` = `0 * * * *`、`b` = `30 * * * *`、`c` = `0 0 30 2 *`，`now` = 2028-01-10 10:10:00 UTC → `next_wake` 是 10:30 UTC；`due(10:30:00 UTC)` 是 `run: [b]`、`late: []`，之后 `next_wake` 是 11:00 UTC；`due(11:00:59 UTC)` 是 `run: [a]`；另建两项都是 `0 * * * *` 的 `x`、`y`：`due` 交回 `run: [x, y]`（照 `entries` 的次序）；只有 `c` 的时间表 `next_wake` 是 `None`、`due` 永远是空的。
9. `a_run_more_than_a_minute_late_is_late`：只有 `a` = `0 * * * *`、`now` = 10:10 UTC：`due(11:01:00 UTC)`（晚 60 秒）是 `run: [a]`；另建一个同样的，`due(11:01:01 UTC)` 是 `late: [a]`，之后 `next_wake` 是 12:00 UTC（从 `now` 重算，错过的不补）。

**判据**：

- 上面九条绿；`TestZone` 在 2027 年两次切换附近的四种情形（不存在、两次、切换前、切换后）由用例 6、7 走到。
- 生产代码不读时钟、不起线程、不用 `chrono::Local`（M2b 才用）；`schedule.rs` 不碰 `tokio`。
- 三个包的特性与写计划时一字不差；`Cargo.lock` 只多 `rurge-script` 一项；`cargo` 没有下载任何东西。
- 门禁过，**结果行数比基线多 2**（`rurge-script` 的单元测试与文档测试），通过的数比任务 3 多 9。

**提交**：`feat(script): 新 crate rurge-script，cron 脚本的下一次与时间表（夏令时的两种情形各有定法，错过的不补跑）`。

---

## Task 5：文件名、`$persistentStore` 的存放与脚本的日志文件

**做什么**（设计第 7、8 节；P7）：

1. `crates/rurge-script/src/files.rs`（`pub(crate)`）：由身份得文件名；只属主可读写的目录与原子写（P7 ①、⑥）。
2. `crates/rurge-script/src/store.rs`：`Identity`、`Store`（P7 ②、③）。
3. `crates/rurge-script/src/logs.rs`：`Logs`（P7 ④）。
4. `crates/rurge-script/src/log_capture.rs`（`#[cfg(test)]`）：照 `crates/rurge-platform/src/log_capture.rs` 抄一份（P7 ⑦）。
5. `crates/rurge-script/Cargo.toml` 加 `sha2`、`tracing`，开发依赖 `tempfile`、`tracing-subscriber`（都是 `.workspace = true`，P2 ④）。

**接口**：

```rust
// crates/rurge-script/src/files.rs
/// The name of the file of `identity` (phase 5 M2 design 7.2): what of
/// `readable` is ASCII letters, digits, `-` and `_` (anything else becomes
/// `_`, at most 48 characters, `_` when nothing is left), then `-` and the
/// first 8 bytes of SHA-256 of `identity` as 16 lowercase hex digits.
pub(crate) fn file_name(readable: &str, identity: &str) -> String;
/// The 16 hex digits alone: what rurge's log says of an item.
pub(crate) fn digest(identity: &str) -> String;
/// Makes `dir` and its parents (`0o700` on Unix) if they are not there.
pub(crate) fn create_dir(dir: &Path) -> io::Result<()>;
/// Writes `bytes` to a temporary file beside `path` named
/// `{file}.{pid}.{n}.tmp` (`0o600` on Unix), then renames it over `path`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()>;

// crates/rurge-script/src/store.rs
/// The most a value may be (design 7.2: the manual's 32 MB, in MiB).
pub const VALUE_MAX: usize = 32 * 1024 * 1024;

/// Which item of the store a script reads and writes (design 7.1).
/// `Debug` shows only the digest (`Identity(0fa88726d9e51ede)`): a key may
/// name a token.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity { /* id: String (`key:…` or `path:…`), readable: String */ }
impl Identity {
    /// The item of a key a script gave; `None` for a key that is not a name
    /// without a path separator: empty, with `/`, `\` or NUL, `.` or `..`.
    pub fn key(key: &str) -> Option<Identity>;
    /// The item the scripts of one `script-path` (as written, trimmed) share
    /// when they give no key; its file is named after the path's last segment
    /// (`rurge_config::script::name_of_path`).
    pub fn path(script_path: &str) -> Identity;
}

/// `$persistentStore`'s items, one file each under `dir` (design 7.2).
pub struct Store { /* dir: PathBuf, writing: Mutex<()>, next: AtomicU64 */ }
impl Store {
    /// Makes nothing: the directory is made by the first write.
    pub fn open(dir: PathBuf) -> Store;
    /// The value, or `None`: no file, larger than `VALUE_MAX`, not UTF-8 or
    /// unreadable.
    pub fn read(&self, id: &Identity) -> Option<String>;
    /// `Some` writes the value, `None` removes the item (an item that is not
    /// there is removed too); `false` when the value is larger than
    /// `VALUE_MAX` or the file cannot be written.
    pub fn write(&self, id: &Identity, value: Option<&str>) -> bool;
}

// crates/rurge-script/src/logs.rs
/// The most of a record's text that is kept (design 8: the manual's 512 KB).
pub const RECORD_MAX: usize = 512 * 1024;
/// The size at which a log is turned over (design 8).
pub const LOG_MAX: u64 = 2 * 1024 * 1024;

/// Each script's log under `dir`, one file per script name (design 8).
pub struct Logs { /* dir, locks: Mutex<HashMap<String, Arc<Mutex<()>>>>, warned: Mutex<HashSet<String>> */ }
impl Logs {
    pub fn open(dir: PathBuf) -> Logs;
    /// Appends `[{session}] {text}` and a newline to the log of the script
    /// `name`; a failure is said in rurge's log, never returned.
    pub fn write(&self, name: &str, session: &str, text: &str);
}
```

`lib.rs` 加 `mod files;`、`pub mod logs;`、`pub mod store;` 与 `#[cfg(test)] mod log_capture;`（按字母序，`schedule` 之间照排）。

**用例**（先红：`file_name` 先交回空串、`Identity::key` 先交回 `Some`、`Store::read` 先交回 `None`、`Store::write` 先交回 `false`、`Logs::write` 先什么都不做；文字照「表后的原文」；临时目录里做，`Store::open` 与 `Logs::open` 给的目录是临时目录下还不存在的 `scripts/store` 与 `scripts/logs`）：

- `files.rs` 的测试模块：
  1. `file_names_are_safe_and_distinct`（评审要点 3）：可读的部分 `a/b`、`..`、`CON`、`中文`、300 个 `x`、空串，身份各是 `key:` 加它 → 名字依次以 `a_b-`、`__-`、`CON-`、`__-`、48 个 `x` 加 `-`、`_-` 开头，各接 16 个小写十六进制数字；`file_name("CON", "key:CON")` 是 `CON-e815928e6d233a1d`，`file_name("x", "key:x")` 是 `x-76b945435ce809f9`；六个名字两两不同；在临时目录里各建一个这样名字的文件都建得出来；`digest("key:x")` 是 `76b945435ce809f9`。
- `store.rs` 的测试模块：
  2. `a_key_must_be_a_plain_name`：`""`、`a/b`、`a\b`、`a\0b`、`.`、`..` 是 `None`；`a.b`、`...`、` x `、`中文` 是 `Some`。
  3. `two_keys_that_differ_only_in_case_are_two_files`（评审要点 3）：`Token` 与 `token` 各写一个值 → 目录里两个文件（`Token-ab694a53b21365fd`、`token-253878b450f8c084`），各读回自己的值。
  4. `a_key_and_a_path_never_meet`：`Identity::key("path:a.js")` 与 `Identity::path("a.js")` 各写一个值 → 两个文件、各读回自己的；`Identity::path(" a.js ")` 与 `Identity::path("a.js")` 是同一项；`Identity::path("https://h.test/x/a.js?t=1")` 的文件名以 `a.js` 换出来的 `a_js-` 开头。
  5. `write_read_and_delete`：写之前目录不在；写 `Some("v")` → `true`、目录建了、读回 `Some("v")`、文件里就是 `v` 这一个字节（没有后缀、没有别的内容）；写 `None` → `true`、文件没了、读回 `None`；对不在的项写 `None` → `true`；目录里没有留下 `.tmp` 结尾的文件。
  6. `the_32_mib_limit`：`VALUE_MAX` 个字节的值 → `true`、读回同样长；多一个字节 → `false`、文件仍是上一个值；直接往一项的文件里写 `VALUE_MAX + 1` 个字节、或字节 `FF FE` → 读回 `None`。
  7. `writers_of_one_item_never_mix`（循环二十次）：8 个线程各把自己的 64 KiB 值（一个字节重复）往同一项写 50 次，同时一个线程不停地读 → 每次写都是 `true`；读到的每个 `Some` 都恰好是 8 个值之一；最后读回的是 8 个之一；目录里没有 `.tmp` 结尾的文件。
  8. `a_failed_write_says_only_the_hash`（凭据）：`Store::open` 给的目录是一个**文件**的路径（建不成目录）；`LogCapture` 抓着，写键 `S3CR3T-key`、值 `S3CR3T-value` → `false`；抓到恰好一行 DEBUG，是 L1，`{hash}` 是 `0fa88726d9e51ede`（`key:S3CR3T-key` 的）；抓到的文字里没有 `S3CR3T`；`format!("{:?}", Identity::key("S3CR3T-key").unwrap())` 是 `Identity(0fa88726d9e51ede)`。
  9. `#[cfg(unix)] the_store_is_its_owners_alone`：写过一次之后，项的文件 `0o600`、`scripts` 与 `scripts/store` 两个目录 `0o700`（照 `crates/rurge-engine/src/modules.rs` 的 `the_files_are_private_on_unix` 量法）。本机编译不到。
- `logs.rs` 的测试模块：
  10. `a_record_is_prefixed_and_kept_whole`：`write("job", "s1", "line one\nline two")` 再 `write("job", "s2", "x")` → 文件 `job-867420d117bd3a6d.log` 的内容是 `[s1] line one\nline two\n[s2] x\n`；脚本名 `a/b` 的文件是 `a_b-4e5011a57f2c449f.log`。
  11. `a_long_record_is_cut_on_a_char_boundary`：文字恰好 `RECORD_MAX` 个字节（全是 `a`）→ 原样、没有 ` [truncated]`；`a` 接 262144 个 `é`（524289 个字节，第 524288 个字节落在最后一个 `é` 的中间）→ 记录是 `[s] a` 接 262143 个 `é` 接 ` [truncated]` 与换行，整个文件是合法的 UTF-8。
  12. `the_log_turns_over_at_2_mib`：七次写，会话依次 `s1` ～ `s7`，文字都是 `RECORD_MAX` 个 `a` → `.log` 里只有 `[s7]` 的一条，`.log.1` 里依次是 `[s4]`、`[s5]`、`[s6]` 三条，没有 `.log.2`；每个文件不超过 `LOG_MAX`。
  13. `writers_of_one_log_never_interleave`（循环二十次）：8 个线程各写 100 条（会话是线程号，文字是 1000 个同一个字母）→ 文件恰好 800 行，每一行都是一条完整的记录（前缀与 1000 个同样的字母），每个线程的 100 条都在。
  14. `a_failed_log_write_warns_once`：`Logs::open` 给的目录是一个文件的路径；`LogCapture` 抓着，`write("a", "s", "S3CR3T-text")` 两次、`write("b", "s", "x")` 一次 → 恰好两行 WARN（L5，`a` 与 `b` 各一）、一行 DEBUG（L5，`a` 的第二次）；抓到的文字里没有 `S3CR3T`。
  15. `#[cfg(unix)] the_logs_are_their_owners_alone`：写过一次之后，日志文件 `0o600`、`scripts/logs` 目录 `0o700`。本机编译不到。

**判据**：

- 上面十三条绿（两条 `#[cfg(unix)]` 本机编译不到，照实记）；用例 7、13 单独循环跑二十次全过，次数与结果写进报告。
- `$persistentStore` 的键与值、日志记录的文字不出现在 rurge 的日志里（用例 8、14）。
- 读不加锁；写经 `Store` 的一把锁一个一个地做（P7 ③）。
- 门禁过，结果行数同任务 4，通过的数比任务 4 多 13。

**提交**：`feat(script): $persistentStore 的存放与脚本的日志文件（文件名安全、互不相撞，Unix 上只属主可读写）`。

---

## Task 6：运行器

**做什么**（设计第 9 节；P8）：`crates/rurge-script/src/runner.rs`：队列、工作线程、从进队列算起的时限、开关、只许一个在途、十种结局、计数与 rurge 的日志行、关闭。`crates/rurge-script/Cargo.toml` 加 `tokio.workspace = true`（`RunHandle` 的 `oneshot`，P2 ④）。

**接口**（设计第 9.1 节，`new` 的返回值照 P8 ①）：

```rust
// crates/rurge-script/src/runner.rs
pub trait Executor<J>: Send + Sync + 'static {
    /// Runs `job` once, to its end. Returns soon after `ctl.interrupted()`
    /// turns true: `Timeout` at the deadline, `Cancelled` when the runner is
    /// closing.
    fn run(&self, job: &J, ctl: &RunControl) -> Outcome;
}

pub struct Submission<J> {
    pub name: Arc<str>,
    pub kind: &'static str,
    pub timeout: Duration,
    pub job: J,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome { Done, Timeout, Exception, OutOfMemory, NoDone, Missing, Disabled, Skipped, Cancelled, Failed }
impl Outcome {
    /// `done`, `timeout`, `exception`, `out-of-memory`, `no-done`, `missing`,
    /// `disabled`, `skipped`, `cancelled`, `failed` (design 9.4).
    pub fn name(self) -> &'static str;
    /// Whether rurge's log says it at WARN: `Timeout`, `Exception`,
    /// `OutOfMemory`, `NoDone` and `Failed`.
    pub fn warns(self) -> bool;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// By `Outcome::name()`; an outcome that never happened is not here.
    pub outcomes: BTreeMap<&'static str, u64>,
    pub queued_ms: u64,
    pub ran_ms: u64,
}

pub struct Runner<J> { /* … */ }
impl<J: Send + 'static> Runner<J> {
    pub fn new(workers: NonZeroUsize, executor: Arc<dyn Executor<J>>, enabled: Arc<AtomicBool>) -> std::io::Result<Runner<J>>;
    pub fn submit(&self, s: Submission<J>) -> RunHandle;
    pub fn submit_exclusive(&self, s: Submission<J>) -> RunHandle;
    pub fn counts(&self) -> BTreeMap<Arc<str>, Counts>;
    pub fn close(&self, wait: Duration);
}
impl<J> Drop for Runner<J> { /* close(Duration::ZERO) */ }

/// The outcome of one submission: awaitable, or dropped without stopping
/// the run. A sender that went away reads as `Cancelled`.
pub struct RunHandle(tokio::sync::oneshot::Receiver<Outcome>);
impl Future for RunHandle { type Output = Outcome; /* … */ }

pub struct RunControl { /* deadline, closing: Arc<AtomicBool>, signal: Arc<(Mutex<()>, Condvar)> */ }
impl RunControl {
    pub fn deadline(&self) -> Instant;
    pub fn interrupted(&self) -> bool;
    pub fn wait(&self, until: Instant);
}

/// rurge's log lines of a run (design 9.4), one place for their text.
pub(crate) fn ended_line(name: &str, kind: &str, outcome: Outcome, queued: Duration, ran: Duration) -> String;
pub(crate) fn without_effect_line(name: &str, kind: &str, outcome: Outcome) -> String;
pub(crate) fn failed_line(name: &str) -> String;
```

`lib.rs` 加 `pub mod runner;`。

**用例**（`runner.rs` 的测试模块；都是普通的 `#[test]`，不起运行时，用例 13 除外；先红：`submit` 与 `submit_exclusive` 先立刻以 `Cancelled` 结束、`counts` 先交回空的、`close` 先什么都不做、三个日志行的函数先交回空串、`name` 先都交回 `""`；P8 ⑨ 的替身与等法）：

1. `a_run_ends_with_what_the_executor_says`：替身交回 `Done`、`Exception`、`NoDone` 的三次提交各以它结束；`counts()` 里那个名字的 `outcomes` 是 `{"done": 1, "exception": 1, "no-done": 1}`。
2. `no_more_run_at_once_than_workers`（循环二十次）：2 个工作线程，6 次提交各睡 50 毫秒 → 都是 `Done`；替身量到的最大并发是 2。
3. `a_queued_run_times_out_without_running`（评审要点 5；循环二十次）：1 个工作线程被一次等闸门的提交占着；再交一次 `timeout` 100 毫秒的；用例的线程按系统时钟睡 300 毫秒（等它的时限过去，余量 200 毫秒）再开闸 → 后一次是 `Timeout`，替身只被调过一次（前一次）；它的 `queued_ms` 不小于 100。
4. `a_running_run_is_interrupted_at_its_deadline`：替身循环问 `interrupted()`、变真就交回 `Timeout`；`timeout` 100 毫秒 → 2 秒之内以 `Timeout` 结束，从提交起不少于 100 毫秒。
5. `wait_ends_at_until_or_the_deadline`：替身调 `ctl.wait(now + 50 毫秒)`（时限 2 秒）→ 返回时过了不少于 50 毫秒、少于 1 秒；替身调 `ctl.wait(now + 10 秒)`（时限 100 毫秒）→ 返回时过了不少于 100 毫秒、少于 2 秒。
6. `the_switch_at_three_times`：开关提交时关着 → 立刻 `Disabled`、替身没被调；1 个工作线程被等闸门的提交占着时再交一次，关掉开关、开闸 → 后一次 `Disabled`、替身没跑它；开关开着时一次等闸门的提交已经开始，关掉开关再开闸 → 它以替身交回的 `Done` 结束（已经开始的跑完）。
7. `submit_exclusive_skips_while_one_is_in_flight`：1 个工作线程被别的名字占着；`submit_exclusive` 名字 `c` 一次（排着队）→ 再一次立刻 `Skipped`；开闸之后第一次 `Done`；它结束之后再 `submit_exclusive` 一次 → `Done`；`c` 正在跑（等闸门）时再 `submit_exclusive` 一次 → `Skipped`；`submit`（不是 exclusive）不看在途。
8. `a_panic_is_failed_and_the_worker_lives_on`（评审要点 5）：1 个工作线程：替身 panic 的一次是 `Failed`，之后一次 `Done`；2 个工作线程：一次 panic 之后，两次各睡 100 毫秒的提交量到的最大并发仍是 2。
9. `close_cancels_and_returns_in_time`（评审要点 5；循环二十次）：1 个工作线程跑着一次循环问 `interrupted()` 的提交（时限 60 秒）、另有三次排着队 → `close(500 毫秒)` 在 2 秒之内返回；跑着的那次以替身交回的 `Cancelled` 结束，排队的三次都是 `Cancelled`、替身没跑它们；之后的 `submit` 立刻 `Cancelled`。另一个运行器的那一个工作线程卡在一个不问 `interrupted()` 的闸门上：`close(100 毫秒)` 照样在 1 秒之内返回；用例最后开闸，让那个线程退出。
10. `counts_are_kept_by_name`：名字 `a` 两次 `Done`、名字 `b` 一次 `Disabled` → `counts()` 有两项；`a` 的 `ran_ms` 是两次的和（替身各睡 30 毫秒：不小于 60）、`b` 的 `ran_ms` 是 0、`queued_ms` 是 0。
11. `the_lines_rurge_logs`：十种结局的 `name()` 照 R1；`warns()` 只对 `Timeout`、`Exception`、`OutOfMemory`、`NoDone`、`Failed` 为真；`ended_line("job", "cron", Outcome::Timeout, 3 毫秒, 5 毫秒)` 是 L6 填上 `job`、`cron`、`timeout`、`3`、`5`；`without_effect_line` 是 L7；`failed_line("job")` 是 L8。
12. `a_dropped_handle_does_not_stop_the_run`：提交之后立刻丢掉 `RunHandle` → 替身照样被调（用例有界地等替身的计数），`counts()` 里有这一次的 `done`。
13. `a_handle_can_be_awaited`：用例自己建一个当前线程的 tokio 运行时（`enable_time`），`block_on` 里对一次 `Done` 的提交 `tokio::time::timeout(2 秒, handle)` → `Done`；一个发送端已经丢掉的 `RunHandle`（用例在 crate 里直接拿 `oneshot::channel()` 造）→ `Cancelled`。

**判据**：

- 上面十三条绿；用例 2、3、9 与别的带等待的（4 ～ 8、10、12）单独循环跑二十次全过：`cargo test -j 4 --workspace --lib -- runner::` 跑二十遍，每遍的结果行写进一个日志，报告写次数与结果。
- 工作线程是普通的系统线程，名字 `rurge-script-{i}`、栈 8 MiB；运行器不碰 tokio 的运行时（`oneshot` 只用来交结局）。
- 每次提交恰好一个结局、计数一次、一行 DEBUG（L6）；WARN 的几种另一行（L7；`Failed` 是 L8、不另写 L7）。日志行不带 `argument`、作业的内容与执行者的消息。
- 门禁过，结果行数同任务 4，通过的数比任务 5 多 13。

**提交**：`feat(script): 脚本的运行器（队列、从进队列算起的时限、开关、只许一个在途、十种结局与计数）`。

---

## Task 7：`scripting` 开关与 `GET /v1/scripting`

**做什么**（设计第 10 节；P9）：

1. `crates/rurge-engine/src/engine.rs`：`scripting_on: Arc<AtomicBool>`（缺省开）、`scripting_on()`、`set_scripting(bool)`；`restore_switches` 加 `scripting`（P9 ①）。`crates/rurge/src/cli/run.rs` 不用改：它已把整个 `features` 交给 `restore_switches`。
2. 新文件 `crates/rurge-engine/src/scripting.rs`：`ScriptStatus` 与 `Engine::scripts()`（P9 ②）。
3. `crates/rurge-api/src/routes/features.rs`：`scripting` 的读与切换（P9 ④）；`crates/rurge-api/src/routes/misc.rs`：`GET /v1/scripting` 读引擎（P9 ③）。

**接口**：

```rust
// crates/rurge-engine/src/engine.rs
impl Engine {
    /// Whether scripts may run (phase 5 M2 design 10.1): on unless
    /// `state.json` says otherwise. No script runs in M2a; M2b's runner reads
    /// the same flag.
    pub fn scripting_on(&self) -> bool;
    /// Sets the `scripting` switch, and keeps it in `state.json` when one is
    /// attached (the shape of `set_rewrite`).
    pub async fn set_scripting(&self, on: bool);
    /// The scripts of the generation in use, in the order of `[Script]`
    /// (design 10.2).
    pub fn scripts(&self) -> Vec<ScriptStatus>;
}

// crates/rurge-engine/src/scripting.rs
/// A `[Script]` line that was kept, as `GET /v1/scripting` gives it.
#[derive(Clone, Debug)]
pub struct ScriptStatus {
    pub script: rurge_config::Script,
    /// A local script: the path it is read from; a URL script: its
    /// resource's label (`script {key8} ({origin})`), never the URL.
    pub path: String,
    pub local: bool,
    /// A local script: its text was read at load time; a URL script: its
    /// resource has a usable copy.
    pub available: bool,
    /// The module the line comes from (`null` for the profile's own).
    pub from_module: Option<String>,
}
```

`lib.rs` 加 `mod scripting;` 与 `pub use scripting::ScriptStatus;`。

**用例**（先红：`scripting_on` 先交回 `false`、`scripts` 先交回空的；API 两个分支照旧；文字照「表后的原文」）：

- `crates/rurge-api/tests/api.rs`：
  1. `the_scripting_switch_is_read_switched_and_kept`：照 `the_rewrite_switch_is_read_switched_and_kept` 写：缺省 `{"enabled": true}`；`POST` `false` → `(200, {})`、读回 `false`、`state.json` 的 `version` 是 2、`features.scripting` 是 `false`；再 `POST` `true` → 读回 `true`。
  2. `scripting_lists_the_scripts_in_order`：经 `api_built(rules, groups, None, extra, seed)`；`seed` 在目录里写 `cron.js`（`// a test script\n`）、本地模块 `m.sgmodule`（`#!name=m` 与 `[Script]` 一行 `from-m = type=generic, script-path=cron.js`）与启用它的 `modules.json`（照 M1b 的 API 用例放模块的写法）；`extra` 是 `[Script]` 一节：
     - `nightly = type=cron, cronexp="0 2 * * *", script-path=cron.js, timeout=7, debug=true`
     - `resp = type=http-response, pattern=^http://a\.test/, script-path=gone.js, requires-body=true, max-size=-1`
     - `ev = type=event, script-path=http://127.0.0.1:{closed}/e.js`（`{closed}` 是 `closed_tcp_port()`）
     → `scripts` 依次是 `from-m`、`nightly`、`resp`、`ev`（模块的行在前）；`nightly` 整项等于 `{"name":"nightly","type":"cron","path":<dir/cron.js 的 display>,"local":true,"available":true,"cronexp":"0 2 * * *","timeout":7,"debug":true,"fromModule":null}`；`resp` 有 `pattern` `^http://a\.test/`、`requiresBody` `true`、`maxSize` `-1`、`binaryBodyMode` `false`、`fullHeaderMode` `false`、`available` `false`；`ev` 的 `local` 是 `false`、`available` 是 `false`、`eventName` 是 `null`、`path` 以 `script ` 开头、以 `(http://127.0.0.1:{closed}/…)` 结尾；`from-m` 的 `fromModule` 是 `"m"`、`available` 是 `true`；没有一项有 `argument` 键。
  3. `scripting_never_shows_an_argument_or_a_token`（评审要点 1）：`[Script]` 里 `t = type=generic, script-path=https://user:S3CR3T-pw@127.0.0.1:{closed}/s.js?token=S3CR3T-q, argument="k=S3CR3T-a,x"` 与旧形式的 `generic g argument=S3CR3T-b,script-path=g.js` → 答复的整段文字里没有 `S3CR3T`、也没有 `argument`；`t` 的 `path` 以 `(https://127.0.0.1:{closed}/…)` 结尾。
  4. `features_collections_stop_and_unknown_paths`（现有用例，P11）。
- `crates/rurge-engine/tests/capture.rs`：
  5. `the_scripting_switch_is_kept_in_state_json_and_restored`：照 `the_capture_switch_is_kept_in_state_json_and_restored` 写，开关缺省是开：`set_scripting(false)` → 文件里 `features.scripting` 是 `false`；另一个引擎 `attach_state` 之后 `scripting_on()` 是真（"on unless set"），`restore_switches` 之后是假，文件没有被写。
- `crates/rurge-engine/tests/external_resources.rs`：
  6. `an_engine_lists_its_scripts`：用任务 3 的夹具 `generation_with_scripts`，三项都下载过之后：`engine.scripts()` 的名字依次是 `m`、`s`、`bad`；`m` 的 `from_module` 是 `Some("m")`、另两项 `None`；`local` 都是假；`available`：`m` 与 `s` 真、`bad` 假；每项的 `path` 等于外部资源列表里同一个 URL 那一项的 `path`；`format!("{:?}", engine.scripts())` 里没有 `S3CR3T`。

**判据**：

- 上面五条新用例绿；`features_collections_stop_and_unknown_paths` 照 P11 改过之后绿，别的不改一个字照旧绿。
- 开关切换写一行 INFO（L9，带 `enabled`）；`GET /v1/scripting` 不给 `argument` 的值与有没有，URL 只到标签（源站）。
- 门禁过，结果行数同任务 4，通过的数比任务 6 多 5。

**提交**：`feat(api): scripting 开关生效、GET /v1/scripting 列出认下来的脚本（还没有脚本会运行）`。

---

## Task 8：收尾文档

**做什么**（设计第 19 节；P10）：只改文档，不改代码、不跑门禁（没有用例读这些文件）。

- `docs/api/phase5.md` 加「M2a」一节；`docs/surge-compatibility-matrix.md` 第 8 节脚本各行与附录；`docs/testing.md` 加过滤词；`docs/requirements.md`、`docs/status.md`（新的「阶段 5 / M2a」一节）、`CLAUDE.md`「现在在哪里」、`README.md` 与 `README_en.md` 的路线图。每份写什么见 P10。
- 判据：P10 ⑧ 的检查都过；行尾照各文件原来的（`CLAUDE.md`、`docs/status.md`、`docs/testing.md`、两份 README、`docs/requirements.md`、兼容性清单在工作树里是 CRLF，`docs/api/phase5.md` 是 LF；索引里都是 LF）。

**提交**：`docs: 阶段 5 / M2a 的收尾（API 参考、兼容性清单、测试命令、状态与 README；还没有脚本会运行）`。可以分几个提交，标题各说改了什么。

---

## 计划期决定

设计没写透、或写计划时对着代码改了的地方。改了设计正文意思的，设计第 20 节记一条订正（写"订正设计第 20 节第 N 条"）。

### P1 核对、基线与数

① **核对的条目**（任务 0，对着开工时的 `HEAD`；对不上的逐条记进修正记录，写"核对"）：

- `crates/rurge-config`：`value.rs` 的 `split_definition`、`split_fields`、`Field`、`ParamMap`（`get` 取第一个、`from_fields`）、`parse_bool`；`rewrite.rs` 的 `parse_map_local`、`read_map_local`、`read_map_file`、`MAP_UNKNOWN_KEY` 与 `MAP_UNKNOWN_KEY_UNNAMED`；`spec/reader.rs` 的 `is_plain_name`（`pub(crate)`）；`Secret` 的导出路径；`rule.rs` 的 `Pattern::new`；`reach.rs` 的四个 `…_refusal`；`config.rs` 的 `finish`、`from_profile`、`Config` 的字段与结构体字面量（只有一处）、`[Map Local]` 在哪里读、`W0016` 在哪里给、`url_uses` 与它的用例 `url_uses_follows_the_order_of_design_13`；`deferred.rs` 的 `DEFERRED`；`module/load.rs` 的 `lay`（几遍类型化在哪里结束、诊断在哪里合起来并遮挡）；`diagnostic.rs` 的码排到 `W0049` 与 `I0006`（`W0050` ～ `W0052`、`I0007` 没有用过），`WITH_DEFAULT`、`PER_SITE`、`WITHOUT` 三张表与 `codes::hint`；`text/mod.rs` 的 `Entry::raw`、`Origin::reach`；`redact.rs` 的 `redact_core`、`redact_entry`、`redact_definition`。
- `crates/rurge-net/src/resource/mod.rs`：`ResourceKind`、`ResourceSpec`、`get_checked` 与它的 `Check`、`merge_interval`、`update_interval` 为 0 与负数时的处理。
- `crates/rurge-engine`：`runtime.rs` 的 `build_rewrite`（Map Local 的 URL 数据怎样登记、标签怎样写）；`external_resources.rs` 的 `type_name`、`set_kind` 与列种类的那条用例、`fromModule` 怎样经 `url_uses` 算；`state.rs` 的 `Features::scripting` 与 `read_state`；`rewrite` 开关在引擎里怎样存、怎样读写（`scripting` 照它，任务 7）。
- `crates/rurge-api`：`routes/features.rs` 里 `scripting` 的两个分支、`routes/misc.rs` 的 `GET /v1/scripting`、`tests/api.rs` 里断言这两个占位的用例。
- `crates/rurge/src/cli/run.rs`：启动时怎样把 `state.json` 里的 `rewrite` 交给引擎。
- 根 `Cargo.toml` 的 `[workspace] members` 与 `[workspace.dependencies]`；`crates/rurge-inbound/Cargo.toml`（新 crate 照它写）。
- 测试里全部的 `[Script]`：`git grep -n "\[Script\]" -- crates tests`，每一处写明是不是 P11 的表点了名的。
- 数：`Cargo.lock` 的 `[[package]]` 520 个；`crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 23 项；`crates/rurge/tests/sockets.rs` 的 `LISTED` 26 行；带本机账户名的文件 26 个（`git grep -l <账户名> | wc -l`，报告里只写 `<账户名>`）；全局约束「依赖」里三个包的特性（`cargo tree --offline -e features -f '{p} [{f}]' -i <包> --depth 0`）。

② **基线**：任务 0 动代码之前跑一遍全量门禁。照 M1 收尾时的数，期望 fmt 与 clippy 退出 0，测试 95 个结果行、5606 通过、0 失败、33 忽略（`aaf97ea` 之后只有文档的提交）。不同就照实记，以实际的数为基线、后面各任务的期望照它平移。

③ **不新建 `tests/` 下的文件**：新的用例写进它所在模块的测试模块，或已有的集成测试文件（`crates/rurge-config/tests/secrets.rs`、`crates/rurge-engine/tests/` 里已有的外部资源用例所在的文件、`crates/rurge-api/tests/api.rs`）。新的库 crate 自带两个结果行（单元测试与文档测试），此外结果行数不变。

④ **各任务之后的数**（以 ② 的基线 95 / 5606 平移）：见本节末尾的表（写在 P11 之前）。

### P2 依赖与新 crate（任务 4 ～ 6）

① **根 `Cargo.toml`**：`[workspace.dependencies]` 的末尾（`blake2` 一行之后）照那里的写法加注释与一行：

```toml
# scripts (phase 5 M2): the wall clock of cron (`Local`, M2b) and the
# arithmetic of the next run; only `clock` and `std` (everything they need is
# already in the tree)
chrono = { version = "0.4.45", default-features = false, features = ["clock", "std"] }
```

`clock` 是 M2b 取本机时区（`chrono::Local`）要的；M2a 的生产代码只用 `Utc` 与 `TimeZone` 的泛型。特性一次定下，M2b 不再改这一行。不加 `rurge-script` 的 `path` 一行：M2a 里没有 crate 依赖它，M2b 让 `rurge-engine` 依赖它时再加。

② **`crates/rurge-script`**：`Cargo.toml` 照 `crates/rurge-inbound/Cargo.toml` 的样子（`version`、`edition`、`rust-version`、`license`、`repository` 都 `.workspace = true`，`[lints] workspace = true`），`description = "Scripts for rurge: when they run, where they keep their store and logs, and the runner"`；任务 4 的依赖只有 `rurge-config.workspace = true` 与 `chrono.workspace = true`。`lib.rs` 的文档注释：

```rust
//! Scripts (phase 5 M2): when a cron script is next due, where a script keeps
//! its `$persistentStore` items and its log, and the runner that queues the
//! runs, bounds them by their timeouts and counts how they ended. Nothing here
//! knows JavaScript: the engine is M2b's (it waits for the owner's answer to
//! the phase 5 design's Q1), and the runner takes it as an `Executor`.
```

③ **先量、再编**：任务 4 的第一条 cargo 命令是 `cargo tree --offline -e features -f '{p} [{f}]' -i windows-core --depth 0`（离线地解析、写好 `Cargo.lock`）。它要联网或报错 → 停下报告，不去掉 `--offline` 再试。量全局约束「依赖」里的三个包与 `git diff Cargo.lock` 都对了才编译（任务 4 的「先量、再编」）。

④ **之后各任务加的依赖**（都写 `.workspace = true`，都已在工作区的依赖表里，`Cargo.lock` 不再变）：任务 5 加 `sha2`、`tracing`，开发依赖 `tempfile`、`tracing-subscriber`；任务 6 加 `tokio`（只用 `sync::oneshot`；用例 13 用 `runtime` 与 `time`，工作区的 `tokio` 已开着这些特性）。每个任务之后 `Cargo.lock` 的 `[[package]]` 仍是 521 个、`rurge-script` 一项的 `dependencies` 照实多出这些名字。

### P3 一行的分法、旧形式的名字与脱敏（任务 0）

① **`split_line` 的四步**（设计第 3.1 节）：

1. `value::split_definition(raw)`：`None`（没有 `=`、左半是空的）→ `split_line` 交回 `None`。
2. 左半（已去掉首尾空白）里没有空白（空格与制表符）→ `Modern`，`head` 是左半，`params_at` 是第一个 `=` 之后、跳过空白的位置。
3. 左半里有空白，而 `raw` 的第一个词（到第一个空白为止）按 ASCII 不分大小写是 `SCRIPT_TYPES` 之一 → 试旧形式（`legacy_params_at`）：
   - 跳过第一个词之后的空白，读值：以 `"` 开头的，值是到下一个 `"` 为止（不含两个引号；值里没有转义），下一个 `"` 不在 → 旧形式不成立；不以 `"` 开头的，值是到下一个空白或行尾为止。值是空的（`""`）→ 不成立。
   - 跳过值之后的空白，余下的是参数（`params_at` 指到它的第一个字符；余下是空的时指到行尾）。
   - 余下是空的 → 成立；否则 `split_fields(余下)` 的第一项有 `param`、它的键（去掉首尾空白）不空且不带空白 → 成立；别的 → 不成立。
   - 成立 → `Legacy`，`head` 是第一个词（写的样子），`value` 是值。
4. 别的 → `Modern`，同第 2 步（名字里带空格）。

② **旧形式的值落到参数上**（任务 2 用）：`http-request` / `http-response` → `pattern`，`cron` → `cronexp`，`event` → `event-name`；`rule` / `dns` / `generic` 的值是名字。读参数时把值当作写在最前面的那一项（`ParamMap` 先插入它，再插入余下的各项），于是参数里又写的同一个键照"取第一个"以值为准，不告警；`type` 也一样：旧形式的类型是第一个词，参数里又写的 `type` 不算数、不告警。

③ **`name_of_path`**（订正设计第 20 节第 2 条：设计第 3.3 节写"本机路径取文件名"，`Path::file_name` 在 Linux 与 macOS 上不认 `\`，同一行在三个平台上会得到不同的名字）：`script-path` 去掉首尾空白之后，以 `http://` 或 `https://`（ASCII 不分大小写）开头的，先截掉第一个 `?` 或 `#` 及其后，再取最后一个 `/` 之后的部分；别的取最后一个 `/` 或 `\` 之后的部分。取出来是空的 → `None`。不解百分号编码、不去扩展名（`a%20b.js` 的名字就是 `a%20b.js`）。

④ **脱敏**：照代码读，开工时的 `redact_entry` 在第一个 `=` 处把一行切成"键"与"定义"。旧形式里参数部分以 `argument=` 开头时，第一个 `=` 就是 `argument=` 的那一个：`generic d argument=S3CR3T-d,script-path=d.js` 的"键"是 `generic d argument`、"定义"是 `S3CR3T-d,script-path=d.js`，定义的第一项是一个位置值，`redact_by_name` 在里面找不到名字，于是不遮；`cron "0 9 * * *" argument="S3CR3T-f,x",…` 同理（引号里的值）。参数部分以别的键开头的（用例的第 3 行）由 `redact_definition` 遮；值里带 `=` 的（第 5 行）由 `redact_by_name` 在 `b argument=…` 里找到名字遮。改法：`redact_core` 里、交给 `redact_entry` 之前，`script::legacy_params_at(core)` 有值时，这一行先照旧形式脱敏一遍——`core[..params_at]`（类型与值）原样，`core[params_at..]` 交给 `redact_definition`——再把得到的整行照旧交给 `redact_entry`；别的行照旧。两种读法都走一遍，是因为 `redact.rs` 逐行读、不知道一行在哪一节：别的节里也有照旧形式读得通的行，例如 `[Proxy]` 里名字有三个词、头一个词是类型名的 `event proxy hk = http, 127.0.0.1, 80, user, S3CR3T-p`（旧形式的值是 `proxy`，余下 `hk = http, …` 的第一项有键）；只照旧形式脱敏，它位置上的口令就不再经 `redact_entry`。两种都走只会多遮（同 `redact_both_ways`）。`redact.rs` 不另写一份旧形式的读法（`CLAUDE.md`「一行怎样拆成各项」）。

### P4 cron（任务 1、4）

① **读法**（设计第 5.1 节）：

- 去掉首尾空白之后按一个或多个空格、制表符切段；五段是分、时、日、月、周，六段在前面多一个秒。五段的 `seconds` 只有第 0 位。
- 每段按 `,` 切成项；每项是 `*`、一个值、`a-b`，后面可以跟 `/n`。值是十进制的数，或（只在月与周两段里）英文缩写：月 `jan` ～ `dec`、周 `sun` ～ `sat`，ASCII 不分大小写。
- `*` 是这一段的全部；`*/n` 从这一段的最小值起每 `n` 个取一个；`a-b/n` 从 `a` 起到 `b` 每 `n` 个取一个；`a/n` 当作 `a-最大值/n`；`n` 是十进制的正整数。
- 范围：秒与分 0 ～ 59、时 0 ～ 23、日 1 ～ 31、月 1 ～ 12、周 0 ～ 7，周的 7 记为第 0 位（星期日）。
- 读不出（C2）：空的项、超出范围、`a > b`、`n` 是 0 或不是数、缩写用错了段、别的写法（`?`、`L`、`W`、`#`、`@daily` 这样的宏是段数不对，C1）。C2 的 `{item}` 是那一项写的样子（去掉首尾空白），`{field}` 是这一段的英文名。几项都读不出时报最前面的一项。
- `any_day` / `any_weekday`：那一段的第一个字符是 `*`。
- 一个永远不会到的表达式读得出。

② **说明的文字**：C1、C2（「表后的原文」）。只有这两句，`{reason}` 不再有别的写法。

③ **`fires_per_hour`**：`seconds.count_ones() * minutes.count_ones()`。**`day_matches(day, weekday)`**：`any_day` 与 `any_weekday` 都是假时，`day` 在 `days` 里或 `weekday` 在 `weekdays` 里就满足；否则两者都要在。月份另看（`months`），不在这个方法里。

④ **`next_after`**（任务 4；设计第 5.3 节）：

```rust
// crates/rurge-script/src/schedule.rs
pub fn next_after<Tz: TimeZone>(spec: &CronSpec, after: DateTime<Utc>, zone: &Tz) -> Option<DateTime<Utc>>;
```

- 起点：`after` 换成 `zone` 的本地时间，六段的取下一秒，五段的取下一分钟的第 0 秒（截掉零头再加）。
- 逐段跳：月不满足就跳到下一个满足的月的 1 日 0 时 0 分 0 秒（跨年照样）；日不满足（`day_matches` 加上这个月有没有这一天）就跳到下一天的 0 时；时、分、秒同理，到这一段的最大值之后进位到上一段。每一步都往后走，不逐秒试。
- 得到一个满足的本地时间 `t` 之后交给 `zone.from_local_datetime(&t)`：`LocalResult::None` → 跳过（从 `t` 之后接着找）；`Single(u)` 且 `u > after` → 它；`Ambiguous(早, 晚)` → 只看早的那个，`早 > after` → 它，否则跳过。`Single(u)` 而 `u <= after`（时钟往回拨之后的那一段）同样跳过。
- 找到的本地时间超出 `after` 的本地时间九年还没有 → `None`。
- 不读时钟、不起线程。

⑤ **测试用的时区**：`schedule.rs` 的测试模块里写一个 `TestZone`，实现 `chrono::TimeZone`（`type Offset = FixedOffset`）：一年里两次切换的固定规则——平时 UTC+1，2027-03-28 本地 02:00 拨到 03:00（UTC+2），2027-10-31 本地 03:00 拨回 02:00（UTC+1）。`offset_from_local_datetime` 在拨快的那一小时里交回 `LocalResult::None`，在拨回的那一小时里交回 `Ambiguous(UTC+2 的那个, UTC+1 的那个)`。用例不依赖跑用例的机器的时区；生产代码用 `chrono::Local`，用例不碰它。

⑥ **`Schedule`**（设计第 5.4 节）：

```rust
pub struct Schedule<Tz: TimeZone> { /* entries: Vec<(Arc<str>, CronSpec, Option<DateTime<Utc>>)>, zone: Tz */ }
impl<Tz: TimeZone> Schedule<Tz> {
    pub fn new(entries: Vec<(Arc<str>, CronSpec)>, now: DateTime<Utc>, zone: Tz) -> Self;
    pub fn next_wake(&self) -> Option<DateTime<Utc>>;
    pub fn due(&mut self, now: DateTime<Utc>) -> Due;
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Due { pub run: Vec<Arc<str>>, pub late: Vec<Arc<str>> }
/// How late a due script may be found and still run (design 5.4).
pub const LATE_LIMIT: Duration = Duration::from_secs(60);
```

`due(now)`：下一次不晚于 `now` 的项按 `entries` 的次序取出；`now - 下一次 <= LATE_LIMIT` 的进 `run`，更晚的进 `late`；这些项的下一次一律从 `now` 重算（`next_after(spec, now, zone)`）。下一次是 `None` 的项永不出现。

### P5 参数、名字、不合的行与诊断（任务 2）

① **一行怎样读**（次序；遇到 `W0050` 就停，这一行没有别的诊断）：

1. `split_line` 交回 `None` → `W0050` S1。
2. 参数：`split_fields(&raw[params_at..])` 的各项；旧形式先插入值（P3 ②），再照 `ParamMap::from_fields` 的样子插入各项。
3. 名字：现代形式是 `head`；旧形式 `rule` / `dns` / `generic` 是值（去掉首尾空白），别的类型是 `name_of_path(script-path)`。空的或 `None` → `W0050` S1。
4. 类型：旧形式是第一个词；现代形式是 `type`（去掉首尾空白，ASCII 不分大小写），没写是 `generic`；不是七种之一 → `W0050` S3（`{value}` 是写的样子，去掉首尾空白）。
5. `script-path`：没写、或去掉首尾空白之后是空的 → `W0050` S2。
6. 必填：`http-request` / `http-response` 没写 `pattern`、`cron` 没写 `cronexp`（旧形式的值算写了）→ `W0050` S4，`{param}` 是那个参数名、`{type}` 是 `ScriptKind::name()` 的写法。
7. 各项（照写的次序，旧形式的值不算一项）：键是 15 个之一而适用于这个类型 → 留待第 8 步读；是 15 个之一而不适用 → `W0028` S9（`script-update-interval` 写在本机路径的脚本上是 S10）、不读它的值；不认识的键 → `W0001`，键是普通的名字（`is_plain_name`，照写的样子判，不先改成小写）时 S7、否则 S8；没有 `=` 的项 → `W0001` S8。同一个适用的键再出现不告警（第 8 步只读第一个）。
8. 读适用的参数（每个键只读第一次出现的值，照 ⑤ 的表的次序）：读不出的每个参数一条 `W0012` S5；有一条就不认这一行。
9. 留下的行与已经留下的行比名字（区分大小写）：重名 → `W0051` S6、不认这一行。
10. 留下的 `cron` 一小时多于 10 次 → `I0007` S11（`Diagnostic::info`），这一行照常。

`W0050`、`W0051`、`W0012`、`W0001`、`W0028` 与 `I0007` 都 `.at(entry.span.clone())`。

② **哪些参数适用于哪些类型**：`type`、`script-path`、`timeout`、`argument`、`engine`、`debug` 适用于全部；`script-update-interval` 适用于全部、但只对 URL 的脚本（本机路径是 S10）；`pattern`、`requires-body`、`max-size`、`binary-body-mode`、`full-header-mode` 只适用于 `http-request` 与 `http-response`；`cronexp`、`wake-system` 只适用于 `cron`；`event-name` 只适用于 `event`。

③ **`script-path`**：去掉首尾空白；以 `http://` 或 `https://`（ASCII 不分大小写）开头的是 URL，`url::Url::parse` 读不出 → S5，`{reason}` 是 V1；读得出 → `Remote { url, update_interval }`。别的是本机路径：`Local { written, path }`，`path` 是绝对路径时就是它，否则 `base_dir.join(written)`。`Reach` 在任务 3。

④ **不存进类型、只校验的**：`engine`（三种都接受，不区分）与 `wake-system`（接受，没有效果，不告警）。

⑤ **读法与读不出时的说明**（`{reason}`；值去掉首尾空白之后读，`argument` 与 `pattern` 除外，照 `split_fields` 给的样子）：

| 参数 | 读法 | `{reason}` |
| ---- | ---- | ---------- |
| `script-path` | ③ | V1 |
| `script-update-interval` | `i64`；0 与负数照收（资源管理器已有的处理） | V2 |
| `timeout` | `u32`，大于 0；`Duration::from_secs` | V3 |
| `argument` | 照收，`Secret::new` | — |
| `engine` | `auto`、`jsc`、`webview`，ASCII 不分大小写 | V4 |
| `debug` | `parse_bool` | V5 |
| `pattern` | `Pattern::new` | `Pattern::new` 的 `Err` |
| `requires-body` | `parse_bool` | V5 |
| `max-size` | `i64`：`-1` → `Unlimited`，非负 → `Bytes`，别的读不出 | V6 |
| `binary-body-mode` | `parse_bool` | V5 |
| `full-header-mode` | `parse_bool` | V5 |
| `cronexp` | `cron::parse` | `cron::parse` 的 `Err`（C1、C2） |
| `event-name` | 四个之一，ASCII 不分大小写 | V7 |
| `wake-system` | `parse_bool` | V5 |

⑥ **`Debug`**：`Script` 派生；`argument` 是 `Secret`；`ScriptSource` 手写，`Remote` 显示 `origin` 与间隔（`Remote { origin: "https://h.test/…", update_interval: 86400 }`），`Local` 显示两个字段。

⑦ **诊断码**（`crates/rurge-config/src/diagnostic.rs`，接在 `W_MODULE_DUPLICATE_SECTION` 之后与 `I_MODULE_REQUIREMENT_UNMET` 之后，各带一段文档注释说何时给）：

| 码 | 常数 | 表 | `codes::hint` |
| -- | ---- | -- | ------------- |
| `W0050` | `W_SCRIPT_LINE_REJECTED` | `PER_SITE` | 不设；四处各 `.with_hint(H1 ～ H4)` |
| `W0051` | `W_SCRIPT_DUPLICATE_NAME` | `WITH_DEFAULT` | H5 |
| `W0052` | `W_SCRIPT_UNAVAILABLE`（任务 3） | `PER_SITE` | 不设；五种各 `.with_hint(H7 ～ H11)`（P6 ②） |
| `I0007` | `I_SCRIPT_CRON_FREQUENT` | `WITH_DEFAULT` | H6 |

`codes::hint` 上方说明 `PER_SITE` 的那一段加上 `W0050` 与 `W0052`。

⑧ **`W0016` 与快照**：`DEFERRED` 去掉 `"Script"`。语料库 `corpus__corpus__kitchen-sink.snap` 的 `deferred` 少 `- Script` 一行、`W0016` 一行少 `[Script], `；`kitchen-sink.conf` 的四行 `[Script]` 都读得出、本任务不给新的诊断。模块例子 `modules__modules__script-and-rules.snap` 少 `W0016` 一行，`effective` 照旧。任务 3 另加 `W0052`（P6 ②）。

### P6 脚本的来源（任务 3）

① **本机的脚本在一次载入里读一遍，在类型化之后**（订正设计第 20 节第 3 条：设计第 4 节把文字放在 `ScriptSource::Local` 里、第 6.1 节在类型化时读。M1a 之后一次载入要类型化好几遍——每叠一个模块一遍，`module::load::lay`——在类型化时读，同一个文件会被读好几遍、`W0052` 会说好几次）：

- `ScriptSource::Local { written: String, path: PathBuf }`：`written` 是这一行写的 `script-path`（去掉首尾空白，`W0052` 的消息用它），`path` 是解析之后的路径（P5 ③）。`ScriptSource` 不带文字。
- `from_profile` 不读文件。整份类型化完之后，`read_texts(&config.scripts, &mut diags)` 按 `scripts` 的次序、每个不同的 `path` 读一次，结果放进 `Config::script_texts`（键是 `path`）；读不成的，**每一行**一条 `W0052`（两行写同一个读不成的文件，各一条，消息带各自的名字）。
- 调它的只有两处：`config.rs` 的 `finish` 里不叠模块的那一支，与 `module::load::lay` 里逐个叠加完、遮挡之前（于是 `W0052` 里代换进去的参数值照别的诊断一样遮回 `{{{名字}}}`，任务 3 的用例 7）。
- `Config::script_texts` 的派生同 `Config` 的其余字段；`ScriptText` 与 `Missing` 因此要 `Clone, PartialEq, Eq`（`ScriptText` 的 `Debug` 手写）。

② **字节怎样读成文字**（`script_text` 是唯一的读法：本机的文件在 `read_texts` 里、下载的副本在资源管理器的检查里都经它）：

1. 本机的文件先取 `std::fs::metadata`：`NotFound` → `Missing::NotFound`；别的错 → `Unreadable(错误的 Display)`；不是文件 → `NotAFile`（③）；长度大于 `SCRIPT_MAX` → `TooLarge`，不读。
2. `std::fs::read` 读出字节（读错同上；读出来比 `SCRIPT_MAX` 长——文件在两步之间变大了——也是 `TooLarge`）。
3. `script_text(bytes)`：长度大于 `SCRIPT_MAX` → `TooLarge`（上限按存着的字节数算，BOM 也算）；以 `EF BB BF` 开头的去掉这三个字节（只去一个）；`std::str::from_utf8` 不成 → `NotUtf8`；成了 → `ScriptText`。
4. `check_text(bytes)` 是 `script_text(bytes)` 丢掉文字、`Err` 换成 `Missing::why()`。

`Unreadable` 里只有 `std::io::Error` 的 `Display`（系统的说明与错误号），不带路径、不带文件的内容。`W0052` 的消息是 S12：`{name}` 是脚本名，`{path}` 是 `written`，`{why}` 是 `Missing::why()`（W1 ～ W5）；提示是 `Missing::hint()`（H7 ～ H11）；`.at(script.span.clone())`。

③ **`Missing::NotAFile`**（订正设计第 20 节第 4 条：设计第 4、6.1、12 节的 `Missing` 只有四种）：`script-path` 指到一个目录时，`std::fs::read` 在 Windows 上答"拒绝访问"、在 Linux 与 macOS 上答"是一个目录"，落进 `Unreadable` 就成了三个平台上不同的说明；先看 `metadata` 是不是文件，统一成 `NotAFile`（`why` 是 W2，提示 H8）。

④ **本机路径只在用户自己的文字里认**：`reach.rs` 加 `script_refusal()`，与已有的四个 `…_refusal` 并列、写法相同：`Anywhere` → `None`；`ManagedCopy` → `Refusal` 的消息 S13、提示 H12；`Nowhere` → S14、H13。`script::parse` 在一行读完参数、类型与必填都过了之后（P5 ① 第 8 步之后、第 9 步之前），`Local` 的脚本在 `entry.origin.reach().script_refusal()` 有值时给 `W0033`（消息是 `` [Script] `{name}`: `` 接 `Refusal` 的消息，提示是它的提示，`.at(entry.span.clone())`），不认这一行——它不占名字（第 9 步的重名只比留下的行）。下载到的文本里相对的路径同样拒绝，不照下载的地址解析成 URL（设计第 6.1 节）。URL 的脚本不问 `Reach`。

⑤ **URL 的脚本是资源管理器的 `script`**：

- `ResourceKind::Script` 放在 `MapLocal` 与 `System` 之间；`external_resources.rs` 的 `type_name` 给它 `"script"`，`set_kind` 对它交回 `None`。
- 登记在 `crates/rurge-engine/src/runtime.rs` 里、与 `build_rewrite` 登记 Map Local 的 URL 数据同一处之后（栈建好之后，启动不等这些下载）：`register_scripts(config, resources)` 对每个 `ScriptSource::Remote { url, update_interval }` 用 `ResourceSpec { source: ResourceSource::Url(url.clone()), update_interval: Some(update_interval), kind: ResourceKind::Script }` 调 `get_checked`，`Check` 是 `rurge_config::script::check_text`；标签照 Map Local 的写法：`script {key 的前 8 位} ({origin})`，`key` 是 `resource_key(&source)`、`origin` 是 `rurge_config::remote::origin(&url)`。
- 几行用同一个 URL：同一个资源（资源管理器按 key 合一，间隔照 `merge_interval`）；`remote_scripts` 里每个名字各有一项，标签相同、句柄是同一个资源的。
- 检查不过的下载照资源管理器已有的做法记为失败、留着上一份好的副本，错误文字就是 `check_text` 的 `Err`（外部资源列表的 `error`）。
- 本机的脚本不登记成资源（它在每次载入时读一遍，①）。

### P7 存放与日志文件（任务 5）

① **文件名**（`files.rs`）：身份有三种——`key:` 加键（`Identity::key`）、`path:` 加 `script-path`（`Identity::path`）、`name:` 加脚本名（`Logs` 用）。`file_name(readable, identity)`：`readable` 的每个字符，是 ASCII 的字母、数字、`-`、`_` 的照留，别的（含多字节的字符，一个字符换一个）换成 `_`；取前 48 个字符；是空的写 `_`；接 `-` 与 `digest(identity)`。`digest`：`identity` 的 UTF-8 字节的 SHA-256，前 8 个字节写成 16 个小写十六进制数字（`sha2::Sha256`，`format!("{:02x}")` 逐字节）。`readable`：键就是键；`script-path` 是 `rurge_config::script::name_of_path(script-path)`（`None` 时是空串，于是写 `_`）；脚本名就是脚本名。存储的文件没有后缀；日志是 `{file_name}.log` 与 `{file_name}.log.1`。

② **`Identity`**：`key(k)`：`k` 是空的、含 `/`、`\` 或 `\0`、恰好是 `.` 或 `..` → `None`；别的照收，不去首尾空白、区分大小写（` x ` 与 `x` 是两项）。`path(p)`：`p` 去掉首尾空白之后作身份（`path:` 加它）与可读的部分的来源。`Identity` 派生 `Clone, PartialEq, Eq`，`Debug` 手写、只显示 `digest`（`Identity(0fa88726d9e51ede)`）：键常是令牌的名字，同 `ScriptText` 的做法。

③ **`Store`**：

- 读：`metadata` 不在 → `None`（不写日志）；长度大于 `VALUE_MAX` → `None`、DEBUG L2；读错 → `None`、DEBUG L4；不是 UTF-8 → `None`、DEBUG L3。读不加锁。
- 写 `Some(v)`：`v.len() > VALUE_MAX` → `false`（不写日志，也不动已有的文件）；否则 `files::create_dir(dir)`、`files::write_atomic(dir.join(file_name), v.as_bytes())`；出错 → `false`、DEBUG L1，并试着删掉留下的临时文件（删不掉不另说）。
- 写 `None`：`remove_file`；成功或 `NotFound` → `true`；别的错 → `false`、DEBUG L1。
- 写一律经 `writing: Mutex<()>` 一个一个地做（整个 `Store` 一把锁）：值是整份替换、后写的赢，串起来不丢什么，也免得几个改名同时替换同一个文件时各平台的差别。临时文件名 `{file_name}.{进程号}.{n}.tmp`，`n` 是 `next: AtomicU64` 递增的数。
- L1 ～ L4 的 `{hash}` 是 `digest(身份)`，`{error}` 是 `std::io::Error` 的 `Display`；键、值与文件名都不写进日志。

④ **`Logs`**：

- 一条记录是 `[{session}] {text}` 加 `\n`；`text` 的字节数大于 `RECORD_MAX` 时，截到不大于 `RECORD_MAX` 的最后一个字符边界（`str::is_char_boundary`）、接 ` [truncated]`。上限量在 `text` 上（不含前缀与换行；订正设计第 20 节第 7 条）。
- 写之前：`.log` 现在的大小大于 0、且加上这条记录的字节数会大于 `LOG_MAX` → 先把 `.log` 改名成 `.log.1`（替换已有的），再写进新的 `.log`。于是每个文件不大于 `LOG_MAX`（一条记录本身不大于它时），一个脚本至多两个文件（订正设计第 20 节第 7 条：设计第 8 节写"写到 2 MiB 时改名"）。
- 每个文件一把锁：`locks: Mutex<HashMap<String, Arc<Mutex<()>>>>`，按 `file_name` 取（没有就插入），拿着它做"看大小、改名、追加"三步；文件用 `OpenOptions::new().create(true).append(true)` 打开，一条记录一次 `write_all`。
- 失败（建目录、改名、打开、写）：这个脚本名在这个 `Logs` 里第一次失败 WARN L5，之后 DEBUG L5（`warned: Mutex<HashSet<String>>`）；记录的文字不进 rurge 的日志。`write` 不返回错误。

⑤ **目录由调用方给**：`Store::open(dir)` 与 `Logs::open(dir)` 不建目录、不碰磁盘，第一次写时建（含上级目录）。M2a 里没有调用方；M2b 的引擎给 `{数据目录}/scripts/store` 与 `{数据目录}/scripts/logs`（设计第 7.2、8 节）。

⑥ **Unix 的权限**（只在 CI 上编译，本机编译不到，照实记）：照 `crates/rurge-engine/src/modules.rs` 的写法另写一份（`rurge-script` 不依赖 `rurge-engine`，不跨 crate 共用）——目录 `std::fs::DirBuilder::new().recursive(true)` 加 `DirBuilderExt::mode(0o700)`；临时文件与日志文件打开时 `OpenOptionsExt::mode(0o600)`；临时文件已经在时先 `set_permissions(0o600)`（改名会带过去它原来的权限）。`#[cfg(unix)]` 之外的平台什么都不做（权限照数据目录继承）。两条 `#[cfg(unix)]` 的用例照 `modules.rs` 的 `the_files_are_private_on_unix` 量法。

⑦ **抓日志**：`crates/rurge-script/src/log_capture.rs` 照 `crates/rurge-platform/src/log_capture.rs` 抄一份（`#[cfg(test)]`、`pub(crate)`，文档注释改说这个 crate），开发依赖 `tracing-subscriber`。它抓的是装它的那个线程上的日志：抓日志的用例是普通的 `#[test]`，`Store::write` 与 `Logs::write` 在用例的线程上调；运行器的日志行在工作线程上写，不抓，改测给出文字的三个函数（任务 6 的用例 11，P8 ⑦）。

### P8 运行器（任务 6）

① **`Runner::new` 交回 `std::io::Result<Runner<J>>`**（订正设计第 20 节第 5 条：设计第 9.1 节交回 `Runner<J>`）：工作线程用 `std::thread::Builder::new().name(format!("rurge-script-{i}")).stack_size(8 * 1024 * 1024).spawn(…)` 起，系统不给线程时它会失败；失败时先把已经起了的关掉（同 `close(Duration::ZERO)`），再交回这个错误。M2b 的引擎在启动时照实报出它。

② **队列**：一把 `Mutex` 管着运行器的状态——先进先出的 `VecDeque`（每项：`Submission`、进队列的时刻、`deadline = 进队列的时刻 + timeout`、交结局的 `oneshot::Sender`）、`closing: bool`、每个名字在途的数（`HashMap<Arc<str>, usize>`）、每个名字的 `Counts`——加一个 `Condvar` 叫醒工作线程。`submit` 只锁一下、不等：

1. `closing` → 立刻 `Cancelled`；
2. 开关关着 → 立刻 `Disabled`；
3. （`submit_exclusive`）这个名字在途的数大于 0 → 立刻 `Skipped`；
4. 否则进队列、这个名字在途的数加一、叫醒一个工作线程。

立刻结束的也照 ⑥ 计数、照 ⑦ 写日志，`queued_ms` 与 `ran_ms` 都是 0。

③ **工作线程**：取队列最前的一项（队列空、没在关闭就等 `Condvar`；在关闭就退出），放开锁之后：开关关着 → `Disabled`；`Instant::now() >= deadline` → `Timeout`；都不是 → 照 ④ 建 `RunControl`，`std::panic::catch_unwind(AssertUnwindSafe(|| executor.run(&job, &ctl)))`，panic 了是 `Failed`，否则是执行者交回的结局。之后照 ⑥、⑦ 记下，`Sender::send`（`RunHandle` 已经丢了就不管），这个名字在途的数减一（到 0 就从表里拿掉）。

④ **`RunControl`**：带着这一次的 `deadline`、运行器共用的 `closing: Arc<AtomicBool>` 与 `signal: Arc<(Mutex<()>, Condvar)>`。`interrupted()` 是 `closing.load(Ordering::Relaxed) || Instant::now() >= deadline`。`wait(until)` 在 `signal` 上 `wait_timeout`，循环到 `until`、`deadline` 中早的那个已过，或 `closing` 为真（防虚假唤醒）。`close` 置 `closing` 之后 `notify_all` 这个 `Condvar`，等着的执行者立刻醒。

⑤ **开关**：运行器拿引擎的 `Arc<AtomicBool>`（`Ordering::Relaxed`，同引擎的开关）；提交时看一次（②），工作线程取到时再看一次（③）；已经交给执行者的跑完。在途的数对 `submit` 与 `submit_exclusive` 一样地加减，只有 `submit_exclusive` 看它：一个名字有一次在排队或在跑，`submit_exclusive` 同名的就 `Skipped`，不管那一次是怎样提交的。

⑥ **结局与计数**：`Outcome::name()` 照 R1；`warns()` 只对 `Timeout`、`Exception`、`OutOfMemory`、`NoDone`、`Failed` 为真。每次结局：这个名字的 `Counts.outcomes[name()]` 加一、`queued_ms` 加上排队的毫秒、`ran_ms` 加上执行者跑的毫秒（`Duration::as_millis()`，转 `u64` 时饱和）。没有到工作线程的（②）两个都加 0；排队时到了时限的 `queued_ms` 是它排了多久、`ran_ms` 是 0。`counts()` 交回一份拷贝；计数跟着 `Runner` 活着（重启清零，M2b 让它跨重载）。

⑦ **rurge 的日志行**（订正设计第 20 节第 6 条：设计第 9.1 节说 `Failed` 写 L8、第 9.4 节说 WARN 的几种另写 L7，两句合起来 `Failed` 会有两行 WARN；只写 L8）：每次结局 `tracing::debug!` 一行 `ended_line(...)`（L6）；`warns()` 而不是 `Failed` 的另 `tracing::warn!` 一行 `without_effect_line(...)`（L7）；`Failed` 另 `tracing::warn!` 一行 `failed_line(name)`（L8）。三个函数给出整句文字，日志宏只带这一句（`tracing::debug!("{line}")`），不另带字段；`queued`、`ran` 是整毫秒。日志行里只有名字、类型、结局与两个毫秒数：`argument`、作业的内容、执行者的消息与 panic 的内容都不写。

⑧ **关闭**：`close(wait)`：锁着置 `closing`、把队列里的各项一一以 `Cancelled` 结束（计数、日志、交结局）、`notify_all` 两个 `Condvar`；之后在一个"已退出的工作线程数"（`Mutex<usize>` 加 `Condvar`，每个线程退出前加一）上至多等 `wait`，等到全部退出或时间到就返回，等不到的线程不再管（`JoinHandle` 丢掉，不 `join`）。再调一次立刻返回。`Drop` 调 `close(Duration::ZERO)`。关闭之后才结束的那一次照常记下它的结局（执行者照 `interrupted()` 交回 `Cancelled`，也可能是别的）。

⑨ **用例的替身与等法**：用例都是普通的 `#[test]`，不起运行时（用例 13 自己建一个当前线程的运行时）。

- 作业 `J` 是 `Arc<dyn Fn(&RunControl) -> Outcome + Send + Sync>`，替身执行者调它；替身数被调的次数（`AtomicUsize`），进出时加减"正在跑的数"并记下最大值。
- 闸门是 `(Mutex<bool>, Condvar)`：作业在上面等到开闸，至多等 10 秒（到了交回 `Exception`，用例随之失败——不 panic，panic 会被算成 `Failed`）。
- 等结局：`fn outcome_within(handle: RunHandle, limit: Duration) -> Outcome`，每 5 毫秒 `handle.0.try_recv()` 一次（用例在 crate 里，能碰到 `.0`），`Empty` 就按系统时钟睡、到 `limit` 还没有就 panic；`Closed` 是 `Cancelled`。等计数、等替身被调同样用有上限的循环。
- "断言什么都没发生"的等待只有用例 3 一处（按系统时钟睡 300 毫秒，注释写它等的是时限过去、余量 200 毫秒）。

### P9 开关与 `GET /v1/scripting`（任务 7）

① **引擎的开关**：`Engine` 多一个 `scripting_on: Arc<AtomicBool>`，建引擎时是 `true`（与 `rewrite_on` 的缺省同一处）；`scripting_on()` 读它；`set_scripting(on)` 写它，`state` 接着时 `store.update(|s| s.features.scripting = Some(on)).await`（照 `set_rewrite`）；`restore_switches` 加 `scripting` 一项。用 `Arc` 是因为 M2b 的运行器拿同一个（设计第 9.3、10.1 节）；M2a 不加交出它的方法（M2b 建运行器时加）。`state.json` 仍是第 2 版（`Features::scripting` 已经在）。`crates/rurge/src/cli/run.rs` 不改：它已把整张 `features` 交给 `restore_switches`（约第 1916 行）。

② **`Engine::scripts()`**（`crates/rurge-engine/src/scripting.rs`）：按 `runtime().config.scripts` 的次序，每行一个 `ScriptStatus`：

- `Local { path, .. }`：`path` 是 `path.display().to_string()`，`local` 真，`available` 是 `config.script_texts.get(path)` 为 `Some(Ok(_))`。
- `Remote { .. }`：`remote_scripts[&script.name]` 的标签；`local` 假；`available` 是句柄的 `current()` 为 `ResourceState::Available { .. }`，或 `Failed { cached: Some(_), .. }`。
- `from_module`：这一行所在的模块——启用并叠上的模块里，`path` 等于 `script.span.file` 的那一个的名字；没有是 `None`。按行算，不按 URL 算（同一个 URL 在 Profile 与模块里各写一行，各是各的）。`external_resources.rs` 的 `from_modules` 开头建 `laid` 的那几行提成 `pub(crate) fn laid_modules(config: &Config) -> HashMap<&Path, &str>`，两处共用。

③ **`GET /v1/scripting`**（`crates/rurge-api/src/routes/misc.rs`）：`scripting(State(app))` 答 `{"scripts": [...]}`，每项由 `fn script_json(status: &ScriptStatus) -> Value` 给：

- 都有的键：`name`；`type`（`ScriptKind::name()`）；`path`；`local`；`available`；`timeout`（`Duration::as_secs()`）；`debug`；`fromModule`（字符串或 `null`）。
- `http-request` 与 `http-response` 另有 `pattern`（`Pattern::source`）、`requiresBody`、`maxSize`（`Bytes(n)` 是 `n`，`Unlimited` 是 `-1`）、`binaryBodyMode`、`fullHeaderMode`；`cron` 另有 `cronexp`（`CronSpec::source`）；`event` 另有 `eventName`（`EventName::name()` 或 `null`）。
- 没有 `argument` 键、没有表示有没有 `argument` 的键、没有脚本的文字；URL 只经标签出现。M2b 加 `runs`。
- 模块的文档注释改说 `GET /v1/scripting` 读引擎（不再是空的集合）。

④ **`/v1/features/scripting`**（`crates/rurge-api/src/routes/features.rs`）：`get_feature` 加 `"scripting" => json!({ "enabled": app.engine.scripting_on() })`；`set_feature` 加 `"scripting"`：`app.engine.set_scripting(body.enabled).await;` 与 `tracing::info!(enabled = body.enabled, "scripting switched via http-api");`（L9），之后同别的开关答 `{}`（订正设计第 20 节第 8 条：设计第 10.1 节写 `POST` "答新的状态"，开工时已经生效的五个开关的 `POST` 都答 `{}`）。至此 `FEATURES` 里的六个名字都生效了；两个 `_` 分支留着不动（M2a 之后走不到；以后 `FEATURES` 里先列进来、还没生效的名字照旧经它们答"关"与 501），文件开头的文档注释改成说六个都生效、`scripting` 从阶段 5 / M2a 起。

### P10 收尾文档（任务 8）

各文件的新文由协调者在任务 8 的派工单里给出（照 M1b 任务 5 的做法：先在模拟出的文档上跑过 ⑧ 的检查），执行者照抄，不自己措辞。下面是每份写什么：

① `docs/api/phase5.md`：新的「M2a」一节——`[Script]` 的两种写法与名字、15 个参数各适用于哪些类型、诊断（`W0050`、`W0051`、`W0052`、`I0007` 的消息与提示，沿用的 `W0001`、`W0012`、`W0028`、`W0033`，`W0016` 不再说 `[Script]`）、本机与 URL 的脚本（`Reach`、载入时读、外部资源的 `script` 与标签、`fromModule`）、`scripting` 开关与 `state.json`、`GET /v1/scripting` 的形状、rurge 的日志行（M2a 里只有 L9 会出现，运行器的 L6 ～ L8 与存储、日志文件的 L1 ～ L5 要到 M2b 接上运行器才会出现）。一句写明：**M2a 做完时还没有任何脚本会运行**。
② `docs/surge-compatibility-matrix.md`：第 8 节里 M2a 碰到的行（`[Script]` 的读法与参数、cron 的读法、`$persistentStore` 的存放、日志文件、`scripting` 开关、`GET /v1/scripting`）的说明照实改；脚本不运行，没有一行写成可用。标记照图例，由派工单逐行给；附录照它说明里的办法重数。
③ `docs/testing.md`：M2a 的过滤词——`cargo test --workspace -- script::`、`-- cron::`、`-- schedule::`、`-- store::`、`-- logs::`、`-- runner::`，与任务 3、7 的引擎与 API 用例名；运行器的用例要单独循环跑时怎样跑（任务 6 的判据）。
④ `docs/requirements.md`：第 7 节阶段 5 那一处记下 M2a 做完、脚本还不会运行。
⑤ `docs/status.md`：新的「阶段 5 / M2a」一节——做了什么；没做的与不要当成已经有的（没有脚本会运行、存储与日志文件与运行器都没有接到引擎、`$persistentStore` 没有文件被写）；以后的会话必须知道的事（本机脚本每次载入读一遍、`W0052` 每次载入都说；URL 脚本启动不等下载；只在 CI 上编译的 Unix 权限代码；`Runner::new` 会失败）；去向写着项目所有者的（总设计 Q1、设计第 17 节的五条）；提交的范围与每个任务的门禁数，细节指到本计划的两张表。
⑥ `CLAUDE.md`「现在在哪里」：阶段 5 那一条末尾接一句 M2a 做完、还没有脚本会运行、下一步等所有者回答 Q1。
⑦ `README.md` 与 `README_en.md`：路线图阶段 5 那一条照 M1 收尾时的写法接上 M2a。
⑧ **检查**：新加的行没有弯引号、控制字符、相对的时间词（写日期与提交号，不写相对于写的那一天、那一轮的说法）；带本机账户名的文件仍是 26 个；表格的竖线数各行一致（`pipes.py`）；兼容性清单附录的重数相符；`git diff --check` 没有输出；行尾照各文件原来的。

### 各任务之后的数（P1 ④）

一台机器上的门禁（`cargo test --workspace --no-fail-fast -j 4`）的结果行数与通过、失败、忽略的数，从 ② 的基线平移。`#[cfg(unix)]` 的两条用例（任务 5）在这台机器上不编译，不在数里。

| 之后 | 结果行 | 通过 | 失败 | 忽略 |
| ---- | ------ | ---- | ---- | ---- |
| 基线 | 95 | 5606 | 0 | 33 |
| 任务 0 | 95 | 5609 | 0 | 33 |
| 任务 1 | 95 | 5617 | 0 | 33 |
| 任务 2 | 95 | 5630 | 0 | 33 |
| 任务 3 | 95 | 5640 | 0 | 33 |
| 任务 4 | 97 | 5649 | 0 | 33 |
| 任务 5 | 97 | 5662 | 0 | 33 |
| 任务 6 | 97 | 5675 | 0 | 33 |
| 任务 7 | 97 | 5680 | 0 | 33 |

任务 8 只改文档，不跑门禁。基线不同就整张表照差数平移；某个任务的数对不上，先数它的新用例与改的用例，照实记。

### P11 现有用例：要改的与要留意的

| 用例 | 为什么 | 任务 | 预计 |
| ---- | ------ | ---- | ---- |
| `crates/rurge-config/src/config.rs` 的 `a_load_gives_each_diagnostic_the_hint_of_its_code`（Profile 里 `[Script]\nx = 1\n`） | 它要每条诊断的提示都等于 `codes::hint` 给的；M2a 之后 `x = 1` 是一行不合的 `[Script]`（`W0050`，提示每处自带） | 2 | 改：`[Script]\nx = 1\n` 换成 `[Panel]\nx = 1\n`，别的不动 |
| `crates/rurge-config/src/config.rs` 的 `warnings`（Profile 里 `[Script]\ns = type=generic, script-path=a.js\n`） | 它数一条 `W0016`、`deferred.sections` 一节 | 2 | 改：节名 `[Script]` 换成 `[Panel]`，那一行与断言不动 |
| `crates/rurge-config/src/config.rs` 的 `an_ssid_setting_section_is_read_and_no_longer_inactive` | 同上；它断言 `W0016` 的消息是 `… [Script]` | 2 | 改：`[Script]\nx = 1\n` 换成 `[Panel]\nx = 1\n`，期望的消息换成 `sections parsed but inactive in this version: [Panel]` |
| `crates/rurge-config/src/deferred.rs` 的 `prefix_and_membership_matching` | 名单少了 `Script` | 2 | 加两句断言（任务 2「另」），原有的不改 |
| 语料库快照 `crates/rurge-config/tests/snapshots/corpus__corpus__kitchen-sink.snap` | `[Script]` 被类型化；`kitchen-sink.conf` 的四个脚本文件都不在 | 2、3 | 改：任务 2 照 P5 ⑧；任务 3 多四条 `W0052`（P6 ②） |
| 模块例子快照 `crates/rurge-config/tests/snapshots/modules__modules__script-and-rules.snap` | 同上；`x.js`、`y.js` 不在 | 2、3 | 改：任务 2 少 `W0016` 一行；任务 3 多两条 `W0052`；`effective` 与最后一行不变 |
| `crates/rurge-config/tests/secrets.rs` 的 `the_profile_loads` 与别的用例（`profile()` 里那一行 `[Script]`） | 那一行从此被类型化（任务 2），`s.js` 不在、多一条 `W0052`（任务 3，告警不是错误） | 2、3 | 照过，不改一个字 |
| `crates/rurge-config/src/redact.rs` 里带 `script-path` 与 `argument` 的现有用例（`a_name_is_found_behind_what_an_input_method_or_a_web_page_leaves_in_front` 等四条） | 任务 0 要是改 `redact.rs`（P3 ④） | 0 | 照过，不改一个字 |
| `crates/rurge-config/src/config.rs` 的 `url_uses_follows_the_order_of_design_13` | 脚本的 URL 进 `url_uses` | 3 | 改：任务 3 用例 6 |
| `crates/rurge-engine/src/external_resources.rs` 的 `only_a_rule_set_and_a_domain_set_are_read_as_sets` | 多一类 `Script` | 3 | 改：列表加 `ResourceKind::Script`（任务 3） |
| 对 `ResourceKind` 穷举的 `match`（任务 0 核对时扫） | 多一类 | 3 | 改：照 P6 ⑤ 给 `Script` 一支；扫到的写进报告 |
| `Config` 的结构体字面量（任务 0 核对：只有 `config.rs` 一处） | 多 `scripts`（任务 2）、`script_texts`（任务 3） | 2、3 | 改：那一处加两个字段 |
| `crates/rurge-api/tests/api.rs` 的 `features_collections_stop_and_unknown_paths`（开头读 `/v1/features/scripting` 答 `{"enabled": false}`、切换答 501；中间又读一次、说明是 `only system_proxy, enhanced_mode, mitm, capture and rewrite are live`） | `scripting` 生效了，缺省是开 | 7 | 改：开头那一读期望 `(200, {"enabled": true})`；那一次切换期望 `(200, {})`（`post` 交回的整对）；中间那一读期望 `(200, {"enabled": true})`、说明换成 `switching system_proxy leaves scripting as it was`；`/v1/scripting` 那一句不改（夹具的 Profile 没有 `[Script]`） |
| `crates/rurge-engine/tests/capture.rs`、`crates/rurge-engine/tests/mitm.rs` 里调 `restore_switches` 的用例 | 它多恢复 `scripting` | 7 | 照过 |
| `crates/rurge-engine/src/state.rs` 的用例 | `Features::scripting` 已经在，第 2 版不变 | 7 | 照过，不改一个字 |

上表之外的现有用例变红：停下来记进修正记录，不改它的期望（全局约束「计划没有写到」）。

### 表后的原文（照抄）

每个代码块与表格里反引号中的文字就是要的那一串，没有为 Markdown 加的转义。`{…}` 是填进去的部分；消息与提示照写，不加句号。

**一、诊断的消息**（`[Script]` 一节；`{name}` 是脚本名，`{param}`、`{key}` 是参数名，`{type}` 是 `ScriptKind::name()`）

| # | 码 | 情形 | 消息 |
| - | -- | ---- | ---- |
| S1 | `W0050` | 没有名字（P5 ① 第 1、3 步） | `[Script]: the line has no script name; the line is ignored` |
| S2 | `W0050` | 缺 `script-path` | ``[Script] `{name}`: `script-path` is required; the line is ignored`` |
| S3 | `W0050` | 不认识的 `type`（`{value}` 是写的样子，去掉首尾空白） | ``[Script] `{name}`: unknown script type `{value}`; the line is ignored`` |
| S4 | `W0050` | 缺必填的参数 | ``[Script] `{name}`: `{param}` is required for a `{type}` script; the line is ignored`` |
| S5 | `W0012` | 一个参数的值读不出（`{reason}` 见二） | ``[Script] `{name}`: invalid `{param}`: {reason}; the line is ignored`` |
| S6 | `W0051` | 同名的第二行 | ``[Script] `{name}`: a script of this name is already defined; the line is ignored`` |
| S7 | `W0001` | 不认识的键，是普通的名字 | ``[Script] `{name}`: unknown parameter `{key}` ignored`` |
| S8 | `W0001` | 不认识的键不是普通的名字，或没有 `=` 的项 | ``[Script] `{name}`: unknown parameter ignored`` |
| S9 | `W0028` | 参数不适用于这个类型 | ``[Script] `{name}`: `{param}` does not apply to `{type}` scripts; ignored`` |
| S10 | `W0028` | 本机路径的脚本写了 `script-update-interval` | ``[Script] `{name}`: `script-update-interval` does not apply to a local script; ignored`` |
| S11 | `I0007` | cron 一小时多于 10 次 | ``[Script] `{name}`: `cronexp` fires more than 10 times an hour`` |
| S12 | `W0052` | 本机的脚本读不成（`{path}` 是写的 `script-path`，`{why}` 见四） | ``[Script] `{name}`: the script `{path}` cannot be used: {why}; it has no effect until it can`` |
| S13 | `W0033` | `Reach::ManagedCopy` 的 `Refusal` 的消息（诊断是 ``[Script] `{name}`: `` 接它） | `the downloaded copy of a managed profile cannot run a local script; the line is ignored` |
| S14 | `W0033` | `Reach::Nowhere` 的 `Refusal` 的消息（同上） | `a downloaded file cannot run a local script; the line is ignored` |

**二、`{reason}`**（S5 里冒号之后的部分；`pattern` 是 `Pattern::new` 的 `Err`，`cronexp` 是三）

| # | 参数 | 文字 |
| - | ---- | ---- |
| V1 | `script-path`（`http://`、`https://` 开头而 `Url::parse` 读不出） | `not a URL rurge can download` |
| V2 | `script-update-interval` | `expected a whole number of seconds` |
| V3 | `timeout` | `expected a whole number of seconds greater than 0` |
| V4 | `engine` | `expected auto, jsc or webview` |
| V5 | `debug`、`requires-body`、`binary-body-mode`、`full-header-mode`、`wake-system` | `expected true or false` |
| V6 | `max-size` | `expected -1 or a number of bytes` |
| V7 | `event-name` | `expected engine-started, profile-reloaded, network-changed or notification` |

**三、`cron::parse` 的 `Err`**

| # | 情形 | 文字 |
| - | ---- | ---- |
| C1 | 段数不是 5 或 6（`{n}` 是段数，空的是 0） | `expected 5 or 6 fields, found {n}` |
| C2 | 一段里的一项读不出（`{field}` 是 `second`、`minute`、`hour`、`day`、`month`、`weekday`，`{item}` 是那一项写的样子） | ``invalid {field} field `{item}` `` |

**四、`Missing` 的 `why()`**（S12 的 `{why}`；也是 `check_text` 的 `Err`、外部资源列表的 `error`）

| # | `Missing` | 文字 |
| - | --------- | ---- |
| W1 | `NotFound` | `it does not exist` |
| W2 | `NotAFile` | `it is not a file` |
| W3 | `TooLarge` | `it is larger than 16 MiB` |
| W4 | `NotUtf8` | `it is not UTF-8` |
| W5 | `Unreadable(s)` | `s` 本身（`std::io::Error` 的 `Display`） |

**五、提示**（一句 ASCII、小写开头、不带句号）

| # | 码 | 给谁 | 文字 |
| - | -- | ---- | ---- |
| H1 | `W0050` | S1 | `start the line with a name and an equals sign` |
| H2 | `W0050` | S2 | `give the script a script-path` |
| H3 | `W0050` | S3 | `use http-request, http-response, rule, dns, event, cron or generic` |
| H4 | `W0050` | S4 | `add the parameter this type of script needs` |
| H5 | `W0051` | `codes::hint` 的缺省 | `give each script a name of its own` |
| H6 | `I0007` | `codes::hint` 的缺省 | `rurge runs it as written; on iOS, Surge warns that it costs battery` |
| H7 | `W0052` | `NotFound` | `a relative path starts at the folder of the profile` |
| H8 | `W0052` | `NotAFile` | ``point `script-path` at a file`` |
| H9 | `W0052` | `TooLarge` | `a script may be at most 16 MiB` |
| H10 | `W0052` | `NotUtf8` | `save the script as UTF-8` |
| H11 | `W0052` | `Unreadable` | `check that rurge may read the file` |
| H12 | `W0033` | S13 | ``give `script-path` a URL instead`` |
| H13 | `W0033` | S14 | `write the line in the local profile to run a local script` |

**六、rurge 的日志行**（整句是日志的消息，不另带字段；L9 例外）

| # | 级别 | 谁写 | 文字 |
| - | ---- | ---- | ---- |
| L1 | DEBUG | `Store::write` 失败（`{hash}` 是 `digest(身份)`，`{error}` 是 `std::io::Error` 的 `Display`） | `cannot write the persistent store item {hash}: {error}` |
| L2 | DEBUG | `Store::read`：文件大于 `VALUE_MAX` | `cannot read the persistent store item {hash}: it is larger than 32 MiB` |
| L3 | DEBUG | `Store::read`：不是 UTF-8 | `cannot read the persistent store item {hash}: it is not UTF-8` |
| L4 | DEBUG | `Store::read`：读错 | `cannot read the persistent store item {hash}: {error}` |
| L5 | 一个脚本名第一次 WARN，之后 DEBUG | `Logs::write` 失败 | ``cannot write the log of script `{name}`: {error}`` |
| L6 | DEBUG | 运行器：每次结局（`ended_line`；`{outcome}` 见七，`{q}`、`{r}` 是整毫秒） | ``script `{name}` ({kind}) ended: {outcome}, queued {q} ms, ran {r} ms`` |
| L7 | WARN | 运行器：`warns()` 而不是 `Failed`（`without_effect_line`） | ``script `{name}` ({kind}) ended without effect: {outcome}`` |
| L8 | WARN | 运行器：`Failed`（`failed_line`） | ``script `{name}` failed inside rurge`` |
| L9 | INFO | `POST /v1/features/scripting`（带字段 `enabled`，照 `rewrite` 那一行） | `scripting switched via http-api` |

**七、结局的名字**（`Outcome::name()`；L6、L7 与 M2b 的 `runs` 用它）

| # | 文字 |
| - | ---- |
| R1 | `Done` → `done`、`Timeout` → `timeout`、`Exception` → `exception`、`OutOfMemory` → `out-of-memory`、`NoDone` → `no-done`、`Missing` → `missing`、`Disabled` → `disabled`、`Skipped` → `skipped`、`Cancelled` → `cancelled`、`Failed` → `failed` |

---

## 执行期修正记录

下面写"执行者的裁定"的，是 Pi 在设计与计划的原则下定的；写"协调者的裁定"的，是协调的会话代项目所有者定的。项目所有者都可以改。计划的正文不改：正文里说得不对的地方，以这张表的行为准。

| # | 任务 | 内容 | 提交 |
| - | ---- | ---- | ---- |
| 1 | 0 | 开工前的全量门禁（动代码之前，`f582bb3`）：fmt 与 clippy 退出 0，测试 95 个结果行、5606 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里），与 P1 ② 写的基线一个数也不差，所以它就是 M2a 的基线。同一时点的数照旧：`Cargo.lock` 520 个包、`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行、带本机账户名的文件 26 个；`crates/rurge-config/src/script.rs`、`crates/rurge-config/src/cron.rs`、`crates/rurge-script/`、`crates/rurge-engine/src/scripting.rs` 都还不存在。日志是工作区的 `gate-task-0-fmt.log`、`gate-task-0-clippy.log` 与 `gate-task-0.log`，核对逐条的结果在报告第 1 ～ 5 节。 | 本提交 |
| 2 | 0 | 核对与改坏验证：P3 ④ 说只照旧形式脱敏时 `[Proxy]` 那一行（`event proxy hk = http, 127.0.0.1, 80, user, S3CR3T-p`）位置上的口令会漏、挡的正是这个改法。实测不是：只走旧形式一遍（去掉紧跟的 `redact_entry`）时那一条用例也不红——`redact_definition` 里 `redact_positional_credentials` 经 `words_of_type_field` 从 `hk = http` 这一项认出了类型 `http`，第 4、5 项照样遮住，`S3CR3T-p` 不漏（日志 `broken-task-0-proxy.log`；第一遍把整条 `redact_entry` 都去掉了，那样连现代形式也不遮，不是这一处要验的改法，日志另存 `broken-task-0-proxy-strong.log`）。第二遍照 P3 ④ 留着：照源码读，它读的那一段都在第一遍已经读过的参数里，只会多遮；但这条用例分辨不出有没有它（另试的探针也不行：值里带 `&argument=S3CR3T-q` 的旧形式行两遍都遮不住，`redact_by_name` 不认 `&` 之后的边界，改前也一样，探针已删，日志 `probe-task-0-value.log`）。 | 本提交 |
| 3 | 0 | 执行者的裁定：`legacy_params_at` 只认旧形式的形状——第一个词是七种类型之一、值非空、余下是空的或第一项是带空键名的参数——不要求一行有 `=`；`split_line` 自己先经 `split_definition` 判它是不是一行定义（P3 ① 第 1 步），而 `redact.rs` 要它在一行没有 `=` 时也交出参数从哪里开始（那一支只会多遮）。可见性按接口用 `pub(crate)`；`LegacyParts` 多派生了 `Clone, PartialEq, Eq`（接口里说可以照实际调整）。 | 本提交 |
| 4 | 0 | 修正第 1 轮（协调者评审 `9e2fd5d` 的意见）。第 2 行说只照旧形式脱敏时 `[Proxy]` 那一行也不漏、改坏验证因此没有红，这一点对；第 2 行与 `9e2fd5d` 的提交说明给的原因不对，由本行订正：`words_of_type_field` 只在第一项的第一个词就是要服务器的类型时才把这一项拆成词，`hk = http` 的第一个词是 `hk`，不拆，类型没有认出来；遮住第 4、5 项的是 `redact_positional_credentials` 的另一条——第三项是端口号（`80`）时，第三项之后各项的位置值都遮。协调者用草稿区的小程序对照过：同一行把 `80` 换成 `x80`，只照旧形式脱敏时三项都原样留着。P3 ④ 举的那一行因此挡不住"只照旧形式脱敏"的改法，错在计划，不在执行。改法：用例里 `[Proxy]` 那一行换成类型后面少了逗号的写法 `event proxy hk = http 127.0.0.1, 80, user, S3CR3T-p`——只照旧形式读时第一项是 `hk = http 127.0.0.1`，认不出类型，第三项（`user`）也不是端口号，口令漏；每一行都走的那种读法（`redact_entry`）把 `http 127.0.0.1` 拆成类型与服务器，第 4、5 项遮住——断言它脱敏之后逐字节是 `event proxy hk = http 127.0.0.1, 80, ***, ***`（与只走 `redact_entry` 时一样），注释改成说这些。改坏验证重做：只去掉旧形式那一支后面的 `redact_entry`，这条用例红在 `leaks` 列出的 `[Proxy]` 那一行，改回来绿；第二遍从此有用例钉住。第 3 行与提交说明里"第一项是带空键名的参数"是笔误：代码与 P3 ① 第 3 步要的是键名不空、不带空白。另记两件不改的：执行者的探针（旧形式的值里带 `&argument=`）照两种读法都不遮，现代形式的 `pattern=` 里写同样的东西也照原样显示——规则的样式不在"藏什么"的清单上，不是这一任务开出来的口子，照 `CLAUDE.md`「凭据」一条不追；`name_of_path("https://example.com")` 交回 `example.com`，照 P3 ③ 的字面，不加用例 | 本提交 |
| 5 | 0 | 协调者评审任务 0（第 1 行的 `eea476b`、第 2、3 行的 `9e2fd5d` 与第 4 行修正第 1 轮的 `5742f35`）。**核过的**：`eea476b` 只给计划加第 1 行，它记的同一时点的数照旧（`Cargo.lock` 520 个包、带本机账户名的文件 26 个）；`9e2fd5d` 只改 `crates/rurge-config/src/script.rs`（新）、`lib.rs`、`redact.rs`、`tests/secrets.rs` 与计划（第 2、3 行），`Cargo.lock` 与各 `Cargo.toml` 没有变；两份门禁日志重数是 95 / 5606 / 0 / 33（开工前，即 M2a 的基线）与 95 / 5609 / 0 / 33（多的三条是 `script.rs` 的两条与 `tests/secrets.rs` 的一条），没有以 `STATUS_` 退出的测试二进制，fmt 第一遍的失败只在执行者自己写的 `script.rs` 与 `tests/secrets.rs` 里、重跑写进新的文件并退出 0，clippy 退出 0（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；报告第 2 节的行号抽查 60 处，58 处正好，偏的两处（`build_rewrite` 在 309、`features_collections_stop_and_unknown_paths` 在 718）名字都对；会话记录里 `script.rs` 的两条用例先写、红在期望上，再实现，凭据用例开工时红在 `[Script]` 的第 4、6 行（旧形式里 `argument` 写在第一个参数的那两行）；`redact_core` 的改法照 P3 ④，旧形式的读法只有 `legacy_params_at` 一处（P3 ①）；`script.rs` 的四步、引号、字符边界与 `name_of_path` 照 P3 ① ～ ③；三份提交说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`。**执行者的裁定**：第 3 行照执行者的做法（`legacy_params_at` 只认形状、不要求一行有 `=`，可见性 `pub(crate)`，`LegacyParts` 多派生三个 trait）；它写的"第一项是带空键名的参数"是笔误，第 4 行已订正。**执行者的顾虑**：第 1 条（`[Proxy]` 那一行钉不住第二遍）对，见下；第 2 条（旧形式的值里带 `&argument=`）与第 3 条（`name_of_path("https://example.com")` 交回 `example.com`）不改，理由在第 4 行。**找到的一处**（修正第 1 轮，第 4 行）：P3 ④ 举的 `[Proxy]` 那一行挡不住"只照旧形式脱敏"的改法，错在计划：协调者写 P3 ④ 时没有拿那一行做过改坏验证；第 2 行与 `9e2fd5d` 的提交说明给的原因也不对（遮住它的是第三项是端口号的那一条，不是 `words_of_type_field`），协调者用草稿区的小程序把两种读法逐行对照过，现代形式的 `pattern=` 里带 `&argument=` 也照原样显示。修正第 1 轮之后：`5742f35` 只改 `tests/secrets.rs` 与计划，用例的改动与第 4 行都与派给它的一字不差，`git diff 9e2fd5d 5742f35 -- crates/rurge-config/src` 没有输出；改坏验证照会话记录只把 `redact_core` 末尾的 `redact_entry(&core)` 换成 `core`、十八秒后改回，红在第 378 行 `leaks` 那一句，`left` 恰好是 `["event proxy hk = http 127.0.0.1, 80, user, S3CR3T-p"]`，改坏之前与改回之后各绿一次；fmt 与 clippy 退出 0，`--test secrets` 32 条通过；协调者在 `5742f35` 上自己跑了 `cargo fmt --all --check`（退出 0）、`cargo test -j 4 --workspace --test secrets`（32 条通过）与 `cargo test -j 4 --workspace --lib -- script::`（2 条通过）。修正第 1 轮没有跑全量（只动一条用例），任务 1 的门禁连同它一起跑。**协调者的裁定**：① 接受任务 0。② 计划里写"这一句挡住某种改法"的例子，协调者给出之前先自己做一遍那个改坏验证。③ 下一步：任务 1（cron 表达式的读法） | 本提交 |
| 6 | 1 | 协调者的裁定（派工单加的）：P4 ① 说值是十进制的数，而 `str::parse::<u32>` 认前面的 `+`（`"+5".parse::<u32>()` 是 `Ok(5)`），所以一项里的值与 `/n` 的 `n` 先查每个字节都是 `0` ～ `9`、不是空的，再读；`+5`、`*/+2` 是 C2。用例 5（`items_that_cannot_be_read`）多试这两项，用例的条数不变 | 本提交 |
| 7 | 1 | 执行者的裁定：`day_matches` 的两次移位先核范围——`day` 在 1 ～ 31、`weekday` 在 0 ～ 7（7 是星期日，读第 0 位）——范围外交回假。P4 ③ 只说"在不在集合里"，没说把范围外的数交给这个方法时怎样；先核范围，移位就不会越出类型的宽度。 | 本提交 |
| 8 | 1 | 执行者的裁定：整条表达式去首尾空白用 `str::trim`（所有 Unicode 空白），切段只认空格与制表符（P4 ①）；于是行尾多一个换行不会落进最后一段。项里的首尾空白同样用 `str::trim`，`{item}` 报的是去过首尾空白的样子。 | 本提交 |
| 9 | 1 | 协调者评审任务 1（`61a318b`，第 6 ～ 8 行）。**核过的**：`61a318b` 只改 `crates/rurge-config/src/cron.rs`（新）、`lib.rs`（`pub mod cron;` 在 `config` 与 `deferred` 之间）与计划（第 6 ～ 8 行），`Cargo.toml` 与 `Cargo.lock` 没有变，`cron.rs` 不用 `chrono`、不读时钟；四遍全量的日志重数：第一遍 94 / 5565 / 0 / 33（`rurge-engine` 的 `--test rewrite` 以 `STATUS_ACCESS_VIOLATION` 退出，单独重跑 52 条通过），第二遍 94 / 5604（`outbounds_tls_family` 以 `STATUS_HEAP_CORRUPTION` 退出，单独重跑 13 条通过），第三遍 94 / 5611（`outbounds_shadow_tls`，同样，单独重跑 6 条通过），补上重跑的数三遍都是 5617，第四遍 95 / 5617 / 0 / 33、退出 0、没有以 `STATUS_` 退出的测试二进制，与 P1 ④ 的表相同（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；fmt 第一遍的失败只在执行者自己写的 `cron.rs`，重跑写进新的文件、退出 0，clippy 退出 0；会话记录里骨架（`parse` 交回 `Err(String::new())`、两个方法交回 0 与 `false`）与八条用例先写，17:31:40（UTC）跑红，八条都红在期望上（五条红在 `spec()` 读不出，三条红在期望的文字与空串不等），17:34:40 才写实现，之后两次不绿都只改了用例（`source` 里的制表符、`any_day` 的断言写反、一处字串多写了一段），没有改实现；读法照 P4 ① ～ ③ 逐条读过（切段只认空格与制表符、C1 与 C2 照原文、`*/n` 从这一段的最小值起、`a/n` 是 `a-最大值/n`、周的 7 是第 0 位、名字只认本段的、值与步进只认 ASCII 数字（第 6 行）、`any_day` 与 `any_weekday` 看第一个字符、`day_matches` 照 Vixie cron、`fires_per_hour` 是秒的位数乘分的位数），几项都读不出时报最前面的一项（段照写的次序、项照逗号的次序）；提交说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个；协调者在 `61a318b` 上自己跑了 `cargo fmt --all --check`（退出 0）与 `cargo test -j 4 --workspace --lib -- cron::`（8 条通过）。**执行者的裁定**：第 7 行（`day_matches` 先核范围、范围外交回假）与第 8 行（整条与每一项都用 `str::trim` 去首尾空白）照执行者的做法：一项里没有空格与制表符，`trim` 只去别的 Unicode 空白，C2 的 `{item}` 本来就写去过首尾空白的样子。**执行者的顾虑**：第 1 条（空的项报一对空的反引号）照原文，不改；第 2 条（周一段的步进照数字 0 ～ 7 走、7 落到第 0 位：`*/2` 是 0、2、4、6，`1-7/2` 是 1、3、5 与星期日）同 Vixie cron，不改；第 3 条照实记：前三遍各丢一个测试二进制，单独重跑那一个、补上它的数就够（`dispatch-rules.md`），执行者另跑了三遍全量，不算违规；第一遍的 `STATUS_ACCESS_VIOLATION` 是这台机器上第三次见到（前两次见 `CLAUDE.md`「这台开发机」），落在 `rurge-engine` 的 `rewrite` 上，与这一个任务的改动无关（`cron.rs` 还没有别的代码用到），这台机器的应用程序日志里那段时间没有 Application Error（事件 1000），查不到出错的模块，记进延后第 1 行。**协调者的裁定**：① 接受任务 1，没有修正轮。② 下一步：任务 2（15 个参数、不合的行与类型化），派工单写明偶发只单独重跑那一个二进制、不必再跑全量 | 本提交 |
| 10 | 2 | 执行者的裁定：任务 2 的用例里每段 Profile 的末尾都带 `[Rule]` 与 `FINAL,DIRECT`——没有它一次载入就多一条 `E0010`（the [Rule] section must end with an enabled FINAL rule），而 P5 后面的用例只写了 `[Script]` 的那几行。`[Rule]` 写在 `[Script]` 之后，用例断言的 `span.line` 不受影响。 | 本提交 |
| 11 | 2 | 执行者的裁定：七个类型的名字仍只在 `SCRIPT_TYPES` 一处，`ScriptKind::name()` 与新增的私有 `ScriptType`（读参数时用）各自按次序取它，`is_script_type` 改成问 `ScriptType::of`；`EventName` 的四个名字收进新常量 `EVENT_NAMES`，`name()` 按下标取、`of()` 按名字认（V7 的次序）；「`script-path` 是不是 URL 只看前缀」提成 `is_url`，`name_of_path` 与读参数共用（P5 ③）。 | 本提交 |
| 12 | 2 | 执行者的裁定：P5 ① 第 6 步的「缺必填」只问参数写没写（`ParamMap::get` 有值），不看值是不是空的：`pattern=` 算写了，空的正则编得过，于是这一行认下；`cronexp=""` 也算写了，由第 8 步的 `cron::parse` 报 C1（`expected 5 or 6 fields, found 0`）。P5 ① 第 5 步的 `script-path` 是唯一按「去掉首尾空白之后是空的」判的一条。 | 本提交 |
| 13 | 2 | 修正第 1 轮（协调者评审 `23e9c25` 的意见），两处。① 第 11 行把 `is_script_type` 改成问 `ScriptType::of`，而 `of` 先把词 `trim()`（去掉 Unicode 的各种空白）再比：第一个词后面紧跟不换行空格之类时（`generic\u{a0} n script-path=x.js`），任务 0 的读法照设计第 3.1 节第 3 步（第一个词到第一个空格或制表符为止、按 ASCII 不分大小写比）把它读成名字带空格的现代形式，`23e9c25` 读成旧形式：第 11 行说只换了写法，实际改了任务 0 的行为，用例没有走到。改法：`ScriptType::of` 照写的样子比、不再 `trim()`（现代形式的 `type` 在调它之前已经去掉首尾空白），`a_line_is_split_in_the_four_steps` 加这一种写法，先红后绿；读法与脱敏仍问同一个 `legacy_params_at`，两边一起变。② `parse` 第 9 步在已经留下的各行里逐个比名字（`scripts.iter().any`）：每留下一行都把已经留下的各行扫一遍，`[Script]` 留下 n 行就是约 n² / 2 次比较；模块的文字上限是 4 MiB（M1a），一份模块能带十几万行 `[Script]`，M1a 之后一次载入每叠一个模块类型化一遍（`module::load::lay`），这一处会把载入拖到几分钟（M1a 计划修正记录第 17 行改过同一类的四处）。改法：留下的名字另放一个 `HashSet<String>`，放不进去就是重名；仍照写的样子、区分大小写地比（P5 ① 第 9 步），留下的行、诊断与它们的次序都不变，不加用例 | 本提交 |
| 14 | 2 | 协调者评审任务 2（`23e9c25`，第 10 ～ 12 行；修正第 1 轮 `a704610`，第 13 行）。**核过的**：`23e9c25` 只改 `crates/rurge-config/src/script.rs`、`config.rs`、`lib.rs`、`diagnostic.rs`、`deferred.rs`、`tests/secrets.rs`、两份快照与计划（第 10 ～ 12 行），`Cargo.toml` 与 `Cargo.lock` 没有变；两遍全量的日志重数都是 95 / 5630 / 0 / 33、退出 0、没有以 `STATUS_` 退出的测试二进制，与 P1 ④ 的表相同（第二遍是门禁之后给 `secrets.rs` 那条用例的 Profile 补了 `[Rule]` 与 `FINAL,DIRECT`、按要提交的树重跑的，产品代码没有动；一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；fmt 与 clippy 第一遍的失败都只在执行者自己写的 `script.rs`，重跑写进新的文件、第一遍的留着；会话记录里骨架（`parse` 交回空的 `Vec`）与用例先写，18:35:53（UTC）第一次跑红，但红的原因不对（用例的 Profile 少 `FINAL`，多一条 `E0010`），补上之后 18:41 重跑、盖掉了第一份红日志，18:43 ～ 18:44 另三份红日志（凭据、`deferred`、码表），18:44:51 才写 `parse` 的实现，十二条都红在期望上；P11 的三条现有用例是实现之后才红的，提交说明照实写了；照抄的 S1 ～ S11、H1 ～ H6、V1 ～ V7 在代码里一字不差；十二条用例名与计划相同；两份快照的改动与 P5 ⑧ 一字不差，语料库那一节的四行 `[Script]` 都读得出、没有新的诊断；代码照 P5 ① 的十步、② 的适用表、⑤ 的次序与读法、⑦ 的码表位置、P11 的三条逐条读过；提交说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个。**执行者的裁定**：第 10 行照执行者的做法；第 12 行（`pattern=` 与 `cronexp=""` 算写了）照 P5 ① 第 6 步"没写"的字面，空的正则匹配一切、空的表达式由 C1 报；第 11 行里 `name_of_path` 改用 `is_url` 行为不变，照执行者的做法，`is_script_type` 那一半由修正第 1 轮改回：`ScriptType::of` 先 `trim()`，协调者在仓库之外编了一个只调 `split_line` 的小程序对 `23e9c25` 实测，`generic\u{a0} n script-path=x.js` 读成了旧形式，任务 0 照设计第 3.1 节第 3 步读成名字带空格的现代形式，用例没有走到（读法与脱敏问同一个 `legacy_params_at`，两边一致，没有泄露）。另有一处平方级：第 9 步在已经留下的各行里逐个比名字，同 M1a 计划修正记录第 17 行那一类。**执行者的顾虑**：第 1 条（`pattern` 编不过时的 `{reason}` 是 `fancy-regex` 自己的话）是设计允许的；第 2 条（S1 用在两处）照计划第 3.4 节的表；第 3 条（枚举的次序要与两个数组一致）第 11 行已记；第 4 条不用改。修正第 1 轮（第 13 行）之后：`a704610` 只改 `script.rs` 与计划（第 13 行照抄、只一行 `+`）；`a_line_is_split_in_the_four_steps` 新加的那一组先红（`left: Legacy`、`right: Modern`），去掉 `trim()` 之后绿；第 9 步改成往 `HashSet<String>` 里放名字、放不进去才算重名，重名的行不进集合，放进去之后到 `push` 之间没有别的 `continue`；fmt 与 clippy 退出 0，`script::tests::` 14 条、`--test secrets` 33 条、`--test corpus --test modules` 通过、两份快照没有变；提交说明照实（写明上一个提交当时以为只换了写法），没有控制字符、弯引号与署名行；协调者在 `a704610` 上自己跑了 `cargo fmt --all --check`（退出 0）与 `cargo test -j 4 --workspace --lib -- script::tests::`（14 条通过）。**协调者的裁定**：① 接受任务 2。② 下一步：任务 3（脚本的来源） | 本提交 |
| 15 | 3 | 协调者的裁定（派工单加的）：`Runtime::remote_scripts` 与 `RemoteScript` 的两个字段要到任务 7（`GET /v1/scripting`）才有人读，它们都是 `pub(crate)`，这一次 clippy 会报从不读（`-D warnings` 下是错误），计划没有写到。在 `remote_scripts` 字段上与 `RemoteScript` 上各加 `#[allow(dead_code)]`，紧跟一行注释 `// read by GET /v1/scripting (the phase 5 / M2a plan's task 7)`；任务 7 去掉它们 | 本提交 |
| 16 | 3 | 执行者的裁定：任务 2 在 `crates/rurge-config/src/script.rs` 的测试模块里写的八条用例（`each_type_and_its_defaults`、`every_parameter_is_read`、`the_first_of_a_key_counts`、`an_unknown_key_is_ignored_and_the_line_stays`、`a_parameter_for_another_type_is_ignored`、`names_of_legacy_lines`、`a_second_script_of_a_name_is_ignored`、`a_frequent_cron_is_a_hint`）拿 `/profiles/t.conf` 载入，`script-path` 指的是 `s.js`、`1.js` 这些文件，一个也不在：本任务之后读不到，每一行一条 `W0052`，它们的 `said(&loaded)` 断言（空表或整张表）就多出那几条。它们不在 P11 的表里。没有改它们的期望值：测试模块的 `said` 只写 `W0052` 以外的诊断（它的文档注释说了为什么），新加一件 `unavailable` 写 `W0052`；任务 3 的用例 3 用 `unavailable`，用例 2 两件都断言为空。因此任务 3 的用例 3 与用例 2 的最后一句与简报的写法不同，验的东西一样 | 本提交 |
| 17 | 3 | 协调者评审任务 3（`5090233`，第 15 行与执行者的第 16 行）。**核过的**：`5090233` 只改派工单列的十三个文件（`rurge-config` 的 `script.rs`、`config.rs`、`reach.rs`、`diagnostic.rs`、`lib.rs`、`module/load.rs`、`tests/secrets.rs` 与两份快照，`rurge-net` 的 `resource/mod.rs`，`rurge-engine` 的 `runtime.rs`、`external_resources.rs` 与 `tests/external_resources.rs`）与计划，`Cargo.toml` 与 `Cargo.lock` 没有变；`git grep -n "read_texts(" -- crates` 恰好三处（定义、`finish` 不叠模块的那一支、`lay` 里逐个叠加之后与遮挡之前）；全量门禁第一遍 95 个结果行、5639 通过、1 失败、33 忽略，失败的是 `cli` 二进制里的 `run::remote_sources::a_whole_profile_runs_on_its_own_text_when_its_source_fails`（连 API 得到 `ConnectionRefused`，见延后第 2 行），单独重跑它与整个 `cli` 二进制共 226 条通过，第二遍全量 95 / 5640 / 0 / 33，与 P1 ④ 的表相同（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），会话记录里两遍全量之间没有改过代码；fmt 与 clippy 第一遍的失败都只在执行者自己写的代码（格式十二处，`useless_vec` 一处），重跑写进新的文件、第一遍的留着；引擎那一条带等待的用例单独循环二十遍都过；会话记录里骨架与十条用例先写（UTC 20:00 ～ 20:05），20:05 ～ 20:09 跑出三份红日志，20:11:54 起才写实现，九条红在期望上（`script.rs` 三条、`config.rs` 两条、`load.rs` 两条、引擎一条与码表，现有的 `url_uses_follows_the_order_of_design_13` 也红），凭据那一条照派工单是一写就绿、由 `break-task-3-secrets.log` 改坏验证（`Remote` 的 `Debug` 显示整个 URL 时红在 `leaks` 上），`from_profile_reads_no_script` 另由 `break-task-3-once.log` 改坏验证（把读挪进 `from_profile` 时红在断言 `from_profile` 交回的 `script_texts` 是空的那一句上）；照抄的 S12 ～ S14、W1 ～ W4、H7 ～ H13 在代码里一字不差；十条用例名与任务的「用例」相同；两份快照只多派工单说的六条 `W0052`；代码照 P6 ① ～ ⑤ 逐条读过（读文件的次序、`script_text` 是唯一的读法、`ScriptText` 的 `Debug` 只有长度、一个文件读一次靠表不靠线性查找、被拒的行在第 9 步之前丢掉不占名字、URL 的脚本不问 `Reach`、`register_scripts` 在 `build_rewrite` 之后、标签照 Map Local 的写法）；提交说明没有控制字符、弯引号与署名行；第 15 行与派工单一字不差，计划的两行新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个。**照实记下的**：① 一写就绿的三条：`reach.rs` 的 `only_the_users_own_text_runs_a_local_script`（派工单的骨架要 `script_refusal` 先交回 `None`，执行者随骨架写出了实现），`secrets` 的 `a_script_url_shows_only_its_origin`（派工单预见了，由改坏验证补），引擎的 `only_a_rule_set_and_a_domain_set_are_read_as_sets`（只往列表里加一项）。② 计划 P11 的表漏了任务 2 在 `script.rs` 测试模块里写的八条用例：它们拿 `/profiles/t.conf` 载入、脚本的文件都不在，本任务之后每一行多一条 `W0052`；这是协调者写计划时的疏漏，执行者照第 16 行改了测试帮手、没有改期望值。③ M1a 计划延后第 3 行（`url_uses` 收 `[Script]` 的 URL）由本任务做了：`url_uses` 在 `[Map Local]` 之后收 URL 的脚本，引擎用例断言模块 `m` 的脚本带 `fromModule`。**协调者的裁定**：① 接受任务 3，不进修正轮。② 收下第 16 行：测试帮手 `said` 只滤掉 `W0052`，八条用例的期望值一个也没改，`W0052` 另由 `unavailable` 在用例 2、3 里断言。③ `reach.rs` 那一条没有红过不另补：它断言的两句拒绝与两句提示另由先红过的 `local_scripts_in_downloaded_text_are_refused` 逐字钉住（远程 include 与托管配置的副本各一句）。④ 第一遍全量里那一条 `ConnectionRefused` 登在延后第 2 行。⑤ 下一步：任务 4（新 crate `rurge-script` 与 cron 的时间表） | 本提交 |
| 18 | 4 | 执行者的裁定：`CronSpec` 不记这一行是五段还是六段（`crates/rurge-config/src/cron.rs` 只把秒的位放进去），P4 ④ 的起点与重试步长却按五段、六段分。`schedule.rs` 以 `spec.seconds == 1`（只许一分钟的第 0 秒）判：这样的表达式候选一律落在整分上，`+1` 秒与 `+1` 分钟得到的是同一个下一次，所以它按五段取下一分钟的第 0 秒、重试一分钟，别的取下一秒、重试一秒 | 本提交 |
| 19 | 4 | 执行者的裁定（先红的情形）：九条用例里 `a_time_that_never_comes_is_none` 在骨架上就是绿的（骨架的 `next_after` 交回 `None`，它断言的两个表达式也是 `None`），其余八条红在期望上；实现之后它钉住的是 `0 0 30 2 *` 与 `0 0 31 4 *` 在九年里没有下一次。第一遍的红日志 `red-task-4.log` 只红在编译错误上（`TestZone` 缺 `Clone`，`TimeZone` 要求它），照「编译不过不算红」加了 `#[derive(Clone)]`、重跑到 `red-task-4-rerun.log` 才是八条红 | 本提交 |
| 20 | 4 | 协调者评审任务 4（`fdebcd8`，执行者的第 18、19 行）。**核过的**：`fdebcd8` 只改派工单列的五个文件（根 `Cargo.toml`、`Cargo.lock`、`crates/rurge-script` 的 `Cargo.toml`、`src/lib.rs` 与 `src/schedule.rs`）与计划；根 `Cargo.toml` 新加的四行、`crates/rurge-script/Cargo.toml` 与 `lib.rs` 的文档注释与 P2 ①、② 一字不差；量的三个包（`windows-core v0.62.2 [std]`、`windows-link v0.2.1 []`、`num-traits v0.2.19 [default,i128,std]`）与全局约束「依赖」一字不差，`Cargo.lock` 只多 `rurge-script` 一项（`dependencies` 是 `chrono` 与 `rurge-config`）、`[[package]]` 521 个，会话记录里三次量都在第一次编译之前、`cargo` 没有下载；全量门禁 97 个结果行、5649 通过、0 失败、33 忽略，与 P1 ④ 的表相同（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），fmt 与 clippy 的门禁日志退出 0（门禁之前的两份探查日志 `fmt-task-4-probe.log`、`clippy-task-4-probe.log` 各报过一处，都在执行者自己写的代码，日志留着）；会话记录里 `schedule.rs` 先写成桩（`next_after` 与 `next_wake` 交回 `None`、`due` 交回空的 `Due`，UTC 21:08:07），九条用例在 21:09:30 ～ 21:09:50 写进去，21:09:53 与 21:10:06 跑红，21:10:40 才写实现；第一份红日志只红在编译错误上（`TestZone` 缺 `Clone`），第二份八条红在期望上；九条用例名与任务的「用例」相同，期望值逐条对过；生产代码不读时钟、不起线程、不用 `chrono::Local`、不碰 `tokio`（`grep` 只在模块的文档注释里见到 `chrono::Local`）；代码照 P4 ④、⑥ 读过（逐段跳、本地时间交给 `from_local_datetime`、`Ambiguous` 只看早的、`Single` 不晚于 `after` 时从下一步接着找、九年的上限按本地时间、`due` 照 `entries` 的次序、晚 60 秒以内进 `run`、取出的一律从 `now` 重算）；提交说明没有控制字符、弯引号与署名行；计划的两行新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个；协调者自己跑 fmt 检查退出 0、`schedule::` 九条通过。**照实记下的**：① `a_time_that_never_comes_is_none` 在桩上就是绿的：它断言 `None`，而任务说明要桩交回 `None`，这是协调者写计划时的疏漏；它钉住"九年里没有下一次"，逐段跳的找法也由它在一瞬间跑完来见证（逐秒试要跑很久），所以不另补改坏验证。② 执行者的顾虑 1：`next_after` 里 `NaiveDateTime` 的加法在调用方给的 `after` 接近 262143 年时会 panic；M2b 的调用方给 `Utc::now()`，到不了，不改。**协调者的裁定**：① 接受任务 4，不进修正轮。② 收下第 18 行：以 `spec.seconds == 1` 判与照段数分得到的下一次相同（这样的表达式只在整分上合，加一秒与加一分钟之后找到的是同一个时刻）。③ 收下第 19 行。④ 下一步：任务 5（存放与日志文件） | 本提交 |
| 21 | 5 | 协调者的裁定（派工单给的）：任务 5 的「接口」与 P7 ③ 对不上——`files::write_atomic(path, bytes)` 不带数，临时文件名 `{file_name}.{进程号}.{n}.tmp` 的 `n` 却写成 `Store` 的字段 `next: AtomicU64`。改成 `files.rs` 里一个整个进程共用的 `static NEXT: AtomicU64`，`write_atomic` 每次取一个数，`Store` 没有 `next` 字段：一个进程里同一个目录的两个 `Store`（引擎换代之后的新一份、或两条用例）若各自从 0 数，各拿各的锁，会同时往同一项的同一个临时文件里写。设计第 7.2 节要的"名字带进程号与一个递增的数"照旧满足 | 本提交 |
| 22 | 5 | 执行者的裁定：P7 ③ 说写失败时由 `Store` 试着删掉留下的临时文件，而临时文件的名字（含 `n`）是 `files::write_atomic` 里才有的：改由 `write_atomic` 自己删——写临时文件或改名失败时 `remove_file` 它、删不掉不另说，`Store` 只写 DEBUG 的 L1。`Store` 这边照 `{file_name}.*.tmp` 去扫目录不行：另一个进程可能正在写同一项的临时文件，删掉它就是把别人的写弄坏 | 本提交 |
| 23 | 5 | 照实记（先红的情形）：第一份红日志 `red-task-5.log` 只红在编译错误上——我写的骨架漏了接口里的 `Debug`（`Identity` 没有实现，两条用例的 `assert_eq!` 与 `format!` 要它），补上之后重跑到 `red-task-5-rerun.log` 才是十二条红。补的 `Debug` 是「接口」那一段要的东西，不是用例要测的行为。另有一条 `a_key_must_be_a_plain_name` 在骨架上就是绿的：派工单要骨架的 `Identity::key` 先交回 `Some`，我写骨架时把这一条的实现一起写了（去空、`.`、`..` 与 `/`、`\`、NUL 的检查），于是它一写就绿、没有红过；它钉住的是 P7 ② 的键的规则，没有另补改坏验证。 | 本提交 |
| 24 | 5 | 门禁的次序与重跑：fmt 第一遍在 clippy 的那两处修好之前跑过（退出 0），修完代码之后按要提交的树重跑了三步，日志是 `gate-task-5-final-fmt.log`（退出 0）、`gate-task-5-final-clippy.log`（退出 0）与 `gate-task-5-final.log`。final 的全量里 `rurge-engine` 的 `--test outbounds_http2` 以 `STATUS_HEAP_CORRUPTION`（0xc0000374）退出（运行 16 条的过程中，输出里最后一条是 `trust_tunnel_over_http3_with_shadow_tls_is_refused_at_load`），单独重跑第一次又同样退出，第二次 16 条通过（`gate-task-5-final-outbounds-http2-rerun.log`、`-rerun-2.log`）；拼起来 97 个结果行、5662 通过、0 失败、33 忽略，与 `gate-task-5.log` 那一遍一个数不差。这是这台开发机上登记过的偶发（`CLAUDE.md`「这台开发机」与 M2a 计划延后第 1 行同类的测试二进制异常退出），不是产品的缺陷。 | 本提交 |
| 25 | 5 | 修正第 1 轮（协调者评审 `1a4ceba` 与 `2cbed85` 的意见），三处。① P7 ⑥ 要日志文件打开时 `OpenOptionsExt::mode(0o600)`：`Logs::append` 用 `OpenOptions::new().create(true).append(true)` 打开、在 Unix 上没有设，新建的日志文件照 umask 得权限（缺省的 `022` 时是 `0o644`），同一台机器上的别的用户读得到脚本写进日志的令牌与 Cookie；`the_logs_are_their_owners_alone` 只在 Unix 上编译、本机编译不到，推送之后会在 CI 上红（`1a4ceba` 的标题说"Unix 上只属主可读写"，对日志文件不成立）。改法：`files.rs` 加 `open_append`（Unix 上 `.mode(0o600)`、别的平台照旧），`append` 改调它；Unix 那一支本机编译不到，照 `write_temporary` 的写法写，等 CI。② 第 23 行说 `a_key_must_be_a_plain_name` 没有红过：补一次改坏验证（`Identity::key` 临时总交回 `Some`，这一条红在第一个被拒的键上，改回）。③ 第 22 行（`write_atomic` 失败时删掉临时文件）与 L2、L3、L4 没有用例走到：`the_32_mib_limit` 从写 32 MiB 的值之前抓日志，断言恰好两行、逐字是 L2 与 L3（也钉住"值大了直接 `false`、不写日志"）；`a_failed_write_says_only_the_hash` 末尾加一种失败——这一项的文件是一个非空的目录，读给 L4、写给 L1 且目录里不留临时文件、删除给 L1，三行都不带键，再临时去掉 `write_atomic` 里删临时文件的那一块看它红。用例条数不变 | 本提交 |
| 26 | 5 | 协调者评审任务 5（`1a4ceba` 与 `2cbed85`，执行者的第 22 ～ 24 行；第 21 行是派工单给的；修正第 1 轮 `2385c0a`，第 25 行）。**核过的**：`1a4ceba` 只改派工单列的七个文件（`Cargo.lock`、`crates/rurge-script` 的 `Cargo.toml`、`src/lib.rs`、`files.rs`、`store.rs`、`logs.rs` 与 `log_capture.rs`）与计划，`2cbed85` 只给计划加第 24 行；`Cargo.lock` 只在 `rurge-script` 一项多四个名字（`sha2 0.10.9`、`tempfile`、`tracing`、`tracing-subscriber`），`[[package]]` 仍是 521 个；全量门禁 `gate-task-5.log` 97 个结果行、5662 通过、0 失败、33 忽略，与 P1 ④ 的表相同，按要提交的树重跑的三步（`gate-task-5-final-*`）fmt 与 clippy 退出 0、全量里 `outbounds_http2` 以 `STATUS_HEAP_CORRUPTION` 退出、单独重跑第二次 16 条通过，拼起来也是这几个数（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；会话记录里三个文件先写成桩（UTC 21:35:42 ～ 21:35:57：`file_name` 交回空串、`create_dir` 与 `write_atomic` 是 `unimplemented!()`、`read` 交回 `None`、`write` 交回 `false`、`Logs::write` 什么都不做），21:37:20 与 21:37:42 跑红，21:38:12 起才写实现；第一份红日志只红在编译错误上（骨架漏了 `Identity` 的 `Debug`），第二份十二条红在期望上；两条并发用例各单独循环二十遍全过（`store` 的一遍 3.1 ～ 10.4 秒、`logs` 的 0.8 ～ 2.6 秒）；L1 ～ L5 与「表后的原文」一字不差；七个哈希与派工单相同；代码照 P7 ① ～ ⑦ 读过（文件名的安全字符与 48 个字符、整个进程共用的 `NEXT`、`write_atomic` 失败时删临时文件、写拿锁而读不拿、`VALUE_MAX` 先比且不写日志、日志写之前看大小、截在字符边界、一条记录一次 `write_all`、按文件名的锁、一个脚本名第一次失败 WARN、`log_capture.rs` 只在 `cfg(test)`）；`files.rs` 的两对 `#[cfg(unix)]` 函数逐行对过 `crates/rurge-engine/src/modules.rs` 的写法；两个提交的说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个。**修正第 1 轮（第 25 行）**：① P7 ⑥ 要日志文件在 Unix 上 `0o600`，`Logs::append` 打开时没有设，推送之后 CI 的 Linux 与 macOS 上 `the_logs_are_their_owners_alone` 会红：`files.rs` 加 `open_append`，`append` 改调它，Unix 那一支本机编译不到、等 CI；② `a_key_must_be_a_plain_name` 补改坏验证；③ 第 22 行与 L2 ～ L4 补断言并做改坏验证。修正第 1 轮之后：`2385c0a` 只改 `files.rs`（加 `open_append` 的两支，与派工单一字不差）、`logs.rs`（`append` 改调它，文件里没有 `OpenOptions` 了）、`store.rs`（两条用例加的断言去掉空白之后与派工单相同，此外没有改动）与计划（只多第 25 行，照抄）；`Identity::key` 临时总交回 `Some` 时 `a_key_must_be_a_plain_name` 红在 `"" is refused`，`write_atomic` 临时去掉删临时文件那一块时 `a_failed_write_says_only_the_hash` 红在 `no temporary file is left`（目录里多出这一次写的 `.tmp`），两处都改回；fmt 第一遍报新断言的排法、`cargo fmt --all` 之后退出 0，clippy 退出 0，`files::`、`store::`、`logs::` 那一组 18 个结果行、43 通过、0 失败（`rurge-script` 13 条），协调者自己重跑 fmt 检查与这一组也是这些数；派工单没有要修正第 1 轮跑全量，任务 6 开工前的门禁全量跑一遍；提交说明没有控制字符、弯引号与署名行，分支上 `CURLY 0`、`CTRL 0`，计划的表格竖线都对。**照实记下的**：① `1a4ceba` 的标题说"Unix 上只属主可读写"，对日志文件不成立（修正第 1 轮改了）；它的说明写"十三条红过"，同一段又写 `a_key_must_be_a_plain_name` 一写就绿，实为十二条红过：提交已经落下，不改写。② 执行者的顾虑 3（`outbounds_http2` 的 `STATUS_HEAP_CORRUPTION`）是 `CLAUDE.md`「这台开发机」写明来源的那一种，单独重跑就够，不进「延后事项」。③ 两条 `#[cfg(unix)]` 用例与 `files.rs` 的 Unix 那几支本机编译不到，等推送之后的 CI。**协调者的裁定**：① 接受任务 5。② 收下第 22 ～ 24 行。③ 下一步：任务 6（运行器） | 本提交 |
| 27 | 6 | 执行者的裁定：P8 ③ 把一次跑的次序写成「记下、`Sender::send`、这个名字在途的数减一」；我把在途的数减一放在交结局之前——`finish` 里拿一次锁做计数与减一，放开锁再写日志，最后才 `send`。理由：用例 7 的最后两段是「一个 `submit_exclusive` 等到了 `Done` 之后紧接再一次 `submit_exclusive`」与「`submit` 的在途不看」，减一若晚于 `send`，刚等到结局的那一次会被算成 `Skipped`，用例会偶发红。减一与计数在同一把锁里做完，`Skipped` 的判断因此在交结局之前就成立。 | 本提交 |
| 28 | 6 | 执行者的裁定（P8 ④ 只写了 `close` 置 `closing` 之后 `notify_all` 这个 `Condvar`）：`close` 先拿住 `signal` 的那把 `Mutex`、再 `notify_all`、再放开。不拿的话，一个执行者刚好在「拿锁看过 `closing` 是假」与 `wait_timeout` 之间时，这次叫醒落在它入睡之前、丢掉，它要睡到 `until` 或时限才醒（M2b 的事件循环会因此多睡到下一次定时器）。拿住锁再叫，`wait` 那一侧「拿锁、看 `closing`、入睡」与叫醒互斥，不会丢。用例没有走到这一处（`wait` 的用例不等 `close`），是照 `Condvar` 的用法读出来的；改了之后重跑了二十遍循环（`loop-task-6-2.log`）与全量门禁（`gate-task-6-final-*`）。 | 本提交 |
| 29 | 6 | 照实记（先红的情形）：骨架（`submit` 与 `submit_exclusive` 立刻以 `Cancelled` 结束、`counts` 交回空的、`close` 什么都不做、三个日志行函数交回空串、`name` 交回 `""`、`warns` 交回 `false`、`new` 起好工作线程而线程体只是等到关闭再退出）与十三条用例先写。第一遍 `cargo test -j 4 --workspace --lib -- runner::` 是编译错误：测试里局部变量 `runner` 遮住了同名的测试帮手，照「编译不过不算红」把帮手改名成 `start` 之后重跑，这一遍十三条都红在期望上——十条红在 `left: Cancelled` 对 `right: Done`/`Timeout`/`Failed`/`Disabled`（`the_lines_rurge_logs` 红在 `left: ""` 对 `right: "done"`），三条红在等替身被调的那一句上（等 5 秒，替身仍未被调）`a_dropped_handle_does_not_stop_the_run`、`a_queued_run_times_out_without_running`、`close_cancels_and_returns_in_time`、`submit_exclusive_skips_while_one_is_in_flight` 里那一条）；日志 `red-task-6.log`。**第一遍那份编译错误的重定向写进了同一个 `red-task-6.log`、被第二遍覆盖了，没有留下**（同一个文件名写了两次，应当写进新的文件）。实现之后十三条全过（`green-task-6.log`）。 | 本提交 |
| 30 | 6 | 照实记，订正第 29 行与 `52e3ffe` 的提交说明：它们把红的情形数错了——写的是「十条红在 `left: Cancelled` …、三条红在等替身被调的那一句上」（合起来十四条，而用例是十三条）。实为八条红在 `left: Cancelled` 对 `right: Done`/`Timeout`/`Failed`/`Disabled`（`counts_are_kept_by_name`、`a_running_run_is_interrupted_at_its_deadline`、`a_panic_is_failed_and_the_worker_lives_on`、`a_handle_can_be_awaited`、`no_more_run_at_once_than_workers`、`wait_ends_at_until_or_the_deadline`、`the_switch_at_three_times`、`a_run_ends_with_what_the_executor_says`），一条（`the_lines_rurge_logs`）红在 `left: ""` 对 `right: "done"`，四条红在等替身被调的那一句上（`a_dropped_handle_does_not_stop_the_run`、`a_queued_run_times_out_without_running`、`close_cancels_and_returns_in_time`、`submit_exclusive_skips_while_one_is_in_flight`）。第 29 行与提交都已经落下，不改写；报告第 2 节逐条列出。 | 本提交 |
| 31 | 6 | 门禁的次序与两遍循环：第一遍三步（`gate-task-6-fmt.log`、`gate-task-6-clippy.log`、`gate-task-6.log`）跑在改 `close`（第 28 行）之前，`gate-task-6.log` 是 97 个结果行、5675 通过、0 失败、33 忽略、退出 0；之后只改了 `close` 这一处，照要提交的树重跑三步，日志是 `gate-task-6-final-fmt.log`、`gate-task-6-final-clippy.log` 与 `gate-task-6-final.log`（同样是 97 / 5675 / 0 / 33、退出 0）。二十遍循环也跑了两遍：`loop-task-6.log` 在第一遍门禁之前（20 遍、每遍 13 通过、201 秒），`loop-task-6-2.log` 在改 `close` 之后（20 遍、每遍 13 通过、182 秒）；两份日志里每遍的结果行都在。两遍全量都没有以 `STATUS_` 退出的测试二进制。 | 本提交 |
| 32 | 6 | 修正第 1 轮。协调者的裁定：P8 ④ 要 `close` 叫醒在 `RunControl::wait` 里等着的执行者；第 28 行给 `close` 加的「先拿 `signal` 的锁再叫醒」改得对，但十三条用例没有一条在执行者等在 `wait` 里时关闭运行器（用例 9 第一段的作业轮询 `interrupted()`，第二段卡在不问它的闸门上，用例 5 不关闭），把 `close` 里叫醒 `signal` 的那个块整个拿掉十三条照样绿。用例 9（`close_cancels_and_returns_in_time`）末尾加一段、循环二十次：作业在 `wait` 里等一分钟、时限一分钟，`close` 至多等 500 毫秒，这一次要在 2 秒内以 `Cancelled` 结束；改坏验证是临时拿掉那个块。另把测试模块两处注释里的 `P8 ⑼` 改成 `P8 ⑨`。产品代码不动，用例条数不变 | 本提交 |
| 33 | 6 | 协调者评审任务 6（`52e3ffe` 与 `4ba4b8a`，执行者的第 27 ～ 31 行；修正第 1 轮 `04f6b18`，第 32 行）。**核过的**：`52e3ffe` 只改派工单列的四个文件（`Cargo.lock`、`crates/rurge-script/Cargo.toml`、`crates/rurge-script/src/lib.rs` 与新文件 `crates/rurge-script/src/runner.rs`）与计划，`4ba4b8a` 只改计划；`Cargo.lock` 只在 `rurge-script` 一项的依赖多 `tokio`，`[[package]]` 仍是 521 个；会话记录里先写骨架（UTC 22:16:10：`submit` 与 `submit_exclusive` 立刻以 `Cancelled` 结束、`close` 什么都不做），22:17:56 跑红（`red-task-6.log` 十三条都红，红在骨架交回的 `Cancelled` 与空串上），22:18:34 起才写实现；十三条用例的名字与计划任务 6 一致，各条的步骤与上下界逐条对过计划；代码照 P8 ① ～ ⑧ 读过（`new` 交回 `io::Result`、起不了线程时先关掉已起的；一把锁管队列、`closing`、在途与计数；`submit` 的三种立刻结局不占在途；工作线程先看开关再看时限、`catch_unwind` 之后接着取下一项；`Failed` 只写 L8；`close` 只做一次、清掉的排队项记 `Cancelled`、在"已退出的工作线程数"上有上限地等、等不到的不 `join`；`Drop` 调 `close(Duration::ZERO)`；日志都在锁外写）；`finish` 先减在途再交结局，比 P8 ③ 字面的"交结局之后减"稳：用例 7 在 `queued` 交回 `Done` 之后立刻 `submit_exclusive` 同名的一次，靠的就是它；全量门禁两遍都是 97 个结果行、5675 通过、0 失败、33 忽略，与 P1 ④ 的表相同（第一遍 `gate-task-6.log` 在改 `close` 之前、第二遍 `gate-task-6-final.log` 在改之后，两遍的 fmt 与 clippy 都退出 0；一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），这也是第一次全量跑到 `2385c0a`：第 26 行写"任务 6 开工前的门禁全量跑一遍"不准，任务 6 没有开工前的门禁，跑到它的是任务 6 收尾的门禁，由这一行订正；二十遍循环两份：`loop-task-6.log` 在改 `close` 之前（20 遍、每遍 13 通过、201 秒；每遍的结果行抄了两次，是执行者过滤的写法所致），`loop-task-6-2.log` 在改之后（20 遍、每遍 13 通过、182 秒），两份里都没有 `FAILED` 与 `panicked`；提交说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个。**执行者自己找到并改的**：第一遍门禁之后（UTC 22:29:49）执行者给 `close` 加了"先拿 `signal` 的锁再 `notify_all`"。执行者在 `RunControl::wait` 里从读 `closing` 到 `wait_timeout` 放开锁一直拿着这把锁；`close` 原来不拿它就叫醒，叫醒可能落在这两步之间丢掉，在等的执行者要睡到 `until` 与时限中早的那个，`close(wait)` 等不到它退出。协调者预读时也记下了这一处，执行者在评审之前改好了，改法对。**修正第 1 轮（第 32 行）**：P8 ④ 的"`close` 叫醒在 `wait` 里等着的执行者"没有用例走到（用例 9 第一段的作业循环问 `interrupted()`，第二段卡在不问它的闸门上，用例 5 不关闭；拿掉叫醒的那个块，十三条照样绿）：用例 9 末尾加一段、循环二十次，作业在 `wait` 里等 60 秒，`close(500 毫秒)` 在 2 秒之内返回、这一次在 2 秒之内以 `Cancelled` 结束；另把两处注释的 `P8 ⑼` 改成 `P8 ⑨`。修正第 1 轮之后：`04f6b18` 只改 `crates/rurge-script/src/runner.rs` 的测试模块与计划（计划只多第 32 行，与协调者给的一字不差），新加的一段与派工单一字不差，`close` 与 `4ba4b8a` 一字不差；改坏验证临时拿掉 `close` 里叫醒 `signal` 的那个块，`close_cancels_and_returns_in_time` 红在新加的一段（`runner.rs:696` 的 `the run had not ended after 2s`，退出 101，`fix1-task-6-break-wake.log`；那一次编译报 `Runner` 的 `signal` 字段从不读，拿掉的正是它唯一被读的地方）；fmt 与 clippy 退出 0；`runner::` 13 条通过；`runner::` 一组循环二十遍全过（每遍 13 通过，共 177 秒）；`git grep -n "P8 ⑼" -- crates` 没有输出；提交说明没有控制字符、弯引号与署名行；协调者自己跑 fmt 检查退出 0、`runner::` 13 条通过。**照实记下的**：① 执行者在 UTC 22:35:53 被模型服务的 502 打断（第二遍门禁的结果读完之后、还没写计划的行与提交），之后的续做一直是 502，到 UTC 05:32 服务才恢复；协调者写了续做说明 `task-6-resume.md`（要它在改过的 `close` 上把二十遍循环重跑一遍），服务恢复之后用同一个会话接上。② 收下不改的三处：`close` 清掉的排队项 `queued_ms` 记 0（P8 ⑥ 只说没到工作线程的两个数都加 0，这里延伸到关闭时清掉的）；`deadline` 加不上时当作"立刻到时限"、`close` 的 `wait` 加不上时当作"不等"，两处都与"太大"该有的意思相反，但够不到：时限来自 `ParamMap` 的 `u32` 秒，`Instant` 加上它不会溢出，M2b 关闭时等的是常数。③ `4ba4b8a` 在自己的第 30 行（门禁的次序）之前插了订正第 29 行的一行、把它挪成第 31 行：都是交回之前自己的行，照规矩可以。④ 执行者用 PowerShell 的 `-replace` 改过一次代码（把测试帮手改名，第 29 行与报告记了），派工规矩不许；提交里的 `runner.rs` 没有 CR、没有 BOM，索引是 `i/lf`。⑤ `52e3ffe` 的提交说明里 `wake_timeout` 是 `wait_timeout` 的笔误，红的数少了一条（第 30 行订正），提交已经落下，不改写。⑥ 顾虑 1（`RunControl::deadline()` 没有用例：它只读一个字段，值经用例 4、5 由 `interrupted()` 与 `wait` 间接钉住）、顾虑 2（运行器的日志行写在工作线程上、用例不抓，P7 ⑦ 就是这样安排的；守护进程装的是全局的订阅者，工作线程的行照写，M2b 的端到端看得到）与顾虑 4（`finish` 的 `#[allow(clippy::too_many_arguments)]`，仓库里早有七处同样的写法）收下。**协调者的裁定**：① 接受任务 6。② 收下第 27 ～ 31 行。③ 下一步：任务 7（`scripting` 开关与 `GET /v1/scripting`） | 本提交 |

| 34 | 7 | 执行者的裁定：P9 ③ 与 P9 ② 各有一处计划没写的做法。① `script_json` 把 `MaxSize::Bytes(n)` 转成 JSON 的数时用 `i64::try_from(n)`，读不出时取 `i64::MAX`：`max-size` 读成 `u64`，比 `i64::MAX` 大的数若照原样塞进 JSON 的数会变成负数。② `Engine::scripts()` 对一个 URL 的脚本在 `remote_scripts` 里找不到时交回空的 `path`、`local` 与 `available` 都假，不 panic：`register_scripts` 建代时就登记了每个 URL 的脚本，这一支走不到。 | 本提交 |
| 35 | 7 | 照实记（先红的情形）：五条新用例与改过的 `features_collections_stop_and_unknown_paths` 都先红在期望上，红的日志是 `red-task-7-api.log`（`the_scripting_switch_is_read_switched_and_kept` 与 `features_collections_stop_and_unknown_paths` 读到 `{"enabled": false}` 而期望 `true`，`scripting_lists_the_scripts_in_order` 得 `{"scripts": []}` 而期望四个名字，`scripting_never_shows_an_argument_or_a_token` 得空表而期望 `t` 与 `g`）与 `red-task-7-engine.log`（`the_scripting_switch_is_kept_in_state_json_and_restored` 红在 `on unless set`，`an_engine_lists_its_scripts` 红在名字交回空表）。实现之后 `an_engine_lists_its_scripts` 第一次跑红在用例自己排错的次序上（`paths` 按 `s`、`m`、`bad` 排，与脚本的次序不符），改成 `m`、`s`、`bad` 之后绿；只改用例，产品代码没有动。 | 本提交 |
| 36 | 7 | 门禁的次序与偶发：fmt 第一遍报的都是执行者自己写的代码的格式（`gate-task-7-fmt.log`，退出 1），`cargo fmt --all` 之后重跑写进 `gate-task-7-fmt-rerun.log`（退出 0）；clippy 与全量各跑一遍（`gate-task-7-clippy.log`、`gate-task-7.log`，退出 0，97 / 5680 / 0 / 33）。之后改了两处文档注释（`external_resources.rs` 里 `laid_modules` 与 `from_modules` 的注释各归各位、`scripting.rs` 的一处注释），照要提交的树重跑三步：`gate-task-7-final-fmt.log`（退出 0）、`gate-task-7-final-clippy.log`（退出 0）与 `gate-task-7-final.log`；最后一遍全量里 `rurge-api` 的 `--test api` 以 `STATUS_HEAP_CORRUPTION`（0xc0000374）退出，是这台开发机上登记过的偶发（`CLAUDE.md`「这台开发机」，来源是终端管控软件注入的钩子 DLL），单独重跑那一个二进制 103 条通过（`gate-task-7-final-api-rerun.log`），拼起来 96 + 1 = 97 个结果行、5577 + 103 = 5680 通过、0 失败、33 忽略。 | 本提交 |
| 37 | 7 | 修正第 1 轮。协调者的裁定：四处注释与代码不符，只改注释。① `the_scripting_switch_is_read_switched_and_kept` 的文档注释说开关由 `GET /v1/scripting` 读，读它的是 `GET /v1/features/scripting`（M2b 起还有运行器）；② `scripting_lists_the_scripts_in_order` 的文档注释说每项带着开关与 API 给的东西，答复里没有一样来自开关（设计第 10.2 节不按开关过滤，执行者在报告里问的那一条照此不改）；③ `crates/rurge-api/src/routes/misc.rs` 开头的注释 `which M2a keeps and no run yet` 不成句；④ `set_scripting` 的文档注释只说运行器从队列取出时看开关，设计第 9.3 节与运行器是提交时与取出时各看一次。产品代码、用例与断言都不动 | 本提交 |
| 38 | 7 | 协调者评审任务 7（`7ade12b`，执行者的第 34 ～ 36 行；修正第 1 轮 `78536ff`，第 37 行）。**核过的**：`7ade12b` 只改派工单列的十个代码文件（`crates/rurge-api/src/routes/features.rs`、`crates/rurge-api/src/routes/misc.rs`、`crates/rurge-api/tests/api.rs`、`crates/rurge-engine/src/engine.rs`、`crates/rurge-engine/src/external_resources.rs`、`crates/rurge-engine/src/lib.rs`、`crates/rurge-engine/src/runtime.rs`、新文件 `crates/rurge-engine/src/scripting.rs`、`crates/rurge-engine/tests/capture.rs`、`crates/rurge-engine/tests/external_resources.rs`）与计划，`Cargo.toml` 与 `Cargo.lock` 没有动；会话记录里先写骨架（UTC 06:19:29：`scripting_on` 交回 `false`、`set_scripting` 什么也不做、`scripts` 交回空的）与六条用例，06:21:52 ～ 06:22:49 跑红（`red-task-7-api.log`、`red-task-7-engine.log`，六条都红在期望上，与第 35 行相符），06:23:34 起才写实现；五条新用例与简报一致，`features_collections_stop_and_unknown_paths` 照 P11 改了三处；代码照 P9 ① ～ ④ 读过（任务 3 在 `runtime.rs` 加的两处 `#[allow(dead_code)]` 连同注释删了；`laid_modules` 提出来与 `from_modules` 共用；`available` 的两种判法；答复的键与简报一字不差，没有 `argument`；`restore_switches` 加了 `scripting`；`features.rs` 开头的注释改成六个开关都生效）；L9 照抄；全量门禁两遍：`gate-task-7.log`（改两处文档注释之前）97 个结果行、5680 通过、0 失败、33 忽略，照要提交的树重跑的 `gate-task-7-final.log` 里 `--test api` 以 `STATUS_HEAP_CORRUPTION` 退出、单独重跑 103 条通过（`gate-task-7-final-api-rerun.log`），拼起来同样是 97 / 5680 / 0 / 33，与 P1 ④ 的表相同（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；fmt 第一遍报执行者自己写的代码（`gate-task-7-fmt.log` 退出 1），重跑写进 `gate-task-7-fmt-rerun.log`、第一遍的留着；clippy 两遍都退出 0；执行者把 `an_engine_lists_its_scripts`（有 `wait_until`）单独循环了二十遍（`loop-task-7.log`，每遍 1 条通过、0.14 ～ 0.16 秒）；提交说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；`git diff --check` 没有输出；改过的文件索引都是 `i/lf`；带本机账户名的文件 26 个；协调者自己跑 fmt 检查退出 0、`scripting` 的六条用例通过。**修正第 1 轮（第 37 行）**：四处注释与代码不符（两条 API 用例的文档注释、`misc.rs` 开头不成句的一句、`set_scripting` 只说取出时看开关），只改注释。修正第 1 轮之后：`78536ff` 只改 `crates/rurge-api/tests/api.rs`、`crates/rurge-api/src/routes/misc.rs`、`crates/rurge-engine/src/engine.rs` 与计划（计划只多第 37 行，与协调者给的一字不差）；四处新文与派工单一字不差、原文都不在了；`git diff 7ade12b 78536ff -- crates` 的改动行去掉开头的符号与空白之后都以 `///` 或 `//!` 开头；fmt 与 clippy 退出 0（`fix1-task-7-fmt.log`、`fix1-task-7-clippy.log`），只改注释、没有跑用例；提交说明没有控制字符、弯引号与署名行；协调者自己跑 fmt 检查退出 0。**订正第 34 行**：①的做法（`i64::try_from(bytes)`，读不出取 `i64::MAX`）收下，理由写得不准："照原样塞进 JSON 的数会变成负数"不对，`serde_json` 的数能照原样放 `u64`；要落到 `i64`，是因为同一个 `match` 的另一支 `MaxSize::Unlimited` 答 `-1`、两支要同一种有符号的类型，会把比 `i64::MAX` 大的数绕成负数的是 `as i64`。**照实记下的**：顾虑 1（`ScriptStatus` 的 `Debug` 带着 `Script.span` 的本机路径，它不进 API 的答复）照执行者的做法不改；顾虑 2（`GET /v1/scripting` 不按开关过滤）：设计第 10.2 节列的是认下来的脚本，开关管的是跑不跑（第 9.3、10.1 节），不改，第 37 行②记了。**协调者的裁定**：① 接受任务 7。② 收下第 34 ～ 36 行，第 34 行①的理由由这一行订正。③ 下一步：任务 8（收尾文档） | 本提交 |
| 39 | 8 | 收尾文档（P10）：照协调者在派工单里给的新文改八份文件——`docs/api/phase5.md`（开头三处，与接在末尾的「M2a 脚本里不要引擎的部分」一节）、`docs/surge-compatibility-matrix.md`（开头一行，第 8 节脚本各行与 10.4 节两行的备注；状态标记与阶段一栏都不动，附录的重数照旧相符）、`docs/testing.md`（M2a 的过滤词与运行器的二十遍循环怎样跑）、`docs/requirements.md`（第 7 节阶段 5 多一行状态）、`docs/status.md`（新的「阶段 5 / M2a」一节）、`CLAUDE.md`「现在在哪里」阶段 5 一条的末尾、`README.md` 与 `README_en.md` 的当前状态一段与路线图第 6 条。新文由协调者写，先在模拟出的文档上跑过 P10 ⑧ 的检查；执行者照抄、不自己措辞，提交之后 `tools/m2a_t8_check.py post` 逐字节比对了这九个文件（八份加本计划）。只改文档，没有跑门禁（没有用例读这些文件）。 | 本提交 |
| 40 | 8 | 协调者评审任务 8（`2f9c4f0`，执行者的第 39 行）。**核过的**：`tools/m2a_t8_check.py post c3dae60 2f9c4f0` 是 `RESULT: OK`——九个文件（八份文档加本计划）都等于基线加上派工单的 48 步与第 39 行，没有派工单之外的文件，工作树里 CRLF 的七个文件 CR 数等于 LF 数，`docs/api/phase5.md` 与计划的 CR 是 0；`git diff --stat c3dae60 2f9c4f0` 只有这九个文件；`git diff --check` 没有输出；`curly.py`（对 `c3dae60`，也对 M2 的起点 `aaf97ea`；`docs/` 与根目录三份）与 `ctrl.py` 都是 0；兼容性清单的 `pipes.py` 输出与基线逐字节相同（那十三行是基线上就有的），API 参考、`docs/status.md` 与计划的输出都是空的；`count_matrix_file.py` 是 `APPENDIX MATCHES`；`added_words.py` 在九份新加的字里只找到 `docs/status.md` 的「协调的会话」「同一个会话」「以后的会话」（与它前面各节同一种写法）和第 39 行的「派工单」与小节名「现在在哪里」，没有相对的时间词；九个文件的索引都是 `i/lf`，工作树一栏 LF 两份、CRLF 七份；带本机账户名的文件 26 个；提交说明没有控制字符、弯引号与署名行。会话记录里每一步都是读一次 `task-8-edits.md` 再改一次；执行者报告里写的三处也对得上：第 5 步第一次改错，它用 `git checkout -- docs/api/phase5.md` 丢掉自己还没提交的改动、把这一个文件的行尾换回 LF、从第 1 步重做（派工规矩不许的 git 命令里没有这一种，丢掉的只是它自己在这个文件里的改动）；第 15 步漏过一次、比对时补上；第 48 步第一次把第 39 行接在第 38 行的同一行末尾，紧接着改成两行；为了逐步比对，它用 `m2a_t8_check.py dump` 在工作区里出了期望的文件，另写了两个只读的工具，都在工作区，仓库里没有多文件。**协调者的裁定**：① 接受任务 8，不进修正轮：新文是协调者写的，派出之前在模拟出的文档上跑过 P10 ⑧ 的检查，提交的九个文件与它逐字节相同。② 中途改错又回退的那几步没有留在提交里（`post` 比对的就是提交），不另记延后。③ M2a 至此做完（任务 0 ～ 8）；下一步：`main` 快进到这个提交，请项目所有者推送 `4d10dd4` 与其后的提交、回答总设计 Q1（M2b 要 rquickjs 的三个包，要从 crates.io 下载）；M2b 等 Q1，M3（HTTP、规则与 DNS 的挂接）的细化设计不等。 | 本提交 |

## 延后事项

| # | 事项 | 去向 |
| - | ---- | ---- |
| 1 | `STATUS_ACCESS_VIOLATION` 在这台开发机上第三次出现：任务 1 的第一遍全量门禁里 `rurge-engine` 的 `--test rewrite` 以 0xc0000005 退出，单独重跑 52 条通过（修正记录第 9 行）。前两次是阶段 3 / M1 计划延后第 12 行（`rurge-api` 的测试二进制）与阶段 4 / M1b 计划修正记录第 81 行（`--test http` 的循环），三次落在三个不同的测试二进制上，原因都没有查明；这台机器的应用程序日志里那段时间没有 Application Error（事件 1000），出错的模块查不到。要查的话，先让 Windows 错误报告给崩溃的测试二进制留下转储，那要改系统设置 | 项目所有者 |
| 2 | `crates/rurge/tests/cli.rs` 的 `run::remote_sources::a_whole_profile_runs_on_its_own_text_when_its_source_fails` 在任务 3 的第一遍全量门禁里失败一次：守护进程已经打出 `api on http://` 与 `rurge ` 两行（`up` 等的就是这两行），之后第一次 `api_call` 连 API 的端口得到 `ConnectionRefused`（os error 10061）；单独重跑它与整个 `cli` 二进制都通过，第二遍全量也通过（修正记录第 17 行）。症状与 M1a 计划延后第 2 行（阶段 3 / M4b 计划延后第 1 行）相同，是同一个测试模块里的另一条用例，所以原因多半在这个模块共用的东西（起守护进程、`up`、`api_call`）或守护进程一侧，不在某一条用例；任务 3 没有改 API、监听与重载。原因没有查明，查法同那一行：先让这个模块的用例在连接被拒时把守护进程的退出码与标准错误打出来 | 项目所有者（同 M1a 计划延后第 2 行） |
