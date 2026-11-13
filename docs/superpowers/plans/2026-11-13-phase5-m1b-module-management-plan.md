# 阶段 5 / M1b「模块的管理」实施计划

> **执行方式**：交给 Pi，由协调的会话逐个任务派工、逐个任务评审（M1 设计第 17 节；做法同 M1a）。
>
> - 协调的会话每个任务开一个 Pi 会话，交给它这个任务的全文与要用的接口（派工文件）。Pi 做完把报告写进派工文件指定的路径，在本地提交。
> - 协调者读改动、重跑门禁、评审。有问题回到同一个 Pi 会话修正，再评审；过了才派下一个任务。
> - 每个任务：先写失败的用例、看到红；再实现到绿；跑门禁；对照本任务的「判据」与「全局约束」逐条自查；最后提交（**只在本地，不推送**）。钉住现有行为的用例（任务里写明"不要求先红"的）可以一写就绿。**红的日志在实现之前跑出来**：不要实现之后再临时改坏代码补跑。
> - 与计划的出入记进末尾的「执行期修正记录」，**不改计划的正文**。
>
> **停点**：M1b 做完就是 M1 做完。之后停一次：把推送（`4d10dd4` 与其后的全部提交）与总设计 Q1（rquickjs 要从 crates.io 下载三个新包）一起交给项目所有者，等回答再开 M2。M1b 里有只在 CI 上编译的代码（Unix 上文件的权限，P4 ⑦），本机编译不到，照实记。

**目标**：FR-MOD-01 的管理一半、FR-MOD-02 阶段栏写 5 的那一半（API 与命令行）——M1 设计第 1 节第 5、6 条：

- 数据目录里的模块能装、能更新、能删；启用、停用与参数值写进 `modules.json`，之后重载（设计第 10.1、10.4、15 节）。
- API：`GET /v1/modules`（带 `modules`）、`GET /v1/modules/detail`、`POST /v1/modules`；rurge 专有的 `POST /v1/rurge/modules/{install,update,remove,arguments}`；更新之后立刻更新只有这个模块引用的外部资源（设计第 11、13 节）。
- 命令行 `rurge module list|show|enable|disable|install|update|remove|set|unset`（设计第 12 节）。
- 端到端：守护进程装一个回环上的模块、启用，它的 `[Rule]` 改变一个回环请求的去向（设计第 16 节末条）。
- 收尾：`docs/api/phase5.md`、兼容性清单 1.5 节、`docs/acceptance/phase5-manual.md`、`docs/testing.md`、`docs/status.md`、`CLAUDE.md`、两份 README（设计第 21 节）。

**架构**：

- 不加包、不加工作区边、不改任何 `Cargo.toml`（P2）。
- `rurge-config`：一个公开函数 `module::module_head`——下载到的文字作为模块叫什么、有没有节（任务 0，P3）。
- `rurge-engine`：M1a 的 `ModuleStore` 加写的一侧——`with_client`、`set_enabled`、`set_arguments`、`install`、`update`、`remove`，错误分两种（任务 0，P4）。
- `rurge-api`：`ApiContext` 多 `modules`；新文件 `routes/modules.rs`，七个端点：照手册的三个、rurge 专有的四个（任务 1、2，P5、P6；设计第 16、21 节写的"四个 Surge 端点""八个端点"多数了一个，手册的模块端点只有三个，订正设计）。
- `rurge`（可执行文件）：守护进程只建一个下载的客户端，给 `ProfileSources` 也给 `ModuleStore`（任务 1，P5 ⑨）；新文件 `cli/module.rs`；`ApiClient` 能按次给时限（任务 3，P7）。

**技术栈**：都已在 `Cargo.lock` 里。**不下载、不加新包，也不给任何 crate 加依赖边**。下载用 `rurge-net` 的 `HttpClient`；JSON 用各 crate 已有的 `serde_json`；命令行里的日期自己算（P7 ⑤），查询串的编码用 `url` 自带的 `form_urlencoded`。

**依据**：

- M1 细化设计（下面写"设计"指它）：`docs/superpowers/specs/2026-11-12-phase5-m1-modules-design.md`。
  - M1b 用到第 10 ～ 16、19、21 节。
  - **先读它第 22 节**：写 M1a、M1b 的计划与执行 M1a 时改的地方。
  - 设计与本计划的「计划期决定」不一致的，以计划为准。
- M1a 的计划 `docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md`：它的 P8（`modules.json` 的格式、读法、已安装模块的缺省名字）与「表后的原文」S1 ～ S4 是本计划写的一侧的前提；它的「执行期修正记录」里改了名字或做法的行，以那些行为准。
- 阶段 5 总设计 `docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md` 第 5 节（P5-D8 ～ D13）、第 2.2、2.3 节（收尾时改清单用）。
- `CLAUDE.md`「必须遵守的规矩」的凭据、下载到的文本、出站套接字三条。

## 全局约束

**依赖**

- **不改任何 `Cargo.toml`**。`Cargo.lock` 的 `[[package]]` 照旧 520 个，锁文件一个字不变。`cargo` 要下载任何东西就停下报告。
- 依赖方向不变：`rurge-config` 不依赖任何工作区 crate；`rurge-api` 只依赖 `rurge-engine` 与 `rurge-config`（`ModuleStore` 在 `rurge-engine` 里）。
- `unsafe_code`：不加放开的函数，`crates/rurge-platform/tests/unsafe_functions.rs` 的 `LISTED` 仍是 23 项。
- `crates/rurge/tests/sockets.rs` 的 `LISTED` 仍是 26 行：模块用守护进程已有的那个下载客户端（`resource_client_with` 建的），生产代码里不新调 `resource_client(`、不建套接字、不问解析库。用例里用 `resource_client()` 不在扫描之内（`tests/` 下的文件整个跳过）。

**缺省的 `cargo test` 不碰系统、不离开回环**

- 不建网卡，不改系统的任何设置；不执行 `netsh`、`route`、`ipconfig`、`ip`、`resolvectl`、`networksetup`。
- 下载只对回环上的 `TestServer`（`rurge_net::testing`）；"连不上的地方"用 `rurge_net::testing::closed_tcp_port()` 取的回环端口。URL 只写 `http://127.0.0.1:<端口>/…`，不写主机名。
- 数据目录、Profile 与模块文件都在用例自己的临时目录里；起 `rurge` 的用例经 `rurge_command()` / `rurge_process()` 与所在 `mod` 已有的帮手，都给 `--data-dir`；在线的守护进程把 GeoIP 的两个地址指到回环（照 `mod remote_sources` 的 `Sources`）。

**测试的约定**

`CLAUDE.md`「测试约定」整节适用。与本计划直接相关的：

- 等待都有时限；对守护进程做事之前先等它说准备好了。"断言什么都没发生"的等待是仅有允许的固定等待，注释写它等的是什么、余量多大。
- **测试用的模块为测试而写**（总设计 P5-D25）：不抄社区的模块。
- 新写的、带等待的用例（任务 2 的资源更新、任务 3、4 的守护进程用例）提交前单独循环跑二十次以上，次数与结果写进报告。
- 凭据的标记统一用 `S3CR3T`：用例断言它不出现在答复、错误文本、命令行的输出里。
- **内联的测试模块放在文件的末尾**：`crates/rurge/tests/sockets.rs` 读生产代码，读到第一个 `#[cfg(test)] mod … {` 为止。

**门禁与这台开发机**（每个任务末尾一次；说"通过"之前必跑）

- 门禁：`cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test -j 4 --workspace --no-fail-fast`。
- 本机 msvc 工具链没有 rustfmt。跑 `cargo fmt` 之前让环境变量 `RUSTFMT` 指向 gnu 工具链里同版本的 rustfmt：用户目录下的 `.rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\rustfmt.exe`。不要为此安装或升级工具链。
- **门禁的日志用重定向写、再追加退出码，不用 `Tee-Object`**；单独重跑的结果也写进日志再引，引之前先看它在、看它写的是什么。
- 聚焦地跑用例也经整个工作区：
  - 库的单元测试：`cargo test -j 4 --workspace --lib -- <过滤词>`（如 `modules::`、`module::read`、`routes::modules`）；
  - 可执行文件的单元测试（`crates/rurge` 只有可执行文件，没有库）：`cargo test -j 4 --workspace --bins -- <过滤词>`（如 `api_client`、`cli::module`）；
  - 集成测试：`cargo test -j 4 --workspace --test <名字> -- <过滤词>`（如 `--test api -- module`、`--test cli -- modules::`）。
- **不用 `-p`**：它另编一份依赖，`target/` 涨得很快，写满过 D: 盘。**也不用 `--release`**。
- 跑全量之前 `df -h /d`：剩余不足约 15 GiB 就停下报告。
- 测试二进制以 `STATUS_HEAP_CORRUPTION`（本机管控软件注入的钩子 DLL）或 `STATUS_ACCESS_VIOLATION` 退出：单独重跑那一个二进制，报告里写明。
- `cli` 的用例偶发 `give_up` 20 秒超时：单独重跑 `cli`，把标准错误原样抄进报告。
- rustc 在增量编译里报内部编译器错误：删掉出错的那个目标在 `target/debug/incremental/` 下的目录再编。
- 门禁停在一个测试二进制上、久久没有新的输出：先看系统日志（System，来源 `Application Popup`，事件 26）有没有「损坏的映像」那一条（`CLAUDE.md`「这台开发机」）。
- 结果照实记：本机的全量运行是"一台机器上的一次运行，不是 CI"；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里，要说出来；`#[cfg(unix)]` 的代码与用例本机编译不到，要说出来。

**仓库的规矩**（`CLAUDE.md`「必须遵守的规矩」整节适用；与本计划直接相关的）

- **凭据**：
  - 参数的值当凭据（总设计 P5-D11，设计第 14 节）：不进 API 的答复、错误文本、`Debug`、rurge 的日志与 `rurge module` 的输出；只在 `modules.json` 里。
  - 安装用的 URL 整个当作凭据（同托管配置的链接）：只在 `modules.json` 里；错误文本、日志与输出里最多到 `rurge_config::remote::origin(&url)`（`scheme://host[:port]/…`）。
  - 错误文本从不引请求的正文、下载到的文字与 `modules.json` 的内容。模块名与参数名可以引（它们不是值）。
- **下载到的文本**：装下的模块是下载到的文本，载入时它的行是 `ModuleKind::Installed`，`Reach::Nowhere`（M1a 已做）；M1b 不改这一点，也不让任何端点把下载到的文字当本机路径或程序用。
- **出站套接字只有一处建法**：见上面「依赖」的 `sockets.rs` 一条。
- **日志的分级**：M1b 不加新的日志行；要加的话停下来问。
- 文档与报告用写文件 / 改文件的工具改。**永远不要用把一个文件的内容经管道写回同一个文件的命令**（2026-10-27 这样写满过 D: 盘）。
- 计划末尾两张表里已写下的行不改写、不删除。追加新行时**不要把已有的行当成锚点替换掉**。

**写法**

- 注释、错误文本与命令行的输出用英文，照所在文件的写法：文档注释写"为什么"与前提，句子完整。注释里提到设计或计划，写 `phase 5 M1 design 10.4`、`the phase 5 / M1b plan's P4`。
- 错误文本与输出照「表后的原文」**一字不改**：小写开头、不带句号。
- 提交说明照 `git log` 的样子写，标题用中文：`feat(engine): …`、`feat(api): …`、`feat(cli): …`、`test(cli): …`、`docs: …`。正文说做了什么、改了哪些现有用例的期望、为什么。Pi 的提交不带署名行。
- 只在本地提交：不 `push`、不 `pull`、不 `fetch` 远端、不 `amend`、不改写历史。

**不做的事**

- 只运行本仓库构建出来的二进制与 Pi 自己。不下载、不安装任何东西。不手动跑 `rurge run`、`rurge dns lookup`；`rurge service` 只用 `--dry-run`。
- 不做设计第 1 节「不做」一栏的事：Dashboard 的模块页、`profile diff`、守护进程不在时用命令行管理模块、`rule match` 报规则出自哪个模块、内部模块、`[Script]` 生效。
- 不改 M1a 读与叠加的做法（`module/read.rs` 除 P3 的一个函数与它要的一处抽取、`overlay.rs`、`load.rs`、`effective.rs`）；不改 `ModuleStore::read` 的结果。

**计划没有写到、要做决定的地方**

- 能按设计与总设计的原则定的：自己定，记进修正记录，写"执行者的裁定"。
- 要停下来列出、交给协调者的：去向写着"项目所有者"的（设计第 19 节）；会改变 M1-D1 ～ D24 或本计划 P1 ～ P10 的。
- 现有用例变红：P10 的表点了名的，照计划改，在提交说明里说；没点名的，停下来，记进修正记录，不顺手改期望值。

## 评审要点

设计没写透、而最可能咬到使用者的几种输入，与负责它们的任务和用例：

1. **装模块的 URL 带着令牌**（`…/m.sgmodule?token=…`、`https://user:pass@…`；社区模块的订阅链接常这样）。
   - 期望：URL 只存在 `modules.json` 里（Unix 上只属主可读）；装、更新的答复、错误文本、`/v1/modules`、`rurge module list` / `show` 的输出里都没有令牌，最多到 `origin`；没有 `#!name` 时名字不取查询串。
   - 用例（任务 0、2、3）：`a_download_error_names_only_the_origin`、`an_install_url_with_a_token_never_comes_back`、`module_list_and_show_never_print_a_value`。
2. **下载到的不是模块**：登录页（200 的 HTML）、404、超过 4 MiB、不是 UTF-8、HTTPS 跳到 HTTP。
   - 期望：不装、什么也不写（`modules.json` 与 `modules/` 照旧），答 400，说出是哪一种；已经装着的那一份在更新失败时不动。
   - 用例（任务 0、2）：`a_download_that_is_not_a_module_is_not_kept`、`a_failed_update_keeps_the_module_it_had`、`install_refuses_what_is_not_a_module_and_keeps_nothing`。
3. **`modules.json` 坏了**（手改坏了、别的版本写的），而守护进程在跑。
   - 期望：改状态的请求都失败、答 500，说出原因与 `fix or remove modules.json`，文件的字节不动、不另存 `.broken`；读的一侧照 M1a 给 `W0043`。
   - 用例（任务 0、2）：`a_broken_state_is_not_written_over`、`a_broken_state_answers_500_and_is_left_as_it_is`。
4. **两个改状态的请求同时到**（Dashboard 与命令行，或两次 `enable`）。
   - 期望：一个接一个"读、改、写"，后写的不丢掉前一个改的别的字段；同一个字段后写的胜。
   - 用例（任务 0）：`writes_one_after_another_keep_each_others_changes`。
5. **Profile 自己有错误时管理模块**（重载失败，正在用的配置还是旧的）。
   - 期望：状态照样写下；答复里的 `reload` 是 `ok: false`，命令行打出重载失败那一行、退出码 1；刚装上、没有出现在列表里的模块照样能按名字更新、删除（名字从数据目录里的文件读，不从上一次载入）。
   - 用例（任务 0、3）：`update_and_remove_find_the_module_by_the_name_its_file_gives`、`module_commands_print_a_failed_reload_and_exit_1`。

---

## 文件结构

| 文件 | 任务 | 职责 |
| --- | --- | --- |
| `crates/rurge-config/src/module/{read.rs,mod.rs}` | 0 | `module_head` 与 `ModuleHead` |
| `crates/rurge-engine/src/modules.rs` | 0 | `ModuleStore` 写的一侧、`Installed`、`ModuleError` |
| `crates/rurge-api/src/{lib.rs,routes/mod.rs,routes/modules.rs,routes/misc.rs,routes/profiles.rs}`；`crates/rurge-api/tests/api.rs`；`crates/rurge/src/cli/run.rs` | 1 | `ApiContext::modules`；`GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules`；守护进程的接线 |
| `crates/rurge-api/src/routes/{modules.rs,resources.rs}`；`crates/rurge-api/tests/api.rs` | 2 | 四个 rurge 专有的端点；更新之后的资源 |
| `crates/rurge/src/{main.rs,cli/mod.rs,cli/module.rs,cli/api_client.rs,cli/control.rs}`；`crates/rurge/tests/cli.rs` | 3 | `rurge module …` |
| `crates/rurge/tests/cli.rs`；`docs/api/phase5.md`（新） | 4 | 端到端；API 参考 |
| `docs/surge-compatibility-matrix.md`、`docs/acceptance/phase5-manual.md`（新）、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md`、`docs/README.md` | 5 | 收尾 |

模块的名字与拆法可以照实际调整，调了记进修正记录。

---

## Task 0：开工前核对与 `ModuleStore` 写的一侧

**做什么**：

1. **核对**（P1）：对着开工时的 `HEAD` 核对本计划引的名字、签名、行号与数，把对不上的逐条记进「执行期修正记录」（写"核对"），**单独提交一次**（`docs: 阶段 5 / M1b 任务 0：开工前核对（修正记录第 1 ～ N 行）`），再写代码。核对之前先跑一遍全量门禁，结果是 M1b 的基线，写进报告与第一行记录。
2. **`rurge-config`**：`module_head`（P3）。
3. **`rurge-engine`**：`ModuleStore` 写的一侧（P4）。

**接口**：

```rust
// crates/rurge-config/src/module/read.rs; `pub use read::{module_head, ModuleHead};` in module/mod.rs
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleHead {
    /// Its `#!name`, or the fallback name when it has none: the name a load
    /// gives it.
    pub name: String,
    /// It has at least one section header.
    pub has_section: bool,
}

/// Reads `bytes` the way a load reads a module file, substituting nothing
/// (phase 5 M1 design 10.3, 10.4). `Err`, which quotes nothing of the text,
/// when a load could not read it either: larger than 4 MiB, or not UTF-8.
pub fn module_head(bytes: &[u8], fallback_name: &str) -> Result<ModuleHead, String>;

// crates/rurge-engine/src/modules.rs
/// How long one download of a module may take (phase 5 M1 design 10.4).
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

pub struct ModuleStore {
    data_dir: PathBuf,
    /// The daemon's download client; `None` for whoever only reads, and for a
    /// daemon run with `--no-network`.
    client: Option<Arc<HttpClient>>,
    /// Each change reads, changes and writes the state while holding it.
    write: tokio::sync::Mutex<()>,
}

/// Shows the data directory and whether there is a client.
impl fmt::Debug for ModuleStore { /* … */ }

impl ModuleStore {
    /// M1a: reads only.
    pub fn new(data_dir: PathBuf) -> Arc<ModuleStore>;
    pub fn with_client(data_dir: PathBuf, client: Arc<HttpClient>) -> Arc<ModuleStore>;
    /// Sets the stored `enabled` of each name; the arguments stay.
    pub async fn set_enabled(&self, changes: &BTreeMap<String, bool>) -> Result<(), ModuleError>;
    /// Stores (`Some`) or forgets (`None`) values of one module's arguments.
    pub async fn set_arguments(
        &self,
        name: &str,
        changes: &BTreeMap<String, Option<String>>,
    ) -> Result<(), ModuleError>;
    /// Downloads a module and keeps it; the same URL again is an update.
    pub async fn install(&self, url: &str) -> Result<Installed, ModuleError>;
    /// Downloads an installed module again from the URL it was installed from.
    pub async fn update(&self, name: &str) -> Result<Installed, ModuleError>;
    /// Forgets an installed module: its file, its entry and, unless
    /// `keep_setting`, the setting of its name.
    pub async fn remove(&self, name: &str, keep_setting: bool) -> Result<(), ModuleError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The name the module has now: `#!name`, or the fallback of its URL.
    pub name: String,
    pub key: String,
    /// The URL was installed already: this was an update.
    pub replaced: bool,
}

/// Why a change was not made. Each says it in a sentence that quotes no
/// value, no URL past its origin and nothing of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleError {
    /// What was asked cannot be done: the URL, the download, the text, the
    /// name (the API answers 400).
    Refused(String),
    /// The state in the data directory cannot be read or written (500).
    State(String),
}
// `Display` is the sentence; `std::error::Error`.
```

**用例**（每条先红；文字照「表后的原文」）：

- `crates/rurge-config/src/module/read.rs` 的测试模块：`the_head_of_a_downloaded_module`——
  - `#!name=Router` 的 → 名字 `Router`、`has_section` 为真；`#!name=` 空的、没有 `#!name` 的 → 缺省名字；第一节之后的 `#!name=X` 不算（同 `header_of`）；
  - 带 BOM、CRLF 的读法同 LF；
  - 一节也没有（只有头、或是一段 HTML）→ `Ok`，名字照常，`has_section` 为假；不是 UTF-8 → M5；`MAX_MODULE_BYTES + 1` 个字节 → M11；
  - 同一段文字交给 `read_text`（M1a）与 `module_head` 得到的名字相同（有 `#!name`、没有 `#!name` 两种）。
- `crates/rurge-engine/src/modules.rs` 的测试模块（数据目录是临时目录；下载对回环上的 `TestServer`，客户端是 `rurge_engine::stack::resource_client()`）：
  1. `the_first_write_makes_the_state_file`：没有 `modules.json` 时 `set_enabled({"m": true})` → 文件在，读回来是第 1 版、`m` 启用、参数为空；`ModuleStore::read` 读得出它。
  2. `set_enabled_keeps_the_arguments_and_the_installed_modules`：已有的参数值与 `installed` 的项照旧。
  3. `set_arguments_sets_and_removes_values`：`Some` 存、`None` 删；没有这一项的名字新建一项（不启用）。
  4. `a_broken_state_is_not_written_over`：`modules.json` 是 `{"version": 1, "modules": {"S3CR3T": tru}}` → 每一种改法都是 `State`，以 M8 的前半开头、不含 `S3CR3T`；文件的字节不变，目录里没有多出文件。
  5. `install_keeps_the_text_and_registers_the_url`：`TestServer` 给 `#!name=Router` 的模块 → `Installed { name: "Router", replaced: false, .. }`；`modules/<key>.sgmodule` 的字节同下载到的；`installed[key]` 的 `url` 是原样的 URL，`installedAt` 与 `updatedAt` 相同且不为 0；`modules` 里没有 `Router` 的项（新装的不启用）。
  6. `install_names_a_module_without_a_name_from_its_url`：URL 的最后一段是 `Router%20One.sgmodule` → `Router One`；是 `sub?token=S3CR3T` → `module-<key 的前 8 位>`。
  7. `installing_the_same_url_again_is_an_update`：第二次 → `replaced: true`，文件换成新的文字，`installedAt` 不变。
  8. `a_download_that_is_not_a_module_is_not_kept`（每一种之后数据目录照旧：没有 `modules.json`、没有 `modules/`）：
     - 200 的一段 HTML（没有节头）→ M6；
     - 404 → M4，原因 `http status 404`；
     - 正文 `MAX_MODULE_BYTES + 1` 个字节 → M4，原因 M12；
     - 不是 UTF-8 → M5；
     - `ftp://127.0.0.1/m.sgmodule` → M2；`not a url` → M1。
  9. `a_download_error_names_only_the_origin`：`http://127.0.0.1:<关着的端口>/m.sgmodule?token=S3CR3T` → M4，以 `the download from http://127.0.0.1:<端口>/… failed: ` 开头，不含 `S3CR3T`、`m.sgmodule`。
  10. `a_store_without_a_client_downloads_nothing`：`ModuleStore::new` 的 `install` 与 `update` → M3；没有发出任何请求。
  11. `update_downloads_again_from_the_stored_url`：`TestServer` 换了文字（`#!name` 也换成 `Router 2`）→ `Installed { name: "Router 2", replaced: true, .. }`，文件是新的，`updatedAt` 不小于原来的。
  12. `a_failed_update_keeps_the_module_it_had`：之后那个 URL 答 404 → `update` 是 M4，文件的字节与 `installed` 的项都照旧。
  13. `update_and_remove_find_the_module_by_the_name_its_file_gives`：
      - 装两个（`#!name=A` 与没有 `#!name`、URL 的最后一段是 `b.sgmodule` 的）；`modules.json` 之外不靠任何上一次载入；
      - `update("b")` 与 `remove("A", false)` 都找得到；`remove("nope", false)` → M7；
      - 同名的两个已安装模块：找的是键的次序里第一个（同 M1a 载入时谁算数）。
  14. `remove_deletes_the_file_the_entry_and_the_setting`：`keep_setting = false` 时三样都没了；`true` 时 `modules` 里这个名字的项（启用与参数）照旧。
  15. `writes_one_after_another_keep_each_others_changes`：同时（`tokio::join!`）跑两个五十次的循环，每一次改一样新的东西——一个对 `A` 逐个 `set_arguments`（`a0` ～ `a49`，各一个值），一个逐个 `set_enabled`（`B0` ～ `B49`，各启用）→ 最后 `A` 的五十个参数与五十个启用的名字都在。每一次写的都是别的写没有碰过的东西，所以丢掉的任何一次都留在结果里；同一样东西每次写同一个值的写法看不出丢失（之后的一次又写回来）。
  16. `#[cfg(unix)] the_files_are_private_on_unix`：装一个之后 `modules.json` 与 `modules/<key>.sgmodule` 的权限是 `0o600`，`modules/` 是 `0o700`；临时文件预先留着 `0o644` 时改名过去的也是 `0o600`。照 `crates/rurge-dns/src/fakeip/file.rs` 第 280 ～ 296 行的写法。**本机编译不到、只在 CI 上编译运行**，报告里照实写。

**判据**：

- 上面的用例绿（本机 16 条里的 15 条，第 16 条在 Windows 上不编译）；新的用例里下载的都是回环。
- `git grep -n 'resource_client(' crates/*/src` 的结果同开工时；`sockets.rs` 照旧绿。
- `ModuleStore::read` 的用例（M1a 任务 5 的七条）不改一个字照旧绿。
- 门禁过，结果行数同基线，通过的数比基线多 16（本机）。

**提交**：先是核对的 `docs:` 提交；之后 `feat(engine): 模块的状态能写，能从 URL 装、更新与删除`。

---

## Task 1：查与启用，守护进程的接线

**做什么**（设计第 11.1 ～ 11.3 节，P5）：

1. **`rurge-api`**：
   - `ApiContext` 与 `Shared` 多 `modules: Option<Arc<ModuleStore>>`（P5 ①）。
   - 新文件 `routes/modules.rs`：`list`、`detail`、`set_enabled` 三个处理函数；`routes/mod.rs` 里 `pub mod modules;`；`lib.rs` 的路由（P5 ②）；删掉 `routes/misc.rs` 的 `modules`。
   - `routes/profiles.rs`：`impl From<ReloadReport> for ReloadJson`，`reload` 改用它（P5 ⑧）。
2. **守护进程**（`crates/rurge/src/cli/run.rs`，P5 ⑨）：下载的客户端只建一个，给 `ProfileSources` 也给 `ModuleStore`；`opts.modules` 与 `ApiContext::modules` 都是这个 store。
3. **`crates/rurge-api/tests/api.rs` 的夹具**（P5 ⑩）。

**接口**：

```rust
// crates/rurge-api/src/lib.rs
pub struct ApiContext {
    // … the four fields as before …
    /// The modules of the data directory, which the module endpoints change.
    /// `None` for a daemon that keeps none: those endpoints answer 501.
    pub modules: Option<Arc<ModuleStore>>,
}

// crates/rurge-api/src/routes/modules.rs
pub async fn list(State(app): State<App>) -> Json<Value>;
pub async fn detail(
    State(app): State<App>,
    q: Result<Query<DetailQuery>, QueryRejection>,
) -> ApiResult<Json<Value>>;
pub async fn set_enabled(
    State(app): State<App>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<ReloadJson>>;

#[derive(Deserialize)]
pub struct DetailQuery {
    pub name: String,
    pub sensitive: Option<u8>,
}
```

**用例**（`crates/rurge-api/tests/api.rs`；每条先红；改字面量的照 P10）：

- `modules_lists_what_the_load_found`：`seed` 在数据目录（就是 `t.conf` 的目录）里写两个本地模块与 `modules.json`——
  - `a.sgmodule`：`#!name=A`、`#!desc=first`、`#!version=1.2`、`#!arguments=token`，`[Rule]` 一行 `DOMAIN,{{{token}}}.test,REJECT`，启用，存的值 `S3CR3T`；
  - `b.sgmodule`：没有 `#!name`，`[General]` 一行，不启用。
  - 断言：`enabled == ["A"]`，`available == ["A", "b"]`；`modules` 两项、次序同 `Config::modules`；`A` 那一项逐键照 P5 ③ 的形状（`type` 是 `local`，`path` 是文件的路径，`description` 是 `first`，`category` 是 `null`，`header` 有 `arguments`、`desc`、`name`、`version` 四个键，`arguments` 是 `["token"]`，`updated-at` 是数，`sections` 是 `{"Rule": 1}`，没有 `load-error` 键）；整个答复的文字里没有 `S3CR3T`。
- `modules_list_a_load_error`：一个启用的 `#!system=ios` 的模块 → 它那一项有 `load-error: "for ios only"`、没有 `sections` 键。
- `module_detail_gives_the_text_redacted_unless_sensitive`：模块文件里另有一节 `[Proxy]`，一行 `Locked = trojan, 1.2.3.4, 443, password=S3CR3T`（这一节不叠，只为脱敏）→ `detail?name=A` 的 `text` 里是 `password=***`、没有 `S3CR3T`，其余各键同 `list` 里那一项；`&sensitive=1` 时 `text` 是文件的原文。
- `module_detail_of_an_unknown_name_is_404`：`detail?name=nope` → 404，`{"error": "no module is named `nope`"}`；没有 `name` → 400。
- `post_modules_writes_the_settings_and_reloads`：`{"A": false, "b": true}` → 200，答复是 `FakeControl` 那一份重载的结果（同 `/v1/profiles/reload` 的形状）；`reloads` 是 1；`modules.json` 里 `A` 不启用、存的值 `S3CR3T` 照旧，`b` 启用。
- `post_modules_refuses_a_name_it_does_not_list_or_a_value_that_is_not_a_boolean`：`{"nope": true}` → A2；`{"A": "yes"}`、`{}`、`[]`、不是 JSON → A1；每一次之后 `modules.json` 的字节不变、`reloads` 是 0。
- `module_changes_need_a_store`：`serve_apart` 起的、`modules: None` 的服务器上 `POST /v1/modules` → 501，A9；`GET /v1/modules` 照常答。

**判据**：上面的用例绿；`features_collections_stop_and_unknown_paths` 照 P10 改过、绿；`git grep -n 'misc::modules' crates` 是空的；门禁过，通过的数比任务 0 多 7。

**提交**：`feat(api): 模块的列表、详情与启用`。

---

## Task 2：rurge 专有的四个端点与更新之后的资源

**做什么**（设计第 11.4、13 节，P6）：`routes/modules.rs` 加 `install`、`update`、`remove`、`arguments`，路由 `POST /v1/rurge/modules/{install,update,remove,arguments}`；更新（与重装同一个 URL）之后在后台更新只有这个模块引用的外部资源（P6 ⑦）；`routes/resources.rs` 的 `UPDATE_LIMIT` 改 `pub(crate)`。

**接口**：

```rust
// crates/rurge-api/src/routes/modules.rs
pub async fn install(State(app): State<App>, body: Result<Bytes, BytesRejection>) -> ApiResult<Json<Value>>;
pub async fn update(State(app): State<App>, body: Result<Bytes, BytesRejection>) -> ApiResult<Json<Value>>;
pub async fn remove(State(app): State<App>, body: Result<Bytes, BytesRejection>) -> ApiResult<Json<Value>>;
pub async fn arguments(State(app): State<App>, body: Result<Bytes, BytesRejection>) -> ApiResult<Json<Value>>;

/// The longest value of an argument the endpoint keeps (phase 5 M1 design 11.4).
pub const MAX_ARGUMENT_BYTES: usize = 4096;
```

**用例**（`crates/rurge-api/tests/api.rs`；每条先红）：

- `install_downloads_the_module_and_reloads`：`TestServer` 给 `#!name=Router` 的模块 → 200，`{"name": "Router", "reload": {…}}`；`reloads` 是 1；`modules/<key>.sgmodule` 在、`modules.json` 有这一项、`Router` 没有启用。
- `install_refuses_what_is_not_a_module_and_keeps_nothing`：404 → 400，M4；没有节头的 HTML → 400，M6；`{"url": 1}`、`{}`、不是 JSON → 400，A3；之后数据目录里没有 `modules.json`、没有 `modules/`，`reloads` 是 0。
- `an_install_url_with_a_token_never_comes_back`：
  - `…/m.sgmodule?token=S3CR3T` 答 404 时，错误里没有 `S3CR3T`；
  - 答模块时（没有 `#!name`），答复、之后的 `GET /v1/modules` 的文字里都没有 `S3CR3T`；`modules.json` 里有（它是唯一存它的地方）。
- `update_and_remove_go_by_the_name`：装了之后 `TestServer` 换了文字 → `update` 答 `{"name": …, "reload": …}`，文件是新的；`remove` 答 `{"reload": …}`，文件与两项都没了；名字不是已安装的模块 → 400，M7；`{"name": 1}` → 400，A4；`reloads` 只在成功时加一。
- `remove_keeps_the_setting_another_module_of_the_name_uses`：数据目录里一个启用的本地模块 `#!name=Router`，再装一个同名的 → `remove` 之后 `modules.json` 里 `Router` 的项照旧（P6 ④）。
- `arguments_are_set_and_unset_by_name`：本地模块 `#!arguments=a,b` → `{"name": "A", "arguments": {"a": "S3CR3T"}}` → 200 `{"reload": …}`，`modules.json` 有值，答复里没有 `S3CR3T`；`{"a": null}` → 值没了。
- `arguments_refuse_what_the_module_does_not_declare_or_cannot_keep`（每一次 400、什么也不写、`reloads` 是 0、错误里没有值）：没有声明的 `c` → A6；值里有 `\n`、有 `\r` → A7；4097 个字节的值 → A8（4096 个的照收）；`{"name": "A"}`、`{"name": "A", "arguments": {}}`、`{"name": "A", "arguments": {"a": 1}}` → A5；不在列表里的模块名 → A2。
- `a_broken_state_answers_500_and_is_left_as_it_is`：数据目录里一个本地模块 `#!name=A`、`#!arguments=a`，坏的 `modules.json`（同任务 0 第 4 条）→ `POST /v1/modules` 的 `{"A": true}`、`arguments` 的 `{"name": "A", "arguments": {"a": "x"}}`、`remove` 的 `{"name": "A"}` 都是 500，错误以 `the module state cannot be read: ` 开头、不含 `S3CR3T`；文件的字节不变，`reloads` 是 0。（状态读不了时 M1a 照样列出本地模块，所以 `A` 过得了名字的检查，错在写的那一步。）
- `an_update_refreshes_the_resources_only_the_module_uses`（P6 ⑦）：
  - 照 `api_online` 起一个会下载的引擎；`seed` 写一个已安装、启用的模块（它的 URL 指向 `TestServer`，`modules/<key>.sgmodule` 与 `modules.json` 预先写好，键照 `resource_key(&ResourceSource::Url(..))` 算），`[Rule]` 有两条 `RULE-SET`：`/only.list`（只有模块引用）与 `/both.list`（Profile 的 `[Rule]` 也引用）；
  - 等两份都下载过一次之后 `update` → 有界地等（至多 10 秒）`/only.list` 的请求数加一；之后固定等 1 秒（注释：等的是 `/both.list` 不会被更新，余量是本机一次回环下载的百倍以上），`/both.list` 的请求数照旧。

**判据**：上面的用例绿；`an_update_refreshes_the_resources_only_the_module_uses` 单独循环跑二十次以上；做一次改坏验证——临时去掉 P6 ⑦ 的那一段，这条用例变红（只影响回环上的 `TestServer`），改回来；门禁过，通过的数比任务 1 多 9。

**提交**：`feat(api): 装、更新、删除模块与设参数的四个端点`。

---

## Task 3：`rurge module …`

**做什么**（设计第 12 节，P7）：

1. `crates/rurge/src/cli/api_client.rs`：按次给的时限（P7 ①）。
2. `crates/rurge/src/cli/control.rs`：`client`、`expect_2xx`、`block_on` 改 `pub(crate)`；`reload` 打印结果的两行抽成 `print_reload`，`rurge reload` 的输出一个字不变（P7 ②）。
3. 新文件 `crates/rurge/src/cli/module.rs`：参数、九个子命令与 `run`（P7 ③ ～ ⑦）；`cli/mod.rs` 按字母序加 `pub mod module;`（在 `mitm` 与 `network` 之间）；`main.rs` 的 `Command` 在 `Mitm` 之后加 `Module`，派发照旧写法。

**接口**：

```rust
// crates/rurge/src/cli/api_client.rs
pub enum ClientError {
    Unreachable(String),
    /// No answer within the time the call was given.
    Timeout(Duration),
    BadBody(String),
    BodyLost { status: u16 },
}
// `Timeout(limit)` displays as "timed out after {limit.as_secs()} s".

impl ApiClient {
    /// `get` and `post` wait `TIMEOUT` (5 s) as before.
    pub async fn get(&self, path: &str) -> Result<(u16, Value), ClientError>;
    pub async fn post(&self, path: &str, body: Value) -> Result<(u16, Value), ClientError>;
    /// `post` that waits `limit` instead.
    pub async fn post_within(
        &self,
        path: &str,
        body: Value,
        limit: Duration,
    ) -> Result<(u16, Value), ClientError>;
}

// crates/rurge/src/cli/control.rs
/// Prints what a reload answered (`ReloadJson`) and gives the exit code:
/// the line of `rurge reload` when it is `ok`, and when it is not, the line
/// of `rurge reload` or, `after_change`, the one that says the change is
/// saved (phase 5 M1 design 12).
pub(crate) fn print_reload(reload: &Value, after_change: bool) -> ExitCode;

// crates/rurge/src/cli/module.rs
/// How long `install` and `update` wait for the daemon: a download of up to
/// 30 s and a reload (phase 5 M1 design 12).
pub const LONG_CALL: Duration = Duration::from_secs(60);

#[derive(Args)]
pub struct ModuleArgs {
    #[command(subcommand)]
    pub command: ModuleCommand,
}

#[derive(Subcommand)]
pub enum ModuleCommand {
    List(ListArgs),
    Show(ShowArgs),
    Enable(NamesArgs),
    Disable(NamesArgs),
    Install(InstallArgs),
    Update(NameArgs),
    Remove(NameArgs),
    Set(SetArgs),
    Unset(UnsetArgs),
}

// Each of these has `#[command(flatten)] pub control: ControlArgs` first.
pub struct ListArgs { /* control */ }
pub struct ShowArgs { /* control */ pub name: String, #[arg(long)] pub sensitive: bool }
pub struct NamesArgs { /* control */ #[arg(required = true)] pub names: Vec<String> }
pub struct NameArgs { /* control */ pub name: String }
pub struct InstallArgs { /* control */ pub url: String }
pub struct SetArgs { /* control */ pub name: String, #[arg(required = true)] pub values: Vec<String> }
pub struct UnsetArgs { /* control */ pub name: String, #[arg(required = true)] pub arguments: Vec<String> }

pub fn run(args: ModuleArgs) -> anyhow::Result<ExitCode>;

/// `secs` after the Unix epoch as `YYYY-MM-DD HH:MM:SS UTC` (P7 ⑤).
fn utc(secs: u64) -> String;
/// `text` with each control character other than the tab written the way
/// `char::escape_default` writes it (P7 ⑥).
fn shown(text: &str) -> String;
/// An item of `set`: the argument and the value, split at the first `=`.
/// The error is C6 and quotes nothing of the item.
fn argument_value(item: &str) -> Result<(String, String), String>;
```

**用例**（每条先红；输出照「表后的原文」三）：

- `crates/rurge/src/cli/api_client.rs` 的测试模块：
  - `errors_name_the_failed_phase` 照 P10 改（`ClientError::Timeout(TIMEOUT)` → `timed out after 5 s`）。
  - `a_call_waits_as_long_as_it_is_given`（`#[tokio::test]`）：回环上一个收下连接、一直不答的监听器；`post_within(…, 1 秒)` 在 1 ～ 4 秒之间答 `Timeout`，显示是 `timed out after 1 s`。
- `crates/rurge/src/cli/module.rs` 的测试模块（**放在文件末尾**）：
  - `utc_writes_the_time_in_utc`：P7 ⑤ 的七个例子。
  - `shown_escapes_control_characters_but_the_tab`：`a\tb` 照旧；`\u{1b}[2J` → 字面的 `\u{1b}[2J`；`\u{7}`、`\r`、`\n` 都写成转义；中文与表情照旧。
  - `set_items_split_at_the_first_equals_sign`：`a=b=c` → (`a`, `b=c`)；`a=` → (`a`, 空串)；`aS3CR3T` → C6，错误里没有 `S3CR3T`。
- `crates/rurge/tests/cli.rs`，`mod run` 里新的 `mod modules`（照 `control_commands_end_to_end` 与 `mod remote_sources` 的写法；Profile 是 `API_GENERAL` 加 `[Rule]\nFINAL,DIRECT\n`，数据目录在用例的临时目录里；命令都带 `--remote 127.0.0.1:<端口> --key k`）：
  1. `module_list_and_show_never_print_a_value`：`-c` 的目录里两个本地模块——
     - `a.sgmodule`：`#!name=A`、`#!desc=first`、`#!version=1.2`、`#!arguments=token`，`[Rule]` 一行 `DOMAIN,{{{token}}}.test,REJECT`，另有一节 `[Proxy]`，一行 `Locked = trojan, 1.2.3.4, 443, password=S3CR3T`（这一节不叠，只为脱敏）；
     - `b.sgmodule`：没有 `#!name`，`[General]` 一行 `loglevel = warning`。
     - 起守护进程之前，数据目录的 `modules.json` 存 `A` 启用、`token` 的值 `S3CR3T`。
     - `list`：标准输出恰好两行，照 C1（`A` 的一行带 `version 1.2`；两行都带 `modified `，时间照 C1 的格式），没有 `S3CR3T`。
     - `show A`：照 C3；`text:` 之后的原文里是 `password=***`、`{{{token}}}`，全部输出里没有 `S3CR3T`。
     - `show A --sensitive`：原文里是 `password=S3CR3T`（使用者自己要的）。
     - `show nope`：退出码 1，标准错误是 `error: rurge at http://127.0.0.1:<端口> answered 404: no module is named `nope``。
  2. `module_enable_and_disable_change_the_state_and_reload`：`enable A b` → 退出码 0，标准输出是 C4 的 `` enabled: `A`, `b` `` 与 `rurge reload` 那一行；`modules.json` 里两个都启用，`A` 存的值照旧；`list` 里两行都是 `enabled`。`disable b` → `` disabled: `b` ``；`enable nope` → 退出码 1，A2。
  3. `module_set_and_unset_never_print_a_value`：`set A token=S3CR3T` → C4 的 `` set the arguments of `A`: `token` `` 与重载那一行，输出里没有 `S3CR3T`，`modules.json` 里有；`unset A token` → 值没了；`set A nope=x` → 退出码 1，A6；`set A tokenS3CR3T` → 退出码 2，标准错误是 `error: ` 加 C6，没有 `S3CR3T`。
  4. `module_install_update_and_remove_print_what_they_did`：守护进程照 `rurge_run_online` 起（会下载；GeoIP 指到回环上的 `TestServer`）；另一个 `TestServer` 在 `/router.sgmodule` 给 `#!name=Router` 与 `[Rule]` 一行 `DOMAIN,router.test,REJECT`。
     - `install <URL>` → `` installed `Router` `` 与重载那一行；`list` 里 `Router (installed, disabled, …)`。
     - 服务器换成 `#!version=2` 的文字 → `update Router` → `` updated `Router` ``，`list` 里带 `version 2`。
     - `remove Router` → `` removed `Router` ``；数据目录的 `modules/` 里没有文件，`modules.json` 里没有 `installed` 的项。
  5. `module_install_waits_longer_than_5_seconds`：同上起守护进程，`TestServer` 对 `/slow.sgmodule` 先等 6 秒再答（`set_delay`）→ `install` 退出码 0。
  6. `module_install_without_the_network_says_so`：`spawn_daemon`（`--no-network`）→ `install http://127.0.0.1:<关着的端口>/m.sgmodule` 退出码 1，标准错误以 `error: rurge at http://127.0.0.1:<端口> answered 400: ` 开头、接 M3。
  7. `module_commands_print_a_failed_reload_and_exit_1`：`-c` 的目录里有第 1 条的 `a.sgmodule`、`A` 不启用；守护进程起来之后（没有 `--watch`），把 `t.conf` 改成没有 `FINAL` 的（重载会失败）→ `enable A` 退出码 1：标准输出是 `` enabled: `A` ``，标准错误是 C5；`modules.json` 里 `A` 启用。
  8. `module_output_escapes_control_characters`：本地模块 `#!name=Bell` 加 BEL（`\u{7}`）、`#!version=1` 加 `\u{1b}[2J` → `list` 的标准输出里是字面的 `Bell\u{7}`、`1\u{1b}[2J`，没有 0x07、0x1B 两个字节。
  9. `module_commands_need_the_daemon`：`list --remote 127.0.0.1:<关着的端口> --key k` → 退出码 1，标准错误以 `error: cannot reach rurge at http://127.0.0.1:<端口>` 开头（同 `rurge status`）。

**判据**：上面的用例绿；第 4、5 条单独循环跑二十次以上，次数与结果写进报告；`rurge reload` 的现有用例照旧绿；`cargo run -- module --help` 与九个子命令的 `--help` 照 C7；门禁过，通过的数比任务 2 多 13（单元 4 条、命令行 9 条；`errors_name_the_failed_phase` 是改的，不算）。

**提交**：`feat(cli): rurge module 的九个子命令`。

---

## Task 4：端到端与 API 参考

**做什么**（设计第 16 节末条、第 21 节，P8）：

1. 端到端用例：`crates/rurge/tests/cli.rs` 的 `mod modules` 里 `a_module_installed_and_enabled_changes_where_a_request_goes`（P8 ①）。
2. 新文件 `docs/api/phase5.md`（P8 ②）；`docs/README.md` 加它一项（照 `docs/api/phase4.md` 那一项的写法）。

**用例**：`a_module_installed_and_enabled_changes_where_a_request_goes`（P8 ①），单独循环跑二十次以上。

**判据**：

- 用例绿；门禁过，通过的数比任务 3 多 1。
- `docs/api/phase5.md` 里的每一个端点、键、状态码、错误文字与命令行的输出都与代码一致（照「表后的原文」与用例逐条对过，报告里列出对过的条目）；没有写代码没有的东西。
- `docs/api/phase5.md` 与 `docs/README.md` 都是 LF；新加的行没有弯引号。

**提交**：`test(cli): 装、启用、删除一个模块改变请求的去向；docs: 阶段 5 的 API 参考`（一个提交；标题照 `git log` 的样子取一个，例如 `test(cli): 模块的端到端与 API 参考`）。

---

## Task 5：收尾文档

**改哪里**（设计第 21 节，P9）：`docs/surge-compatibility-matrix.md`、新的 `docs/acceptance/phase5-manual.md`、`docs/testing.md`、`docs/requirements.md`、`docs/status.md`、`CLAUDE.md`、`README.md`、`README_en.md`、`docs/README.md`，内容照 P9。

**判据**：

- 各文档照 P9 改完；状态、README、需求文档与 `CLAUDE.md` 里的每一个数（提交号、用例数、门禁的四个数、日期、清单的项数）都能在修正记录、`git log` 或文件里找到出处。
- 中文、引号照各文件自己的写法；新加的行没有弯引号与控制字符。
- 行尾照旧：`CLAUDE.md`、`docs/status.md`、`docs/testing.md`、两份 README、`docs/requirements.md`、兼容性清单在工作区是 CRLF；`docs/README.md` 与新的 `phase5-manual.md` 是 LF。`git ls-files --eol` 里这几个文件的索引一栏都是 `i/lf`。
- 带本机账户名的文件数照旧 26；`git diff --check` 干净。
- 只改文档，不跑门禁（没有用例读这些文件）；报告里照实写。

**提交**：`docs: 阶段 5 / M1 的收尾`。之后协调者评审；评审过了是停点（本计划开头）。

---

## 计划期决定

写计划时对着 `5e218ab`（M1a 任务 4 的评审）与工作树里 M1a 任务 5 写到一半的 `crates/rurge-engine/src/modules.rs` 核对过下面引的名字与行号。行号会随 M1a 任务 5、6 与本计划前面任务的改动漂移，以名字为准；名字不同就照实改、记进修正记录，不改语义。标了"订正设计"的，已随本计划写进设计第 22 节。

**P1 任务的拆法**

- 设计第 17.2 节是任务 0 ～ 4，任务 4 是端到端与全部收尾文档。本计划拆成任务 4（端到端用例与 `docs/api/phase5.md`）与任务 5（其余收尾文档）：前者要对着代码逐条核，后者是状态与登记，评审可以只退回其中一个。（订正设计）
- 核对与 `ModuleStore` 写的一侧合在任务 0：核对单独提交一次。
- 基线是 M1a 收尾时的门禁，任务 0 动代码之前重跑一遍。写计划时预计是 95 / 5559 / 0 / 33（M1a 任务 5 加 16、任务 6 加 3），以重跑的为准。
- 任务 1 把读的两个端点与 `POST /v1/modules` 放在一起：`POST /v1/modules` 是手册的端点，它要的写（`set_enabled`）在任务 0 已有。

**P2 依赖**

- 不改任何 `Cargo.toml`。要用的都已经在：
  - `rurge-config`：任务 0 只用它自己的 `text` 与 `module::read`。
  - `rurge-engine`：`rurge-net`（`HttpClient`、`RequestOpts`、`HttpError`、`resource_key`、`ResourceSource`）、`rurge-config`（`module_head`、`remote::origin`、`MAX_MODULE_BYTES`）、`serde`、`serde_json`、`tokio`（`sync::Mutex`、`task::spawn_blocking`）、`url`；dev-dependencies 有 `rurge-net` 的 `testing`（`TestServer`、`closed_tcp_port`）与 `tempfile`。
  - `rurge-api`：`rurge-engine`（`ModuleStore`、`ModuleError`、`Engine::runtime`）、`rurge-config`（`redact::redact_profile`、`ModuleInfo`、`ModuleKind`）、`axum`、`serde`、`serde_json`；dev-dependencies 有 `rurge-net` 的 `testing`（`TestServer`、`resource_key`）与 `tempfile`。
  - `rurge`：`url`（`url::form_urlencoded::byte_serialize`，`show` 的查询串）、`serde_json`、`clap`、`tokio`；dev-dependencies 有 `rurge-net` 的 `testing`。
- 日期不加包：`utc` 自己算（P7 ⑤）。
- `Cargo.lock` 520 个包、`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行、带本机账户名的文件 26 个，都照旧。

**P3 `module_head`**（任务 0）

- ① 接口（`crates/rurge-config/src/module/read.rs`；`module/mod.rs` 里 `pub use read::{module_head, ModuleHead};`）：

  ```rust
  /// What a load would call a module's text, and whether the text has a
  /// section at all (phase 5 M1 design 10.3, 10.4).
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct ModuleHead {
      /// Its `#!name`, or the fallback name when it has none: the name a
      /// load gives it.
      pub name: String,
      /// It has at least one section header. A text without one is not
      /// installed (design 10.4).
      pub has_section: bool,
  }

  /// Reads `bytes` the way a load reads a module file, substituting nothing.
  /// `Err`, which quotes nothing of the text, when a load could not read it
  /// either: larger than 4 MiB, or not UTF-8 (a BOM is dropped first).
  pub fn module_head(bytes: &[u8], fallback_name: &str) -> Result<ModuleHead, String>;
  ```

  任务 0 的接口与用例写的 `module_name_of` 都指它：`module_name_of(b, f)` 即 `module_head(b, f).map(|h| h.name)`，"一节也没有 → M6"是 `has_section` 为 `false` 时 `install` 与 `update` 给的。
- ② 读法同 `read_file` 与 `read_text` 的开头：字节长于 `MAX_MODULE_BYTES` → M11；去掉开头的 BOM 字节；`String::from_utf8` 失败 → M5；`lines()` 再去掉每行末尾的 `\r`；`header_of`（`file` 给 `Arc::from(Path::new(""))`，它的诊断丢掉）；`has_section` 是有一行 `section_header(line.trim())` 为 `Some`。
- ③ 名字的写法抽成一个函数，`read_text` 与 `module_head` 都调它（"一处抽取"）：`fn name_of(fields: &BTreeMap<String, String>, fallback_name: &str) -> String`，就是 `read_text` 现在取名字的那个 `match`。下载时算的名字与载入时算的名字必须一样：更新与删除按它找模块（P4 ⑨）。
- ④ 不碰 `read_file`、`read_text` 的别处与它们的用例。

**P4 `ModuleStore` 写的一侧**（任务 0）

- ① **结构**：M1a 的 `ModuleStore` 加两个字段 `client: Option<Arc<HttpClient>>` 与 `write: tokio::sync::Mutex<()>`。`new(data_dir)` 照旧（`client` 是 `None`）；`with_client(data_dir, client)`。`Debug` 手写，只有 `data_dir` 与 `has_client`。`disk_modules` 照旧。（订正设计：第 10.2 节的 `new(data_dir, client)` 是这两个构造函数）
- ② **读、改、写**：
  - 每一次改都拿着 `write` 锁做完"读、改、写"。读与写是阻塞的文件操作，放进 `tokio::task::spawn_blocking`（同 `crates/rurge-engine/src/state.rs` 的写法）。
  - 读：同 M1a 的读法（`fs::read` 与 `parse`）。没有 `modules.json` 是空的状态（`version` 1、两张表都空）。读不了（S1 ～ S4）：`State(M8)`，什么也不写。
  - 写：`serde_json::to_string_pretty` 加一个 `\n`，写同目录的 `modules.json.tmp` 再改名（P4 ⑦）。写失败：`State(M9)`。
  - 从不另存 `.broken`、从不删掉读不了的 `modules.json`（设计第 10.1 节）。
- ③ **不认识的字段照留**：`StateFile`、`SettingFile`、`InstalledFile` 各加 `#[serde(flatten)] other: BTreeMap<String, serde_json::Value>`，读进来的不认识的字段原样写回去。M1a 的 P8 ① 为了"以后的版本可能加"不拒绝它们；写的一侧把它们丢掉的话，换回旧版本的 rurge 改一次状态就悄悄丢了新版本存的东西。`ModuleStore::read` 的结果不变。（设计第 10.1 节没有说，订正设计）三个结构同时派生 `Serialize`。M1a 在 `crates/rurge-engine/src/modules.rs` 加的两处 `#[allow(dead_code)]`（`StateFile::version` 上一处，`InstalledFile` 整个结构上一处、为 `installedAt` 与 `updatedAt`；M1a 计划修正记录第 48 行），派生之后字段都被读到，两处都删掉，连同它们上面说明为什么不读的注释；`cargo clippy --all-targets -- -D warnings` 照样零警告。
- ④ **下载**（`install` 与 `update`；都在 `write` 锁之外）：
  - 没有客户端：M3，不发请求。
  - `url::Url::parse` 失败：M1；scheme 不是 `http` 或 `https`：M2。
  - `client.get(&url, &RequestOpts { timeout: DOWNLOAD_TIMEOUT, max_body: MAX_MODULE_BYTES, ..RequestOpts::default() })`。重定向照客户端的缺省（GET 跟随至多 5 次，HTTPS 不跳到 HTTP）。
  - `Err(HttpError::TooLarge(_))`：M4，原因 M12。别的 `Err(e)`：M4，原因 `e.to_string()`（`HttpError` 的文字不带 URL 的路径与查询串；带的主机在 `origin` 里本来就有）。
  - `Ok(response)` 而状态不是 200：M4，原因 `http status <response.status.as_u16()>`。
  - 正文交给 `module_head(&body, &fallback_name(url, key))`：`Err(m)` 是 `Refused(m)`；`has_section` 为 `false` 是 M6。
  - M4 的 `<origin>` 是 `rurge_config::remote::origin(&url)`。错误文本里从不出现 URL 的路径、查询串与用户名口令。
- ⑤ **`install(url)`**：
  - 先下载（④）；`key` 是 `resource_key(&ResourceSource::Url(url.clone()))`。
  - 再拿锁、读状态（读不了就是 M8，这时什么也还没写）；写 `modules/<key>.sgmodule`（下载到的字节原样，含 BOM）；`installed[key]` 是 `{url: url.as_str(), installedAt: 已有的那一项的或现在, updatedAt: 现在}`；写状态。
  - 存的 URL 是 `Url::parse` 之后的 `as_str()`，与 `key` 同源。任务 0 第 5 条说的"原样的 URL"指它（回环的 URL 解析前后相同）。
  - 状态写不成、而这个 key 原来没有装过：删掉刚写的模块文件（尽力而为），再答 `State(M9)`。
  - 返回 `Installed { name: head.name, key, replaced: 原来就有这个 key }`。新装的不启用：`modules` 里不加项。
- ⑥ **`update(name)`**：
  - 拿锁、读状态、按名字找（⑨），记下 key 与 URL，放锁；找不到：M7。
  - 下载（④）。
  - 再拿锁、再读状态：key 已经不在（期间被删了）：M7，什么也不写。否则写模块文件、`updatedAt` 改成现在、写状态。
  - 返回 `Installed { name: 新文字的名字, key, replaced: true }`。新文字改了 `#!name` 时名字跟着变；原来那个名字的设置不跟过去（设计第 19 节第 3 条）。
- ⑦ **写文件与 Unix 上的权限**：
  - `modules/` 不在就建：Unix 上用 `std::os::unix::fs::DirBuilderExt::mode(0o700)`；已经在的目录不改它的权限。
  - 两种文件都是"同目录的临时文件（文件名加 `.tmp`）再改名"：Unix 上临时文件用 `OpenOptions::mode(0o600)` 建，留着的旧临时文件先 `set_permissions(0o600)`，照 `crates/rurge-dns/src/fakeip/file.rs` 第 136 ～ 169 行的 `write` 与 `write_temporary`；别的平台是 `fs::write` 再改名，权限照数据目录（设计第 10.1 节）。
  - 模块文件写不成或目录建不成：`State(M10)`。
  - `#[cfg(unix)]` 的代码本机编译不到，只在 CI 上编译运行，报告里照实写。
- ⑧ **`remove(name, keep_setting)`**：
  - 拿锁、读状态、按名字找（⑨）；找不到：M7。
  - 删掉 `installed[key]`。`keep_setting` 为 `false`、而且没有别的已安装模块（别的 key）也叫这个名字时，删掉 `modules[name]`。
  - 写状态；之后删 `modules/<key>.sgmodule`，删不掉不算失败（`installed` 里已经没有它，读的一侧不会列出它）。
  - 只收已安装的模块：本地模块是使用者的文件，不经 rurge 删（设计第 10.4 节）。别的模块（本地的）也叫这个名字时保留设置，由 API 判断、经 `keep_setting` 告诉它（P6 ④）。（设计第 10.4 节说删除连这个名字的设置一起删，没有说同名的情况，订正设计）
- ⑨ **按名字找已安装的模块**：`installed` 按键的次序，`modules/<key>.sgmodule` 是普通文件的；名字是 `module_head(&fs::read(文件)?, &fallback_name(url, key))` 的 `name`，读不成或 `Err` 时是 `fallback_name(url, key)`——与 M1a 载入时给这个模块的名字相同（`read_module` 读不成文件时用缺省名字，读成了就看 `#!name`，有没有节都一样）。名字区分大小写（设计第 4.2 节）；同名的取键的次序里第一个。不靠任何上一次的载入：刚装上、重载失败、没有进列表的模块照样找得到。
- ⑩ **时间**：`installedAt` 与 `updatedAt` 是 `SystemTime::now()` 距 Unix 纪元的整秒，早于纪元时是 0。
- ⑪ **`set_enabled` 与 `set_arguments`**：
  - `set_enabled`：对每个名字，`modules` 里有这一项就只改 `enabled`，没有就新建 `{enabled, arguments: {}}`。名字在不在列表里由 API 判断（P5 ⑦），这里不看。
  - `set_arguments`：`Some(v)` 存、`None` 删；没有这一项的名字新建一项（`enabled: false`）。值的检查（换行、长度、有没有声明）在 API（P6 ⑤）。删到参数为空、又不启用的项照样留着，不清理。

**P5 查与启用，守护进程的接线**（任务 1）

- ① **`ApiContext` 与 `Shared`** 多 `modules: Option<Arc<ModuleStore>>`，`router()` 照别的字段搬过去。现有的五处 `ApiContext { … }` 见 P10 的表。
- ② **路由**（`lib.rs`）：`/v1/modules` 那一条改成 `get(routes::modules::list).post(routes::modules::set_enabled)`；加 `/v1/modules/detail` → `get(routes::modules::detail)`。任务 2 再加 `/v1/rurge/modules/install`、`…/update`、`…/remove`、`…/arguments`，都是 `post`，放在别的 `/v1/rurge/…` 之后。
- ③ **一项的形状**（`ModuleInfo` → JSON，设计第 11.1 节）：
  - `name`；`enabled`（存下的设置）；`type`（`ModuleKind::Local` 是 `local`，`Installed` 是 `installed`）；`path`（`path.display().to_string()`）；`description`、`category`（`None` 是 `null`）；`header`（整张表）；`arguments`（只有名字）；`updated-at`（`modified` 距纪元的整秒，`None` 或早于纪元是 `null`）。
  - `outcome` 是 `Ok(map)`：`sections` 是这张表（节名到行数），没有 `load-error` 键；`Err(e)`：`load-error` 是 `e`，没有 `sections` 键。
  - 不出现 `applied`：设计第 11.1 节的形状没有它。
  - 一个函数 `fn item(info: &ModuleInfo) -> serde_json::Map<String, Value>` 给 `list` 与 `detail` 共用。
- ④ **读的是哪一份配置**：`app.engine.runtime().config.modules`——正在用的配置，就是上一次载入时的样子（设计第 11.1 节）。改状态之后的重载成了，下一次 `GET` 就是新的。
- ⑤ **`list`**：
  - `modules` 的次序同 `Config::modules`。
  - `available`：每个名字一次，按名字（字节）排。
  - `enabled`：`Config::modules` 里 `enabled` 为真的名字，每个一次，按名字排。只列找到的模块：`modules.json` 里有设置、而目录里没有这个模块的名字不列。（设计第 11.1 节"存下的设置是启用的名字"没有说没有模块的名字，订正设计）
  - 没有 store 时照常答（它只读配置）。
- ⑥ **`detail`**：
  - `DetailQuery { name, sensitive }`，读法同 `profiles::current`（`query_params`）；没有 `name`：400（axum 的文字）。
  - 名字是 `Config::modules` 里第一个相等（区分大小写）的；没有：404，A2。
  - `text`：答复时用 `tokio::fs::read` 读这个 `path`；读不了、长于 `MAX_MODULE_BYTES`、去掉 BOM 之后不是 UTF-8：`null`。缺省经 `rurge_config::redact::redact_profile`，`sensitive` 不为 0 时是原文（同 `GET /v1/profiles/current`）。
  - 其余各键同 `list` 里这一项。
- ⑦ **`set_enabled`**（`POST /v1/modules`，设计第 11.3 节）：
  - 没有 store：501，A9（先于读请求）。
  - 请求按原始字节读成 `Value`（同 `resources.rs` 的 `requested_key`）：不是 JSON、不是对象、空对象、有一个值不是布尔：400，A1。
  - 有一个名字不在 `available` 里（P5 ⑤ 的算法）：400，A2，名字是按名字的次序第一个不在的。
  - `store.set_enabled`：`State(m)` 是 500，`m`。之后 `app.control.reload().await`，答 `ReloadJson`。
  - 400 与 500 都不重载、不写。
- ⑧ **`ReloadJson`**：`impl From<ReloadReport> for ReloadJson`，`profiles::reload` 改用它；`ReloadJson` 与它的字段照旧（`#[derive(Serialize)]`、驼峰）。任务 2 的答复把它嵌在 `reload` 键下。
- ⑨ **守护进程**（`crates/rurge/src/cli/run.rs`，主运行时建 `ProfileSources` 的地方）：
  - 下载的客户端只建一次：`let client = resource_client_with(rt.sockets.clone(), Arc::new(OwnResolve::new(…)))?;`，参数照原样；`ProfileSources::production(…, client.clone())`。
  - `let modules = if rt.no_network { ModuleStore::new(rt.data_dir.clone()) } else { ModuleStore::with_client(rt.data_dir.clone(), client) };`
  - 紧接 `opts.remote = Some(sources.remote());` 写 `opts.modules = Some(modules.clone());`：之后的载入与重载用这一个。启动前等来源的那一段（`wait_for_the_sources`）照 M1a 用 `disk_modules`，读起来一样。
  - `ApiContext { …, modules: Some(modules) }`。
  - `run.rs` 里 `resource_client_with(` 仍是一处、`resource_client(` 的处数不变：`crates/rurge/tests/sockets.rs` 的 `LISTED` 不改。
- ⑩ **`crates/rurge-api/tests/api.rs` 的夹具**：
  - `api_built_with` 在建好临时目录之后建 `let modules = ModuleStore::new(dir.path().to_path_buf());`；`from_text` 与 `ApiContext` 的 `load_options` 都是 `load_options()` 再把 `modules` 设成 `Some(modules.clone())`；`ApiContext` 的 `modules` 是 `Some(modules)`。数据目录与 Profile 的目录是同一个临时目录：本地模块、`modules.json` 与 `modules/` 都由 `seed` 写在那里。
  - `with_sources`、`serve_apart`、`serve_tls_apart` 三处的 `ApiContext` 给 `modules: None`。
  - 现有的用例不写 `.sgmodule` 与 `modules.json`：载入的结果同以前。
- ⑪ 删掉 `routes/misc.rs` 的 `modules`。

**P6 rurge 专有的四个端点**（任务 2，设计第 11.4、13 节）

- ① **请求的读法**同 P5 ⑦：原始字节读成 `Value`，读不成或形状不对答固定的文字（A3、A4、A5），从不引请求的内容。别的键不管。没有 store：四个都是 501，A9（先于读请求）。
- ② **错误的状态码**：`ModuleError::Refused(m)` 是 400，`State(m)` 是 500，答 `{"error": m}`。400 与 500 都不重载。（设计第 11.4 节说"失败都是 400"，没有说状态读不了与没有 store 的情况，订正设计）
- ③ **`install`**：`{"url": 字符串}`，否则 A3 → `store.install(url)` → 重载 → `{"name": installed.name, "reload": ReloadJson}`。`replaced` 为真（同一个 URL 再装一次就是更新）时同 ⑦ 更新资源。
- ④ **`update` 与 `remove`**：`{"name": 字符串}`，否则 A4。
  - `update`：`store.update(name)` → 重载 → `{"name": installed.name, "reload": …}` → ⑦。
  - `remove`：`keep_setting` 是正在用的配置的 `Config::modules` 里有一个 `ModuleKind::Local`、名字相等的模块 → `store.remove(name, keep_setting)` → 重载 → `{"reload": …}`。
- ⑤ **`arguments`**：
  - 请求是 `{"name": 字符串, "arguments": 不空的对象，每个值是字符串或 null}`，否则 A5。
  - 名字是 `Config::modules` 里第一个相等的模块；没有：A2。
  - 参数按名字的次序逐个看，第一个不合的答它的错：不在这个模块的 `arguments` 里：A6；值里有 `\r` 或 `\n`：A7；值长于 `MAX_ARGUMENT_BYTES`（4096）字节：A8。
  - `store.set_arguments(name, changes)` → 重载 → `{"reload": …}`。
  - 错误文本只有模块名与参数名，从不带值。
- ⑥ **重载**：每个成功的改动之后 `app.control.reload().await` 一次，答复里的 `reload` 是它的结果；重载失败时状态照样写下了（设计第 15 节）。
- ⑦ **更新之后的资源**（设计第 13 节）：`update` 与 `replaced` 的 `install` 重载之后（不管重载成没成）：
  - `app.engine.external_resources(app.sources.as_deref())` 里 `from_module == Some(installed.name)` 的 key；
  - 每个 key 一个 `tokio::spawn`，里面 `engine.update_external_resources(sources.as_ref(), Some(&key), UPDATE_LIMIT).await`，结果丢掉；不等它们，先答复。（设计第 13 节"立刻更新"没有说答复等不等这些资源下载完，订正设计）
  - Profile 也引用的资源 `from_module` 是 `null`，不在内。
- ⑧ `routes/resources.rs` 的 `UPDATE_LIMIT` 改 `pub(crate)`；`routes/modules.rs` 的 `MAX_ARGUMENT_BYTES` 是 `pub const`。

**P7 命令行**（任务 3，设计第 12 节）

- ① **`ApiClient`**：`TIMEOUT` 照旧是 5 秒。`tokio::time::timeout(TIMEOUT, exchange)` 的时限改成一个参数；`get` 与 `post` 传 `TIMEOUT`，`post_within` 传 `limit`。`ClientError::Timeout` 带上那次的时限，显示是 `timed out after <limit.as_secs()> s`。
- ② **`control.rs`**：`client`、`expect_2xx`、`block_on` 改 `pub(crate)`。`print_reload(reload, after_change)`：
  - `reload["ok"]` 为真：标准输出 `reloaded: <errors> error(s), <warnings> warning(s)`，退出码 0。
  - 否则：`after_change` 为假时标准错误是 `rurge reload` 现在那一行，为真时是 C5；退出码 1。
  - `rurge reload` 改用 `print_reload(&body, false)`，输出一个字不变。
- ③ **每个子命令**（都先 `client(&args.control)?`，再 `block_on`；非 2xx 与连不上照 `expect_2xx`）：
  - `list`：`GET /v1/modules`，`modules` 的每一项一行 C1；没有模块时什么也不打，退出码 0。
  - `show <名字> [--sensitive]`：`GET /v1/modules/detail?name=<编码>`，加 `&sensitive=1`；`<编码>` 是 `url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>()`。输出 C3。
  - `enable <名字>…` / `disable <名字>…`：`POST /v1/modules`，每个名字对 `true` / `false`。成功：C4 的一行，再 `print_reload(&body, true)`。
  - `install <URL>`：`post_within("/v1/rurge/modules/install", {"url": …}, LONG_CALL)`。
  - `update <名字>`：`post_within(…/update, {"name": …}, LONG_CALL)`。
  - `remove <名字>`：`post(…/remove, {"name": …})`。
  - `set <名字> <参数>=<值>…`：每一项先过 `argument_value`（不合是 C6，经 `anyhow` 交给 `main`：`error: <C6>`、退出码 2，不发请求）；`POST …/arguments`，`{"name": …, "arguments": {参数: 值}}`（同一个参数写两次，后写的胜）。
  - `unset <名字> <参数>…`：同上，值都是 `null`。
  - 改状态的五个与 `install`：成功时先打 C4 的一行，再 `print_reload(&body["reload"], true)`（`enable` / `disable` 的答复本身就是重载的结果，用 `&body`）。
- ④ **不打印的**：参数的值（`set` 的输出只有参数名）；URL（`install` 的输出只有模块名）。错误照 `expect_2xx` 打出 API 的 `error`：API 的错误文本本来就不带值、URL 最多到 `origin`。
- ⑤ **`utc(secs)`**：把距纪元的天数换成公历日期（Howard Hinnant 的 `civil_from_days`，只用整数运算），写成 `YYYY-MM-DD HH:MM:SS UTC`，年份不足四位补零。`updated-at` 是 `null` 时写 `unknown`。`utc_writes_the_time_in_utc` 的七个例子：

  | 秒 | 输出 |
  | -- | ---- |
  | `0` | `1970-01-01 00:00:00 UTC` |
  | `951782400` | `2000-02-29 00:00:00 UTC` |
  | `1700000000` | `2023-11-14 22:13:20 UTC` |
  | `1793000000` | `2026-10-26 07:33:20 UTC` |
  | `4107542399` | `2100-02-28 23:59:59 UTC` |
  | `4107542400` | `2100-03-01 00:00:00 UTC` |
  | `253402300799` | `9999-12-31 23:59:59 UTC` |

- ⑥ **`shown(text)`**：`char::is_control` 为真、又不是 `\t` 的字符换成 `char::escape_default` 的写法（`\u{7}`、`\u{1b}`、`\n`、`\r`），别的字符照旧（中文与表情不转义）。`list` 与 `show` 打出的每一段来自 API 的文字都经它：名字、类型、版本、路径、头的键与值、参数名、节名、`load-error`。`show` 的 `text` 按 `\n` 切行、去掉行末的 `\r`，每行经 `shown` 再打：模块原文里的换行照常换行，别的控制字符看得见。文字来自下载到的模块，不让它往终端里写控制序列。
- ⑦ **帮助**：`module` 与九个子命令的说明是 C7，写成各自的文档注释（clap 取第一句）。每个子命令都 `flatten` 一份 `ControlArgs`，找守护进程的办法同 `rurge status`。

**P8 端到端与 API 参考**（任务 4）

- ① **`a_module_installed_and_enabled_changes_where_a_request_goes`**（`crates/rurge/tests/cli.rs` 的 `mod modules`）：
  - 两个 `TestServer`：`target` 在 `/x` 答 `ok`；`server` 在 `/block.sgmodule` 给模块 `#!name=Block`、`[Rule]` 一行 `IP-CIDR,127.0.0.1/32,REJECT,no-resolve`。
  - 守护进程照 `rurge_run_online` 起（Profile 是 `API_GENERAL` 加 `[Rule]\nFINAL,DIRECT\n`，GeoIP 指到回环）。请求都经它的 HTTP 代理（`http_get(daemon.http, …)`）发给 `target` 的 `/x`，URL 只写 `127.0.0.1`。
  - 步骤与断言：
    1. 装之前：请求答 `ok`，`target.hits("/x")` 加一。
    2. `rurge module install <server 的 URL>`：退出码 0；请求照旧答 `ok`（新装的不启用）。
    3. `rurge module enable Block`：退出码 0；请求不再到 `target`（`hits` 不变）；`/v1/requests/recent` 里这个请求的一条，规则是模块的那一行、策略是 `REJECT`（读法照 `mod run` 里已有的读 `/v1/requests/recent` 的用例）。
    4. `rurge module remove Block`：退出码 0；请求又答 `ok`。
  - 模块与 `target` 都在回环上；守护进程下载模块用的客户端不经规则（`resource_client_with`），所以 `REJECT` 只作用于经代理的请求。
  - 单独循环跑二十次以上。
- ② **`docs/api/phase5.md`**（新，LF；写法照 `docs/api/phase4.md`：开头一段说这份文档是什么，之后每个里程碑一节、每个端点一个小节）：
  - `# rurge HTTP API（阶段 5）` 与开头一段；`## M1 模块`。
  - 每个端点一个小节：`GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules`、四个 `POST /v1/rurge/modules/…`——请求、答复的形状（P5 ③）、状态码、错误的文字（「表后的原文」一、二）；改状态之后都重载、答复带重载的结果。
  - `GET /v1/external_resources` 的 `fromModule`（设计第 13 节与 M1a 的 P9）；更新一个模块之后它的资源立刻更新（P6 ⑦）。
  - 数据目录：`modules.json` 的格式、`modules/<key>.sgmodule`、读不了时怎样、Unix 上的权限（设计第 10.1 节，P4）。
  - 命令行：`rurge module` 的九个子命令与输出（「表后的原文」三）、退出码；`rurge check --effective`（M1a 的 P8 ⑤ 与 E1）。
  - 诊断：`W0043` ～ `W0049` 与 `I0006` 各一行（码、什么时候给、消息的样子），出自 M1a 计划的「表后的原文」一、二。
  - 只写代码有的；与代码逐条对过，报告里列出对过的条目。

**P9 收尾文档**（任务 5，设计第 21 节）

- ① **兼容性清单 1.5 节**（`docs/surge-compatibility-matrix.md`；行号是写计划时的，以行的第一格为准）：
  - L111 模块来源：备注写成——本地模块是 `-c` 那个文件所在目录里的 `*.sgmodule`（不进子目录）；URL 安装的存在数据目录的 `modules/`，经 `POST /v1/rurge/modules/install` 或 `rurge module install`；没有内部模块。
  - L113 可覆盖节：照总设计第 2.2 节第 3 行改 Surge 行为一栏与备注：多 `[Ponte]`、`[DHCP]`（照 `[General]` 的办法）、`[Tailscale *]`（整节替换）；行式节多 Body Rewrite、Map Local、SSID Setting、Panel；`[WireGuard *]` 改成整节替换；`[Ponte]`、`[DHCP]`、`[Tailscale *]`、`[Panel]` 与 `[Script]` 的行照样叠，在 rurge 里照旧不生效（`[Script]` 到阶段 5 / M2）。
  - L115 `[MITM]` 限制：照总设计第 2.2 节第 2 行：手册列五个键；`tcp-connection` 不是 `[MITM]` 的键，模块给它与 Profile 给它一样是未知的键；手册两页前后不一致登记在备注里。
  - L116 `[Rule]` 限制：照总设计第 2.2 节第 1 行：规则可以用内置策略与 Profile 里的任何策略、策略组；写了 Profile 里没有的策略，这个模块不叠加；`FINAL` 行不叠、给告警。
  - L119 `#!system`、L120 `#!arguments`、L122 模块启用 / 禁用 / 更新：备注照 M1 的做法核对改写——参数值经 `POST /v1/rurge/modules/arguments` 或 `rurge module set` 设，存在数据目录的 `modules.json`，不进 API 的答复与日志；启用、停用、安装、更新、删除的端点与子命令；Dashboard 在阶段 6。
  - 在 L122 之后加行，登记总设计第 2.3 节第 1 ～ 10 条的读法与设计第 7.7 节（`dry_build` 与 `mitm::check` 的错误不归给模块），照清单里"手册没有写"那几行的写法（如第 287 行）：Surge 行为一栏写"手册没有写"，rurge 一栏 🟡，阶段 5，备注写 rurge 的做法与出处（设计的节号）。一条一行，或意思相近的合成一行。
  - 改清单开头"最近一次"那一句：写明这次改了 1.5 节的哪些行、加了几行。
- ② **`docs/acceptance/phase5-manual.md`**（新，LF；写法照 `docs/acceptance/phase4-manual.md`：标题、"一项也没有做过"、`## 怎么用`（先做哪一节、引用怎么写、共用的前置条件）、`## M1 模块` 一节，编号 `M1/1` 起）。条目（每条写步骤与期望；Windows、Linux、macOS 各做一遍）：
  1. 本地模块：Profile 的目录里放一个只有 `[Rule]` 的模块 → `rurge module list` 里是 `disabled`；`enable` 之后规则生效（经代理请求一个会被它命中的地址）；`disable` 之后不生效。
  2. 参数：一个带 `#!arguments` 的模块，`set` 一个值 → 叠进去的行用了它（`rurge check --effective --data-dir …`）；`list`、`show`、API 的答复与日志里都没有这个值。
  3. 装一个常用的社区模块（URL 安装）→ 列表里是 `installed`、`disabled`；启用之后它的 `[MITM]` 主机名或规则出现在有效配置里。
  4. 用一个带令牌的 URL 安装（`?token=…`）→ 输出、`show`、日志里没有令牌，最多到 `scheme://host/…`。
  5. `update`：服务器上的模块改了版本 → `list` 里是新版本；它引用的规则集当场重新下载。
  6. `remove` → 文件与 `modules.json` 里的项都没了；同名的本地模块的设置还在。
  7. `#!system=ios` 的模块：启用之后不叠，`list` 里是 `not applied: for ios only`。
  8. 一个写了 `[Proxy]` 的模块：那一节不叠，`rurge check` 给 `W0044`。
  9. `modules.json` 的权限：Linux 与 macOS 上 `ls -l` 是 `-rw-------`、`modules/` 是 `drwx------`；Windows 上与数据目录相同。
  10. 手改坏 `modules.json` → 启动给 `W0043`、不叠模块；`rurge module enable` 失败、文件不动；改好之后恢复。
  11. `rurge run --watch`：改一个本地模块文件 → 重载；往 Profile 的目录里新放一个模块文件 → 也重载（M1a 任务 5 的结论）。
  12. 守护进程用 `--no-network` 起 → `rurge module install` 说不下载。
- ③ **`docs/testing.md`**：在列各模块测试命令的地方加 M1b 的过滤词——`cargo test -j 4 --workspace --lib -- modules::`（`ModuleStore`）、`--test api -- module`、`--test cli -- modules::`；端到端用例用 `IP-CIDR,127.0.0.1/32` 的规则改变一个回环请求的去向。
- ④ **`docs/status.md`**：在 `## 附：…` 之前新加 `## 阶段 5（脚本与模块）`，其下 `### M1（模块，<做完的日期>）`，照阶段 4 各节的写法：
  - 做了什么：M1a（读、代换、叠加、诊断、有效配置、`--watch`、`fromModule`）与 M1b（写的一侧、七个端点、`rurge module`、端到端），提交范围与两份计划。
  - 没做的与不要当成已经有的：设计第 1 节"不做"一栏；`[Script]` 与几种不生效的节的行叠上了也不生效；Unix 上的权限只在 CI 上编译运行；手工验收一项也没有做；M1 的提交 CI 都没有见过。
  - 以后的会话必须知道的事：`modules.json` 坏了不覆盖、不另存；设置按名字存；名字区分大小写、同名本地的先；`module_head` 与载入的名字必须一致；下载用守护进程那一个客户端；改状态之后都重载；门禁的四个数。
  - 去向写着项目所有者的事：设计第 19 节四条、M1a 延后第 1 行、总设计 Q1（M2 要它）、推送。细节指到两份计划的两张表。
- ⑤ **`CLAUDE.md`「现在在哪里」**：阶段 5 那一条接着写——M1b 的计划、M1 做完（日期与提交范围）、门禁的四个数（一台机器上的一次运行，不是 CI）、CI 没有见过、手工验收没有做；下一步是项目所有者推送并回答总设计 Q1，之后 M2。
- ⑥ **两份 README**：路线图第 6 条"阶段 5"后面加括号写进度（总设计写好；M1 模块做完——本地与 URL 安装的 `.sgmodule`、叠加、`rurge check --effective`、`rurge module` 与 API；M2 脚本等所有者回答 Q1）；特性表"脚本与模块"那一行不改。两份的意思一致。
- ⑦ **`docs/README.md`**：`docs/acceptance/phase5-manual.md` 一项（`docs/api/phase5.md` 一项在任务 4）。
- ⑧ **`docs/requirements.md`**：第 7 节「阶段 5：脚本与模块」的「验收标准」之后加一行 `- **状态（<做完的日期>）**：…`，照阶段 4 那一行的写法：M1（模块）做完了（M1a 读与叠加、M1b 管理，两份计划），提交范围；交付物里的"模块叠加引擎"有了，验收标准里的"模块样本叠加后的有效配置与快照一致"与 `{{{参数}}}`、`%APPEND%` / `%INSERT%` 的用例有了（`tests/modules/` 的十二个例子），脚本的各条还没有开始（M2 起等所有者回答总设计 Q1）；CI 没有见过，手工验收没有做。（设计第 21 节没有列这份文档；需求文档第 7 节阶段 1 ～ 4 都有这一行，阶段 4 的是做到一半（2026-10-31）时加的，照做，订正设计）

**P10 现有用例**：见下面「P10 的表」。

### 表后的原文（照抄）

每个代码块与表格里反引号中的文字就是要的那一串，没有为 Markdown 加的转义。`<…>` 是填进去的部分。

**一、`ModuleError` 与 `module_head` 的句子**

| # | 谁给 | 文字 |
| - | ---- | ---- |
| M1 | `Refused` | `the url cannot be read: <url::ParseError>` |
| M2 | `Refused` | `a module is installed only from an http or https url` |
| M3 | `Refused` | `rurge was started with --no-network and downloads no module` |
| M4 | `Refused` | `the download from <origin> failed: <原因>` |
| M5 | `module_head` | `the text is not UTF-8` |
| M6 | `Refused` | `the text is not a module: it has no section` |
| M7 | `Refused` | ``no installed module is named `<名字>` `` |
| M8 | `State` | `the module state cannot be read: <S1 ～ S4>; fix or remove modules.json` |
| M9 | `State` | `the module state cannot be written: <io 错误>` |
| M10 | `State` | `the module file cannot be written: <io 错误>` |
| M11 | `module_head` | `the text is larger than 4 MiB` |
| M12 | M4 的原因 | `the module is larger than 4 MiB` |

M4 的 `<原因>` 另有两种：`http status <三位数>`、`HttpError` 的文字（P4 ④）。M8 的 `<S1 ～ S4>` 是 M1a 计划「表后的原文」四的原因。`ParseError` 与 `io::Error` 的文字不带输入的内容。

**二、API 的错误**

| # | 状态 | 文字 |
| - | ---- | ---- |
| A1 | 400 | `the body must be a JSON object that maps module names to true or false` |
| A2 | 400（`detail` 是 404） | ``no module is named `<名字>` `` |
| A3 | 400 | `the body must be a JSON object with a string "url"` |
| A4 | 400 | `the body must be a JSON object with a string "name"` |
| A5 | 400 | `the body must be a JSON object with a string "name" and an object "arguments" that maps argument names to a string or null` |
| A6 | 400 | ``module `<名字>` declares no argument `<参数>` `` |
| A7 | 400 | ``the value of `<参数>` has a line break`` |
| A8 | 400 | ``the value of `<参数>` is longer than 4096 bytes`` |
| A9 | 501 | `this rurge cannot change modules` |

`ModuleError` 照 P6 ②：`Refused` 是 400，`State` 是 500，文字是它的句子。

**三、命令行**

C1，`list` 的一行（`<类型>` 是 `local` 或 `installed`；没有 `#!version` 时没有 `, version …` 那一段；`<时间>` 照 C2）：

```text
<名字> (<类型>, <enabled|disabled>, version <版本>, modified <时间>): <结局>
```

`<结局>` 三种：`<节> <行数>, <节> <行数>`（节名按名字排，同 API 的 `sections`）；`sections` 是空表时 `no line`；有 `load-error` 时 `not applied: <load-error>`。例子：

```text
A (local, enabled, version 1.2, modified 2026-10-26 07:33:20 UTC): Rule 1
b (local, disabled, modified 2026-10-26 07:33:20 UTC): General 1
C (installed, enabled, modified unknown): not applied: for ios only
```

C2，时间：`YYYY-MM-DD HH:MM:SS UTC`（P7 ⑤）；`updated-at` 是 `null` 时 `unknown`。

C3，`show` 的输出（每行一项；`enabled:` 是 `yes` 或 `no`；`header:` 之下每个字段一行、两个空格缩进、按键排，没有字段时这一行是 `header: none`；没有参数时 `arguments: none`；有 `load-error` 时 `sections:` 那一行换成 `load-error: <load-error>`；`text` 是 `null` 时 `text:` 那一行是 `text: (cannot be read)`、之后没有行）：

```text
name: A
type: local
enabled: yes
path: <路径>
modified: <时间>
header:
  arguments: token
  desc: first
  name: A
  version: 1.2
arguments: token
sections: Rule 1
text:
<原文的每一行>
```

C4，改状态成功之后的第一行（标准输出；名字与参数名照命令行给的或 API 答的，经 `shown`）：

```text
enabled: `A`, `b`
disabled: `b`
installed `Router`
updated `Router`
removed `Router`
set the arguments of `A`: `token`
unset the arguments of `A`: `token`
```

C5，改状态之后重载失败（标准错误；退出码 1）：

```text
the change is saved, but the reload failed: <N> error(s); the running configuration is unchanged
```

C6，`set` 的一项没有 `=`（`main` 打成 `error: ` 加它，退出码 2）：

```text
an item has no "=": write each as <argument>=<value>
```

C7，帮助（各自的文档注释）：

| 命令 | 说明 |
| ---- | ---- |
| `module` | `Manage the modules of a running rurge through its HTTP API` |
| `module list` | `List the modules the running rurge found, one per line` |
| `module show` | `Show one module: its header, its arguments and its text, redacted unless --sensitive` |
| `module show --sensitive` | `Show the text of the module as it is, nothing redacted` |
| `module enable` | `Enable modules by name, then reload` |
| `module disable` | `Disable modules by name, then reload` |
| `module install` | `Download a module from an http or https URL into the data directory, then reload; it is installed disabled` |
| `module update` | `Download an installed module again from the URL it was installed from, then reload` |
| `module remove` | `Remove an installed module with its file and its setting, then reload` |
| `module set` | `Store values of the arguments of a module, as <argument>=<value>, then reload; values are never printed` |
| `module unset` | `Forget stored values of the arguments of a module, then reload` |

### P10 的表：要改的、要留意的现有用例

| 用例 | 为什么 | 任务 | 预计 |
| ---- | ------ | ---- | ---- |
| `crates/rurge-api/tests/api.rs` 的 `features_collections_stop_and_unknown_paths`（第 764 ～ 767 行断言 `/v1/modules` 是 `{"enabled": [], "available": []}`） | 答复多 `modules` | 1 | 改：`{"enabled": [], "available": [], "modules": []}` |
| `crates/rurge-api/tests/api.rs` 的四处 `ApiContext { … }`（第 122、144、163、332 行）与 `crates/rurge/src/cli/run.rs` 的一处（第 1981 行） | `ApiContext` 多 `modules` | 1 | 改：P5 ⑨、⑩ |
| `crates/rurge-api/tests/api.rs` 的全部用例 | 载入时带了 store；数据目录里没有 `.sgmodule` 与 `modules.json` | 1 | 照过 |
| `crates/rurge-api/tests/api.rs` 的 `profiles_current_check_and_reload` | `reload` 改用 `From` | 1 | 照过（形状不变） |
| `crates/rurge/tests/sockets.rs` 的扫描 | `run.rs` 的客户端挪成一个 `let` | 1 | 照过（`LISTED` 不改） |
| `crates/rurge/tests/cli.rs` 里起守护进程的现有用例 | 守护进程的 store 带客户端；数据目录里没有模块 | 1 | 照过 |
| M1a 任务 5 的 `ModuleStore::read` 的用例 | 三个结构多 `other` | 0 | 照过，不改一个字 |
| `crates/rurge-config/src/module/read.rs` 的现有用例 | `read_text` 取名字改调 `name_of` | 0 | 照过 |
| `crates/rurge/src/cli/api_client.rs` 的 `errors_name_the_failed_phase`（第 218 行） | `Timeout` 带时限 | 3 | 改：`ClientError::Timeout(TIMEOUT)` |
| 别处对 `ClientError::Timeout` 的匹配（任务 0 核对时扫） | 同上 | 3 | 改：`Timeout(_)` |
| `crates/rurge/tests/cli.rs` 里 `rurge reload` 的用例（`control_commands_end_to_end` 等） | `print_reload` 抽出来 | 3 | 照过（输出一个字不变） |
| `crates/rurge/tests/cli.rs` 第 119 ～ 139 行对各命令 `--help` 的检查 | 多一个 `module` 命令 | 3 | 照过；那一条若列举全部命令，照新的命令补上并在提交说明里说 |

---

## 执行期修正记录

下面写"执行者的裁定"的，是 Pi 在设计与计划的原则下定的；写"协调者的裁定"的，是协调的会话代项目所有者定的。项目所有者都可以改。计划的正文不改：正文里说得不对的地方，以这张表的行为准。

| # | 任务 | 内容 | 提交 |
| - | ---- | ---- | ---- |
| 1 | 0 | 开工前的全量门禁（动代码之前，`779d1b4`）：fmt 与 clippy 退出 0，测试 95 个结果行、5559 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里），与 P1 写的基线一个数也不差，所以它就是 M1b 的基线。同一时点的数照旧：`Cargo.lock` 520 个包、`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行、带本机账户名的文件 26 个；`crates/rurge-api/src/routes/modules.rs`、`crates/rurge/src/cli/module.rs`、`docs/api/phase5.md`、`docs/acceptance/phase5-manual.md` 都还不存在。日志是工作区的 `gate-task-0-fmt.log`、`gate-task-0-clippy.log` 与 `gate-task-0.log`，细节在报告第 5 节。 | 本提交 |
| 2 | 1 | 核对：P5 ⑨ 写「紧接 `opts.remote = …` 写 `opts.modules = Some(modules.clone())`」，又说「启动前等来源的那一段（`wait_for_the_sources`）照 M1a 用 `disk_modules`」——代码里 `modules: Some(disk_modules(&data_dir))` 不在 `wait_for_the_sources`（`crates/rurge/src/cli/run.rs:1561`，它只收 `opts: &LoadOptions`、不写它），而在 `run()` 的 `LoadOptions` 字面量里（`run.rs:1718`，紧接 `remote` 的 `:1717`）。按代码做：任务 1 改的是 `run.rs:1718`、`:1866`（客户端挪成一个 `let`）与 `:1981`（`ApiContext`）三处；`wait_for_the_sources` 一行也不改，它靠 `opts` 拿到同一个 store。 | 本提交 |
| 3 | 3 | 核对：P10 的表说 `crates/rurge/tests/cli.rs` 的「第 119 ～ 139 行对各命令 `--help` 的检查」在「多一个 `module` 命令」时要「照新的命令补上」。那一行指的是 `help_names_a_credential_variable_and_leaves_its_value_out`（`cli.rs:100` ～ `131`，119 ～ 139 是它的后半与下一条用例的开头），它只查 `status --help` 与 `run --help` 两条，**不列举全部命令**：表里「若列举全部命令」这个前提不成立，任务 3 不补，那一行改判为照过。 | 本提交 |
| 4 | 0 | 核对：P3 ③ 要抽取的 `name_of(fields, fallback_name)`（`crates/rurge-config/src/module/read.rs`）与 `crates/rurge-engine/src/modules.rs:247` 已有的私有 `name_of_url(url)`（URL 的最后一段，给缺省名字用）不是同一个函数。名字不冲突，两个都留着、都不改名；任务 0 只在 `read.rs` 里加 `name_of`。 | 本提交 |
| 5 | 0 | 执行者的裁定：`ModuleStore::read` 与写的一侧共用新的私有 `load_state`（`fs::read` + `parse` + S4 的键检查），`read()` 的结果与错误文字一个字不变，`input_of` 只把状态换成 `ModuleInput`。S4 的检查从 `input_of` 挪进 `load_state`：写的一侧也要拦下不是 64 位小写十六进制数字的键，`modules/<key>.sgmodule` 会因它走出 `modules/`。 | 本提交 |
| 6 | 0 | 执行者的裁定：`update` 从 `modules.json` 里读到的 URL 如果解析不了（手改坏了状态），答 `Refused`，文字是 M1 的 `the url cannot be read: <url::ParseError>`；计划没有说这一支。`install` 只存 `Url::parse` 之后的 `as_str()`，正常写下的状态走不到这里。 | 本提交 |
| 7 | 0 | 执行者的裁定：`spawn_blocking` 交回 `JoinError`（只有任务被取消才会发生，代码里没有这样做的路径）时答 `State`，文字用 M9 的 `the module state cannot be written: <JoinError>`：这一次改没有落下。 | 本提交 |
| 8 | 0 | 执行者的裁定：判据里 `git grep -n 'resource_client(' crates/*/src` 的结果与开工时差一处——`crates/rurge-engine/src/modules.rs` 的测试模块里多一次（测试要一个真下载的客户端，`store_with_client`）。`crates/rurge/tests/sockets.rs` 的扫描读到第一个 `#[cfg(test)] mod` 为止，`LISTED` 不改、那一条照旧绿；生产代码里没有新调 `resource_client(`，没有新建设套接字，也没有问解析库。 | 本提交 |
| 9 | 0 | 修正第 1 轮（协调者评审 `6f9dabc` 的意见）。① 以两个 BOM 开头的模块文件：载入是 `read_file` 去掉 BOM 的字节、`read_text` 再去掉一个 `'\u{FEFF}'` 字符，按 `#!name` 叫它；`module_head` 只去字节，读到的第一行以 `'\u{FEFF}'` 开头、不是头，叫它缺省名字，按列表里的名字 `update` 与 `remove` 都是 M7（P3 ③ 要两边的名字一样）。P3 ② 列的读法只有「去掉开头的 BOM 字节」，漏了 `read_text` 开头的那一步，是计划的错。`module_head` 解码之后同 `read_text` 再去一个 BOM 字符；`the_head_of_a_downloaded_module` 加两个 BOM 的断言，先红。② 用例 4 只试了 `set_enabled`、`set_arguments` 与 `remove`，派工单写的是「每一种改法」：补 `install`（不建 `modules/`、不写文件）与 `update`（不发请求）；代码本来就对，用一次改坏验证（`install` 先写模块文件、后读状态）代替先红。③ `remove` 判断「别的已安装模块也叫这个名字」时，文件已经不在的项也算（读不成给缺省名字），设置于是留下，之后再装一个同名的就是启用的、带着旧的参数值；载入与按名字找都不算这样的项（P4 ⑨）。改成只算文件是普通文件的；`remove_deletes_the_file_the_entry_and_the_setting` 加两段断言（另一个有文件的同名模块留下设置；文件不在的不算，设置删掉），后一段先红；同一处说「本地模块留下设置」的注释换成说这里做的事。④ `remove` 在 `spawn_blocking` 交回之后、拿着锁在运行时的线程上删模块文件，挪进闭包（P4 ②）；行为不变，不加用例。用例的条数不变 | 本提交 |
| 10 | 0 | 协调者评审任务 0（`601c884`、`6f9dabc` 与修正第 1 轮的 `35c5428`）。**核过的**：`601c884` 只改计划（第 1 ～ 4 行），四行核对都对，第 2 行（P5 ⑨ 的接线在 `run()` 的 `LoadOptions` 字面量里，不在 `wait_for_the_sources`）与第 3 行（`cli.rs` 的那一条只查 `status --help` 与 `run --help`）任务 1、3 的派工单照它们写；`6f9dabc` 只改派工单列的三个代码文件与计划（第 5 ～ 8 行），`Cargo.lock` 与各 `Cargo.toml` 没有变；两份门禁日志重数是 95 / 5559 / 0 / 33（开工前，即 M1b 的基线）与 95 / 5575 / 0 / 33，fmt 与 clippy 退出 0，没有以 `STATUS_` 退出的测试二进制（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；「表后的原文」M1 ～ M12 在代码里一字不差；十七条用例的名字与派工单相同；会话记录里每一组都是先写用例、跑红、再实现，红在派工单说的地方；并发那一条拿掉两处锁之后三次都红（红在两个写撞同一个 `modules.json.tmp`，同样说明没有锁不行），改回之后 20 / 20；三个 `#[cfg(unix)]` 块逐行对照过 `crates/rurge-dns/src/fakeip/file.rs`，本机编译不到，只有 CI 编译；提交说明没有控制字符、弯引号与署名行；计划的新行每行五个竖线、没有弯引号；带本机账户名的文件 26 个；`git diff --check` 没有输出。**执行者的裁定**：第 5 行（读与写共用 `load_state`，S4 的键检查挪进去，拦下会走出 `modules/` 的键）、第 6 行与第 8 行（判据写得太宽，是协调者的）照执行者的做法；第 7 行补一句：`spawn_blocking` 交回的 `JoinError` 也来自闭包里的 panic，不只是取消，答复一样，不改。**执行者的顾虑**：第 1 条照实记、等 CI；第 3、4 条是计划定的次序（重装时状态写不成留下新文字与旧时间，删不掉的模块文件留着、不被列出），不改。**找到的四处**（修正第 1 轮，第 9 行）：两个 BOM 时 `module_head` 与载入给的名字不同（P3 ② 列的读法漏了 `read_text` 开头那一步，是计划的错）；用例 4 没有试 `install` 与 `update`；`remove` 把文件已经不在的同名项算作另一个模块，设置因此留下；`remove` 在运行时的线程上删文件。修正第 1 轮之后：`35c5428` 只改 `read.rs`、`modules.rs` 与计划（第 9 行与派给它的一字不差）；两份红的日志在改代码之前跑出、红在新加的那一句（`red-task-0-fix1-bom.log` 06:08，`module_head` 交回的名字是 `fallback`；`red-task-0-fix1-remove.log` 06:13，`Router` 的设置还在），改后绿；`install` 先写模块文件、后读状态的改坏验证红在 `an install made modules/`，改回之后绿，那三行的次序同 `6f9dabc`；`remove` 的 `any` 与 `find_installed_in` 共用新的 `is_installed_file`，删文件挪进闭包，注释照派给它的原文；派给它的那段断言与这条用例里已有的局部变量 `key` 撞名（遮住帮手 `key(n)`，编不过），错在协调者给的代码，执行者把那个局部变量改名 `kept`（三行），报告写了、提交说明没有写；fmt 与 clippy 退出 0（clippy 重新检查了十七个 crate），两个 lib 各 22 条通过、条数不变；协调者在 `35c5428` 上自己跑了 `cargo fmt --all --check`（退出 0）与 `cargo test -j 4 --workspace --lib -- module::read::tests:: modules::tests::`（22、22 条通过）。修正第 1 轮没有跑全量（只动这两个文件里的三个函数与两条用例），任务 1 的门禁连同它们一起跑。**协调者的裁定**：① 接受任务 0。② 下一步：任务 1（查与启用、守护进程的接线） | 本提交 |
| 11 | 1 | 任务 1 做完（查与启用、守护进程的接线）。新增 `crates/rurge-api/src/routes/modules.rs`（`list` 在 `:33`、`modules_json` 在 `:41`、`item` 在 `:57`、`modified` 在 `:87`、`detail` 在 `:101`、`module_text` 在 `:129`、`set_enabled` 在 `:144`、`requested_changes` 在 `:178`、`module_error` 在 `:198`）；`crates/rurge-api/src/lib.rs` 的 `ApiContext` 与 `Shared` 多 `modules`、路由改成 `get(...).post(...)` 并加 `/v1/modules/detail`；`routes/mod.rs` 加 `pub mod modules;`；删掉 `routes/misc.rs` 的 `modules`；`routes/profiles.rs` 加 `impl From<ReloadReport> for ReloadJson`，`reload` 改用它。三个端点：`GET /v1/modules` 用一次 `app.engine.runtime()` 的 `config.modules` 生成，`enabled` 与 `available` 各用一个 `BTreeSet<&str>` 收名字再排，`modules` 的次序同 `Config::modules`，一项九个键加 `sections` 或 `load-error`、不出现 `applied`；`GET /v1/modules/detail` 按名字找（区分大小写、第一个），没有是 404 A2、没有 `name` 是 axum 的 400，`text` 先看元数据长度、再读、去掉开头的 BOM 字节、不是 UTF-8 为 `null`，缺省经 `redact_profile`；`POST /v1/modules` 先看 store（无则 501 A9），原始字节读成 `Value`、不是对象或空对象或值不是布尔是 400 A1，名字不在 `available` 里是 400 A2（按名字次序第一个），写状态之后重载一次、答 `ReloadJson`，400 与 500 不重载不写。七条用例在 `crates/rurge-api/tests/api.rs:4807` 起：组 (a) 的两条先红在 `body["enabled"]`（`left: Array []`，`right: Array [String("A")]` 与 `[String("C")]`，日志 `red-task-1-a.log`），实现 `list` 之后绿（`green-task-1-a.log`）；组 (b) 的两条先红在 `detail` 交 404（`left: 404`、`right: 200`）与它的错误文字（骨架占位里名字为空），日志 `red-task-1-b.log`，实现 `detail` 之后绿（`green-task-1-b.log`）；组 (c) 的写与拒两条先红在 501 A9（`left: 501`、`right: 200` / `400`），日志 `red-task-1-c.log`，实现 `set_enabled` 之后绿（`green-task-1-c.log`）。守护进程：`crates/rurge/src/cli/run.rs:1863` 的客户端挪成一个 `let client`、`ProfileSources::production(..., client.clone())`、`:1882` 按 `rt.no_network` 建 store、`:1888` 写 `opts.modules`、`:1999` 给 `ApiContext`；`:1715` ～ `:1719` 的注释改成说实话（`:1720` 的 `disk_modules` 一行不改）。夹具：`crates/rurge-api/tests/api.rs:298` 建带客户端的 store，`:300` 把 `load_options()` 的 `modules` 设成它，`from_text` 与 `ApiContext` 用同一份。另一处现有用例照 P10 改：`features_collections_stop_and_unknown_paths` 的期望多 `"modules": []`。门禁：第一遍 fmt 检查失败（自己写的三处格式），`cargo fmt --all` 之后按树三步重跑（日志 `gate-task-1-final-fmt.log`、`-final-clippy.log`、`-final.log`），之后又改了两处注释（`modified` 的参数名、`run.rs` 注释里的一个非 ASCII 序号），再按最终的树重跑，日志 `gate-task-1-final2-fmt.log`、`-final2-clippy.log`、`-final2.log`：fmt 与 clippy 退出 0，测试 95 个结果行、5582 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里）；没有以 `STATUS_` 退出的测试二进制，跑完没有留下的 `rurge.exe`。`--test sockets`（6 条）与 `--test cli -- run::`（137 条）各自绿，日志 `green-task-1-d.log`、`green-task-1-d-cli.log`；七条用例一起跑绿，日志 `green-task-1-modules.log`。`Cargo.lock` 没有变（520 个 `[[package]]`），`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行、带本机账户名的文件 26 个。 | 本提交 |
| 12 | 1 | 协调者的裁定：订正 P5 ⑩ 的 `ModuleStore::new`。夹具的 store 是 `ModuleStore::with_client(dir.path().to_path_buf(), resource_client().unwrap())`（`resource_client` 出自 `rurge_engine::stack`，`crates/rurge-api/tests/api.rs` 的 `profile_sources` 已在用）：任务 2 的装与更新的用例要经这个 store 从回环上的 `TestServer` 下载，没有客户端它们只会得到 M3。`resource_client()` 建客户端时不发任何请求，根证书每个进程只读一次，现有的 `install` 与 `update` 用例不受影响。 | 本提交 |
| 13 | 1 | 与计划有出入：`module_changes_need_a_store` 没有红过。骨架里 `set_enabled` 已经交 501 A9（`NO_STORE` 就是 A9 的文字），`list` 在组 (a) 已经实现，所以这一条在骨架阶段就绿；派工单写明这一半红不了、照实写。它之后照旧绿（`green-task-1-modules.log`）。 | 本提交 |
| 14 | 1 | 协调者评审任务 1（`f30a447` 与订正行号的 `375c7f5`）。**核过的**：`f30a447` 只改派工单列的七个代码文件与计划（第 11 ～ 13 行），`crates/rurge-engine/`、`crates/rurge-config/`、`Cargo.lock` 与各 `Cargo.toml` 没有变；`375c7f5` 只改第 11 行的一个行号，`run.rs:1720` 确是 `modules: Some(disk_modules(&data_dir))` 那一行；两份门禁日志（`gate-task-1-final.log` 与改过两处注释之后的 `gate-task-1-final2.log`）重数都是 95 / 5582 / 0 / 33，fmt 与 clippy 退出 0，没有以 `STATUS_` 退出的测试二进制（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），第一遍 fmt 检查失败的日志 `gate-task-1-fmt.log` 留着；「表后的原文」A1、A2、A9 在代码里一字不差；七条用例的名字与断言同派工单；会话记录里每一组都是先加用例、跑出红的日志，再写实现，红在派工单说的地方（组 (c) 之前先写了 `From<ReloadReport> for ReloadJson`，它不改骨架交的 501，不影响红）；`run.rs` 的下载客户端只建一次（`resource_client_with(` 一处，`:1863`），store 按 `rt.no_network` 建，`opts.modules` 紧接 `opts.remote`，`ApiContext` 拿的是同一个；`git grep -n 'resource_client(' -- 'crates/*/src/*'` 7 处，同任务 0 交回时；`misc::modules` 0 处；两份提交说明没有控制字符、弯引号与署名行；计划的三行每行五个竖线、没有弯引号与控制字符；带本机账户名的文件 26 个；`git diff --check` 没有输出。协调者在 `375c7f5` 上自己跑了 `cargo fmt --all --check`（退出 0）与 `cargo test -j 4 --workspace --test api -- modules_ module_detail post_modules module_changes features_collections`（8 条通过）。**修正记录的订正**（以本行为准）：第 11 行「第一遍 fmt 检查失败（自己写的三处格式）」应为六处（`gate-task-1-fmt.log` 里 `routes/modules.rs` 两处、`api.rs` 四处，报告第 5 节写的也是六处）；第 12 行末句「现有的 `install` 与 `update` 用例不受影响」把派工单的话转述错了，派工单写的是「不调 `install` 与 `update` 的现有用例不受影响」（`api.rs` 里还没有装与更新的用例，它们在任务 2）。**执行者的顾虑**：① 判据里的 `crates/*/src` 是照 Git Bash 写的，在那里由 shell 展开成各 crate 的 `src` 目录；PowerShell 不展开，执行者照意思跑的 `-- 'crates/*/src/*'` 结果相同（7 处），计划不改。② 带两个 BOM 的文件，`detail` 在 `sensitive=1` 时的 `text` 以 `\u{FEFF}` 开头，那是文件里本来有的第二个；缺省时 `redact_profile` 逐行做、把行首的 `\u{FEFF}` 当作空白（`crates/rurge-config/src/redact.rs` 的 `is_blank`），脱敏不受它影响；`detail` 按载入给的名字找模块，不从这份文字取名字。不改。③ `detail` 不读 `app.modules`（读代码可见），`modules: None` 时照常答，不加用例。④ `enabled` 只列找到的模块是 P5 ⑤ 定的，不改。**另记**：`routes/misc.rs` 文件头的第一句由 "Empty phase-1 collections" 改成 "Phase-1 empty collections"，意思不变，派工单没有要，不改回；`routes/modules.rs` 里 `modules_json` 的文档注释说它是 `list` 与 `detail` 两者的答复，`detail` 用的是 `item`，任务 2 改这个文件时顺手改正。**协调者的裁定**：① 接受任务 1。② 下一步：任务 2（rurge 专有的四个端点与更新之后的资源） | 本提交 |
| 15 | 2 | 任务 2 做完（四个 rurge 专有的端点与更新之后的资源）。`crates/rurge-api/src/routes/modules.rs`：文件头补四个端点、`BAD_ARGUMENTS_BODY` 在 `:33`、`MAX_ARGUMENT_BYTES` 在 `:39`、`modules_json` 的文档注释改成只说 list（`:49`）、`store_of` 在 `:218`（四个端点都先看它，没有 store 是 501 A9，先于读请求）、`refresh_module_resources` 在 `:228`、`requested_string` 在 `:252`（A3 与 A4 两句话由 `field` 拼出）、`requested_arguments` 在 `:271`、`install` 在 `:302`、`update` 在 `:322`、`remove` 在 `:340`、`arguments` 在 `:368`；`crates/rurge-api/src/lib.rs:148` ～ `:155` 四条路由放在别的 `/v1/rurge/…` 之后；`crates/rurge-api/src/routes/resources.rs:18` 的 `UPDATE_LIMIT` 改 `pub(crate)`。四条的次序：先 store（501 A9）、再把原始字节读成 `Value`（A3 / A4 / A5 的固定文字，不引请求）、`arguments` 再按「形状 → `Config::modules` 里第一个相等的名字（没有是 A2）→ 按名字次序逐个看参数（A6 / A7 / A8，`null` 不查后两个）」；`remove` 的 `keep_setting` 是正在用的配置里有一个 `ModuleKind::Local`、名字相等的模块；成功之后 `app.control.reload().await` 一次，`install` 与 `update` 答 `{"name", "reload"}`、`remove` 与 `arguments` 答 `{"reload"}`，400 与 500 都不重载。九条用例在 `crates/rurge-api/tests/api.rs`：`ROUTER_MODULE` 在 `:5082`、`modules_state_path` 在 `:5085`、`modules_dir` 在 `:5091`、`ARGUMENTS_MODULE` 在 `:5410`，九条用例依次在 `:5099`、`:5136`、`:5198`、`:5259`、`:5354`、`:5416`、`:5465`、`:5565`、`:5608`。红的顺序与样子：组 (a) 的两条红在 501（`left: 501`、`right: 200` / `400`，日志 `red-task-2-a.log`），token 那一条同样红在 501（`red-task-2-a-token.log`），实现 `install` 之后三条绿（`green-task-2-a.log`）；组 (b) 的两条红在 501（`red-task-2-b.log`），实现 `update` 与 `remove` 之后绿（`green-task-2-b.log`）；组 (c) 的两条红在 501（`red-task-2-c.log`），实现 `arguments` 之后绿（`green-task-2-c.log`）；组 (d) 写的时候两个端点已经实现，跑起来即绿（`green-task-2-d.log`），没有红过，理由见第 17 行；组 (e) 红在等 `/only.list` 的那一步超时（`/only.list was not updated in time`，10.66 秒，日志 `red-task-2-e.log`），实现 ⑦ 之后绿（`green-task-2-e.log`）。九条与任务 1 的七条一起跑绿（`green-task-2-all.log`，16 条）。带等待的那一条单独循环跑 25 次全过（`loop-task-2-e.log`）。改坏验证：把 `update` 里那一行 `refresh_module_resources(&app, &installed.name);`（`routes/modules.rs:330`）注释掉，用例停在同一条断言（`/only.list was not updated in time`，10.26 秒，日志 `broken-task-2-e.log`），改回来之后绿。门禁：第一遍 `cargo fmt --all --check` 失败（8 处 Diff，退出 1；日志 `gate-task-2-fmt.log` 是被第二遍覆盖之后照第一遍的输出重写的，通过的那一份在 `gate-task-2-fmt-rerun.log`，见第 17 行），`cargo fmt --all` 之后重跑通过；clippy 退出 0（`gate-task-2-clippy.log`）；全量测试 `gate-task-2.log` 里 94 个结果行、5579 通过、0 失败、33 忽略，退出 101——`-p rurge-engine --test outbounds_tuic` 打了 11 条 ok 之后以 `STATUS_HEAP_CORRUPTION`（`0xc0000374`）退出（`CLAUDE.md`「这台开发机」记的偶发，单独重跑那一个二进制 12 条全过、退出 0，`gate-task-2-rerun-tuic.log`），合起来是 95 个结果行、5591 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里）。跑完没有留下的 `rurge.exe`。`Cargo.lock` 没有变（520 个 `[[package]]`），`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行。 | 本提交 |
| 16 | 2 | 协调者的裁定（订正 `task-2-brief.md` 里 `an_update_refreshes_the_resources_only_the_module_uses` 的做法）：`seed` 先写好 `modules/<key>.sgmodule` 与 `modules.json`（这个模块启用、`installed[key]` 是它的 URL），并照 `api_with_sets` 用 `rurge_net::testing::seed_cache` 把 `/only.list` 与 `/both.list` 的副本写进缓存、检查时间是十分钟之前，而不再「等两份都下载过一次」：这样启动时两份都不下载，之前的请求数都是 0，比等下载确定。等 `/only.list` 用这条用例自己的 10 秒循环（每 50 毫秒看一次），不改 `wait_until` 的 5 秒；之后固定等 1 秒看 `/both.list` 照旧是 0。 | 本提交 |
| 17 | 2 | 执行者的裁定（顾虑列在报告里）：① `install` 的 ⑦（`replaced` 时更新资源）与 `update` 的 ⑦ 是同一段 `refresh_module_resources`，它在组 (e) 才写，所以组 (a) 的 `install` 先不带它；九个用例里没有一条试「同一个 URL 装第二次之后的资源」，⑦ 的证在组 (e) 那一条。② `a_broken_state_answers_500_and_is_left_as_it_is` 写在组 (c) 之后，那时两个端点已经实现，跑起来即绿、没有红过：它在骨架阶段会红在 501，但那是别的用例的日志，不是这一条的。③ `remove_keeps_the_setting_another_module_of_the_name_uses` 里 `modules.json` 的那一项多出 `"arguments": {}`（store 新建或规整一项时写下它的缺省），所以断言比的是 `enabled`，不是整个对象；错在用例的期望，不在 store。④ 第一遍 fmt 失败的日志被我第二遍写进了同一个文件名（应写 `gate-task-2-fmt-rerun.log`），现在 `gate-task-2-fmt.log` 是照第一遍的输出重写的，通过的那一份在 `gate-task-2-fmt-rerun.log`。⑤ A8 的文字里用 `{MAX_ARGUMENT_BYTES}` 而不是写死的 4096，渲染出来与「表后的原文」一字不差（用例按 4096 断言）。 | 本提交 |
| 18 | 2 | 修正第 1 轮（协调者评审 `59376f8` 的意见）。① `install` 交回 `replaced: true` 时更新只有这个模块引用的资源（P6 ③，设计第 13 节与第 22 节第 18 条「更新（与重装同一个 URL）之后」）没有用例：九条里只有 `update` 走到 `refresh_module_resources`，拿掉 `install` 里那一段不会有一条变红（执行者在顾虑里提了）。`an_update_refreshes_the_resources_only_the_module_uses` 的末尾接一段：同一个 URL 再装一次，答复的名字是 `Router`、模块又下载一次，至多等 10 秒 `/only.list` 的请求数变成 2，再固定等 1 秒 `/both.list` 照旧是 0；用例的文档注释补一句。代码本来就对，用一次改坏验证（临时拿掉 `install` 里 `if installed.replaced` 那一段）代替先红，红在新加的那一步等待；之后单独循环跑二十次以上。② `a_broken_state_answers_500_and_is_left_as_it_is` 没有红过：派工单把它排在组 (d)、说「红的是另两个端点」，可那两个端点在组 (b)、(c) 已经实现，这一条写出来就是绿的，是协调者排的次序错，不是执行者的错。补两次改坏验证：临时让 `arguments` 把 store 的错一律答 400，红在 `/v1/rurge/modules/arguments` 那一次的 500；改回，再对 `remove` 做同样的一次，红在 `/v1/rurge/modules/remove` 那一次；改回。产品代码不改，用例的条数不变 | 本提交 |
| 19 | 2 | 协调者评审任务 2（`59376f8` 与修正第 1 轮的 `8c5e274`）。**核过的**：`59376f8` 只改派工单列的四个代码文件与计划（第 15 ～ 17 行），`crates/rurge-engine/`、`crates/rurge-config/`、`crates/rurge/`、`Cargo.lock` 与各 `Cargo.toml` 没有变；门禁日志 `gate-task-2.log` 重数是 94 个结果行、5579 通过、0 失败、33 忽略，`outbounds_tuic` 以 `STATUS_HEAP_CORRUPTION` 退出（本机的偶发），单独重跑的 `gate-task-2-rerun-tuic.log` 12 条通过，合起来 95 / 5591 / 0 / 33（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），fmt 的重跑与 clippy 退出 0；「表后的原文」A1、A2、A5、A6、A7、A9 在代码里一字不差，A3、A4 由 `requested_string` 按字段名拼出、A8 由 `MAX_ARGUMENT_BYTES` 拼出，渲染出来的文字由用例逐字断言（报告第 6 节说 A3、A4 在代码里一字不差，不准）；九条用例的名字同派工单；会话记录里组 (a) ～ (c) 与 (e) 都是先加用例、跑出红的日志，再写实现，红在派工单说的地方，(e) 的改坏验证注释掉的是 `update` 里那一行；四个端点的检查次序、`arguments` 的 A6、A7、A8 的次序、`remove` 的 `keep_setting` 与 `refresh_module_resources` 的挑法同派工单；提交说明没有控制字符、弯引号与署名行；计划的三行每行五个竖线、没有弯引号与控制字符；带本机账户名的文件 26 个；`git diff --check` 没有输出。**执行者的裁定**（第 17 行）：①、③、⑤ 照执行者的做法；② 错在协调者派工单的次序（组 (d) 排在两个端点实现之后，却说「红的是另两个端点」），修正第 1 轮补改坏验证；④ 第一遍 fmt 的日志被第二遍盖掉、事后照输出重写，违反派工规矩「重跑写新的日志」，照实记。**执行者的顾虑**：第 1、2 条进修正第 1 轮；第 3 条不成立：store 的 `remove`（`35c5428`）在 `keep_setting` 为假时自己看还有没有别的已安装模块叫这个名字，有就留下设置，API 传的 `keep_setting` 只补本地模块那一种，两样合起来是 P4 ⑧ 与 P6 ④（设计第 22 节第 15 条订正了第 10.4 节）；第 4 条是设计第 13 节按名字的口径，不改。修正第 1 轮之后：`8c5e274` 只改 `crates/rurge-api/tests/api.rs` 与计划（第 18 行与派给它的一字不差），`git diff 59376f8 8c5e274 -- crates/rurge-api/src` 没有输出；`an_update_refreshes_the_resources_only_the_module_uses` 末尾接的那一段与文档注释同派给它的代码，拿掉 `install` 里 `if installed.replaced` 那一段的改坏验证红在 `/only.list was not updated in time after the install`（`broken-fix1-task-2-install.log`，11.44 秒），改回之后绿，单独循环 25 / 25；`a_broken_state_answers_500_and_is_left_as_it_is` 的两次改坏验证分别红在 `/v1/rurge/modules/arguments` 与 `/v1/rurge/modules/remove` 那一次（`left: 400`，`broken-fix1-task-2-arguments.log`、`broken-fix1-task-2-remove.log`），改回之后绿；fmt 与 clippy 退出 0，16 条 API 用例通过；提交说明没有控制字符、弯引号与署名行。协调者在 `8c5e274` 上自己跑了 `cargo fmt --all --check`（退出 0）与 `cargo test -j 4 --workspace --test api -- module install_ update_and_remove remove_keeps arguments_ a_broken_state an_update_refreshes`（16 条通过）。修正第 1 轮没有跑全量（只动一条用例），任务 3 的门禁连同它一起跑。**协调者的裁定**：① 接受任务 2。② 下一步：任务 3（`rurge module` 的九个子命令） | 本提交 |
| 20 | 3 | 任务 3 做完（`rurge module` 的九个子命令）。`crates/rurge/src/cli/api_client.rs`：`ClientError::Timeout(Duration)` 在 `:43`、显示是 `timed out after <limit.as_secs()> s`、`post_within` 在 `:118`，`call` 收一个 `limit`，`get` 与 `post` 传 `TIMEOUT`（5 秒，行为不变），`install` 与 `update` 传 `LONG_CALL`（60 秒），其余调用照旧；文件头那句改成说缺省 5 秒、`post_within` 另给时限。`crates/rurge/src/cli/control.rs`：`client` 在 `:147`、`expect_2xx` 在 `:157`、`block_on` 在 `:182` 改 `pub(crate)`，`print_reload` 在 `:193`（`ok` 时为真打 `rurge reload` 那一行、退 0；否则 `after_change` 为假打旧那一行、为真打 C5，退 1），`reload` 改用 `print_reload(&body, false)`，输出与退出码一个字不变。新文件 `crates/rurge/src/cli/module.rs`：`LONG_CALL` 在 `:19`、参数结构在 `:22` 起、自动生成的帮助（C7）在 `:28` 起的各变体与 `ShowArgs::sensitive` 上、`run` 在 `:113`、`list` 在 `:129`、`one_line`（C1）在 `:146`、`time_of`（C2）在 `:168`、`outcome` 在 `:175`、`sections_of`（收进 `BTreeMap<String, u64>`）在 `:185`、`sections_text`（空表是 `no line`）在 `:198`、`show` 在 `:211`（`byte_serialize` 编码名字，`--sensitive` 加 `&sensitive=1`）、`print_one`（C3）在 `:233`、`once_each` 在 `:291`、`quoted` 在 `:302`、`set_enabled` 在 `:312`、`set` 在 `:336`、`unset` 在 `:357`、`change_arguments` 在 `:379`、`install` 在 `:408`、`update` 在 `:434`、`remove` 在 `:460`、`utc` 在 `:485`、`shown` 在 `:514`、`argument_value` 在 `:529`。`crates/rurge/src/cli/mod.rs` 加 `pub mod module;`（`mitm` 与 `network` 之间）；`crates/rurge/src/main.rs` 的 `Command::Module` 在 `Mitm` 之后、派发 `cli::module::run(args)`。`crates/rurge/tests/cli.rs` 的 `mod run` 末尾新的 `mod modules` 在 `:9381`：`module` 帮手在 `:9385`、`state` 在 `:9398`、`read_state` 在 `:9410`、`utc_shaped` 在 `:9416`、`A` 在 `:9434`，九条用例依次在 `:9437`、`:9518`、`:9539`、`:9576`、`:9617`、`:9671`、`:9718`、`:9772`、`:9793`。红的顺序与样子：骨架先写（`Timeout(Duration)`、`call` 收 `limit`、`post_within` 先仍传 `TIMEOUT`、`utc` 交回空串、`shown` 原样交回、`argument_value` 一律交回错、`run` 的每一支 `bail!("not done yet")`），现有用例照旧绿；组 (a) 红在 `it waited 5.0053308s`（`red-task-3-a.log`），改成传 `limit` 之后绿（1.02 秒，`green-task-3-a.log`）；组 (b) 三条一起红（`left: ""` 对 `right: "1970-01-01 00:00:00 UTC"`、`left: "\u{1b}[2J"` 是真的 ESC、`Err("not done yet")`，`red-task-3-b.log`），之后绿（`green-task-3-b.log`）；组 (c) 三条红在 `error: not done yet`、退出码 2（`red-task-3-c.log`），实现 `list` 与 `show` 之后绿（`green-task-3-c.log`）；组 (d) 三条同样红在 `not done yet`（`red-task-3-d.log`），实现 `enable`、`disable`、`set`、`unset` 之后绿（`green-task-3-d.log`）；组 (e) 三条同样（`red-task-3-e.log`），实现 `install`、`update`、`remove` 之后绿（`green-task-3-e.log`）。循环：`a_call_waits_as_long_as_it_is_given` 21 / 21（`loop-task-3-a.log`），第 4 条 21 / 21 与第 5 条 21 / 21（`loop-task-3-e-module_install_update_and_remove_print_what_they_did.log`、`loop-task-3-e-module_install_waits_longer_than_5_seconds.log`）。改坏验证：把 `install` 的 `post_within(…, LONG_CALL)` 换成 `post`，第 5 条红在 `error: cannot reach rurge at http://127.0.0.1:7182: timed out after 5 s`、退出码 1（`broken-task-3-e.log`），改回之后绿。帮助：`module --help` 与九个子命令的 `--help` 的说明对着 C7 逐句看过，一字不差（`show --help` 的 `--sensitive` 也是 C7 那一句）；`rurge --help` 的命令表多一行 `module`，P10 表的「第 119 ～ 139 行对各命令 `--help` 的检查」不列举全部命令，不用补（第 3 行）。门禁：`cargo fmt --all --check` 第一遍失败（自己写的几处格式，`gate-task-3-fmt.log`），`cargo fmt --all` 之后重跑通过（`gate-task-3-fmt-rerun.log`）；clippy 第一遍报一条 `clippy::let_and_return`（新写的测试帮手 `installed_files`，`gate-task-3-clippy.log`），改掉之后重跑退出 0（`gate-task-3-clippy-rerun.log`）；改过代码之后按要提交的树三步重跑，`gate-task-3-final-fmt.log` 与 `gate-task-3-final-clippy.log` 退出 0，`gate-task-3-final.log` 95 个结果行、5604 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里），比任务 2 的基线多 13 条；没有以 `STATUS_` 退出的测试二进制，跑完没有留下的 `rurge.exe`。`Cargo.lock` 没有变（520 个 `[[package]]`），`unsafe_functions.rs` 的 `LISTED` 23 项、`sockets.rs` 的 `LISTED` 26 行。细节在报告 `task-3-report.md`。 | 本提交 |
| 21 | 3 | 协调者的裁定（`task-3-dispatch.md` 第 2 节「名字」）：P7 ③ 只写「先打 C4 的一行」，没有说那一行的名字取哪一边。`install` 与 `update` 写 API 答的 `name`（`update` 下载到的新文字可能改了 `#!name`），`enable` / `disable` / `set` / `unset` 写命令行给的；同一个名字或参数名写了两次只写一次；都经 `shown`。 | 本提交 |
| 22 | 3 | 协调者的裁定（同上第 2 节「`show` 的 `arguments:`」）：C3 只给了一个参数的例子。参数名之间用 `, `（同 `sections`），没有参数时那一行是 `arguments: none`；`header:` 之下每个字段一行、两个空格缩进、按键排，没有字段时 `header: none`。 | 本提交 |
| 23 | 3 | 协调者的裁定（`task-3-brief.md` 第 4 条的订正）：服务器换上的新文字同时把名字改成 `Router2`（`#!name=Router2`、`#!version=2`），所以 `update Router` 打出 `` updated `Router2` ``，之后 `list` 里是 `Router2`、带 `version 2`，再 `remove Router2` 打出 `` removed `Router2` ``。`task-3-brief.md` 原来写的是名字不变；名字不变时第 21 行那一条没有用例钉住（`update` 改成写命令行给的名字也不会有一条变红）。 | 本提交 |
| 24 | 3 | 执行者的裁定：`show` 的原文用 `str::lines()` 切行（按 `\n` 切、去掉行末的 `\r`；以换行结尾的原文不因此多打一个空行），每行经 `shown`，P7 ⑥ 要的就是这两件事。 | 本提交 |
| 25 | 3 | 执行者的裁定：`argument_value` 照接口交回 `String`（不是 `anyhow::Error`），`set` 用 `anyhow::Error::msg` 交给 `main`（`error: ` 加 C6、退出码 2，不发请求）；`set` 与 `unset` 的请求由同一个 `change_arguments` 拼，两者只差值与打印的动词。 | 本提交 |
| 26 | 3 | 协调者评审任务 3（`59fb32d`）。**核过的**：`59fb32d` 只改派工单列的六个代码文件与计划（第 20 ～ 25 行），`crates/rurge-api/`、`crates/rurge-engine/`、`crates/rurge-config/`、`Cargo.lock` 与各 `Cargo.toml` 没有变；门禁日志 `gate-task-3-final.log` 重数是 95 个结果行、5604 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），没有以 `STATUS_` 退出的测试二进制，`gate-task-3-final-fmt.log` 与 `gate-task-3-final-clippy.log` 退出 0；会话记录里最后一次改代码（04:58:16 UTC，`installed_files` 的 `let_and_return`）在三步重跑之前，之后只写了提交说明、计划与报告，门禁跑的就是提交的树；第一遍 fmt 与 clippy 的日志留着原样，重跑写进了新的文件；会话记录里组 (a) ～ (e) 都是先加用例、跑出红的日志，再写实现，五份红的日志红在派工单说的地方（(a) 等满 5 秒、(b) 骨架的三个返回值、(c) ～ (e) 是 `error: not done yet` 与退出码 2）；改坏验证（`install` 改用 `post`）红在 `timed out after 5 s`、退出码 1；三处循环各 21 / 21；「表后的原文」C1、C5、C6 的固定文字与 C7 的十一句在代码里一字不差，C3 里没有用例走到的几种（`header: none`、`arguments: none`、`load-error: `、`text: (cannot be read)`）与 C1 的 `no line`、`not applied: `、`unknown` 也都在，C2 的时间格式由 `utc_writes_the_time_in_utc` 的七个例子钉住，C3 与 C4 是代码拼出来的，例子的样子由用例断言（C3 除路径与时间两个值；C4 的七种里 `updated` 那一行照第 23 行是 `` updated `Router2` ``）；十三条用例的名字同派工单；读 API 的键与类型同任务 1 的答复（`header` 与 `sections` 是对象、`arguments` 是字符串的数组、`updated-at` 是秒或 `null`）；第 20 行写的行号逐个对过，都对；提交说明没有控制字符、弯引号与署名行；计划的六行每行五个竖线、没有弯引号与控制字符；带本机账户名的文件 26 个；`git diff --check` 没有输出。协调者在 `59fb32d` 上自己跑了 `cargo fmt --all --check`（退出 0）、`cargo test -j 4 --workspace --bin rurge -- cli::module:: cli::api_client::`（5 条通过）与 `cargo test -j 4 --workspace --test cli -- run::modules:: control_commands_end_to_end`（10 条通过）。**执行者的裁定**（第 24、25 行）：照执行者的做法；第 24 行说 `str::lines()` 去掉行末的 `\r`，不全对：它只去掉 `\r\n` 里的那一个，文末没有 `\n` 的单个 `\r` 留在最后一行（协调者用 rustc 1.89 试过：`"x\r".lines()` 交回 `["x\r"]`），经 `shown` 显示成 `\r`，比照 P7 ⑥ 去掉它更不会藏起东西，照执行者的。**执行者的顾虑**：第 1 条（`#!version=` 写成空串时 `list` 没有 `, version …` 那一段，与没有 `#!version` 一样）是 C1 字面之外的一处取舍，照执行者的，它没有进修正记录，由本行记下；第 2、4 条是任务 1 定的做法，不改；第 3 条不用改：守护进程下载模块的时限是 `DOWNLOAD_TIMEOUT` 30 秒（`crates/rurge-engine/src/modules.rs:36`），`LONG_CALL` 的 60 秒够下载加一次重载，以后改那个时限要一起看 `LONG_CALL`。**协调者的裁定**：① 接受任务 3，没有修正轮。② 下一步：任务 4（模块的端到端用例与 `docs/api/phase5.md`） | 本提交 |
| 27 | 4 | 任务 4 做完（P8 ①②）。① `crates/rurge/tests/cli.rs` 的 `mod run::modules` 加 `a_module_installed_and_enabled_changes_where_a_request_goes`（第 9842 行起）与两个帮手 `recent`、`records_to`（第 9815、9825 行；`mod processes` 的那两个是那个模块私有的，没有改它）：两个 `TestServer`（`target` 在 `/x` 答 `ok`；`server` 在 `/block.sgmodule` 给 `#!name=Block`、`[Rule]` 一行 `IP-CIDR,127.0.0.1/32,REJECT,no-resolve`）、守护进程照 `rurge_run_online` 起、四步与 P8 ① 一样；第 3 步的请求记录有界地等它出现（至多 5 秒，每 50 毫秒查一次 `GET /v1/requests/recent`），断言 `rule` 是那一行、`policy` 是 `["REJECT"]`、`status` 是 `rejected`。**一写就绿**（`green-task-4-a.log`：1 passed；它只用任务 3 已有的子命令），所以另做改坏验证：把模块那一行换成不会命中的 `IP-CIDR,127.0.0.2/32,REJECT,no-resolve`（请求照旧只去 `127.0.0.1`），第 3 步红在 `a rejected request is answered with nothing: "HTTP/1.1 200 OK … ok"`（`red-task-4-b.log`），改回来。单独循环 20 次全过（`loop-task-4-a.log`）。② `docs/api/phase5.md`（新，LF，329 行）：开头一段（设计与两份计划、七个端点、沿用阶段 1 的鉴权与错误体）与一句粗体（M1 的提交都在本地、CI 没有见过；一台 Windows 11 x86-64 开发机上的一次运行、没有手工验收；Unix 上的权限本机编译不到）；`## M1 模块`之下十四个小节（`GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules`、四个 `POST /v1/rurge/modules/…`、`GET /v1/external_resources` 的 `fromModule`、更新之后的资源、数据目录、命令行、`rurge check --effective`、诊断、没有覆盖的）。`docs/README.md` 在 `docs/api/phase4.md` 那一项之后加一项。**门禁**（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）：`cargo fmt --all --check` 第一遍退出 1（测试里一处三行写成一行；`gate-task-4-fmt.log`），`cargo fmt --all` 之后重跑退出 0（`gate-task-4-fmt-rerun.log`）；`cargo clippy --all-targets -- -D warnings` 退出 0（`gate-task-4-clippy.log`）；`cargo test -j 4 --workspace --no-fail-fast` 退出 0（`gate-task-4.log`），**95 个结果行、5605 通过、0 失败、33 忽略**（基线 95 / 5604 / 0 / 33 加本任务的 1 条）。`Cargo.lock` 520 个包、一个字没变，各 `Cargo.toml` 没变。 | 本提交 |
| 28 | 4 | 与计划有出入的：无（P8 ① 的四步、两个 `TestServer`、`rurge_run_online` 与 `IP-CIDR,127.0.0.1/32` 的规则都照做了；P8 ② 的大纲都在）。一处写法上不同：等记录的那一段用 `tokio::time::sleep`（`mod run` 已有的写法）、步长 50 毫秒，不是阻塞的 `std::thread::sleep`。 | 本提交 |
| 29 | 4 | 执行者的裁定：① 记录里的 `rule` 断言成那一行原文（`IP-CIDR,127.0.0.1/32,REJECT,no-resolve`），`policy` 断言成 `["REJECT"]`；两者都是照着记录里实际写的样子定的（没命中被拒时 `rule` 是 `RuleEngine` 的 `raw`、`policy` 是策略链）。② `docs/api/phase5.md` 不写 JSON 对象的键在这次答复里的先后（`serde_json` 没有开 `preserve_order`，`json!` 的对象按键的字节序写出，不是代码里的书写次序）；只写 `modules` 数组的次序与两个名字表的次序（两者都有出处）。③ `updated-at` 写成"这个文件的修改时间"，并写明它不是 `modules.json` 里安装时记的 `updatedAt`：代码给的是 `modified`（`crates/rurge-api/src/routes/modules.rs` 的 `modified`），设计第 11.1 节也是这个意思，两个名字容易混。④ 文档里没有统计 `rurge module` 子命令的帮助原文（C7）与 `--effective` 的帮助原文以外的 clap 文本；C1 ～ C6 逐字照「表后的原文」。 | 本提交 |
| 30 | 4 | 修正第 1 轮（协调者评审 `f93cfb7` 的意见）。① `docs/api/phase5.md` 对着代码改十六处（`f93cfb7` 上的第 3、5、9、49、50、53、105、113、149、155、191、193、205、251、319、326 行）：`fromModule` 有值与 `--effective` 是 M1a 做的，`fromModule` 这个键阶段 1 起就有、恒为 `null`；Unix 上的权限 CI 也还没有编译过；两种模块的缺省名字照代码写全（本地的是文件名去掉 `.sgmodule`；已安装的只在 URL 路径的最后一段以 `.sgmodule` 结尾时用它，否则是 `module-<key 的前 8 个字符>`）；`#!desc` 与 `#!category` 是空的也是 `null`；`header` 只收带 `=` 的行，键去掉空白、转小写，同一个字段第一次的算数，不含 `#!include` 与 `#!MANAGED-CONFIG`；没有启用、读得成的模块也有 `sections`（启用之后要叠的行数），哪几种 `load-error` 不管启用与否都有；`install` 的状态读不了与模块文件写不成两种 500；`update` 与 `remove` 找名字时文件读不成也用缺省名字；参数的值出现在哪里、不出现在哪里照代码写全（`rurge check --effective` 的输出里有它）；`--watch` 监视的是目录，在 Profile 的目录里新放、删掉一个本地模块也触发重载（设计第 22 节第 21 条，`ce3af50`）；`rurge module list` 对没有启用、读得成的模块也列行数；`install` 失败时的输出最多到 `origin`；`load-error` 表补「带错误」那一行。② `crates/rurge/tests/cli.rs` 在 `watch_reloads_when_a_local_module_changes` 之后加 `watch_reloads_when_a_local_module_is_added`：Profile 拒绝 `127.0.0.0/8`、状态里先开着 `m`，守护进程起来之后才在 Profile 的目录里新放 `m.sgmodule`（一行 `IP-CIDR,127.0.0.0/8,DIRECT`，模块的行排在 `[Rule]` 最前），至多等 30 秒请求放行。代码本来就对，用一次改坏验证（临时让 `spawn_watcher` 只看名单上的文件本身、不看它们的目录）代替先红，红在 30 秒之后的 `the module put beside the profile was not picked up`；之后单独循环二十次以上，再跑全量门禁（任务 5 只改文档、不跑门禁，这是 M1 最后一次全量）。产品代码不改 | 本提交 |
| 31 | 4 | 协调者评审任务 4（第 27 ～ 29 行的 `f93cfb7` 与第 30 行的 `a273bb8`）。**核过的**：`f93cfb7` 只有新增（`crates/rurge/tests/cli.rs`、`docs/api/phase5.md`、`docs/README.md` 与计划三行），`crates/*/src/`、`Cargo.lock` 与各 `Cargo.toml` 没有变；门禁日志 `gate-task-4.log` 重数是 95 个结果行、5605 通过、0 失败、33 忽略（一台 Windows 11 x86-64 开发机上的一次运行，不是 CI），没有以 `STATUS_` 退出的测试二进制；fmt 第一遍退出 1、`cargo fmt --all` 之后的重跑退出 0（两份日志都在），clippy 退出 0；会话记录里最后一次改代码与文档（05:42:54 UTC）在三步门禁之前；用例的四步、第 3 步有界地等记录、两个帮手同派工单，提交里第 9848 行是单个反斜杠；`red-task-4-b.log` 红在第 3 步的第一条断言（`a rejected request is answered with nothing`）；提交说明没有控制字符、弯引号与署名行；带本机账户名的文件 26 个。**报告与第 27 行漏写的**：第一遍改坏验证用 PowerShell 的 `-replace` 写脏了模块那一行（报告写了 `red-task-4-a.log` 多一条 `W0003`），改回时又留下字面的反斜杠与 `n`，第一遍二十次循环（05:30 UTC）二十次全红在 `record["rule"]` 那一条断言（记录里的规则多了 `\n` 两个字符）；那份日志被第二遍循环开头的 `Remove-Item` 删了，只在会话记录里，报告与第 27 行只写了第二遍的二十次全过。不影响结论：执行者用改文件的工具改回（05:31 UTC）、重做了 `red-task-4-b.log` 与循环，提交的是改好的文字。**文档**：协调者对着代码逐条核了 `docs/api/phase5.md`，十六处与代码不符或说得不全（第 30 行列着）；其中第 193 行说 `--watch` 不监视目录，与代码不符，设计第 15 节的那一句也是这样写的、一直没有订正（M1a 计划第 45 行已经照代码定了）：协调者在 `ce3af50` 给设计第 22 节加第 21 条照代码订正，修正第 1 轮加新放一个本地模块的用例。**修正第 1 轮之后**：`a273bb8` 只改三个文件（`crates/rurge/tests/cli.rs` 加一条用例、`docs/api/phase5.md` 十六处、计划第 30 行），产品代码、`Cargo.lock` 与各 `Cargo.toml` 没有变；`docs/api/phase5.md` 与协调者先在模拟出的文档上跑过判据的那一份逐字节相同，第 30 行与派给它的一字不差，新用例除了所在模块的四格缩进与派给它的代码相同；`broken-fix1-task-4-watch.log`（`spawn_watcher` 只看名单上的文件本身）红在 31.27 秒之后的 `the module put beside the profile was not picked up`，改名单上的文件的那一条照旧绿，改回之后两条都绿，`--exact` 单独循环二十次全过；会话记录里最后一次改文件（06:55:54 UTC，计划第 30 行）在 fmt、clippy 与全量之前，之后只写了提交说明与报告；fmt 与 clippy 都退出 0；全量跑了三遍、三份日志都在：第一遍 93 个结果行、5570 通过（`rurge-proto-ssh --lib` 与 `rurge-engine --test egress` 两个测试二进制以 `STATUS_HEAP_CORRUPTION` 退出，单独重跑 31 条与 5 条全过），第二遍 95 / 5605 / 1 / 33（`rurge-external-tests --test outbound` 的 `a_program_that_exits_ends_its_whole_tree` 一次 `child-port never appeared`，单独重跑 7 条全过，延后第 1 行），第三遍 95 / 5606 / 0 / 33、退出 0（多的一条是新用例；一台 Windows 11 x86-64 开发机上的一次运行，不是 CI）；协调者在 `a273bb8` 上自己跑的 `cargo fmt --all --check` 退出 0，两条 `watch_reloads_when_a_local_module` 通过；提交说明没有控制字符、弯引号与署名行；带本机账户名的文件 26 个。报告说那条外部用例「同一处此前也见过同类失败」不准：阶段 2 / M8c 计划第 49 行记的是同一条用例的另一种症状（放掉的端口被并行用例拿走），这一次是它的孙进程没来得及写出端口文件。**协调者的裁定**：① 接受任务 4。② 第 29 行的四条裁定照执行者的做法。③ 延后第 1 行记第二遍全量里那一条偶发：照源码读，原因在测试一侧的帮手程序，与 M1b 的改动无关。④ 下一步：任务 5（收尾文档）；它只改文档、不跑门禁，M1 最后一次全量是修正第 1 轮的第三遍（95 / 5606 / 0 / 33） | 本提交 |
| 32 | 5 | 任务 5 做完（收尾文档）。只改文档，没有跑门禁（没有用例读这些文件），没有改代码、用例与任何 `Cargo.toml`。`docs/surge-compatibility-matrix.md`：1.5 节改了 L111、L113、L115、L116、L119、L120 与 L122 七行的文字（状态标记一个也没有动），在 L122 之后加了 10 行（总设计第 2.3 节第 1 ～ 10 条的读法与第 7.7 节；Surge 行为一栏写「手册没有写」、rurge 一栏 🟡、阶段 5），开头那一行加了新的「最近一次」与阶段 5 的一句，附录用 `count_matrix_file.py` 整张重数：579 行变成 589 行、🟡 从 139 变成 149（表里第 1 节与合计两行同改，最后一行是 `APPENDIX MATCHES`）。新的 `docs/acceptance/phase5-manual.md`：12 项 `M1/1` ～ `M1/12`，每一项在 Windows、Linux 与 macOS 上各做一遍。`docs/testing.md`：第 67 行之后加三行，三条过滤词各在本机跑过一次，分别是 22、12 与 10 条（日志在工作区的 `filters-task-5-lib.log`、`-api.log`、`-cli.log` 与合起来的 `filters-task-5.log`）。`docs/status.md`：`## 阶段 5（脚本与模块）` 与 `### M1（模块）` 一节。`CLAUDE.md`：只改阶段 5 那一条的末尾。`docs/requirements.md`：第 7 节阶段 5 加一行「状态」。`README.md` 与 `README_en.md`：路线图第 6 条与「当前状态」各一段。`docs/README.md`：手工清单一项。以及本表的六行。 | 本提交 |
| 33 | 5 | 协调者的裁定（三处，P9 没有写）：① 兼容性清单开头那一行末尾接一句阶段 5 的（M1 做完了、提交在本地、手工清单十二项）；② 附录那一段末尾接一句 2026-11-13 的重数（579 行变成 589 行、🟡 从 139 变成 149）；③ 两份 README 的「当前状态」各加一段写阶段 5 / M1。三处写的都是事实与数，不改任何状态标记。 | 本提交 |
| 34 | 5 | 执行者的裁定：兼容性清单的新行是 10 行——总设计第 2.3 节第 1 条（多个模块的叠加次序）与第 2 条（同一节出现两次）合成一行，第 9 条拆成两半（本地模块放在哪里写进 L111 的备注，新的一行只说「新发现与新装的缺省不启用」），其余第 3 ～ 8、10 条各一行共六行，第 7.7 节一行，共 10 行。 | 本提交 |
| 35 | 5 | 执行者的裁定：`docs/testing.md` 加三行而不是一行——`--test cli -- modules::` 那一条的说明里要写端到端用例用 `IP-CIDR,127.0.0.1/32,REJECT,no-resolve` 改变一个回环请求的去向，三行各带自己的 `#` 说明才写得下；三条都在本机跑过，条数写在说明里。 | 本提交 |
| 36 | 5 | 执行者的裁定：手工清单一项一行、三个平台各做一遍，用一张表（不是每个平台一张）：这些项三个平台做的是同一件事，只有文件权限（M1/9）与路径的写法不同；「结果」「日期」「系统版本」三栏按平台各填一次（写 W、L、M）。 | 本提交 |
| 37 | 5 | 执行者的裁定：手工清单 M1/1 用的规则是 `DOMAIN,<站点>,REJECT`，不是端到端用例里的 `IP-CIDR,127.0.0.1/32,REJECT,no-resolve`：那一条只命中发往回环的请求，而清单里的请求要发给一个真实的站点；127.0.0.1 那一条规则留在 `docs/testing.md` 的说明里，写的就是用例做的事。M1/7、M1/8 与 M1/11 的模块同理。 | 本提交 |
| 38 | 5 | 修正第 1 轮，改协调者评审第 32 ～ 37 行的三个提交（`9556e77`、`5b1fe92`、`434a325`）时对着代码与 M1 设计核出的十二处（二十处替换）：① 手工清单开头说 Unix 上 `0o600` 与 `0o700` 的用例「只在 CI 上编译、运行过」，M1 的提交 CI 没有见过，改成至今没有被编译、运行过；② `rurge module enable` 打的是 `` enabled: `Block` ``（`crates/rurge/src/cli/module.rs` 的 `set_enabled` 带冒号），「共用的前置条件」与 M1/1 写成了不带冒号的；③ M1 一节「前置条件」里哪几项放文件、哪几项要 `<模块 URL>` 与 `<站点>` 写得不对（3 ～ 6 不往 Profile 的目录里放文件，5、9 与 12 也用 `<模块 URL>`，6 也发 1 的那个请求）；④ M1/2 里「这三处之外」与后面 `modules.json` 那一句前后不一，「日志里没有它」也说过了头，照 M1 设计第 14 节分开写值出现在哪里（叠加之后的配置，规则的文字随请求记录、会话日志与 `GET /v1/rules` 出现；`modules.json`）与不出现在哪里（两个端点、`list`、`show`、诊断与载入时的日志）；⑤ M1/6 做完时 `Block` 是启用的，M1/7、M1/8 发的是同一个请求，会先被 `Block` 的规则拒掉、看不出那两个模块的规则生没生效，M1/6 末尾加一步 `rurge module disable Block`；⑥ M1/9 的「设一个参数」要一个声明了参数的模块（`POST /v1/rurge/modules/arguments` 对没有声明的参数答 400），写明可以用 2 的 `Param`；⑦ M1/10 写的标准输出改成标准错误：`rurge run` 的诊断经 `print_diagnostics` 写到标准错误，「共用的前置条件」也是这样写的；⑧ M1/11 最后放回的 `block.sgmodule` 不是新发现的：启用与参数按名字存在 `modules.json` 里，删掉模块的文件不动它们，放回去的 `Block` 是启用的；改成另放一个 `fresh.sgmodule`（`#!name=Fresh`）看新发现的不启用，再放回 `block.sgmodule` 看设置还在；⑨ 兼容性清单 L120、两份 README 的「当前状态」与 `docs/README.md` 的手工清单一项说参数值不进 API 的答复与日志，与 M1 设计第 14 节不符（代换进去之后它是配置的一部分，规则的文字随请求记录、会话日志与 `GET /v1/rules` 出现），改成不进模块的端点、`rurge module` 的输出、诊断与载入时的日志；⑩ 兼容性清单「模块的名字与同名的两个模块」一行只写了本地模块的缺省名字，补上已安装模块的（M1 设计第 10.3 节，`crates/rurge-engine/src/modules.rs` 的 `fallback_name`）；⑪ 两份 README 说更新之后只重新下载规则集，`refresh_module_resources` 下载的是 `fromModule` 是这个模块的全部外部资源（`Config::url_uses` 收的规则集、域名集与 Map Local 的 URL 数据）；⑫ `docs/status.md` 里 M1b 的任务是六个、修正轮是八次，任务 5 那一行写出它的三个提交、本行与第 39 行。另订正第 34 行：第 3 ～ 8 条与第 10 条各一行是七行，不是「共六行」，合计照旧是 10 行。只改这些文字，兼容性清单的状态标记、行数与附录的五个数都没有动，六个文件的行数也没有变 | 本提交 |
| 39 | 5 | 协调者评审任务 5（第 32 ～ 37 行的 `9556e77`、`5b1fe92`、`434a325` 与第 38 行的 ``23aadff``）。**核过的**：三个提交只改了派工单列的十个文件，只改文档，代码、用例、`Cargo.lock` 与各 `Cargo.toml` 没有变；`curly.py`（连同三份根目录的文件）与 `ctrl.py` 都是 0；`added_words.py` 对九份文档与计划都是 `HITS 0`；`count_matrix_file.py` 是 `APPENDIX MATCHES`（579 行变成 589 行、🟡 从 139 变成 149，1.5 节七行的状态标记与阶段栏没有动）；`pipes.py` 对手工清单与计划是 0 字节，对兼容性清单报的 13 行在 `9fab1f4` 上就有（行号各小 10）——派工单里那条判据没有先在基线上量过，是协调者写错的，执行者在「顾虑」里照实报了；`git diff --check` 没有输出；七份 CRLF 的工作树 CR 数等于 LF 数，三份 LF 的 CR 是 0，十个文件的索引都是 `i/lf`；三份提交说明没有控制字符、弯引号与署名行；带本机账户名的文件 26 个。执行者在 `5b1fe92`、`434a325` 自己订正了附录里一个相对的时间词与手工清单的两处（报告第 5 节），另起提交、没有 amend。兼容性清单新加的 10 行与改过的七行逐条对过代码与 M1 设计（整节不叠的六个节与 `overlay.rs` 的名单相同，`[MITM]` 的五个键，`#!system` 的读法，同名与次序，`W0043` ～ `W0049` 的原文）；`docs/status.md` 引的提交号、各次门禁的数、两份计划的记录与延后各行、设计第 19 节的四条都对得上；三条过滤词的条数（22、12、10）与执行者存的日志相符；`CLAUDE.md` 只改了阶段 5 那一条。对着代码与设计第 14 节核出十二处要改（第 38 行列着），其中手工清单的五处会让照着做的人得不出写的期望（`enabled:` 的冒号、M1/6 之后 `Block` 还启用着、M1/9 的参数要模块声明过、M1/10 的标准错误、M1/11 放回的 `Block` 是启用的），四份文档说参数值不进 API 的答复与日志，与设计第 14 节不符。**修正第 1 轮之后**：`23aadff` 的六份文档与协调者在 `434a325` 上模拟出的结果逐字节相同，计划只多第 38 行，与派工单给的原文一字不差；`curly.py`（连同三份根目录的文件）与 `ctrl.py` 都是 0；`added_words.py` 对七个文件都是 `HITS 0`（协调者另加过程用语与「现在」「目前」再查，只命中新文里的「会话日志」与「出现在」，都不是相对的时间词或过程用语）；`count_matrix_file.py` 是 `APPENDIX MATCHES`；`pipes.py` 对兼容性清单报的仍是那 13 行旧写法（与 `434a325` 上的逐字节相同），对手工清单与计划是 0 字节；`git diff --check` 没有输出；四份 CRLF 的工作树 CR 数等于 LF 数，三份 LF 的 CR 是 0，七个文件的索引都是 `i/lf`；提交说明没有控制字符、弯引号与署名行；带本机账户名的文件 26 个。**协调者的裁定**：① 接受任务 5，M1 至此做完。② 第 34 ～ 37 行的四条裁定照执行者的做法，第 34 行的数由第 38 行订正；顾虑第 3 条（`### M1（模块）` 不带日期）照派工单，第 4 条（`[MITM]` 写五个键）照代码与 M1 设计。③ 判据先在基线上跑一遍再写进派工单。④ 下一步：`main` 快进到这个提交；请项目所有者推送（`4d10dd4` 与其后的全部，含阶段 5 / M1）并回答总设计 Q1；不等回答，写 M2（脚本的运行时与调度）的细化设计，不要引擎的部分排在前面 | 本提交 |

## 延后事项

| # | 事项 | 去向 |
| - | ---- | ---- |
| 1 | `tests/external/tests/outbound.rs` 的 `a_program_that_exits_ends_its_whole_tree` 在任务 4 修正第 1 轮的第二遍全量里失败一次（`child-port never appeared`，修正记录第 31 行），单独重跑通过。照源码读（没有观察过）：`socks-helper` 带 `--serve 1` 时，`start_child` 起了 `--hold` 的副本就返回、不等它写出端口文件，帮手程序服务完一个会话就退出，rurge 随之结束它的整棵进程树（这条用例要验证的正是这个）；副本起得慢时（推断是全量的负载）没来得及写文件就被结束。只改测试的修法：`start_child` 有界地等副本写出端口文件再返回。阶段 2 / M8c 计划第 49 行记的是同一条用例的另一种症状（放掉的端口被并行用例拿走） | 阶段 5 / M5（收尾与验收）的计划；CI 上出现就插入任务修 |
