# 阶段 5 / M1「模块」细化设计

| 项 | 内容 |
| -- | ---- |
| 日期 | 2026-11-12 |
| 状态 | 草案。已决事项（第 18 节 M1-D1 ～ D24）是在项目所有者"自己决定、继续做"的常设授权下定的，所有者可以改 |
| 上位设计 | [阶段 5 总设计](2026-11-12-phase5-scripting-modules-design.md) 第 1.4 节 M1 一行、第 5 节（P5-D8 ～ D13）、第 2.3 节第 1 ～ 10 条；本文第 20 节是对总设计正文的订正 |
| 对应需求 | FR-CFG-13；FR-MOD-01；FR-MOD-02 阶段栏写 5 的一半（API 与命令行；Dashboard 一侧在阶段 6） |
| 手册 | 2026-11-12 取的 `profile/module.html`、`tools/http-api.html`（Modules 与 External Resources 两节）、`tools/cli.html`（`module` 一行与 Module Details 一节），与总设计读的是同一份文本 |
| 代码 | 读的是 `d492666`（`4281254` 加阶段 5 总设计的文档提交，代码与 `4281254` 相同） |
| 分支 | `phase5-m1`，从 `d492666` 起 |
| 计划 | 两份：M1a 读与叠加 → M1b 管理（第 17 节），由协调的会话逐个任务调 Pi 做、逐个任务评审 |

本文把总设计第 5 节已经定了的做法（来源、启用、次序、各节的叠法、错误的归属、`Reach`）落到类型、函数、文件与常数上，再定总设计留给 M1 的几件：状态文件的名字与格式、API 的 JSON 形状、命令行、诊断码、有效配置的格式。写本文时改了总设计正文意思的地方列在第 20 节。写计划与执行时对本文正文的订正在第 22 节，读正文之前先看它。

## 1. 范围与产出

M1 做完之后：

1. `-c` 那个文件所在目录里的 `*.sgmodule` 与经 `rurge module install <URL>` 装下的模块都能被列出；使用者打开的、平台与条件都合的模块按名字的次序叠到 Profile 上，叠加之后的 Profile 就是生效的配置：`rurge run` 与重载、`rurge check`、`rurge rule match`、`rurge dns lookup`、`rurge status` / `reload` / `stop` 找 API 的地址，都照它。
2. 参数：`#!arguments` 的声明、存下的值、`{{{名字}}}` 的代换；`key = %APPEND% …` 与 `key = %INSERT% …`。
3. 带错误的模块不叠加、给告警与 `load-error`；Profile 自己的错误照旧让载入失败。
4. `rurge check --effective` 打印叠加之后的 Profile。
5. API：`GET /v1/modules`（带 `modules`）、`GET /v1/modules/detail`、`POST /v1/modules`；rurge 专有的安装、更新、删除、设参数四个端点；`GET /v1/external_resources` 的 `fromModule` 有值。
6. 命令行 `rurge module …`。
7. 总设计第 14 节验收第 2、3 条的快照与用例。

不做：Dashboard 的模块页、`profile diff`、守护进程不在时用命令行管理模块（都在阶段 6）；`rule match` / `rule explain` 报命中的规则出自哪个模块（阶段 6，数据在第 7.6 节留好）；内部模块（不做，清单 L111）；`[Script]` 生效（M2；M1 里模块的 `[Script]` 行照样叠、照样给 `W0016`）。**不加新包。**

## 2. 现状（`d492666`）

- **文本层**（`crates/rurge-config/src/text/mod.rs`）：`Origin::Module(String)` 只在一条用例里构造，`reach()` 答 `Nowhere`；`Entry` 只在 `parse_str` 里构造（第 334 行），它的 `Debug` 经 `redact_line` 显示 `raw`。`parse_str` 把第一节之前的 `#!` 行收进 `Profile::header`（不给诊断）；第一节之前别的行是 `W0015`，所以写在头里的 `#!include …` 是 `W0015`；节里的 `#!include …` 是普通的一行；`#!REQUIREMENT` 与五个简写（大写，`requirement::is_requirement_prefix`）是行级条件，模块头的 `#!requirement=`（小写）不是。
- **载入**（`crates/rurge-config/src/config.rs`）：`load` → `managed::choose` → `finish`：`include::expand` → `requirement::apply` → `from_profile`。`from_profile` 消耗一份 `Profile`，对克隆再调没有副作用。`[General]` 与 `[MITM]` 的键不分大小写（`parse_general`、`parse_mitm` 先 `to_ascii_lowercase`），一行用 `value::split_definition` 在第一个 `=` 处拆开；同一个键写两次时标量取后一行，`dns-server` 一类的列表把两行的项接起来；`[MITM]` 不认识的键是 `W0001`，`tcp-connection` 也是。`[Rule]` 要以一条启用的 `FINAL` 结尾（`E_MISSING_FINAL`），第一条 `FINAL` 之后的规则不运行（`W0019`）。
- **`LoadOptions`** 有四个字段，`crates/rurge/src/cli/` 的 `check.rs`、`control.rs`、`dns.rs`、`rule.rs`、`run.rs` 五处用结构体字面量建它，都带 `disk_remote(&data_dir)`；`ProfileSources` 自己存着一份（`crates/rurge-engine/src/profile.rs` 第 220 行）；`LoadOptions::for_tests()` 不带下载到的文本。
- **检查**：`rurge_engine::check_profile` 返回 `Loaded`（`rurge check` 与 `POST /v1/profiles/check` 用）；`load_checked`（`crates/rurge-engine/src/outbounds.rs` 第 404 行）在 `load` 之后再加 `dry_build` 与 `rurge_http::mitm::check` 的诊断。
- **外部资源**的列表（`crates/rurge-engine/src/external_resources.rs`）来自资源管理器的状态，不知道是哪一行引用的；类型化之后的 `Rule` 带 `span`，内联规则集只有节头的 `span`（`SubRule` 没有自己的）。API 的 `fromModule`（`crates/rurge-api/src/routes/resources.rs` 第 45 行）类型是 `()`。
- **API**：`GET /v1/modules`（`crates/rurge-api/src/routes/misc.rs` 第 10 行）答 `{"enabled":[],"available":[]}`，`POST` 答 405；`GET /v1/profiles/current` 缺省脱敏，`sensitive=1` 给原文。
- **下载**：守护进程给 `ProfileSources` 的资源管理器建一个下载的客户端（`crates/rurge/src/cli/run.rs` 第 1839 行，`rurge_engine::stack::resource_client_with`）。命令行的 `ApiClient`（`crates/rurge/src/cli/api_client.rs`）每次请求整个 5 秒（常数 `TIMEOUT`）。
- **数据目录**：`state.json`（`crates/rurge-engine/src/state.rs`：临时文件加改名，不设权限，坏了改名成 `.broken`）、`resources/`、`rurge.lock`。只属主可读的写法有先例：`crates/rurge-dns/src/fakeip/file.rs` 的 `write_temporary`（Unix 上 `0o600`，别的平台照数据目录的权限）。

## 3. 文本层

- `Origin::Module(Arc<ModuleOrigin>)`；`pub struct ModuleOrigin { pub name: String, pub kind: ModuleKind }`；`pub enum ModuleKind { Local, Installed }`。都在 `text/mod.rs`，`Clone`、`Debug`、`PartialEq`、`Eq`。行的文件与行号照旧在 `Entry::span`（模块文件的路径），`Origin` 带上名字与类型。
- `Origin::reach()` 照旧是把来处映射到 `Reach` 的唯一一处：`Module` 按类型答——`Local` → `Reach::Anywhere`（使用者自己目录里的文件，同 include 进来的本地文件），`Installed` → `Reach::Nowhere`（下载到的文本）。改掉"nothing loads modules yet"那句注释；`text/mod.rs` 末尾那张表的用例两种都列。
- `Entry` 多一个字段 `pub template: Option<String>`：这一行代换之前的样子（同样去掉首尾空白、行内注释与行级条件），只在代换改了这一行时有；`parse_str` 设 `None`。`Debug` 显示 `redact_line(template 或 raw)`，所以代换进来的值不经 `Debug` 出去（第 14 节）。

## 4. 读一个模块（M1-D1 ～ D6）

代码在 `crates/rurge-config/src/module/`（新模块，`lib.rs` 里 `pub mod module`）。

### 4.1 文件

`MAX_MODULE_BYTES` = 4 MiB：本地文件、已安装的文件、安装时的下载都用它。超过它、读不了、去掉开头的 UTF-8 BOM 之后不是 UTF-8 的模块读不成（第 7.3 节的 `load-error`：`the file is larger than 4 MiB`、`the file cannot be read: <io 错误>`、`the file is not UTF-8`）。

### 4.2 头

- 头是原文（代换之前）里第一个节头之前、以 `#!` 开头的行（节头照 `parse_str` 的认法）。
- `#!` 之后到第一个 `=` 是键（去掉首尾空白、ASCII 小写），之后是值（去掉首尾空白）；没有 `=` 的行不是字段。同一个键写两次取第一个。每个字段——起作用的与 `author`、`homepage`、`version` 这些不起作用的——都进 `header`（手册：键小写）。
- 起作用的键：`name`、`desc`、`system`、`arguments`、`arguments-desc`、`requirement`、`category`。
- 名字照 `text::directive_name` 是 `#!include` 或 `#!MANAGED-CONFIG` 的行在模块里不起作用：给 `W0048`，不进 `header`。
- **名字**：`name` 的值去掉首尾空白不为空就用它；否则本地模块用文件名去掉末尾的 `.sgmodule`（不分大小写），已安装的模块见第 10.3 节。名字区分大小写（API 按名字开关）。

### 4.3 参数的声明

`arguments` 的值按 `,` 切，每项去掉首尾空白，空的项跳过；第一个 `:` 之前是名字、之后是缺省值（去掉首尾空白），没有 `:` 就没有缺省值。名字不是 `[A-Za-z0-9_]+`（手册），或与前面的项同名：这一项不认，给 `W0046`。

### 4.4 代换（M1-D2）

- 一个参数的值：存下的值（第 5.1 节；值里有 `\r` 或 `\n` 的当作没有存）→ 缺省值 → 空串。
- 在原文里从左到右找 `{{{`，再找它后面最近的 `}}}`：中间的文字是声明了的名字（区分大小写）就整段换成值；不是就原样留下，中间的文字是 `[A-Za-z0-9_]+` 时给一条 `W0047`（一个模块里同一个名字只给一条，指它第一次出现的行）。下一次从这一段之后接着找：值里的 `{{{…}}}` 不再展开。
- 值里没有换行，代换不改变行数：代换之后的第 N 行就是原文的第 N 行。每一行代换进去的 (名字, 值) 记下来，第 7.4 节用。
- 一整行只有一个占位、值是 `[Proxy]` 这样的文字时，代换之后这一行是节头，照样切（第 20 节第 1 条）。

### 4.5 切与清理

1. 头里的 `#!` 行换成空行（行数不变），再 `parse_str(代换之后的文字, 模块文件, Origin::Module(…))`，再 `requirement::apply`（与 Profile 同一个 `Environment`）。头在 4.2 已经读过，所以不会再有 `W0015`。
2. 节里的 `#!include` 行拿掉，给 `W0048`。
3. 同名（不分大小写）的节第二次出现：拿掉，给 `W0049`（M1-D3）。Profile 自己的读法是多数节静默只用第一段；模块的每一节都有叠法，静默丢掉一段使用者看不出来，所以告警。
4. 代换改了的行设 `template`：取原文的同一行，照 `parse_str` 去首尾空白、去行内注释（`strip_inline_comment`）、拆行级条件（`requirement::split_line`），得到的正文。

### 4.6 `#!system` 与 `#!requirement`

- `system` 的值（不分大小写）是 `mac`：适用——rurge 跑的三个平台都是桌面（清单 L119 的读法）。别的值（`ios`、`tvos`、不认识的）：这个模块不叠加，`load-error` 是 `for <值> only`（值原样，长于 32 个字符时只说 `for another system only`），启用着时给 `W0043`。
- `requirement`：`requirement::parse` 读不了：不叠加，`load-error` 是 `the requirement cannot be read: <原因>`，启用着时给 `W0043`；`requirement::eval` 为假：不叠加，`load-error` 是 `requirement \`<表达式>\` not met`，启用着时给 `I0006`（同行级条件不满足是 `I0002`）。

## 5. 找到哪些模块（M1-D7 ～ D10）

### 5.1 `ModuleSource`

```rust
// crates/rurge-config/src/module/mod.rs
pub trait ModuleSource: Send + Sync {
    /// The stored settings and the installed modules, as they are now.
    fn read(&self) -> Result<ModuleInput, String>;
}
pub struct ModuleInput {
    pub settings: BTreeMap<String, ModuleSetting>,
    pub installed: Vec<InstalledModule>,
}
pub struct ModuleSetting { pub enabled: bool, pub arguments: BTreeMap<String, String> }
pub struct InstalledModule { pub file: PathBuf, pub fallback_name: String }
```

- `LoadOptions` 多一个字段 `pub modules: Option<Arc<dyn ModuleSource>>`。`None`：不找本地模块，也没有已安装的，载入与现在完全一样（`for_tests()` 与现有的用例照旧）。`LoadOptions` 的 `Debug` 只显示有没有。
- 每次载入调一次 `read()`，所以重载读到的是那一刻的状态。`Err`：这一次不叠任何模块，给一条没有位置的 `W0043`（`no module is applied: the module state cannot be read: <原因>`），列表照样列出找到的模块。
- `ModuleSetting` 与 `ModuleInput` 的 `Debug` 不显示参数的值（第 14 节）。

### 5.2 本地与已安装

- **本地**：`finish` 的 `base_dir`（`-c` 那个文件的目录，托管配置时也是它）里文件名以 `.sgmodule` 结尾（ASCII 不分大小写）的普通文件，不进子目录，按文件名的字节序排。目录列不出：没有本地模块，给一条没有位置的 `W0043`。
- **已安装**：`ModuleInput::installed` 的次序。
- **同名**：本地的在前、已安装的在后，各按上面的次序；一个名字只有第一个算数。后面的不叠加，`load-error` 是 `another module has this name: <第一个的路径>`，这个名字启用着时给 `W0043`。
- **启用**：`settings[名字].enabled`；没有这一项就是没有启用——新发现的本地模块与新装的模块缺省不启用（P5-D9）。`settings` 里有、而找不到的名字不理会，文件里照样留着（`rurge module remove` 才删，第 10.4 节）。

### 5.3 叠加的次序

可以叠的模块——启用着、读成了、是这个名字的第一个、`#!system` 与 `#!requirement` 都合——按名字排（`str` 的序，就是 Unicode 码位），一个接一个叠（第 7 节）。所以 `key = value` 后叠的盖过先叠的，行式节里后叠的行排在最前（总设计第 2.3 节第 1 条）。

## 6. 叠加一个模块（M1-D11 ～ D14）

`overlay(target: &mut Profile, module: &Profile, diags: &mut Diagnostics) -> BTreeMap<String, usize>`（`module/overlay.rs`）：把一个读好的模块（4.5 之后）按下表叠进 `target`，返回每节叠进去的行数（API 的 `sections`，键是模块里写的节名）。只叠启用的行（`active_entries`）；叠进去的行带着模块的 `span`、`origin` 与 `template`。节名都不分大小写地对。

| 节 | 叠法 |
| -- | ---- |
| `[General]`、`[Ponte]`、`[DHCP]`；`[MITM]` 的 `hostname`、`client-source-address`、`skip-server-cert-verify`、`tcp-connection`、`h2` | 每一行照 `split_definition` 拆成键与值（拆不开的行原样接到这一节的末尾，交给类型化报错）。值以 `%APPEND%` 或 `%INSERT%` 开头（照这样大写，其后是空白或行尾）时去掉记号与其后的空白，余下的是要接的值。`target` 里这一节没有同键（ASCII 不分大小写）的行：这一行（去掉了记号）接到节末尾。有：第一行换成 `<模块写的键> = <新值>`，其余同键的行删掉；新值是——直接写的就是模块的值；`%APPEND%` 是这些行的值（按次序、跳过空的）与模块的值以 `, ` 接起来；`%INSERT%` 把模块的值放在最前；记号后面什么都没有时就是原来的值。换上的行的 `span`、`origin` 是模块那一行的，`template` 见第 14 节。`target` 没有这一节就新建 |
| `[MITM]` 的别的键（含 CA 的 `ca-p12`、`ca-passphrase`、`ca-keystore-name`，以及 `hostname-disabled`、`auto-quic-block`） | 不叠，每行一条 `W0045`（手册：模块不能改 CA，能改的只有上一行那五个） |
| `[WireGuard *]`、`[Tailscale *]`、`[MTProto]`、`[Snell Server]` | `target` 里同名的节都拿掉，模块的这一节放在其中第一个的位置；没有就接到末尾 |
| `[Ruleset *]` | 行接到 `target` 里第一个同名节的末尾；没有就把这一节接到末尾 |
| `[Rule]`、`[Script]`、`[URL Rewrite]`、`[Header Rewrite]`、`[Body Rewrite]`、`[Map Local]`、`[Host]`、`[IP Rewrite]`、`[SSID Setting]`、`[Panel]` | 模块的行照原来的次序放到 `target` 里第一个同名节的最前面；没有就把这一节接到末尾。`[Rule]` 里的 `FINAL` 行（`FINAL` 开头、其后是 `,` 或行尾，不分大小写）不叠，`W0045`（M1-D13） |
| 别的节：`[Proxy]`、`[Proxy Group]`、`[Keystore]`、`[Port Forwarding]`、`[Testing]`、`[Replica]` 与不认识的节 | 不叠，每节一条 `W0044`，指模块的节头 |

- 新建的节接在 `target` 的末尾，次序同它们在模块里的次序；节头的 `span` 是模块的节头。
- `tcp-connection` 照手册叠进去，再由 `parse_mitm` 给 `W0001`，同 Profile 里写它（总设计第 2.2 节，第 20 节第 4 条）。
- 键值节里换成"原位替换第一行"而不是"接到末尾"，是因为不同的键之间有次序上的关系（`encrypted-dns-server = off` 清掉它之前读到的加密 DNS 服务器）：模块改一个键的值，这个键在节里的位置不变（M1-D11）。
- 只数、不叠：`count(module) -> BTreeMap<String, usize>` 照同一张表数出 `overlay` 会叠进去的行数（不需要 `target`），给没有叠的模块的 `sections` 用（第 7.3 节）。两者出自同一份"哪些行叠、叠到哪里"的判定，不各写一遍。

## 7. 载入的流程（M1-D15 ～ D18）

### 7.1 次序

`finish` 在 `requirement::apply` 之后：

1. `opts.modules` 是 `None`：照旧 `from_profile`；`Config::modules` 为空，`Loaded::effective` 是这份 Profile。
2. 调 `read()`，找模块（第 5 节），读每一个（第 4 节）。
3. 把 Profile（连同 include 进来的行）类型化一遍。有错误：照旧，载入失败，一个模块也不叠。
4. 按 5.3 的次序，每个模块：对上一步留下的 Profile 的一份克隆叠这个模块（第 6 节），类型化。有错误（`Severity::Error`）：丢掉这一次，这个模块不叠加，`load-error` 是第一条错误的消息（经第 7.4 节的遮挡），每条错误改作一条 `W0043`（消息 `module \`<名字>\` is not applied: <原来的消息> (<原来的码>)`，位置与提示照原来的）；没有错误：留下这一次。
5. 最后留下的那一遍类型化就是结果。

类型化至多做"可以叠的模块个数加一"遍；没有启用的模块时与现在一样只做一遍。

### 7.2 诊断的次序

`Loaded::diagnostics`：托管配置的选择 → 切、include 与行级条件 → 模块的读（只收启用的模块的：4.2 ～ 4.6 的告警与切模块文本的诊断）→ 叠加的告警（只收叠上了的模块的 `W0044`、`W0045`）→ 没有叠上的模块的 `W0043` / `I0006` → 最后那一遍类型化的诊断。**没有启用的模块不出诊断**（M1-D16），它读不成的原因只在列表里。

### 7.3 每个模块的报告

`Config` 多一个字段 `pub modules: Vec<ModuleInfo>`：每个找到的模块一项，含同名的后一个与没有启用的，次序同 5.2。

```rust
pub struct ModuleInfo {
    pub name: String,
    pub kind: ModuleKind,
    pub path: PathBuf,
    pub enabled: bool,          // the stored setting
    pub applied: bool,          // its lines are in effect
    pub description: Option<String>,
    pub category: Option<String>,
    pub header: BTreeMap<String, String>,
    pub arguments: Vec<String>, // the declared names, never a value
    pub modified: Option<SystemTime>,
    pub outcome: Result<BTreeMap<String, usize>, String>, // sections, or load-error
}
```

`outcome`：叠上了的，是第 6 节 `overlay` 返回的行数；没有启用的、或因 Profile 的错误一个也没叠的，是读成之后 `count` 出的行数；不叠加的（读不成、平台、条件、同名、带错误、状态读不了）是原因。

### 7.4 代换进去的值不进诊断（M1-D17）

最后留下的诊断里，位置在某个模块文件、而那一行有代换的：消息与提示里每个代换进去的非空的值（长的先换）换回 `{{{名字}}}`。`load-error` 用同样遮挡过的消息。

### 7.5 `Loaded::effective` 与 `SourceInfo::modules`

- `Loaded` 多一个字段 `pub effective: Profile`：最后留下的那份文本层的 Profile，`rurge check --effective` 用；它不进 `Config`。
- `SourceInfo` 多一个字段 `pub modules: Vec<PathBuf>`：读过的本地模块文件（`--watch` 用，第 15 节）。

### 7.6 每一行的来处

文本层里每一行的来处在 `Entry::origin`；类型化之后的规则、`[Host]`、重写等带 `span`，`span` 的文件是某个模块的文件时，`Config::modules` 里 `path` 相同的那一项就是来处。M1 的 `fromModule`（第 13 节）照这个取；阶段 6 的 `rule match` / `rule explain` 也照这个取，M1 不改那两个命令的输出。

### 7.7 不归给模块的错误

`dry_build` 与 `rurge_http::mitm::check` 的诊断在 `load` 之后才有（`load_checked`），不在逐个叠加里：模块引出的这两类错误照 Profile 自己的错误让载入失败（M1-D18）。模块不能改 `[Proxy]`、`[Proxy Group]` 与 CA，`[WireGuard *]` 的内容在类型化时就查，剩下的面很小；M1b 的收尾把它登记进清单。

## 8. 诊断（M1-D19）

| 码 | 常数 | 何时 | `codes::hint` 的决定 |
| -- | ---- | ---- | -------------------- |
| `W0043` | `W_MODULE_NOT_APPLIED` | 启用的模块不叠加：读不成、`#!system`、条件读不了、同名、带错误；状态读不了；目录列不出 | 每处自带（原因各不同）；带错误的那一种用原来那条诊断的提示 |
| `W0044` | `W_MODULE_SECTION_REFUSED` | 模块里有不能改的节 | 缺省：`a module may change only the sections the Surge manual lists for modules` |
| `W0045` | `W_MODULE_LINE_REFUSED` | `[MITM]` 里不能改的键；`[Rule]` 里的 `FINAL` | 每处自带 |
| `W0046` | `W_MODULE_ARGUMENT_DECLARATION` | `#!arguments` 里不认的项 | 缺省：`name each argument once, with letters, digits and underscores only` |
| `W0047` | `W_MODULE_UNDECLARED_ARGUMENT` | 没有声明的占位 | 缺省：`declare the name in the #!arguments line of the module, or remove the placeholder` |
| `W0048` | `W_MODULE_DIRECTIVE_IGNORED` | 模块里的 `#!include`、`#!MANAGED-CONFIG` | 缺省：`a module cannot include files or name a managed profile; remove the line` |
| `W0049` | `W_MODULE_DUPLICATE_SECTION` | 模块里同一节写了两段 | 缺省：`move the lines into the first section of that name` |
| `I0006` | `I_MODULE_REQUIREMENT_UNMET` | 模块的 `#!requirement` 为假 | 同 `I0002` 的决定 |

消息照现有的写法：英文、小写开头、不带句号；模块名、键、节名用反引号。提示照 `codes::hint` 的规矩：一句 ASCII、小写开头、无句号、无花括号；`every_code_is_decided_once` 的表各加进去。

## 9. 有效配置与 `rurge check --effective`（M1-D20）

`render_effective(effective: &Profile, modules: &[ModuleInfo], shown_path: &str) -> String`（`module/effective.rs`）。例子：

```text
# effective profile of main.conf
# modules applied, in this order: `A`, `B`
# modules enabled and not applied: `C` (for ios only)
[General]
loglevel = notify
# module `B`
always-real-ip = *.srv.nintendo.net, *.stun.playstation.net

[Rule]
# module `B`
DOMAIN,b.example,DIRECT
# module `A`
DOMAIN,a.example,DIRECT
# profile
DOMAIN-SUFFIX,example,Proxy
FINAL,DIRECT
```

- 头：第一行 `# effective profile of <shown_path>`（`rurge check` 给 `-c` 的写法）；有叠上的模块时一行按叠的次序列出；有启用而没有叠上的时一行列出它们与 `load-error`。
- 节照 `effective` 的次序，节与节之间空一行；每节只列启用的行的 `raw`（代换之后，行内注释与行级条件已去掉）。
- 一节里有模块的行时，来处相同的连续几行前面加一行 `# module \`<名字>\`` 或 `# profile`（include 进来的行算 Profile）；一节的行都来自 Profile 时不加。这样每一行都看得出来处，输出本身也还是一份能载入的 Profile。
- 不打印 Profile 的头（`#!MANAGED-CONFIG` 等）：那是"选哪份文本"的指令，不是生效的配置。

命令行：`rurge check -c <文件> --effective`：有效配置打到 stdout；诊断与末尾那一行（`<文件>: N error(s), …`）打到 stderr；退出码同不带它时。Profile 自己有错误时 stdout 什么也不打。与 `--json` 不能同时给（clap 的 `conflicts_with`）。

## 10. 数据目录里的模块（M1-D21、D22）

### 10.1 文件

数据目录里的 `modules.json`（rurge 专有）：

```json
{
  "version": 1,
  "modules": {
    "MitM All Hostnames": {"enabled": true, "arguments": {}},
    "router.com": {"enabled": false, "arguments": {"hostname": "example.com"}}
  },
  "installed": {
    "5d41402abc4b2a76b9719d911017c592...": {
      "url": "https://example.com/router.com.sgmodule",
      "installedAt": 1793000000,
      "updatedAt": 1793000000
    }
  }
}
```

- `modules/<key>.sgmodule`：装下的模块文字，原样；`<key>` 是 `rurge_net::resource::resource_key(&ResourceSource::Url(url))`（64 个十六进制字符，同资源管理器给外部资源的 key）。
- **写**：先写同目录的临时文件再改名；Unix 上文件 `0o600`、`modules/` 目录 `0o700`，照 `crates/rurge-dns/src/fakeip/file.rs` 的 `write_temporary`（参数值与来源的 URL 都在里面），别的平台照数据目录的权限。只有守护进程写（它拿着数据目录的锁）。
- **读**：缺少 `modules.json` 是空的状态。读不了、不是这个格式、`version` 不是 1：`ModuleSource::read` 答 `Err`（第 5.1 节），文件不动——`rurge check` 从不写数据目录；守护进程写之前要先读，读不了时这次写失败（`the module state cannot be read: …; fix or remove modules.json`），不像 `state.json` 那样改名成 `.broken` 再从空的开始：参数值在里面，悄悄丢掉使用者看不出来。
- `rurge check` 读它不拿数据目录的锁（总设计第 5.3 节）：改名是原子的，读到的总是某一个完整的版本。

### 10.2 `ModuleStore`

`crates/rurge-engine/src/modules.rs`：

- `ModuleStore::new(data_dir: PathBuf, client: Option<Arc<HttpClient>>) -> Arc<ModuleStore>`；实现 `ModuleSource`（每次 `read` 读一遍盘）。`installed` 列出 `modules.json` 的 `installed` 里文件在的那些，按 key 排。
- `disk_modules(data_dir) -> Arc<dyn ModuleSource>`（不带客户端的 `ModuleStore`）：`check`、`control`、`dns`、`rule` 四个命令建 `LoadOptions` 时带上，同 `disk_remote`。守护进程建一个带客户端的（下载 Profile 来源的那一个，`run.rs` 交给它），放进 `LoadOptions` 与 API 的上下文。
- 写的一侧（M1b）：`set_enabled`、`set_arguments`、`install`、`update`、`remove`（第 10.4 节）；一把 `tokio::sync::Mutex` 让"读、改、写"一个接一个，下载在锁外。

### 10.3 已安装模块的名字（M1-D22）

没有 `#!name` 的已安装模块：URL 的路径最后一段（百分号解码之后）以 `.sgmodule` 结尾（不分大小写）时，去掉它用作名字；否则是 `module-<key 的前 8 个字符>`。路径的最后一段可能就是令牌，不能拿来当名字显示。`ModuleStore` 读的时候算，放进 `InstalledModule::fallback_name`。

### 10.4 安装、更新、删除（M1b）

- **安装**：只收 `http`、`https`；用守护进程下载 Profile 来源的那个客户端（同远程 include 的出口与解析），30 秒，至多 `MAX_MODULE_BYTES`，跟随重定向照客户端的缺省；下载到的文字照 4.1 ～ 4.5 读成模块（不代换），一节也没有就不装（`the text is not a module: it has no section`）。存文件、`installed` 加一项；同一个 URL 已经装过就是更新。新装的不启用。
- **更新**：用存下的 URL 重新下载，同安装的检查；之后重载，再立刻更新这个模块引用的外部资源（第 13 节）。
- **删除**：删文件、`installed` 里的一项与 `modules` 里这个名字的一项。只收已安装的模块：本地模块是使用者的文件，不经 rurge 删。
- 来源的 URL 只在 `modules.json` 里；日志与错误文本里最多是 `rurge_config::remote::origin(url)`（同订阅的链接）。

## 11. API（M1-D23）

形状写进新建的 `docs/api/phase5.md`。

### 11.1 `GET /v1/modules`

```json
{
  "enabled": ["router.com"],
  "available": ["Game Console SNAT", "router.com"],
  "modules": [
    {
      "name": "router.com",
      "enabled": true,
      "type": "installed",
      "path": "/var/lib/rurge/modules/5d41402a....sgmodule",
      "description": "Access the router at router.com",
      "category": null,
      "header": {"desc": "Access the router at router.com", "name": "router.com", "version": "1.2"},
      "arguments": [],
      "updated-at": 1793000000,
      "sections": {"Host": 1, "Rule": 1}
    }
  ]
}
```

- 出自正在用的配置的 `Config::modules`，就是上一次载入时的样子；改状态的操作之后都重载（第 15 节）。
- `available`：每个名字一次，按名字排；`enabled`：存下的设置是启用的名字（不管叠没叠上），按名字排；`modules` 的次序同 `Config::modules`。
- `type` 是 `local` 或 `installed`；`updated-at` 是文件的修改时间（秒），取不到是 `null`；`sections` 与 `load-error` 二选一；`arguments` 只有名字。

### 11.2 `GET /v1/modules/detail?name=`

同一项再加 `text`：答复时读这个文件，缺省经 `redact::redact_profile`（同 `GET /v1/profiles/current` 缺省的脱敏），`sensitive=1` 时给原文；读不了是 `null`。没有这个名字的模块：404。同名的几个答第一个。

### 11.3 `POST /v1/modules`

请求是名字到布尔值的对象（手册）。有一个名字不在 `available` 里、或一个值不是布尔：400，`{"error": "…"}`，什么也不改。否则写 `modules.json`、重载，答复是重载的结果，与 `POST /v1/profiles/reload` 的答复同形（`ReloadJson`）。

### 11.4 rurge 专有的四个端点

| 端点 | 请求 | 答复 |
| ---- | ---- | ---- |
| `POST /v1/rurge/modules/install` | `{"url": "https://…"}` | `{"name": "<模块名>", "reload": <ReloadJson>}` |
| `POST /v1/rurge/modules/update` | `{"name": "…"}` | `{"name": "…", "reload": <ReloadJson>}` |
| `POST /v1/rurge/modules/remove` | `{"name": "…"}` | `{"reload": <ReloadJson>}` |
| `POST /v1/rurge/modules/arguments` | `{"name": "…", "arguments": {"a": "v", "b": null}}` | `{"reload": <ReloadJson>}` |

- 失败都是 400 与 `{"error": "…"}`，什么也不改：URL 不是 http(s)、下载失败、不是模块；`update` 与 `remove` 的名字不是已安装的模块；`arguments` 的名字不是这个模块声明了的、值不是字符串或 `null`、值里有 `\r` 或 `\n`、值长于 4096 字节。`null` 删掉存下的值（回到缺省值）。
- 错误文本里的 URL 最多到 `origin`，从不带参数的值。
- 下载与重载都在答复之前做完（命令行给它们 60 秒，第 12 节）。

### 11.5 `GET /v1/external_resources` 的 `fromModule`

字符串或 `null`（第 13 节）。

## 12. 命令行（M1-D24）

`rurge module <子命令>`，都经运行中的守护进程的 API，找它的办法同 `status`（`ControlArgs`：`-c` / `--remote` / `--key` / `--data-dir`）：

| 子命令 | API |
| ------ | --- |
| `list` | `GET /v1/modules`：每个模块一行——名字、类型、启用与否、`#!version`、修改时间、每节的行数（`MITM 1, Rule 12`）或 `load-error` |
| `show <名字>` | `GET /v1/modules/detail`：上面这些，再加全部头字段、参数名与原文（脱敏的；`--sensitive` 给原文） |
| `enable <名字>…`、`disable <名字>…` | `POST /v1/modules` |
| `install <URL>` | `POST /v1/rurge/modules/install` |
| `update <名字>` | `POST /v1/rurge/modules/update` |
| `remove <名字>` | `POST /v1/rurge/modules/remove` |
| `set <名字> <参数>=<值>…`、`unset <名字> <参数>…` | `POST /v1/rurge/modules/arguments` |

- 输出英文；`list` 与 `show` 从不显示参数的值；URL 在输出里最多到 `origin`。
- `ApiClient` 加一个按次给的时限：`install` 与 `update` 60 秒，别的照旧 5 秒。
- 改状态的子命令打印重载的结果（成功与否、错误与告警的条数）；重载失败时退出码 1。守护进程没有运行、认证失败照 `expect_2xx` 的规矩。

## 13. `fromModule` 与更新时的资源

- `ExternalResource` 多 `from_module: Option<String>`。对一个资源的 key，看正在用的配置里引用它的项：规则的 `RULE-SET` / `DOMAIN-SET` 的 URL（含 `AND` / `OR` / `NOT` 里的，按这条规则的 `span`）、内联规则集里的（按这个规则集的节头的 `span`，`SubRule` 没有自己的）、`[Host]` 的 `DOMAIN-SET`、`[Map Local]` 的 URL 数据。有一项来自 Profile（`span` 的文件不是叠上了的模块的文件）就是 `null`；都来自模块时，是配置次序里第一项的模块名。Profile 自己的来源（托管配置、远程 include）、GeoIP 等都是 `null`。资源的 key 照运行时建资源时的算法（`resource_key(&ResourceSource::Url(..))`）。
- API 的字段类型从 `()` 改成 `Option<String>`；`crates/rurge-api/tests/api.rs` 里断言 `null` 的用例照旧成立，另加一条有值的。
- 更新一个已安装的模块（重载之后），`from_module` 是它的那些资源立刻更新，同 `POST /v1/external_resources/update` 对一个 key 的做法；Profile 也引用的不在内（它的 `from_module` 是 `null`）。M2 有了 `script` 资源之后同样。

## 14. 凭据与脱敏（P5-D11 的落实）

- 参数值存在 `modules.json`（Unix 上只属主可读），在内存里随 `ModuleSetting` 走；`ModuleSetting`、`ModuleInput` 的 `Debug` 不显示值。
- 不出现的地方：API 的模块端点（`arguments` 只有名字；`detail` 的 `text` 是代换之前的原文、缺省再经脱敏）；`Entry` 的 `Debug`（显示 `template`）；诊断的消息与提示（第 7.4 节）；`rurge module list` / `show`；rurge 的日志（模块载入的问题都是诊断）。
- 出现的地方：叠加之后的配置本身——一条规则的文字（请求记录的 `rule`、会话日志、`GET /v1/rules`）、`[MITM]` 的名单等，同使用者直接把这个值写进 Profile 一样，只受那个字段自己的脱敏保护（第 20 节第 2 条）；`rurge check --effective` 的输出（总设计第 5.10 节）。
- `%APPEND%` / `%INSERT%` 拼出的行的 `template`：拼进去的每一段用它自己那一行的 `template`（有的话）或 `raw` 的值，照同样的次序拼；每一段都没有 `template` 时为 `None`。
- `crates/rurge-config/tests/secrets.rs` 加：参数的值是 `MARKER` 时，载入之后的 `Debug`、诊断、`Config::modules` 里都没有它；`rurge-api` 的用例：`/v1/modules`、`/v1/modules/detail` 的答复里没有它。

## 15. 重载、`--watch` 与并发

- 改状态的操作（启用、停用、设参数、安装、更新、删除）写完文件之后经 `Control::reload` 重载一次（AR-04）。重载失败（Profile 自己的错误）时状态照样写下了，答复说重载失败。
- `--watch` 监视的文件多 `SourceInfo::modules`（读过的本地模块文件）：改一个本地模块文件触发重载。新放进目录的文件要等下一次重载才看得到（不监视目录）。
- `ModuleStore` 的写一个接一个；两个改同一个模块的请求，后写的胜。

## 16. 测试

- **文本层**：`Origin::Module` 两种类型的 `reach`；`Entry` 的 `Debug` 用 `template`。
- **读**：头（键小写、取第一个、`#!include` 与 `#!MANAGED-CONFIG`）；参数的声明（不认的名字、同名、缺省值）；代换（大小写、没有声明的、只做一遍、值里有 `{{{x}}}`、存下的值有换行当作没有、没有值也没有缺省是空串）；重复的节；`#!system`；`#!requirement` 的三种；BOM、不是 UTF-8、超过 4 MiB；`template`。
- **叠加**：第 6 节表里每一行至少一条：键值的替换与新加、同键写两次、`%APPEND%` / `%INSERT%` 有原值与没有、记号后面是空的；`[MITM]` 五个键与别的键；整节替换；`[Ruleset *]` 并入与新建；行式节放在最前与新建；`FINAL`；不能改的节；`count` 与 `overlay` 数出的行数相同。
- **载入**：带错误的模块不叠加、接着叠下一个；Profile 有错误时不叠；两个模块按名字的次序；同名；状态读不了；`opts.modules` 为 `None` 时与现在一样；诊断的次序；没有启用的模块不出诊断；遮挡。
- **快照**（验收第 2、3 条）：仓库根的 `tests/modules/<例>/`——`profile.conf`、若干 `*.sgmodule`、`installed/` 下的已安装模块、`settings.json`（启用与参数，测试自己的格式）——由 `crates/rurge-config/tests/modules.rs` 逐例载入，把 `render_effective` 的输出与诊断交给 insta。例子至少有：手册的两个示例模块（MitM All Hostnames、Game Console SNAT，照手册的原文）；参数（缺省值、存下的值、没有声明的占位、大小写）；`%APPEND%`、`%INSERT%` 在 `[General]` 与 `[MITM]` 上；整节替换；`[Ruleset *]` 合并；两个模块在 `[Rule]` 里的次序；带错误的模块；`#!system=ios`；`#!requirement` 为假；已安装模块里的本地路径被 `Reach` 拒绝。测试用的模块为测试而写（总设计 P5-D25）。
- **凭据**：第 14 节的两处用例。
- **`ModuleStore`**：格式、缺少文件、坏的文件不动、Unix 上的权限、原子写；安装、更新、删除用回环上的 `TestServer`。
- **API**：`FakeControl` 数重载；四个 Surge 端点与四个 rurge 专有端点的成功、400 与 404；`fromModule`。
- **命令行**：`rurge check --effective`（经 `rurge_command()`、给 `--data-dir`）；`rurge module …` 对 `rurge_process()` 起的守护进程，安装用回环上的服务器。
- **端到端**：守护进程起来，装一个回环上的模块，启用，经它的 `[Rule]` 一条规则改变一个回环请求的策略（看请求记录的 `rule` 与策略）。

## 17. 计划的切法

### 17.1 M1a 读与叠加

| 任务 | 内容 |
| ---- | ---- |
| 0 | 文本层（第 3 节）：`ModuleOrigin`、`ModuleKind`、`reach`、`Entry::template` 与 `Debug` |
| 1 | 诊断码（第 8 节）与读一个模块（第 4 节）：`module/read.rs` |
| 2 | 叠加一个模块（第 6 节）：`module/overlay.rs` 的 `overlay` 与 `count` |
| 3 | 找模块与载入的流程（第 5、7 节）：`ModuleSource`、`LoadOptions::modules`、`Config::modules`、`Loaded::effective`、`SourceInfo::modules`、遮挡 |
| 4 | 有效配置与快照（第 9、16 节）：`module/effective.rs`、`tests/modules/`、`crates/rurge-config/tests/modules.rs`、`secrets.rs` |
| 5 | 数据目录读的一侧与命令行（第 9 节的命令行、第 10.1 ～ 10.3 节、第 15 节的 `--watch`）：`ModuleStore` 的读、`disk_modules`、五处 `LoadOptions`、`rurge check --effective` |
| 6 | `fromModule`（第 13 节第 1、2 条） |

### 17.2 M1b 管理

| 任务 | 内容 |
| ---- | ---- |
| 0 | `ModuleStore` 写的一侧（第 10.1、10.4 节） |
| 1 | `GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules`（第 11.1 ～ 11.3 节） |
| 2 | rurge 专有的四个端点与更新之后的资源（第 11.4、13 节） |
| 3 | `rurge module …`（第 12 节） |
| 4 | 端到端与收尾：`docs/api/phase5.md`、兼容性清单 1.5 节、`docs/acceptance/phase5-manual.md`（新）、`docs/testing.md`、`docs/status.md`、`CLAUDE.md`、两份 README |

每个任务结束跑全量门禁（`cargo fmt --all --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`）。

## 18. 已决事项（M1-D1 ～ D24）

| 编号 | 事项 | 决定 |
| ---- | ---- | ---- |
| M1-D1 | 模块文件 | 至多 4 MiB、UTF-8、去掉 BOM；读不成的不叠加（第 4.1 节） |
| M1-D2 | 代换 | 从左到右只做一遍，值里的占位不展开；声明了而没有值也没有缺省时是空串；没有声明的原样留着并告警（第 4.4 节） |
| M1-D3 | 模块里重复的节 | 后一段拿掉并告警，不跟 Profile 的静默（第 4.5 节） |
| M1-D4 | 头 | 第一个节头之前的 `#!` 行；键小写、取第一个；`#!include`、`#!MANAGED-CONFIG` 不起作用并告警（第 4.2 节） |
| M1-D5 | 参数的声明 | 名字 `[A-Za-z0-9_]+`、同名的后一项不认；存下的值有换行当作没有（第 4.3、4.4 节） |
| M1-D6 | `#!system` 与 `#!requirement` | 只有 `mac` 适用；条件读不了告警、为假是 `I0006`（第 4.6 节） |
| M1-D7 | 模块从哪里来 | `LoadOptions::modules` 的 `ModuleSource`，每次载入读一次；`None` 时不找模块（第 5.1 节） |
| M1-D8 | 本地模块 | `-c` 那个文件的目录，不进子目录，按文件名的字节序（第 5.2 节） |
| M1-D9 | 同名 | 本地先于已安装、各按次序；后一个 `load-error`，启用着时告警（第 5.2 节） |
| M1-D10 | 状态读不了 | 不叠任何模块、告警，文件不动（第 5.1、10.1 节） |
| M1-D11 | 键值节 | 原位换掉第一行、删其余同键的行；`%APPEND%` / `%INSERT%` 以 `, ` 接、跳过空值（第 6 节） |
| M1-D12 | 整节替换 | 拿掉全部同名的节，放在第一个的位置（第 6 节） |
| M1-D13 | 模块里的 `FINAL` | 不叠并告警（第 6 节） |
| M1-D14 | `[MITM]` | 叠手册的五个键，`tcp-connection` 由类型化给 `W0001`；别的键不叠并告警（第 6 节） |
| M1-D15 | 错误的归属 | 先类型化 Profile，有错误不叠；逐个叠、每叠一个类型化一遍，有错误退回（第 7.1 节） |
| M1-D16 | 没有启用的模块 | 不出诊断，读的结果只在列表里（第 7.2 节） |
| M1-D17 | 遮挡 | 诊断里代换进去的值换回占位（第 7.4 节） |
| M1-D18 | `dry_build` 与 `mitm::check` | 它们的错误不归给模块（第 7.7 节） |
| M1-D19 | 诊断码 | `W0043` ～ `W0049`、`I0006`（第 8 节） |
| M1-D20 | 有效配置 | 第 9 节的格式；`--effective` 打到 stdout、诊断到 stderr，与 `--json` 互斥 |
| M1-D21 | 数据目录 | `modules.json` 与 `modules/<key>.sgmodule`；Unix 上只属主可读；守护进程写，读改写一个接一个；坏的文件不动（第 10.1、10.2 节） |
| M1-D22 | 已安装模块的缺省名字 | URL 路径的最后一段以 `.sgmodule` 结尾时用它，否则 `module-<key 前 8 位>`（第 10.3 节） |
| M1-D23 | API | 第 11 节的形状；`POST` 答重载的结果；`detail` 的 `text` 缺省脱敏；rurge 专有的四个端点 |
| M1-D24 | 命令行 | 第 12 节的子命令；`install` 与 `update` 60 秒 |

## 19. 留给项目所有者的

- 总设计 Q3：已安装的模块能改 `[General]` 的任何键（包括 `http-api` 与 `http-listen` 等监听地址），M1 照 Surge 不限制。
- 第 14 节：参数值进了叠加之后的配置，就只受那个字段自己的脱敏保护（第 20 节第 2 条收窄了 P5-D11 的字面）；要不要更严——例如规则的文字里代换进去的值也遮住——归所有者。
- 模块的设置按名字存：一个模块更新之后改了 `#!name`，原来的启用与参数不跟过去。
- 第 7.7 节：`dry_build` 与 `mitm::check` 的错误不归给模块。

## 20. 对总设计正文的订正

写本文时改了总设计正文意思的地方。总设计末尾加第 18 节指到这里。

1. 第 5.4 节"所以一个值不会变出新的行或新的节"：不会变出新的行；一整行只有一个占位时，值可以让它成为节头（第 4.4 节）。那是使用者自己给的值，切出来的行仍是这个模块的来处，`Reach` 不变。
2. 第 5.11 节与 P5-D11"参数值当凭据…不进日志、错误文本、API 输出与 `Debug`"：落实成第 14 节——模块的端点、`Debug`、诊断与 `rurge module` 的输出里没有；叠加之后作为配置的内容出现的地方（规则的文字等），与写在 Profile 里的同一个值一样处理。
3. 第 5.8 节"要不要为它多一种在 M1 定"：不多一种 `ResourceKind`，用下载 Profile 来源的那个客户端（第 10.4 节）。
4. 第 5.5 节表里 `[MITM]` 一行"只叠四个"：叠手册的五个，`tcp-connection` 叠进去之后由类型化给 `W0001`，结果与总设计第 2.2 节说的一样。
5. 第 5.5 节没有说模块里的 `FINAL`：不叠（第 6 节，M1-D13）。
6. 第 5.5 节"带错误的模块不叠加"：只看类型化的错误，`dry_build` 与 `mitm::check` 的不归给模块（第 7.7 节）。
7. 第 2.3 节第 3 条与第 5.2 节"没有就用文件名去掉 `.sgmodule`"：已安装的模块另见第 10.3 节。
8. 第 5.4 节没有说"声明了、没有存值也没有缺省值"：代换成空串（第 4.4 节）。
9. 第 5.3 节"状态文件原子地写…不拿锁读到的总是某一个完整的版本"之外：状态文件坏了不改名、不从空的开始（第 10.1 节）。

## 21. 需同步的文档

| 文档 | 改动 | 时机 |
| ---- | ---- | ---- |
| `docs/README.md` | 本文一项 | 随本文 |
| `CLAUDE.md` | 「现在在哪里」阶段 5 那一条记下本文 | 随本文 |
| 总设计 | 末尾加第 18 节，指到本文第 20 节 | 随本文 |
| M1a、M1b 的计划 | 新建 | 各自开工之前 |
| `docs/api/phase5.md` | 新建：模块的八个端点、`fromModule` | M1b 收尾 |
| `docs/surge-compatibility-matrix.md` | 1.5 节 L111 ～ L122 与总设计第 2.2 节的三行（L113、L115、L116）、第 2.3 节第 1 ～ 10 条的读法、第 7.7 节的登记 | M1b 收尾 |
| `docs/acceptance/phase5-manual.md` | 新建：三个平台上装与启用常用的社区模块、参数、更新 | M1b 收尾 |
| `docs/testing.md` | 测试用的模块为测试而写；`tests/modules/` 的样本 | M1a 任务 4 |
| `docs/status.md`、两份 README | 阶段 5 / M1 一节；状态 | M1b 收尾 |

## 22. 写计划与执行时对正文的订正

第 1 ～ 8 条是写 M1a 的计划（`docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md`）时改的，计划里标着"订正设计"的指到这里。以后的订正接着往下编号。

1. 第 6 节 `overlay` 的签名多一个参数 `name: &str`（在 `module` 之后）：`W0044` 与 `W0045` 的消息带模块名，而被拒的节可能一行也没有，从行的 `origin` 取不到名字。
2. 第 9 节的例子与写法：
   - 例子里 `DOMAIN-SUFFIX,example,Proxy` 改成 `REJECT`：例子的 Profile 没有 `[Proxy]`，照原样载入不了。
   - 例子的 `[General]` 里有模块的行，照第 9 节第三条，`loglevel = notify` 之前要有一行 `# profile`；原来的例子少了它。
   - 补三处限定：远程 include 与托管配置的副本里的行同 include 进来的行，都算 Profile；「启用而没有叠上」那一行里，`outcome` 是行数的模块（Profile 有错误、一个也没叠时）不写括号；一行启用的行也没有的节照样打印节头。
3. 第 10.2 节 `ModuleStore::new(data_dir, client)`：M1a 只做读的一侧，`ModuleStore::new(data_dir: PathBuf)` 不带下载的客户端，守护进程在 M1a 里也用 `disk_modules`。带客户端的写法、守护进程的那一个怎样交给 `LoadOptions` 与 API 的上下文，在 M1b 的计划里定。
4. 第 4.5 节第 2 条与第 8 节 `W0048` 一行：节里的 `#!include` 照 `parse_str` 的认法（去掉首尾空白之后以 `#!include` 开头）；节里的 `#!MANAGED-CONFIG` 照 `parse_str` 给 `W0014`（同 Profile 的节里任何不认识的 `#!` 行），不给 `W0048`。`W0048` 给的是头里的 `#!include`、`#!MANAGED-CONFIG` 与节里的 `#!include`。
5. 第 7.1、7.2 节：
   - 读模块时的错误（切模块的文本、行级条件写错，如 `E0003`）同类型化的错误：这个模块不叠加，`load-error` 是遮挡之后的第一条错误，每条错误改作一条 `W0043`（消息的写法同第 7.1 节第 4 条）。第 4.5 节没有说这些错误怎样处理；照第 7.2 节的字面，它们会进 `Loaded::diagnostics`、让载入失败。
   - 第 7.2 节「模块的读（只收启用的模块的……）」：只收试着叠的模块的——启用、是这个名字的第一个、读成了、`#!system` 与 `#!requirement` 都合、读的诊断里没有错误。别的启用的模块只有说它为什么没有叠上的那一条或几条：一个不会叠的模块，它里面写法上的问题对使用者是噪声。
   - 第 7.1 节第 3 条「有错误：照旧，载入失败，一个模块也不叠」：诊断也同没有模块时一样，模块的一条也不加（状态读不了、目录列不出的两条也不加）；`Config::modules` 与 `SourceInfo::modules` 照样填。
6. 第 6 节没有说一节里一行启用的行也没有时怎样（空的节，或行都被行级条件关掉）：叠法是叠的那几种，整节跳过——不新建、不替换（整节替换的不拿掉 Profile 的同名节）、不进返回的表、不告警；被拒的节照样给 `W0044`。
7. 第 7.4 节「消息与提示里……（长的先换）」：提示是代码里的静态句子，不含值，只遮消息。「长的先换」落实成从左到右扫一遍：每个位置先试这一行长的值、再试短的，对上了就换成 `{{{名字}}}`，跳过这一段接着扫，换进去的文字不再参与；每条诊断只遮一次。
8. 第 7.5 节「`SourceInfo::modules`：读过的本地模块文件」：是找到的每个本地模块文件，读不成的也在内——使用者改好一个读不成的模块文件时，`--watch` 也要重载。
9. 第 6 节表里 `[Rule]` 那一行的「`FINAL` 行（`FINAL` 开头、其后是 `,` 或行尾，不分大小写）」：认法改成同规则解析器（`parse_rule`）——一行按逗号拆成各项（每项去掉首尾空白、整项在引号里的去掉引号、空的项丢掉）之后，第一项 ASCII 不分大小写是 `FINAL`。原来的写法认不出 `FINAL ,DIRECT`、`"FINAL",DIRECT` 这样解析器照样当作 `FINAL` 的行：它们会叠到 `[Rule]` 的最前面、成为第一条 `FINAL`，Profile 自己的规则都不再运行。执行 M1a 任务 2 时改（计划修正记录第 26 行）。
10. 第 6 节表里键值节那一行的「同键的行」：只算 `target` 里启用的行；被行级条件关掉的行（`requirement::apply` 之后 `disabled` 的）原地不动，不换、不接、不删。正文没有说；算上它们的话，`%APPEND%` 会把一个不生效的值接进来，换上的行写在关掉的那一行的位置、因而生效。执行 M1a 任务 2 时定（计划修正记录第 26 行）。
11. 第 4.5 节没有说拿掉同名的后一段与找节里的 `#!include` 谁先：先拿掉、后找。拿掉的那一段里的 `#!include` 随那一段一起不算，只有那一段的 `W0049`，不另给 `W0048`。执行 M1a 任务 4 时定（计划修正记录第 41 行）。

第 12 ～ 20 条是写 M1b 的计划（`docs/superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md`）时改的，计划里标着"订正设计"的指到这里。

12. 第 17.2 节：M1b 的任务 4 拆成两个——任务 4 是端到端用例与 `docs/api/phase5.md`，任务 5 是其余的收尾文档。前者要对着代码逐条核，后者是状态与登记，评审可以只退回其中一个。
13. 第 10.2 节（与本节第 3 条）：带下载客户端的是 `ModuleStore::with_client(data_dir, client)`，`ModuleStore::new(data_dir)` 照旧不带。守护进程只建一个下载的客户端（`resource_client_with`），交给 `ProfileSources` 也交给 `with_client`；`--no-network` 时用 `new`，安装与更新答"不下载"。
14. 第 10.1 节没有说写的一侧怎样对待 `modules.json` 里不认识的字段：原样写回去。读的一侧为以后的版本不拒绝它们；写的一侧若丢掉，换回旧版本的 rurge 改一次状态就悄悄丢了新版本存的东西。
15. 第 10.4 节「删除」：数据目录里还有别的模块（本地的）叫这个名字时，`modules` 里这个名字的设置留着。设置按名字存（第 19 节第 3 条），删一个已安装的同名模块不该拿掉本地那一个的启用与参数。
16. 第 11.1 节「`enabled`：存下的设置是启用的名字」：只列这次载入找到的模块的名字；`modules.json` 里有设置、而目录里没有这个模块的名字不列。`enabled` 因此总是 `available` 的子集，手册的例子也是这样。
17. 第 11.4 节「失败都是 400」：400 只给请求本身的问题（URL、下载、文字、名字、参数）。数据目录里的状态读不了或写不成是 500（`the module state cannot be read: …; fix or remove modules.json` 等）；守护进程没有给 API 模块的存放（`ApiContext::modules` 是 `None`）时，这四个端点与 `POST /v1/modules` 都是 501。
18. 第 13 节「立刻更新」：更新（与重装同一个 URL）之后，这个模块的资源在后台开始更新，答复不等它们下载完。答复已经等了模块的下载与重载；资源各有自己的下载时限，命令行给的 60 秒装不下几个资源再各等 30 秒。
19. 第 16 节「四个 Surge 端点」与第 21 节「模块的八个端点」：手册的模块端点只有三个（`GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules`），加上 rurge 专有的四个是七个。
20. 第 21 节没有列需求文档：M1b 收尾时第 7 节「阶段 5」加一行「状态」，同阶段 1 ～ 4 那几行（阶段 4 的是做到一半时加的）。
21. 第 15 节「`--watch` 监视的文件多 `SourceInfo::modules`（读过的本地模块文件）：改一个本地模块文件触发重载。新放进目录的文件要等下一次重载才看得到（不监视目录）」：后一句与代码不符。`spawn_watcher` 监视的是名单上每个文件所在的目录（不进子目录），本地模块都在 Profile 自己的目录里，那个目录本来就为 Profile 监视着，所以在那里改、新放、删掉一个本地模块都触发一次重载，重载时重新列这个目录；把读过的本地模块列进名单，是为了让名单说全这次运行跟着哪些文件（M1a 计划「执行期修正记录」第 45 行，`crates/rurge/src/cli/run.rs` 建名单处的注释）。改一个的用例是 `watch_reloads_when_a_local_module_changes`（M1a）；新放一个的用例由 M1b 任务 4 的修正第 1 轮加上（`watch_reloads_when_a_local_module_is_added`）。
