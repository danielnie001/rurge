# 阶段 6　Surge Web 面板调研与浏览器验证

2026-12-29，针对 [PRD Q4、FR-OBS-02 和 FR-OBS-03](../requirements.md)。检查了两份公开源码和许可声明，在 Windows x86-64 上用 Edge 的独立浏览器上下文验证了 Kunkun 与 YASD。临时目录中的前端和构建依赖均未加入 rurge，未使用用户的配置和密钥。复用前仍需核对第三方资源及分发清单。

## 结论

Kunkun 独立 Web 版使用其自带本地代理时可以读取 rurge 的请求、流量、DNS、策略与规则。YASD 独立版在同源测试部署下可以列出脚本、按名运行 cron 和执行带参数的文本。内嵌 Dashboard 技术栈和是否复用现有代码留给项目所有者决定。

| 候选 | 现有能力 | 与 rurge 目标的差距 |
| --- | --- | --- |
| [Surge Web Dashboard，原 YASD](https://github.com/geekdada/yasd/tree/v3.4.1#readme) v3.4.1，[MIT](https://github.com/geekdada/yasd/blob/v3.4.1/LICENSE) | 提供独立部署版本。[页面目录](https://github.com/geekdada/yasd/tree/v3.4.1/src/pages)包括流量、请求、策略、DNS、设备、模块和脚本，[翻译资源](https://github.com/geekdada/yasd/tree/v3.4.1/src/i18n)包括中英文 | 项目说明已经加入 Surge，单独用它作为第三方面板验收依据有歧义。还要核对日志、面板、规则测试、设置与二进制内嵌方式 |
| [Kunkun Surge Dashboard](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/README.md) `5d879d9`，[Apache-2.0](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/LICENSE) | 提供独立 Web 版与 Kunkun 扩展。Web 版通常配合本地 Companion Proxy 访问 API | 只读，不能覆盖切换策略、操作脚本或模块等写入功能。本次使用项目提供的代理验证了只读路径 |

## Kunkun 的读接口

对照固定版本的[路由清单](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/packages/contract/src/routes.ts)、[响应校验](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/packages/contract/src/schemas.ts)与 [rurge 的路由注册](../../crates/rurge-api/src/lib.rs)。下表均为 `GET /v1/` 下的相对路径。9 条必需路径都已注册，另外 3 条可选路径未注册。校验允许可选字段缺失，页面仍可能缺少内容。

| 路径 | 返回内容及差异 |
| --- | --- |
| `policies` | [策略](../../crates/rurge-api/src/routes/policies.rs)有必需的 `proxies` 和 `policy-groups` 字符串数组，未按 `include_external` 提供外部策略 |
| `policy_groups`、`policy_groups/select` | [分组](../../crates/rurge-api/src/routes/policy_groups.rs)返回按组名索引的对象，查询选择使用 `group_name` 并返回字符串 `policy` |
| `requests/recent`、`requests/active` | [请求](../../crates/rurge-api/src/routes/requests.rs)有 `requests` 对象数组。活动与已结束请求的显示字段已实测，见下文 |
| `traffic` | [流量](../../crates/rurge-api/src/routes/traffic.rs)有数字 `startTime` 和对象 `connector`，缺少可选的 `interface` |
| `rules`、`dns` | [规则](../../crates/rurge-api/src/routes/policies.rs)有 `rules` 数组，[DNS](../../crates/rurge-api/src/routes/dns.rs)有 `dnsCache` 数组，分别缺少可选的 `available` 和 `local` |
| `events` | [事件](../../crates/rurge-api/src/routes/misc.rs)固定返回空数组，事件源接入后仍需验证非空记录 |
| `traffic/speed`、`capture/sessions`、`devices` | 均为可选路径。现有流量计数缺速率历史，[抓包扩展](../api/phase4.md)使用 `/v1/rurge/capture/sessions` 且结构不同，设备管理在阶段 7 |

## Kunkun 浏览器验证

从上表的固定提交取源码，在临时目录用冻结的锁文件安装 Web 版所需依赖，禁用安装脚本。按仓库的 Web 构建命令生成静态文件，用依赖中的 esbuild 编译原始 [Companion Proxy](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/apps/web/src/server/companion-proxy.ts) 入口，未修改两者的代码。测试页面、代理、守护进程、源站和 DNS 监听回环地址，端口由系统分配。每轮都使用一次性密钥和新的浏览器上下文。

构建工具在临时副本的根 `package.json` 中自动补了 `packageManager`。恢复原文件后，逐份校验 80 个文件均与源码归档相同。直接调用随项目安装的 Vite 重新构建，三个 Web 产物与前一次构建的 SHA-256 逐一相同，再用该版本重复下述检查也通过。

**首次配置偏差**　新建配置时[表单默认填入局域网地址和 HTTPS](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/packages/web-ui/src/components/ProfileConnectPanel.tsx)。首次操作漏填主机，代理尝试连接该默认地址并超时，该轮服务已关闭，临时密钥已失效。此后显式填写 HTTP 和 `127.0.0.1`，核对保存的配置，浏览器只允许测试页面和自带代理，并检查代理请求中的目标、协议和端口。以下结果只统计修正设置后的运行。

两条 HTTP 请求经本机代理访问 `panel.test`，测试 DNS 回答 `127.0.0.1`，路由只允许回环网段。源站对一条请求回复 4,096 字节正文，另一条保持未结束。策略路径为 `Demo → Local → DIRECT`。

最初两条请求的上下行都显示为 0 B，日期、策略和耗时为空。根据[前端字段读取逻辑](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/packages/web-ui/src/format.ts)，[请求 API](../api/phase6.md) 为原记录追加五个显示字段。修改后重新构建 rurge，用相同的 Web 产物连续 4 轮验证。每轮 11 条不同的 GET 路径里 8 条成功、3 条可选路径返回 404，页面没有未捕获异常。以下数值为修复后第一轮记录。

| 页面 | 实测结果 |
| --- | --- |
| 最近请求 | `GET /finished` 的上传为 49 B，下载 4,219 B 显示为 4.12 KB，耗时 28 ms。时间、规则和末项策略 `DIRECT` 可见 |
| 活动连接 | 等待响应的 `GET /active` 显示时间、策略、47 B 上传、0 B 下载、1.58 秒耗时，测试结束后放行该响应 |
| DNS 与流量 | DNS 显示域名、回环地址与上游，流量按 `DIRECT` 显示 49 B 上传和 4.12 KB 下载。速率路径 404 时前端提示按轮询差值估算 |
| 策略与规则 | 看到了 `Local`、`Demo` 的成员和两条规则。回环规则命中 2 次。`policy_groups/select?group_name=Demo` 另经 HTTP 直查得到 `Local`，不计入页面调用数 |
| 设备、抓包会话和事件 | 前两项显示不支持该端点。事件返回 200，页面显示零条，当前没有实际事件源 |

## YASD 的脚本页面

[类型定义](https://github.com/geekdada/yasd/blob/v3.4.1/src/types/index.ts)中的脚本列表使用 `scripts` 及每项的 `name`、`type`、`path`。rurge 目前[逐项返回这些字段](../../crates/rurge-api/src/routes/misc.rs)。[执行组件](https://github.com/geekdada/yasd/blob/v3.4.1/src/components/ScriptExecutionProvider/ScriptExecutionProvider.tsx)按名运行时提交 `script_name`，编辑器提交 `script_text`、`mock_type: "cron"` 和可选的 `argument`。编辑器的等待时限用于客户端请求。

[M1](../api/phase6.md)已支持以上请求字段。组件读取 `exception` 和 `output`，在输出为空时有备用提示。rurge 成功仅返回执行状态，错误使用 HTTP 状态和固定错误码，接口不返回任意脚本结果或日志。

### 浏览器验证

使用[发布包 v3.4.1](https://github.com/geekdada/yasd/releases/tag/v3.4.1) 的 `build.tar.gz`，已核对 GitHub 发布页给出的 SHA-256，117 份文件均与发布包一致。临时静态服务器将同源的 `/v1/` 请求转发到专用 rurge 进程，页面通过表单输入测试密钥。只允许浏览器访问测试源站。未修改发布包。此项没有验证独立网站跨域直连，也没有将 Dashboard 嵌入二进制。

| 操作 | 实测结果 |
| --- | --- |
| 列表、按名运行 | 列表显示 cron 和 generic。按名执行 cron 返回 200，脚本内核对 `$trigger`、`$cronexp`、配置参数，`runs.done` 变成 1 |
| 编辑器模拟 | 输入参数后，脚本核对 `$argument` 和 `$trigger`，提交带对象的 `$done`。返回 200，界面给出成功且无日志的提示，响应中没有对象内容 |
| 异常、超时、恢复 | 抛出异常得到 422，设置 15 秒定时器等到默认执行上限得到 504。前端给出对应 HTTP 状态的通用错误提示，随后再次执行正常脚本返回 200 |

该版本首页还会请求 `/v1/environment`，目前返回 404。未逐页检查其他功能，不能据此推断所有字段与 Surge 一致。

## 剩余验收

1. 依据 Surge 实际输出继续对照请求和其他接口，特别是未覆盖的非 HTTP 会话、活动连接的进程与时间字段，以及 YASD 的请求详情。
2. 验证速率历史、抓包会话、设备管理和真实的事件记录。补齐环境信息接口后再检查 YASD 首页。
3. 待技术栈确定后核对内嵌版本的功能范围、中英文和分发清单，补做另外两个平台的浏览器验证。
