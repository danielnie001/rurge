# 阶段 6 M6 脚本命令设计

2026-12-30，对应 [FR-OBS-04、FR-SCR-08](../../requirements.md) 和[兼容清单 10.3](../../surge-compatibility-matrix.md)。

## 从命令行查看和触发脚本

[Surge CLI 手册](https://manual.nssurge.com/tools/cli.html)约定 `script list` 列举已配置的脚本，`script run` 按名称运行 cron。rurge 用同名子命令连接正在运行的实例。沿用 `ControlArgs` 和 `control::client` 解析地址、密钥、托管配置和 HTTPS。命令只读配置来定位实例，脚本的选择、互斥和执行都由该实例负责。

| 命令 | 请求 | 成功结果 |
| --- | --- | --- |
| `rurge script list` | `GET /v1/scripting` | 按响应顺序，每行给出类型、脚本文本是否可用和名称。空列表显示 `No scripts configured.` |
| `rurge script run <NAME>` | `POST /v1/scripting/cron/evaluate`，正文只含 `script_name` | HTTP 200 且 `outcome` 为 `done`，打印 `done` |

名字保留空格和大小写。执行只发一次 POST。先查再运行会多一次请求，重载还可能使查询结果过时。即使遇到 404 或类型错误，也不试用[其他执行入口](../../api/phase6.md)。

## 输出与错误

两条命令都支持 `--json`。列表返回 `scripts` 数组的外层对象，每行保留 `name`、`type`、`available`、`timeout`、`runs` 和存在时的 `cronexp`。其中 `available` 只表示有可用的脚本文本。执行成功只返回 `{"outcome":"done"}`。CLI 先验证整个结果，再输出，避免在错误行之前写出一部分成功数据。文本转义控制字符，错误只给本地消息和可识别的状态，不转发服务端任意文本。

普通查询沿用 5 秒等待。脚本本身缺省就可运行 5 秒，配置还允许更长。执行命令沿用模块长请求的 60 秒等待预算，可用 `--wait-seconds` 改为其他正整数秒。这个参数只控制客户端。连接中断、超时或成功响应损坏都可能使结果无法确认，用户应核查再决定是否重试。服务端仍按原配置结束脚本。

完成退出 0。参数、连接配置或鉴权错误退出 2。其余失败退出 1，错误写入标准错误。沿用 [M1](2026-12-29-phase6-manual-scripts-design.md) 的状态码。日志读取、交互模式和其他诊断命令留给后续里程碑。
