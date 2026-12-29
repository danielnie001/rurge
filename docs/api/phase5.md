# rurge HTTP API（阶段 5）

**2026-12-29 更新**　脚本全局对象、请求回调和通知载荷见「M4b　QuickJS 全局 API 与通知脚本」，HTTP 脚本的[应答尾部字段](#response-trailers)见文末。前面各节保留各自实现时的状态。

阶段 5 和阶段 6 / M1 已通过[第 29 次三平台 CI](https://github.com/danielnie001/rurge/actions/runs/52457357167)。下文中提交与 CI 状态按原里程碑记录。阶段 6 / M2 的[信息面板](phase6.md#panels)已接入 `$input`、`button` 和 `auto-interval`。

阶段 6 / M1 已接入[手动执行和 `$trigger`](phase6.md)。下文两条评估路径返回 404 的记录只适用于阶段 5。

阶段 5 / M1（模块）、M2a（脚本里不要引擎的部分）、M3a（不要引擎的挂接）与 M4a（其余的全局 API，不要引擎的部分）的 API 参考；M2a、M3a 与 M4a 的设计、计划与它们新增和变了的写在后面「M2a」「M3a」「M4a」三节，这一段与下一段说的是 M1。M1 的设计是 `docs/superpowers/specs/2026-11-12-phase5-m1-modules-design.md`，两份计划是 `docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md`（M1a：读与叠加）与 `docs/superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md`（M1b：管理）。M1a 读的是本地模块（`-c` 那个文件所在目录里的 `*.sgmodule`）与数据目录里装下的模块，按名字把它们叠到 Profile 上；它没有新增端点，但让 `GET /v1/external_resources` 每一项的 `fromModule` 有了值（阶段 1 起这个键恒为 `null`），并给 `rurge check` 加了 `--effective`。M1b 新增**七个端点**——`GET /v1/modules`、`GET /v1/modules/detail`、`POST /v1/modules` 与 rurge 专有的四个 `POST /v1/rurge/modules/…`——与命令行 `rurge module`，并在更新一个模块之后立刻更新只由它引用的外部资源。鉴权（`X-Key`）、错误体（`{"error":"<message>"}`）与无内容的成功响应（`{}`）沿用阶段 1 的约定，见 `docs/api/phase1.md`；本页只写阶段 5 新增与变了的。

**这一份写的是本地提交的行为：M1、M2a、M3a 与 M4a 的提交都在本地，CI 没有见过。** 下面每一处行为都只在一台 Windows 11 x86-64 开发机上的一次运行里由用例断言过（一台机器上的一次运行，不是 CI），没有手工验收。`modules/` 与 `modules.json` 在 Unix 上的权限（`0o700` 与 `0o600`）本机编译不到，CI 也还没有编译过；M2a 的 `scripts/store/` 与 `scripts/logs/` 同样。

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

## M2a 脚本里不要引擎的部分

设计是 `docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`，计划是 `docs/superpowers/plans/2026-11-13-phase5-m2a-script-no-engine-plan.md`。M2a 做的是脚本里用不到 JavaScript 引擎的那一半：`[Script]` 一节被读出来、类型化（从 `W0016` 的名单拿掉），本机的脚本在载入时读一遍、URL 的脚本登记成外部资源，`scripting` 开关生效，`GET /v1/scripting` 列出脚本；另在新 crate `rurge-script` 里写了 cron 的时间表、`$persistentStore` 的存放、脚本的日志文件与运行器，它们有各自的用例，**还没有接到引擎上**。

**M2a 做完时还没有任何脚本会运行**：没有 JavaScript 引擎（M2b，等项目所有者回答总设计 Q1），`http-request`、`rule`、`dns` 等挂接在 M3。下面写的是载入、诊断与 API 看得见的部分。

### `[Script]` 的一行

两种写法（手册）：现代形式 `名字 = key=value, …`，旧形式 `<类型> <值> <参数>`（例如 `http-response ^http://example.com script-path=x.js,requires-body=true`）。一行按下面的次序认，第一条成立的就是（设计第 3.1 节，`crates/rurge-config/src/script.rs` 的 `split_line`）：

1. 在第一个 `=` 处切成左右两半，同别的定义行（`value.rs` 的 `split_definition`）；没有 `=`、或左半去掉首尾空白之后是空的：这一行不认（`W0050`，见「诊断」）。
2. 左半里没有空格与制表符：现代形式，名字是左半。
3. 这一行的第一个词（到第一个空格或制表符为止，照写的样子）按 ASCII 不分大小写是七种类型之一：试着照旧形式读。第一个词之后跳过空白，下一个词是值——可以整个包在 `"` 里（到下一个 `"` 为止，里面不转义；引号没有闭合就不是旧形式），否则到下一个空白为止，值是空的也不是旧形式；再跳过空白，余下的是空的、或余下的第一项是 `key=value` 而 `key` 去掉首尾空白之后不空、不带空格与制表符，旧形式成立。
4. 否则是现代形式，名字是左半（名字里可以有空格：`My Script = type=cron,…`；`cron job = type=cron,…` 也是，它在第 3 步试旧形式时余下的第一项是 `= type=cron`，键是空的）。

旧形式的值落到参数上：`http-request`、`http-response` 落到 `pattern`，`cron` 落到 `cronexp`，`event` 落到 `event-name`；`rule`、`dns`、`generic` 的值是名字。参数里又写了同一个键的，以值为准（值在前面，同一个键写了两次取第一个），不另告警。

参数照现代形式右半的读法切（`value.rs` 的 `split_fields`：引号只在一项的开头或第一个 `=` 之后打开，括号里的逗号不切），键按 ASCII 不分大小写。

### 名字

- 现代形式：左半（去掉首尾空白）。旧形式：`rule`、`dns`、`generic` 是值（去掉首尾空白）；`http-request`、`http-response`、`cron`、`event` 取 `script-path` 的最后一段——去掉首尾空白，URL（`http://`、`https://` 开头，不分大小写）先去掉 `?` 与 `#` 之后的部分，再取最后一个 `/` 或 `\` 之后的部分；不做百分号解码。取出来是空的（例如 URL 以 `/` 结尾）：这一行不认（`W0050`）。
- 名字区分大小写（同策略名）。同名的第二行不认（`W0051`）。比较在叠加之后的整节上做，模块的行在最前（M1），所以模块里定义的同名脚本盖过 Profile 的。

### 15 个参数

| 参数 | 取值 | 缺省 | 用于 | 写错了 |
| ---- | ---- | ---- | ---- | ------ |
| `type` | `http-request`、`http-response`、`rule`、`dns`、`event`、`cron`、`generic`，ASCII 不分大小写 | `generic` | 全部 | 不认这一行（`W0050`） |
| `script-path` | 本机路径，或 `http://`、`https://` 开头（不分大小写）的 URL | 必填 | 全部 | 缺了或是空白：不认这一行（`W0050`）；URL 读不出：不认这一行（`W0012`） |
| `script-update-interval` | 整数秒 | 86400 | URL 的脚本 | 不认这一行（`W0012`）；写在本机路径的脚本上是 `W0028`、忽略这一项 |
| `timeout` | 大于 0 的整数秒 | 5 | 全部 | 不认这一行（`W0012`） |
| `argument` | 任意文字 | 没有 | 全部 | — |
| `engine` | `auto`、`jsc`、`webview`，不分大小写 | `auto` | 全部 | 不认这一行（`W0012`）；三种都收、不区分 |
| `debug` | 布尔 | `false` | 全部 | 不认这一行（`W0012`） |
| `pattern` | 正则（`fancy-regex`，同 `[URL Rewrite]` 等） | — | `http-request`、`http-response` 必填 | 缺了：不认这一行（`W0050`）；编不过：不认这一行（`W0012`，`{reason}` 是编译器的说明） |
| `requires-body` | 布尔 | `false` | `http-request`、`http-response` | 不认这一行（`W0012`） |
| `max-size` | `-1`（只受硬上限）或非负的整数字节 | 10485760 | `http-request`、`http-response` | 不认这一行（`W0012`）；M2 只读进类型，M3 才用 |
| `binary-body-mode` | 布尔 | `false` | `http-request`、`http-response` | 不认这一行（`W0012`） |
| `full-header-mode` | 布尔 | `false` | `http-request`、`http-response` | 不认这一行（`W0012`） |
| `cronexp` | cron 表达式（见「cron 表达式」） | — | `cron` 必填 | 缺了：不认这一行（`W0050`）；读不出：不认这一行（`W0012`） |
| `event-name` | `engine-started`、`profile-reloaded`、`network-changed`、`notification`，不分大小写 | 没有：永不运行（手册） | `event` | 不认这一行（`W0012`） |
| `wake-system` | 布尔 | `false` | `cron` | 不认这一行（`W0012`）；收下、没有效果，不告警 |

- 布尔照现有参数的读法（`value.rs` 的 `parse_bool`）：`true`、`1`、`yes` 与 `false`、`0`、`no`，不分大小写。
- `script-update-interval` 读成 `i64`，0 与负数照收，交给资源管理器已有的处理（同 `RULE-SET` 的 `update-interval`）。
- 不认识的键：`W0001`、忽略这一项，这一行照常。没有 `=` 的项（例如 `argument` 的值没加引号、逗号之后的那一段）也是 `W0001`，消息里不写它。
- 用在不适用的类型上（例如 `cron` 写了 `pattern`、`rule` 写了 `cronexp`）：`W0028`、忽略这一项，不再读它的值，所以一个参数至多一条诊断。
- 同一个键写了两次：取第一个（`ParamMap::get`），不另告警。
- `argument` 的值在类型里是 `Secret<String>`，`Debug`、诊断与 API 都不显示它；脱敏视图（`GET /v1/profiles/current` 与模块的 `detail`）照两种写法各遮一遍（`crates/rurge-config/src/redact.rs`）。
- 一行读的次序（计划 P5 ①）：先认名字（`W0050`），再看 `type`、`script-path`、必填的 `pattern` 与 `cronexp`（都是 `W0050`）——这几处有一处不合就不认这一行、不再往下说；然后逐项看键（`W0001`、`W0028`），再逐个读值：每个读不出的一条 `W0012`，都读完，有读不出的就不认这一行；值都读得出、`script-path` 又是本机路径时问 `Reach`（`W0033`，见「脚本的来源」），被拒的行不占名字；最后在整节上比名字（`W0051`）与 cron 的次数（`I0007`）。

### 脚本的来源

`script-path` 以 `http://` 或 `https://`（ASCII 不分大小写）开头的是 URL，别的都是本机路径（`file://` 也是：它读不到，成为缺失）。

**本机路径**（设计第 6.1 节）：

- 只在用户自己的文字里认：主 Profile、本地 include、本地模块（`Reach::Anywhere`）。托管配置的副本与别的下载到的文字（远程 include、已安装的模块）里写本机路径的行不认，给 `W0033`（见「诊断」）；下载到的文字里相对的路径同样拒绝，不照下载的地址拼成 URL。
- 相对路径从 `-c` 那个 Profile 文件所在的目录算起；本地模块就在这个目录里，模块里的相对路径也从这里算。
- **载入时读**：启动、重载、`rurge check` 与别的读 Profile 的命令每一次载入都读一遍。先看文件：不在是 `NotFound`，不是文件是 `NotAFile`，大于 **16 MiB** 的不读（`TooLarge`），别的读错是 `Unreadable`（系统的说明）；读出来去掉开头的一个 BOM，再按严格的 UTF-8 解（`NotUtf8`）。几行写的是同一个文件（按解析之后的路径）只读一次。
- 读不成的脚本这一行照样留着（`GET /v1/scripting` 列它、`available` 是 `false`），每一行给一条 `W0052`。消息里的路径是这一行写的 `script-path`（去掉首尾空白），不是解析之后的路径，所以同一份 Profile 在各台机器上的消息相同；相对路径从哪里算由提示说。运行时不再重复告警。

**URL**（设计第 6.2 节）：

- `Url::parse` 读不出：不认这一行（`W0012`，`not a URL rurge can download`）。
- 建运行时的时候（启动与每次重载），每个 URL 的脚本登记成一个外部资源，类型是 `script`（`GET /v1/external_resources` 每一项的 `type`），间隔是 `script-update-interval`；几行脚本用同一个 URL 时是同一个资源，间隔照资源管理器已有的规矩合并。标签是 `script <key 的前 8 个字符> (<scheme://host[:port]/…>)`：脚本的 URL 常把令牌放在查询里，列表与日志里只显示到源站（`rurge_config::remote::origin`）。
- 下载到的文字照本机脚本的同一种读法检查（去掉一个 BOM 之后是严格的 UTF-8、不大于 16 MiB，`script::check_text`）；不合格的下载记为这一次失败、留着上一份好的副本，外部资源的 `error` 是 `it is larger than 16 MiB` 或 `it is not UTF-8`。
- **启动不等下载**：还没有可用副本的 URL 脚本在 `GET /v1/scripting` 里 `available` 是 `false`；下载失败的日志照资源管理器已有的写法。
- `fromModule`：URL 的脚本进 M1a 的 `Config::url_uses`（排在 Map Local 之后，按 `[Script]` 的次序），所以只由一个模块引用的脚本在 `GET /v1/external_resources` 里带这个模块的名字，`POST /v1/rurge/modules/update` 也就刷新它引用的脚本。

### cron 表达式

`cronexp` 在载入时读（`crates/rurge-config/src/cron.rs`），读不出的那一行不认（`W0012`，`{reason}` 见「诊断」）。

- 段由一个或多个空格、制表符分开：**五段**（分、时、日、月、周）或**六段**（前加秒）。
- 每段是逗号分开的项；每项是 `*`、一个数或 `a-b`，后面可以跟 `/n`（`n` 是不小于 1 的整数）。`*/n` 从这一段的最小值起每 `n` 个取一个，`a-b/n` 在区间里每 `n` 个取一个，`a/n` 当作 `a-最大值/n`（手册没有写，照 Quartz 等的读法，登记）。数只认 ASCII 数字（`+5` 读不出）。
- 范围：秒与分 0 ～ 59、时 0 ～ 23、日 1 ～ 31、月 1 ～ 12、周 0 ～ 7（0 与 7 都是星期日）。月份 `jan` ～ `dec` 与星期 `sun` ～ `sat` 的英文缩写不分大小写，能用在区间里（`mon-fri`）。超出范围、`a > b`、空的项、`n` 是 0 或不是数：读不出。
- 日与周（Vixie cron 的读法）：两段都不以 `*` 开头时满足其一就算，否则两段都要满足。
- 永远不会到的表达式（例如 `0 0 31 2 *`）读得出、不告警。
- 一小时里多于 10 次（秒一段里的个数乘分一段里的个数大于 10）：一条 `I0007`，照样运行（手册说 iOS 上会耗电；rurge 跑在桌面与服务器上，这是告知，不是告警，`rurge check --strict` 不因此失败）。
- 下一次怎样算、夏令时的两种情形与错过的不补跑写在 `rurge-script` 的时间表里（设计第 5.3、5.4 节），M2b 接上；M2a 里 cron 脚本不运行。

### `/v1/features/scripting`

`GET` 给 `{"enabled":bool}`，是真实的状态。`POST {"enabled":bool}` 给 `{}`，并把开关写进 `state.json`（`version` 是 2，`features.scripting` 是布尔；设计第 10.1 节写的"答新的状态"由设计第 20 节第 8 条订正成 `{}`，同别的开关）。阶段 1 的参考（`docs/api/phase1.md`）里 `scripting` 恒为 `{"enabled":false}`、`POST` 回 501 的那两句由这里订正：M2a 起六个开关——`system_proxy`、`enhanced_mode`、`mitm`、`capture`、`rewrite`、`scripting`——都是活的，`POST /v1/features/{name}` 对认得的名字不再回 501，不认得的名字照旧 404。

缺省是**开**（没设过时；总设计 P5-D21）。启动时 `state.json` 里记着的值由 `Engine::restore_switches` 装回开关，不写盘；第 1 版的 `state.json` 里的 `scripting` 不算使用者的选择，读的时候丢掉（同 `mitm`、`capture`、`rewrite`，见 `docs/api/phase4.md` 的「`state.json` 第 2 版」）。重载不改它。

`POST` 之后有一行 INFO（L9，`crates/rurge-api/src/routes/features.rs`）：消息 `scripting switched via http-api`，字段 `enabled`（`true` / `false`）。

**M2a 里这个开关没有看得见的效果**：没有脚本在跑；`GET /v1/scripting` 不按它过滤，关着时照样列出每一个脚本。M2b 起运行器在提交时与从队列取出时各读一次（设计第 9.3 节，见下面「`rurge-script`」一节的运行器）。

用例 `the_scripting_switch_is_read_switched_and_kept`（`crates/rurge-api/tests/api.rs`：缺省开、切换、`state.json` 的 `version` 2 与 `features.scripting`）、`the_scripting_switch_is_kept_in_state_json_and_restored`（`crates/rurge-engine/tests/capture.rs`：没设过时是开、存下的值装回）。

### `GET /v1/scripting`

给 `{"scripts":[…]}`：在用的这一代配置里认下来的每一行 `[Script]` 一项，按 `[Script]` 的次序，模块叠上之后的（模块的行在 Profile 自己的行之前，同 M1 的行式节）。阶段 1 的参考里恒为 `{"scripts":[]}` 的那一行由这里订正。不认的行（`W0050`、`W0051`、值读不出的 `W0012`、被 `Reach` 拒绝的 `W0033`）不在里面；认下来而文字读不成的（`W0052`）在里面，`available` 是 `false`。手册没有给这个端点的形状，下面是 rurge 的（设计第 10.2 节）。一个 `cron` 脚本的例子（对象的键照 rurge 输出的样子按字母排；不要依赖键的次序）：

```json
{"scripts":[{"available":true,"cronexp":"0 2 * * *","debug":true,"fromModule":null,"local":true,"name":"nightly","path":"/etc/rurge/cron.js","timeout":7,"type":"cron"}]}
```

每一项都有的八个键：

- `name`：脚本名（见「名字」）。
- `type`：手册的写法，`http-request`、`http-response`、`rule`、`dns`、`event`、`cron`、`generic` 之一。
- `path`：本机的脚本是解析之后的路径（相对路径从 `-c` 那个 Profile 文件所在的目录算起，见「脚本的来源」）；URL 的脚本是它那个外部资源的标签 `script <key 的前 8 个字符> (<scheme://host[:port]/…>)`，与 `GET /v1/external_resources` 那一项的 `path` 相同，**不是 URL**——用户名、口令、路径与查询都不在里面。
- `local`：是不是本机路径。
- `available`：本机的脚本是这一次载入读到了文字；URL 的脚本是它的资源手里有一份可用的副本（下载到的，或数据目录里缓存着的；下载失败了而手里留着上一份的也算）。
- `timeout`：秒，整数（缺省 5）。
- `debug`：布尔（缺省 `false`）。
- `fromModule`：这一行来自哪个模块的名字；Profile 自己的行（include 进来的也算）是 `null`。按这一行所在的文件对 M1 的 `Config::modules`，同 `GET /v1/external_resources` 的 `fromModule` 的那张表。

按类型多的键：

- `http-request` 与 `http-response`：`pattern`（正则照写的样子）、`requiresBody`、`maxSize`（字节数；`-1` 表示只受 M3 的硬上限）、`binaryBodyMode`、`fullHeaderMode`。
- `cron`：`cronexp`（照写的样子，去掉首尾空白）。
- `event`：`eventName`（手册的写法：`engine-started`、`profile-reloaded`、`network-changed`、`notification` 之一；没写时是 `null`）。
- `rule`、`dns`、`generic` 不多键。

**从不给 `argument`**：它的值不给，有没有写 `argument` 也不给（设计第 13 节）；脚本的文字也不给。M2b 每项多一个 `runs`（设计第 9.4 节的计数），M2a 里没有这个键。

用例 `scripting_lists_the_scripts_in_order`（`crates/rurge-api/tests/api.rs`：模块的行在前、`cron` 一项整个对上、`http-response` 的五个键、没有副本的 URL 脚本与它的标签）、`scripting_never_shows_an_argument_or_a_token`（URL 里的口令与查询、两种写法的 `argument` 都不出现，连 `argument` 这个词也没有）、`an_engine_lists_its_scripts`（`crates/rurge-engine/tests/external_resources.rs`：`Engine::scripts()` 的次序、`fromModule`、`available` 的两种情形、标签与外部资源列表相同）。

### 诊断

`[Script]` 的诊断都指那一行，消息以 `[Script] ` 开头，认得出名字的带上名字；值本身不进消息（`argument` 从不进）。照兼容性原则只告警、不让载入失败。新的码是 `W0050`、`W0051`、`W0052` 与 `I0007`，沿用的是 `W0001`、`W0012`、`W0028` 与 `W0033`（`crates/rurge-config/src/diagnostic.rs`）。`W0016`（解析了但不生效的节）的消息里不再有 `[Script]`。

| 码 | 何时 | 消息的样子 |
| -- | ---- | ---------- |
| `W0050` | 没有名字：没有 `=`、左半是空的、旧形式的名字取出来是空的 | `[Script]: the line has no script name; the line is ignored` |
| `W0050` | 缺 `script-path`，或它是空白 | ``[Script] `<名字>`: `script-path` is required; the line is ignored`` |
| `W0050` | 不认识的 `type`（`<值>` 是写的样子，去掉首尾空白） | ``[Script] `<名字>`: unknown script type `<值>`; the line is ignored`` |
| `W0050` | `http-request`、`http-response` 缺 `pattern`，`cron` 缺 `cronexp`（只看写没写：`pattern=` 算写了） | ``[Script] `<名字>`: `<参数>` is required for a `<类型>` script; the line is ignored`` |
| `W0012` | 一个参数的值读不出（`<原因>` 见下） | ``[Script] `<名字>`: invalid `<参数>`: <原因>; the line is ignored`` |
| `W0051` | 同名的第二行 | ``[Script] `<名字>`: a script of this name is already defined; the line is ignored`` |
| `W0001` | 不认识的键，键是普通的名字 | ``[Script] `<名字>`: unknown parameter `<键>` ignored`` |
| `W0001` | 不认识的键不是普通的名字，或没有 `=` 的项 | ``[Script] `<名字>`: unknown parameter ignored`` |
| `W0028` | 参数不适用于这个类型（`<参数>` 是小写的键） | ``[Script] `<名字>`: `<参数>` does not apply to `<类型>` scripts; ignored`` |
| `W0028` | 本机路径的脚本写了 `script-update-interval` | ``[Script] `<名字>`: `script-update-interval` does not apply to a local script; ignored`` |
| `W0033` | 托管配置的副本里写了本机路径 | ``[Script] `<名字>`: the downloaded copy of a managed profile cannot run a local script; the line is ignored`` |
| `W0033` | 别的下载到的文字（远程 include、已安装的模块）里写了本机路径 | ``[Script] `<名字>`: a downloaded file cannot run a local script; the line is ignored`` |
| `W0052` | 本机的脚本读不成（`<路径>` 是写的 `script-path`，`<为什么>` 见下）；这一行留着 | ``[Script] `<名字>`: the script `<路径>` cannot be used: <为什么>; it has no effect until it can`` |
| `I0007` | cron 一小时里多于 10 次（这一条是告知，不是告警） | ``[Script] `<名字>`: `cronexp` fires more than 10 times an hour`` |

`W0012` 的 `<原因>`：

| 参数 | 文字 |
| ---- | ---- |
| `script-path`（`http://`、`https://` 开头而 URL 读不出） | `not a URL rurge can download` |
| `script-update-interval` | `expected a whole number of seconds` |
| `timeout` | `expected a whole number of seconds greater than 0` |
| `engine` | `expected auto, jsc or webview` |
| `debug`、`requires-body`、`binary-body-mode`、`full-header-mode`、`wake-system` | `expected true or false` |
| `max-size` | `expected -1 or a number of bytes` |
| `event-name` | `expected engine-started, profile-reloaded, network-changed or notification` |
| `pattern` | 正则编译器（`fancy-regex`）的说明 |
| `cronexp`：段数不是 5 或 6（`<n>` 是段数，空的是 0） | `expected 5 or 6 fields, found <n>` |
| `cronexp`：一段里的一项读不出（`<段>` 是 `second`、`minute`、`hour`、`day`、`month`、`weekday`，`<项>` 是那一项写的样子） | ``invalid <段> field `<项>` `` |

`W0052` 的 `<为什么>`（同一句也是 URL 脚本下载之后检查不过时外部资源的 `error`）：`it does not exist`、`it is not a file`、`it is larger than 16 MiB`、`it is not UTF-8`，读错时是系统的说明（`std::io::Error` 的文字）。

提示（`codes::hint`，照项目对提示的规矩：一句 ASCII、小写开头、无句号）：

- `W0050` 的四处各有各的：没有名字 `start the line with a name and an equals sign`；缺 `script-path` `give the script a script-path`；不认识的 `type` `use http-request, http-response, rule, dns, event, cron or generic`；缺必填的参数 `add the parameter this type of script needs`。
- `W0051`：`give each script a name of its own`；`I0007`：`rurge runs it as written; on iOS, Surge warns that it costs battery`。
- `W0052` 的五种原因各有各的：不在 `a relative path starts at the folder of the profile`；不是文件 ``point `script-path` at a file``；太大 `a script may be at most 16 MiB`；不是 UTF-8 `save the script as UTF-8`；读错 `check that rurge may read the file`。
- `W0033` 的两处：托管配置的副本 ``give `script-path` a URL instead``；别的下载到的文字 `write the line in the local profile to run a local script`。
- `W0001` 照它的缺省提示（`check the spelling against the Surge manual, or remove it`）；`W0012` 与 `W0028` 没有提示，同它们在别处。

### `rurge-script`：写好了、还没有接上的四样

新 crate `rurge-script` 不认识 JavaScript：下面四样各有用例，M2b 接上引擎时才在运行中出现。M2a 里守护进程不建它们，数据目录里也不会出现 `scripts/` 目录。

- **cron 的时间表**（`schedule.rs`，设计第 5.3、5.4 节）：下一次在本地的墙上时间里往后找，从 `after` 的下一秒（六段）或下一分钟的第 0 秒（五段）起，逐段跳、不逐秒试，至多往后找 9 年，找不到就是不会定时运行。夏令时开始时跳过的那一段本地时间**跳过**；结束时出现两次的那一段**只认早的那一次**，所以每 5 分钟一次的表达式在重复的那一小时里停下（登记）。到点时晚于应到的时刻 **60 秒**以上的不跑（机器睡过、墙上的时钟往前跳：错过的不补跑），下一次从当时重新算。它是纯的：时间由调用方给，不读时钟、不起线程。
- **`$persistentStore` 的存放**（`store.rs`，设计第 7 节）：数据目录下的 `scripts/store/`，第一次写时建，每项一个文件，文件里就是值本身（UTF-8）。一项的身份是 `key:` 加键（任何脚本给同一个键就是同一项），或省略键时 `path:` 加这一行写的 `script-path`（去掉首尾空白）；键是空的、带 `/`、`\` 或 NUL、恰好是 `.` 或 `..` 的不收。文件名是可读的部分（键或 `script-path` 的最后一段，字母、数字、`-`、`_` 之外换成 `_`，至多 48 个字符）加 `-` 加身份的 SHA-256 的前 8 个字节（16 个十六进制数字）。值至多 **32 MiB**；写是先写同目录的临时文件再改名替换，后写的赢；Unix 上文件 `0o600`、目录 `0o700`。
- **日志文件**（`logs.rs`，设计第 8 节）：数据目录下的 `scripts/logs/`，每个脚本一个文件，文件名照上面的办法由 `name:` 加脚本名得来，后缀 `.log`。一条记录写成 `[<sessionID>] <文字>` 加一个换行，至多 **512 KiB**，超了在字符的边界上截断、接 ` [truncated]`；文件再写就超过 **2 MiB** 时先改名成 `.log.1`（替换上一个）再开新的，所以每个脚本至多 4 MiB。Unix 上文件 `0o600`、目录 `0o700`。
- **运行器**（`runner.rs`，设计第 9 节）：一个先进先出的队列加固定数目的工作线程（名字是 `rurge-script-<i>`，各 8 MiB 的栈）；系统不给线程时 `Runner::new` 先关掉已经起了的，再交回这个错误。一次运行的时限从进队列算起：排着队就到了时限的不跑，结局是 `timeout`；跑着到了时限的由执行者看到 `interrupted()` 变真之后停下。`scripting` 开关看两次——提交时关着立刻是 `disabled`，工作线程取到时关着也是 `disabled`——已经交给执行者的跑完。`submit_exclusive`（给 cron 用）在同一个名字已有一次在排队或在跑时立刻是 `skipped`。结局有十种（见下面日志行一节的 `<outcome>`）；执行者在 rurge 里 panic 是 `failed`，那个工作线程照旧去取下一项。每个脚本名按结局计数，并累计排队与运行的毫秒，计数跟着运行器活着。关闭（`close`）之后的提交立刻是 `cancelled`；它把排着队的各项以 `cancelled` 结束、叫醒在等的执行者，再至多等给定的时间让工作线程退出，等不到的不再管；再调一次立刻返回，丢掉运行器时以零等待关闭。拿到一次运行的结局时它已经不算在途，所以紧接着对同一个名字 `submit_exclusive` 不会是 `skipped`；提交时就结束的三种（关闭之后的 `cancelled`、开关关着的 `disabled`、`skipped`）与关闭时清掉的排队项，排队与运行的毫秒都记 0。

### rurge 的日志行

M2a 里会出现的只有 L9；L1 ～ L8 写在 `rurge-script` 里，M2b 接上运行器之后才会出现。消息里不写键、值、`argument` 与异常的消息：存储只写身份的哈希（`<hash>` 是身份的 SHA-256 的前 8 个字节），日志文件只写脚本名。

| # | 级别 | 何时 | 消息 |
| - | ---- | ---- | ---- |
| L1 | DEBUG | 写存储的一项失败 | `cannot write the persistent store item <hash>: <error>` |
| L2 | DEBUG | 读存储的一项：文件大于 32 MiB | `cannot read the persistent store item <hash>: it is larger than 32 MiB` |
| L3 | DEBUG | 读存储的一项：不是 UTF-8 | `cannot read the persistent store item <hash>: it is not UTF-8` |
| L4 | DEBUG | 读存储的一项：读错 | `cannot read the persistent store item <hash>: <error>` |
| L5 | 一个脚本名第一次 WARN，之后 DEBUG | 写脚本的日志文件失败 | ``cannot write the log of script `<name>`: <error>`` |
| L6 | DEBUG | 一次运行结束 | ``script `<name>` (<kind>) ended: <outcome>, queued <q> ms, ran <r> ms`` |
| L7 | WARN | 一次运行没有效果地结束（`timeout`、`exception`、`out-of-memory`、`no-done`） | ``script `<name>` (<kind>) ended without effect: <outcome>`` |
| L8 | WARN | 执行者在 rurge 里 panic（`failed`） | ``script `<name>` failed inside rurge`` |
| L9 | INFO | `POST /v1/features/scripting`（带字段 `enabled`） | `scripting switched via http-api` |

`<error>` 是系统的说明（`std::io::Error` 的文字），`<kind>` 是脚本的类型（`http-request` 等），`<outcome>` 是结局的英文名：`done`、`timeout`、`exception`、`out-of-memory`、`no-done`、`missing`、`disabled`、`skipped`、`cancelled`、`failed`。

### 没有覆盖的

- **没有任何脚本会运行**：`[Script]` 的行读进类型、本机的脚本读进内存、URL 的脚本下载进缓存，没有一行 JavaScript 被执行（M2b 等项目所有者回答总设计 Q1）；`SCRIPT` 规则与 `[Host]` 的 `script:` 照旧（M3）；上面「`rurge-script`」一节的四样只在各自的用例里跑过，守护进程不建它们，数据目录里不会出现 `scripts/`。
- 上面 M1 一节「没有覆盖的」第四条说模块的 `[Script]` 行"照样是 `W0016`"：M2a 起不是了，`[Script]` 从 `W0016` 的名单拿掉，模块的 `[Script]` 行与 Profile 的一样读进类型、照样不运行。
- 没有手工验收（M2a 没有看得见的运行行为，三个平台上跑脚本的条目在 M2b 收尾时加）；**M2a 的提交都在本地，CI 没有见过**，上面每一条只在一台 Windows 11 x86-64 开发机上的一次运行里由用例断言过。
- Unix 上的权限（`scripts/store/`、`scripts/logs/` 的 `0o700` 与其中文件的 `0o600`）与两条只在 Unix 上编译的用例本机编译不到，CI 也还没有编译过。
- 设计第 17 节归项目所有者的几条里，落在 M2a 的代码上的是三条：夏令时结束时重复的那一小时里比一小时更密的 cron 停一小时；机器睡过、时钟往前跳，迟于 60 秒才发现到点的 cron 不跑；`$persistentStore` 的键不分脚本，任何脚本（包括装上的模块里的）给出同一个键就读写同一项。其余两条（`surge-build` 的取法、`console` 上只有 `log`）在 M2b。

## M3a 不要引擎的挂接

设计是 `docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md`，计划是 `docs/superpowers/plans/2026-11-16-phase5-m3a-script-hooks-plan.md`。M3a 做的是 `http-request`、`http-response`、`rule`、`dns` 四种脚本的挂接里用不到 JavaScript 引擎的那一半：载入时检查 `SCRIPT` 规则与 `[Host]` 的 `script:` 引用的脚本名；规则求值、DNS 查找与 HTTP 引擎里各留一个挂点，挂点经一个注入的宿主去跑脚本、照它的答复往下走。宿主是三个 trait：`rurge_rules::RuleScripts`、`rurge_dns::DnsScripts` 与 `rurge_http::scripts::HttpScripts`。

**M3a 做完时还没有任何脚本会运行**：三个 trait 在生产里都没有实现，守护进程与离线的命令都不注入宿主（M3b，在 M2b 之后；M2b 等项目所有者回答总设计 Q1）。挂点的行为只由用例里的替身走到，没有经过真的脚本，也没有经过真的浏览器。所以这一节里看得见的变化只有两处：两个新的错误 `E0025`、`E0026`，与 `W0027` 的消息少写了一种名字。

### `E0025` 与 `E0026`：引用的脚本名

载入时检查（`crates/rurge-config/src/config.rs` 的 `script_references`），两个都是错误：Profile 自己有这样一条时载不进来，`rurge check` 以失败退出。

| 码 | 何时 | 消息的样子 |
| -- | ---- | ---------- |
| `E0025` | `SCRIPT` 规则引用的名字没有脚本定义 | ``rule references unknown script `<名字>` `` |
| `E0025` | `[Host]` 的 `script:` 引用的名字没有脚本定义 | ``[Host] `<键>` references unknown script `<名字>` `` |
| `E0026` | `SCRIPT` 规则引用的脚本不是 `rule` 类型 | ``rule references script `<名字>` of type `<类型>`, not `rule` `` |
| `E0026` | `[Host]` 的 `script:` 引用的脚本不是 `dns` 类型 | ``[Host] `<键>` references script `<名字>` of type `<类型>`, not `dns` `` |

- 提示：`E0025` 是 ``define the script in `[Script]`, or correct the name``，`E0026` 是 ``a SCRIPT rule uses a script of type `rule`, and `script:` in `[Host]` one of type `dns` ``。
- 名字照写的样子比，区分大小写。写在名字位置上的文字不是一个名字（空的，或带着不该出现在名字里的字符——例如一段带口令的链接）时，消息不复述它：`unknown script` 一句写成 `an unknown script`，类型不对的一句写成 ``a script of type `<类型>`, not `rule` ``。
- 查哪里：`[Rule]` 的每一行，`AND` / `OR` / `NOT` 的每一层，内联规则集（`[Ruleset 名字]`）的每一行（诊断指那个规则集），`[Host]` 的每一行。**规则集文件（`RULE-SET` 指的文件与 URL）不查**：那里引用不存在或类型不对的名字不报错，运行时不匹配（设计第 5.7 节，归项目所有者的一条）。
- 什么算定义了：这一次载入认下来的 `[Script]` 行；另外，只因为本机路径被 `Reach` 拒绝（`W0033`）的 `[Script]` 行也算定义了它的名字与类型——拒绝本机路径是 rurge 自己的规矩，写了它的 Profile 在 Surge 里是好的，所以托管配置的副本照样载得进来（设计第 3.3 节）。因为别的原因没有认下来的行（`W0050`、`W0012`、`W0051`）不算。
- 带 `pre-matching` 的 `SCRIPT` 规则照旧是 `E0014`。
- 模块：模块里的规则或 `[Host]` 引用了不存在或类型不对的脚本，同模块里别的错误一样——这个模块不叠（`W0043`，原因里带 `(E0025)` 或 `(E0026)`），Profile 照原样。模块定义了与 Profile 同名的脚本、类型却让 Profile 里的引用对不上时，错在模块，模块不叠。Profile 自己引用的脚本只有模块才定义时，是 Profile 自己的 `E0025`：先类型化的是 Profile 自己，那时模块还没有叠上（同 `E0007` 的读法）。

### `W0027` 的名字

没有宿主时 `[Host]` 的 `script:` 条目照旧跳过并给 `W0027`，这一行之后的条目照旧能匹配同一个名字。消息照旧是 ``[Host] `<键>`: script `<名字>` is not supported in this version; entry skipped``；写在名字位置上的文字不是一个名字时不复述它，消息是 ``[Host] `<键>`: a script is not supported in this version; entry skipped``（计划 P4 ⑨）。

### M3a 做完时四处各是什么样

- **`SCRIPT` 规则**：过了载入检查的规则照旧不匹配，求值的备注照旧是 `SCRIPT rules are not supported in this version; treated as no match`；`rurge check` 照旧为它给 `W0013`（`SCRIPT` 还在"不生效的规则类型"的名单里）。`rurge rule match` 的输出没有变。
- **`[Host]` 的 `script:`**：照旧 `W0027`、跳过这一条（见上）。`rurge dns lookup` 的输出没有变。
- **`http-request` 与 `http-response` 脚本**：HTTP 引擎不为它们停下，请求与应答同 M2a 时一样地走；`[Script]` 里的这两种行只是被读进类型、列在 `GET /v1/scripting` 里。

### 注入宿主之后（M3b 起）各处会怎样

下面是挂点已经写好、由替身测过的行为，**M3b 注入宿主之后才看得见**；细节在设计的各节，固定的备注与日志的原文在计划「表后的原文」里（`SCRIPT` 规则的在 P3，`[Host]` 的在 P4，请求脚本的在 P5，应答脚本的在 P6），M3b 收尾时写进这一份。

- **`SCRIPT` 规则**（设计第 5 节）：求值到这条规则时问宿主，答复说匹配就匹配。一次求值里同一个名字的脚本只跑一次；要进程的先问进程；带 `requires-resolve` 的顶层规则先解析目标，把地址交给脚本，不带的不给；规则集里的 `SCRIPT` 也跑；预匹配的那一遍不跑脚本。
- **`[Host]` 的 `script:`**（设计第 6 节）：成为 DNS 查找的一支。脚本交回地址就用它；带非零 `ttl` 的答案进一份单独的缓存，不带的不进、下一次查找再跑；交回 DNS 服务器的就去问那些服务器，结果不进缓存；交回空的回到标准的解析。同一个名字同时在途的查找合并成一次运行；日志只在 DEBUG。增强模式的应答器不跑脚本。
- **`http-request` 脚本**（设计第 7、9 节）：在请求一侧的 URL Rewrite、Header Rewrite 与 Body Rewrite 之后、拨号之前，按 `[Script]` 的次序取第一个 `pattern` 匹配的；被重写换过目标的请求只比新的 URL。带 `requires-body` 才缓冲正文（上限是 `max-size`），超限的请求在拨号之前结束。脚本可以原样放行、中止、直接答复，或改 `url`、`headers`、`body`；交回的东西 rurge 发不出去时不拨号、答 502。嗅探的连接上的隧道与绝对形式的请求行、要升级协议的请求、`[Map Local]` 答复的与 URL Rewrite 当场答复的（例如 `302`）请求不跑脚本。
- **`http-response` 脚本**（设计第 8、9 节）：在应答一侧的 Header Rewrite 与 Body Rewrite 之后、交给客户端之前，比的是请求实际去的那个 URL。带 `requires-body` 才缓冲正文、必要时先解开 `Content-Encoding`；超过 `max-size` 或解不开的，跳过脚本、应答照原样流过去。脚本可以原样放行、中止，或改 `status`（200 到 599）、`headers`、`body`；正文的帧（`Content-Length`、`Transfer-Encoding`）由 rurge 照它手里的正文重写；不带 `requires-body` 却交回正文的按中止处理。`[Map Local]` 的答复、请求脚本直接给的答复、rurge 自己的错误页与协议升级的应答不跑脚本。
- 文本模式（不带 `binary-body-mode`）下正文不是 UTF-8 时，两侧都不把正文交给脚本，脚本照跑，它交回的正文不套用。

### 与手册不同、由设计定的

登记在兼容性清单第 3、6、8 节对应的行里，这里列出来：

- 手册说 `http-request` 脚本在规则匹配之前运行；rurge 在求规则之后、拨号之前跑它（总设计已登记）。脚本改了 `url` 的请求不重新求规则、不换策略，只换拨号的目标。
- 被 URL Rewrite 或请求脚本换过目标的请求，后面的脚本只比新的 URL，不再比原来的。
- 应答脚本交回的帧与正文不合时，rurge 换掉帧、备注一条，不给 502；请求一侧照手册给 502。
- 请求脚本交回的头里有 `Transfer-Encoding` 一律当作发不出去（502）；交回的正文长于 32 MiB 也是，两侧一样。
- 规则集文件里的 `SCRIPT` 不做名字检查（见上）。

### 没有覆盖的

- **还没有任何脚本会运行**；上面「注入宿主之后」一小节的每一条都只由替身走到。
- 这一代配置里没有任何重写的节（Profile 里只有脚本）时，`http-request` 脚本把 `url` 改成 `https` 的请求在 M3a 的挂点里没有对上游的 TLS 配置可用，会按"发不出去"答 502；M3b 注入宿主时去掉这个限制（计划延后第 1 行）。
- HTTP/2 的客户端自己带 `host` 头时，套用请求脚本的头只拿掉 rurge 为脚本加的那一行——这一处只改了代码，测试里造不出这样的请求，没有用例守着（计划记录第 27、28 行）。
- 解析器的两处在途合并在两个查找恰好同时到达时可能各跑一次（计划延后第 3 行，M3b）。
- 没有手工验收（M3a 没有看得见的运行行为）；**M3a 的提交都在本地，CI 没有见过**，上面每一条只在一台 Windows 11 x86-64 开发机上的一次运行里由用例断言过（一台机器上的一次运行，不是 CI）。

## M4a 其余的全局 API（不要引擎的部分）

设计是 `docs/superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md`，计划是 `docs/superpowers/plans/2026-12-15-phase5-m4a-global-apis-no-engine-plan.md`。M4a 做的是 `$network`、`$utils`、`$surge`、`$notification`、`$httpClient` 与 WebAPI 子集里用不到 JavaScript 引擎的那一半：平台层补全 IPv6 与 DNS 快照并支持隐私地址静默刷新；`rurge-script` 新增 `ScriptHost` trait、流式 `ungzip`、内存 Cookie 罐与 WebAPI 纯 Rust 核心；`rurge-engine` 实现 `Engine::attach_control` 与 `EngineScriptHost`。依赖只从锁文件已有包接线（`rurge-script` 加 `flate2`、`base64`、`url`、`ring`、`serde_json`，`rurge-engine` 加 `rurge-script`、`hyper`、`hyper-util`、`http-body-util`、`http`、`bytes`、`tokio-rustls`），`Cargo.lock` 仍是 521 个包，零新增 `unsafe`（23 项）与零新增直接建套接字（26 项）。

**M4a 做完时还没有任何脚本会运行**：没有 JavaScript 引擎（M2b 等项目所有者回答总设计 Q1），也没有 JS 全局绑定（M4b 在 M2b 之后）。下面写的是纯 Rust 宿主与引擎里已经落地、由 Rust 单元与端到端用例测过的行为；在生产运行里真正看得见的变化只有两处：网络快照开始携带 `v4`、`v6` 与 `dns`（含 IPv6 隐私地址低 64 位轮换时的静默刷新），以及 `rurge run` 在启动建好 `Control` 后立刻向引擎挂入弱引用并在退出主循环时立即关闭命令接收端。

### `$network`、三平台 IPv6 与文件后端

- **快照与事实**：`rurge_platform::netenv::Snapshot` 新增 `v4: Option<V4>`、`v6: Option<V6>`（`#[serde(default)]`）；`rurge_config::NetworkFacts` 新增 `v4: Option<Ipv4Facts>`、`v6: Option<Ipv6Facts>`、`dns: Vec<String>`。`EngineScriptHost::network()` 把它们映射到 `NetworkView`（`wifi`、`v4`、`v6`、`dns`；无 `cellular-data`），缺失字段为空对象或空数组。
- **主地址选择**：`pick_primary_v4_addr` 跳过回环、未指定与 APIPA `169.254.0.0/16`；`pick_primary_v6_addr` 严格优先 `2000::/3` 全局单播，其次 ULA（`fc00::/7`），跳过 `64:ff9b::/96`（NAT64）且绝不返回链路本地地址（`fe80::/10`）。
- **隐私地址防误触发**：`Quick` 保留完整 128 位 IPv6 地址，使有线与 Wi-Fi 上隐私地址轮换都能唤醒 `follow`；`Snapshot::same_network` 对 IPv6 地址掩码比 `/64`。仅低 64 位变化时 `follow` 经同一通道发 `NetworkChange { silent: true }`（不打 INFO，仅记 DEBUG `ipv6_privacy_refresh = true`），主循环只调 `Engine::refresh_network_facts` 更新 `NetworkCell`，不清空 DNS 缓存、不触发策略组重测与 WireGuard 重建；`/64` 前缀、网卡或 IPv4 变化时照旧走 `Engine::network_changed`。
- **文件后端（`RURGE_NETWORK_BACKEND=file:<路径>`）**：JSON 可显式写 `v4`、`v6`、`dns`；旧格式 JSON 省略 `"v4"` 键且 `primary` 含 IPv4 网关时，由 `file_snapshot` 自动派生 `v4`（排除 APIPA）；`cli::network::facts_of` 做纯字段映射，真实纯 IPv6 网络（`v4: None`）绝不伪造 `v4`。
- **未在真机验证**：Windows、Linux、macOS 三个平台的 IPv6 读取器只对着 `FakeHost` 测过；`ipconfig` / `if-addrs` 不区分临时隐私地址与弃用地址，点对点无数值网关的 IPv6 默认路由得 `None`。

### `$utils`

- `geoip(ip)` / `ipasn(ip)` / `ipaso(ip)`：仅在输入可解析为 `IpAddr` 时查询内存中的 `GeoDb`（不查 DNS，先 `to_canonical()` 再调 `GeoDb::describe`），非法字符串、域名或未载库时静默返回 `None`，不写告警日志。
- `ungzip(bytes)`：`rurge_script::utils::ungzip` 使用流式 `flate2::read::MultiGzDecoder` 配合 `take(limit + 1)`，支持多成员 gzip，解压上限 **128 MiB**（`UNGZIP_MAX`），超限或坏数据返回 `None`。

### `$surge` 与 `Engine::attach_control`

九个方法全部落在 `EngineScriptHost`：

- `selectGroupDetails()` / `setSelectGroupPolicy(group, policy)`：严格只看 `GroupKind::Select` 组（不覆盖自动测试组、不认空串）；空 `select` 组在 `decisions` 中省略该键；切换后持久化到 `state.json`。
- `retestGroup(group)`：严格只对自动测试组（`UrlTest` / `Fallback` / `LoadBalance` / `Smart`）触发一轮测试，返回 `availablePolicyNames`；未知组或非自动组返回错误。
- `setOutboundMode(mode)`：只认精确小写 `"direct"`、`"global-proxy"`、`"rule"`（HTTP API 的 `POST /v1/outbound` 用 `"proxy"`，两处不同名）；未配置全局策略时 `"global-proxy"` 返回 `false`。
- `setHTTPCaptureEnabled(bool)` / `setRewriteEnabled(bool)`：切换对应开关并持久化。
- `setEnhancedModeEnabled(bool)`：先检查脚本的 `Script.reach`（载入时由 `entry.origin.reach()` 记入 `rurge_config::Script`）——只有用户本机来源（`Reach::Anywhere`）允许调用，经 `Engine::attach_control(Weak<dyn Control>)` 升级弱引用后发给主循环切换增强模式；托管配置副本与下载文本（`Reach::ManagedCopy` / `Reach::Nowhere`）记 WARN L1 并返回 `false`，不触达 `Control`。`rurge run` 退出主循环时立即 `drop(cmd_rx)`，处理 `Command::EnhancedMode` 前先检 `reply.is_closed()`，避免停机死锁或取消后误切。
- `setCellularModeEnabled(bool)`：恒返回 `false`。
- `logbook(text)`：按 UTF-8 字符边界截断至 **512 KiB**（`RECORD_MAX`，超出接 ` [truncated]`），以 INFO 写 L2（在阶段 6 接上持久化 Logbook 前走日志输出）。

### `$notification` 与 FR-SCR-10 防环

- `caller.is_notification_event` 为真时立刻返回 `NotifyError::ForbiddenInNotificationEvent`（原文 M6，M4b 转为 JS 异常），不写日志、不递增 ID、不触发 `NotificationSink`（FR-SCR-10）。
- 载荷总大小上限 **4 MiB**（`NOTIFY_MAX_BYTES`，含 `title` / `subtitle` / `body` 与序列化后的 `script_options`），超出返回 `NotifyError::TooLarge`。
- 成功时分配进程内单调递增的 `identifier`（`rurge-script-1`、`rurge-script-2`……），写入脚本日志文件，记 rurge INFO L3（只带脱敏脚本名与 `identifier`，绝不含正文与选项）与 DEBUG（只带 `title` / `subtitle` / `body`，不含 `script_options`），并同步派发给 `EngineShared.notifications` 上注册的 `NotificationSink`（供 M4b 触发 `notification` 事件脚本与阶段 6 桌面原生通知）。`Notification` 与 `NotificationEvent` 均手写 `Debug` 藏起内容与选项，且 `NotificationEvent::Debug` 对非合法名字的 `source_script` 经 `safe_name` 脱敏。

### `$httpClient`、安全门、Cookie 罐与请求记录

- **方法与限制**：支持 `GET` / `POST` / `PUT` / `DELETE` / `HEAD` / `OPTIONS` / `PATCH` 七种方法；每次脚本运行最多 **64** 个并发请求（`HTTP_MAX_CONCURRENT`，照 2026-12-15 手册 Mac 6.12.0+ 从 20 更新为 64；预算 `HttpRunBudget` 的许可活在 future 栈帧上，完成或被 drop 即释放）；请求与应答正文各上限 **256 MiB**（`HTTP_BODY_MAX`，按帧流式截停）；超时缺省 **5 秒**（`HTTP_DEFAULT_TIMEOUT`）、上限 **300 秒**（`HTTP_MAX_TIMEOUT`）；重定向最多 **10 跳**（`HTTP_MAX_REDIRECTS`）。
- **协议与头**：经 `origin_client_config` 与缓存的 `union_root_store()`（优先 `shared.roots`）建立 HTTPS，`insecure = true` 跳过证书校验；ALPN 同时宣告 `h2` 与 `http/1.1`；支持 chunked HTTP/1.1 与 HTTP/2 应答 `trailers`（无 trailer 时为 `None`）；显式 `headers` 覆盖默认头，`HttpBody::Json` 自动补 `Content-Type: application/json`，非法头名/值立刻报 `InvalidHeader`；剥逐跳与帧头由 `hyper` 定帧，同时保留 `TE: trailers`（HTTP/2 规范化为精确 `"trailers"`）；显式 `Host` 在 HTTP/2 映射到 `:authority`，跨源重定向时连同 `Authorization`、`Proxy-Authorization`、`Cookie` 一并剥离；URL 里的 `user:pass@` 经 `take_basic_authorization` 转为 Basic 认证且跨源不带出。
- **三种路由与安全门**：优先级为 `policy-descriptor` > `policy` > 规则匹配，三条共享 `is_suspended()`（`strict` 托管配置到期暂停时返 `HttpError::Suspended`）与 `use-local-host-item-for-proxy`；整次执行包在 `IN_SCRIPT_HTTP` task-local 作用域内（`in_script_http()` 供 M3b 防止脚本内 HTTP 递归触发 `SCRIPT` / `script:`）；全路径走 `Engine` 既有拨号（`dial_route_with_timeout` 受全阶段 deadline 与取消令牌约束），不经 `rurge-http` 代理流水线。`policy-descriptor` 设三道门：
  1. 禁止 `external`（M1）；
  2. 禁止 `wireguard`（M2）；
  3. 非 `Reach::Anywhere`（下载文本脚本）禁止参数含 `client-cert`、`private-key`、`section-name`、`underlying-proxy`（M3）；本地脚本经 `PolicyRegistry` 解析 `underlying-proxy`（含订阅导入策略）；
  4. 其余解析与构建失败一律归入固定消息 M4，绝不复述描述符原文；一次性出站的 `spec.name` 恒为 `"policy-descriptor"`。
- **内存 Cookie 罐**（`rurge_script::cookies::CookieJar`）：按脚本名分桶的 RFC 6265 子集，随 `EngineShared.script_cookies` 跨重载保留、重启清空、不落盘不进日志。限单条 `name + value` 4096 字节、单域 50 条、单脚本 1000 条、全进程 256 桶；拒绝单标签域、跨站域、IP 主机不等域与空 `Domain=` 属性；`Max-Age` 优先于 `Expires` 且超大值饱和不溢出；`auto_cookie = true` 时每跳发送前合并罐内与手动 `Cookie` 头并去重（不发重复 `Cookie` 头），收到应答先存 `Set-Cookie` 再跟随重定向。
- **请求记录**：每一跳在 `Engine` 里建独立 `SessionHandle`（`ListenerKind::Internal`，因此出现在 `GET /v1/requests/recent` 与 `/active`，不进内存抓包 `CaptureStore`）：`method`、`url`（已剥 `user:pass@`，保留路径与查询，同代理记录）、`statusCode`（读体前写入）、`requestBodyBytes`、`responseBodyBytes`、`remoteAddr`（经 `handle.trail().follow`）均填写；`rule` 在显式 `policy` 时为 `"script policy"`，在 `policy-descriptor` 时为 `"script policy-descriptor"`（`policy` 列只写 `["policy-descriptor"]`）；`notes` 写 N1，重定向第 2 跳起加 N2；超时、无效重定向与 drop 取消分别把记录结为 `"the request timed out"`、`"invalid redirect URL"` 与 `"cancelled"`，drop 取消同时中止连接驱动任务。

### WebAPI 纯 Rust 核心

位于 `crates/rurge-script/src/webapi/`（P1），M4b 将它们绑进 JS 全局：

- `atob` / `btoa`（`base64.rs`）：`atob` 照 WHATWG forgiving-base64 剥 ASCII 空白并处理缺省填充；`btoa_str` 逐字符检查 `<= U+00FF`。
- `TextEncoder` / `TextDecoder`（`encoding.rs`）：只认 6 个 UTF-8 标签别名（不区分大小写、去首尾空白），支持 `fatal` 与 `ignore_bom`（缺省剥 UTF-8 BOM）。
- `ParsedUrl` / `UrlSearchParams`（`url.rs`）：包装 `url::Url`，`ParsedUrl` 手写 `Debug` 仅显 `origin`；`UrlSearchParams::sort` 按 UTF-16 码元序稳定排序。
- `crypto`（`crypto.rs`）：基于 `ring`——`get_random_values`（上限 **65536** 字节，`RANDOM_MAX_BYTES`）、SHA-1 / SHA-256 / SHA-384 / SHA-512 摘要、HMAC 签验、AES-128 / AES-256-GCM 加解密；192 位密钥、非 12 字节 IV、非 128 位认证标签返回 `WebApiError::NotSupported`（已登记）。
- `fetch`（`fetch.rs`）：复用 `ScriptHost::http_request`，默认 `auto_cookie = false`、`redirect = Follow`（支持 `Follow` / `Manual` / `Error`）；`FetchResponse` 提供 `status`、`ok`、大小写无关 `headers`、`bytes()`、`text()`、`json()`（非 JSON 正文返 `WebApiError::Type("invalid JSON body")`）。

### 原文（错误、日志与请求备注）

脚本名写入日志与备注前一律经 `safe_name` 过滤：非空且满足 `rurge_config::policy::is_name` 才写原名，否则写成 `<script>`（日志）或 `script`（备注）。

| 号 | 位置 | 文字 |
| -- | ---- | ---- |
| M1 | `policy-descriptor` 含 `external` | `external policies are not allowed in policy-descriptor` |
| M2 | `policy-descriptor` 含 `wireguard` | `wireguard policies are not allowed in policy-descriptor` |
| M3 | 下载脚本的 `policy-descriptor` 引用 Profile | `downloaded scripts may not reference profile policies or keystore items in policy-descriptor` |
| M4 | `policy-descriptor` 其余解析 / 构建失败 | `invalid policy-descriptor` |
| M5 | `policy` 不存在 | `unknown policy` |
| M6 | FR-SCR-10 禁止在通知事件里发通知 | `calling $notification.post inside a notification event script is not allowed` |
| L1 | 下载脚本调 `setEnhancedModeEnabled`（WARN） | `script is not allowed to toggle enhanced mode`（字段 `script = <safe_name>`） |
| L2 | `$surge.logbook`（INFO） | `script logbook`（字段 `script = <safe_name>` 与截断后的 `message`） |
| L3 | `$notification.post`（INFO） | `script posted a notification`（字段 `script = <safe_name>`、`identifier = rurge-script-<n>`） |
| N1 | 请求记录备注（合法脚本名） | `script: <name>`（非合法名字写 `script`） |
| N2 | 重定向第 2 跳起备注 | `redirect` |

### 没有覆盖的

- **还没有任何脚本会运行**：M4a 只有纯 Rust 宿主、引擎后端与 WebAPI 核心，没有 JS 全局绑定（M4b，在 M2b 之后；M2b 等项目所有者回答总设计 Q1）。
- **三平台 IPv6 读取没有在真机上跑过**：只对着 `FakeHost` 测过；`ipconfig` / `if-addrs` 无法区分临时隐私地址与弃用地址，点对点无数值网关的 IPv6 默认路由得 `None`。
- **`$notification.post` 的桌面弹窗与 `$surge.logbook` 的持久化**：均在阶段 6；M4a 里 `$notification.post` 写脚本日志、分级引擎日志并交 `NotificationSink`，`$surge.logbook` 写 INFO 日志。
- **`$httpClient` 请求不进 `CaptureStore`**：进 `GET /v1/requests/recent` 与 `/active`，是否另存进内存抓包留给项目所有者。
- **没有手工验收**（真机网络与真实脚本的条目在 M4b 收尾时加进 `docs/acceptance/phase5-manual.md`）；**M4a 的提交都在本地，CI 没有见过**，上面每一条只在一台 Windows 11 x86-64 开发机上的一次运行里由用例断言过（一台机器上的一次运行，不是 CI）。

## 第 20 ～ 22 次 CI 运行（2026-12-16）

**本节订正上面各节里"M1、M2a、M3a、M4a 的提交 CI 没有见过""Unix 权限从未编译过"的说法**（历史段落不逐处改，由后写段落订正）。`ea45139` 推送后的第 20 次 CI 运行（49690864370）与 `854dc86` 推送后的第 21 次 CI 运行（49706728575）均已验证阶段 5 / M1 ～ M4a 全部代码与 `#[cfg(unix)]` 文件权限（两次未全绿分别因外部互操作环境问题与阶段 2 `sing-box` 互操作竞态，修在 `5762b79` 与 `9cdfad5`）。随后 `6e08aad` 推送后的**第 22 次 CI 运行（49743528573，总耗时 16 分 12 秒）在 Linux、macOS、Windows 三个平台上一次性全绿（`bench` 与三平台 `check` 均 0 错误）**，阶段 5 / M1、M2a、M3a、M4a 全部代码、用例及 `#[cfg(unix)]` 文件权限（M1 的 `modules/` 与 `modules.json`、M2a 的 `scripts/store/` 与 `scripts/logs/` 及其两条 Unix 专有用例）由此均获单次三平台全绿证据（细节见 `docs/status.md`「第 20 次 CI 运行」「第 21 次 CI 运行」「第 22 次 CI 运行」）。照旧成立的：还没有任何脚本会运行，手工验收一项也没有做，三平台 IPv6 读取未在真机验证。

## M2b 引擎与运行（2026-12-17）

**本节订正上面 M2a、M3a、M4a 与「第 20 ～ 22 次 CI 运行」里"还没有任何脚本会运行"的说法**：项目所有者批准阶段 5 总设计 Q1 后，M2b（计划 `docs/superpowers/plans/2026-12-16-phase5-m2b-script-engine-plan.md`，设计 `docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`）接入内嵌 `QuickJS-NG` 引擎（`rquickjs 0.14.0`，MIT），**现在 `cron` 与三种 `event` 脚本（`engine-started`、`profile-reloaded`、`network-changed`）会在 `rurge run` 中真实运行**。`http-request`、`http-response`、`rule`、`dns` 的宿主注入（M3b）、M4b 的全局与 WebAPI JS 绑定及 `notification` 事件分派、`generic` 手动/面板运行（阶段 6）仍待做。**M2b 的提交都在本地分支 `phase5-m2b`，CI 尚未运行过 M2b**（Linux 与 macOS 上 QuickJS-NG C 编译尚未在 CI 验证）；本节每一处新行为仅在一台 Windows 11 x86-64 MSVC 开发机上跑过，手工验收一项也没有做。

### `GET /v1/scripting` 的 `"runs"`

每一项现新增 `"runs"` 对象（`crates/rurge-api/src/routes/misc.rs` 的 `script_json`）：

```json
{"done":1,"queuedMs":0,"ranMs":3}
```

- 包含 `status.runs.outcomes` 中所有计数大于 0 的结局键（`done`、`timeout`、`exception`、`out-of-memory`、`no-done`、`missing`、`disabled`、`skipped`、`cancelled`、`failed`），计数为 0 的结局键不列出；尚未运行过、或引擎未调 `start_scripts` 时仅含 `{"queuedMs":0,"ranMs":0}`。
- `queuedMs` 与 `ranMs` 为累计毫秒（`u64`）；队列阶段被拒绝的提交（关闭之后的 `cancelled`、开关关着的 `disabled`、`skipped`）与关闭时清空的排队项计 0 毫秒。
- 同名脚本的计数随进程级 `Runner` 跨配置重载保留。
- 延续 M2a 不泄漏原则：**从不输出 `argument`、脚本文本或 URL 令牌/口令**。

用例：`scripting_lists_the_scripts_in_order`、`scripting_reports_run_counts_without_leaking_secrets`（`crates/rurge-api/tests/api.rs`）与 `daemon_runs_started_reloaded_network_cron_and_debug_scripts`（`crates/rurge/tests/cli.rs`）。

### `rurge run` 的脚本参数与环境变量

`crates/rurge/src/cli/run.rs` 新增两个 rurge 专有运行时选项（只经命令行参数 / 环境变量提供，不写入 Surge `.conf`）：

- `--script-concurrency <N>`（环境变量 `RURGE_SCRIPT_CONCURRENCY`）：脚本运行器工作线程数，整数 `1..=64`，缺省 `3`（`DEFAULT_SCRIPT_CONCURRENCY`）。超出范围（`0`、`65`）或非整数时以退出码 `2` 拒绝。
- `--script-memory-limit <SIZE>`（环境变量 `RURGE_SCRIPT_MEMORY_LIMIT`）：单次脚本运行 JS 堆内存上限，bytes 或带 `k` / `m` / `g`（1024 进位，不分大小写），下限 `1 MiB`（`1048576` 字节），缺省 `256m`（`256 MiB`）。低于 `1 MiB`、格式非法或溢出地址空间时以退出码 `2` 拒绝。

用例：`script_concurrency_and_memory_limit_parsers`（`crates/rurge/src/cli/run.rs`）与 `script_cli_flags_reject_out_of_range_values`（`crates/rurge/tests/cli.rs`）。

### M2 JS 运行时与全局绑定

由 `rurge_script::engine::QuickJs`（实现 `Executor<ScriptJob>`）与 `rurge_script::globals::install` 提供（`crates/rurge-script/src/engine.rs`、`globals.rs`）：

- **引擎与隔离**：`QuickJS-NG`（`rquickjs 0.14.0` 缺省特性），工作线程栈 `8 MiB`，QuickJS JS 栈上限 `1 MiB`（`JS_STACK_LIMIT`；无穷递归抛出可被 JS `try/catch` 捕获的 `RangeError: Maximum call stack size exceeded`，未捕获时记入脚本日志并结为 `Outcome::Exception`）。每次运行新建独立 `Runtime` 与 `Context::full`，以经典脚本模式（`global = true`、`strict = false`、`promise = false`、`filename` 为脚本名剔除 `\0`）求值，结束即释放（不复用字节码）。`OOM`（`Error::Allocation` 或 `Exception.message == "out of memory"`）结为 `Outcome::OutOfMemory`（进程不崩溃）。中断处理器检查 `$done` / `closing` / `deadline`，打断后 `try/catch` 不可捕获（`InternalError: interrupted`），结局判定顺序固定为先 `$done` → `Outcome::Done`，再 `ctl.cancelled()` → `Outcome::Cancelled`，再 `Instant::now() >= ctl.deadline()` → `Outcome::Timeout`。
- **`$environment`**：`system`（`"Windows"` / `"Linux"` / `"macOS"`）、`surge-version`、`surge-build`（字符串，由 `crates/rurge/src/capabilities.rs::surge_version_for(CORE_VERSION)` 将 `CORE_VERSION = 22` 映为 `"5.7.0"` 与 `"5007000"`；`surge-build` 照 FR-CFG-08 编码算出而非 Surge 真实构建号，已登记）、`language`、`device-model`（与 `#!requirement` 同源）；不定义 `stash-version`。
- **`$script`**：`name`、`type`（`ScriptKind::name()`）、`startTime`（Unix 秒浮点）、`sessionID`（`ring::rand::SystemRandom` 取 4 字节 8 位小写十六进制）、`binaryBodyMode: false`。
- **`$argument`**：配置写了 `argument` 时设为精确字符串；未写时 `typeof $argument === "undefined"`。值绝不进 rurge 日志、`Debug` 或 `GET /v1/scripting`。
- **触发输入**：`Input::Cron` 设 `$cronexp` 字符串且删除 `$event`；`Input::Event` 设 `$event = { name, data: {} }` 且删除 `$cronexp`。
- **`$done(...args)`**：首次调用置 `done = true` 并停止事件循环（同步代码在 `$done()` 后紧跟 `while (true) {}` 或将其包在 `try/catch` 中也会立即被打断且结为 `Outcome::Done`）；重复调用为空操作；M2 忽略传入参数。若脚本同步部分结束且没有调用 `$done()`，也没有挂起 Promise 微任务或定时器，立即返回 `Outcome::NoDone`（不等 `timeout`）。
- **`console`**：仅暴露 `console.log(...args)`（`Object.keys(console)` 只有 `["log"]`，`console.error` 等为 `undefined`）。字符串参数原样输出，其余尝试 `JSON.stringify` 再回退 JS `String(val)`，均失败写 `"[unprintable]"`，参数以单个空格拼接并加 `[{sessionID}] ` 前缀写入 `scripts/logs/`（单条截断 `512 KiB`）；`propagate_if_fatal` 使用至多 16 层循环与环路检测，确保自定义 `message` getter 不吞掉 OOM 或中断异常。
- **`setTimeout(fn, delay, ...args)` / `clearTimeout(id)`**：非函数回调抛 `TypeError`；`delay` 经 `ToNumber` 转换后 `!is_finite() || <= 0` 按 `0 ms`、`> 86_400_000.0 ms`（24 小时）抛 `RangeError`；最多同时挂起 `64` 个定时器（`MAX_TIMERS`，第 65 个抛 `Error`）。同一 tick 到期按先建先跑逐个先移出再调用（槽位先释放、回调内可用 `clearTimeout` 取消同 tick 后续定时器）；每次定时器回调后在 `ctx.with` 之外排空全部 Promise 微任务。`clearTimeout` 对未知或非正整数参数静默忽略。
- **`$persistentStore.write(value, [key])` / `read([key])`**：`key` 省略、`undefined` 或 `null` 时按 `Identity::path`（本机为配置所写 `script-path`，远程为 URL）；非法键（`""`、`.`、`..`、含 `/` / `\` / `\0` 或非字符串）写返回 `false`、读返回 `null`。写仅收字符串或 `null`（删除），其余类型返回 `false` 不覆盖原值；未命中读返回 JS `null`。
- **禁用与未实现全局**：确保未定义（移除同名属性，`typeof ... === "undefined"`）——`$trigger`、`Egern`、`module`、`$task`、`$loon`、`$rocket`、`$httpClient`、`$network`、`$utils`、`$surge`、`$notification`。
- **未捕获 Promise 拒绝**：经 `Runtime::set_host_promise_rejection_tracker` 格式化原因与栈后写入脚本日志（`[{sessionID}] ` 前缀），不提前中止脚本运行。

### 事件触发、Cron 驱动、`debug=true` 与停机

- **三种事件时机**（`crates/rurge/src/cli/run.rs` 与 `crates/rurge-engine/src/engine.rs`）：
  1. `engine-started`：在 `rurge running` 日志行之后调用 `engine.fire_script_event(EventName::EngineStarted)`，按叠加后的 `Config::scripts` 顺序排队执行。
  2. `profile-reloaded`：在 `profile reloaded` 日志行之后调用 `engine.fire_script_event(EventName::ProfileReloaded)`；`Engine::swap_runtime` 推送新一代 cron 列表至 `CronDriver` 并保留已有脚本名的 `runs` 计数。
  3. `network-changed`：在 `Engine::network_changed` 末尾调用 `fire_script_event(EventName::NetworkChanged)`；IPv6 隐私地址低 64 位轮换走静默分支 `Engine::refresh_network_facts`，**绝不触发 `network-changed` 脚本**。
- **`debug=true` 与远程脚本正文**：`debug=true` 的本机脚本在每次 `QuickJs::run` 执行前现场调用 `rurge_config::script::read_local` 重读磁盘（16 MiB / BOM / 严格 UTF-8 / `NotAFile`），失败返回 `Outcome::Missing` 且不回退旧缓存。远程 URL 脚本在提交时从 `runtime.remote_scripts` 经 `rurge_config::script::script_text` 剥 BOM 并校验后交予运行器，未就绪时返回 `Outcome::Missing`。
- **Cron 驱动与新 DEBUG 日志**（`crates/rurge-script/src/schedule.rs::run_cron_driver`）：使用 `chrono::Local` 与 `Utc::now()`，每次最多睡 `min(next_wake - now, 60s)` 并监听 `watch` 换代与 `oneshot` 停止，同名以 `submit_exclusive` 防重入。新增两行 DEBUG 日志：
  - ``cron script `<name>` has no upcoming run within 9 years``（9 年内无下次运行）
  - ``cron script `<name>` skipped: overdue by more than 60 s``（醒来时已迟于 60 秒跳过不补跑）
  - （M2a「rurge 的日志行」表中的 L1 ～ L8 从 M2b 起随着运行器、存储与日志接通而在实际运行中输出。）
- **按需线程与优雅停机**：不调 `Engine::start_scripts` 的引擎（及不建脚本运行器的离线命令 / 单元测试）不启动任何脚本工作线程或 cron 任务。守护进程停机时在监听器与在途请求排空之后、`stop_external_programs().await` 之前调用 `engine.stop_scripts().await`：先经 `oneshot` 退出 `run_cron_driver`，再在 `tokio::task::spawn_blocking` 中调用 `runner.close(Duration::from_secs(2))`（不阻塞 tokio 线程），在途脚本在 2 秒内被打断结为 `Outcome::Cancelled`、队列中项结为 `Outcome::Cancelled`。

### 1 MiB 经典脚本编译耗时实测

在 Windows 11 x86-64 MSVC debug 未开优化构建下测量 `1,048,619` 字节经典脚本（重复函数体 + `$done()`，`engine::tests::script_job_debug_redacts_secrets_and_one_mib_compile_measurement`）：

- `Context::full` + `ctx.eval_with_options`：`192.20 ms`（前次未格式化基线：`207.07 ms`）。
- 完整 `QuickJs::run`（含运行器调度与运行时创建）：`222.03 ms`（前次：`217.44 ms`）。

### 没有覆盖的

- **M3b 挂接尚未注入宿主**：`http-request`、`http-response`、`rule`（`SCRIPT` 规则）与 `dns`（`[Host]` 的 `script:`）四种脚本在生产中仍不运行（`W0013` 与 `W0027` 照旧）。
- **M4b 全局与 WebAPI JS 绑定尚未接入**：`typeof $network`、`typeof $utils`、`typeof $surge`、`typeof $notification`、`typeof $httpClient` 及 WebAPI JS 全局仍为 `undefined`，`$notification.post` 尚未向 `notification` 事件脚本派发。
- **`generic` 脚本手动/面板运行**：`POST /v1/scripting/evaluate` 与 `POST /v1/scripting/cron/evaluate` 仍答 404（阶段 6，FR-SCR-08）。
- **CI 尚未运行过 M2b**：M2b 提交只在本地分支 `phase5-m2b`，Linux 与 macOS 上 QuickJS-NG C 源码的编译及全部 M2b 用例尚未在 CI 验证；所有 M2b 测试与读数来自一台 Windows 11 x86-64 开发机上的一次运行。
- **手工验收一项也没有做**：真机三平台测试（`docs/acceptance/phase5-manual.md` 新增 `M2/1` ～ `M2/6`，共 18 项）尚未执行。

## 第 23 次 CI 运行（2026-12-17）

**本节订正上面「M2b 引擎与运行（2026-12-17）」里"M2b 的提交都在本地分支 `phase5-m2b`，CI 尚未运行过 M2b""Linux 与 macOS 上 QuickJS-NG C 编译尚未在 CI 验证"的说法**（历史段落不逐处改，由后写段落订正）。`phase5-m2b` 快进合并回 `main` 并推送至 `cb34b01` 后，**第 23 次 CI 运行（50006142648，2026-12-17）在第 2 次重跑失败任务后三个平台全绿（Success，0 errors）**：第 1 次尝试（18 分 54 秒）中 `bench`（1 分 46 秒）、`check (ubuntu-latest)`（12 分 20 秒）与 `check (windows-latest)`（18 分 49 秒）均 0 错误通过，`check (macos-latest)` 因 GitHub 托管 runner 分配故障（`Internal server error`，非代码错误）被取消；第 2 次尝试（13 分 45 秒）中 `check (macos-latest)` 以 13 分 39 秒 0 错误通过。`rquickjs 0.14.0` / `rquickjs-sys 0.14.0`（QuickJS-NG C 源码经 `cc` 编译、零网络下载）在 MSRV Rust 1.89.0 下的三平台编译、五条硬要求冒烟、`QuickJs` 运行时与 M2 全局绑定、`CronDriver`、`GET /v1/scripting` `"runs"`、`--script-concurrency` / `--script-memory-limit` 与真实守护进程端到端用例由此全部取得 Linux、macOS、Windows 三平台全绿 CI 证据（细节见 `docs/status.md`「第 23 次 CI 运行」）。照旧未做的：M3b 宿主注入、M4b 全局与 WebAPI JS 绑定及 `notification` 事件分派、阶段 6 的 `generic` 手动/面板运行、以及 `docs/acceptance/phase5-manual.md` 全部 18 项真机手工验收。

## M3b 挂接上引擎（2026-12-18）

**本节订正上面 M3a、M2b 与「第 23 次 CI 运行」里"M3b 挂接尚未接入""`http-request`、`http-response`、`rule`、`dns` 在生产中仍不运行""`W0013` 与 `W0027` 照旧""无重写节时 `http-request` 改写至 `https://` 报 `X2`"的说法**（历史段落不逐处改，由后写段落订正）。M3b（计划 `docs/superpowers/plans/2026-12-17-phase5-m3b-script-hooks-engine-plan.md`，设计 `docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md` 第 10、12、13、14.2 节及 M4 设计第 7.4 节）已将四类挂接宿主 `ScriptHooks` 接入 `QuickJs` 与 `Runner` 并注入守护进程（首代与热重载运行时均生效）：**现在 `cron`、三种 `event`（`engine-started`、`profile-reloaded`、`network-changed`）、`http-request`、`http-response`、`SCRIPT` 规则与 `[Host] script:` 均会在 `rurge run` 中真实运行**。

### JS 互换、输入输出与宿主接线

- **互换值与私有辅助闭包**（`rurge_script::value`、`convert`、`globals`）：支持七种互换值（`Null`、`Bool`、`Number`、`String`、`Bytes`、`Array`、`Object`，深度上限 `MAX_VALUE_DEPTH = 32`，手写脱敏 `Debug`）；`Input` 扩至六种（新增 `Rule`、`Dns`、`HttpRequest`、`HttpResponse`），`$script.binaryBodyMode` 反映 HTTP 脚本参数；私有 IIFE 在运行初始化期单次捕获原版内建引用（绝不挂到 `globalThis`），负责 8192 字节分块 latin1 字节往返（无 `unsafe`，保留 `Uint8Array` / `subarray` / `ArrayBuffer` 全部 256 字节值）、对象形式头的大小写无关 `Proxy`（`get` / `set` / `has` / `deleteProperty` / `ownKeys` / `getOwnPropertyDescriptor` / `defineProperty`，`full-header-mode` 数组不套 `Proxy`）以及 `$done(val)` 首次调用当场转换（`done_entered` 守卫重入，转换期触及 OOM / 超时 / 取消透传致死错误不误结为 `Done`）。
- **每代宿主 `ScriptHooks` 与首代时序**（`crates/rurge-engine/src/script_hooks.rs`、`shared.rs`、`runtime.rs`、`http.rs`）：`scripting_on: Arc<AtomicBool>` 迁至 `EngineShared`，`Runtime::build` 在 `Engine::new` 与 `Engine::start_scripts` 之前构造一代 `ScriptHooks` 并共享 `EngineShared::{scripts, scripting_on}`，同时注入 `RuleEngine::with_scripts`、`build_stack_with_scripts`（`ResolverDeps::scripts`）与 `Runtime::http_scripts`；`Routed::Go::scripts` 仅在 `scripting_on` 为真、运行器已启动且命中策略不是 `REJECT` 一族时注入。`Engine::choose_policy_with` 将 `decision.notes` 转发至 `SessionHandle::add_note`，使 `SCRIPT` 规则运行备注落入 `RequestRecord.notes` 与 `GET /v1/requests/recent`。
- **移除 `X2`（无重写节 `https://` 目标）**：`rurge_http::scripts::HttpScripting::with_tls` 携带 `OriginTlsConfig`（`Runtime::build` 在 MITM、重写与 HTTP 脚本之间最多加载一次 `origin_roots`）；Profile 不含任何 `[URL Rewrite]` / `[Header Rewrite]` / `[Body Rewrite]` / `[Map Local]` 节时，`http-request` 脚本将明文 `http://` 改写至 `https://` 目标同样正常建立上游 TLS 并保留原 `Host`。
- **`debug = true` 备注日志受限采集**：`Report::log`（`Lines`，上限 `REPORT_LOG_LINES = 16` 行，每行在 UTF-8 字符边界截断至 `512 KiB` 并附 ` [truncated]`）以 O(1) 内存记录前 16 行及 `dropped` 计数，经 `Answered::dropped` 交给 `rurge-http` 的 `note_log` 合并输出 `… {n} more lines`，且 `cut()` 对已截断行不二次截断。

### `GET /v1/dns`、单锁在途合并与 `IN_SCRIPT_HTTP` 防递归

- **`GET /v1/dns` 的 `script:<name>` 缓存项**：`[Host] script:` 脚本返回有效地址且 `ttl > 0` 时（上限截顶至 RFC 2181 §8 的 `2_147_483_647` 秒），条目以来源 `script:<name>` 存入主 DNS 缓存；`GET /v1/dns` 的 `dnsCache` 数组中该项的 `server` 字段即为 `"script:<name>"`（可通过 `POST /v1/dns/flush` 清除）。脚本省略 `ttl` 或 `ttl == 0` 时不进缓存，每次查找都重新运行脚本；返回 `{}` 时回退标准解析，不再看后续 `[Host]` 条目。标准解析不认来源为 `script:` 的缓存项，反之亦然。
- **`Resolver` 单锁在途合并与 `bypass_cache` 隔离**（关闭 M3a 延后第 3 行）：`Resolver::query_coalesced` 与 `Resolver::run_script` 均改为单次持锁下的 `HashMap::entry` 原子检查与登记，并发查找同一 `(script, domain)` 严格合并为一次脚本运行；`opts.bypass_cache` 为真时跳过在途表（既不等待也不顶掉已有在途等待者）。
- **`IN_SCRIPT_HTTP` 防递归**（M4 设计第 7.4 节）：`$httpClient` 请求在 `IN_SCRIPT_HTTP` task-local 作用域内执行时，`ScriptHooks` 的 `RuleScripts::run` 与 `DnsScripts::run` 在接触运行器之前即检测到 `in_script_http() == true`，立即分别返回 `RuleAnswer::NoEffect("skipped inside script request")` 与 `DnsAnswer::Standard("skipped inside script request")`；即使 `--script-concurrency 1` 且唯一工作线程被占用，也不会发生重入死锁。

### 离线命令行为与两条旧告警清理

- **离线 `rurge rule match --explain`**：不注入脚本宿主；遇到 `SCRIPT` 规则当作不匹配，备注改为 `SCRIPT rules run only in the rurge daemon; treated as no match`。
- **离线 `rurge dns lookup --trace`**：不注入脚本宿主；`HostMap::build` 恒保留 `HostAction::Script` 而不跳过到后面的 `[Host]` 条目，查找时向 `stderr` 输出 DEBUG 提示 ``[Host] `{key}`: scripts run only in the rurge daemon; resolved without the script`` 后回退标准解析，且不再报 `W0027`。
- **`W0013` 与 `W0027`**：`crates/rurge/src/capabilities.rs` 的 `INACTIVE_RULE_TYPES` 移除 `"SCRIPT"`，`rurge check` 不再对 `SCRIPT` 规则报 `W0013`；`codes::W_HOST_SCRIPT_SKIPPED`（`W0027`）照 `E0009` 先例在 M3b 退役（常数留存并在 `codes::hint` 的 `WITHOUT` 列表与 `E0009` 同组，不再有代码发出 `W0027`）。

### 固定备注、错误原因与 DEBUG 日志原文

`SCRIPT` 规则备注（N1 ～ N7；`{name}` 仅在 `rurge_config::policy::is_name` 为真时写入，否则用 N5 ～ N7）：

| 号 | 文字 |
| -- | ---- |
| N1 | ``SCRIPT `{name}`: matched`` |
| N2 | ``SCRIPT `{name}`: not matched`` |
| N3 | ``SCRIPT `{name}`: ended without effect ({why}), treated as no match`` |
| N4 | `SCRIPT rules run only in the rurge daemon; treated as no match`（离线无宿主；M3a 历史版本为 `SCRIPT rules are not supported in this version; treated as no match`） |
| N5 | `SCRIPT: matched` |
| N6 | `SCRIPT: not matched` |
| N7 | `SCRIPT: ended without effect ({why}), treated as no match` |

`[Host] script:` DEBUG 日志（D1，target 为 `rurge_dns::resolver`）：

| 号 | 文字 |
| -- | ---- |
| D1 | DEBUG 事件消息 `[Host] script answered`，字段 `host`、`script`（`is_name` 为假时写 `-`）、`answer`（`addresses` / `servers` / `standard`）、`why`（仅 `standard` 时出现）；离线无宿主时另有一条 DEBUG 消息 ``[Host] `{key}`: scripts run only in the rurge daemon; resolved without the script`` |

`http-request`（及 `http-response` 共用）请求记录备注（Q1 ～ Q13；`{label}` 在 `is_name(&script.name)` 为真时为 ``http-request script `{name}` `` 或 ``http-response script `{name}` ``，否则为 `an http-request script` 或 `an http-response script`）：

| 号 | 文字 |
| -- | ---- |
| Q1 | `{label} changed the {parts}`（请求侧按 `url`、`headers`、`body` 次序；应答侧按 `status`、`headers`、`body` 次序，以 `, ` 连接） |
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

`Invalid` 原因（Q5 的 `{why}`，W1 ～ W10 与应答侧 Y1）：

| 号 | 文字 |
| -- | ---- |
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
| Y1 | `the status is not between 200 and 599` |

`http-response` 专有备注（A1 ～ A6）与 502 错误页正文（X1、X3；`X2` 已于 M3b 移除）：

| 号 | 文字 |
| -- | ---- |
| A1 | `{label} skipped: the body is over {limit} bytes` |
| A2 | `{label} skipped: the body cannot be decoded` |
| A3 | `{label}: the body it gave back was dropped, because this response cannot have a body` |
| A4 | `aborted: {label} gave back a body without requires-body` |
| A5 | `{label}: the body was dropped, because the status is now {status}` |
| A6 | `{label}: the framing headers it gave back were replaced` |
| X1 | `An http-request script gave back something that cannot be sent, so the request was not sent.` |
| X3 | `An http-response script gave back something that cannot be sent, so the response was not passed on.` |

注：M3a 遗留限制 `X2`（`the url needs TLS, which this version cannot set up for a script without a rewrite section`）已于 M3b 彻底移除，无重写节时 `http-request` 改写至 `https://` 直接使用 `HttpScripting` 携带的 `OriginTlsConfig`。

### 没有覆盖的

- **M4b 全局与 WebAPI JS 绑定及 `notification` 事件分派尚未接入**：`typeof $network`、`typeof $utils`、`typeof $surge`、`typeof $notification`、`typeof $httpClient` 及 WebAPI JS 全局仍为 `undefined`，`$notification.post` 尚未向 `notification` 事件脚本派发。
- **`generic` 脚本手动/面板运行**：`POST /v1/scripting/evaluate` 与 `POST /v1/scripting/cron/evaluate` 仍答 404（阶段 6，FR-SCR-08）。
- **`br` 与 `zstd` 解压**：`http-response` 仅自动解压 `gzip` / `x-gzip` / `deflate`，`br` 与 `zstd` 仍属阶段 4 / M3c（等阶段 4 总设计 Q4），遇到时跳过脚本并记 `A2`。
- **M3b 提交尚未经 CI 验证**：M3b 提交仅在本地分支 `phase5-m3b`，尚未推送至远端，CI 尚未运行过 M3b（全部测试数均来自一台 Windows 11 x86-64 开发机上的一次运行）。
- **手工验收一项也没有做**：`docs/acceptance/phase5-manual.md` 新增 `M3/1` ～ `M3/6` 后共 24 项（M1 12 + M2 6 + M3 6），尚未在任何真机平台执行。

## 第 24 次 CI 运行（2026-12-18）

本节订正上面「没有覆盖的」中关于「M3b 提交尚未经 CI 验证」的一条：`phase5-m3b` 已快进合并回 `main` 并推送至 `02e04e7`，第 24 次 CI 运行（50237187967，2026-12-18，总耗时 18 分 19 秒）中 `bench`（1 分 47 秒）、`check (macos-latest)`（14 分 51 秒）与 `check (windows-latest)`（18 分 15 秒）均 0 错误全绿，`check (ubuntu-latest)`（14 分 11 秒）通过了 M3b 全部代码与端到端用例，仅失败 1 条阶段 2 旧用例（`-p rurge-engine --test udp :: an_association_has_at_most_1024_flows`，Linux 回环 1,025 个 UDP 包突发冲溢默认 `SO_RCVBUF` 丢包，已修在本地 `f177ad5`）。M3b 单次三平台全绿 CI 证据及 `f177ad5` 在 Linux CI 上的确认需待下一次推送；全部 API 合同、错误码与备注文本无变更，细节见 `docs/status.md`「第 24 次 CI 运行」。

## 第 25 次 CI 运行（2026-12-21）

本节订正上面关于 `f177ad5` 待 Linux CI 确认的一句：`main` 推送至 `85c32f7` 后，第 25 次 CI 运行（50700520448，2026-12-21，总耗时 16 分 35 秒）中 `bench`（1 分 44 秒）、`check (ubuntu-latest)`（10 分 32 秒，0 错误——`f177ad5` 生效）与 `check (windows-latest)`（16 分 30 秒）均全绿；`check (macos-latest)`（15 分 4 秒）通过了 M3b 全部代码与端到端用例，仅失败 1 条阶段 3 / M2 旧用例（`-p rurge-engine --test process :: a_rule_waits_for_the_lookup`，macOS arm64 负载下 50 ms 假查找竞态 200 ms `PROCESS_WAIT` 墙钟上限且 `refused_by_http` 的 `read_to_end` 被 `echo_server` 挂死 5 秒，与 M3b 无关，已修在本地 `4c58d0c`）。第 24、25 次各取全绿平台拼起来，M3b 已在三个平台均全绿通过过；单次三平台全绿 CI 证据与 `4c58d0c` 在 macOS CI 上的确认需待下一次推送；全部 API 合同、错误码与备注文本无变更，细节见 `docs/status.md`「第 25 次 CI 运行」。

## 第 26 次 CI 运行（2026-12-21）

本节订正上面关于 `4c58d0c` 待 macOS CI 确认的一句：`main` 推送至 `99fc1a4` 后，第 26 次 CI 运行（50722821317，2026-12-21，总耗时 17 分 48 秒）中 `bench`（1 分 37 秒）、`check (ubuntu-latest)` 与 `check (macos-latest)`（0 错误——`4c58d0c` 生效）均全绿；`check (windows-latest)` 通过了 M3b 全部代码与端到端用例，仅失败 1 条阶段 1 / M5b 旧用例（`-p rurge-engine --test profile_sources :: a_move_is_not_lost_when_its_source_is_registered_again`，Windows NTFS 约 15.6 ms 粗时钟 `mtime` 滞后于高精度 `fetched_at` 致源被误注销，与 M3b 无关，已修在本地 `d727f3d`）。第 24 ～ 26 次连续三次运行中 M3b 在三平台均 0 失败；单次三平台全绿 CI 证据与 `d727f3d` 在 Windows CI 上的确认需待下一次推送；全部 API 合同、错误码与备注文本无变更，细节见 `docs/status.md`「第 26 次 CI 运行」。

## 第 27 次 CI 运行（2026-12-21）

本节订正上面关于 `d727f3d` 待 Windows CI 确认的一句：`main` 推送至 `d418bf4` 后，第 27 次 CI 运行（50761002236，2026-12-21，总耗时 20 分 11 秒）中 `bench`（1 分 44 秒）、`check (macos-latest)` 与 `check (windows-latest)`（0 错误——`d727f3d` 生效）均全绿；`check (ubuntu-latest)` 通过了 M3b 全部代码与端到端用例，仅失败 1 条阶段 2 互操作用例（`-p rurge-interop --test xray :: vmess_udp_with_either_cipher`，`Reference::wait_ready` 在 `xray` 启动完成前误判就绪，与 M3b 无关，已修在本地 `e89f985`）。第 24 ～ 27 次连续四次运行中 M3b 在三平台均 0 失败；单次三平台全绿 CI 证据与 `e89f985` 在三平台 CI 上的确认需待下一次推送；全部 API 合同、错误码与备注文本无变更，细节见 `docs/status.md`「第 27 次 CI 运行」。

## 第 28 次 CI 运行（2026-12-21，三平台全绿）

本节订正上面关于 M3b 尚缺单次三平台全绿 CI 证据与 `e89f985` 待确认的两句：`main` 推送至 `32f33c7` 后，第 28 次 CI 运行（50779843201，2026-12-21 运行、2026-12-22 读回，第 1 次尝试、零重跑，总耗时 16 分 59 秒）中 `bench`（2 分 6 秒）、`check (ubuntu-latest)`、`check (macos-latest)` 与 `check (windows-latest)` **一次性全部 0 错误通过（Success，0 errors）**，成为仓库历史上第六次三平台全绿，阶段 5 / M3b 全部代码与真实脚本端到端用例及 `f177ad5` / `4c58d0c` / `d727f3d` / `e89f985` 均已取得单次三平台全绿 CI 证据；全部 API 合同、错误码与备注文本无变更，细节见 `docs/status.md`「第 28 次 CI 运行」。

## M4b　QuickJS 全局 API 与通知脚本（2026-12-22）

本节更新 M4a、M2b 与 M3b 中尚未绑定的部分。守护进程启动脚本服务后，所有脚本类型共享下列接口。每次执行各自拥有上下文、请求额度和回调表。

| 接口 | 行为 |
| --- | --- |
| `$network` | 运行开始时的只读快照。提供 `wifi`、`v4`、`v6` 和 `dns`。缺失的字段为 `null`，无 DNS 时为 `[]`，不提供蜂窝信息。 |
| `$utils` | `geoip`、`ipasn`、`ipaso` 只接受 IP 字符串，其他类型或查不到时返回 `null`。`ungzip` 接受字节数组，成功返回 `Uint8Array`，格式不对或输出超过 128 MiB 时返回 `null`。 |
| `$surge` | 九个方法沿用 M4a 的控制规则。设置方法同步返回布尔值。`retestGroup(name, callback)` 异步回调，成功给出含 `availablePolicyNames` 的对象，失败给出空对象。每次运行最多有 64 个待交付的重测回调，单独计数。`setEnhancedModeEnabled` 仍检查来源权限。 |
| `$notification.post(title, subtitle, body, options)` | 写入脚本日志，并按当前配置顺序提交 `notification` 脚本。事件的 `data` 带 `identifier` 与调用时提供的文本，空串保留，缺失字段省略。选项对象经 JSON 传给 `data["script-options"]`。接收脚本再调用 `post` 会抛异常，改写 `$event.name` 无法解除限制。桌面显示留待阶段 6。 |
| `$httpClient` | 七个方法接受 URL 或 M4a 所列选项。成功回调为 `(null, response, data)`，失败为 `(error, null, null)`。响应含 `status`、`headers`，仅在存在尾部字段时含 `trailers`。头可按任意大小写读取，启用 `full-header-mode` 后返回保留重复项的数组。`binary-mode` 返回字节数组。 |
| `fetch` | 返回 Promise，与 `$httpClient` 共用每次运行 64 个请求名额。请求从提交到交付回调占一个名额。支持七种方法和三种重定向模式，不使用自动 Cookie。响应含 `status`、`ok`、`headers` 和一次性读取方法 `text()`、`json()`、`bytes()`、`arrayBuffer()`。 |
| WebAPI | 支持 Base64、UTF-8 编解码、`URL` 和双向同步的 `searchParams`。修改 `host` 或 `protocol` 会同步更新 `href` 和 `origin`。遍历查询参数时，后续读取会反映增删操作。随机数和 `crypto.subtle` 复用 M4a 的算法及限制，提供摘要、原始密钥导入、HMAC 签名与验证、AES-GCM 加解密。未提供流式正文、流式文本解码或密钥导出。 |

例如，启动事件脚本可以向本机测试服务取 JSON，处理完成后结束运行。

```js
fetch("http://127.0.0.1:8080/status")
    .then(response => response.json())
    .then(data => $notification.post("服务状态", "", String(data.status)))
    .catch(() => console.log("status request failed"))
    .finally(() => $done())
```

等待期间定时器仍会执行。每个回调返回后先处理 Promise 微任务。`$done()`、异常、超时和停机都会取消剩余请求。同步控制调用被超时或停机打断后，紧随的 `$done()` 无法把结局改成成功。

脚本发起的 HTTP 请求遇到 `[Host] script:` 时走标准 DNS 解析，跳过脚本缓存和同名脚本的等待队列。`$httpClient` 的选项转换失败（例如正文含循环引用）也会异步回调错误。`fetch` 按 UTF-8 读取响应头。`json()` 遇到非法 UTF-8 或无效 JSON 时以 `TypeError` 拒绝，读取失败同样消耗正文。

通知提交后独立排队，不受发送脚本正常结束影响。每条通知为全部接收脚本一次性预留名额，这些脚本共享一份序列化数据。进程最多预留 1024 个接收任务和 32 MiB 的事件数据。最后一个接收任务结束或取消时归还该批额度。任一额度不足时保留发布日志，跳过这一条通知的全部脚本分派并记录告警，发送脚本无需等待。

<a id="response-trailers"></a>
## M5 补遗　HTTP 应答尾部字段（2026-12-29）

尾部字段在正文之后到达。它们与普通应答头分开传递，常用于 gRPC 的 `grpc-status` 和 `grpc-message`。

| 脚本 | 读取与返回 |
| --- | --- |
| `http-request` | 直接应答可用 `$done({response: {status: 200, body: "", trailers: {"grpc-status": "0"}}})`。无需开启 `requires-body`。 |
| `http-response`，`requires-body=true` | 上游的分块 HTTP/1.1 或 HTTP/2 应答带有通过过滤的字段时，提供 `$response.trailers`，即使正文为空。返回结果中的 `trailers` 省略或为 `null` 时保留原值，包括改写正文时。对象或数组替换整组，`{}` 或 `[]` 清空。 |
| `http-response`，`requires-body=false` | 没有 `$response.trailers`。交回的 `trailers` 被忽略，请求记录加一条备注。交回正文仍会中止连接。 |

与 `headers` 共用大小写不敏感的对象和 Latin-1 字节转换。要保留同名多行，使用 `full-header-mode=true`，此时传入 `[{field, value}, …]`。结果中的字段类型与头部一致。非法容器或值类型沿用脚本结果无效的处理。

服务器与脚本的字段均经过过滤。会影响消息分帧、路由、认证、Cookie、请求条件、应答控制和正文解释的字段以及非法字段名和值会被丢弃。最多保留 32 行，重复行分别计数。仅向 HTTP/2 客户端发送尾部帧。HEAD、204、304 不发送。

启用[内存抓包](phase4.md)后，`GET /v1/rurge/capture/entries/<id>` 详情中的 `response.trailers` 按 `response.headers` 的格式返回 `[{name, value}, …]`，沿用相同的脱敏规则和内存计费。HTTP/1.1 客户端的抓包也能查看最终字段。没有字段时省略该键。普通请求列表、HAR 和 `$httpClient` 回调的格式保持不变。

参考 [Surge 请求脚本](https://manual.nssurge.com/scripting/http-request.html)、[应答脚本](https://manual.nssurge.com/scripting/http-response.html)及 [RFC 9110 §6.5.1](https://www.rfc-editor.org/rfc/rfc9110.html#section-6.5.1)。
