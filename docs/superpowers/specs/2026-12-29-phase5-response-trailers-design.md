# 阶段 5 补遗　HTTP 脚本与应答尾部字段

承接 [M5 计划](../plans/2026-12-28-phase5-m5-acceptance-plan.md)延后第 2 行。对应 FR-SCR-03、FR-HTTP-09 和 FR-HTTP-11。保持核心版本 22 与脚本版本 5.7.0，不改变手动触发、存储或桌面界面。

## 行为

2026-12-29 对照 [Surge 请求脚本手册](https://manual.nssurge.com/scripting/http-request.html)、[应答脚本手册](https://manual.nssurge.com/scripting/http-response.html)及 [RFC 9110 §6.5.1](https://www.rfc-editor.org/rfc/rfc9110.html#section-6.5.1)。

- 请求脚本的直接应答支持 `response.trailers`，无需读请求正文。应答脚本仅在 `requires-body=true` 且确实收到可见尾部字段时提供 `$response.trailers`。空正文与没有尾部字段分别判断。
- 与头部共用大小写不敏感对象、Latin-1 字节和完整字段数组的转换。应答结果省略或给 `null` 沿用上游字段，换正文也保留。给对象或数组则替换，空对象或空数组清除。未要求正文时忽略写入，在请求记录加一条固定备注。原有中止、无效结果、超限和回退语义不变。
- 只给 HTTP/2 客户端发送尾部帧。HEAD、204、304 不发送。保持 HTTP/1.1 长度与连接复用语义。无脚本时 Body Rewrite 已经替换正文的路径沿用阶段 4 的处理。
- 统一过滤服务器和脚本的尾部字段。不把尾部并入头部。排除帧长度、逐跳、路由、认证、Cookie、请求条件、应答控制和内容格式等字段。最多保留 32 行，重复行也占额度。非法字段不发往客户端。脚本结果的容器和字段值类型沿用原有头部解析约束。
- 抓包开启时，在详情 `response.trailers` 中给出最终字段，沿用头部的脱敏、独立内存和计费方式。没有字段时省略该键。HTTP/1.1 即使不发尾部也可保留抓包数据。普通请求记录、调试输出和错误不增加原始值。HAR 格式和脚本发起请求的 `$httpClient` 接口保持原样。

## 分层与验证

沿用 `rurge-http` 的预读与流式转发，`rurge-engine` 做脚本结果和输入转换，`rurge-script` 负责 JS 头对象代理，`rurge-api` 只在原有抓包详情入口输出。只读头部的脚本不触发额外预读。只在抓包开启时保存额外副本。

用测试自建的回环服务、现有 MITM/HTTP/2 夹具和临时目录验证真实帧、JS 结果、连接结束与抓包。覆盖上游 chunked 与 HTTP/2、空正文、修改正文、显式删除、直接应答、非法字段、重复字段、字段上限、权限与脱敏边界。
