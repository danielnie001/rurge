# 阶段 6 M10 运行时功能开关

2026-12-31，基于 `7d45d6b`。对应 [PRD 第 7 节](../../requirements.md) 阶段 6 的 FR-OBS-04，补齐 FR-IN-04 的运行时 CLI，沿用 FR-IN-06、FR-HTTP-13 和 FR-SCR-09 已有的开关。

## 使用方式

[Surge CLI 手册](https://manual.nssurge.com/tools/cli.html)列出了 `feature`。按[抓包自动化示例](https://manual.nssurge.com/tools/http-capture.html)的 `feature get capture` 和 `feature set capture on`，rurge 对现有六个 [HTTP API](https://manual.nssurge.com/tools/http-api.html) 开关提供以下两种操作。

| 命令 | 请求 | 文本 | 加 `--json` |
| --- | --- | --- | --- |
| `feature get <名称>` | GET | `on` 或 `off` | 只含布尔字段 `enabled` |
| `feature set <名称> on\|off` | POST 一次，正文只含布尔字段 `enabled` | `ok` | `{"ok":true}` |

六个名称是 `mitm`、`capture`、`rewrite`、`scripting`、`system-proxy`、`enhanced-mode`，后两项也接受 API 写法 `system_proxy`、`enhanced_mode`。名称与 on、off 不分大小写。抓包指 HTTP Capture。Packet Capture 和 Cellular Mode没有对应的开关，本轮不提供。连接与凭据沿用 [M9](../../api/phase6.md#control-password)。

## 数据与职责

| 方案 | 取舍 |
| --- | --- |
| 客户端读状态后按差异写入，并展示推测的最终值 | 暂停接管时，系统代理或增强模式的当前状态可能和期望状态不同。跳过一次看似重复的关闭操作可能使暂停结束后重新接管。 |
| 客户端直接发送明确的开或关（采用） | 命令分为查询和设置。仅设置携带目标状态。功能名在参数解析时限定为六个值，每个值映射一个固定路径，服务端负责应用和保存。 |

路径中使用下划线。`GET /v1/features/<名称>` 的 `enabled` 必须为布尔值。忽略额外字段，包括增强模式计数。POST 成功需要 HTTP 200 和空对象。它确认守护进程接受请求，不保证当前已接管。状态以再次查询为准。沿用公共客户端和错误处理，写请求结果未知时提示查询后再决定是否重试，不自动重发。不要输出原始错误正文或密钥。

## 验收边界

使用临时目录、回环 HTTP 和临时 CA 验证连接。系统代理与增强模式仅使用测试文件后端，验证切换、恢复以及查询实际状态。其他开关通过 API 读回并检查重启。禁止在开发机上更改系统代理、路由、DNS 或安装证书。保持服务端、配置语法、依赖和兼容版本不变。
