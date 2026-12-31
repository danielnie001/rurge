# 阶段 6 M8 出站模式与策略选择命令设计

2026-12-31，见 [FR-OBS-04、FR-RULE-09、FR-GRP-06](../../requirements.md)与[兼容清单 10.3](../../surge-compatibility-matrix.md)。[Surge CLI 手册](https://manual.nssurge.com/tools/cli.html)列出三条命令的用途。下文的参数形式和输出是 rurge 的约定。

## 操作运行中实例

- `mode` 读取当前出站模式，加 `rule`、`direct` 或 `proxy` 可切换。沿用引擎的 `Mode`。代理模式要求先配置全局策略。
- `global-policy` 读取全局策略，加策略名设置，`--clear` 表示清除。策略名可以是 `clear`。在代理模式下必须先切到其他模式才能清除。
- `policy-group list` 按组名排序，保留每组的成员顺序。`get <组名>` 读取当前成员。`select <组名> <成员>` 设置选择或临时覆盖。`clear <组名>` 清除自动组或 subnet 组的覆盖。手选组选择按配置持久化，不能用清除覆盖来重置。
- 沿用控制命令的配置文件、远端地址、密钥和 HTTPS 连接方式。选项放在具体命令后。空白名称在本地拒绝，只有显式清除才发送空策略。查询字符串中的组名做表单编码。

## 数据和职责

逐条命令各自创建客户端、构造请求、判断 HTTP 错误会重复处理写入结果未知等情况。将解析入口集中在 `cli::routing`。用类型区分只读查询与变更请求，让命令确定唯一的方法、路径、参数和成功响应。复用 `ControlArgs`、`control::client`、`control::block_on`。服务端继续负责校验、切换及状态保存。

每次调用只发一次 GET 或 POST。读取模式和全局策略用 `/v1/outbound` 和 `/v1/outbound/global`，读取组列表用 `/v1/policy_groups`，读写组选择用 `/v1/policy_groups/select`。修改返回成功只表明服务端接受了请求。连接中断等无法确认结果的情况提示先查询，不自动重试。

## 输出边界

文本模式显示模式、名称或每组一行的成员，转义控制字符。JSON 模式只输出声明的字段。查询分别返回 `mode`、`policy` 或 `groups`。组列表只保留组名和成员名，避免泄露无关字段。更改收到 HTTP 200 及空对象时输出 `ok` 或 `{"ok":true}`。不透传远端错误详情。无效参数、连接配置或鉴权错误退出 2，其他请求错误退出 1。
