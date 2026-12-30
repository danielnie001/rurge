# 阶段 6 / M4　Prometheus 指标与速率历史设计

对应[阶段 6 的 FR-OBS-02、05](../../requirements.md)。以 [Surge HTTP API](https://manual.nssurge.com/tools/http-api.html) 的十个指标及流量方向为准。速率历史是 2026-10-28 基线之后的新接口，补齐[面板调研](../../reports/2026-12-29-phase6-dashboard-survey.md)记录的兼容缺口。保留现有兼容版本与 Q4 决定权。

## 接口

- `GET /v1/metrics` 接入外部 HTTP 和 HTTPS 的鉴权与封禁。成功响应按 [Prometheus 文本格式](https://prometheus.io/docs/instrumenting/exposition_formats/) 输出，错误沿用现有 JSON。密钥、URL、源地址、请求详情都不进入指标。仅转义并输出所需的策略名和网卡名。脚本的进程内 JSON 路由不增加权限。
- `GET /v1/traffic/speed` 返回当前上传与下载速率，以及由旧至新的最多 60 个样本。复用现有的每秒采样任务，抓取时不额外采样。保留 `GET /v1/traffic` 的既有字段和语义。

## 统计

- 构建标签复用脚本的兼容版本和构建号，系统使用编译目标。引擎以单调时钟计时。进程物理内存读取失败时给出未知值。DNS 缓存和有效封禁直接计数。鉴权层提供计数，脚本路由不接触密钥。
- 活动会话索引与已结束计数在同一临界区交接。每个策略和接口分别累计上传与下载，会话结束不重复计数。优先采用已成功绑定的出口网卡，缺失时根据连接地址族及会话开始时的网络快照判断，回环和无法判定的流量单独标识。只统计引擎会话的字节。重载时保留历史和计数。

## 验证范围

已有公开接口为验证入口。HTTP 集成测试核对鉴权、标签、实时会话、DNS、方向与速率。引擎测试用已知数字检查采样上限、接口选择、并发交接。回环临时守护进程配合真实 Prometheus 验证抓取，禁止使用系统代理或外网目标。不能用本机结果代替其他平台验证。

## 实施期订正

- 对照[面板的响应定义](https://github.com/kunkunsh/kunkun-ext-surge-dashboard/blob/5d879d9756294f5e23aed145748ddd1eea9c41c2/packages/contract/src/schemas.ts)，补充 `GET /v1/traffic` 的可选字段 `interface`。沿用 `connector` 的已结束会话口径，两个映射同时读取。接口原有字段与脚本可调用的路径保持不变。
- 版本映射移到引擎，供命令行、脚本和指标共用。进程内存由 [memory-stats 1.2.0](https://docs.rs/memory-stats/1.2.0/memory_stats/) 在阻塞线程池读取，避免文件系统读取占用网络任务的执行线程。
