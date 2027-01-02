# rurge 需求文档（PRD）

| 项 | 内容 |
| --- | --- |
| 文档版本 | 0.1（草案） |
| 日期 | 2026-09-03 |
| 状态 | 待评审 |
| 参考基线 | Surge 官方手册 <https://manual.nssurge.com/>（2026-10-14 取的手册文本，对应 Surge Mac 6.10.0 / Surge iOS 5.23.0，2026-10-13 发布；怎样对的见[手册基线重对报告](reports/2026-10-14-manual-baseline-recheck.md)） |
| 附录 | [Surge 兼容性清单](surge-compatibility-matrix.md)：逐项列出每个 Surge 配置项、规则、参数、API 在 rurge 中的计划状态 |

## 目录

1. [项目概述](#1-项目概述)
2. [范围](#2-范围)
3. [总体架构需求](#3-总体架构需求)
4. [功能需求](#4-功能需求)
5. [非功能需求](#5-非功能需求)
6. [平台差异矩阵](#6-平台差异矩阵)
7. [分阶段路线图](#7-分阶段路线图)
8. [验收与测试策略](#8-验收与测试策略)
9. [风险与开放问题](#9-风险与开放问题)
10. [附录 A：参考资料](#附录-a参考资料)

---

## 1. 项目概述

### 1.1 背景

Surge 是 Apple 平台上功能最完整的网络代理与调试工具之一：规则引擎、十余种出站协议、增强模式（虚拟网卡接管）、HTTPS 解密与重写、JavaScript 脚本、模块系统、HTTP API 与 Dashboard。围绕它沉淀了大量社区资产：规则集、`.sgmodule` 模块、脚本、策略订阅、第三方面板。但 Surge 只有 macOS 与 iOS 版本，Windows 与 Linux 用户无法复用这些资产，也没有一个开源实现以 Surge 的配置格式和 API 为兼容目标。

### 1.2 产品定位

**rurge 是用 Rust 实现的跨平台 Surge 兼容核心。** 它的目标是逐步复刻 Surge 的全部功能，让 Surge 的配置文件、模块、脚本、订阅以及基于 HTTP API 的工具在 Windows、Linux 与 macOS 上原样可用。

它不是"另一个代理内核再加一个 Surge 格式转换器"，而是把 Surge 的配置格式与运行时语义作为一等公民：配置格式即 Surge 格式，脚本 API 即 Surge API，HTTP API 即 Surge HTTP API。

### 1.3 目标

| 编号 | 目标 | 衡量方式 |
| --- | --- | --- |
| G1 | 配置兼容：任何符合手册语法的 Surge 配置都能加载；已实现功能的行为与 Surge 一致 | 兼容性语料库零加载错误；差异全部登记在兼容性清单 |
| G2 | 生态复用：社区规则集、模块、脚本、订阅、面板无需修改即可使用 | 样本集运行通过率 |
| G3 | 核心优先：单二进制守护进程，无 GUI 也能使用全部功能 | 所有功能可由 CLI / API 驱动 |
| G4 | 跨平台一致：三个桌面平台功能差异最小化，剩余差异显式记录 | 平台差异矩阵（第 6 节） |
| G5 | 安全默认：默认只监听回环、API 强制密钥、UDP 不支持时默认拒绝、敏感信息脱敏 | 非功能需求 NFR-03 |

### 1.4 目标用户

- 已有 Surge 配置、希望在 Windows / Linux 上复用的用户；
- 需要"规则分流 + 抓包 + 重写 + 脚本"组合能力做网络调试的开发者；
- 在家庭网关或服务器上运行代理核心的用户（网关模式、DHCP、端口转发、内置服务器）；
- 用 HTTP API 集成自动化或监控（Prometheus）的运维用户。

### 1.5 设计原则

1. **兼容优先于创新**：先做到与 Surge 一致，再考虑扩展；扩展不得改变 Surge 语法的含义。
2. **解析但忽略，而非拒绝**：平台不适用或尚未实现的配置项，加载时记录日志而不是报错，保证同一份配置可在 Surge 与 rurge 之间共享。
3. **核心先行**：守护进程 + CLI + API 是产品本体，GUI 是后期的外壳。
4. **可观测**：每一次拒绝、失败、分流都能回溯到具体规则与策略。
5. **模块化**：按职责拆分 crate，每个 crate 有清晰的公共接口并可独立测试。
6. **安全默认**：所有对外监听默认关闭或限于回环，凭据不落日志。

### 1.6 术语表

| 术语 | 含义 |
| --- | --- |
| Profile / 配置 | Surge 的 `.conf` 配置文件，INI 风格，多个节 |
| 托管配置 | 以 `#!MANAGED-CONFIG` 开头、从 URL 自动更新的配置 |
| 模块 | `.sgmodule` 文件，叠加在配置之上并可独立开关的设置片段 |
| 策略 | 出站方式：内置策略（DIRECT / REJECT 系）、代理策略（`[Proxy]`）、策略组 |
| 策略组 | 把多个策略封装成一个名字，按手动 / 延迟 / 可用性 / 负载 / 智能 / 网络环境选择 |
| 规则 | `[Rule]` 中的一行 `TYPE,VALUE,POLICY[,params]`，自上而下首个命中 |
| 规则集 / 域名集 | 外部或内联的规则列表 / 域名列表 |
| 出站模式 | `direct`（全部直连）/ `proxy`（全局代理）/ `rule`（按规则） |
| 增强模式 / VIF / TUN | 创建虚拟网卡并作为默认路由接管全部 IP 流量 |
| fake-IP | 增强模式下 DNS 应答器立即返回的 `198.18.0.0/15` 虚拟地址，连接到达时反查域名 |
| HTTP 引擎 | 把 TCP 流按 HTTP 消息解析的组件，是抓包、重写、脚本的前提 |
| MITM | 用本地 CA 对指定主机名做 HTTPS 解密 |
| 重写 | URL Rewrite / Header Rewrite / Body Rewrite / Map Local 的统称 |
| 脚本 | `[Script]` 声明的 JavaScript，七种类型 |
| Host List | Surge 的一种参数类型：带排除、通配与端口语义的主机列表 |
| 子网表达式 | `SSID:` `BSSID:` `ROUTER:` `TYPE:` `MCCMNC:` 形式的当前网络描述 |
| 预匹配（pre-matching） | 带 `pre-matching` 标记的 REJECT 规则在 DNS 与 TCP 握手阶段提前执行 |
| 链式代理 | `underlying-proxy`：先连接底层策略，再经它连接目标代理 |
| Keystore | `[Keystore]` 节，存放 p12 证书与 OpenSSH 私钥 |
| Logbook | 持久化的事件记录（配置重载、网络切换、脚本运行等） |
| 兼容性清单 | 本文档附录，逐项标注 Surge 特性在 rurge 中的状态 |

---

## 2. 范围

### 2.1 目标平台

| 平台 | 版本 | 架构 | 说明 |
| --- | --- | --- | --- |
| Windows | 10 及以上 | x86_64、aarch64 | 增强模式需要管理员权限（Wintun 驱动） |
| Linux | 主流发行版（glibc）；musl 静态构建为次要目标 | x86_64、aarch64 | 增强模式需要 root（容器里还要 `CAP_NET_ADMIN`） |
| macOS | 12 及以上 | arm64、x86_64 | 增强模式需要 root（utun） |

### 2.2 产品形态

| 形态 | 说明 | 阶段 |
| --- | --- | --- |
| `rurge` 二进制 | 同时是守护进程与命令行客户端：`run` / `check` 本地执行，其余子命令通过 HTTP API 控制运行中的实例 | 1 起 |
| HTTP API | 与 Surge HTTP API 路径、方法、字段一致 | 1 骨架，6 完整 |
| Web Dashboard | 内嵌于二进制，由 API 端口提供 | 6 |
| 系统服务 | systemd / launchd / Windows 服务安装与自启 | 1 基础，6 完整 |
| 桌面 GUI | 独立进程，通过 API 控制核心；托盘、策略切换、请求查看、配置编辑 | 8 |

### 2.3 范围内

- Surge 配置格式全部语法、`[General]` 全部选项、模块、托管配置、Requirement 表达式、Keystore；
- 入站：HTTP / SOCKS5 代理、局域网共享、系统代理设置、增强模式、端口转发、内置 Snell / MTProto 服务器；
- 出站：手册列出的全部协议类型（Tailscale 除外，见非目标）与全部参数；
- 策略组六种类型、策略引入与订阅；
- 规则系统 29 种规则类型与 10 个参数、规则集、GeoIP / ASN；
- DNS：内部客户端、加密 DNS、本地映射、fake-IP 应答器；
- HTTP 处理：HTTP 引擎、MITM、四种重写、Map Local、抓包；
- 脚本：七种脚本类型与完整 JavaScript API；
- 信息面板、Logbook、通知、HTTP API、Prometheus 指标、CLI；
- 网关模式、DHCP 服务器、设备管理（Linux / macOS 优先）。

### 2.4 非目标

| 非目标 | 原因 | 处理 |
| --- | --- | --- |
| iOS / tvOS 版本 | 需要 Swift、Xcode 与 Network Extension，无法在 Windows 开发 | iOS 专属配置项解析后忽略 |
| Surge Ponte | 依赖 iCloud 账号体系与专有协议 | `[Ponte]` 节忽略；文档给出 WireGuard 替代方案 |
| Apple 专属界面：菜单栏、小组件、快捷指令、Surge Dashboard 原生应用 | 平台专属 | 功能通过 API / CLI / Web Dashboard 提供 |
| Surge Dashboard 的原生控制协议（`external-controller-access`） | 专有协议 | 远程控制统一走 HTTP API |
| 企业配置、许可证相关 URL Scheme | 商业功能 | 忽略 |
| Tailscale 策略（原生支持） | 需嵌入 Tailscale 客户端（控制面协议、DERP、MagicDNS）；评估见[可行性报告](reports/2026-10-08-phase2-feasibility-snell-v6-quic-tailscale.md)第 3 节 | 已评估（阶段 2，FR-OUT-15）：现在不做原生支持——官方的 Rust 库仍是预览版，原生自研的规模相当于或超过整个 QUIC 族——，报告 3.4 列出的条件具备时复评。眼下的接入办法是让本机的 tailscaled 开 SOCKS5，以 `socks5` 或 `external` 策略经它进入 tailnet（报告 3.3 给出写法，未实测，列在阶段 2 的手工验收清单里）。`tailscale` 策略行与 `[Tailscale <名>]` 节解析通过，策略按 REJECT 处理并告警 `W0007`（告警文本指出上面的写法） |
| Metered Network Mode（按应用限制联网） | Surge Mac 专属 UI 功能 | 远期评估 |
| Snell v6 与 v5 的 QUIC Proxy Mode | 协议细节未公开 | 已评估（阶段 2，FR-OUT-15，[可行性报告](reports/2026-10-08-phase2-feasibility-snell-v6-quic-tailscale.md)第 1、2 节）：v6 技术上可行，但阶段 2 不实现——协议仍是测试版、没有规范，可依据的只有一份逆向所得的实现，要等正式版，并须项目所有者先对"照逆向所得实现"表态；`version=6` 的行按 REJECT 处理并告警 `W0007`。v5 的 QUIC Proxy Mode 不做（Surge 在 v6 已取消），有明确的用户需求时再评估。Snell v1 ～ v5 在范围内（v4 / v5 阶段 2 M6b 已实现 TCP 与 UDP over TCP；v1 ～ v3 阶段 2 M8b 已实现，UDP 自 v3 起）；Hysteria 2 的 Salamander 与 Gecko 混淆也在范围内（阶段 2 M7a 已实现；Gecko 照 Hysteria 官网的公开规范，与 Surge 的 `gecko-password` 是否同一算法未证实，在手工验收里核对，阶段 2 M7-D11） |

### 2.5 与 Surge 的关系

- rurge 是独立的开源项目，与 Surge 的开发者 NSSurge 没有任何关系；"Surge" 是其所有者的商标，本项目仅用于描述兼容性。
- rurge 不包含、不分发 Surge 的代码、二进制或资源文件；兼容性实现基于公开手册与公开协议规范。对于非公开协议（如 Snell），只依据社区已知的实现。
- 内置规则集 `SYSTEM` / `LAN` 的内容按手册当前清单实现，并在文档中注明来源。

---

## 3. 总体架构需求

### 3.1 逻辑架构

```mermaid
flowchart LR
    subgraph inbound[入站]
        HTTP[HTTP 代理]
        SOCKS[SOCKS5]
        TUN[增强模式 TUN]
        PF[端口转发]
        SRV[内置服务器<br/>Snell / MTProto]
    end
    subgraph core[核心流水线]
        SNIFF[协议嗅探<br/>SNI / Host / QUIC / STUN]
        PRE[预匹配]
        RULE[规则引擎]
        DNS[DNS 子系统<br/>客户端 / 加密 DNS / Host / fake-IP]
        POL[策略解析<br/>组 / 链式 / 别名]
        OUT[出站协议]
        HENG[HTTP 引擎<br/>MITM / 重写 / Map Local / 抓包]
        SCR[脚本引擎]
    end
    subgraph cross[横切]
        CFG[配置系统<br/>解析 / 校验 / 模块叠加 / 托管更新 / 外部资源]
        OBS[观测<br/>日志 / 请求记录 / 流量 / Logbook / 指标 / 通知]
        CTL[控制面<br/>HTTP API / CLI / Dashboard]
        PLAT[平台适配<br/>TUN 驱动 / 系统代理 / 进程识别 / 网络环境 / 通知 / 服务]
    end
    inbound --> SNIFF --> PRE --> RULE --> POL --> OUT
    RULE <--> DNS
    SNIFF --> HENG --> SCR
    HENG --> RULE
    CFG --> core
    core --> OBS
    CTL --> core
    PLAT --> inbound
    PLAT --> OUT
```

### 3.2 模块划分

按职责拆分为 Cargo workspace 中的多个 crate。以下是建议划分，阶段 1 的设计文档可调整命名，但必须保持"每个 crate 一个清晰职责、可独立测试"的原则。

| crate | 职责 | 主要依赖 |
| --- | --- | --- |
| `rurge-config` | 配置解析与校验、`#!include`、模块叠加、托管配置、Requirement 表达式、外部资源管理、运行时状态持久化 | 无内部依赖 |
| `rurge-rules` | 规则类型与匹配、规则集 / 域名集索引、逻辑规则、GeoIP / ASN 查询、临时规则、命中计数 | `rurge-config` |
| `rurge-dns` | 内部 DNS 客户端、加密 DNS、`[Host]` 映射、缓存、fake-IP 池与应答器 | `rurge-config` |
| `rurge-policy` | 策略模型、策略组算法、连通性测试、策略引入与订阅、选择持久化 | `rurge-config` `rurge-proto` |
| `rurge-proto` | 出站抽象（`Outbound` / `Dialer` / `Datagram`）、DIRECT / REJECT、传输层（TLS / Shadow TLS / WebSocket / obfs / HTTP/2 连接池）、TCP 与 TLS 上的流式协议、UDP 中继、链式代理、网卡绑定 | `rurge-net` |
| `rurge-proto-quic` | QUIC 族出站协议（TUIC、Hysteria 2、MASQUE、Trust Tunnel 的 HTTP/3 模式）（阶段 2 设计文档 D4） | `rurge-proto` |
| `rurge-proto-ssh` | SSH 出站 | `rurge-proto` |
| `rurge-proto-wireguard` | WireGuard 出站与其用户态协议栈 | `rurge-proto` |
| `rurge-net` | 内部 HTTP 客户端、连接器抽象、外部资源管理器（下载 / 缓存 / 更新间隔 / 文件监视） | `rurge-config` |
| `rurge-inbound` | HTTP / SOCKS5 监听、端口转发、内置 Snell / MTProto 服务器、局域网访问限制 | `rurge-config` |
| `rurge-tun` | 用户态 TCP/IP 栈、包的去向、UDP 会话表、ICMP 转发、DNS 应答器（fake-IP）、`[IP Rewrite]`、网关模式、DHCP 服务器；平台无关，虚拟网卡设备与路由、系统 DNS 的设置在 `rurge-platform`（阶段 3 设计第 4 节） | `rurge-inbound` `rurge-dns` |
| `rurge-http` | HTTP 引擎、MITM 与 CA 管理、URL / Header / Body 重写、Map Local、抓包；请求记录仍在 `rurge-engine`，规则、策略与拨号经 `rurge-engine` 实现的 trait 进来（阶段 4 设计第 4 节） | `rurge-config` `rurge-net` `rurge-inbound` `rurge-proto` |
| `rurge-script` | JavaScript 引擎封装、Surge API 绑定、脚本调度与限制、cron、persistentStore；要拨号、查 GeoIP、读网络、切策略组与开关、发通知的全局 API 经它定义的宿主 trait 由 `rurge-engine` 实现，HTTP、规则与 DNS 经各自的 trait 由 `rurge-engine` 接到脚本上（阶段 5 设计第 4 节） | `rurge-config` |
| `rurge-engine` | 会话流水线编排、请求记录、流量统计、运行时状态、热重载 | 各领域 crate |
| `rurge-api` | HTTP API、鉴权与封禁、Prometheus 指标、Web Dashboard 静态资源、事件中心 / Logbook | 全部 |
| `rurge-platform` | 进程识别、系统代理设置、网络环境探测、虚拟网卡设备、地址 / 路由 / 系统 DNS 的设置与恢复、ICMP 套接字、系统通知、服务安装、数据目录 | 无内部依赖 |
| `rurge`（bin） | 守护进程组装、CLI 子命令、交互模式 | 全部 |

架构级需求：

| 编号 | 需求 |
| --- | --- |
| AR-01 | 每个 crate 的公共接口有文档注释，且能在不启动完整守护进程的情况下被单独测试 |
| AR-02 | 平台特定代码只出现在 `rurge-platform` 与 `rurge-tun`，其他 crate 通过 trait 依赖抽象 |
| AR-03 | 运行时使用 tokio 异步模型；每个连接是独立任务，单连接 panic 不影响进程 |
| AR-04 | 配置对象不可变；重载时构建新对象并原子切换，新连接使用新配置，已有连接继续使用旧配置直至结束 |
| AR-05 | 所有对外行为（规则命中、策略选择、DNS 结果、重写与脚本）产生可关联的事件，供请求记录与日志使用 |

### 3.3 连接处理流水线

每一个 TCP 连接或 UDP 会话按以下顺序处理：

1. **入站接收**：来源为本地代理端口、局域网客户端、TUN 或端口转发；收集元数据：源 IP / 端口、监听端口、目标（域名或 IP）、进程路径（本机连接）、设备名 / MAC（网关模式）。
2. **协议嗅探**：TLS ClientHello 的 SNI、HTTP Host / `:authority`、QUIC、STUN、MTProto；受 `always-raw-tcp-*` 与 `force-http-engine-hosts` 影响。
3. **预匹配**：带 `pre-matching` 的 REJECT 规则；增强模式下这一步提前到 DNS 查询与 TCP SYN 阶段。
4. **出站模式判断**：`direct` / `proxy` 直接得到策略，跳过规则。
5. **规则匹配**：自上而下；域名规则不触发 DNS；遇到 IP 规则时按需解析并在本次评估内缓存；`no-resolve` / `dns-failed` 语义。
6. **策略解析**：策略组决策（含临时覆盖）、别名、`underlying-proxy` 链、UDP 支持判断。
7. **出站建立**：网卡绑定、`ip-version`、TFO / TOS / ECN、QUIC 阻断、UDP 中继。
8. **HTTP 引擎**（若适用）：MITM 解密之后，每个请求各自做第 5、6 步（规则匹配、策略解析），再依次 Header Rewrite → URL Rewrite → Map Local（命中即短路）→ Body Rewrite → 脚本，最后经选定的策略做第 7 步（上游连接可以复用；阶段 4 设计第 6.2 节）。
9. **观测**：请求记录（含规则、策略、耗时、流量、备注）、流量统计、日志、通知。

### 3.4 配置生命周期

| 阶段 | 需求 |
| --- | --- |
| 加载 | 读取主配置 → 展开 `#!include` → 应用 Requirement 表达式 → 解析各节 → 叠加已启用模块 → 校验 |
| 校验 | 区分**错误**（拒绝加载，如缺少 FINAL、未知策略引用）与**警告**（继续加载，如未知键、平台不适用项、非法 Host List 项） |
| 生效 | 校验通过后原子切换；失败则保留当前配置并报告 |
| 热重载 | 触发方式：CLI `reload`、API `POST /v1/profiles/reload`、SIGHUP（Unix）、配置文件变化（可选） |
| 托管更新 | 按 `interval` 检查；`strict` 语义；失败保留旧版本；更新后触发重载并写 Logbook |
| 外部资源 | 规则集、域名集、脚本、订阅、Map Local URL 各自的 `update-interval`、磁盘缓存、失败重试、本地文件监视 |
| 状态持久化 | select 组选择、出站模式与全局策略、功能开关、临时覆盖、fake-IP 映射、`$persistentStore`、Logbook、设备表、封禁表；存放于数据目录 |

### 3.5 运行时状态模型

以下状态独立于配置文件，可通过 API / CLI 读写，并在重启后恢复：

| 状态 | 取值 | 持久化 |
| --- | --- | --- |
| 出站模式 | `direct` / `proxy` / `rule` | 是 |
| 全局策略 | 策略名 | 是 |
| 功能开关 | `mitm` `capture` `rewrite` `scripting` `system_proxy` `enhanced_mode` | 是（`system_proxy` / `enhanced_mode` 重启时按启动参数决定） |
| 策略组选择与临时覆盖 | 组名 → 策略名 | 是（按 Profile） |
| 临时规则 | 规则列表 | 否 |
| 封禁表 | 来源 IP → 到期时间 | 是 |
| 日志级别（会话内覆盖） | 级别 | 否 |

---

## 4. 功能需求

编号规则：`FR-<模块>-<序号>`。优先级：**P0** 该阶段必须完成；**P1** 该阶段应完成，可顺延一个阶段；**P2** 有则更好。阶段编号见第 7 节。逐项的 Surge 配置键、参数与取值以[兼容性清单](surge-compatibility-matrix.md)为准，本节不重复罗列。

### 4.1 配置与 Profile（CFG）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-CFG-01 | 解析 Surge INI 格式：节、`key = value`、有序行、三种注释、行内注释、引号值与 `\"` `\\` 转义、含逗号的引号值 | P0 | 1 |
| FR-CFG-02 | 未识别的节与键保留在内存并记录警告，不阻止加载；rurge 不改写用户配置文件 | P0 | 1 |
| FR-CFG-03 | 校验区分错误与警告；`rurge check` 输出文件、行号、原因与建议；退出码区分错误 / 仅警告 / 通过 | P0 | 1 |
| FR-CFG-04 | `#!include`：单文件、多文件、与普通内容混合（按位置展开）、通配命名节、远程 URL；相对路径基于配置文件所在目录 | P0 | 1 |
| FR-CFG-05 | 托管配置：`#!MANAGED-CONFIG <URL> interval= strict=`；缓存、按间隔更新、`strict` 到期未更新成功时拒绝启动新会话但保留 API 可用、更新后自动重载并记录 Logbook | P0 | 1 |
| FR-CFG-06 | `[General]` 全部 58 个选项与 7 组旧键的内存迁移；已从手册消失的旧键忽略并告警；iOS 专属键忽略，`allow-wifi-access` 与 `wifi-access-*` 在未配置监听器时映射为监听参数 | P0 | 1（各键随所属功能阶段生效） |
| FR-CFG-07 | Requirement 表达式：行首 / 行尾 / `//!` 形式、`#!IOS-ONLY` 等简写、全部比较 / 逻辑 / 字符串运算符、引号规则；不满足的行视为禁用或注释 | P0 | 1 |
| FR-CFG-08 | 版本标识：`CORE_VERSION` 与 `$environment["surge-version"]` 随实现进度递增。阶段 1 报告 `20`（Body Rewrite 与内联 Map Local 之前的基线），阶段 2 完成 smart 组后报告 `22`（阶段 2 / M8c 起 `CORE_VERSION` 已是 `22`，M8-D18；`$environment["surge-version"]` 随脚本引擎在阶段 5 才有），阶段 5 完成后切换到新编码并报告与已实现功能对齐的 Surge Mac 版本（首个值 `6009000`）。每个阶段评审时决定是否上调，避免托管配置启用尚未实现的特性 | P0 | 1 |
| FR-CFG-09 | 平台变量：`SYSTEM` 报告 `Windows` / `Linux` / `macOS`；`#!MACOS-ONLY` 只在 macOS 生效，`#!IOS-ONLY` `#!TVOS-ONLY` 永不生效；`SYSTEM_VERSION` `DEVICE_MODEL` `LANGUAGE` `DEVICE_NAME` 取自操作系统 | P0 | 1 |
| FR-CFG-10 | 可选扩展简写 `#!WINDOWS-ONLY` `#!LINUX-ONLY`，Surge 会将其视为普通注释 | P2 | 1 |
| FR-CFG-11 | `[Keystore]`：`p12` 与 `openssh-private-key` 两种类型、类型推断、密码；被 `client-cert` `ca-keystore-name` `private-key` 引用 | P0 | 2 |
| FR-CFG-12 | Host List 参数类型统一实现：排除、通配、端口与默认端口、特殊记号；供 `skip-proxy` `always-real-ip` `force-http-engine-hosts` `always-raw-tcp-hosts` MITM `hostname` 等共用 | P0 | 1 |
| FR-CFG-13 | 模块：六个元数据指令、`{{{参数}}}` 占位、`%APPEND%` / `%INSERT%`、可覆盖节与限制、平台限制映射、本地与 URL 安装、启用 / 禁用 / 更新、参数值持久化 | P0 | 5 |
| FR-CFG-14 | 外部资源管理器：统一处理规则集 / 域名集 / 脚本 / 订阅 / Map Local 数据 / 远程 include 的下载、磁盘缓存、`update-interval`、失败退避重试、本地文件监视自动重载、手动强制更新 | P0 | 1 |
| FR-CFG-15 | 多 Profile 管理：配置目录、当前 Profile 记录、列出 / 切换 / 校验 / 查看当前内容（可脱敏）；数据目录布局在阶段 1 设计文档确定 | P1 | 1 |
| FR-CFG-16 | 热重载：CLI / API / SIGHUP；重载失败保留旧配置并报告原因；重载事件写 Logbook 并触发 `profile-reloaded` 事件脚本 | P0 | 1 |
| FR-CFG-17 | rurge 专有运行时选项（数据目录、TUN 设备名、日志文件、监听覆盖等）只通过命令行参数与环境变量提供，不扩展 Surge 配置语法 | P0 | 1 |
| FR-CFG-18 | 接受手册中标注的全部旧语法：`[Script]` 旧声明形式、子网裸值表达式、`ssid` 组类型别名、Header Rewrite 省略方向、subnet 组 `cellular` 参数 | P0 | 各阶段 |
| FR-CFG-19 | `#!FORBIDDEN-AUTO-UPGRADE` 解析后忽略；rurge 不对配置做自动升级改写 | P0 | 1 |

### 4.2 入站与系统集成（IN）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-IN-01 | HTTP 代理监听：`http-listen` 多监听器、`password@` Basic 认证、CONNECT 隧道与明文 HTTP 转发、默认端口 6152 | P0 | 1 |
| FR-IN-02 | SOCKS5 监听：`socks5-listen`、无认证、CONNECT；UDP ASSOCIATE 在 UDP 中继就绪后提供 | P0 | 1（UDP：2） |
| FR-IN-03 | `proxy-restricted-to-lan`：非本子网来源默认拒绝并记录；默认监听 `127.0.0.1` | P0 | 1 |
| FR-IN-04 | 系统代理设置：运行时开关（启动参数 / API / CLI）；Windows 写注册表并通知 WinINet；macOS 通过 SystemConfiguration；Linux 设置 GNOME / KDE 代理并输出环境变量提示；`skip-proxy` `exclude-simple-hostnames` `set-system-socks-proxy` 语义；退出或崩溃后恢复原设置 | P0 | 1 |
| FR-IN-05 | 元数据采集：`IN-PORT`、`SRC-IP`、`SRC-PORT`、目标主机类型（`HOSTNAME-TYPE`）、协议识别结果 | P0 | 1 |
| FR-IN-06 | 增强模式：三平台 TUN 驱动；注册默认路由；`tun-included-routes` / `tun-excluded-routes` / `ipv6-vif`；ICMP 转发（照手册：回显请求经本机发往真实目的地址、应答由虚拟网卡交回，不在本机伪造；阶段 3 设计 P3-D9）与 `icmp-forwarding`；TCP / UDP 通过用户态协议栈进入流水线；权限不足时给出明确提示；退出时恢复路由 | P0 | 3 |
| FR-IN-07 | 进程识别：本机连接的进程路径与名称，Windows 通过 TCP / UDP 连接表与进程映像路径，Linux 通过 `/proc/net` 与 inode，macOS 通过 `sysctl` 的 PCB 表与 `proc_pidpath`（阶段 3 设计第 7 节；原写 libproc）；结果供 `PROCESS-NAME` 规则与 `$request.processPath` 使用 | P0 | 3 |
| FR-IN-08 | UDP 会话表：NAT 映射、超时回收、每会话流量统计；`udp-priority` 尽力实现 | P0 | 3 |
| FR-IN-09 | 网络环境探测：当前 SSID / BSSID / 默认网关 / 网络类型；网络变化事件（触发缓存清理、重测、`network-changed` 脚本、WireGuard 重建） | P0 | 3 |
| FR-IN-10 | `[SSID Setting]`：`suspend`、`dns-server` / `encrypted-dns-server` 覆盖、`tfo-behaviour`；`suspend` 时停止接管并释放系统代理与 TUN，API 保持可用 | P1 | 3 |
| FR-IN-11 | 端口转发 `[Port Forwarding]`（TCP，`policy` 可选，不依赖接管） | P1 | 7 |
| FR-IN-12 | 网关模式、设备表、DHCP 服务器、UDP Fast Path（详见 4.10） | P1 | 7 |
| FR-IN-13 | 内置 MTProto 服务器与 Snell 服务器（详见 4.10） | P1 / P2 | 7 |

### 4.3 出站策略（OUT）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-OUT-01 | 内置策略：`DIRECT`；`REJECT` 系四种及其 HTTP 响应、自动升级阈值（30 秒 50 次）、RST 保护（3 秒 100 次）；iOS 专属内置策略视为 `DIRECT` 并告警 | P0 | 1 |
| FR-OUT-02 | 别名类型 `direct` / `reject*`，接受通用参数；重定义 `DIRECT` 忽略，重定义其他内置名报错 | P0 | 1 |
| FR-OUT-03 | 14 个通用策略参数（`interface` `allow-other-interface` `dns-follow-interface` `no-error-alert` `ip-version` `hybrid` `tfo` `tos` `ecn` `block-quic` `test-url` `test-timeout` `test-udp` `underlying-proxy`）及其平台差异 | P0 | 2 |
| FR-OUT-04 | TLS 参数（`skip-cert-verify` `sni` `server-cert-verify-name` `server-cert-fingerprint-sha256` `alpn` `client-cert`）与 Shadow TLS v2 / v3；证书验证使用 rustls 与系统根证书 | P0 | 2 |
| FR-OUT-05 | 协议实现：`http` `https` `h2-connect` `socks5` `socks5-tls` `ss`（AEAD、2022、obfs；流式方法见 FR-OUT-06）`snell`（v1 ～ v5：v4 / v5 阶段 2 M6b，v1 ～ v3 阶段 2 M8b；v6 见 FR-OUT-15）`vmess`（AEAD 握手）`trojan` `tuic` `tuic-v5` `hysteria2`（Salamander、Gecko，阶段 2 M7a；Gecko 与 Surge 的 `gecko-password` 是否同一算法未证实，阶段 2 M7-D11）`masque` `anytls` `trust-tunnel`（h2 / h3）`ssh` `wireguard` `external`；每种协议的专属参数见清单 4.6 | P0 | 2 |
| FR-OUT-06 | 低优先级协议能力：Shadowsocks 流式旧方法（阶段 2 M8b 已实现手册列出的 11 种，TCP 与 UDP，用了即告警 `W0031`；手册不再列出的 9 个方法名不支持，`W0007`）、Snell v1–v3（阶段 2 M8b 已实现：Surge 自带的 Snell 服务端说的是 v1，策略行的 `version` 缺省也是 1）、VMess 旧握手（**不实现**，阶段 2 M8-D8：各家服务端都已弃用或删除它，而 V2Ray 4.28.1（2020-09）以来的服务端都收 AEAD 握手；没写 `vmess-aead=true` 的行改用 AEAD 握手并告警 `W0029`，只有那之前、只收旧握手的服务端连不上） | P2 | 2 |
| FR-OUT-07 | UDP 中继：按协议支持矩阵；`udp-relay` `udp-port`；不支持时按 `udp-policy-not-supported-behaviour` | P0 | 2 |
| FR-OUT-08 | 链式代理 `underlying-proxy`：值可为策略或组；目标代理主机名远程解析；与 `port-hopping` 互斥 | P0 | 2 |
| FR-OUT-09 | 出站网卡绑定与 `allow-other-interface`、`dns-follow-interface` | P0 | 2 |
| FR-OUT-10 | 连通性测试：HEAD 两次取第二次；超时（DIRECT 10 秒）；UDP 测试；结果缓存、按需重测、网络变化失效；测试请求出现在请求记录并可区分 | P0 | 2 |
| FR-OUT-11 | QUIC 阻断：策略级 `block-quic` 与全局 `block-quic` 四种覆盖；增强模式下对 UDP 443 生效 | P0 | 2（TUN：3） |
| FR-OUT-12 | WireGuard：多 peer 最长前缀路由、握手 / 重协商 / keepalive / 过期定时器、分片重组、`client-id`、原生 RTT 探测与 URL 测试两种模式、额外 10 秒初始化、DSCP 0x88、网络变化与底层策略（`underlying-proxy`）的去处变化时重建、本地隧道地址 ICMP echo | P0 | 2 |
| FR-OUT-13 | 外部代理程序：进程启动 / 自动重启 / 退出清理；`addresses` 从 TUN 路由排除；外部进程自身流量走 DIRECT；日志写数据目录 | P1 | 2 |
| FR-OUT-14 | 策略错误通知与 `no-error-alert` | P1 | 6 |
| FR-OUT-15 | Snell v6 与 v5 的 QUIC Proxy Mode、Tailscale 的可行性评估报告（Hysteria 2 的 Gecko 混淆已在阶段 2 M7a 照 Hysteria 官网的公开规范实现，不再是评估项）。报告已写成（2026-10-08，`docs/reports/2026-10-08-phase2-feasibility-snell-v6-quic-tailscale.md`；只读调研，没有构建或运行任何东西），三项都不在阶段 2 实现：Snell v6 技术上可行，等正式版并需项目所有者对"照逆向所得实现"表态；v5 的 QUIC Proxy Mode 不做（Surge 在 v6 已取消）；Tailscale 现在经本机 tailscaled 的 SOCKS5 以 `socks5` / `external` 策略接入，原生支持留待官方 Rust 库成熟后复评 | P2 | 2 / 远期 |

### 4.4 策略组（GRP）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-GRP-01 | `select` `url-test` `fallback` `load-balance` `smart` 五种类型的选择算法与手册描述一致；`smart` 的评分模型（首响应延迟时间加权均值 + 重传惩罚 × 优先级因子）、按站点记忆、固定 5 分钟重测、大组抽样测试按手册近似实现并在文档中标注差异 | P0 | 2 |
| FR-GRP-02 | `subnet` 组（含 `ssid` 别名）：条件按声明顺序、`default`、网络变化重算；桌面平台不可能的条件永不匹配 | P0 | 3 |
| FR-GRP-03 | 全部组参数：`interval` `tolerance` `timeout` `evaluate-before-use` `persistent` `policy-priority` `default` `cellular` `no-alert` `hidden` `icon-url` `underlying-proxy` `policy-path` `update-interval` `policy-regex-filter` `external-policy-modifier` `external-policy-name-prefix` `include-all-proxies` `include-other-group` | P0 | 2 |
| FR-GRP-04 | 策略引入：`policy-path` 支持策略行列表与含 `[Proxy]` 的完整配置；装配顺序（显式 → 其他组 → 全部代理 → 外部）；重名保留首个；导入项按过滤 → 前缀 → 修饰处理 | P0 | 2 |
| FR-GRP-05 | 嵌套组；循环引用告警并使该组临时表现为 REJECT；无可用成员回退 DIRECT；`smart` 忽略嵌套组与内置策略 | P0 | 2 |
| FR-GRP-06 | `select` 选择按 Profile 持久化；自动组支持临时覆盖并可清除 | P0 | 2 |
| FR-GRP-07 | 组级 `underlying-proxy`：为所有成员（含导入）派生 `Name (via Relay)` 策略 | P1 | 2 |
| FR-GRP-08 | `url-test` / `fallback` 选择变更通知与 `no-alert` | P1 | 6 |

### 4.5 规则系统（RULE）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-RULE-01 | 29 种规则类型的解析与匹配；`PROCESS-NAME` 三平台可用（文件名 / 全路径 / 前缀三种模式，Windows 路径归一化）；`CELLULAR-RADIO` `CELLULAR-CARRIER` 永不匹配；`DEVICE-NAME` `MAC-ADDRESS` 依赖网关模式 | P0 | 1（PROCESS-NAME 3；SCRIPT 5；DEVICE-NAME / MAC-ADDRESS 7） |
| FR-RULE-02 | 10 个规则参数：`no-resolve` `dns-failed` `extended-matching` `pre-matching` `notification-text` `notification-interval` `update-interval` `requires-resolve` `always-capture`、未知参数忽略 | P0 | 1 |
| FR-RULE-03 | 评估语义：顺序与首个命中；`pre-matching` 规则优先；出站模式旁路；域名规则不触发 DNS；IP 规则按需解析并缓存；A / AAAA 记录选取规则；DNS 失败与 `dns-failed`；逻辑规则嵌套 10 层；`FINAL` 必须存在且多条取最后 | P0 | 1 |
| FR-RULE-04 | 规则集：内部 `SYSTEM` / `LAN`、内联 `[Ruleset]`、外部 URL / 文件、值解析顺序、嵌套 8 层、循环拒绝、文件格式约束、上限 1,000,000、同一资源不可同时作两种集、行级参数作用于整集 | P0 | 1 |
| FR-RULE-05 | 规则集预处理索引：域名精确 / 后缀索引、IP 前缀树、ASN 常数时间查询；大集合内存可控 | P0 | 1 |
| FR-RULE-06 | GeoIP / ASN：读取 MaxMind mmdb；`geoip-maxmind-url`（tar.gz 或 mmdb）自动更新与 `disable-geoip-db-auto-update`；ASN 库随发布更新并可手动替换；数据库日期可查询 | P0 | 1 |
| FR-RULE-07 | `extended-matching`：从 TLS ClientHello 提取 SNI，从 HTTP/1.1 Host 与 HTTP/2 `:authority` 提取主机名 | P0 | 1 |
| FR-RULE-08 | 协议识别：HTTP、HTTPS（TLS）、QUIC（含多草案的尽力识别）、STUN、MTProto、rurge 自身的 DoH / DoH3 / DoQ / DoT / DNS 连接 | P0 | 1（QUIC / STUN：3；MTProto：7） |
| FR-RULE-09 | 出站模式与全局策略：运行时切换、持久化、API / CLI 读写 | P0 | 1 |
| FR-RULE-10 | 临时规则：内存中、位于全部配置规则之前、停止时丢弃；列出 / 添加 / 删除 / 修改 / 清空 | P1 | 6 |
| FR-RULE-11 | 规则测试与解释：给定主机名 / URL 及可选属性（进程、UA、源地址、设备、协议）返回命中规则与最终策略；解释每一级策略组决策与链式代理 | P1 | 6 |
| FR-RULE-12 | 规则命中计数与匹配耗时基准 | P1 | 6 |
| FR-RULE-13 | `notification-text` / `notification-interval` 系统通知与限频 | P1 | 6 |
| FR-RULE-14 | `always-capture=<session>`：强制抓包并归入命名会话 | P1 | 4 |
| FR-RULE-15 | 子规则命中日志 `Sub-rule matched: <rule> (in <set>)` | P0 | 1 |

### 4.6 DNS（DNS）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-DNS-01 | 内部 DNS 客户端：并发查询全部服务器、1 秒重发、5 次失败、A / AAAA 并行与部分结果、AAAA 抑制、空应答语义、按最小 TTL 缓存、乐观刷新、LRU（默认 2000，可配置）、网络切换清空 | P0 | 1 |
| FR-DNS-02 | 特殊主机名：简单主机名追加搜索域并交系统 DNS；`.local` 交系统解析库；尾部 `.` 处理；IP 字面量直返 | P0 | 1 |
| FR-DNS-03 | `dns-server` 语法：IP[:port]、`system`、`tcp://`（持久 TCP、同列 UDP 只作引导）；`ipv6=false` 时丢弃 IPv6 服务器；未配置用系统 DNS | P0 | 1 |
| FR-DNS-04 | 加密 DNS：`https://` `tls://` `tcp://`（阶段 1）、`h3://` `quic://`（阶段 2）；引导豁免；`off`；`encrypted-dns-skip-cert-verification`；`encrypted-dns-follow-outbound-mode` 及 `PROTOCOL` 规则匹配与防环回退 | P0 | 1 / 2 |
| FR-DNS-05 | `[Host]`：IP 映射（多地址）、通配键、别名、`server:`（IP / 加密 URL / `system` / `syslib` / `force-syslib`）、`script:`、`DOMAIN-SET:` / `RULE-SET:` 键、首个命中、代理主机名防环 | P0 | 1（`script:` 5；`force-syslib` 3） |
| FR-DNS-06 | 系统 hosts 文件：`read-etc-hosts` 语义，三平台路径，追加于 `[Host]` 之后并监视变化 | P0 | 1 |
| FR-DNS-07 | `use-local-host-item-for-proxy` | P1 | 2 |
| FR-DNS-08 | fake-IP 应答器：监听 `198.18.0.2` 与 `fd00:6152::2`（`198.18.0.2`–`198.18.0.9` 均视为应答器）；池 `198.18.1.1`–`198.19.255.254` 与 IPv6 专用前缀；映射持久化；TTL 30 秒；地址族一致；非 A / AAAA 转发；`hijack-dns`；`always-real-ip`（含 `[Host]` 权威应答）；`allow-dns-svcb`；预匹配 REJECT 三种应答；Firefox canary 域 NXDOMAIN | P0 | 3 |
| FR-DNS-09 | `[SSID Setting]` 的 DNS 覆盖 | P1 | 3 |
| FR-DNS-10 | `dns-follow-interface` | P1 | 2 |
| FR-DNS-11 | DNS 缓存查看 / 清空、延迟测试（API）；`dns lookup` / `dns trace`（CLI，含应答服务器、接口、耗时、缓存剩余、解析器跟踪日志） | P1 | 1 / 6 |

### 4.7 HTTP 处理（HTTP）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-HTTP-01 | HTTP 引擎：HTTP/1.1 请求 / 响应解析与转发、keep-alive、chunked、WebSocket 升级透传、80 / 443 协议嗅探、`force-http-engine-hosts`、`always-raw-tcp-hosts` / `always-raw-tcp-keywords` | P0 | 4 |
| FR-HTTP-02 | HTTP/2：MITM 后与客户端 / 上游使用 HTTP/2（`h2=true`），`:authority` 提取 | P1 | 4 |
| FR-HTTP-03 | MITM：`[MITM]` 九个键；按主机名签发并缓存叶子证书；靠嗅探到的 SNI 认出的 TLS 与 QUIC 连接，不带端口的项不看端口（阶段 4 设计第 7.1 节）；`client-source-address`；`skip-server-cert-verify`；证书固定提示日志；CA 通过 `ca-p12` / `ca-keystore-name` 提供；`rurge mitm ca generate` 生成 CA 并给出各平台信任安装指引；`GET /v1/mitm/ca` 导出 DER | P0 | 4 |
| FR-HTTP-04 | `auto-quic-block`：解析 QUIC Initial 的 SNI，命中 MITM 列表时阻断 UDP 使客户端回落 | P1 | 4 |
| FR-HTTP-05 | URL Rewrite：`header` / `302` / `307` / `reject`；首个 header 规则生效；结果 URL 合法性；`{{{GATEWAY_ADDRESS}}}`；对 Host 与连接主机名重建的 URL 也匹配 | P0 | 4 |
| FR-HTTP-06 | Header Rewrite：方向、四种动作、顺序生效、改动消息框架头则拒绝并使请求失败 | P0 | 4 |
| FR-HTTP-07 | Body Rewrite：正则多对替换、按行锚定、`^$` 生成正文、UTF-8 检查、jq 表达式、大小限制（请求 32 MB 断开；响应 10 MB 直通）、chunked / `Expect` 限制、解压与 `Content-Length` 重算、先于脚本 | P0 | 4 |
| FR-HTTP-08 | Map Local：四种 `data-type`、`data` 路径 / URL / 文本 / Base64、`header` 两种形式、`status-code` 200–999、`Content-Type` 补全、需 Rewrite 功能开启 | P0 | 4 |
| FR-HTTP-09 | 流水线顺序 Header Rewrite → URL Rewrite → Body Rewrite → 脚本；Map Local 短路；每请求 / 响应最多一个脚本 | P0 | 4 |
| FR-HTTP-10 | 请求记录：最近请求（环形缓冲，容量可配）与活动请求；字段包含 id、时间、来源（IP / 端口 / 进程 / 设备）、目标、监听端口、协议、命中规则、策略与链、远端地址、状态、上下行流量、各阶段耗时、备注（重写 / 脚本 / 直通原因）；终止活动请求 | P0 | 1 基础 / 4 完整 |
| FR-HTTP-11 | 抓包：请求 / 响应头与正文保存（总容量与单条上限可配）、命名会话、`always-capture`、通过 API 与 Dashboard 查看 | P0 | 4 |
| FR-HTTP-12 | 错误页：`show-error-page` `show-error-page-for-reject`、REJECT-TINYGIF 的 1px GIF | P0 | 1 |
| FR-HTTP-13 | 功能开关 `mitm` `capture` `rewrite` 运行时切换并持久化 | P0 | 4 |
| FR-HTTP-14 | `http-api-tls`：API 使用 MITM CA 签发的证书提供 HTTPS | P1 | 4 |

### 4.8 脚本（SCR）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-SCR-01 | 内嵌 JavaScript 引擎（ES2020 及以上）；每次运行独立上下文；超时可中断同步代码；并发上限可配置（默认 3）并排队，排队时间计入超时；内存上限；引擎选型在阶段 5 设计文档确定，`engine` 参数接受但不区分 | P0 | 5 |
| FR-SCR-02 | `[Script]` 15 个参数与旧声明形式；未知类型拒绝该行；`script-path` 必填；远程脚本下载缓存与 `script-update-interval` | P0 | 5 |
| FR-SCR-03 | 七种脚本类型的触发条件、输入对象与结果契约与手册一致（详见清单 8.3） | P0 | 5 |
| FR-SCR-04 | 全局 API：`$environment` `$script` `$network` `$argument` `$trigger` `$input` `$done` `$httpClient`（七方法与全部选项、每次运行 64 并发、256 MiB 上限）`$httpAPI` `$persistentStore`（32 MB、共享规则、磁盘可编辑）`$notification.post`（含选项）`$utils` `$surge`（九方法）`console.log`（512 KB 截断）`setTimeout` / `clearTimeout`（24 小时、64 个） | P0 | 5（`$httpAPI` `$input` 6；`$notification.post` 在桌面上的显示 6，阶段 5 设计第 2.2 节） |
| FR-SCR-05 | WebAPI 子集：`fetch` `TextEncoder` `TextDecoder` `atob` `btoa` `URL` `URLSearchParams` `crypto.getRandomValues` `crypto.subtle`（SHA、HMAC、AES-GCM） | P1 | 5 |
| FR-SCR-06 | 脚本日志：每脚本日志文件、`debug` 模式重载与请求备注、会话 ID 前缀 | P0 | 5 |
| FR-SCR-07 | `SCRIPT` 规则与 `requires-resolve`；`dns` 脚本经 `[Host] script:`；事件 `network-changed` `notification` `engine-started` `profile-reloaded`；cron 5 / 6 段表达式与名字 / 步进 | P0 | 5 |
| FR-SCR-08 | 手动触发：mock 执行任意脚本文本（`POST /v1/scripting/evaluate`）、按名运行 cron 脚本、手动触发事件脚本（`$event.name = "manually"`）、`$trigger` 取值 | P1 | 6 |
| FR-SCR-09 | 功能开关 `scripting`；关闭时 `SCRIPT` 规则视为不匹配、HTTP 脚本跳过 | P0 | 5 |
| FR-SCR-10 | `notification` 事件脚本内调用 `$notification.post` 抛异常 | P0 | 5 |

### 4.9 模块与面板（MOD）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-MOD-01 | 模块叠加引擎（见 FR-CFG-13）；叠加结果可导出为"有效配置"用于 `profile diff` | P0 | 5 |
| FR-MOD-02 | 模块管理：列出（可用 / 已启用）、安装（URL / 本地文件）、启用 / 禁用、更新、参数设置；通过 API `GET/POST /v1/modules` 与 CLI `module` | P0 | 5 / 6 |
| FR-MOD-03 | `[Panel]`：静态面板；动态面板调用 generic 脚本（`$input` `$trigger`），`update-interval` 到期刷新；`style` 四种；`icon` 名称映射；在 Web Dashboard 呈现 | P1 | 6 |

### 4.10 高级网络（NET）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-NET-01 | 网关模式（Linux / macOS）：接收局域网设备以本机为网关的流量并进入流水线；设备表（IP、MAC、名称、图标、流量、首次 / 最近活动）；按设备覆盖名称与 `shouldHandledBySurge`；`gateway-restricted-to-lan`；Windows 方案在阶段 7 设计文档评估 | P1 | 7 |
| FR-NET-02 | DHCP 服务器：`[DHCP]` 五个键、静态地址排除、通告网关与 DNS（fake-IP 应答器地址）、租约表持久化 | P1 | 7 |
| FR-NET-03 | UDP Fast Path：高频 UDP 客户端降级为 L3 直转，阈值与端口下限可配，按设备开关 | P2 | 7 |
| FR-NET-04 | `DEVICE-NAME` `MAC-ADDRESS` 规则与 `client-source-address` 的 MAC 形式 | P1 | 7 |
| FR-NET-05 | 端口转发 `[Port Forwarding]` | P1 | 7 |
| FR-NET-06 | MTProto 代理服务器：`[MTProto]` 五个键、带符号 DC ID、八步端点选择与失败轮换、内置 DC 快照、30 天非阻塞刷新、自定义 DC 配置校验、请求记录标注、`PROTOCOL,MTProto` | P1 | 7 |
| FR-NET-07 | 内置 Snell 服务器：`[Snell Server]`，版本范围与客户端实现一致 | P2 | 7 |
| FR-NET-08 | `[Testing]` 吞吐测试参数与 `test-policy-bandwidth` | P2 | 6 |
| FR-NET-09 | Ponte 替代方案文档：用 WireGuard 策略访问家庭网络的示例配置 | P2 | 远期 |

### 4.11 工具与可观测性（OBS）

| 编号 | 需求 | 优先级 | 阶段 |
| --- | --- | --- | --- |
| FR-OBS-01 | 日志：`loglevel` 四级（API 的 `debug` / `error` 映射到相邻级别）；输出到 stdout 与滚动文件；结构化字段（连接 id、规则、策略）；凭据不落日志 | P0 | 1 |
| FR-OBS-02 | HTTP API：路径、方法、JSON 字段与 Surge 一致（清单 10.4）；`X-Key` 头或 `x-key` 查询参数鉴权；错误鉴权计数与封禁（`security ban`）；未配置 `http-api` 时不监听；Dashboard 同源策略 | P0 | 1 骨架，逐阶段补齐 |
| FR-OBS-03 | Web Dashboard：概览（流量、模式、功能开关）、请求（最近 / 活动 / 详情 / 抓包）、策略与策略组（测试、切换）、规则（列表、测试）、DNS（缓存、查询）、模块、脚本（列表、运行、日志）、设备、Logbook、面板、设置；中英双语；内嵌于二进制 | P0 | 6 |
| FR-OBS-04 | CLI：`run` `check` `reload` `stop`（阶段 1）；其余命令（清单 10.3）通过 API 操作实例；`--json` 输出；`--remote` 与密码来源；交互模式 | P0 | 1 / 6 |
| FR-OBS-05 | 流量统计：按策略、按网卡、按连接的上下行字节；实时速度；`GET /v1/traffic`；Prometheus `GET /v1/metrics`（指标名保持 `surge_*` 前缀） | P0 | 1 基础 / 6 完整 |
| FR-OBS-06 | Logbook 与事件中心：配置重载、网络切换、崩溃恢复、外部资源更新、DHCP 变化、脚本运行（输入 / 输出 / 日志）、策略组变更；默认保留 7 天（可配置）；`GET /v1/events`；CLI `logbook` | P1 | 6 |
| FR-OBS-07 | 系统通知：策略组变更、规则通知、脚本通知、策略错误；三平台原生通知；`$notification.post` 选项尽力支持 | P1 | 6 |
| FR-OBS-08 | 诊断命令：`summary` `dump performance/rule-usage/virtual-ip` `dns trace` `geoip` `http probe` `benchmark encryption/rule-matching` `watch speed` `proxy-runtime-status` `diagnostics` | P1 | 6 |
| FR-OBS-09 | 服务安装：`rurge service install/uninstall`（systemd unit / launchd plist / Windows 服务）；开机自启；崩溃后由服务管理器重启 | P1 | 1 基础 / 6 完整 |
| FR-OBS-10 | 请求记录与日志可通过连接 id 互相关联 | P0 | 1 |
| FR-OBS-11 | URL Scheme `rurge://`（安装配置 / 模块、启动 / 停止）与桌面 GUI | P2 | 8 |

---

## 5. 非功能需求

| 编号 | 类别 | 需求 |
| --- | --- | --- |
| NFR-01 | 性能 | 目标值（阶段 1 与阶段 3 建立基准后校准）：本地回环 TCP 直连转发单核 ≥ 1 Gbps；10 万条规则集下单次规则匹配 p99 < 50 µs；DNS 缓存命中 < 1 ms；fake-IP 应答 < 0.2 ms；1 万并发连接常驻内存 < 300 MB |
| NFR-02 | 资源 | 空闲时 CPU 占用接近 0；冷启动到可服务 < 1 秒（不含外部资源下载）；外部资源下载不阻塞启动 |
| NFR-03 | 安全 | 默认只监听 `127.0.0.1`；`http-api` 必须带密钥，否则不启动 API；错误鉴权封禁；MITM CA 私钥与 Keystore 材料文件权限仅属主可读；配置导出可脱敏；不收集遥测；依赖漏洞与许可证审计进入 CI |
| NFR-04 | 兼容性 | 手册语法范围内的 Surge 配置加载零错误；每一处行为差异登记在兼容性清单；维护社区配置语料库做回归 |
| NFR-05 | 可靠性 | 配置错误不影响运行中的实例；单连接 panic 被隔离；网络切换后自动恢复（重建 socket、清缓存、重测、重建 WireGuard）；服务模式下崩溃自动重启并写 Logbook |
| NFR-06 | 可观测性 | 所有拒绝、失败与分流决策可回溯到规则与策略；请求记录、日志、Logbook 通过 id 关联 |
| NFR-07 | 可移植性 | 纯 Rust 实现优先；平台特定代码隔离在 `rurge-platform` 与 `rurge-tun`；CI 在三平台构建与测试 |
| NFR-08 | 可测试性 | 每个 crate 有单元测试；协议实现对接参考服务器做集成测试；配置解析有快照测试；规则引擎有属性测试；性能有基准测试 |
| NFR-09 | 可维护性 | `cargo fmt` 与 `cargo clippy` 零警告；公共 API 有文档注释；每个阶段先有设计文档与实施计划再实现 |
| NFR-10 | 国际化 | 日志与 CLI 输出以英文为主（便于机器处理与检索）；Dashboard 中英双语；文档中文为主 |
| NFR-11 | 许可合规 | 项目 MIT；依赖许可证白名单（MIT / Apache-2.0 / BSD / ISC / MPL-2.0 等）；Wintun 等驱动的再分发条款在阶段 3 确认 |
| NFR-12 | 发布 | GitHub Releases 提供三平台二进制与 SHA256；语义化版本；变更日志 |

---

## 6. 平台差异矩阵

| 能力 | Windows | Linux | macOS | 说明 |
| --- | --- | --- | --- | --- |
| 虚拟网卡 | Wintun（管理员） | `/dev/net/tun`（root；容器里还要 `CAP_NET_ADMIN`） | utun（root） | 阶段 3 |
| 系统代理设置 | 注册表 `ProxyServer` / `ProxyOverride` + WinINet 刷新 | GNOME / KDE 设置；其他桌面输出环境变量提示 | SystemConfiguration | 阶段 1 |
| 进程识别 | TCP / UDP 连接表 + 进程映像路径 | `/proc/net/*` + `/proc/<pid>/exe` | `sysctl` 的 PCB 表 + `proc_pidpath` | 阶段 3 |
| 出站网卡绑定 | `IP_UNICAST_IF` / 绑定源地址 | `SO_BINDTODEVICE` | `IP_BOUND_IF` | 阶段 2 |
| TCP Fast Open | 待验证（Windows 10 起系统支持） | 支持 | 支持 | 阶段 2 |
| Wi-Fi 信息（SSID / BSSID） | `netsh wlan show interfaces`（没有精确位置权限时拿不到） | `nmcli`，没有时 `iw` | `ipconfig getsummary`（macOS 14 起要位置授权，命令行守护进程多半拿不到） | 阶段 3（设计第 5 节；拿不到是正常状态） |
| 网络变化事件 | 轮询（每 2 秒） | 轮询（每 2 秒，读 `/proc` 与 `/sys`） | 路由套接字（`PF_ROUTE`）+ 每 30 秒的兜底轮询 | 阶段 3（设计第 5 节；不引入新的包） |
| 系统通知 | Toast | D-Bus（org.freedesktop.Notifications） | UNUserNotification | 阶段 6 |
| 系统 hosts | `System32\drivers\etc\hosts` | `/etc/hosts` | `/etc/hosts` | 阶段 1 |
| mDNS `.local` | 系统解析器（Windows 10 起） | 依赖 avahi / systemd-resolved | 系统解析器 | 阶段 1 |
| 网关模式 | 待评估（WinDivert 或等价机制） | 支持 | 支持 | 阶段 7 |
| DHCP 服务器 | 随网关模式评估 | 支持 | 支持 | 阶段 7 |
| 服务管理 | Windows 服务 | systemd | launchd | 阶段 1 / 6 |
| 默认数据目录 | `%LOCALAPPDATA%\rurge` | `$XDG_DATA_HOME/rurge`（服务模式 `/var/lib/rurge`） | `~/Library/Application Support/rurge` | 阶段 1 |
| 默认配置目录 | `%APPDATA%\rurge` | `$XDG_CONFIG_HOME/rurge`（服务模式 `/etc/rurge`） | `~/Library/Application Support/rurge/profiles` | 阶段 1 |

---

## 7. 分阶段路线图

每个阶段开始前写设计文档（`docs/superpowers/specs/`）与实施计划（`docs/superpowers/plans/`），结束时更新兼容性清单与 README 的状态。阶段内按 P0 → P1 → P2 顺序推进；P2 未完成不阻塞进入下一阶段。

### 阶段 0：需求与文档

- **交付物**：本需求文档、兼容性清单、README、`.gitignore`、`CLAUDE.md`。
- **验收**：需求评审通过；路线图与非目标获得确认。

### 阶段 1：核心骨架

- **目标**：一个能加载真实 Surge 配置、提供 HTTP / SOCKS5 代理并按规则在 DIRECT / REJECT 之间分流的守护进程。
- **范围**：FR-CFG-01 ～ 09、12、14 ～ 17、19；FR-IN-01 ～ 05；FR-OUT-01、02；FR-RULE-01 ～ 09、15；FR-DNS-01 ～ 06、11（API 部分）；FR-HTTP-10（基础）、12；FR-OBS-01、02（骨架）、04（`run` `check` `reload` `stop`）、05（基础）、09（基础）、10。
- **交付物**：workspace 骨架、配置解析器、规则引擎、DNS 客户端、入站监听、系统代理、CLI、API 骨架、三平台 CI。
- **验收标准**：兼容性语料库中的配置全部加载无错误；`rurge check` 对故意破坏的配置给出准确行号；HTTP / SOCKS5 经 DIRECT 转发通过；规则引擎黄金测试全部通过；GeoIP / ASN 查询正确；DoH / DoT 解析正常；系统代理开关后浏览器流量经 rurge；三平台 CI 绿。
- **状态（2026-10-14）**：里程碑 M1 ～ M4b 已合并，代理端到端可用。2026-10-10 把本阶段的功能需求逐条对着代码读过一遍（只读代码，没有运行），查出十余处条款没有落地或只做到解析。其中的大部分已由阶段 1 补遗（M5a）补上（2026-10-11；设计 [`docs/superpowers/specs/2026-10-11-phase1-m5-addendum-design.md`](superpowers/specs/2026-10-11-phase1-m5-addendum-design.md)，计划 [`docs/superpowers/plans/2026-10-11-phase1-m5a-small-items-plan.md`](superpowers/plans/2026-10-11-phase1-m5a-small-items-plan.md)）：`pre-matching` 规则优先（FR-RULE-03）、子规则命中日志（FR-RULE-15）、同一资源不可同时作两种集（FR-RULE-04）、GeoIP / ASN 数据库日期可查询（FR-RULE-06，`GET /v1/geoip`）、平台变量取自操作系统（FR-CFG-09）、监听覆盖（FR-CFG-17，`--listen-http` / `--listen-socks5`）、`rurge check` 的建议（FR-CFG-03）、请求记录的监听端口 / 远端地址 / DNS 耗时（FR-HTTP-10 的基础部分；远端地址只在会话自己开了 TCP 连接时有，是登记的限制）、当前 Profile 记录（FR-CFG-15 的阶段 1 部分）、`#!WINDOWS-ONLY` / `#!LINUX-ONLY`（FR-CFG-10）；另给有实现而没有用例的几条补了用例（FR-CFG-02、FR-OBS-01 / 10，以及只在 Unix 上编译、本机没有编译过的 FR-CFG-16 的 `SIGHUP` 用例 `sighup_reloads_the_profile`——它在 CI 的运行 39022550224（`7bd6589`，2026-10-17）里随 `rurge` 的 `cli` 测试在 Linux 与 macOS 上编译、运行，通过了一次），并对 FR-RULE-05 量了一次大集合的内存（需求没有数字，"可控"与否留给项目所有者）。同一次补遗还补上了一条审计读成"做了"、其实只做了一部分的：FR-RULE-05 的集合预处理索引——带 `no-resolve` 的 IP 行不进前缀树、`IP-ASN` 行不是常数时间、常用的 ASN 列表因行尾注释整份被跳过。证据与对照见阶段 2 的验收文档 [`docs/acceptance/phase2-acceptance.md`](acceptance/phase2-acceptance.md) 的「需求逐条对照代码」一节。阶段 1 补遗（M5b）（2026-10-11 ～ 13；设计同上，第 7 节，计划期与实施期的订正是它的第 13、14 节；计划 [`docs/superpowers/plans/2026-10-11-phase1-m5b-profile-remote-sources-plan.md`](superpowers/plans/2026-10-11-phase1-m5b-profile-remote-sources-plan.md)）接着做了过去从来没有做的三项：托管配置的缓存、按间隔更新、`strict` 与更新后的自动重载（FR-CFG-05；副本放在数据目录里，`rurge run` 启动时等它下载，下载到的内容先检查再采用，`strict` 到期未更新成功时引擎拒绝新会话、API 照常）、远程 URL 的 `#!include`（FR-CFG-04、FR-CFG-14）与外部资源的手动强制更新（FR-CFG-14：`GET /v1/external_resources` 与 `POST /v1/external_resources/update`）；与 Surge 的差异登记在兼容性清单的 1.3 节与 10.4 节。同一次补遗里，写在第一条启用的 `FINAL` 之后的规则不再评估（FR-RULE-03；读法是从手册的三句话推断的，没有在 Surge 上观察过），集合文件里没有用上的行会说出来（FR-RULE-04），API 的连接分步关闭，正文晚于请求头到达的客户端读得到应答（在一台 Windows 11 x86-64 的开发机上量过，Linux 与 macOS 没有量）。随后把本阶段的功能需求（第 4 节里所属阶段含阶段 1 的 49 行——48 行的阶段栏里有 1，另一行 FR-CFG-18 写的是"各阶段"——，共 416 句）逐句对着代码和用例读了一遍，当场补了五处小缺口（FR-CFG-06 的第 58 个键、FR-DNS-03 的重复服务器、FR-DNS-04 的 `off`、FR-DNS-06 的 hosts 文件开头的字节顺序标记、FR-OBS-01 的 `Debug`），读完之后又各用一个独立的改动补上四处（FR-DNS-02 与 FR-DNS-05 的 `.local` 与 `server:system` 交系统解析库、FR-OBS-02 的 `POST /v1/profiles/check` 的 `error`、FR-DNS-01 的 AAAA 抑制按查找计数、FR-DNS-05 的 `[Host]` 键末尾的点）。逐句的结论与证据在 [`docs/acceptance/phase1-acceptance.md`](acceptance/phase1-acceptance.md)，结果是三个数，要一起看：**2 句没有做完**，都在优先级 P0 的需求行上（规则集文件里一行上的 `extended-matching`、"大集合内存可控"没有判据；逐句读的时候是 3 句，第三句是手册 IP 页的 `GEOIP,UNKNOWN` 与 `IP-ASN,UNKNOWN`，手册基线重对时做了）；**37 句的阶段栏写着阶段 1，而兼容性清单或某份设计把它们登记在后面的阶段**（优先级 P0 的需求行上 32 句，P1 的 5 句），其中 34 句今天不按需求的字面做、等阶段 3 ～ 6，另 3 句登记在阶段 2、今天有代码；**10 句有意做成了别的样子，已登记**（逐句读的时候是 14 句：DNS 连接的 DoH、DoT、DNS 三个协议标签与 FR-DNS-04 的 `PROTOCOL` 规则匹配那 4 句，手册基线重对时随标签改按 URL 的方案补上了）。改第 4 节里的阶段栏，还是改清单与设计里的登记，由项目所有者定，阶段栏没有改。这一遍读的是代码和用例的断言：判为"做了"的句子指到一条断言了这一句的用例，这不等于别处没有缺口，有几句在自己的格子里写着一处限制；每条结论另有人抽查。**它没有覆盖**：需要真实桌面环境、真实的服务商与局域网的手工验收清单 [`docs/acceptance/phase1-manual.md`](acceptance/phase1-manual.md)（一行也没有做过）；CI（没有绿过；那一遍读的时候所有用例只在一台 Windows 11 x86-64 的开发机上跑过，其后 CI 的运行 39022550224 把测试在 Linux 上全部跑完、在 macOS 与 Windows 上跑到 `rurge-proto` 的单元测试为止，三个平台都有失败，见阶段 2 的状态行）；阶段 2 的验收（功能做出来了，验收没有完成）。也不能由它推出：真实的系统解析库对 `.local` 名字做什么，在任何平台的真实网络上都没有观察过。手册基线重对（2026-10-14）：把那天取的整本手册（87 页；Surge Mac 6.10.0 / iOS 5.23.0，2026-10-13 发布）逐句对着兼容性清单读了一遍，项目对照的手册从此是这一版，文首的参考基线一行同改（报告 [`docs/reports/2026-10-14-manual-baseline-recheck.md`](reports/2026-10-14-manual-baseline-recheck.md)，设计 [`docs/superpowers/specs/2026-10-14-manual-baseline-recheck-design.md`](superpowers/specs/2026-10-14-manual-baseline-recheck-design.md)，计划 [`docs/superpowers/plans/2026-10-14-manual-baseline-recheck-plan.md`](superpowers/plans/2026-10-14-manual-baseline-recheck-plan.md)）。落到本阶段需求上的：`GEOIP,UNKNOWN` 与 `IP-ASN,UNKNOWN` 匹配数据库里查不到的地址（FR-RULE-01、FR-RULE-06，`9b0bcfe`）；跟随出站模式时 DNS 会话的协议标签按 URL 的方案定、不看端口（FR-RULE-08、FR-DNS-04，`42c2294`）；`[IP Rewrite]` 是已知的节（FR-CFG-01，`436ee74`）；`tcp://` 的 DNS 服务器只写主机与端口（FR-DNS-04，`24e1841`）；FR-CFG-06 的选项数照手册现在列的改成 58。前两条让上面的三个数从 3 / 37 / 14 变成 2 / 37 / 10；第 4 节里的阶段栏没有改。这一轮读的是手册的文字，没有在 Surge 上观察过任何行为；被读成与清单一致的 2,439 条没有人逐条复核；阶段 3 及以后的行上手册多说的细节没有收，阶段 3 的设计开始时要把它那几节对应的手册页重读一遍。2026-10-26：CI 在 `ac0a98a` 上第一次三个平台全绿（运行 40283632986），上面说 CI 没有绿过的地方以这一句为准；手工验收清单仍一行也没有做过。

### 阶段 2：出站协议与策略组

- **目标**：全部出站协议与策略组可用，订阅可加载。
- **范围**：FR-CFG-11；FR-IN-02（UDP）；FR-OUT-03 ～ 13、15；FR-GRP-01、03 ～ 07；FR-DNS-04（DoH3 / DoQ）、07、10。
- **交付物**：每种协议的实现与集成测试环境（回环测试服务器 + 对参考实现的互操作测试）、策略组算法、订阅解析、连通性测试。
- **验收标准**：每种协议对参考服务器的 TCP 与 UDP（若支持）转发通过；链式代理通过；策略组测试与切换 API 正确；订阅样本解析正确；Shadow TLS 与 TLS 参数各有测试；WireGuard 与 WARP 类端点（`client-id`）握手成功。
- **状态（2026-10-10）**：功能上已完成（同一次逐条核对在本阶段没有查出缺失的条款——判为"做了"的句子没有人复核，所以这不证明没有缺口——；只解析、不生效的参数都已在兼容性清单登记）；验收证据汇总在阶段 2 的验收文档 [`docs/acceptance/phase2-acceptance.md`](acceptance/phase2-acceptance.md)（M8c 收尾时建立）；CI 还没有绿过；对参考实现的互操作用例还没有对真实的二进制跑过；手工验收清单 [`docs/acceptance/phase2-manual.md`](acceptance/phase2-manual.md)（需要真实公网节点的项目）还没有执行。 2026-10-18 的更新：CI 仍然没有绿过，但这一阶段第一次读得到三个平台的失败清单。最近一次运行是 `7bd6589`（2026-10-17，运行号 39022550224）：Linux 跑完了全部测试二进制，5 条失败；macOS 与 Windows 都停在 `rurge-proto` 的单元测试二进制里（各有三条用例没有结束，用满了测试一步的 60 分钟），只跑到排在它前面的各包，`rurge-proto-quic`、`rurge-proto-ssh`、`rurge-proto-wireguard`、`rurge-rules` 这四个包的测试在这两个平台上没有跑到。对参考实现的互操作用例的结果，这是第一次读得到：装了参照服务端的平台上，除五条之外都通过（那一次运行的结果）。读出的六类失败里五类已修，第 6 类换了找端口的做法并补了诊断、原因仍不知道（`f8d0389`、`4fc1bad`、`cae06c3`、`26be5e2`、`c048315`、`2519b3f`、`0deba9f`、`f9377a8`、`94cfd9e`），修好没有，以及那四个包的测试在这两个平台上的结果，都要再推送一次才知道；手工验收清单仍没有执行。根因与逐条的证据见阶段 2 的验收文档第 8 节的更新。2026-10-26：CI 在 `ac0a98a` 上第一次三个平台全绿（运行 40283632986）：那六类失败修了之后都通过，互操作用例在这次运行里对真实的二进制都通过；验收仍没有完成（手工验收清单没有执行，验收标准第 1 条仍记未满足），见阶段 2 的验收文档 2026-10-26 的更新。

### 阶段 3：增强模式（TUN）

- **目标**：接管全部系统流量，不遵守代理设置的应用也经规则分流。
- **范围**：FR-IN-06 ～ 10；FR-OUT-11（TUN）；FR-GRP-02；FR-RULE-01（PROCESS-NAME）、08（QUIC / STUN）；FR-DNS-05（`force-syslib`）、08、09；预匹配在 DNS 与 SYN 层的实现。
- **交付物**：三平台 TUN 驱动适配、用户态协议栈、fake-IP 应答器、路由管理、进程识别、网络环境探测。
- **验收标准**：开启增强模式后浏览器、命令行工具与不支持代理的应用流量均出现在请求记录并按规则分流；`ping` 正常；fake-IP 映射与真实连接一致；网络切换后 30 秒内恢复；`PROCESS-NAME` 在三平台命中；性能基准达到 NFR-01 目标的 70% 以上。
- **状态（2026-10-24）**：里程碑 M1（网络环境与子网）、M2（进程识别）与 M3（内存设备上的 TUN 内核，分 M3a、M3b、M3c）做完了。使用者今天用得上的是 M1 与 M2 那一半，它们不需要虚拟网卡：`subnet` 策略组、`SUBNET` 规则、`[SSID Setting]`，和 `PROCESS-NAME` 按发起会话的进程匹配。M3 的虚拟网卡内核（用户态的 TCP / UDP / ICMP、fake-IP 池、DNS 应答器、预匹配在 DNS 与 SYN 两层、经监听器来的 fake 地址）**只在内存里的设备上做完、测完**，`rurge run` 还不起虚拟网卡，使用者今天看不到它（看得到的只有几处小的：M3c 的 `rurge dns lookup --trace` 一类输出里 FORMERR 与 NOTIMP 的文字、UDP 上游给在途的同 ID 的第二个查询换一个空着的 ID，和 M3b 的 `GET /v1/traffic` 里恒为 0 的 `listener.tun`、进程查找 DEBUG 行的 `remote` 字段、`rurge run` 的 TCP 进程查找连远端地址一起比；见 [`docs/api/phase3.md`](api/phase3.md)）；真实的设备、地址、路由、系统 DNS 与防环是 M4，其后是 M5 与 M6。**验收没有做**：上面的验收标准一项也没有验过（内存设备上量过的基准不是真实设备上的数字），手工验收清单 [`docs/acceptance/phase3-manual.md`](acceptance/phase3-manual.md)（M1 一节 37 项、M2 一节 23 项、M3 一节 19 项）一项也没有做过；CI 只见过 M1（运行 39022550224），M2 与 M3 的提交没有被它见过。设计见总设计 [`docs/superpowers/specs/2026-10-16-phase3-enhanced-mode-design.md`](superpowers/specs/2026-10-16-phase3-enhanced-mode-design.md) 与 M3 的设计 [`docs/superpowers/specs/2026-10-18-phase3-m3-tun-core-design.md`](superpowers/specs/2026-10-18-phase3-m3-tun-core-design.md)。2026-10-26：CI 在 `ac0a98a` 上第一次三个平台全绿（运行 40283632986），M2 与 M3 的提交第一次被 CI 见过并通过；M4（平台接入）的细化设计 [`docs/superpowers/specs/2026-10-26-phase3-m4-platform-design.md`](superpowers/specs/2026-10-26-phase3-m4-platform-design.md) 与四份实施计划写好了，代码还没有写。2026-10-27：M4 的四个里程碑（M4a 平台无关的骨架、M4b 防环与接管期间的 DNS、M4c Linux 与 macOS、M4d Windows 与收尾）做完了，三个平台都有了平台后端的代码（照代码会建虚拟网卡、配地址与 MTU、装路由、接管系统 DNS，关闭或崩溃之后的下一次启动把它们还回去）；**但这不等于验收标准里的任何一项验过了**：Windows 一侧与不带 `cfg` 的部分在一台 Windows 11 x86-64 的开发机上编译、单元用例通过（一台机器上的一次运行，不是 CI），Linux 与 macOS 专有的代码 CI 还没有见过（最后一次被 CI 见过的运行是 `ac0a98a` 上的 40283632986），三个平台都没有在真机上验证，L2 特权用例写好没有运行过，手工验收清单 [`docs/acceptance/phase3-manual.md`](acceptance/phase3-manual.md) 的 M4 一节（W19 ～ W41、M17 ～ M30、L18 ～ L32、P29 ～ P31）一项也没有做过。**阶段 3 不称齐备**：它的需求还没有逐句对过代码（上面 M1 ～ M3 的 2026-10-24 状态段也没有说齐备），那一步与 M4 的手工验收是接下来的两件事。2026-10-28：M4 的提交推送了，CI 在 `3a76b80` 上三个平台全绿（运行 40611702392）：Linux 与 macOS 专有的代码第一次被编译、缺省用例通过——2026-10-27 那几句里的“CI 还没有见过”以这一句为准；缺省的用例不建网卡、不改系统设置，所以其余几条（三个平台都没有在真机上验证、L2 特权用例没有运行过、M4 一节的手工验收一项也没有做过、阶段 3 不称齐备）照旧。2026-10-28：M5（识别、阻断与 `[IP Rewrite]`：所有端口上的 QUIC 与 STUN、`block-quic` 的 `adaptive` 与 6.11 的 `auto`、`[IP Rewrite]` 生效、`udp-priority`、内部 DNS 会话带主机名、手册 6.11 的 WireGuard 写法能加载）做完了，阶段 3 的六个里程碑只剩 M6（收尾与验收）；M5 的提交都在本地、CI 没有见过（最近一次被 CI 见过的运行仍是 `3a76b80` 上的 40611702392），`[IP Rewrite]` 只在内存设备上证明过，`udp-priority` 的效果没有观察过，手工验收清单 [`docs/acceptance/phase3-manual.md`](acceptance/phase3-manual.md) 的 M5 一节（W42 ～ W47、M31 ～ M36、L33 ～ L38、P32）这一轮才写、一项也没有做过，**阶段 3 不称齐备**：它的需求仍然没有逐句对过代码。2026-10-29：M6（收尾与验收）做完了——阶段 3 的需求逐句对过代码（141 句、十张表；读的代码是 `7c5753e`，之后补的三条用例在其后的三个提交里），总设计第 14 节八条验收标准逐条写出证据，手工清单（172 项）与兼容性清单阶段栏含 3 的 81 行核过一遍，对外的文档对齐，验收文档在 [`docs/acceptance/phase3-acceptance.md`](acceptance/phase3-acceptance.md)。**三个数与第四个数，要一起看**：没有做完（已登记）5 句（P0 没有，P1 一句——FR-IN-10 的 `tfo-behaviour`；非功能需求 4 句：NFR-01 两句、NFR-07 一句、NFR-11 一句）、需求文字有问题 4 句（P0 四句）、有意不同（已登记）3 句（P0 两句、P1 一句）、本机没有能红的用例 3 句（P0 三句，三个平台的 TUN 设备那一层）。阶段 3 的功能需求有一句没有做完：P1 的 #37（FR-IN-10 的 `tfo-behaviour`，缺的是 TCP Fast Open 本身）；非功能需求另有 4 句没有做完（#132、#133 的 NFR-01，#139 的 NFR-07，#141 的 NFR-11）。需求逐句对过代码不等于验收通过：手工验收一项也没有做（阶段 1、2、3 三份清单），L2 的四条特权用例没有运行过，`3a76b80` 之后的提交 CI 没有见过（最近一次被 CI 见过的运行仍是 `3a76b80` 上的 40611702392），八条验收标准里没有一条能因为内存设备上的用例全绿就写成“通过”。2026-10-29：M5 与 M6 的提交推送了，CI 在 `32238be` 上的运行 40798658216 **没有全绿**：`bench` 与 Linux、Windows 的 `check` 通过，M5 与 M6 的用例在三个平台上都通过，macOS 上一条阶段 2 的互操作用例失败，原因在测试夹具取端口的做法，不是产品代码（修正与其后的运行见 [`docs/status.md`](status.md) 的「M6 推送之后的 CI」）——上面 2026-10-28 的 M5 那一句与 2026-10-29 的 M6 那一句里的“CI 没有见过”以这一句为准；其余几条（三个平台都没有在真机上验证、L2 特权用例没有运行过、手工验收一项也没有做、八条验收标准没有一条能写成“通过”）照旧。2026-10-29：修夹具的 `41c35d4` 推送之后，CI 在它上面的运行 40824893108 **三个平台全绿**（第三次全绿；上一句里失败的那一条在 macOS 上通过），总设计第 14 节第 8 条（三平台 CI 绿）由这一次运行满足——上一句括号里关于八条验收标准的那一项以这一句为准，其余七条照旧没有一条能写成“通过”；三个平台都没有在真机上验证、L2 特权用例没有运行过、手工验收一项也没有做，照旧。

### 阶段 4：HTTP 引擎

- **目标**：抓包、HTTPS 解密与全部重写能力。
- **范围**：FR-HTTP-01 ～ 09、10（完整）、11、13、14；FR-RULE-14。
- **交付物**：HTTP 引擎、MITM 与 CA 工具、四种重写、Map Local、抓包存储。
- **验收标准**：手册中每个重写示例有对应测试；主流站点 MITM 解密成功且证书固定站点给出提示；Body Rewrite 与 jq 用例通过；大小限制行为与手册一致；抓包可通过 API 读取。
- **状态（2026-10-31）**：里程碑 M1（会话入口与明文 HTTP 引擎）分两份计划做完了：M1a（嗅探与规则之前的 SNI，2026-10-29）与 M1b（明文 HTTP 引擎，2026-10-30）——嗅探判为 HTTP 的连接与 `force-http-engine-hosts` 强制进来的非 TLS 连接进一个 hyper 写的 HTTP/1.1 引擎，每个请求各自求规则、选策略、借或拨上游连接、各有一条记录；HTTP 监听器的绝对形式请求也交给同一个引擎；记录多 `method`、`url`、`statusCode`，`GET /v1/rurge/http` 多 `requests`。里程碑 M2（MITM）做完于 2026-10-31，分三份计划：M2a（HTTP/1.1 上的解密）——`[MITM]` 生效，判为 TLS 的可嗅探会话在开关开着、有可用的 CA、来源允许、名单命中、ALPN 合得上时用 `[MITM]` 的 CA 当场签叶证书、与客户端握手，解密之后的 HTTP/1.1 请求交给 M1b 的引擎；M2b（HTTP/2）——`h2 = true` 时两侧各按 ALPN 协商，一条客户端连接里按同一个键共享上游的 HTTP/2 连接，HTTP/1.1 上"关掉整条连接"的终止、看门狗、拒绝与停止在 HTTP/2 上改成"重置这个流"；M2c（CA 工具、`http-api-tls` 与收尾）——`rurge mitm ca generate` / `export`、API 讲 HTTPS（没有可用的 CA 时不起、也不退回明文）与诊断 `W0040`，另有阶段 4 的手工验收清单。**验收没有做**：M1、M2、M3 与 M4a 的提交都在本地，CI 没有见过（最近一次被 CI 见过的运行仍是 `41c35d4` 上的 40824893108）；所有用例只在一台 Windows 11 x86-64 开发机上跑过（一台机器上的一次运行，不是 CI）；需要参照服务端的互操作用例在本机立刻返回、算在通过的数里；`0600` 那两处带 `#[cfg(unix)]`，本机编译不到、只有 CI 会编译。**上面五条验收标准一条也没有验过**：手工验收清单 [`docs/acceptance/phase4-manual.md`](acceptance/phase4-manual.md)（五十二项）一项也没有做，而 M4b（请求记录的完整）与 M5、M6 还没有做，M3c（jq、`br` 与 `zstd`）等总设计 Q4。阶段 4 的 M3（重写与 Map Local）也做完了（2026-11-01；M3 的设计分三份计划，做完了 M3a、M3b 两份，M3c 等总设计 Q4）：M3a（URL Rewrite 与 Header Rewrite）——`[URL Rewrite]` 与 `[Header Rewrite]` 生效，`302` / `307` / `reject` 当场答复，`header` 换掉拨号的目标而不重选策略；M3b（Body Rewrite 的正则形式与 Map Local）——`[Body Rewrite]` 与 `[Map Local]` 生效，请求与应答两侧的正文都改（`gzip` 与 `deflate` 解压、严格的 UTF-8、32 MiB 与 10 MiB 两个上限），Map Local 的五种数据命中就由 rurge 答复、不连上游，两个节从 `W0016` 的名单拿掉；**M3 至此做完**。阶段 4 的 M4a（抓包）也做完了（2026-11-01，任务 0 ～ 8、9a、9b）：`capture` 开关开着、或这个请求求规则时命中的那一行带 `always-capture` 时，经 HTTP 引擎的请求存进一份只在内存里的存储（总量 100 MiB 与单条正文 5 MiB 两个上限、按块记账、装不下先挤掉最早的、单条超限只留开头），命名会话、`/v1/rurge/capture/…` 六个端点与 HAR 1.2 导出、`--capture-size` / `--capture-body-size` 两个参数；**M4 还剩 M4b（请求记录的完整）**。设计见 [`docs/superpowers/specs/2026-10-29-phase4-http-engine-design.md`](superpowers/specs/2026-10-29-phase4-http-engine-design.md) 与 M1 的细化设计 [`docs/superpowers/specs/2026-10-29-phase4-m1-session-entry-http-engine-design.md`](superpowers/specs/2026-10-29-phase4-m1-session-entry-http-engine-design.md)、M2 的细化设计 [`docs/superpowers/specs/2026-10-30-phase4-m2-mitm-design.md`](superpowers/specs/2026-10-30-phase4-m2-mitm-design.md) 与 M3 的细化设计 [`docs/superpowers/specs/2026-10-31-phase4-m3-rewrite-map-local-design.md`](superpowers/specs/2026-10-31-phase4-m3-rewrite-map-local-design.md)、M4 的细化设计（抓包与请求记录的完整，先读它的第 18 节）[`docs/superpowers/specs/2026-11-01-phase4-m4-capture-records-design.md`](superpowers/specs/2026-11-01-phase4-m4-capture-records-design.md)，计划见 [`docs/superpowers/plans/2026-10-29-phase4-m1a-sniffing-plan.md`](superpowers/plans/2026-10-29-phase4-m1a-sniffing-plan.md)、[`docs/superpowers/plans/2026-10-29-phase4-m1b-http-engine-plan.md`](superpowers/plans/2026-10-29-phase4-m1b-http-engine-plan.md)、[`docs/superpowers/plans/2026-10-30-phase4-m2a-mitm-http1-plan.md`](superpowers/plans/2026-10-30-phase4-m2a-mitm-http1-plan.md)、[`docs/superpowers/plans/2026-10-30-phase4-m2b-mitm-http2-plan.md`](superpowers/plans/2026-10-30-phase4-m2b-mitm-http2-plan.md)、[`docs/superpowers/plans/2026-10-31-phase4-m2c-ca-tools-api-tls-plan.md`](superpowers/plans/2026-10-31-phase4-m2c-ca-tools-api-tls-plan.md)、[`docs/superpowers/plans/2026-10-31-phase4-m3a-url-header-rewrite-plan.md`](superpowers/plans/2026-10-31-phase4-m3a-url-header-rewrite-plan.md) 与 [`docs/superpowers/plans/2026-10-31-phase4-m3b-body-rewrite-map-local-plan.md`](superpowers/plans/2026-10-31-phase4-m3b-body-rewrite-map-local-plan.md)、[`docs/superpowers/plans/2026-11-01-phase4-m4a-capture-plan.md`](superpowers/plans/2026-11-01-phase4-m4a-capture-plan.md)；交接见 [`docs/status.md`](status.md) 的阶段 4。下一步是 M4b（请求记录的完整）的计划。2026-11-02：M4b（请求记录的完整）也做完了（计划 [`docs/superpowers/plans/2026-11-02-phase4-m4b-records-plan.md`](superpowers/plans/2026-11-02-phase4-m4b-records-plan.md)，任务 0 ～ 8、9a、9b）：每条记录多 `receiveMs`、`requestBodyBytes` 与 `responseBodyBytes` 三个键，可嗅探的会话没有进 HTTP 引擎、或判为 TLS 而名单命中却没有解密时，备注写九种原因之一，`remoteAddr` 改成这条会话离开 rurge 时所经的那条连接或载体的远端，`dnsMs` 在解析途中也有数；**M4 至此做完**——上面"M4 还剩 M4b"与"下一步是 M4b 的计划"两句以这一句为准。同一天 M1 ～ M4 推送了（`20efc16`），CI 运行 41402787066 在三个平台上编译了阶段 4 的代码、阶段 4 的用例都通过（`0600` 那两处带 `#[cfg(unix)]`，在 Linux 与 macOS 上第一次被编译、那条用例通过），但没有全绿：macOS 上一条阶段 3 的 `rurge-tun` 用例失败，原因在用例的时序假设，不是产品代码（修正见 [`docs/status.md`](status.md) 的「M1 ～ M4 推送之后的 CI」；下一次运行 41411445901（`a262d4c`）里这一条在 macOS 上通过、阶段 4 的用例照旧在三个平台上都通过，Windows 上两条与 Linux 上一条较早阶段的用例在测试一侧失败，由 M4b 插入的任务 11 处理，见同一份文件的「第 17 次 CI 与 M4b 任务 11」）——上面"验收没有做"那一句里的"CI 没有见过"与"只有 CI 会编译"以这一句为准；手工验收清单现在六十二项、一项也没有做，上面五条验收标准照旧一条也没有验过。下一步是 M5（`auto-quic-block`、基准与遗留）的细化设计。2026-11-02，M5a（读 QUIC 里的 ClientHello 与 `auto-quic-block`）也做完了：计划 [`docs/superpowers/plans/2026-11-02-phase4-m5a-quic-hello-auto-quic-block-plan.md`](superpowers/plans/2026-11-02-phase4-m5a-quic-hello-auto-quic-block-plan.md)，任务 0 ～ 5、6a、6b——一条 UDP 流的第一个数据报是客户端的 QUIC Initial 时，从它与后面的数据报里的 Initial 包读出 CRYPTO 帧、按偏移拼出 ClientHello（拼齐之前持住这条流至多 300 毫秒、16 个数据报），读出的 SNI 写进会话、带 `extended-matching` 的域名规则因此对 QUIC 流按 SNI 命中；`[MITM]` 的 `auto-quic-block` 在回落之后的 TCP 会被嗅探并解密时阻断这条 QUIC 流，`GET /v1/rurge/http` 多 `quic` 四个数。上面"下一步是 M5 的细化设计"以这一句为准（M5 还剩 M5b：基准与遗留）。手工验收清单现在六十八项、一项也没有做；M5a 的提交都在本地、CI 没有见过，没有经真浏览器验过。下一步是 M5b（基准与遗留）的计划。2026-11-03，M5b（基准与遗留）也做完了（计划 [`docs/superpowers/plans/2026-11-03-phase4-m5b-bench-legacy-plan.md`](superpowers/plans/2026-11-03-phase4-m5b-bench-legacy-plan.md)，任务 0 ～ 6；M5 的设计是 [`docs/superpowers/specs/2026-11-02-phase4-m5-auto-quic-block-bench-design.md`](superpowers/specs/2026-11-02-phase4-m5-auto-quic-block-bench-design.md)）：M1b 计划延后第 4 行遗留的三条用例（`Idle` 第一次 `poll_frame` 才起表、`Progress::restart`、重发之前那一处 `restart`）做了，`crates/rurge-engine/tests/bench.rs` 里十六个忽略的基准（B1 ～ B5 与 Q1）与一条守护读数解析的用例写了，release 下在一台 Windows 11 x86-64 开发机上跑了一遍、读数照实记下来；基准不作门禁，是一台机器上 release 的一次运行、不是 CI，读数在 [`docs/status.md`](status.md) 的阶段 4 / M5b 一节与计划的「执行期修正记录」。上面"下一步是 M5b（基准与遗留）的计划"以这一句为准；**M5 至此做完**，阶段 4 的六个里程碑还剩 M6（收尾与验收）；M5（M5a 与 M5b）的提交都在本地、CI 没有见过，下一步是项目所有者推送、读回那次 CI，之后是 M6（收尾与验收）的细化设计。2026-11-04，M6（收尾与验收）也做完了（计划 [`docs/superpowers/plans/2026-11-03-phase4-m6-acceptance-plan.md`](superpowers/plans/2026-11-03-phase4-m6-acceptance-plan.md)；设计 [`docs/superpowers/specs/2026-11-03-phase4-m6-acceptance-design.md`](superpowers/specs/2026-11-03-phase4-m6-acceptance-design.md)）：阶段 4 的需求逐句对照过代码，结论与证据在 [`docs/acceptance/phase4-acceptance.md`](acceptance/phase4-acceptance.md)（十张表 148 行）。三个数与第四个数并排写在它的「结论」一节：没有做完（已登记）4 句（P0 两句，随 M3c；非功能需求两句）、需求文字有问题 4 句（P0）、有意不同（已登记）2 句（P0 一句、非功能需求一句）、本机没有能红的用例 0 句；另有两句不属于阶段 4。功能需求还有两句 P0 没做完（FR-HTTP-07 的「jq 表达式」与「解压…」之 `br`、`zstd`，随 M3c，等总设计 Q4），非功能需求另有 NFR-01 与 NFR-11 两句。**需求逐句对过代码不等于验收通过**：上面五条验收标准仍一条也没有验过，手工验收一项也没有做（阶段 4 的清单 68 项与阶段 1 ～ 3 的三份清单），总设计第 15 节的七条里只有第 6 条（需求逐句对照代码）满足、第 7 条（三平台 CI 绿）未满足——最近一次运行 41411445901（`a262d4c`）没有全绿，`a262d4c` 之后（含 M5、M6）的提交 CI 没有见过。上面「下一步是项目所有者推送、读回那次 CI，之后是 M6（收尾与验收）的细化设计」以这一句为准：下一步是项目所有者推送、之后读回那次 CI。2026-11-09，M4b 任务 11、M5 与 M6 推送了两次（`6155c17`、`74b13bd`），CI 运行 41942769682（2026-11-05）与 42591636752（2026-11-09）在三个平台上编译了阶段 4 的全部代码，两次都没有全绿：前一次在 macOS 上失败一条不是阶段 4 的用例，后一次在 Linux 上失败一条阶段 4 的用例（`map_local_streams_a_file`），照源码读，原因都在用例一侧（见 [`docs/status.md`](status.md) 的「M5 与 M6 推送之后的 CI」）；两次各取全绿的平台拼起来，阶段 4 的用例在三个平台上都通过过。上面 M5a、M5b 两句里的「CI 没有见过」与上一句的「总设计第 15 节的七条里只有第 6 条（需求逐句对照代码）满足、第 7 条（三平台 CI 绿）未满足——最近一次运行 41411445901（`a262d4c`）没有全绿，`a262d4c` 之后（含 M5、M6）的提交 CI 没有见过」以这一句为准：第 4 条（大小限制）、第 5 条（抓包经 API 读取）与第 6 条满足，第 1、3 条还缺 jq，第 2 条还缺手工验收，第 7 条仍未满足（没有一次三个平台全绿、编译了阶段 4 全部代码的运行）；后一次失败的那一条修在本地、CI 没有见过，下一步是项目所有者推送、之后读回那次 CI。2026-12-16，第 22 次 CI 运行 49743528573（`6e08aad`，总耗时 16 分 12 秒）在 Linux、macOS、Windows 三个平台上**一次性全绿**（`bench` 与三平台 `check` 均 0 错误，含 `4d10dd4` 修正后的 `map_local_streams_a_file`），总设计第 15 节第 7 条（三平台 CI 绿）由此**满足**——上一句里的「第 7 条仍未满足」「后一次失败的那一条修在本地、CI 没有见过」以这一句为准；第 1、3 条仍缺 jq，第 2 条仍缺手工验收，手工验收清单仍一项未做。

### 阶段 5：脚本与模块

- **目标**：社区脚本与模块原样运行。
- **范围**：FR-CFG-13；FR-SCR-01 ～ 07、09、10；FR-MOD-01；FR-RULE-01（SCRIPT）；FR-DNS-05（`script:`）。
- **交付物**：JavaScript 引擎集成、API 绑定、脚本调度、模块叠加引擎。
- **验收标准**：脚本样本集（覆盖七种类型与主要 API）运行结果与预期一致；模块样本叠加后的有效配置与快照一致；`{{{参数}}}` 与 `%APPEND%` / `%INSERT%` 用例通过；超时与并发限制生效。
- **状态（2026-11-13）**：M1（模块）做完了，M1a（读与叠加）与 M1b（管理）两份计划的任务都做完了（设计 [`docs/superpowers/specs/2026-11-12-phase5-m1-modules-design.md`](superpowers/specs/2026-11-12-phase5-m1-modules-design.md)，计划 [`docs/superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md`](superpowers/plans/2026-11-12-phase5-m1a-module-overlay-plan.md) 与 [`docs/superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md`](superpowers/plans/2026-11-13-phase5-m1b-module-management-plan.md)）：M1a 的提交是 `44511a0` ～ `1c20445`，M1b 的从 `601c884` 到 M1b 的收尾（任务 5 的文档提交）。交付物里的「模块叠加引擎」有了：本地与 URL 安装的 `.sgmodule` 按名字逐个叠到 Profile 上，参数值存在数据目录的 `modules.json` 里，`rurge check --effective` 打印叠加之后的配置；验收标准里的「模块样本叠加后的有效配置与快照一致」与 `{{{参数}}}`、`%APPEND%` / `%INSERT%` 的用例有了（`tests/modules/` 的十二个例子），超时与并发限制、脚本样本集与其余各条还没有开始（M2 起等所有者回答总设计 Q1：rquickjs 的三个包要从 crates.io 下载）。**验收没有做**：M1 的提交都在本地、CI 没有见过（远端 `main` 停在 `74b13bd`），门禁 95 / 5606 / 0 / 33 是一台 Windows 11 x86-64 开发机上的一次运行、不是 CI；`#[cfg(unix)]` 的文件权限本机编译不到；手工验收一项也没有做（[`docs/acceptance/phase5-manual.md`](acceptance/phase5-manual.md) 十二项）。细节与交接在 [`docs/status.md`](status.md) 的阶段 5 / M1 一节。
- **状态（2026-11-14）**：M2a（脚本里不要引擎的部分）做完了（设计 [`docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`](superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md)，计划 [`docs/superpowers/plans/2026-11-13-phase5-m2a-script-no-engine-plan.md`](superpowers/plans/2026-11-13-phase5-m2a-script-no-engine-plan.md)，任务 0 ～ 8）：`[Script]` 读进类型并给出诊断，cron 的表达式在载入时读，本机的脚本每次载入读一遍、URL 的脚本登记成外部资源，`scripting` 开关与 `GET /v1/scripting`；新 crate `rurge-script` 里的 cron 时间表、`$persistentStore` 的存放、日志文件与运行器写好了、没有接到守护进程上。**还没有任何脚本会运行**：交付物里的「JavaScript 引擎集成」与「API 绑定」从 M2b 起才有（M2b 等所有者回答总设计 Q1），「脚本调度」的时间表与运行器写好了、还没有接上；验收标准里的「脚本样本集」与「超时与并发限制」都还没有能跑的。**验收没有做**：M2a 的提交都在本地、CI 没有见过，门禁 97 / 5680 / 0 / 33 是一台 Windows 11 x86-64 开发机上的一次运行、不是 CI；`#[cfg(unix)]` 的文件权限本机编译不到。细节与交接在 [`docs/status.md`](status.md) 的阶段 5 / M2a 一节。
- **状态（2026-11-16）**：M3a（HTTP、规则与 DNS 的挂接里不要引擎的部分）做完了（设计 [`docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md`](superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md)，计划 [`docs/superpowers/plans/2026-11-16-phase5-m3a-script-hooks-plan.md`](superpowers/plans/2026-11-16-phase5-m3a-script-hooks-plan.md)，任务 0 ～ 5）：`SCRIPT` 规则与 `[Host]` 的 `script:` 引用的脚本名在载入时检查（`E0025`、`E0026`），规则求值、DNS 查找与 HTTP 引擎的请求、应答两侧各有一个经注入的宿主跑脚本的挂点，由用例里的替身测过。**还没有任何脚本会运行**：宿主在生产里没有注入（M3b，在 M2b 之后；M2b 等所有者回答总设计 Q1），`SCRIPT` 规则照旧不匹配、`script:` 照旧跳过、HTTP 引擎不为脚本停下。**验收没有做**：M3a 的提交都在本地、CI 没有见过，门禁 97 / 5768 / 0 / 33 是一台 Windows 11 x86-64 开发机上的一次运行、不是 CI；挂点没有经过真的脚本与真的浏览器。细节与交接在 [`docs/status.md`](status.md) 的阶段 5 / M3a 一节。
- **状态（2026-12-15）**：M4a（其余的全局 API，不要引擎的部分）做完了（设计 [`docs/superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md`](superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md)，计划 [`docs/superpowers/plans/2026-12-15-phase5-m4a-global-apis-no-engine-plan.md`](superpowers/plans/2026-12-15-phase5-m4a-global-apis-no-engine-plan.md)，任务 0 ～ 6）：`$network` 补齐三平台 IPv6、DNS 与隐私地址静默刷新（仅 `FakeHost` 测过），`rurge-script` 完成 `ScriptHost` 接口、128 MiB 流式 `ungzip`、内存 Cookie 罐与 WebAPI 纯 Rust 核心（FR-SCR-05），`rurge-engine` 完成 `Engine::attach_control` 与 `EngineScriptHost`（`$network`、`$utils`、`$surge` 九个方法、`$notification` 与 FR-SCR-10 防环、`$httpClient` 照 2026-12-15 手册按 64 并发与 `trailers` 实现，不加新第三方包、`Cargo.lock` 仍是 521 包）。**还没有任何脚本会运行**：JS 全局绑定在 M4b（在 M2b 之后，M2b 等所有者回答总设计 Q1）。**验收没有做**：M4a 的提交都在本地、CI 没有见过，门禁 97 / 5869 / 0 / 33 是一台 Windows 11 x86-64 开发机上的一次运行、不是 CI；三平台 IPv6 读取未在真机验证，没有经过真的脚本与真的浏览器。细节与交接在 [`docs/status.md`](status.md) 的阶段 5 / M4a 一节。
- **状态（2026-12-16，第 20 次 CI）**：`ea45139`（阶段 4 / M6 任务 11 `4d10dd4` 与阶段 5 / M1 ～ M4a 全部）推送后，第 20 次 CI 运行（49690864370）在 Linux、macOS、Windows 三个平台上编译并跑过全部阶段 1 ～ 5 用例及 `#[cfg(unix)]` 文件权限（`bench` 与 `macos-latest` 全绿；`ubuntu-latest` 与 `windows-latest` 仅因上游 `Vincent-bin/masque-server` 返回 404 与 Windows Git Bash 移除 `unzip` 导致互操作参照安装失败，rurge 自身代码与测试三平台 0 失败，CI 修复见 `5762b79`）。上面 M1 ～ M4a 各行中「提交都在本地、CI 没有见过」「`#[cfg(unix)]` 编译不到」以本条为准；手工验收一项未做、尚无脚本会运行、M2b / M3b / M4b 仍等总设计 Q1 照旧。细节见 [`docs/status.md`](status.md)「第 20 次 CI 运行」。
- **状态（2026-12-16，第 21 次 CI）**：`854dc86`（含 `5762b79` 的 CI 修复）推送后，第 21 次 CI 运行（49706728575）中 `bench`、`ubuntu-latest` 与 `macos-latest` 全部全绿，阶段 5 / M1 ～ M4a 全部用例与 `#[cfg(unix)]` 文件权限在两个 Unix 平台取得全绿证据；`windows-latest` 的 5 个 `.zip` 参照安装与全工作区业务测试均通过，仅失败 1 条阶段 2 互操作用例（`sing_box :: http_connect_with_and_without_credentials`，因 `sing-box` 鉴权失败后 `CloseOnHandshakeFailure` 设 `SO_LINGER(0)` 发 RST 的回环竞态，已修在 `9cdfad5`）。手工验收一项未做、尚无脚本会运行、M2b / M3b / M4b 仍等总设计 Q1 照旧。细节见 [`docs/status.md`](status.md)「第 21 次 CI 运行」。
- **状态（2026-12-16，第 22 次 CI，三平台全绿）**：`6e08aad`（含 `9cdfad5` 的互操作竞态修正）推送后，第 22 次 CI 运行（49743528573，总耗时 16 分 12 秒）在 Linux、macOS、Windows 三个平台上**一次性全绿**（`bench` 2 分 7 秒与三平台 `check` 均 0 错误），阶段 4 全部代码（含 `4d10dd4`，阶段 4 总设计第 15 节第 7 条由此满足）与阶段 5 / M1 ～ M4a 全部用例及 `#[cfg(unix)]` 文件权限均获单次三平台全绿证据。手工验收一项未做、尚无脚本会运行、M2b / M3b / M4b 仍等总设计 Q1 照旧。细节见 [`docs/status.md`](status.md)「第 22 次 CI 运行」。
- **状态（2026-12-17，M2b 本地完成，CI 尚未运行）**：项目所有者批准阶段 5 总设计 Q1 后，M2b（脚本引擎与运行，设计 [`docs/superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md`](superpowers/specs/2026-11-13-phase5-m2-script-runtime-design.md)，计划 [`docs/superpowers/plans/2026-12-16-phase5-m2b-script-engine-plan.md`](superpowers/plans/2026-12-16-phase5-m2b-script-engine-plan.md)，任务 0 ～ 4）做完了（M1、M2a、M2b、M3a、M4a 均已完成；M3b、M4b 与 M5 仍待做）：`rquickjs 0.14.0`（QuickJS-NG，MIT）通过五条硬要求冒烟（`Cargo.lock` 521 -> 525：3 个活跃 MIT 包 + 1 个未参与编译的弱特性条目 `relative-path 2.1.0` `MIT OR Apache-2.0` + `rurge -> rurge-script` 工作区边），实现 `QuickJs` 执行者、定时器与事件循环、M2 全局对象（`$environment`、`$script`、`$argument`、`$done`、`console.log`、`setTimeout`/`clearTimeout`、`$persistentStore`、`$cronexp`/`$event`）、`CronDriver`、`GET /v1/scripting` `"runs"` 计数、`--script-concurrency` / `--script-memory-limit` 与真实守护进程端到端。**现在 `cron` 与三种 `event` 脚本（`engine-started`、`profile-reloaded`、`network-changed`）会在 `rurge run` 中真实运行**；`http-request` / `http-response` / `rule` / `dns` 挂接（M3b）、M4b 全局与 WebAPI JS 绑定及 `notification` 事件分派、`generic` 手动/面板运行（阶段 6）仍待做。**验收没有做**：M2b 提交只在本地分支 `phase5-m2b`，**CI 尚未运行过 M2b**（Linux 与 macOS 上 QuickJS-NG C 编译尚未在 CI 验证）；门禁 `98 / 5903 / 0 / 33` 是一台 Windows 11 x86-64 开发机上的一次运行、不是 CI；手工验收清单（[`docs/acceptance/phase5-manual.md`](acceptance/phase5-manual.md) 新增 `M2/1` ～ `M2/6`，共 18 项）一项也没有做。细节与交接在 [`docs/status.md`](status.md) 的阶段 5 / M2b 一节。
- **状态（2026-12-17，第 23 次 CI，三平台全绿）**：`phase5-m2b` 快进合并回 `main` 并推送至 `cb34b01` 后，第 23 次 CI 运行（50006142648）在第 2 次重跑失败任务后**三个平台全绿**（第 1 次尝试 18 分 54 秒：`bench` 1 分 46 秒、`ubuntu-latest` 12 分 20 秒与 `windows-latest` 18 分 49 秒均 0 错误通过，`macos-latest` 因 GitHub 托管 runner 分配故障被取消、0 代码错误；第 2 次尝试 13 分 45 秒：`macos-latest` 13 分 39 秒 0 错误通过，摘要 0 errors）。上面 M2b 一行中「只在本地分支 `phase5-m2b`，CI 尚未运行过 M2b」以本条为准：`rquickjs 0.14.0` / `rquickjs-sys 0.14.0` 在 Rust 1.89.0 下的三平台 C 编译及全部 M2b 单元、冒烟与守护进程端到端用例均已获三平台全绿 CI 证据。仍待做：M3b 挂接、M4b 全局与 WebAPI JS 绑定及 `notification` 分派、M5 验收、阶段 6 `generic` 手动/面板运行与手工验收清单（[`docs/acceptance/phase5-manual.md`](acceptance/phase5-manual.md) 共 18 项一项未做）。细节见 [`docs/status.md`](status.md)「第 23 次 CI 运行」。
- **状态（2026-12-18，M3b 本地完成，CI 尚未运行）**：M3b（HTTP、规则与 DNS 的挂接上引擎，设计 [`docs/superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md`](superpowers/specs/2026-11-15-phase5-m3-script-hooks-design.md)，计划 [`docs/superpowers/plans/2026-12-17-phase5-m3b-script-hooks-engine-plan.md`](superpowers/plans/2026-12-17-phase5-m3b-script-hooks-engine-plan.md)，任务 0 ～ 4）做完了（M1、M2a、M2b、M3a、M3b、M4a 均已完成；M4b 与 M5 仍待做）：`rurge-script` 新增 `Value`（零拷贝 `bytes::Bytes`，`Cargo.lock` 保持 525 包，仅 `rurge-script` 增工作区已有 `bytes`）、6 变体 `Input`、`Report`（含 16 行封顶 `debug=true` 日志与防二次截断）、私有 JS 互换闭包（8192 字节分块无 `unsafe` latin1 往返与对象头大小写无关 `Proxy`）与重入/打断安全的 `$done` 采集；`rurge-engine` 实现每代 `ScriptHooks` 并在首代与重载经共享 `EngineShared::{scripts, scripting_on}` 注入规则引擎、DNS 解析器与 HTTP 引擎、接入 `IN_SCRIPT_HTTP` 防递归死锁、修复 `Engine::choose_policy_with` 转发规则决策 `notes` 至请求记录，同时消除 M3a 延后的 `X2`（无重写节即可 `https://` 改目标）与重构 `Resolver` 两处在途合并为单锁 `HashMap::entry`；`W0013` 移除 `SCRIPT`、`W0027` 退役，离线 `rurge rule match --explain` 与 `rurge dns lookup --trace` 给出仅守护进程运行提示。**现在 `cron`、三种 `event`、`http-request`、`http-response`、`SCRIPT` 规则与 `[Host] script:` 均会在 `rurge run` 中真实运行**；M4b 全局与 WebAPI JS 绑定及 `notification` 事件分派、阶段 6 `generic` 手动/面板运行、阶段 4 / M3c 的 `br`/`zstd` 解压仍待做。**验收没有做**：M3b 提交只在本地分支 `phase5-m3b`，**CI 尚未运行过 M3b**；门禁 `98 / 5927 / 0 / 33` 是一台 Windows 11 x86-64 开发机上的一次运行、不是 CI；手工验收清单（[`docs/acceptance/phase5-manual.md`](acceptance/phase5-manual.md) 新增 `M3/1` ～ `M3/6`，共 24 项）一项也没有做。细节与交接在 [`docs/status.md`](status.md) 的阶段 5 / M3b 一节。
- **状态（2026-12-18，第 24 次 CI）**：`phase5-m3b` 快进合并回 `main` 并推送至 `02e04e7` 后，第 24 次 CI 运行（50237187967，总耗时 18 分 19 秒）在 Linux、macOS、Windows 三个平台上编译并通过全部 M3b 代码、单锁在途合并与真实脚本端到端用例（`bench` 1 分 47 秒、`macos-latest` 14 分 51 秒与 `windows-latest` 18 分 15 秒均 0 错误全绿）；本次运行未全绿仅因 `ubuntu-latest`（14 分 11 秒）失败 1 条阶段 2 旧用例（`-p rurge-engine --test udp :: an_association_has_at_most_1024_flows`，单线程回环连发 1,025 个 UDP 数据报冲溢 Linux 默认 `SO_RCVBUF` 静默丢包，与 M3b 无关，已修在本地 `f177ad5`，本机 Windows 20/20 循环与门禁 `98 / 5929 / 0 / 33` 通过，Linux CI 实效待下次推送确认）。上面 M3b 一行中「只在本地分支 `phase5-m3b`，CI 尚未运行过 M3b」以本条为准；M3b 单次三平台全绿 CI 证据、M4b 全局与 WebAPI JS 绑定及 `notification` 分派、M5 验收、阶段 6 `generic` 手动/面板运行与手工验收清单（[`docs/acceptance/phase5-manual.md`](acceptance/phase5-manual.md) 共 24 项一项未做）仍待完成。细节见 [`docs/status.md`](status.md)「第 24 次 CI 运行」。
- **状态（2026-12-21，第 25 次 CI）**：`main` 推送至 `85c32f7`（含 `f177ad5`）后，第 25 次 CI 运行（50700520448，总耗时 16 分 35 秒）中 `bench`（1 分 44 秒）、`ubuntu-latest`（10 分 32 秒，0 错误——证实 `f177ad5` 在 Linux CI 生效）与 `windows-latest`（16 分 30 秒）均全绿；本次运行仍未全绿仅因 `macos-latest`（15 分 4 秒）失败 1 条阶段 3 / M2 旧用例（`-p rurge-engine --test process :: a_rule_waits_for_the_lookup`，macOS arm64 负载下 50 ms 假查找竞态 200 ms `PROCESS_WAIT` 墙钟上限且 `refused_by_http` 的 `read_to_end` 被 `echo_server` 挂死 5 秒，与 M3b 无关，已修在本地 `4c58d0c`，本机 Windows 20/20 精确与串行循环及全量门禁 `98 / 5930 / 0 / 33` 通过，macOS CI 实效待下次推送确认）。第 24、25 次各取全绿平台拼起来，M3b 已在三个平台均全绿通过过；单次三平台全绿 CI 证据、M4b、M5 验收、阶段 6 `generic` 手动/面板运行与手工验收清单（共 24 项一项未做）仍待完成。细节见 [`docs/status.md`](status.md)「第 25 次 CI 运行」。
- **状态（2026-12-21，第 26 次 CI）**：`main` 推送至 `99fc1a4`（含 `4c58d0c`）后，第 26 次 CI 运行（50722821317，总耗时 17 分 48 秒）中 `bench`（1 分 37 秒）、`ubuntu-latest` 与 `macos-latest`（0 错误——证实 `4c58d0c` 在 macOS CI 生效）均全绿；本次运行仍未全绿仅因 `windows-latest` 失败 1 条阶段 1 / M5b 旧用例（`-p rurge-engine --test profile_sources :: a_move_is_not_lost_when_its_source_is_registered_again`，Windows NTFS 约 15.6 ms 粗时钟 `mtime` 滞后于高精度 `fetched_at` 致源被误注销，与 M3b 无关，已修在本地 `d727f3d`，本机 Windows 20/20 循环与全量门禁 `98 / 5930 / 0 / 33` 通过，Windows CI 实效待下次推送确认）。第 24 ～ 26 次连续三次运行中 M3b 在三平台均 0 失败；单次三平台全绿 CI 证据、M4b、M5 验收、阶段 6 `generic` 手动/面板运行与手工验收清单（共 24 项一项未做）仍待完成。细节见 [`docs/status.md`](status.md)「第 26 次 CI 运行」。
- **状态（2026-12-21，第 27 次 CI）**：`main` 推送至 `d418bf4`（含 `d727f3d`）后，第 27 次 CI 运行（50761002236，总耗时 20 分 11 秒）中 `bench`（1 分 44 秒）、`macos-latest` 与 `windows-latest`（0 错误——证实 `d727f3d` 在 Windows CI 生效）均全绿；本次运行仍未全绿仅因 `ubuntu-latest` 失败 1 条阶段 2 互操作用例（`-p rurge-interop --test xray :: vmess_udp_with_either_cipher`，`Reference::wait_ready` 在 `xray` 启动完成前误判就绪，与 M3b 无关，已修在本地 `e89f985`，本机 Windows `rurge-interop` 46/46 单测与全量门禁 `98 / 5931 / 0 / 33` 通过，三平台真 `xray` 实效待下次推送确认）。第 24 ～ 27 次连续四次运行中 M3b 在三平台均 0 失败；单次三平台全绿 CI 证据、M4b、M5 验收、阶段 6 `generic` 手动/面板运行与手工验收清单（共 24 项一项未做）仍待完成。细节见 [`docs/status.md`](status.md)「第 27 次 CI 运行」。
- **状态（2026-12-21，第 28 次 CI，三平台全绿）**：`main` 推送至 `32f33c7`（含 `e89f985`）后，第 28 次 CI 运行（50779843201，2026-12-21 运行、2026-12-22 读回，第 1 次尝试、零重跑，总耗时 16 分 59 秒）在 Linux、macOS、Windows 三个平台上**一次性全绿（Success，0 errors）**——`bench`（2 分 6 秒）与三平台 `check` 全部 0 错误通过。阶段 5 / M3b 全部代码、单锁在途合并与真实 `QuickJs` 端到端用例，以及 `f177ad5` / `4c58d0c` / `d727f3d` / `e89f985` 四处旧测试修正（含三平台真实 `xray v26.3.27` 进程）均已获单次三平台全绿 CI 证据（仓库历史上第 6 次三平台全绿）。仍待做：M4b 全局与 WebAPI JS 绑定及 `notification` 分派、M5 验收、阶段 6 `generic` 手动/面板运行与手工验收清单（[`docs/acceptance/phase5-manual.md`](acceptance/phase5-manual.md) 共 24 项一项未做）。细节见 [`docs/status.md`](status.md)「第 28 次 CI 运行」。
- **状态（2026-12-22，M4b）**　[QuickJS 全局绑定与通知事件](superpowers/plans/2026-12-22-phase5-m4b-global-apis-engine-plan.md)已接入守护进程。FR-SCR-04 的并发数依 [M4 设计第 16 节](superpowers/specs/2026-12-15-phase5-m4-global-apis-design.md)与[脚本 API 手册](https://manual.nssurge.com/scripting/api.html)从 20 更新到 64。当前覆盖范围见 [API 说明](api/phase5.md)。M5 和手工验收尚未完成。

- **状态（2026-12-28，M5）**　[本地验收记录](acceptance/phase5-acceptance.md)对照了七类脚本、模块快照、运行限制与相关需求。按项目所有者对 Q5 的决定，FR-CFG-08 暂保留 `22` 与 `5.7.0`，验收后再议。当前分支的三平台 CI 和 28 项手工检查尚未完成。手动触发与面板仍在阶段 6。
- **2026-12-29，FR-SCR-03 补遗**　直接应答可附带尾部字段，应答脚本在 `requires-body=true` 时可以读写。仅向 HTTP/2 客户端发送，开启抓包后可在详情查看最终字段。见[接口说明](api/phase5.md#response-trailers)。

### 阶段 6：API、Dashboard 与工具

- **目标**：完整的控制面与可观测性。
- **范围**：FR-CFG-15（完整）；FR-OUT-14；FR-GRP-08；FR-RULE-10 ～ 13；FR-DNS-11（CLI）；FR-SCR-04（剩余）、08；FR-MOD-02、03；FR-NET-08；FR-OBS-02 ～ 09（完整）。
- **交付物**：全部 HTTP API、Web Dashboard、CLI 全集、Logbook、通知、指标、诊断命令、服务安装。
- **验收标准**：至少一个现有第三方 Surge Web 面板无需修改即可连接并正常显示；CLI 覆盖清单 10.3 全部"同名"命令；Prometheus 能抓取指标；通知在三平台弹出；Logbook 记录事件并可远程读取。
- **2026-12-29，M1**　FR-SCR-08 的[手动执行接口](api/phase6.md)支持传入文本模拟七种类型、按名执行 cron、事件和 generic 脚本。手动事件名为 `manually`。
- **2026-12-29，M1 补充**　对照[第三方面板](reports/2026-12-29-phase6-dashboard-survey.md)，给活动和最近请求添加五个显示字段。FR-OBS-02 还需继续对齐其他端点和响应结构。
- **2026-12-29，M2**　FR-MOD-03 的[信息面板](api/phase6.md#panels)支持静态内容、generic 按钮刷新和打开时到期刷新。FR-SCR-04 已接入面板 `$input` 与 `$trigger`。FR-OBS-02、03 已有同源双语面板页及鉴权接口。图标只映射部分名称，完整 Dashboard 选型见 Q4。
- **2026-12-29，M3**　FR-SCR-04 的 [`$httpAPI`](api/phase6.md#script-http-api) 复用 FR-OBS-02 的部分 JSON 接口，无需开启 HTTP 监听。按脚本来源限制可用路径，阻止再次触发脚本。
- **2026-12-30，M4**　FR-OBS-02、05 已提供 [Prometheus 指标、网卡流量和速率历史](api/phase6.md#metrics)。Windows 本机已用 Prometheus 抓取全部 10 项指标。网卡归属优先采用首跳实际绑定，缺少绑定信息时按回环、默认网卡或未知处理。
- **2026-12-30，M5**　FR-OBS-04、08 的 [`rurge watch speed`](api/phase6.md#watch-speed) 已支持实时上传和下载速率、逐行 JSON、指定行数及旧版流量接口。交互模式及其他诊断命令仍按清单 10.3 继续。
- **2026-12-30，M6**　FR-OBS-04、FR-SCR-08 的[脚本命令](api/phase6.md#script-cli)已接入运行中实例。`rurge script list` 列出当前配置的脚本，`rurge script run <名称>` 立即执行指定 cron。两条命令都支持 `--json`。
- **2026-12-30，M7**　FR-OBS-04、FR-SCR-06 的 [`rurge script-log`](api/phase6.md#script-log) 支持按脚本名和可选的会话 ID 查询单次执行的日志。通过受鉴权的 HTTP API 读取近期快照，支持 `--json`。
- **2026-12-31，M8**　FR-OBS-04、FR-RULE-09、FR-GRP-06 的[出站命令](api/phase6.md#routing-cli)已支持查询和切换模式、设置或清除全局策略、列举组及成员、手选成员和清除临时覆盖。
- **2026-12-31，M9**　FR-OBS-04 的[控制命令](api/phase6.md#control-password)可用 `-r` 指定 IP 和端口，通过 `--password-stdin` 读取首行密码或设置 `RURGE_CLI_PASSWORD`。保留原有 `--key`、`RURGE_API_KEY` 和配置密钥。
- **2026-12-31，M10**　FR-OBS-04、FR-IN-04 的[运行时开关命令](api/phase6.md#feature-cli)支持查询和设置系统代理、增强模式、MITM、HTTP 抓包、重写和脚本。`feature get` 返回实际状态，`feature set` 确认守护进程已接受指令。
- **2027-01-01，M11**　FR-OBS-04、FR-OBS-08、FR-DNS-11 的[网络诊断命令](api/phase6.md#network-cli)支持用 `geoip` 查询实例所用数据库的国家、ASN、组织与构建时间，用 `flush dns` 清理实例内的 DNS 缓存。`dns trace` 仍待实现。
- **2027-01-02，M12**　FR-OBS-04、FR-CFG-14、FR-CFG-05 的[外部资源与托管配置更新命令](api/phase6.md#resource-cli)支持查看状态、按键更新、批量更新远程资源和更新唯一的托管配置。批量更新时保留各键的结果，任一失败就退出 1。

### 阶段 7：网关与服务端能力

- **目标**：作为家庭网关与服务器使用。
- **范围**：FR-IN-11 ～ 13；FR-NET-01 ～ 07；FR-RULE-01（DEVICE-NAME / MAC-ADDRESS）。
- **交付物**：网关模式、设备管理、DHCP、端口转发、MTProto 服务器、Snell 服务器。
- **验收标准**：局域网设备以 rurge 为网关与 DNS 后按规则分流并出现在设备表；DHCP 分配与静态排除正确；Telegram 客户端经 MTProto 代理正常；端口转发通过。

### 阶段 8：桌面 GUI

- **目标**：面向普通用户的桌面客户端。
- **范围**：FR-OBS-11；GUI 的功能范围在该阶段的设计文档中定义（托盘、策略组切换、请求查看、配置编辑、模块与脚本管理）。
- **验收标准**：三平台安装包；GUI 全部操作通过 HTTP API 完成，不引入第二套控制通道。

### 远期评估

Tailscale 策略、Ponte 替代方案、Metered Network Mode、Snell v6 与 v5 的 QUIC Proxy Mode、Windows 网关模式。每项以单独的评估文档决定是否进入路线图。其中三项已有评估（阶段 2，FR-OUT-15，`docs/reports/2026-10-08-phase2-feasibility-snell-v6-quic-tailscale.md`），都没有进入路线图：Tailscale 的原生支持等官方的 Rust 库成熟后复评，眼下经本机 tailscaled 的 SOCKS5 以 `socks5` / `external` 策略接入；Snell v6 技术上可行，等正式版并需项目所有者对"照逆向所得实现"表态；v5 的 QUIC Proxy Mode 不做（Surge 在 v6 已取消），有明确的用户需求时再评估。

---

## 8. 验收与测试策略

| 层次 | 内容 | 工具 / 方式 |
| --- | --- | --- |
| 单元测试 | 解析器、规则匹配、Host List、子网表达式、DNS 缓存、策略组算法、重写规则、脚本 API 绑定 | `cargo test` |
| 快照测试 | 配置解析结果、模块叠加后的有效配置、`rurge check` 输出 | `insta` 或等价 |
| 属性测试 | 规则引擎（随机规则集 + 随机请求的一致性）、Host List 匹配、IP 前缀树 | `proptest` |
| 集成测试 | 每种出站协议分三层：封帧向量与单元测试、仓库内的回环测试服务器、对参考实现（shadowsocks-rust、Xray、sing-box、OpenSSH、Snell 官方二进制等）的互操作测试；DoH / DoT / DoQ 服务器；MITM 对本地 HTTPS 服务器 | 参考二进制作为回环子进程拉起，不使用 Docker；本机缺失时跳过，CI 三平台安装固定版本、缺失即失败（阶段 2 设计文档第 13 节） |
| 兼容性语料库 | 收集公开的社区 Surge 配置、模块、脚本、规则集（脱敏），每次提交回归加载与快照 | 仓库内 `tests/corpus/` |
| 黄金测试 | 手册中的每个代码示例转化为测试用例，覆盖规则、重写、脚本、DNS 映射 | 由兼容性清单逐条对应 |
| 性能基准 | 转发吞吐、规则匹配、DNS、fake-IP、内存 | `criterion` + 专用基准程序 |
| 平台矩阵 | Windows / Linux / macOS 构建、单元测试、CLI 冒烟 | GitHub Actions |
| 手工验收 | 每阶段验收标准中需要真实网络环境的项目（增强模式、系统代理、通知、网关） | 阶段结束时的验收清单 |
| 对照验证 | 有条件时与 Surge Mac 实机对比同一配置下的行为，差异登记到清单 | 人工 |

---

## 9. 风险与开放问题

### 9.1 风险

| 编号 | 风险 | 影响 | 应对 |
| --- | --- | --- | --- |
| R1 | 非公开的协议与算法（Snell v6 与 v5 的 QUIC Proxy Mode、Surge 的 Gecko、smart 组评分） | 无法完全一致 | 近似实现并在清单标注差异；Snell v4 / v5 依公开描述实现、以对参考服务端的互操作为准（阶段 2 M6b），v6 已评估（阶段 2 的可行性报告，FR-OUT-15）：技术上可行，阶段 2 不实现，等正式版并需项目所有者对"照逆向所得实现"表态，v5 的 QUIC Proxy Mode 不做；Gecko 照 Hysteria 官网的公开规范实现、以对 sing-box 的互操作为准（阶段 2 M7a），与 Surge 是否同一算法在手工验收里核对 |
| R2 | Windows 增强模式依赖 Wintun 驱动的分发与管理员权限 | 安装门槛与许可合规 | 阶段 3 确认 Wintun 再分发条款；提供安装向导。阶段 3 调研（`docs/reports/2026-10-16-phase3-tun-survey.md` 第 7 节）：官方签名的 `wintun.dll` 原样与只经 `wintun.h` 使用它的软件一起分发是许可允许的，能否嵌进可执行文件没有明文；rurge 不带、也不下载它，从可执行文件旁以绝对路径加载，发行包是否附带由项目所有者定（阶段 3 设计 P3-D17、Q3） |
| R3 | macOS 直接操作 utun 需要 root，且无法使用 Network Extension | 体验不如 Surge | 通过 launchd 以 root 运行守护进程，客户端与 GUI 以普通用户运行 |
| R4 | JavaScript 引擎选型：兼容性、性能、体积、WebAPI 支持之间的权衡 | 脚本兼容率 | 阶段 5 设计文档用脚本样本集对比候选引擎 |
| R5 | Surge HTTP API 的响应结构未在手册中定义 | 第三方面板兼容性 | 收集现有面板的请求样本与 Surge 实际输出；以兼容测试为准 |
| R6 | 范围过大导致阶段拖延 | 迟迟无可用版本 | 严格 P0 优先；每阶段结束发布可用版本 |
| R7 | 商标与法律 | 项目命名与描述 | README 免责声明；不分发 Surge 资源；协议实现只依据公开资料 |
| R8 | 依赖生态变化（QUIC、TUN、TLS 库） | 维护成本 | 通过 trait 抽象隔离第三方库 |

### 9.2 开放问题

| 编号 | 问题 | 建议 | 决定阶段 |
| --- | --- | --- | --- |
| Q1 | 数据目录与配置目录的具体布局（多 Profile、缓存、状态、日志） | 采用第 6 节默认目录，配置目录下每个 `.conf` 为一个 Profile | 1 |
| Q2 | rurge 是否回写配置文件（Surge 会在保存时迁移旧键） | 不回写；迁移只在内存中进行 | 1（已在 FR-CFG-02 采纳） |
| Q3 | `CORE_VERSION` 的报告策略 | FR-CFG-08 的递增方案 | 1，每阶段复核（阶段 2 的复核：上调到 22，M8-D18） |
| Q4 | Web Dashboard 技术栈：复用开源的 Surge 兼容面板还是自研 | 已[调研面板的许可证与完成度](reports/2026-12-29-phase6-dashboard-survey.md)，已在 Windows 浏览器验证部分流程，技术栈待项目所有者决定 | 6 |
| Q5 | Windows 网关模式的实现方式 | 阶段 7 评估 WinDivert 等方案 | 7 |
| Q6 | 是否提供 Surge 没有的 API（如 `GET /v1/panels`） | 允许以 `/v1/rurge/...` 命名空间扩展，不占用 Surge 路径 | 6 |
| Q7 | 用户态协议栈选型（smoltcp、自研或其他） | 阶段 2 的 WireGuard 出站先用 smoltcp（阶段 2 设计文档 D9）；阶段 3 设计（P3-D2）：TUN 的 TCP 用 smoltcp 0.12 按四元组分片、每连接的缓冲按总预算分配，M3 的第一个任务先过基准门槛（NFR-01 的 70%），达不到时换自写的 TCP 被动一端；内核 TCP + 地址改写不做；升到 0.14（要 Rust 1.91）由项目所有者定 | 2（M4）、3 |
| Q8 | 内置规则集 `SYSTEM` 在非 Apple 平台的取舍 | 保持与手册一致以便配置共享，但在文档中说明其在 Windows / Linux 上几乎不命中 | 1 |

---

## 附录 A：参考资料

- Surge 官方手册：<https://manual.nssurge.com/>（本文档成稿时依据 2026-09 版本的手册，现在对照的基线见文首的参考基线一行；章节：Getting Started、Profile、Rules、Policies、Policy Groups、DNS、HTTP Processing、Scripting、Features、Tools）
- RFC 9298（Proxying UDP in HTTP）、RFC 9297（HTTP Datagrams）— MASQUE 与 HTTP/2 CONNECT-UDP
- RFC 1928 / 1929 — SOCKS5 及用户名密码认证
- WireGuard 协议白皮书 — <https://www.wireguard.com/papers/wireguard.pdf>
- Shadowsocks AEAD 与 Shadowsocks 2022（SIP022）规范
- TUIC、Hysteria 2、AnyTLS、Trust Tunnel 的公开协议文档与参考实现
- MaxMind GeoLite2 数据库格式（mmdb）
- Wintun — <https://www.wintun.net/>
- 本项目：[README](../README.md)、[兼容性清单](surge-compatibility-matrix.md)
