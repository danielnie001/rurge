# 阶段 6　控制面与工具，M1 手动执行脚本

依据 [PRD 第 7 节](../../requirements.md) 和阶段 5 的交接。M1 对应 FR-SCR-08、FR-SCR-04 的 HTTP 触发及 FR-SCR-09。现有 M5 工作区保持原状。项目所有者保留的核心版本 22、脚本版本 5.7.0 和构建号 5007000 不变。

## 阶段边界

先接通手动脚本，复用已有的脚本运行时。后续按依赖补齐面板、`$httpAPI`、模块管理和控制接口，再处理日志、指标、诊断、通知、CLI 与服务安装。Dashboard 按 PRD Q4 先调研第三方面板和许可，技术栈仍待决定。三平台验收与第三方面板兼容验证单独登记。M1 不改 Profile 语法、自动调度或桌面权限。

## M1 的约定

2026-12-29 对照 [HTTP API](https://manual.nssurge.com/tools/http-api.html)、[脚本 API](https://manual.nssurge.com/scripting/api.html)与[事件脚本](https://manual.nssurge.com/scripting/event.html)。

- `POST /v1/scripting/evaluate` 接受 `script_text`、可选 `mock_type`（缺省 cron）、可选 `timeout`（缺省 5 秒）。支持七种已知类型。使用固定的模拟输入，不向站点发起真实请求。空白文本、未知类型或超出 1 至 60 秒的模拟执行超时值返回 400。保留 API 现有请求体上限。脚本仍可显式调用已有的宿主 API。
- `POST /v1/scripting/cron/evaluate` 仅按 `script_name` 运行当前代里的 cron，与定时运行共用按名互斥。`POST /v1/rurge/scripting/run` 是 rurge 扩展，仅按名运行 event 或 generic，不广播。事件的 `$event.name` 为 `manually`，`data` 是空对象。
- 三条手动路径均设置 `$trigger="http-api"`。手册明确约定了文本评估，其余两条是本项目对 HTTP 手动触发的选择。普通触发不设置。模拟输入使用保留域名与空头部，cron 用固定表达式，event 与手动事件相同。按名执行保留配置、参数、来源权限、调试重读、缓存和已配超时。
- 模拟文本不拼接 Profile，不解析调用者提供的本地路径，不注册调度任务，权限用 `Reach::Nowhere`。使用空名隔离模拟脚本与不能空名的已配置脚本。脚本运行时、日志与存储沿用既有实现。API 密钥持有人有执行脚本的能力。
- 路由与其余控制面共用认证。每个引擎最多同时接收 16 个排队和运行中的手动任务，额度持有到任务结束。执行通过已有 Runner，排队计入超时，功能开关与停机照常生效。
- 手册未给成功响应样例。成功只回 `{"outcome":"done"}`，失败使用固定错误消息。错误区分输入、未找到、类型不符、禁用、在途、容量不足、超时、异常或不可用。接口不回显输入、脚本结果、日志或异常原文。用户脚本主动写出的日志仍属于原有脚本日志。

## 面板请求补充

根据 [YASD 编辑器的请求](../../reports/2026-12-29-phase6-dashboard-survey.md)，模拟入口另接收可选字符串 `argument`。它沿用配置脚本的保密字段和 `$argument` 安装逻辑，只绑定本次运行。具名执行继续使用声明里的参数。

## M1 补充　第三方面板请求列表

FR-OBS-02 与 PRD R5。未修改的 Kunkun 面板能连到回环服务，但把有流量的请求显示为零字节，缺少策略、日期和耗时。按[调研与浏览器记录](../../reports/2026-12-29-phase6-dashboard-survey.md)，给最近和活动请求共用的响应追加五个字段。保留原字段、顺序、计量和访问控制。只使用当前记录，避免第二次取样。

| 面板字段 | 映射 |
| --- | --- |
| `startDate` | `startedMs` 换算为 Unix 秒，保留小数 |
| `duration` | `elapsedMs`，单位为毫秒 |
| `inBytes`、`outBytes` | 分别取 `down`、`up`，沿用上游字节计数 |
| `policyName` | 策略路径的最后一项，空路径为 `null`，仍在 `policy` 返回完整路径 |

这一步只验证 Kunkun 只读工作流。速率历史、设备、事件源和 YASD 其它字段另行处理。

## 验证

在临时目录和回环监听器上，经带密钥的实际 HTTP 请求和 QuickJS 验证七种模拟输入、普通触发隔离、按名运行、计数、错误与脱敏、超时及复用。不启动外部服务，不接触用户的 Profile 或数据目录。
