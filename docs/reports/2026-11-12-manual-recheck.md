# 手册与发行说明重对报告：2026-11-12

| 项       | 内容 |
| -------- | ---- |
| 日期     | 2026-11-12 |
| 对应     | 阶段 5 总设计（[`docs/superpowers/specs/2026-11-12-phase5-scripting-modules-design.md`](../superpowers/specs/2026-11-12-phase5-scripting-modules-design.md)，下面写"总设计"）的调研；接着 2026-11-03 的重对报告（[`2026-11-03-manual-release-notes-recheck.md`](2026-11-03-manual-release-notes-recheck.md)，下面写"11-03 报告"）做，手册一半的做法照它与 10-28 的复查报告（[`2026-10-28-manual-6.11-recheck.md`](2026-10-28-manual-6.11-recheck.md)） |
| 结论     | **手册**：目录 89 页，比 11-03 多两页（`policies/vless.html`、`tools/http-capture.html`），没有页消失；65 页与 11-03 逐字节相同，22 页改了。新内容标到 iOS 6.0.0+ / Mac 6.12.0+（VLESS、Trust Tunnel 的 `client-random-auth-key`）：手册现在至少描述到 Surge Mac 6.12.0。**阶段 5 读的脚本九页**（`scripting/` 下八页与 `rules/script.html`）与 10-14 的基线逐字节相同；改了的页里与阶段 5 有关的是 `profile/module.html`（模块里的规则可以用 Profile 里已有的策略、`[MITM]` 里能改的键多了三个、`[WireGuard *]` 与 `[Tailscale *]` 整节替换、`[Ponte]` 与 `[DHCP]` 照 `[General]` 的办法改、行式节多了四个，第 2.1 节）与 `tools/http-api.html`（`GET /v1/modules` 的 `modules` 与新的 `GET /v1/modules/detail`，第 2.2 节）。**发行说明**：官方频道帖子 1823 ～ 1849（2026-11-03 ～ 2026-11-11）里与阶段 5 有关的 4 条（第 3 节）。与阶段 5 无关的改动列在第 5 节，去向各阶段与项目所有者 |

只读：取手册首页与 89 页的 HTML、算文本的摘要、读改过的 22 页与新的两页；取官方频道公开的网页两页。没有观察过 Surge 的行为。手册与发行说明的文字不进仓库：下面用中文转述，只在需要逐字对照的地方引一小句（带页面路径或帖子号）。

## 1. 做法

1. **手册**，照 11-03 报告第 1 节：取首页 `https://manual.nssurge.com/` 的目录，收集 `data-path`，去掉首页自己是 89 页；逐页取 HTML，经基线报告（[`2026-10-14-manual-baseline-recheck.md`](2026-10-14-manual-baseline-recheck.md)）附录 B 的脚本变成文本、算 SHA-256；拿已知的摘要比：基线报告附录 A，依次换上 10-28 报告第 2 节与 11-03 报告第 2 节的右栏。取于 2026-11-12（UTC 06 时）。65 页的摘要与比的值相同，也说明取文本的办法与前几轮逐字节一致。
2. **改了的 22 页**，与 11-03 取下的文本逐行比（那一轮的文本留在阶段 4 / M6 的工作区里，摘要与 11-03 报告第 2 节的右栏相同）；新的两页通读。
3. **发行说明**：官方频道（Telegram 的 SurgeTestFlight，公开可读）的网页 `https://t.me/s/SurgeTestFlight` 与它的上一页 `?before=1830`，帖子 1823 ～ 1849（2026-11-03 ～ 2026-11-11，UTC），正文逐字取下来、不是摘要；11-03 报告读到 1822。测试版（"Beta Updates"、`#TestFlight`）与正式版分开说；测试版的条目进了哪个正式版没有查。
4. **清单里阶段格含 5 的行**：按各节表格行的阶段格数出 67 行（1.5 节 12 行、8.1 节 20 行、8.2 节 16 行、8.3 节 7 行，另有 1.2、1.3、3.1 ～ 3.3、6.3、7.1、7.5、10.4 节的 12 行），逐行对着 11-12 的手册重读（第 6 节）。

## 2. 手册：11-03 之后改了的 22 页与新的 2 页

| 页 | 11-03（11-03 报告第 2 节的右栏，或更早的报告） | 2026-11-12 | 改了什么 |
| -- | -------------- | ---------- | -------- |
| `profile/format.html` | `f32154bad6145ff88edebebd50f0e9a9a846dd0a0a9281e0742ecdde3ada9527` | `faa085abb3adefe3c3a07e5c9c75d95d5263906b82f5d887337f9c72f3974a6d` | Enterprise profile 改名 Team profile（第 2.11 节） |
| `profile/module.html` | `fdc8be9856886d91640b464528776e07afbb211cceb927e510f1a93433186cb7` | `9b710f0bb1595e5ec649ba837063f09a44c7da8c344e8671e7751713e5e4de1d` | 模块：规则能用的策略、`[MITM]` 能改的键、`[Ponte]` / `[DHCP]`、`[WireGuard *]` / `[Tailscale *]` 整节替换、行式节多四个（第 2.1 节） |
| `profile/keystore.html` | `42452bf30c9ea49bed23e6392099c257c6fc2b5d38148b64326e7c671c744f94` | `723638faeee0118ecb4ee27464ccac1d36cc8f8e6647d3ce85f99e9eff79dee9` | p12 项给 `server-certificates` 用（第 2.4 节） |
| `profile/general.html` | `65d8bf36537b0ccfb10a310516471acf955bbaf35e2be60c27881b690ae48682` | `15f465326d56f7a0b6bdfffb3585192ca46ff8804b6cceac9628eed06dcd9b19` | `log-file-size-limit`；`block-quic` 与 `auto-quic-block` 无关（第 2.6 节） |
| `policies/overview.html` | `c8451de6a0e907c0132b091f3fbe5dd51ca4417044717d33648ad9361104c691` | `f5b12bedd46ae860ec7d561d63f0e0b5e891c65a969f38b40646260d7699676a` | 协议表多 VLESS（第 2.7 节） |
| `policies/parameters.html` | `d1db3cb4633df35a3d6dccf14d8df0dd2689eae443a07eecd0e46322812d753a` | `49d046f35c3ef6e9b3c83f3fea45b3db775b3694bcc0aabeaf29899ef029fd7d` | `block-quic = adaptive` 的判法（第 2.5 节） |
| `policies/tls.html` | `a12a60824e0f4efd2a6612048d271cd45450650198b4d967ce80d41d855195bc` | `b8c51af1c4078410cf3df4874fa684b9c566d45fee643041bde4d8de9647d2e3` | 共同的 TLS 参数也给 VLESS（第 2.7 节） |
| `policies/udp.html` | `6a66596cecd943d2ce13bb2e3f31de8d36f29818856feb3d08879cf8afd353fc` | `05c9ed5eaa5cb599f376859544636c5ce894cd42f578057ff3d94bf4346aa742` | UDP 中继表多 VLESS（XUDP）（第 2.7 节） |
| `policies/trust-tunnel.html` | `065c9085bf9854eac11e44c2ed11d0bdaf1ac5058971f6c7e3ce871eed77bd5a` | `36b0e694072c353e08bccb3ed683d91bc52aa2224603645890131ac0f0b2d239` | `client-random-auth-key`（第 2.8 节） |
| `policies/wireguard.html` | `a4d7b8422182e17c44c04f9ae68005ad236fc8ea35c9c4cf79a69eab3cd6a03a` | `10192b70ef1f543ddfeb45cf583409530cbba9440ae829b2c904d9921ef5d09e` | 到 `self-ip` 的连接交给本机（第 2.8 节） |
| `policies/tailscale.html` | `d29321ab628a7dcc985fd934b499392235cc28556a0e36e10f3fb497cebc8931` | `c554cb0271e1c282c91191d514ad79673c5da3698e38fa79f4b9b9929cea37f9` | 到自己 tailnet 地址的连接交给本机；自动路由多本节点地址（第 2.8 节） |
| `policy-groups/url-test.html` | `8cf3a350a461c1954c524c8492242d33b7e919b70c4c20f57f7dbb25a190d207` | `bd9d1aff696cc1b70690876a4bf209c61f4b442e39f3011862030a900da16128` | 指到 Temporary Avoidance 的一句（第 2.9 节） |
| `policy-groups/fallback.html` | `6a8e52f049a262ad20a2701bf5ff007ab2ea44d4b96cd1efe0d634ba6dfae8b6` | `2a06688e70d1677f194eb314f8f06b863b319d51c07de114458e160b85710788` | 同上 |
| `policy-groups/load-balance.html` | `e9c69f380c647469e3483b5bc0171a354e21f286e8b1744208df6e228f1b91c7` | `40b4caec1b450153e8682c11b695f8f136036fb29ca972c77b3234af109e3f43` | 同上 |
| `policy-groups/smart.html` | `7a980899b9d528ce2e3ec7d10c7f41ab69ee1833e3d0f55eea7c284fc1708ae3` | `aec9fd59280d6e44bf6e8fa1dcc94ebcc93e41a1223bb17c9b7b809bed04d8e9` | 同上 |
| `policy-groups/parameters.html` | `a4a2d85a529c06ff772991d073893d9776d81c9d441ca6eedda69f38e33a805c` | `1811ec85213f39f0d29fc60aa416a78bf3a8c248627e054d8673c170877cfee7` | 新的一节 Temporary Avoidance（第 2.9 节） |
| `http/mitm.html` | `14e658b0a38bc57c3120f296965d2f009c0f3f7c5107bf160ee076476b465c10` | `e8ee6d935bd5083d5de2e252588d651bae72403421010c9cb4c510d5eff3c6b2` | `server-certificates`；`auto-quic-block` 不看 `block-quic`（第 2.4 节） |
| `http/body-rewrite.html` | `09c870e40039684dbf442f88d8da59d4abe714b22be24f3aae220b4eb47b2335` | `1e03b022741edcbb63ce47edfd8bf5b2e0421599a3f29269dbb8b754069a6142` | jq 的行写在 `[Body Rewrite]` 里（只改说法，第 2.11 节） |
| `features/ponte.html` | `4a2d9c2edf49b9093c4b816b18d0f8e531365bde2d5563f2927b693c74772b8f` | `da1807d22c3df4a18efabb88e4af773f528b452f300c4ae08abfbf1bba2abfdf` | Remote Dashboard 的叫法（第 2.11 节） |
| `tools/dashboard.html` | `df8f143e8b8f611cd8a201d0699fd06ce7e5a4e3763c579f828b1e9c1f515d2a` | `16907f91fb10c50f44aa0caa38e1d85702d531791839b4f2f40b361ef9dd2da4` | Remote Dashboard 的叫法；Traffic Statistics（第 2.11 节） |
| `tools/cli.html` | `2f761081bd58f46a036bb90478b122d69909a0d8192b7f62b1218c8402b03be2` | `08ff11327a084fb577cd834facb0adb153613f3ab68f1961355e4734f5f9c6b5` | `module list` / `module show`、规则的来处、新命令、HTTP Capture 一节（第 2.3 节） |
| `tools/http-api.html` | `b804c1a359940189daed0c37caf623ec0469d596456cfa15b8b58296315b43b5` | `f8c4fa23453b351a742920e5dd3ef75c125243050b06c555e8f93350e82b7e9c` | `/v1/modules` 的 `modules` 与 `detail`、抓包会话、`profiles/current` 的脱敏、`policies/avoided`（第 2.2 节） |
| `policies/vless.html` | （新页） | `6fe7dc60881299bb35e975904eb7eb75f11be4ee048e0d36092a43ebf70a5584` | VLESS（第 2.7 节） |
| `tools/http-capture.html` | （新页） | `6b826816da0b73217c34c6d9872a5f4f4e9adfeb7e28a04e4dd2d5316dea4338` | HTTP Capture Automation（第 2.10 节） |

### 2.1 `profile/module.html`：模块（与阶段 5 有关）

五处改了意思：

- **规则能用的策略**：原文"Rule lines … are restricted to internal policies"、"The rules in a module can only use internal policies: DIRECT, REJECT, and REJECT-TINYGIF"改成：模块里的规则可以用内置策略与 Profile 里定义的任何策略、策略组；模块不能定义新策略，规则写了 Profile 里没有的策略，Surge 报未知策略；要分享的模块可以用参数让用户选策略（例子是 `#!arguments=policy:DIRECT` 与 `DOMAIN-SUFFIX,example.com,{{{policy}}}`）。
- **`[MITM]` 里能改的键**：原来只有 `hostname` 与 `skip-server-cert-verify`，现在是 `hostname`、`client-source-address`、`skip-server-cert-verify`、`tcp-connection`、`h2` 五个。其中 `tcp-connection` 在 `http/mitm.html` 上没有（那一页的键是 `hostname`、`hostname-disabled`、`ca-p12`、`ca-passphrase`、`ca-keystore-name`、`server-certificates`、`skip-server-cert-verify`、`h2`、`client-source-address`、`auto-quic-block`），清单 7.2 节 L589 与 `CLAUDE.md`「事实来源」把它记成"`[MITM]` 没有这个键"：手册两页前后不一致。
- **新的一项 `[Ponte]` 与 `[DHCP]`**：照 `[General]` 的办法覆盖或追加。
- **`[WireGuard *]` 改成整节替换，并多了 `[Tailscale *]`**：原文"Modules can override or append keys inside those sections just like the main profile"改成：模块可以给一个名字以 `WireGuard` 或 `Tailscale` 开头的节，它整节替换 Profile 里同名的节。
- **行式节多了四个**：新行插在原内容最前的节，原来是 Rule、Script、URL Rewrite、Header Rewrite、Host、IP Rewrite，现在多了 Body Rewrite、Map Local、SSID Setting、Panel。

模块的其余部分（三类来源、模块的设置高于 Profile、不能改 `[Proxy]` 与 `[Proxy Group]`、不能改 MITM 的 CA、`%APPEND%` / `%INSERT%`、`[MTProto]` 与 `[Snell Server]` 整节替换、`[Ruleset *]` 并进同名的集合、六个元数据指令、参数表与 `{{{名字}}}`、`#!requirement=`）与 11-03 相同。

### 2.2 `tools/http-api.html`

- **模块**（与阶段 5 有关，iOS 6.0.0+ Mac 6.11.0+）：`GET /v1/modules` 的应答在 `enabled`、`available` 之外多了 `modules`，每项有 `name`、`enabled`、`type`（`internal`、`local` 或 `installed`）、`path`、`description`、`category`、`header`（模块头里每个 `#!key=value`，键小写，包括 Surge 不解释的 `author`、`homepage`、`version`）、`arguments`（只有声明了的参数名，从不给值）、`updated-at`（模块文件的修改时间，1970 年起的秒数，内部模块是 `null`）、`sections`（带着存下的参数值载入模块之后每节的非注释行数；载不了时改给 `load-error`）。新的 `GET /v1/modules/detail?name=…` 给一个模块的这些字段再加 `text`（模块文件的原文），没有这个名字答 404。
- **抓包会话**（Saved Capture Sessions，iOS 6.0.0+ Mac 6.11.0+）：`GET /v1/capture/sessions`（存在磁盘上的会话，新的在前，`include_size=true` 量每个会话的大小）、`GET /v1/capture/sessions/requests`（一个会话里的请求，格式同 `/v1/requests/recent` 加一个 `key`；`limit` 缺省 100、至多 500；`filter`）、`GET /v1/capture/sessions/data`（一个请求或应答的正文，base64，`length` 缺省 512 KB、至多 1 MB，正文照传输时的样子存、带 `Content-Encoding` 的仍是压缩的）；错误答 400 与 `error` 字段。`/v1/features/capture` 一句改成指到新页 HTTP Capture Automation（第 2.10 节）。
- **`GET /v1/profiles/current?sensitive=0` 的脱敏**写出了细则：`[Proxy]` 的服务器与端口变成 `masked, 1234`，用户名、密码、PSK、token、UUID 等各协议的秘密变成 `<masked>`；`[Proxy Group]` 远程的 `policy-path` 变成 `https://masked/`；`[General]` 里 `http-api` 与 `external-controller-access` 的密钥、`http-listen` 与 `socks5-listen` 的凭据、`wifi-access-http-auth` 的值变成 `<masked>`，监听的地址与端口保留（iOS 6.0.0+ Mac 6.11.0+）；`[MITM]` 的 `ca-p12` 与 `ca-passphrase` 变成 `-`；`[Keystore]` 每项的 `base64` 与 `password` 变成 `-`；`[WireGuard *]`、`[Tailscale *]`、`[Snell Server]`、`[MTProto]` 的私钥、预共享密钥、auth key、PSK 与 secret 遮住；其余（规则、MITM 的主机名、DNS 服务器）原样。
- **`GET/POST /v1/policies/avoided`**（Temporary Avoidance，iOS 6.0.0+ Mac 6.11.0+，第 2.9 节）：列出、标记或取消标记、`{"clear": true}` 全部取消；没有的策略答 400。
- MCP 的工具多了"saved HTTP Capture sessions"；新的一节 Shortcuts（iOS 专有）。

### 2.3 `tools/cli.html`

- **`module list` 与新的 `module show <名字>`**（与阶段 5 有关，iOS 6.0.0+ Mac 6.11.0+，新的一节 Module Details）：`module list` 给每个模块的状态与类型（`internal` / `local` / `installed`）、模块头声明了 `#!version` 时的版本、文件的修改时间、每节加了几行（带存下的参数值载入来数，载不了就显示原因）；`module show` 再给全部 `#!` 头字段、参数名与模块原文，参数值从不显示。另有一句："Surge does not check whether the remote copy of an installed module has changed; updating modules remains an action in the app."
- **`rule match` / `rule explain` 报命中的规则写在哪里**（iOS 6.0.0+ Mac 6.11.0+）：Profile 的文件与行，或加它的模块；命中的是 `RULE-SET` 或 `DOMAIN-SET` 时再报集合里命中的那一条（按内容，不按行号），嵌套的从最里面往外列。与阶段 5 有关的一半是：模块叠加之后，每一行要还知道自己从哪里来（总设计第 5 节）。
- 新命令（都是 iOS 6.0.0+ Mac 6.11.0+）：`policy-avoid`、`capture-session`、`dump traffic-stat-breakdown`、`dump traffic-stat-records`、`dump traffic-stat-hourly`、`dump dns-lookup-times`、`dump policy-usage`；Capture Filters 一节并进新的 HTTP Capture 一节；新的一节 Shortcuts（iOS）。原来列成一串的诊断命令改成一张表，内容不变。

### 2.4 `http/mitm.html`、`profile/keystore.html`

- **新参数 `server-certificates`**（iOS 6.0.0+ Mac 6.11.0+）：对指定的主机出示自己的证书，而不是 CA 当场签的。写法 `主机名:Keystore 项名`，逗号分隔；Keystore 项必须是 p12、带私钥，中间证书放进 p12、Surge 按正确的次序发给客户端，没有密码的 p12 要显式写 `type=p12`；主机名支持 `*` 与 `?`、比的是 SNI、不带端口；按次序第一个命中的生效，那张证书载不了就告警并退回 CA 签的；它只选证书，解不解密仍由 `hostname` 定；Surge 的通配里 `*` 也匹配点，而证书的通配只盖一层，出示了盖不住的证书客户端会拒绝、Surge 告警；开 MITM 仍要 CA。`profile/keystore.html` 多一节指到它。
- **`auto-quic-block`** 多一句：它是 App 里 MITM 设置的 Automatically Block QUIC 开关，只管到 MITM 主机名的 QUIC，**即使 `block-quic = always-allow` 也生效**；不论 MITM 都要阻断 QUIC 用 `[General]` 或策略的 `block-quic`。rurge 的阶段 4 / M5a 就是这样做的（`crates/rurge-engine/src/udp.rs` 里阻断 `auto-quic-block` 那一处的注释与 M5-D13：在规则自己的 `REJECT` 之后、`block-quic` 之前，`always-allow` 不放过它），新句子与它一致。

### 2.5 `policies/parameters.html`：`block-quic = adaptive` 的判法改了

阶段 3 / M5 照旧文做的（清单 4.3 节 L375）。旧文：阻断之后等同一主机名的 TCP，在第一个 QUIC 包与阻断之后 1 秒之间来了就判客户端能回落、照旧阻断，否则此后放行；开始接管流量的前 10 秒里即使没看到 TCP 也阻断、不记结果。新文：

- 阻断之后 **3 秒内**有到同一主机名的 TCP，判能回落、照旧阻断；即使一次 QUIC 重试已经放过去了也是这样，此后到这个主机名的 QUIC 再被阻断。
- **0.5 秒内没有 TCP**、而客户端在阻断之后 **3 秒内**用新的 QUIC 连接重试，判只会 QUIC：放过这次重试，此后放行。
- 都没有发生（例如客户端取消了请求）：不下结论，下一次再测。

"开始接管流量的前 10 秒"那一段删了。按主机名记结果（至多最近用过的 200 个）、`tether.edge.apple` 与 `mask.icloud.com` 一类的系统中继总是阻断，照旧。

### 2.6 `profile/general.html`

- 新键 **`log-file-size-limit`**（iOS 6.0.0+ Mac 6.11.0+，MB）：日志文件超过上限就停写，直到下次重启；没有设时 iOS 50 MB、Mac 200 MB，与日志级别无关；已经到了上限时改它要重启才生效。
- `block-quic` 多一句：与 MITM 的 `auto-quic-block` 无关（第 2.4 节）。
- `external-controller-access` 的说明换了 iOS 一侧的叫法（Remote Dashboard）。

### 2.7 VLESS：新页 `policies/vless.html` 与 `policies/overview.html`、`policies/tls.html`、`policies/udp.html`

新协议 `vless`（iOS 6.0.0+ **Mac 6.12.0+**）：`名字 = vless, 主机, 端口, username=<用户 ID>[, …]`；传输与安全的组合是 RAW（TCP）配 none / TLS / REALITY、WebSocket 配 none / TLS、gRPC 配 TLS / REALITY，Vision flow 只在 RAW 配 TLS 或 REALITY 时；参数 `username`、`flow`、`reality-public-key`、`reality-short-id`、`encryption`、`tls`、`ws`、`grpc`、`grpc-service-name`、`grpc-mode`、`grpc-authority`；UDP 中继不要额外参数、以 XUDP 发（一条 VLESS 连接载到任意目的地的数据报）；`vless://` 分享链接的映射；不支持 XHTTP、HTTPUpgrade、mKCP 传输与 VLESS Encryption。`tls=true` 的 VLESS 用共同的 TLS 参数（`policies/tls.html`），UDP 一表多一行（`policies/udp.html`），协议总表多一行（`policies/overview.html`）。

### 2.8 `policies/trust-tunnel.html`、`policies/wireguard.html`、`policies/tailscale.html`

- Trust Tunnel 新参数 **`client-random-auth-key`**（iOS 6.0.0+ Mac 6.12.0+）：十六进制的键，与服务端 `rules.toml` 里的 `client_random_auth_key` 规则对应；设了它，TLS 的 client random 由这个键与 SNI 导出、不再是随机字节，服务端凭它只收持有键的客户端；HTTP/2 与 HTTP/3 都行；导出要 SNI，服务器地址是 IP 时要设 `sni`，`sni=off` 拒绝。
- WireGuard：经这个策略到 `self-ip` 或 `self-ip-v6` 的连接交给本机的 `127.0.0.1` / `::1`，与 `allow-peer-access` 开没开无关；不自动加规则，只有规则或手动选择把它们送到这个策略时才这样（iOS 6.0.0+ Mac 6.11.0+）。
- Tailscale：从本机到自己的 tailnet 地址或 MagicDNS 名字的连接交给本机，与 `allow-peer-access` 无关；`auto-add-magic-dns-rule` 自动送到这个策略的，在 MagicDNS 后缀与各个可见对端的地址之外，多了本节点自己的 tailnet 地址（iOS 6.0.0+ Mac 6.11.0+）。

### 2.9 策略组：Temporary Avoidance

`policy-groups/parameters.html` 新的一节（iOS 6.0.0+ Mac 6.11.0+）；`url-test`、`fallback`、`load-balance`、`smart` 四页各加一句指到它。能把一个策略标成"避开"，四种自动组就绕开它：这是软标记，不是停用——它对这个策略出现的每个自动组都算，也盖住组级 `underlying-proxy` 造出的副本；自动组只有在别的成员都不可用时才用被避开的策略，`smart` 组最后才试它；`select` 与 `subnet` 组、临时覆盖、直接引用这个策略的规则与组不管这个标记；标记像临时覆盖一样在 Surge 重启时清掉。CLI `policy-avoid`、API `/v1/policies/avoided`（第 2.2、2.3 节）。

### 2.10 新页 `tools/http-capture.html`：HTTP Capture Automation

讲怎样只经 CLI、HTTP API 或 MCP 跑一个抓包会话、读它的结果。要点：最近的请求总在内存里（`in-memory` 过滤器管它）；抓包开着时会话**写到磁盘**（`on-disk` 过滤器管它），每次打开抓包起一个新会话、以开始时间命名，关掉或到了上限就结束，**缺省上限 3 分钟、100 个请求、50 MB**；带 `always-capture=<会话名>` 的规则不论抓包开没开都把命中的请求记进那个名字的会话；**开或关抓包会关掉所有已有的连接**，好让 App 重连、请求从头记下；之后七步与一张 CLI、API、MCP 的对照表。

### 2.11 只改了说法的

- `profile/format.html`：Enterprise profile 改名 Team profile（Surge Team only）。
- `http/body-rewrite.html`：说清 jq 的行也写在 `[Body Rewrite]` 一节里（示例加了节头），意思没变。
- `features/ponte.html`、`tools/dashboard.html`：iOS 一侧的叫法改成 Remote Dashboard；`tools/dashboard.html` 新的一节 Traffic Statistics（按策略、进程、网卡、设备、主机排流量，Mac 6.11.0+ 的 Breakdown）。

## 3. 发行说明：帖子 1823 ～ 1849（2026-11-03 ～ 2026-11-11，UTC）

27 个帖子，都是 iOS 6.0.0 的测试版（`#TestFlight` 与 RC1 ～ RC3）、Mac 的测试版说明（"Beta Updates"）与 Mac 6.11.0 正式发布的帖子。与阶段 5 有关的：

| 帖子 | 内容（转述） | 与阶段 5 |
| ---- | ------------ | -------- |
| 1824（Beta Updates） | 修了脚本 `max-size` 的弹窗显示"Default (1024 KB)"——Mac 的缺省是 10 MB；不在预设里的 `max-size` 在保存脚本时被重置成缺省 | 确认 Mac 上 `max-size` 的缺省 10 MB（手册 `scripting/overview.html`：iOS 1 MB / Mac 10 MB） |
| 1835、1842 | `module list` 给每个模块的类型、全部 `#!` 头字段、参数名、文件修改时间与带存下的参数载入之后每节的有效行数（或载入错误），新的 `module show`；`rule match` / `rule explain` 给命中规则的来处 | 同第 2.2、2.3 节 |
| 1837、1838 | 更新一个模块、或从同一个 URL 重新安装，**立刻重新下载它的脚本与规则集**；以前这些资源的新版本要等各自的更新间隔 | 手册没有写；总设计照它定模块更新的做法 |
| 1843 | 修了 HTTP/2 上没有正文的应答（304、204、HEAD 的应答）在应答脚本与 Body Rewrite 都匹配时处理不对；修了 WebView 引擎里 `$surge.retestGroup` 在没有策略列表返回时失败 | 前一条是阶段 5 要有的一条用例（总设计第 13 节）；后一条只关 WebView |

与阶段 5 无关的帖子里，Mac 6.11.0 正式发布（帖子 1840 前后）与 iOS 6.0.0 的 RC 说明的条目大多是 App 的界面（模块页的分类栏等），对 rurge 没有影响；与第 5 节的手册改动重合的（VLESS 与 REALITY 在 iOS 上不再要订阅、`policy-avoid` 等）不另列。

## 4. 交给阶段 5 总设计的

1. 模块页的五处改动（第 2.1 节）：总设计第 5 节照新文写叠加；清单 1.5 节 L113（可覆盖节）、L115（`[MITM]` 限制）、L116（`[Rule]` 限制）三行与新文不符，M1 改它们，另加 `[Ponte]` / `[DHCP]` 与 `[Tailscale *]` 的写法。`[MITM]` 的 `tcp-connection`：总设计照 `http/mitm.html` 的键表读（模块给它与 Profile 给它一样是未知的键），手册前后不一致这件事登记在清单。
2. `GET /v1/modules` 的 `modules`、`GET /v1/modules/detail`、`module list` / `module show` 的内容（第 2.2、2.3 节）：总设计第 5 节定阶段 5 做 API 的哪一半。
3. `rule match` / `rule explain` 的来处（第 2.3 节）：命令本身在阶段 6，阶段 5 的叠加给每一行留下来处。
4. 帖子 1837 / 1838：模块更新立刻重新下载它的脚本与规则集。
5. 帖子 1843：没有正文的 HTTP/2 应答同时命中应答脚本与 Body Rewrite 的用例。
6. 清单阶段格含 5 的行里，手册写得比清单细、阶段 5 的设计要照着写的十几处（第 6 节）。

## 5. 与阶段 5 无关的：去向各阶段与项目所有者

阶段 5 不做这些；列在这里，是让负责那一块的阶段（或项目所有者）知道手册变了。

| 改动 | 阶段 | rurge（`4281254`） | 去向 |
| ---- | ---- | ---------- | ---- |
| `block-quic = adaptive` 的新判法（第 2.5 节） | 3 | 照旧文做的（1 秒、前 10 秒总是阻断）；清单 L375 照旧文写 | 项目所有者：要不要改成新判法、什么时候改；改之前清单那一行照实写"照 10-28 的文本" |
| `server-certificates`（第 2.4 节） | 4 | 没有这个键：`[MITM]` 的未知键 `W0001` | 项目所有者：要不要做；清单 7.2 节加一行（键数从 9 变 10） |
| 抓包会话写到磁盘、缺省上限、开关抓包关掉已有连接、存盘会话的三个端点与 CLI（第 2.2、2.10 节） | 4 / 6 | 阶段 4 / M4a 的抓包只在内存里（M4 的裁定），命名会话与 `/v1/rurge/capture/…` 六个端点；开关抓包不关连接 | 项目所有者：存盘与关连接要不要做；清单 7.1、10.4 节照实登记差异 |
| VLESS（第 2.7 节） | 2 | 不认识的协议：`W0007` | 项目所有者：要不要做（REALITY、Vision、XUDP 都是新的） |
| Trust Tunnel 的 `client-random-auth-key`（第 2.8 节） | 2 | 未知参数 | 项目所有者 |
| WireGuard 的 `self-ip` 与 Tailscale 自己的地址交给本机（第 2.8 节） | 2 | 没有核对 rurge 的行为 | 项目所有者：先核对，再定要不要改 |
| Temporary Avoidance、`policy-avoid`、`/v1/policies/avoided`（第 2.9 节） | 2 / 6 | 没有 | 项目所有者 |
| `log-file-size-limit`（第 2.6 节） | 1 / 6 | 未知键；rurge 的日志文件是滚动的（`--log-file`） | 项目所有者 |
| `/v1/profiles/current?sensitive=0` 的脱敏细则（第 2.2 节） | 6 | 端点在阶段 6；`crates/rurge-config/src/redact.rs` 是"藏什么"的清单（CLAUDE.md「凭据」） | 阶段 6 的设计对照这份细则 |
| 新的 CLI 命令与 Shortcuts、MCP 的一句（第 2.2、2.3 节） | 6 / — | 没有 | 阶段 6 的设计；Shortcuts 是 iOS 专有 |

## 6. 清单里阶段格含 5 的 67 行

逐行对着 11-12 的手册读过。与手册不符的只有 1.5 节的三行（第 4 节第 1 条）。另有十几处手册写了、清单没有写（清单的行没有写错，只是没有写到），阶段 5 的设计要照手册写，M5 收尾时补进清单的备注：

1. `max-size` 超限的两种结局：请求正文超限，连接被终止（`scripting/overview.html`；`scripting/http-request.html` 说"rejected with an error"，`-1` 时请求正文仍有 32 MB 的硬上限）；应答正文超限，退回直通、这个请求跳过脚本、请求记录上加一条备注（`scripting/http-response.html`）。
2. `pattern` 编不过，这一行无效（`scripting/http-request.html`）。
3. 旧形式没有名字时，名字取 `script-path` 的最后一段（`scripting/overview.html`）。
4. `debug` 的"每次运行前从文件系统重读"只对本地路径（同上）。
5. `$done()` 与 `$done({})` 对 HTTP 脚本等价、原样继续，裸的 `$done()` 不中止（`scripting/api.html`、`scripting/http-request.html`）。
6. http-request 返回的 `headers` 与正文的帧不一致（例如错的 `Content-Length`）、帧有歧义时，Surge 拒绝这个请求（`scripting/http-request.html`）。
7. http-response 不带 `requires-body` 时一收到应答头就运行；`requires-body` 给的是解压之后的正文（`scripting/http-response.html`）。
8. 排队超过超时的窗口还没开始的会话，以超时结束（`scripting/overview.html` 的 Performance Constraints）。
9. 规则脚本缺失、或 `scripting` 关着，`SCRIPT` 规则视为不匹配（`scripting/rule.html`；清单 L255 只写了"脚本引擎就绪前视为不匹配"）。
10. `SCRIPT` 规则不支持 `pre-matching`（`rules/script.html`）。
11. `$httpClient` 的 `url` 必须是 HTTP(S)，有 `headers` 就覆盖全部已有的头，对象形式的 `body` 编成 JSON 并设 `Content-Type: application/json`（`scripting/api.html`；清单 8.2 节那一行列了选项，没有写这三条）。
12. `$persistentStore` 的键是不带路径分隔符的名字，`write` 成功时返回 true（同上）。
13. `$utils.ipasn` 拿不到时返回 null（同上）。
14. `event-name` 缺了的 event 脚本永不运行；`profile-reloaded` 不算引擎启动时的第一次载入；`notification` 事件即使那一类通知在设置里关掉了也收到，缺的字段省略（`scripting/event.html`、`scripting/overview.html`）。
15. `$trigger` 在正常的 HTTP、rule、dns、event 与 cron 定时触发时不设（`scripting/api.html`）。
16. cron 脚本不调 `$done()`，在 `timeout`（缺省 5 秒）之后以超时告警结束（`scripting/cron.html`）。

清单 L896（`GET /v1/scripting`、`POST /v1/scripting/evaluate`、`POST /v1/scripting/cron/evaluate` 一行）的阶段格写 5，需求文档 FR-SCR-08 把 mock 执行与按名运行 cron 脚本放在阶段 6：两处不一致，总设计第 2.2 节照需求文档定。

## 7. 这份报告不能说明的

- 没有观察过 Surge 的行为；手册与发行说明之外的事实（例如多个模块叠加的次序、模块里同一节出现两次怎么办）没有找到出处，由总设计第 2.3 节定。
- 发行说明只读了官方频道这两页上的帖子；测试版的条目进了哪个正式版没有查。
- 与阶段 5 无关的改动（第 5 节）只记了手册说了什么，没有逐条核对 rurge 的行为，`auto-quic-block` 一条除外（第 2.4 节）。
