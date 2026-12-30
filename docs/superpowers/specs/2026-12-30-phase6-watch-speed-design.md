# 阶段 6 M5 实时速率命令设计

对应[需求 FR-OBS-04、08](../../requirements.md)和[兼容性清单 10.3](../../surge-compatibility-matrix.md)。[Surge CLI 手册](https://manual.nssurge.com/tools/cli.html)的 `watch speed` 持续显示当前上传和下载速度。rurge 沿用现有控制命令的 HTTP API 连接方式。

## 命令和数据

`rurge watch speed` 每次输出一对非负整数的当前值。字段 `in` 是下载，`out` 是上传，单位为字节每秒。文本复用 `status` 的字节格式，例如 `in 4.0 KiB/s, out 256 B/s`。`--json` 每次输出一行 `{"in":4096,"out":256}`，方便脚本逐行处理。历史数组仍由 [M4 速率接口](../../api/phase6.md#metrics)提供。可用 `--count N` 让命令输出 N 行后退出，N 必须大于零。

## 取数与退出

- 复用 `ControlArgs`、`control::client` 和 `ApiClient`，和 `status` 共用本地配置、TLS 及远程密钥处理。
- 一种方案是每秒读取完整的 `/v1/traffic`，从 `total` 取当前速度。策略和网卡数量会改变这个响应的大小。选用较小的 `/v1/traffic/speed`，只在端点返回 404 时改读 `/v1/traffic` 的 `total.inCurrentSpeed` 和 `total.outCurrentSpeed`。本次命令后续沿用兼容接口。
- 首次立即读取，每秒最多发起一轮，串行请求。错过的周期不补发。按 Ctrl+C 可以中断等待和请求。消费者关闭输出管道时正常退出。
- 缺少连接配置、参数错误或 401、403 返回退出码 2。其他 HTTP 失败、网络失败和无效速率返回 1。首个错误结束本次命令，错误信息不回显密钥和远端正文。
