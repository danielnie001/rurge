# rurge HTTP API（阶段 5）

阶段 5 / M1（模块）的 API 参考。设计是 `docs/superpowers/specs/2026-11-12-phase5-m1-modules-design.md`，两份计划是 `docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md`（M1a：读与叠加）与 `docs/superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md`（M1b：管理）。M1a 读的是本地模块（`-c` 那个文件所在目录里的 `*.sgmodule`）与数据目录里装下的模块，按名字把它们叠到 Profile 上；它没有新增端点，但让 `GET /v1/external_resources` 每一项的 `fromModule` 有了值（阶段 1 起这个键恒为 `null`），并给 `rurge check` 加了 `--effective`。M1b 新增**七个端点**——`GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules` 与 rurge 专有的四个 `POST /v1/rurge/modules/…`——与命令行 `rurge module`，并在更新一个模块之后立刻更新只由它引用的外部资源。鉴权（`X-Key`）、错误体（`{"error":"<message>"}`）与无内容的成功响应（`{}`）沿用阶段 1 的约定，见 `docs/api/phase1.md`；本页只写阶段 5 新增与变了的。

**这一份写的是本地提交的行为：M1 的提交都在本地，CI 没有见过。** 下面每一处行为都只在一台 Windows 11 x86-64 开发机上的一次运行里由用例断言过（一台机器上的一次运行，不是 CI），没有手工验收。`modules/` 与 `modules.json` 在 Unix 上的权限（`0o700` 与 `0o600`）本机编译不到，CI 也还没有编译过。

## M1 模块

模块是 Surge 的 `.sgmodule`：一段带 `#!name`、`#!version`、`#!arguments` 一类的头、下面按节写行的文字。rurge 从两处找到它们。名字是 `#!name` 的值（去掉首尾空白之后不为空时）；没有时，本地模块用文件名去掉末尾的 `.sgmodule`（不分大小写；文件名就是 `.sgmodule` 时用整个文件名），已安装的模块用来源 URL 路径的最后一段：百分号解码之后以 `.sgmodule` 结尾（不分大小写）、去掉它之后不为空也没有控制字符时是去掉它之后的那一段，否则是 `module-<key 的前 8 个字符>`——路径的最后一段可能就是令牌，不拿来当名字（设计第 4.2、5.2、10.3 节）：

- **本地模块**：`-c` 那个 Profile 文件所在目录里文件名以 `.sgmodule` 结尾（ASCII 不分大小写）的普通文件，不进子目录，按文件名的字节序。它们是使用者的文件，rurge 只读，权限与兜底同 include 进来的本地文件（`Origin::Module` + `ModuleKind::Local` 是 `Reach::Anywhere`）。
- **已安装模块**：数据目录的 `modules/<key>.sgmodule`，由 `modules.json` 的 `installed` 列出。它们是下载到的文字，`Reach::Nowhere`：这些行不能把本机路径或程序写进配置（`W0033`）。

一个名字只有第一个模块算数（本地的排在已安装的前面，各自按上面的次序）。缺省时哪个模块都不启用，新发现、新装的都要先启用（`modules.json` 的 `modules` 里那一项 `enabled` 为真）。启用着、读成了、`#!system` 与 `#!requirement` 都合的模块按名字逐个叠到 Profile 上，详见设计第 4 ～ 7 节与 `rurge check --effective` 的输出（见下面）。

正在用的配置是上一次载入的结果（`Engine::runtime().config`）。**改状态的每一次都接着重载一次**（设计第 15 节），所以一次成功的改动之后，`GET /v1/modules` 与别处看到的都是新的；重载失败时状态照样写下了，答复里说得出重载失败。

### `GET /v1/modules`

要钥匙，同别的端点（没有钥匙 401 `{"error":"unauthorized"}`）。它只读正在用的配置，不需要数据目录里的 store：守护进程不管理模块时它照常答。

```json
{
  "available": ["A", "b", "router.com"],
  "enabled": ["A"],
  "modules": [
    {
      "name": "A",
      "enabled": true,
      "type": "local",
      "path": "/home/me/rurge/a.sgmodule",
      "description": "first",
      "category": null,
      "header": {"arguments": "token", "desc": "first", "name": "A", "version": "1.2"},
      "arguments": ["token"],
      "updated-at": 1793000000,
      "sections": {"Rule": 1}
    }
  ]
}
```

键（`crates/rurge-api/src/routes/modules.rs` 的 `item`）：

- `name`：载入给它的名字。
- `enabled`：存下的设置。名字在 `modules.json` 里没有一项时是 `false`。
- `type`：`local` 或 `installed`。
- `path`：文件的路径，`Path::display()` 的写法。
- `description`、`category`：头的 `#!desc` 与 `#!category`，没有或是空的时 `null`。
- `header`：整张头：`#!` 开头、带 `=` 的行，键是 `=` 之前的字段名（去掉首尾空白、转成小写），值去掉首尾空白；同一个字段写了两次时第一次的算数；`#!include` 与 `#!MANAGED-CONFIG` 不在内（`W0048`）。
- `arguments`：这个模块声明过的参数名（`#!arguments` 的次序，只有名字），**从没有值**。
- `updated-at`：这个文件的修改时间，距 Unix 纪元的整秒；取不到（或早于纪元）是 `null`。它不是 `modules.json` 里安装时记的 `updatedAt`。
- `sections` 或 `load-error` 二选一（设计第 7.3 节）。`sections` 是模块里每个节的行数，键是模块写的节名：叠上了的是叠进去的行数；没有启用、读得成的是启用之后要叠进去的行数（照同一张表数出来，不叠也不类型化，所以启用之后还可能因为类型化出了错误而叠不上）。`load-error` 是一句为什么不叠（见「诊断」一节的 `load-error` 表）：读不成、`#!system` 或 `#!requirement` 不合、同名的后一个、状态读不了、读模块时就有的错误，这几种不管启用与否都有；叠上之后类型化才出的错误只在启用、试着叠过之后才有。
- 没有 `applied`：要判断它叠没叠上，看 `enabled` 与有没有 `load-error`。

顶上的两个名字表：`available` 是找到的每个名字一次，按名字排；`enabled` 是其中存下的设置启用了的那些，也按名字排。`modules.json` 里有设置、而目录里没有这个模块的名字不进这两个表（`modules` 里当然也没有）。`modules` 的次序是载入时 `Config::modules` 的次序（本地模块按文件名，已安装的按 key）。

用例：`modules_lists_what_the_load_found`（形状与每一项）、`modules_list_a_load_error`（`load-error` 与没有 `sections`）、`module_changes_need_a_store`（没有 store 时列表照答），都在 `crates/rurge-api/tests/api.rs`。

### `GET /v1/modules/detail?name=<名字>[&sensitive=1]`

同一个模块，多一个 `text`：答复时读这个文件。

- `text` 是文件的内容；缺省经 `rurge_config::redact::redact_profile` 脱敏（同 `GET /v1/profiles/current` 的缺省），`sensitive` 不为 0 时是原文。参数的值不在文件里（文件里是代换之前的 `{{{名字}}}`），所以脱不脱敏都不带它们。
- 读不了、长于 4 MiB（`MAX_MODULE_BYTES`）、去掉 BOM 之后不是 UTF-8：`text` 是 `null`。
- 名字是 `modules` 里第一个相等的（区分大小写）；没有：404，``{"error":"no module is named `<名字>`"}``。
- 没有 `name`：400，文字是 axum 的查询串拒绝（`ApiError::bad_request(e.body_text())`，`crates/rurge-api/src/error.rs`），不是本页的哪一句。

用例：`module_detail_gives_the_text_redacted_unless_sensitive`（脱敏与 `sensitive=1`，且去掉 `text` 就是列表里的那一项）、`module_detail_of_an_unknown_name_is_404`。

### `POST /v1/modules`

存下一个或几个名字的 `enabled`，然后重载。请求是名字到布尔值的对象（手册的写法）：

```json
{"A": true, "b": false}
```

- 答复是重载的结果，与 `POST /v1/profiles/reload` 同形：`{"errors":0,"listenersRebound":false,"ok":true,"warnings":1}`。
- 体不是 JSON、不是对象、是空对象、有一个值不是布尔：400，`{"error":"the body must be a JSON object that maps module names to true or false"}`。这段文字是固定的，从不引请求的内容。
- 有一个名字不在 `available` 里：400，``{"error":"no module is named `<名字>`"}``，名字是按名字的次序第一个不在的。
- 只有 `enabled` 改：这个名字存下的参数值不动；名字原来没有一项时新建一项（`arguments` 是空的）。
- 400 与 500 都不写、不重载。守护进程不管理模块时（没有 store）：501，`{"error":"this rurge cannot change modules"}`，这一条先于读请求体。
- 写不成 `modules.json`：500，`{"error":"the module state cannot be written: <io 错误>"}`；读不了时是 `the module state cannot be read: <原因>; fix or remove modules.json`（两种都是 `ModuleError::State`，见「诊断」）。

用例：`post_modules_writes_the_settings_and_reloads`、`post_modules_refuses_a_name_it_does_not_list_or_a_value_that_is_not_a_boolean`、`a_broken_state_answers_500_and_is_left_as_it_is`、`module_changes_need_a_store`。

### `POST /v1/rurge/modules/install`

从 URL 下载一个模块，装进数据目录（**新装的不启用**），然后重载。请求：

```json
{"url": "https://example.com/router.com.sgmodule"}
```

- 答复：`{"name": "<装下的文字给的名字>", "reload": <重载的结果>}`，`reload` 的形状同 `POST /v1/modules` 的答复。
- 只收 `http` 与 `https`：别的方案 400，`a module is installed only from an http or https url`；`Url::parse` 读不了 400，`the url cannot be read: <url::ParseError>`。
- 用守护进程下载 Profile 来源的那一个客户端（地址的解析与出口同远程 `#!include`）：30 秒（`DOWNLOAD_TIMEOUT`），至多 4 MiB，重定向照那个客户端的缺省（GET 跟随至多 5 次，HTTPS 不跳到 HTTP）。
- 下载失败 400，`the download from <origin> failed: <原因>`：`<origin>` 是 `rurge_config::remote::origin(&url)`（`scheme://host[:port]/…`），`<原因>` 是 `http status <三位数>`、`the module is larger than 4 MiB` 或 `HttpError` 的文字。路径、查询串与用户名口令从不出现。
- 下载到了、不是模块 400：`the text is not UTF-8`、`the text is larger than 4 MiB`，或一节也没有时的 `the text is not a module: it has no section`。
- 体不是 `{"url": 字符串}`：400，`the body must be a JSON object with a string "url"`（固定的文字）。
- 守护进程以 `--no-network` 起（没有下载的客户端）400，`rurge was started with --no-network and downloads no module`；不管理模块时 501（同上面那一句）。
- 同一个 URL 再装一次是更新：`installed` 里那一项不动 `installedAt`、换成新的 `updatedAt`，名字与文件都换成新的，并照下面「更新之后的资源」刷新一次。
- 下载到的字节原样写进 `modules/<key>.sgmodule`（含 BOM）；`modules.json` 写不成时，这次原来没有装过的文件被删掉，答 500。
- 下载或检查失败时什么也不写，原来没有的 `modules.json` 与 `modules/` 也不建。`modules.json` 读不了：500（同 `POST /v1/modules` 的那一句），什么也不写。`modules/` 建不成或模块文件写不成：500，`the module file cannot be written: <io 错误>`，`modules.json` 不动。

用例：`install_downloads_the_module_and_reloads`、`install_refuses_what_is_not_a_module_and_keeps_nothing`、`an_install_url_with_a_token_never_comes_back`。

### `POST /v1/rurge/modules/update`

用存下的 URL 重新下载一个已安装的模块，然后重载。请求 `{"name": "<名字>"}`（别的形状 400，`the body must be a JSON object with a string "name"`）。

- 名字按文件给的名字找（`#!name`，没有或文件读不成时是上面说的已安装模块的缺省名字），区分大小写；找的是 `modules.json` 的 `installed` 与 `modules/` 下的文件，不看上一次载入。刚装上、还没进列表的模块照样找得到。
- 找不到 400，``no installed module is named `<名字>` ``。下载与检查同 `install`。
- 答复：`{"name": "<新文字现在给的名字>", "reload": <重载的结果>}`。文字改了 `#!name` 时名字跟着变，原来那个名字的设置不跟过去（设计第 19 节第 3 条）。
- 重载之后，只由这个模块引用的外部资源立刻更新（见「更新之后的资源」）；答复不等那些下载。
- 下载失败时原来那一份不动。

用例：`install_downloads_the_module_and_reloads`、`an_update_refreshes_the_resources_only_the_module_uses`（`crates/rurge-api/tests/api.rs`），以及 `module_install_update_and_remove_print_what_they_did`（`crates/rurge/tests/cli.rs`，经命令行走一遍）。

### `POST /v1/rurge/modules/remove`

删掉一个已安装模块的文件、`installed` 里那一项与 `modules` 里这个名字的设置，然后重载。请求 `{"name": "<名字>"}`（别的形状 400，同 `update` 的那一句）。

- 只收已安装的模块：本地模块是使用者的文件，不经 rurge 删；名字不是已安装的 400，``no installed module is named `<名字>` ``。
- 有一个同名的**本地**模块时留着这个名字的设置（它的 `enabled` 与参数属它）；没有别的已安装模块也叫这个名字、也没有同名的本地模块时，设置一起删掉。
- 答复只有重载的结果：`{"reload": <重载的结果>}`。
- 删文件在状态写下之后，删不掉不算失败（`installed` 里已经没有它，读的一侧不再列它）。

用例：`install_downloads_the_module_and_reloads`、`module_install_update_and_remove_print_what_they_did`。

### `POST /v1/rurge/modules/arguments`

存下或忘掉一个模块的参数值，然后重载。请求：

```json
{"name": "A", "arguments": {"token": "example", "other": null}}
```

- 值是字符串时存下，`null` 时删掉（回到模块自己的缺省值）。
- 答复只有重载的结果：`{"reload": <重载的结果>}`。
- 体不是 `{"name": 字符串, "arguments": 非空对象, 每个值是字符串或 null}`：400，`the body must be a JSON object with a string "name" and an object "arguments" that maps argument names to a string or null`（固定的文字）。
- 名字不是正在用的配置里的模块：400，``no module is named `<名字>` ``。
- 参数按名字的次序逐个看，第一个不合的答它的错，一个也不写：
  - 这个模块没有声明：``module `<名字>` declares no argument `<参数>` ``；
  - 值里有 `\r` 或 `\n`：``the value of `<参数>` has a line break``；
  - 值长于 4096 字节（`MAX_ARGUMENT_BYTES`）：``the value of `<参数>` is longer than 4096 bytes``。
- 一句错误里只有模块名与参数名，**从不带值**。
- 值存在 `modules.json` 里（设计第 14 节）。它出现在代换之后生效的配置里——一条规则的文字（请求记录的 `rule`、会话日志、`GET /v1/rules`）、`[MITM]` 的名单等，同使用者直接把这个值写进 Profile 一样，只受那个字段自己的脱敏保护——以及 `rurge check --effective` 的标准输出。它不出现在：模块的七个端点的答复与错误文本；诊断的消息与提示（遮回 `{{{名字}}}`）与模块载入时的日志（载入的问题都是诊断）；`Entry`、`ModuleSetting` 与 `ModuleInput` 的 `Debug`；`rurge module` 的输出。

用例：`arguments_refuse_what_the_module_does_not_declare_or_cannot_keep`（四种拒绝、4096 字节整好收下）、`module_set_and_unset_never_print_a_value`（命令行，值不进输出）。

### `GET /v1/external_resources` 的 `fromModule`

这是阶段 1 补遗的端点（`docs/api/phase1.md`）。每一项的 `fromModule` 阶段 1 起就有、恒为 `null`，M1a 起有值（设计第 13 节）：

- 字符串：只有模块引用这个资源，是那些模块里的第一个（按配置的次序）的名字；`null`：Profile（或 include、托管配置）也引用它，或者没有模块引用它。
- 看的是正在用的配置里引用它的项：规则的 `RULE-SET` / `DOMAIN-SET` 的 URL（含 `AND` / `OR` / `NOT` 里的）、内联规则集里的、`[Host]` 的、`[Map Local]` 的 URL 数据。本地文件与内置集合不在内。
- 键还是原来那个：`resource_key(&ResourceSource::Url(url))`。

用例：`from_module_goes_out_as_a_string_or_null`（`crates/rurge-api/src/routes/resources.rs` 的单测），`an_update_refreshes_the_resources_only_the_module_uses`（`crates/rurge-api/tests/api.rs`）。

### 更新之后的资源

`update` 与"同一个 URL 又装一次"的 `install` 在重载之后（不管重载成没成），对 `fromModule` 是这个名字的每个资源在后台各更新一次，与 `POST /v1/external_resources/update` 对一个 key 的做法相同（`crates/rurge-api/src/routes/modules.rs` 的 `refresh_module_resources`）。答复不等这些下载；结果在 `GET /v1/external_resources` 里看得见（同任何一次更新）。Profile 也引用的资源是 `null`，不在内。

### 数据目录

`modules.json`（rurge 专有，设计第 10.1 节）：

```json
{
  "version": 1,
  "modules": {
    "router.com": {"enabled": true, "arguments": {"hostname": "example.com"}}
  },
  "installed": {
    "5d41402abc4b2a76b9719d911017c592...": {
      "url": "https://example.com/router.com.sgmodule?token=<token>",
      "installedAt": 1793000000,
      "updatedAt": 1793000000
    }
  }
}
```

- 三个键：`version`（rurge 写的总是 1）、`modules`（名字 → `enabled` 与 `arguments`）、`installed`（key → 来源 `url` 与两个时间）。
- 装下的模块文件是 `modules/<key>.sgmodule`，`<key>` 是 `resource_key(&ResourceSource::Url(url))`（64 个小写十六进制字符），与资源管理器给外部资源的 key 同一个算法。
- `installedAt` 与 `updatedAt` 是距 Unix 纪元的整秒；早于纪元时是 0。
- 值的写法是 `serde_json::to_string_pretty` 加一个换行；先写同目录的 `modules.json.tmp` 再改名，读的人看到的总是某一份完整的版本。不认识的键原样写回（以后的版本可能加）。
- Unix 上 `modules.json` 与模块文件是 `0o600`、`modules/` 是 `0o700`（先写临时文件再改名，留着的旧临时文件先改成 `0o600`）；别的平台照数据目录的权限。**这一段本机编译不到，CI 也还没有编译过**。
- 读不了、不是这个格式、`version` 不是 1、`installed` 的键不是 64 个小写十六进制：这一次载入不叠任何模块，给一条没有位置的 `W0043`（见「诊断」）；守护进程的每一次改状态都答 500（`the module state cannot be read: <原因>; fix or remove modules.json`）。**文件不动**：不改名成 `.broken`、不删、不另存一份——参数值在里面，悄悄丢掉使用者看不出来。
- 只有守护进程写它；`rurge check`、`rurge reload`、`rurge status`、`rurge dns`、`rurge rule` 都只读。`rurge run --watch` 监视的是 Profile 与 include 进来的文件所在的目录（不进子目录），本地模块就在 Profile 自己的目录里：在那里改、新放、删掉一个本地模块都触发一次重载，重载时重新列这个目录（设计第 22 节第 21 条订正了第 15 节的那一句）。

### 命令行 `rurge module`

九个子命令都经运行中的守护进程的 HTTP API，找它的办法同 `rurge status`（`-c <Profile>` 的 `[General] http-api`，或 `--remote <HOST:PORT> --key <KEY>`；还有 `--data-dir` 与 `--platform`）。守护进程没有运行、或答 401 / 403：退出码与别的控制命令一样（连不上 1、401 与 403 是 2），错误是 `error: cannot reach rurge at <地址>: <原因>` 或 `error: rurge at <地址> answered <状态码>: <API 的 error>`。`install` 与 `update` 等 60 秒（下载 30 秒加重载），别的等 5 秒。

`rurge module list`：每个模块一行，没有模块时什么也不打，退出码 0。

```text
<名字> (<local|installed>, <enabled|disabled>[, version <#!version>], modified <时间>): <结局>
```

`<结局>` 有三种：`<节> <行数>, <节> <行数>`（节名按名字排，同 API 的 `sections`）、一节也没有时 `no line`、有 `load-error` 时 `not applied: <load-error>`（没有启用、读得成的模块列的是启用之后要叠的行数，同 API 的 `sections`）。`<时间>` 是 `YYYY-MM-DD HH:MM:SS UTC`（UTC，不是本机时区），`updated-at` 是 `null` 时是 `unknown`。例子：

```text
A (local, enabled, version 1.2, modified 2026-10-26 07:33:20 UTC): Rule 1
b (local, disabled, modified 2026-10-26 07:33:20 UTC): General 1
C (installed, enabled, modified unknown): not applied: for ios only
```

`rurge module show <名字> [--sensitive]`：先列出名字、类型、启用与否、路径、时间、整张头、参数名与节的行数（或 `load-error`），再是这个模块的原文。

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

- `header` 之下每个头字段一行、两个空格缩进、按键排；一个字段也没有时是 `header: none`。
- 没有参数时 `arguments: none`；有 load-error 时 `sections:` 那一行换成 `load-error: <load-error>`。
- `text` 缺省是脱敏的（同 API 的缺省），`--sensitive` 给原文；`text` 是 `null` 时这一行是 `text: (cannot be read)`，之后没有行。
- 名字、路径、头、参数名、节名、`load-error` 与原文的每一行都经同一个转义：控制字符（`\t` 除外）写成 `char::escape_default` 的写法（`\u{7}`、`\u{1b}`、`\r`），别的字符照旧，原文的换行照常换行。下载到的文字因此不能往终端里写控制序列。

改状态的七个子命令成功时先打一行，再打重载的结果：

```text
enabled: `A`, `b`
disabled: `b`
installed `Router`
updated `Router`
removed `Router`
set the arguments of `A`: `token`
unset the arguments of `A`: `token`
```

- 重载成功时第二行是 `reloaded: <N> error(s), <M> warning(s)`，退出码 0。
- 重载失败时第二行在标准错误，退出码 1：`the change is saved, but the reload failed: <N> error(s); the running configuration is unchanged`。
- `enable` / `disable` 的名字按给的次序、每个一次；`set` / `unset` 只打参数名，**从不出值**；`install` 成功时只打模块名（URL 是凭据，成功的输出里连 `origin` 也没有）；失败时同别的命令，打 API 答的那一句错误，下载失败的那一句最多到 `origin`。
- `set <名字> <参数>=<值>…` 的一项没有 `=`：不发请求，`error: an item has no "=": write each as <argument>=<value>`，退出码 2。同一个参数写两次，后写的胜。
- `unset` 给的值是 `null`，参数回到模块自己的缺省值。

用例：`crates/rurge/tests/cli.rs` 的 `mod run::modules`（`module_list_and_show_never_print_a_value`、`module_output_escapes_control_characters`、`module_commands_need_the_daemon`、`module_enable_and_disable_change_the_state_and_reload`、`module_set_and_unset_never_print_a_value`、`module_commands_print_a_failed_reload_and_exit_1`、`module_install_update_and_remove_print_what_they_did`、`module_install_waits_longer_than_5_seconds`、`module_install_without_the_network_says_so`、`a_module_installed_and_enabled_changes_where_a_request_goes`），`utc_writes_the_time_in_utc`、`shown_escapes_control_characters_but_the_tab`、`set_items_split_at_the_first_equals_sign`（`crates/rurge/src/cli/module.rs` 的单测）。

### `rurge check --effective`

```
Print the profile in effect, with the enabled modules applied, to stdout; the diagnostics go to stderr
```

叠加之后的 Profile 打到标准输出，诊断与末尾那一行（`<文件>: N error(s), M warning(s), K note(s)`）打到标准错误，所以标准输出本身还是一份能载入的 Profile；退出码同不带 `--effective` 时（0；有错误 2；`--strict` 有告警 1）。Profile 自己有错误时标准输出什么也不打。与 `--json` 不能同时给（clap 的 `conflicts_with`）。

输出以这几行注释起头，再按节列出启用的行（原文，代换之后；行内注释与行级条件不在）：

```text
# effective profile of main.conf
# modules applied, in this order: `A`, `B`
# modules enabled and not applied: `C` (for ios only)
# module `B`
```

第一行是 `-c` 给的写法；第二行只在有叠上的模块时出现（按叠的次序）；第三行只在有启用而没有叠上的模块时出现（带 `load-error`）。每一节里，来处相同的连续几行前面加一行 ``# module `<名字>` `` 或 `# profile`（include 进来的行算 Profile）；一节的行都来自 Profile 时不加。Profile 自己的头（`#!MANAGED-CONFIG` 等）不打印。

它读 `--data-dir` 里的 `modules.json`（缺省是平台的数据目录）与 `-c` 那个目录里的 `*.sgmodule`，不写、不建、不下载。用例：`the_effective_profile_of_design_9`。

### 诊断

模块带来的诊断共用现成的码（`crates/rurge-config/src/diagnostic.rs`），`rurge check` 的输出、`rurge run` 的告警与诊断都照现成的写法（英文、小写开头、不带句号；名字、键、节名用反引号）。表里"指哪一行"是说诊断的位置。

| 码 | 何时 | 消息的样子 |
| -- | ---- | ---------- |
| `W0043` | 状态读不了，这一次不叠任何模块 | `no module is applied: the module state cannot be read: <原因>` |
| `W0043` | `-c` 的目录列不出，这一次没有本地模块 | `no local module is read: the directory of the profile cannot be listed: <io 错误>` |
| `W0043` | 启用的模块不叠：读不成，或与另一个模块同名 | ``module `<名字>` in <路径> is not applied: <load-error>`` |
| `W0043` | 启用的模块不叠：`#!system` 或读不了的 `#!requirement` 把它排除（指那一行） | ``module `<名字>` is not applied: <load-error>`` |
| `W0043` | 启用的模块不叠：它自己带错误（位置与提示照原来那条，每个错误一条） | ``module `<名字>` is not applied: <原来的消息，遮挡过> (<原来的码>)`` |
| `W0044` | 模块里有它不能改的节（`[Proxy]`、`[Proxy Group]`、`[Keystore]`、`[Port Forwarding]`、`[Testing]`、`[Replica]` 与不认识的节；指模块的节头） | ``module `<模块名>` cannot change `[<节名>]`; the section is ignored`` |
| `W0045` | 模块在 `[MITM]` 里写了不能改的键（CA 的三个、`hostname-disabled`、`auto-quic-block`，以及别的未知键） | ``module `<模块名>` cannot change `<键>` in `[MITM]`; the line is ignored`` |
| `W0045` | 模块想在 `[Rule]` 里加一条 `FINAL` | ``module `<模块名>` cannot add a `FINAL` rule; the line is ignored`` |
| `W0046` | `#!arguments` 里的一项不认（名字不是字母数字与下划线、重名、没有名字） | ``argument `<名字>` in `#!arguments` is ignored: a name has letters, digits and underscores only``；``argument `<名字>` in `#!arguments` is ignored: the name is declared before``；``an argument without a name in `#!arguments` is ignored`` |
| `W0047` | 模块里的 `{{{名字}}}` 不是它声明过的参数，原样留着 | ``placeholder `{{{<名字>}}}` names no argument the module declares; it is left as it is`` |
| `W0048` | 模块里写了 `#!include` 或 `#!MANAGED-CONFIG`，那一行什么也不做 | `` `<指令>` does nothing in a module; the line is ignored `` |
| `W0049` | 模块里同一个节写了两段，后一段不叠 | ``section `[<节名>]` appears again in the module; this one is ignored`` |
| `I0006` | 模块的 `#!requirement` 为假，它不叠（指那一行；这一条是告知，不是告警） | ``module `<名字>` is not applied: requirement `<表达式>` not met`` |

提示（`codes::hint`，照项目对提示的规矩：一句 ASCII、小写开头、无句号）：

- `W0044`：`a module may change only the sections the Surge manual lists for modules`
- `W0046`：`name each argument once, with letters, digits and underscores only`
- `W0047`：`declare the name in the #!arguments line of the module, or remove the placeholder`
- `W0048`：`a module cannot include files or name a managed profile; remove the line`
- `W0049`：`move the lines into the first section of that name`
- `W0045` 的两处各有各的：`[MITM]` 的键是一句（`a module may change only hostname, client-source-address, skip-server-cert-verify, tcp-connection and h2 in [MITM]`），`FINAL` 那一处是另一句（`the FINAL rule of the profile stays the last rule; remove the line from the module`）。
- `W0043` 的每一处自带（读不成、同名、`#!system`、`#!requirement`、状态、目录各不同；带错误的那一种用原来那条的提示）；`I0006` 没有提示，同 `I0002`。

`load-error`（API 的 `load-error` 与 `rurge module list`、`show` 里的 `not applied: …`）是这几句：

| 何时 | 文字 |
| ---- | ---- |
| 文件长于 4 MiB | `the file is larger than 4 MiB` |
| 文件读不成 | `the file cannot be read: <io 错误>` |
| 不是 UTF-8 | `the file is not UTF-8` |
| `#!system` 不是本机 | `for <值> only`；值长于 32 个字符时是 `for another system only` |
| `#!requirement` 读不了 | `the requirement cannot be read: <原因>` |
| `#!requirement` 为假 | ``requirement `<表达式>` not met`` |
| 与另一个模块同名（本地的排在前面） | `another module has this name: <第一个的路径>` |
| 状态读不了 | `the module state cannot be read: <原因>` |
| 带错误：读模块时的错误，或叠上之后类型化出的错误 | 第一条错误的消息（不带码），代换进去的值遮回 `{{{名字}}}` |

`<原因>` 是 `modules.json` 读不了的四句之一：`` `modules.json` cannot be read: <io 错误> ``、`` `modules.json` is not a module state this rurge can read (line <行>, column <列>) ``、`` `modules.json` has version <N>; this rurge reads version 1 ``、`` `modules.json` names an installed module by a key that is not 64 lowercase hexadecimal digits ``。

### 没有覆盖的

- 没有手工验收；**M1 的提交都在本地，CI 没有见过**，上面每一条只在一台 Windows 11 x86-64 开发机上的一次运行里证明过。
- Unix 上的权限（`0o600` 的文件与 `0o700` 的 `modules/`）本机编译不到，CI 也还没有编译过，没有在真机上 `ls -l` 过。
- Dashboard 的模块页、`profile diff`、守护进程不在时用命令行管理模块、`rule match` / `rule explain` 报规则出自哪个模块、内部模块：都不在 M1（设计第 1 节「不做」一栏）。
- `[Script]` 不生效：模块的 `[Script]` 行照样叠上去，也照样是 `W0016`，到阶段 5 / M2 才跑。`[Ponte]`、`[DHCP]`、`[Tailscale *]`、`[Panel]` 的行同样叠上而不生效。
- `rurge module` 的九个命令都要一个运行中的守护进程；本机没有离线的模块管理（设计第 1 节）。