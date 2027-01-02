# 阶段 6 控制接口

## M1 手动执行脚本

三个入口都使用现有 HTTP API 监听器和密钥。请求使用 `Content-Type: application/json`，推荐通过 `X-Key` 请求头传入密钥。能够使用该密钥的调用者可以执行 JavaScript，并通过已有脚本接口发起网络请求、读写脚本存储及改变部分运行状态。请按控制权限管理密钥。

| 方法和路径 | 执行内容 | 必填字段 |
| --- | --- | --- |
| `POST /v1/scripting/evaluate` | 在模拟环境中执行传入的 JavaScript | `script_text` |
| `POST /v1/scripting/cron/evaluate` | 按名立即执行当前配置中的 cron 脚本 | `script_name` |
| `POST /v1/rurge/scripting/run` | 按名运行当前配置中的 event 或 generic 脚本，属于 rurge 扩展 | `script_name` |

### 模拟执行

```json
{
  "script_text": "if ($trigger === 'http-api' && $response.status === 200) $done()",
  "mock_type": "http-response",
  "timeout": 5
}
```

`mock_type` 缺省为 `cron`，`timeout` 缺省为 5 秒。模拟运行的超时范围为 1 至 60 整秒，排队计入超时。文本不能为空或只有空白。沿用原 HTTP API 的 JSON 请求大小限制。文本不写入配置，也不会生成定时任务。可选字符串 `argument` 仅在本次执行中设置 `$argument`，省略时不定义该变量。模拟脚本使用空名称，权限按非本地来源处理。多次模拟共用默认的脚本存储标识及日志文件。每次运行有自己的 JS 上下文。

| 类型 | 模拟输入 |
| --- | --- |
| `cron` | `$cronexp` 为 `0 0 * * *` |
| `event` | `$event` 为 `{"name":"manually","data":{}}` |
| `generic` | 没有面板的 `$input` |
| `dns` | `$domain` 为 `example.test` |
| `rule` | 按规则脚本格式提供到 `example.test:443` 的 HTTPS 会话，不做实际解析 |
| `http-request` | `$request` 为访问 `https://example.test/` 的 GET，id 为字符串 `0`，头为空 |
| `http-response` | 同上，另有 `$response`，状态为 200，头为空 |

模拟输入本身不产生真实流量。显式调用 `$httpClient`、`fetch` 等接口会使用正常的脚本宿主。模拟结果不改写代理流量。

### 按名执行

假设配置中有 `nightly` 这一条 cron，向 `/v1/scripting/cron/evaluate` 提交以下请求。

```json
{"script_name":"nightly"}
```

名字区分大小写。查找以提交时的生效配置为准，沿用原有参数、来源权限、超时、缓存与 `debug=true` 的本地重读。cron 与定时触发共用同名互斥，已排队或正在运行时返回 409。手动事件只触发指定的脚本，`$event.name` 为 `manually`，`$event.data` 为 `{}`。配置里未指定 `event-name` 的事件脚本也能单独运行。

三个手动入口都设置 `$trigger` 为 `http-api`。手册明确约定了文本评估的取值，另外两个入口采用相同取值。正常定时、自动事件及 HTTP、规则、DNS 的自动触发仍不设置它。

### 返回结果与资源限制

请求等到脚本结束。成功返回 HTTP 200 和 `{"outcome":"done"}`。可通过 `GET /v1/scripting` 查看具名脚本累计的 `runs`。响应中不包含脚本文本、参数、`$done` 的值、日志或异常原文。脚本自己的 `console.log` 和异常仍按[阶段 5 的脚本日志规则](phase5.md)写入数据目录。

失败返回 `{"error":"…"}`。以下是本项目采用的状态约定。

| HTTP 状态 | 条件 |
| --- | --- |
| 400 | JSON、超时、文本、名字或类型不合要求，或者脚本类型与入口不符 |
| 401 / 403 | 密钥不正确或来源处于封禁期 |
| 404 | 当前配置中没有这个脚本 |
| 409 | `disabled` 脚本功能关闭，或 `skipped` 同名 cron 已在途 |
| 422 | `exception`、`no-done` 或 `out-of-memory` |
| 429 | 已有 16 个排队或运行中的手动任务 |
| 500 | 运行器报告 `failed` |
| 503 | 运行器不可用、脚本文本暂不可用（`missing`）或停机取消（`cancelled`） |
| 504 | `timeout` |

16 个名额按引擎共享，实际并发仍由 `--script-concurrency` 决定。请求方断开连接不会撤销已经提交的脚本，任务结束后才释放名额。

对应 [Surge HTTP API](https://manual.nssurge.com/tools/http-api.html)、[事件脚本](https://manual.nssurge.com/scripting/event.html)和[脚本 API](https://manual.nssurge.com/scripting/api.html)。

## M1　Web 面板的请求列表

`GET /v1/requests/recent` 和 `GET /v1/requests/active` 在[原有字段](phase1.md)的末尾追加下列字段。每条请求的两组字段都取自同一份记录。

| 字段 | 含义 |
| --- | --- |
| `startDate` | Unix 秒，含毫秒小数，来自 `startedMs / 1000` |
| `duration` | 毫秒，等于 `elapsedMs`。活动请求计到读取时 |
| `inBytes` | 下载字节数，等于 `down` |
| `outBytes` | 上传字节数，等于 `up` |
| `policyName` | `policy` 数组的末项。尚无策略时为 `null`，完整路径仍在 `policy` 中 |

这些字段用于[第三方面板](../reports/2026-12-29-phase6-dashboard-survey.md)显示请求。HTTP 上下行沿用原有上游字节统计，正文长度仍分别见 `requestBodyBytes` 和 `responseBodyBytes`。

<a id="panels"></a>

## M2　信息面板

在已配置的 `http-api` 地址后加上 `/panels`，用浏览器打开，输入 API 密钥。使用本机回环地址或可信的 HTTPS 连接。页面可在中文与英文之间切换。点击“重新读取”或返回该标签页会重新读取列表，点击单个面板的“刷新”立即执行它的脚本。

只有 `/panels`、`/panels/style.css`、`/panels/app.js` 三个静态资源公开访问，均内置于程序。页面用同源请求的 `X-Key` 头发送密钥，不写入网址、Cookie 或浏览器存储。断开连接会清空页面中的密钥和面板。密钥具有整个 HTTP API 的控制权限。请勿把它作为只读密码分发。

### 配置示例

在现有配置中加入以下条目，把 `clock.js` 放在配置旁边。

```ini
[Script]
clock = type=generic, script-path=clock.js

[Panel]
Office = title="办公网络", content="主线路\n备用线路", style=info
Time = title="最近一次检查", script-name=clock, update-interval=60
```

```js
$done({
  title: $input.panelName,
  content: new Date().toISOString() + " · " + $trigger,
  icon: "clock",
  "icon-color": "#4c49cb"
});
```

面板按模块叠加和条件过滤后的顺序显示。名称区分大小写，重名保留首条。未填标题时使用名称，静态正文中的 `\n` 换行。脚本引用必须指向 generic 声明，引用无效会给出警告并保留静态内容。间隔单位为秒，必须为正整数。省略间隔时仅手动刷新。

### 读取与刷新

下列两条是 rurge 扩展，沿用现有 HTTP API 鉴权和封禁规则。成功响应均为 JSON，并带 `Cache-Control: no-store`。

| 方法与路径 | 请求 | 成功响应 |
| --- | --- | --- |
| `GET /v1/panels` | 无请求体 | `{"panels":[...]}`。无有效条目时数组为空 |
| `POST /v1/panels/refresh` | `Content-Type: application/json`，请求体 `{"panel_name":"Time"}` | 一个更新后的面板对象 |

例如，上述配置的第一项会返回以下内容。

```json
{"name":"Office","dynamic":false,"title":"办公网络","content":"主线路\n备用线路","style":"info"}
```

- `GET` 在首次打开和间隔到期时触发配置了间隔的面板，可能执行脚本并产生副作用。仅经过一段时间不会触发后台刷新。并发读取同一面板时复用正在进行的更新。每个列表请求最多并行处理四个动态面板。
- `POST` 不检查间隔。两种触发都从脚本完成时重新计时。已提交的任务即使调用方断开仍会执行到结束。脚本开关、权限、超时与 M1 一致，面板与手动任务共用 16 个名额。
- `$input` 包含 `purpose="panel"`、`position="policy-selection"` 和当前 `panelName`。`$trigger` 在打开时为 `auto-interval`，点击刷新时为 `button`。M1 按名手动调用仍使用 `http-api`，不设置 `$input`。
- `$done` 须传入对象，`title` 是非空白字符串。`content`、`style`、`icon`、`icon-color` 为可选字符串。五个字段的值按 UTF-8 合计最多 64 KiB。其他字段忽略。成功时整体替换显示内容。页面仅显示纯文本。请勿将秘密写进展示字段。
- `style` 可用 `good`、`info`、`alert`、`error`，优先于自定义图标。页面映射 `bolt.horizontal.circle.fill`、`bolt.fill`、`wifi`、`clock`、`cloud.fill`、`server.rack`、`globe`、`network` 等名称，未映射的图标省略。颜色支持 3、6 或 8 位十六进制数，响应统一带 `#`。
- 执行失败后，`GET` 仍返回 200，在受影响的面板上附加 `error`，保留上次成功的内容或静态初值。下一次成功即清除错误。重载后从新配置开始，旧任务完成也不会修改新面板。
- `POST` 失败统一返回 `{"error":"..."}`。请求格式错误、空名称或静态面板为 400，找不到面板为 404，脚本功能关闭为 409，脚本异常或返回值无效为 422，已有刷新进行中或名额耗尽为 429，脚本不可用为 503，超时为 504。鉴权失败和封禁沿用 401 与 403。

脚本行为对照 [Surge 信息面板](https://manual.nssurge.com/tools/panel.html)与 [generic 脚本](https://manual.nssurge.com/scripting/generic.html)。完整 Dashboard 的技术选型仍见 Q4。

<a id="script-http-api"></a>

## M3　脚本调用控制接口

守护进程中的 JavaScript 可以用 `$httpAPI(method, path, body, callback)` 查询和调整当前实例。调用在进程内完成，无需启用 `http-api`，也无需传入密钥。外部 HTTP 和 HTTPS 请求仍需鉴权，外部来源的封禁仍有效。参数和回调参照 [Surge 脚本手册](https://manual.nssurge.com/scripting/api.html)。下列路径和资源限制适用于 rurge。

### 示例

把以下两行分别加入对应的配置节，把脚本保存为配置旁的 `mode.js`。在[面板页](#panels)点击“刷新”会显示当前出站模式。查看网页需要启用 `http-api`。

```ini
[Script]
mode = type=generic, script-path=mode.js

[Panel]
Routing = title="出站模式", script-name=mode
```

```js
$httpAPI("GET", "/v1/outbound", {}, result => {
  if (result.error) {
    $done({title: "读取失败", style: "error"});
    return;
  }
  $done({title: "出站模式", content: result.mode, style: "info"});
});
```

如需按名查询策略组，使用 `$httpAPI("GET", "/v1/policy_groups/select", {group_name: "Office"}, callback)`。切换时改用 `POST`，传入 `{group_name: "Office", policy: "DIRECT"}`。组及成员必须已存在，修改与外部 HTTP API 一样会作用于运行中的实例。

### 请求与响应

- 支持 GET、POST，方法名不区分大小写。路径以 `/v1/` 开头。路径部分仅允许 ASCII 字母、数字、斜杠、连字符和下划线。不要传完整 URL、片段或密钥。
- `body` 使用对象，省略或传 `null` 等效于空对象。GET 把字符串、数字和布尔值转为查询参数，按表单规则编码并追加到已有查询串。空值忽略，数组和嵌套对象会报错。POST 使用 JSON。
- 回调异步收到一个已解析的对象。成功字段与同一 HTTP 接口一致。失败时收到 `{error: "..."}`，例如 `invalid API request`、`API route unavailable` 或 `API request failed`。底层处理函数的错误原文可能包含输入内容，脚本只收到固定提示。回调中仍需按脚本类型调用 `$done`。
- 每次运行最多同时保留 4 个待回调的控制请求，超出时异步报告 `too many API requests`。路径连同查询串最多 8192 字节，请求和响应 JSON 各限 1 MiB。已完成的调用在进入回调前释放名额。脚本结束或被取消时清理剩余任务与回调，已经生效的操作不会回滚。

### 可用范围

表中“本地文件”专指本地配置或本地模块声明、来源权限为 `Reach::Anywhere` 且从本机文件加载的脚本。URL 脚本和手动提交的脚本文本都只能使用公共范围。所有路径均列出完整名称。

| 来源 | 方法 | 路径 |
| --- | --- | --- |
| 全部 | GET | `/v1/outbound`、`/v1/outbound/global`、`/v1/features/{name}`、`/v1/policies`、`/v1/policy_groups`、`/v1/policy_groups/select`、`/v1/policy_groups/test_results`、`/v1/traffic`、`/v1/geoip`、`/v1/events` |
| 全部 | POST | `/v1/outbound`、`/v1/policy_groups/select`、`/v1/policy_groups/test`、`/v1/features/rewrite`、`/v1/features/capture` |
| 仅本地文件 | GET | `/v1/rules`、`/v1/requests/recent`、`/v1/requests/active`、`/v1/dns`、`/v1/scripting`、`/v1/modules`、`/v1/policies/detail` |
| 仅本地文件 | POST | `/v1/outbound/global`、`/v1/requests/kill`、`/v1/dns/flush`、`/v1/policies/test` |

未列出的入口不提供给脚本，包括配置原文、抓包内容、系统代理开关、模块安装、重载和停机。为避免等待当前脚本占用的工作线程，不能在脚本里通过该接口再次执行脚本、读取或刷新面板。

<a id="metrics"></a>

## M4　Prometheus 指标与速率历史

`GET /v1/metrics` 和 `GET /v1/traffic/speed` 使用与其他外部 HTTP / HTTPS 接口相同的密钥和封禁规则，均未开放给脚本的 `$httpAPI`。指标请求成功时返回 [Prometheus 文本](https://prometheus.io/docs/instrumenting/exposition_formats/)（`text/plain; version=0.0.4; charset=utf-8`），鉴权错误仍返回 JSON。

### 接入 Prometheus

以下[抓取配置](https://prometheus.io/docs/prometheus/latest/configuration/configuration/)已在 Prometheus 3.17.0 验证。将目标端口换成 rurge 的 HTTP API 端口，在配置文件旁创建仅供 Prometheus 读取的 `rurge.key`，内容为一行 API 密钥。使用 HTTPS 时在同一任务设置 `scheme: https` 和相应的证书信任配置。

```yaml
scrape_configs:
  - job_name: rurge
    metrics_path: /v1/metrics
    http_headers:
      X-Key:
        files: ['rurge.key']
    static_configs:
      - targets: ['127.0.0.1:6171']
```

接口也接受 `?x-key=...`。查询值按原文匹配，建议仅用 URL 安全字符。请求 URL 可能进入日志，优先使用请求头。密钥还可以操作其他控制接口，访问指标的权限不能单独授予。

### 指标含义

名称和方向对照 [Surge HTTP API](https://manual.nssurge.com/tools/http-api.html)。下表前六项为 gauge，其余为 counter。

| 指标 | rurge 的取值 |
| --- | --- |
| `surge_build_info{version,build,system}` | 恒为 1。前两个标签与脚本共用兼容版本 `5.7.0` 和构建号 `5007000`，系统为编译目标，如 `windows` |
| `surge_uptime_seconds` | 引擎启动至今的秒数，按单调时钟计算 |
| `surge_memory_bytes` | 进程驻留物理内存的字节数，读取失败返回 `NaN` |
| `surge_active_requests` | 正在处理的会话数 |
| `surge_dns_cache_entries` | 当前 DNS 缓存条目数 |
| `surge_active_bans` | 当前 API 监听器上因鉴权失败仍在封禁期的来源数 |
| `surge_interface_in_bytes_total{interface}` | 按网卡累计下载字节 |
| `surge_interface_out_bytes_total{interface}` | 按网卡累计上传字节 |
| `surge_policy_in_bytes_total{policy}` | 按策略累计下载字节 |
| `surge_policy_out_bytes_total{policy}` | 按策略累计上传字节 |

刚启动且没有会话时，抓取结果包含六个状态值。四个字节计数只有 `HELP` 和 `TYPE` 声明，等出现对应的策略或网卡才有样本。计数包括进行中的会话，结束时只结算一次。重载配置保留字节计数和速率历史，重启引擎后重新开始。

按策略查看最近五分钟平均下载速度可查询 `rate(surge_policy_in_bytes_total[5m])`。策略和网卡是同一批流量的两个维度，不能将两者相加。

- 策略取会话策略链末尾的实际策略，跳过以 `!` 开头的失败记录。尚无策略的会话不产生策略样本。
- 网卡优先采用首跳连接成功绑定的出口，包括策略指定网卡不可用时成功绑定的备用出口。未取得绑定信息时，回环连接记为 `loopback`，其他连接按首跳的地址族查询会话开始时的默认网卡，再取主网卡。无法判断时记为 `unknown`。复用连接、策略路由或网络切换时推断可能有偏差。字节来自引擎会话，范围不含其他进程或额外的协议封装开销。
- `GET /v1/traffic` 增加 `interface` 对象，如 `{"loopback":{"in":4193,"out":82}}`。它与 `connector`、`listener` 一样只汇总已结束的会话。`total` 仍含进行中的会话。

### 读取速率

`GET /v1/traffic/speed` 是项目手册基线之后新增的接口（Surge Mac 6.13.0、iOS 6.1.0 起）。一次请求即可读取整个引擎的当前速度和最近最多 60 个采样点。

```json
{
  "in": 4193,
  "out": 82,
  "downloadSpeedHistory": [0, 4193],
  "uploadSpeedHistory": [0, 82]
}
```

`in` 是下载，`out` 是上传，单位为字节每秒。两列历史从旧到新排列，末项分别等于当前值。首次采样前是两个空数组，当前值均为 0。复用现有的每秒采样，读取接口不会触发采样。休眠等原因错过的采样不补点，恢复后的首个值是距离上次采样的字节增量。

<a id="watch-speed"></a>

## M5　用 CLI 查看实时速率

`rurge watch speed` 通过控制接口读取整个引擎的下载和上传速率。使用运行中实例的配置文件即可连接。启用 `http-api-tls` 时，客户端用该配置的 MITM CA 验证服务器证书。

```text
rurge watch speed -c ./profile.conf
```

命令立即读一次速率，之后每秒发起一轮读取。每行先显示下载，再显示上传。例如 `in 4.0 KiB/s, out 256 B/s`。请求串行执行，错过的轮次不补发。按 Ctrl+C 停止。需要固定行数时传入正整数 `--count`。

远程实例支持[多种密钥来源](#control-password)。下面的命令从回环地址读取三次，运行前可先设置 `RURGE_CLI_PASSWORD`。`--remote` 使用明文 HTTP，只适合可信连接。

```text
rurge watch speed --remote 127.0.0.1:6171 --count 3 --json
```

`--json` 每行输出一个 JSON 对象，单位为字节每秒。示例如下。

```jsonl
{"in":0,"out":0}
{"in":4096,"out":256}
{"in":0,"out":0}
```

默认读取 [`GET /v1/traffic/speed`](#metrics) 的 `in`、`out`。收到 404 状态后，即使错误正文不完整，本轮及后续各轮也会改读 `GET /v1/traffic` 的 `total.inCurrentSpeed`、`total.outCurrentSpeed`。旧接口的 `total.in`、`total.out` 是累计字节数。

| 退出码 | 情况 |
| --- | --- |
| 0 | 已输出指定行数、按下 Ctrl+C，或下游已关闭管道 |
| 1 | 网络或其他 HTTP 错误、速率字段无效，或输出失败 |
| 2 | 参数、连接配置或鉴权错误，包括 HTTP 401 和 403 |

命令在出错时停止，错误写入标准错误流。与 [Surge CLI](https://manual.nssurge.com/tools/cli.html) 相比，rurge 通过 HTTP API 连接，使用 `--json` 输出速率字段，并提供 `--count`。

<a id="script-cli"></a>

## M6 脚本命令

用 `script list` 查看运行中实例的脚本，用 `script run` 立即执行其中一条 cron。以下示例假设配置中的 `http-api` 指向正在运行的实例，且有一条名为 `nightly` 的 cron。

```text
rurge script list -c ./profile.conf
rurge script list -c ./profile.conf --json
rurge script run nightly -c ./profile.conf
rurge script run nightly -c ./profile.conf --json --wait-seconds 90
```

`-c` 与 `--data-dir` 的用法和 `rurge status` 一样。启用 `http-api-tls` 时，用配置里的 CA 校验证书。可以通过 `--remote 127.0.0.1:6171` 连接明文 HTTP 实例。使用管道或环境变量提供密钥时，参见[控制命令的密码输入](#control-password)。

### 查看脚本

`script list` 调用 [`GET /v1/scripting`](phase5.md)，按生效顺序列出所有脚本。三列用制表符分隔，分别是类型、脚本文本是否可用和名称。名称里的控制字符会被转义。没有脚本时显示 `No scripts configured.`。

```text
cron	available	nightly
event	available	on start
generic	unavailable	report
```

`available` 仅说明存在可用的脚本文本。脚本开关关闭时仍可查到它。加 `--json` 可以读取超时秒数、执行统计和 cron 表达式。下例中的脚本尚未执行。

```json
{"scripts":[{"name":"nightly","type":"cron","available":true,"timeout":5,"runs":{"queuedMs":0,"ranMs":0},"cronexp":"0 0 * * *"}]}
```

### 执行 cron

`script run` 向 `/v1/scripting/cron/evaluate` 提交一次 `{"script_name":"nightly"}`。名称区分大小写，有空格时用引号括起。按[手册](https://manual.nssurge.com/tools/cli.html)只运行 cron。执行 event、generic 或模拟脚本可用本页 M1 的对应接口。

命令收到 HTTP 200 且结果为 `done` 时打印 `done`。加 `--json` 输出 `{"outcome":"done"}`。可以再次运行 `script list --json` 查看累计的 `runs.done`。命令不输出脚本参数、正文、异常原文或传给 `$done` 的值。

`--wait-seconds` 是 rurge 扩展，取正整数，默认 60。它只控制命令等待响应的时间。脚本按配置里的 `timeout` 运行，客户端断开后仍可能完成。若看到执行结果未知的提示，先核对运行次数或脚本产生的实际变化，再决定是否重试。命令不会自动重发。

| 退出码 | 含义 |
| --- | --- |
| 0 | 列表读取成功或脚本执行完成 |
| 1 | 请求失败、结果无效或脚本未成功完成。常见的 400 表示类型不符，404 表示找不到名称或接口，409 表示脚本功能关闭或同名任务在途 |
| 2 | 参数或连接配置错误、HTTP 401 或 403 |

失败信息写到标准错误。服务端的其他状态见本页 M1。

<a id="script-log"></a>

## M7 查看一次脚本执行的日志

运行 `rurge script-log nightly -c ./profile.conf` 查看最近启动的那次 `nightly` 执行。可以在脚本运行中查询，稍后再用同一会话 ID 读取后续输出。查询不会运行脚本。

```text
rurge script-log nightly -c ./profile.conf
rurge script-log nightly -c ./profile.conf --json
rurge script-log nightly -c ./profile.conf --session 0ab1c2d3
```

第一行包含会话 ID 和脚本名。会话 ID 对应 `$script.sessionID` 和[脚本日志文件](phase5.md)里的前缀。例如以下两行表示脚本打印了一条消息。

```text
[0ab1c2d3] nightly
download finished
```

未输出时显示 `No log output.`，达到单次执行的上限且有内容被截掉时显示 `[truncated]`。文本模式保留换行，其他控制字符转义。连接、密钥、HTTPS 和退出码沿用[脚本命令](#script-cli)。`--session` 接受八位十六进制数字，大小写均可。参数或鉴权错误退出 2，未找到记录、网络错误或无效响应退出 1。

### HTTP 查询和 JSON 输出

[Surge CLI 手册](https://manual.nssurge.com/tools/cli.html)说明可按次查看脚本日志。以下路径、选项和保留范围是 rurge 的约定。

```http
GET /v1/rurge/scripting/log?script_name=nightly&session_id=0ab1c2d3 HTTP/1.1
Host: 127.0.0.1:6171
X-Key: <key>
```

`script_name` 必填，区分大小写。名称中有空格、加号或其他特殊字符时，HTTP 客户端需对参数值做 URL 编码。省略 `session_id` 时选最近启动的一次。即便它没有输出，也不会退回更早的执行。HTTP 200 返回的字段与 `--json` 相同。

```json
{"name":"nightly","sessionId":"0ab1c2d3","text":"download finished\n","truncated":false}
```

每条消息末尾追加一个换行。控制台消息、脚本异常等按写入顺序保留。没有输出时 `text` 为空字符串。400 表示查询参数无效，401 或 403 表示密钥错误或来源被封禁。脚本未配置、尚无记录、记录已淘汰或会话与名称不匹配时返回 404。

**日志可能包含敏感信息。** 脚本自行打印的内容和异常详情会出现在查询结果里。请妥善保管密钥，跨机读取时使用受信任的连接。成功响应设置 `Cache-Control: no-store`。脚本内的 `$httpAPI` 无法访问此接口。`script run` 及手动执行接口仍只返回执行结果。

### 能查到哪些执行

- 当前守护进程保留最近启动的最多 128 次具名执行。名称、会话 ID 和正文总计最多 2 MiB。达到上限时优先淘汰最早启动的执行，较早任务的迟到输出不会改变顺序。
- 单次正文最多 512 KiB，含每条消息末尾的换行。按 UTF-8 字符边界截断，`truncated` 表示是否丢失内容。
- 同名脚本跨重载共享近期历史。移除后不可查询，重新启用同名脚本时仍可能看到旧记录。重启清空内存历史，磁盘文件照旧轮换。命令不读取磁盘历史。
- 匿名模拟脚本、提交时被拒绝的任务以及未进入执行阶段的任务没有可查会话。

<a id="routing-cli"></a>

## M8 出站模式与策略选择

以下命令操作正在运行的实例。假设配置启用了 `http-api`，手选组 `Office` 包含成员 `HK`，自动组名为 `Auto`。先列出组和成员，确认名称，再选择成员并启用全局代理。

```text
rurge policy-group list -c ./profile.conf
rurge policy-group get Office -c ./profile.conf
rurge policy-group select Office HK -c ./profile.conf
rurge global-policy Office -c ./profile.conf
rurge mode proxy -c ./profile.conf
rurge mode -c ./profile.conf --json
```

切回规则模式后，可以清除全局策略。清除自动组的临时覆盖是单独的操作。

```text
rurge mode rule -c ./profile.conf
rurge global-policy --clear -c ./profile.conf
rurge policy-group clear Auto -c ./profile.conf
```

[Surge CLI 手册](https://manual.nssurge.com/tools/cli.html)列出这三条命令的用途。下表给出 rurge 的参数、请求和示例输出。省略模式或全局策略名称时执行查询。每次调用只发送一次请求。

| 命令 | HTTP 请求 | `--json` 示例 |
| --- | --- | --- |
| `mode` | `GET /v1/outbound` | `{"mode":"rule"}` |
| `mode direct` | `POST /v1/outbound` | `{"ok":true}` |
| `global-policy` | `GET /v1/outbound/global` | `{"policy":null}` |
| `global-policy Office` 或 `global-policy --clear` | `POST /v1/outbound/global` | `{"ok":true}` |
| `policy-group list` | `GET /v1/policy_groups` | `{"groups":[{"name":"Office","members":["HK","DIRECT"]}]}` |
| `policy-group get Office` | `GET /v1/policy_groups/select?group_name=Office` | `{"policy":"HK"}` |
| `policy-group select Office HK` 或 `policy-group clear Auto` | `POST /v1/policy_groups/select` | `{"ok":true}` |

- `rule` 按规则匹配，`direct` 直连，`proxy` 使用全局策略。未设置全局策略时，切换到 `proxy` 会失败。处于 `proxy` 模式时不能清除全局策略。单独设置全局策略不会改变模式。
- 含空格的名称用引号包住，例如 `rurge policy-group get "A+B & C" -c ./profile.conf`。空白名称无效。`global-policy clear` 设置名为 `clear` 的策略。清除必须使用 `--clear`。
- `list` 按组名排序，保留组内成员顺序。文本模式每组一行，组名与成员名用制表符分隔，名称内的控制字符转义。没有组时显示 `No policy groups.`。查询未设的全局策略或空组时，文本均显示 `(none)`，JSON 中的 `policy` 分别为 `null` 与 `""`。
- 手选组的选择按配置持久化，`clear` 对手选组无效。自动组和 `subnet` 组的选择属于临时覆盖，清除后由组重新决定。模式、全局策略和手选组选择沿用守护进程的状态文件，原配置文件保持不变。
- 连接参数和[密钥来源](#control-password)与其他控制命令相同。使用 `http-api-tls` 时用 `-c` 读取配置中的 CA。`--remote` 直接连接指定地址，使用明文 HTTP。
- 修改成功显示 `ok`。参数、连接配置或鉴权错误退出 2，其他请求错误退出 1。命令不会自动重试。如果写入结果未知，用对应的查询命令核对实际状态后再决定是否重试。

<a id="control-password"></a>

## M9 控制命令的密码输入

`status`、`reload`、`stop`、`module`、`feature`、`external-resource`、`managed-profile update`、`geoip`、`flush dns`、`watch speed`、`script`、`script-log`、`mode`、`global-policy` 和 `policy-group` 都支持相同的连接选项。密码指守护进程的 HTTP API 密钥。控制命令通过 `X-Key` 请求头发送它。

### 从脚本调用

让密钥管理工具把密码写到管道里。下面的示例假设脚本已从可信来源取得密钥。避免启用会打印变量值的命令跟踪。

在 Windows PowerShell 或 PowerShell 7 中，可直接将字符串变量传给命令。

```powershell
$apiKey | rurge status -c .\profile.conf --password-stdin
$apiKey | rurge mode -r 127.0.0.1:6171 --password-stdin
```

在 Bash 中，用 `printf` 输出一行。

```bash
printf '%s\n' "$api_key" | rurge status -c ./profile.conf --password-stdin
printf '%s\n' "$api_key" | rurge mode -r 127.0.0.1:6171 --password-stdin
```

也可以由运行环境提供 `RURGE_CLI_PASSWORD`，此时直接执行 `rurge status -c ./profile.conf`。只给需要它的进程设置变量。`--key` 仍然可用，值可能出现在命令历史和进程列表里。

### 目标和密钥的选择

- 用 `-c` 读取配置中的 `http-api` 地址。启用 `http-api-tls` 时，用配置中的 CA 验证 HTTPS，即使覆盖了密钥也一样。
- `-r` 是 `--remote` 的简写。传入 IP 和端口，例如 `127.0.0.1:6171` 或 `[::1]:6171`。显式地址会忽略 `-c`，不使用其中的密钥和 CA。**此时走明文 HTTP**，只在可信连接上使用。

| 优先级 | 密钥来源 |
| --- | --- |
| 1 | `--key <KEY>` 或 `--password-stdin`，两者互斥 |
| 2 | `RURGE_CLI_PASSWORD` |
| 3 | `RURGE_API_KEY` |
| 4 | 仅通过 `-c` 连接时，配置里 `http-api` 的密钥 |

`--password-stdin` 只取首行，读取 LF 或 CRLF 后立即使用，也接受末尾没有换行的非空输入。密码最多 8192 字节，不计行尾。超长时直接报错，无需等待管道关闭。即使一个命令发出多个请求，也只读一次。它适合管道输入，不提供隐藏回显的终端提示。

标准输入和 `RURGE_CLI_PASSWORD` 必须是非空的可打印 ASCII，可以包含内部空格，不能有首尾空格。选中的来源为空或无效时退出 2，不再尝试下一项。显式地址缺少密钥、两种显式选项冲突或读取密码失败时也退出 2。这些错误都在发出请求之前报告。鉴权被拒绝时不会用其他密钥重试。

<a id="feature-cli"></a>

## M10 运行时功能开关

对已启用 `http-api` 的实例，用 `feature get <名称>` 查看开关。用 `feature set <名称> on` 打开，或用 `off` 关闭。例如，先查看 HTTP 抓包状态，再开启并确认。

```text
rurge feature get capture -c ./profile.conf
rurge feature set capture on -c ./profile.conf
rurge feature get capture -c ./profile.conf --json
```

如果原先为关闭，三行依次输出 `off`、`ok`、`{"enabled":true}`。抓包结束后可用 `rurge feature set capture off -c ./profile.conf` 关闭。

| 名称 | 控制对象 | HTTP API 路径 |
| --- | --- | --- |
| `capture` | HTTP 抓包 | `/v1/features/capture` |
| `mitm` | HTTPS 解密开关 | `/v1/features/mitm` |
| `rewrite` | 重写 | `/v1/features/rewrite` |
| `scripting` | 脚本 | `/v1/features/scripting` |
| `system-proxy` 或 `system_proxy` | 系统代理 | `/v1/features/system_proxy` |
| `enhanced-mode` 或 `enhanced_mode` | 增强模式 | `/v1/features/enhanced_mode` |

名称和状态不区分大小写。只支持表中的名称，暂不提供 Packet Capture 或 Cellular Mode。连接选项和密码来源见[上一节](#control-password)。`-c` 可按配置使用 HTTPS，显式指定 `-r` 走明文 HTTP。

- `get` 读取 GET 响应中的布尔值 `enabled`，输出 `on` 或 `off`。`--json` 只保留 `enabled`，不打印增强模式计数等额外字段。
- `set` 发送一次 POST，例如 `{"enabled":true}`。收到 HTTP 200 和空对象后，输出 `ok` 或 `{"ok":true}`。这表示守护进程接受了请求。
- 命令不改写配置文件。MITM、HTTP 抓包、重写和脚本的开关由守护进程保存在数据目录。系统代理和增强模式的命令控制当前进程，下次启动沿用原有启动选项。

### 网络暂停接管时如何确认状态

暂停接管时，系统代理和增强模式按最后一次指令记录恢复时的目标。此时即使要求开启，`get` 也可能返回 `off`。如果系统代理恢复原设置失败，即使已经要求关闭，实际状态也可能仍是 `on`。网络恢复后，用 `rurge feature get system-proxy -c ./profile.conf` 或 `rurge feature get enhanced-mode -c ./profile.conf` 核对。状态与目标不一致时，查看守护进程的错误日志。

### 退出码和写入结果

参数无效、鉴权失败或访问被拒绝时退出 2。连接失败、其他 HTTP 错误或响应不合预期时退出 1。写入结果不确定时，命令提示先用 `feature get` 核对，不自动重发。

<a id="network-cli"></a>

## M11 GeoIP 查询与 DNS 缓存清理

两条命令都要求运行中的实例开启 `http-api`，支持 `--json` 和[控制命令的连接与密码选项](#control-password)。使用 `-c` 时按配置选择 HTTP 或 HTTPS。显式指定 `-r` 时走明文 HTTP。

### 查询 IP 归属

```text
rurge geoip 127.0.0.1 -c ./profile.conf
rurge geoip 2001:db8::1 -c ./profile.conf --json
```

`rurge geoip <IP>` 接受单个 IPv4 或 IPv6 地址。域名、端口、网段和带区域标识的 IPv6 地址都不接受。IPv4 映射地址按 IPv4 查询。客户端把地址发给目标实例的 `GET /v1/geoip?ip=<地址>`。守护进程查询 `GEOIP` 和 `IP-ASN` 规则正在使用的库，不连接所查地址。

下表列出 JSON 输出。文本输出每个字段占一行，缺失值显示为 `-`，两个时间字段标有 `(unix)`。

| 字段 | 含义 |
| --- | --- |
| `address` | 规范化的 IP 地址，例如 `::ffff:127.0.0.1` 显示为 `127.0.0.1` |
| `country` | 国家或地区代码 |
| `asn` | 自治系统编号，整数 |
| `organization` | 自治系统所属组织 |
| `geoip-db-date` | 国家库的构建时间，Unix 秒 |
| `asn-db-date` | ASN 库的构建时间，Unix 秒 |

`address` 必须是与查询匹配的 IP 地址。其余五个字段可以为 `null`。查不到条目时，相应结果为 `null`，已加载的数据库仍有构建时间。未加载某个库时，该库的时间也是 `null`。用回环地址可以检查两个库是否加载。缺少字段、类型不符或地址与查询不一致时，命令报错。额外字段不会出现在输出中。

### 清理运行中实例的 DNS 缓存

```text
rurge flush dns -c ./profile.conf
rurge flush dns -c ./profile.conf --json
```

每次调用向 `POST /v1/dns/flush` 发送一次 `{}`。收到 HTTP 200 和空对象后，命令输出 `ok` 或 `{"ok":true}`。后续查询可以立即重新填充缓存。

该命令只清理目标实例的解析器缓存。操作系统的 DNS 缓存和其他实例不受影响。`rurge dns cache` 展示本地命令进程中的缓存。要检查守护进程的缓存，请使用同一实例的 [`GET /v1/dns`](phase1.md)。

### 退出码

成功退出 0。参数或连接配置错误、缺少密钥、标准输入或 `RURGE_CLI_PASSWORD` 校验失败、HTTP 401 或 403 时退出 2。

无法构造请求、连接失败、其他 HTTP 错误或响应不合预期时退出 1。例如，`--key` 或 `RURGE_API_KEY` 的值含换行时，客户端无法构造请求头。清理请求的结果无法确认时，命令提示结果未知，不自动重发。

<a id="resource-cli"></a>

## M12 外部资源与托管配置更新

先用 `list` 查看目标实例的资源，再选择要更新的键。把示例中的 `<资源键>` 换成列表里的完整 `key`。

```text
rurge external-resource list -c ./profile.conf --json
rurge external-resource update <资源键> -c ./profile.conf
rurge external-resource update all -c ./profile.conf --json
rurge managed-profile update -c ./profile.conf
```

四种调用都支持 `--json` 和[通用连接选项](#control-password)。位置参数是资源键，`--key` 是 HTTP API 的认证密钥。HTTPS 实例通过 `-c` 读取地址与证书配置。托管配置更新的两次请求共用一个客户端，`--password-stdin` 只读取一行。

### 读懂资源列表

`external-resource list` 请求 [`GET /v1/external_resources`](phase1.md)。文本每行显示一项，空列表显示 `no external resources`。JSON 输出形如 `{"defines":[]}`，数组保留实例返回的顺序。一个地址可对应多种用途，同一个键可能出现在多行。

| 字段 | 含义 |
| --- | --- |
| `key` | 资源标识。rurge 生成 64 位小写十六进制字符串，CLI 也接受 32 位小写十六进制字符串 |
| `type` | 资源类型。接受 `ruleset`、`domainset`、`policy-group`、`geoip`、`profile`、`include`、`data` 和 `script` |
| `local` | 本地文件为 `true`。文本中显示 `local` 或 `remote` |
| `ready` | 有可用内容。更新失败时仍可能有旧副本可用 |
| `updating` | 正在下载或检查内容 |
| `updatedAt` | 最近一次成功检查的 Unix 秒数，尚未成功为 `0`。本地文件在 JSON 中为 `null`，文本中为 `-` |
| `suspended` | 守护进程因这份托管配置的 `strict=true` 拒绝新会话 |
| `hasError` | 接口为本项返回了 `error` 字段 |

路径、查询串、模块名和错误原文可能含有凭据或本地信息。文本和 JSON 都只展示表中的字段。

### 选择更新范围

| 命令 | 实例收到的请求 |
| --- | --- |
| `external-resource update <资源键>` | 按键更新一次。远程资源请求下载，本地文件请求重读。同一键的多种用途一起更新 |
| `external-resource update all` | 一次请求更新全部远程资源，跳过本地文件 |
| `managed-profile update` | 先查列表。只有一个 `type=profile` 条目且它来自远程，才按该键发起更新。查询结果不打印 |

按键和批量命令直接向 `POST /v1/external_resources/update` 发送 `{"key":"<资源键>"}` 或 `{"key":"all"}`。托管配置重载失败后，实例可能同时跟踪两份配置。找不到唯一目标时，托管命令退出 1，不发送更新。可用 `external-resource list` 检查后按键指定。列表中任意一项格式错误也会阻止托管更新。

### 判断结果

文本按键排序，每行给出一个键和 `success` 或 `failed`。JSON 使用相同的键和值，例如下面这次批量更新部分失败，退出码为 1。

```json
{"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa":"success","bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb":"failed"}
```

仅当服务端返回 `success` 时才记为成功。对本地文件，它表示已要求重读。需要确认文件是否可用时再查列表。守护进程最多等待下载 60 秒，CLI 为更新请求留出 65 秒。成功时集合可能还在编译，托管配置也可能还在等待重载。CLI 不改写配置文件。

- **退出 0** 表示列举成功或所有结果均成功。没有远程资源时，批量更新输出 `no remote resources` 或 `{}`，也退出 0。
- **退出 1** 包括单项或部分更新失败、托管目标不明确、无法构造请求、连接失败、响应异常及除 401、403 外的 HTTP 错误。例如，`--key` 或 `RURGE_API_KEY` 的值中含有换行时，客户端无法构造请求头。按键更新只接受恰好含该键的结果。若更新请求超时、成功响应被截断或无法验证结果，命令提示先查列表，不自动重发。
- **退出 2** 包括资源键格式错误、连接参数错误、缺少密钥、`--password-stdin` 或 `RURGE_CLI_PASSWORD` 校验失败，以及 HTTP 401、403。
