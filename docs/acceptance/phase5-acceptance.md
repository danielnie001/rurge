# 阶段 5　脚本与模块验收记录

2026-12-28 完成首轮本地验收，2026-12-29 补充 HTTP 脚本尾部字段。Windows x86-64 MSVC，Rust 1.89.0。基线为 `2b512b9`，含本地 `phase5-m5` 工作区改动。范围按[总设计](../superpowers/specs/2026-11-12-phase5-scripting-modules-design.md)第 1、13、14 节及后续订正确定。复现方法见[测试说明](../testing.md)。

**版本决定**　按项目所有者对 Q5 的答复，保留 `CORE_VERSION=22`、`surge-version=5.7.0`、`surge-build=5007000`。最后一个值是兼容映射。验收后再决定是否启用新编码。

## 一、脚本样本与预期

[七类样本](../../crates/rurge-script/src/engine/tests/m5.rs)的 `seven_declared_types_return_the_expected_results` 为每个样本解析临时 Profile，读取本地脚本，断言解析出的类型和 `$script.type` 一致、`$trigger` 未设置、前一次运行的全局标记不可见，最后核对 `Done` 和 `$done` 的结构化结果。输入由测试直接构造。触发链路另由第三节的守护进程、引擎和协议测试验证。

| 类型 | 输入和操作 | 实测与预期相符 |
| --- | --- | --- |
| `http-request` | 对 `https://sample.test/products` 用 `X-Region` 读取小写字段 `x-region: tw` | 返回 URL `https://sample.test/products?region=tw` |
| `http-response` | 解析四件商品的 JSON，库存依次为 0、1、0、1 | 只留 id 1、3，次序和字段保持不变 |
| `http-response` 二进制 | `requires-body=true`、`binary-body-mode=true`，0 到 255 重复四次 | 脚本看到 `Uint8Array` 和二进制标记，交回 1,024 字节，逐字节相同 |
| `rule` | `shop.sample.test` 的目标端口为 443 | `{matched:true}` |
| `dns` | `$domain` 为 `sample.test` | `{address:"192.0.2.4"}` |
| `event` | `network-changed`、空 `data` | 查验名字和数据后，裸 `$done()` 得到空对象 |
| `cron` | `0 9 * * MON-FRI` | 表达式保持原文，零延迟定时器调用 `$done()` 返回空对象 |
| `generic` | 只有 `argument=staging`，检查没有其他类型的输入，再通过 Promise 转大写 | `{label:"STAGING"}`。无输入的 `Input::Generic` 只为测试编译，守护进程尚无启动入口 |

[环境探测](../../crates/rurge-engine/src/scripting/tests/m4b.rs)的 `m5_environment_probe_selects_surge_and_uses_its_host_apis` 按[引擎调研第 4 节](../reports/2026-11-12-phase5-js-engine-survey.md)独立编写。在单工作线程上触发 `engine-started`，预期识别为 Surge，写入并读回 `platform`，回环 GET 恰好一次、状态 200，通知日志包含 `Surge | ready`。其余宿主 API、WebAPI 的输入和断言见第三节。样本没有下载或运行社区代码。

### 全局 API 样本

以下用例在真实 QuickJS 中运行，使用现有的 M2b 和 M4b 样本。用例全名见第三节。网络服务全部位于回环地址。

| 用例 | 输入和操作 | 预期 |
| --- | --- | --- |
| 往返 | 用 POST 上传 `[1,0,255,2]` 的中间两个字节，使用完整头模式 | 读回 `[0,255]`，两个同名头分别保留，尾部字段名是 `grpc-status` |
| 往返 | PUT 上传含“世界”的对象，随后用 `fetch` 读 JSON | 状态 201，同名头合为 `a, b`，无尾部字段。第二个响应的 `ok` 与 `bodyUsed` 均为真 |
| 宿主 | 读空网络快照并用无效地址查 GeoIP、ASN 和组织 | Wi-Fi 名、IPv6 主地址、三个查询结果均为 `null`，DNS 是数组 |
| 宿主 | 将选择组 Pick 设为 REJECT，尝试 `proxy` 和 `direct`，重测选择组 | 读回 REJECT，前者失败、后者成功，选择组重测回调得到空对象 |
| 宿主 | 发布带嵌套选项的通知，省略副标题并给空正文，再在事件内尝试发通知 | 事件无副标题键，空正文和嵌套选项保留，重复发布抛出异常 |
| Web | UTF-8 中文与表情、BOM、二进制 Base64、重复 URL 参数 | 字符串与字节往返一致，默认去掉 BOM，参数排序保留同名次序 |
| Web | 调用随机数、摘要、HMAC 与 AES-GCM 接口 | 随机数写回原数组，校验摘要和签名，加解密往返相同，拒绝认证失败的数据 |

## 二、模块快照和限制

[模块样本](../../tests/modules/)由 [every_example_matches_its_snapshot](../../crates/rurge-config/tests/modules.rs) 枚举，对照 [12 份 insta 快照](../../crates/rurge-config/tests/snapshots/)中的有效配置、诊断和模块状态。文件名省略 `modules__modules__` 前缀和 `.snap` 后缀。

| 样本 | 检查内容 |
| --- | --- |
| `manual-mitm-all-hostnames` | 六个排除项在 `*` 前，原有 `skip-server-cert-verify = true` 保留 |
| `manual-game-console-snat` | `always-real-ip` 从 `*.lan` 开始，再追加 Nintendo、PlayStation 和两个 Xbox 模式 |
| `arguments` | `hostname = a.test`，大小写不同的 `{{{Host}}}` 和未声明的 `{{{nope}}}` 保留 |
| `append-insert` | General 的 `always-real-ip = *.lan, a.test`、`skip-proxy = s.test`，MITM 的 `hostname = n.test, a.test, m.test` |
| `rule-order`、`ruleset-merge`、`whole-sections`、`script-and-rules` | 多模块规则顺序、同名规则集、整节替换、脚本与规则同时叠加 |
| `installed-and-local`、`module-with-error`、`requirement`、`system-ios` | 本地与已安装来源、错误隔离、条件与平台限制 |

运行限制由 `rurge-script` 的 `runner.rs` 和 `engine.rs` 分别验证。`no_more_run_at_once_than_workers` 检查并发峰值，`a_queued_run_times_out_without_running` 检查等待超时的任务没有执行。`timeout_and_cancel_interrupt_running_and_waiting_scripts` 覆盖同步死循环和等待中断，`oom_and_stack_overflow_are_classified_correctly` 区分内存超限和递归栈异常。调度、内存和超时均有功能断言，第四节耗时只供观察。

## 三、需求逐句核对

按[需求第 4 节](../requirements.md)、总设计第 1.2、1.3、1.5 节拆分。相同的触发条件只计一次，交叉引用写在同一行。沿用[阶段 4 的判定](phase4-acceptance.md)，按行为计数。表中“差异”是有意不同，“待补”是没有做完，“文字”是需求与阶段划分有出入，“后续”是明确属于后续阶段，“缺用例”表示有代码但本机未验证对应行为。实机列指向[手工清单](phase5-manual.md)，全部待做，`—` 表示没有对应项。

共核对 90 项。其中 73 项有实现和测试证据，12 项有意不同，2 项需求文字与阶段划分有出入，3 项属于后续阶段。“待补”和“缺用例”各 0 项。用例覆盖到平台边界，不能代替实机验证。

路径从 `crates/` 起。`C`、`S`、`E`、`H`、`A`、`R` 分别为 `rurge-config`、`rurge-script`、`rurge-engine`、`rurge-http`、`rurge-api`、`rurge` 的 `src/`。用例名默认在同文件，其他常用位置如下。

- `CLI` 为 `rurge/tests/cli.rs`，`API` 为 `rurge-api/tests/api.rs`，`HTTP` 为 `rurge-engine/tests/http.rs`，`JS` 为 `E/scripting/tests/m4b.rs`，`样本` 为第一节的七类样本。
- `启动` 为 CLI 的 `daemon_runs_started_reloaded_network_cron_and_debug_scripts`，`挂接` 为 CLI 的 `daemon_runs_http_rule_and_dns_scripts_and_offline_cli_behaviors`。
- `请求`、`应答`、`解析` 分别为 HTTP 的 `m3b_http_request_script_respond_abort_retarget_https_headers_body_and_limits`、`m3b_http_response_script_body_rewrite_order_gzip_abort_and_h2_empty_body`、`m3b_rule_and_dns_scripts_with_cache_requires_resolve_and_reentrancy_guard`。
- `宿主` 为 JS 的 `globals_setters_retest_and_notification_delivery_do_not_block_the_only_worker`，`往返` 为 JS 的 `http_callbacks_and_fetch_round_trip_data_and_reenter_the_event_loop`。`Web` 为 `S/globals.rs` 的 `webapi_globals_in_real_quickjs`。

### 模块与配置

| 需求 | 行为 | 结论 | 代码与边界 | 用例 | 实机 |
| --- | --- | --- | --- | --- | --- |
| FR-CFG-13 | 元数据 name、desc、system、arguments、arguments-desc、requirement | 做了 | `C/module/read.rs` `header_of`、`refusal_of` 与 `A/routes/modules.rs` item | `the_header_is_the_hash_bang_lines_before_the_first_section`，API `modules_lists_what_the_load_found` | M1/1、7 |
| FR-CFG-13 | 参数按用户值、默认值、空串取值 | 做了 | `C/module/read.rs` substitute | `a_placeholder_takes_the_stored_value_then_the_default_then_nothing` | M1/2 |
| FR-CFG-13 | 区分大小写，未声明保留，单次代换 | 做了 | `C/module/read.rs` substitute | `placeholders_are_case_sensitive_and_undeclared_ones_stay`、`a_value_is_substituted_once` | M1/2 |
| FR-CFG-13 | %APPEND% 追加 | 做了 | `C/module/overlay.rs` joined | `append_joins_the_old_values_and_the_module_value`，快照 append-insert | M1/2 |
| FR-CFG-13 | %INSERT% 前插、原键缺失 | 做了 | `C/module/overlay.rs` joined | `insert_puts_the_module_value_first`、`a_marker_without_an_old_line_adds_the_value` | M1/2 |
| FR-CFG-13 | 行式节、整节替换与同名 Ruleset | 做了 | `C/module/overlay.rs` treatment、overlay | `ordered_lines_go_to_the_front_in_their_order`、`a_whole_section_replaces_every_section_of_its_name`、`ruleset_lines_join_the_first_section_of_their_name` | M1/1 |
| FR-CFG-13 | 禁止修改的节、MITM 键限制 | 做了 | `C/module/overlay.rs` `line_refused` | `sections_a_module_cannot_change_are_refused`、`mitm_takes_the_five_keys_and_refuses_the_others` | M1/8 |
| FR-CFG-13 | 平台限制映射、条件不满足跳过 | 做了 | `C/module/read.rs` `refusal_of`。mac 映射桌面，iOS 与 tvOS 跳过 | `only_mac_is_a_system_rurge_runs`、`the_requirement_of_a_module` | M1/7 |
| FR-CFG-13、FR-MOD-02 | 本地文件安装 | 差异 | `C/module/load.rs` `local_modules`。放到 Profile 同目录自动发现，不递归。install 命令只接受 URL | `only_files_ending_in_sgmodule_in_the_directory_itself_are_local_modules`，CLI `watch_reloads_when_a_local_module_is_added` | M1/1、11 |
| FR-CFG-13、FR-MOD-02 | URL 安装与缓存 | 做了 | `E/modules.rs` install，`A/routes/modules.rs` install | `install_keeps_the_text_and_registers_the_url`，API `install_downloads_the_module_and_reloads` | M1/3、4、12 |
| FR-CFG-13、FR-MOD-02 | 启用、禁用并重载 | 做了 | `E/modules.rs` `set_enabled`，`A/routes/modules.rs` `set_enabled` | API `post_modules_writes_the_settings_and_reloads`，CLI `module_enable_and_disable_change_the_state_and_reload` | M1/1 |
| FR-CFG-13、FR-MOD-02 | 主动更新，失败保留旧副本 | 做了 | `E/modules.rs` update，`A/routes/modules.rs` `refresh_module_resources` | `a_failed_update_keeps_the_module_it_had`，API `an_update_refreshes_the_resources_only_the_module_uses` | M1/5 |
| FR-CFG-13、FR-MOD-02 | 设置、移除参数并持久化 | 做了 | `E/modules.rs` `set_arguments`、`write_state` | `set_arguments_sets_and_removes_values`，API `arguments_are_set_and_unset_by_name` | M1/2、10 |
| FR-MOD-01 | 叠加顺序及失败隔离 | 做了 | `C/module/load.rs` lay | `modules_are_applied_in_the_order_of_their_names`、`a_module_with_an_error_is_not_applied_and_the_next_one_is` | M1/6、8 |
| FR-MOD-01 | 导出有效配置 | 做了 | `C/module/effective.rs` `render_effective`，check --effective | `the_effective_profile_of_design_9`，CLI `check_effective_prints_the_profile_in_effect` | M1/1 |
| FR-MOD-01 | 使用 profile diff | 文字 | 需求行只写阶段 5。总设计第 2.2 节将命令归阶段 6，目前只导出 | — | — |
| FR-MOD-02 | 列出可用和已启用模块 | 做了 | `A/routes/modules.rs` `modules_json`，`R/cli/module.rs` list | API `modules_lists_what_the_load_found`，CLI `module_list_and_show_never_print_a_value` | M1/1 |
| FR-MOD-02 | API 与 CLI 管理入口 | 做了 | `A/routes/modules.rs`、`R/cli/module.rs` run。`GET/POST` `/v1/modules` 列表与开关，安装、更新、移除、参数另走 `/v1/rurge/modules/*` | API `post_modules_writes_the_settings_and_reloads`，CLI `module_install_update_and_remove_print_what_they_did`、`module_set_and_unset_never_print_a_value` | M1/1–6 |
| FR-MOD-02 | 离线管理、Dashboard | 后续 | 阶段 6。当前管理命令需要守护进程 | CLI `module_commands_need_the_daemon` | — |
| FR-CFG-08 | 核心与脚本兼容版本 | 做了 | `R/capabilities.rs` current、`surge_version_for`，`S/globals.rs` `install_environment` | `current_core_version_is_in_surge_version_table`，启动 | M2/1 |
| FR-CFG-08 | 切换至 6009000 | 差异 | 项目所有者决定暂缓。继续按 22 判断条件，避免提前启用新特性 | 启动，断言 5.7.0 和 5007000 | M2/1 |

### 引擎、声明与运行

| 需求 | 行为 | 结论 | 代码与边界 | 用例 | 实机 |
| --- | --- | --- | --- | --- | --- |
| FR-SCR-01 | ES2020、Promise 与 async/await | 做了 | `S/engine.rs` `QuickJs::run`、`run_event_loop` | `rurge-script/tests/smoke.rs` `language_features_work`，样本 | M4/4 |
| FR-SCR-01 | 每次独立上下文 | 做了 | `S/engine.rs` `QuickJs::run` 每次新建 Runtime 和 Context | 样本，检查前一次运行的全局标记不可见 | — |
| FR-SCR-01 | 中断同步死循环和等待 | 做了 | `S/engine.rs` `QuickJs::run`、`run_event_loop` | `timeout_and_cancel_interrupt_running_and_waiting_scripts` | M2/5、6 |
| FR-SCR-01 | 并发默认 3，可设 1 到 64 | 做了 | `R/cli/run.rs` `parse_script_concurrency`、`S/runner.rs` work | `script_concurrency_and_memory_limit_parsers`、`S/runner.rs` `no_more_run_at_once_than_workers` | M2/5 |
| FR-SCR-01 | 排队计入时限，过期不运行 | 做了 | `S/runner.rs` queue、work | `a_queued_run_times_out_without_running` | M2/5 |
| FR-SCR-01 | 内存限制和栈溢出隔离 | 做了 | `S/engine.rs` `QuickJs::run`、`classify_error`，默认 256 MiB | `oom_and_stack_overflow_are_classified_correctly` | M2/5 |
| FR-SCR-01/02 | 接受 auto、jsc、webview，执行不分引擎 | 做了 | `C/script.rs` `read_script`，`S/engine.rs` 仅有 QuickJS-NG | `every_parameter_is_read`、`values_that_cannot_be_read`，样本 | — |
| FR-SCR-02 | type 默认 generic，未知类型与缺 script-path 舍弃该行 | 做了 | `C/script.rs` parse、`read_script` | `each_type_and_its_defaults`、`values_that_cannot_be_read` | — |
| FR-SCR-02 | script-update-interval、timeout、argument、debug | 做了 | `C/script.rs` `read_script`，`E/runtime.rs` `register_scripts`、`S/engine.rs` `resolve_script_text` | `every_parameter_is_read`，启动 | M2/2 |
| FR-SCR-02 | pattern、requires-body、max-size、binary-body-mode、full-header-mode | 做了 | `C/script.rs` `read_script`、`H/engine.rs` `pick_script`、`E/script_hooks.rs` `encode_headers` | `every_parameter_is_read`，请求、应答、样本 | M3/1、2 |
| FR-SCR-02 | cronexp、event-name | 做了 | `C/script.rs` `read_script`、`E/scripting.rs` `cron_entries`、`fire_script_event` | `every_parameter_is_read`，启动 | M2/1–4 |
| FR-SCR-02 | wake-system | 差异 | `C/script.rs` 仅接受 cron 的布尔值，桌面不执行 iOS 唤醒 | `every_parameter_is_read`、`a_parameter_for_another_type_is_ignored` | — |
| FR-SCR-02、FR-CFG-18 | 旧声明与匿名脚本名 | 做了 | `C/script.rs` `split_line`、`name_of_path` | `names_of_legacy_lines`、`a_legacy_line_takes_its_name_from_the_script_path` | — |
| FR-SCR-02、FR-CFG-14 | 下载、缓存、更新间隔 | 做了 | `E/runtime.rs` `register_scripts`、`E/scripting.rs` `resolve_job_text`、`rurge-net/src/resource/mod.rs` `effective_interval` | `E/scripting.rs` `remote_script_text_comes_from_resource_manager_with_bom_stripped`、`C/script.rs` `every_parameter_is_read`、`rurge-net/src/resource/mod.rs` `a_url_task_without_auto_refresh_waits_for_a_kick_and_for_its_manager` | M1/5 |
| FR-SCR-06 | 独立脚本日志、会话 ID 前缀、轮换 | 做了 | `S/logs.rs` write、append | `a_record_is_prefixed_and_kept_whole`、`the_log_turns_over_at_2_mib` | M2/1、4 |
| FR-SCR-06 | debug 每次重读本地文件，缺失不回用旧本 | 做了 | `S/engine.rs` `resolve_script_text` | `debug_local_script_rereads_file_and_handles_missing_variants` | M2/2 |
| FR-SCR-06、FR-HTTP-10 | 调试日志写请求备注并限制条数 | 做了 | `E/script_hooks.rs` `take_log`、`S/engine.rs` Report | `H/engine.rs` `request_script_debug_lines_are_noted_and_bounded`、`response_script_debug_lines_and_unnamed_scripts_are_noted` | M3/1、2 |
| FR-SCR-09 | scripting 开关持久化，停用时 SCRIPT 不匹配 | 做了 | `E/script_hooks.rs` `active_runtime`、`S/runner.rs` work | API `the_scripting_switch_is_read_switched_and_kept`、`E/script_hooks.rs` `runtime_build_wires_first_generation_hooks_before_start_scripts_and_respects_switch` | M3/5 |
| FR-SCR-09 | 停用时跳过 HTTP 请求和应答脚本 | 做了 | `E/script_hooks.rs` request、response 返回 disabled | `http_request_host_reads_all_answers_and_header_forms`、`http_response_host_reads_all_answers_and_rejects_bad_types` | M3/5 |
| FR-SCR-10 | 通知事件中再次 post 抛异常且没有副作用 | 做了 | `E/script_host/notify.rs`、`S/bindings/host.js` | `notification_post_forbidden_in_notification_event_with_zero_side_effects`、宿主 | M4/3 |

### 七类脚本与前期遗留

| 需求 | 行为 | 结论 | 代码与边界 | 用例 | 实机 |
| --- | --- | --- | --- | --- | --- |
| FR-SCR-03、FR-HTTP-07/09 | 请求和应答各取首个匹配，先 Body Rewrite 后脚本 | 做了 | `H/engine.rs` `pick_script`、请求与应答处理 | `only_the_first_matching_request_script_runs`、`only_the_first_matching_response_script_runs`、`request_scripts_get_the_body_after_body_rewrite`、`response_scripts_get_the_decoded_body_after_body_rewrite` | M3/1、2 |
| FR-SCR-03 | 请求运行时机、URL 和 Host | 差异 | `H/engine.rs` 在选定策略之后、拨号之前运行。改 URL 不重求规则、保留 Host，见清单 8.3 | `request_scripts_match_the_url_after_url_rewrite`、请求 | M3/1 |
| FR-SCR-03 | 请求输入、头、文本和二进制正文、直接应答和 abort | 做了 | `E/script_hooks.rs` request、`parse_http_request_result`、`parse_reply` | `http_request_host_reads_all_answers_and_header_forms`、请求、样本 | M3/1 |
| FR-SCR-03 | 无有效改动直通，帧有歧义拒绝 | 做了 | `H/scripts.rs` `frame_whole`，`H/engine.rs` | `H/engine.rs` `request_scripts_without_effect_leave_the_request_alone`、`request_script_headers_that_are_not_valid_fail_closed`、请求 | M3/1 |
| FR-SCR-03 | 请求超限拒绝，应答超限直通 | 做了 | `H/scripts.rs` `script_limit`、`H/engine.rs` | `H/engine.rs` `request_bodies_over_the_request_script_limit_end_before_the_dial`、`response_bodies_over_the_response_script_limit_stream_through` | M3/1、2 |
| FR-SCR-03 | 两侧 max-size=-1 | 差异 | `H/scripts.rs` `script_limit`。应答也受 32 MiB 硬上限约束，见清单 8.1 | `script_body_limit_keeps_the_hard_cap_even_when_unlimited`、请求 | M3/1、2 |
| FR-SCR-03 | 应答输入、状态、头、解压正文、abort、HTTP/2 空正文 | 做了 | `E/script_hooks.rs` response、`parse_http_response_result`，`H/engine.rs` | `http_response_host_reads_all_answers_and_rejects_bad_types`、应答、样本 | M3/2 |
| FR-SCR-03 | 直接应答与应答脚本的尾部字段 | 做了 | `E/script_hooks.rs`、`H/headers.rs`、`H/engine.rs`、`A/routes/capture.rs`。脚本读写、过滤、仅向 HTTP/2 发送、抓包详情 | `HTTP` `response_scripts_read_chunked_trailers_on_http1`、`H/engine.rs` `h2_response_scripts_preserve_replace_and_clear_trailers`、`h2_direct_replies_send_trailers_even_without_data`、`empty_chunked_response_trailers_are_edited_and_captured_on_http1`、`streaming_h2_trailers_are_captured_after_a_fixed_length_http1_answer`、`H/headers.rs` `trailers_filter_before_counting_the_first_32_lines`、`API` `an_entry_is_shown_whole_with_four_headers_masked` | M3/1、2 |
| FR-SCR-03/07、FR-RULE-01 | SCRIPT 引用检查，缺名、类型不符与 pre-matching | 做了 | `C/config.rs` 校验，外部规则集文件在运行时判定 | `script_refs_name_scripts_that_exist`、`script_refs_keep_e0014_for_pre_matching`、`script_refs_leave_rule_set_files_alone` | M3/6 |
| FR-SCR-03/07、FR-RULE-02 | 按需解析、一次求值复用、布尔 matched | 做了 | `rurge-rules/src/engine.rs`，`E/script_hooks.rs` `encode_rule_request`、`parse_rule_result` | `script_rules_with_requires_resolve_get_the_addresses`、`script_rules_run_a_name_once_per_evaluation`、`E/script_hooks.rs` `rule_host_converts_request_and_reads_matched_or_unusable_results`、解析 | M3/3 |
| FR-IN-07 | processPath 复用进程槽 | 做了 | `rurge-rules/src/engine.rs`，`E/script_hooks.rs` `encode_rule_request` | `script_rules_ask_for_the_process_first`、`E/script_hooks.rs` `rule_host_converts_request_and_reads_matched_or_unusable_results` | M3/3 |
| FR-SCR-03/07、FR-DNS-05 | Host script: 传入域名，地址、服务器的单值和数组，ttl 与回退 | 做了 | `rurge-dns/src/resolver.rs`，`E/script_hooks.rs` `parse_dns_result`、`parse_dns_ttl` | `E/script_hooks.rs` `dns_host_reads_addresses_servers_ttl_and_rejects_unusable_results`、`rurge-dns/src/resolver.rs` `script_answers_with_servers_ask_them`、解析 | M3/4、6 |
| FR-SCR-03/07 | engine-started 与普通事件的空 data | 做了 | `E/scripting.rs` `fire_script_event`、`S/globals.rs` `install_input` | `S/globals.rs` `cron_and_event_inputs_are_bound_by_input_kind`、启动、环境探测 | M2/1 |
| FR-SCR-07、FR-CFG-16 | 重载事件不含启动时首次载入 | 做了 | `R/cli/run.rs`、`E/scripting.rs` `fire_script_event` | 启动 | M2/2 |
| FR-SCR-07、FR-IN-09 | network-changed | 做了 | `E/scripting.rs` `fire_script_event`、`S/globals.rs` `install_input` | 启动，使用文件后端，样本验证事件名和数据 | M2/3 |
| FR-SCR-03/07 | notification 载荷、次序及重载换代 | 做了 | `E/scripting.rs` `on_notification`、`queue_event` | 宿主，CLI `daemon_fetch_dispatches_notifications_after_reload_with_one_worker` | M4/3 |
| FR-SCR-03/07 | cron 五段和六段、名字、步进、`$cronexp` | 做了 | `C/cron.rs`、`S/schedule.rs` `run_cron_driver`、`S/globals.rs` `install_input` | `five_and_six_fields`、`names_steps_and_ranges`、`S/schedule.rs` `next_after_five_and_six_fields`、启动、样本 | M2/4 |
| FR-SCR-03/07 | cron 夏令时、过期和防重入 | 做了 | `S/schedule.rs` `next_after`、due，`S/runner.rs` `submit_exclusive` | `the_skipped_hour_is_skipped`、`the_repeated_hour_runs_once`、`a_run_more_than_a_minute_late_is_late`、`S/runner.rs` `submit_exclusive_skips_while_one_is_in_flight` | M2/4 |
| FR-SCR-03 | generic 声明与独立执行 | 做了 | `C/script.rs` `read_script`、`S/engine.rs` `QuickJs::run`，仅验收程序提供空输入 | `each_type_and_its_defaults`、样本 | — |
| FR-SCR-03、FR-SCR-08 | generic 手动和面板触发、事件 manually | 文字 | FR-SCR-03 写七种触发，FR-SCR-08 与总设计第 1.3 节将这些入口留给阶段 6 | — | — |
| FR-CFG-14 | 资源类型 script 与 fromModule | 做了 | `E/runtime.rs` `register_scripts`、`E/external_resources.rs` `from_modules` | `rurge-engine/tests/external_resources.rs` `url_scripts_are_listed_as_scripts`、`the_listing_says_which_module_a_resource_comes_from` | M1/5 |
| FR-CFG-13/14 | 模块来源及本地脚本路径限制 | 做了 | `C/module/load.rs`、`C/script.rs` `resolve_path`。本地模块可用本地路径，下载模块不可用 | `an_installed_module_cannot_run_a_local_script`、`C/config.rs` `local_scripts_in_downloaded_text_are_refused` | M1/3 |
| FR-CFG-13 | 模块中的 IP Rewrite、MITM 名单 | 做了 | `C/module/overlay.rs` treatment、`lay_key_values` | `ordered_lines_go_to_the_front_in_their_order`、快照 append-insert | M1/8 |

### 全局 API 与 WebAPI

| 需求 | 行为 | 结论 | 代码与边界 | 用例 | 实机 |
| --- | --- | --- | --- | --- | --- |
| FR-SCR-04 | `$environment`、`$script`、`$argument` | 做了 | `S/globals.rs` `install_environment`、`install_script`、`install_argument` | `environment_and_script_globals_match_design`、`argument_present_and_absent_and_redaction`、样本 | M2/1 |
| FR-SCR-04 | `$network` 快照及缺省值 | 差异 | `E/script_host/mod.rs` network。提供 wifi、v4、v6、dns，桌面无 cellular-data | `network_view_maps_all_fields_and_defaults_missing_subobjects`、宿主 | M4/1 |
| FR-SCR-04 | 正常触发不设 `$trigger` | 做了 | `S/globals.rs` `clear_forbidden_globals`、`install_input` | 样本，七类均检查未定义 | M2/1 |
| FR-SCR-04/08 | `$trigger` 手动取值、`$input`、`$httpAPI`、两个 evaluate | 后续 | 阶段 6。GET `/v1/scripting` 已列出脚本和按名累计的 runs | API `scripting_reports_run_counts_without_leaking_secrets` 仅验列表 | — |
| FR-SCR-04 | `$done` 首次结果生效，后续忽略 | 做了 | `S/globals.rs` `install_done`、`S/engine.rs` `run_event_loop` | `S/engine.rs` `done_stops_immediately_even_with_trailing_infinite_loop_and_try_catch`、样本 | M2/5 |
| FR-SCR-04 | 未调用 `$done` 且没有挂起工作 | 差异 | `S/engine.rs` `run_event_loop` 立即记 NoDone。cron 手册描述为等到超时 | `no_pending_work_without_done_returns_no_done_immediately` | M2/4 |
| FR-SCR-04 | `$httpClient` 七方法、回调、头、JSON 和二进制 | 做了 | `S/bindings/host.js`、`S/bindings/http.rs`、`E/script_host/http_client.rs` | `E/script_host/http_client.rs` `http_client_supports_all_seven_methods`、`http_client_explicit_headers_overwrite_defaults_and_json_body_adds_content_type`、往返 | M4/2 |
| FR-SCR-04 | timeout、insecure、策略、自动跳转及 Cookie | 做了 | `E/script_host/http_client.rs`、`S/cookies.rs` | `http_client_timeout_returns_timeout_error_and_releases_budget`、`http_client_https_verifies_ca_rejects_untrusted_and_allows_insecure`、`explicit_policy_routes_known_and_rejects_unknown`、`http_client_auto_cookie_true_stores_across_redirects_and_false_bypasses_jar` | M4/2 |
| FR-SCR-04 | policy-descriptor、请求记录 | 差异 | `E/script_host/policy.rs`、`E/script_host/http_client.rs`。拒绝 external、wireguard，下载脚本另有限制。请求记录逐跳可见，不进 CaptureStore | `policy_descriptor_rejects_external_policy`、`policy_descriptor_blocks_profile_references_for_downloaded_scripts`、`E/script_host/http_client.rs` `http_client_records_each_hop_with_internal_listener_notes_and_body_bytes` | M4/2 |
| FR-SCR-04 | 64 并发和 256 MiB 限制 | 做了 | `S/host.rs` 的 `HTTP_BODY_MAX`、`S/bindings/mod.rs`、`E/script_host/http_client.rs`。fetch 与客户端共享槽，正文边界测试注入小限额 | JS `fetch_and_client_share_slots_and_zero_delay_timers_do_not_starve_callbacks`、`E/script_host/http_client.rs` `http_client_enforces_request_and_response_body_limits` | M4/2 |
| FR-SCR-04 | `$persistentStore` 路径共享、显式键、删除、可编辑文件、32 MiB | 做了 | `S/globals.rs` `resolve_identity`、`S/store.rs` read 和 write | `persistent_store_bindings_enforce_key_and_value_rules`、`S/store.rs` `write_read_and_delete`、`a_key_must_be_a_plain_name`、`the_32_mib_limit` | M2/1 |
| FR-SCR-04 | `$persistentStore` 非字符串写入 | 差异 | `S/globals.rs` `install_persistent_store` 仅收字符串或用 null 删除，其他类型返回 false，不自动转 JSON | `persistent_store_bindings_enforce_key_and_value_rules` | M4/4 |
| FR-SCR-04 | `$notification.post` 参数和选项 | 做了 | `E/script_host/notify.rs`，`E/scripting.rs` `on_notification`。缺项省略，选项随事件传递，过载整批跳过 | 宿主、JS `notification_overload_skips_whole_batches_and_frees_capacity_on_close` | M4/3 |
| FR-SCR-04 | 桌面显示、附件与点击动作 | 后续 | 阶段 6，目前写日志并分派事件 | — | — |
| FR-SCR-04 | `$utils.geoip`、ipasn、ipaso、ungzip | 做了 | `E/script_host/mod.rs` 与 `S/utils.rs` `ungzip_limited`。查不到返回 null，解压限制 128 MiB | `geoip_resolves_ipv4_ipv6_and_ipv4_mapped_and_ignores_invalid_or_missing_db`、`S/utils.rs` `ungzip_limited_accepts_exact_limit_and_rejects_one_byte_over`、宿主 | M4/1 |
| FR-SCR-04 | `$surge.selectGroupDetails`、setSelectGroupPolicy、retestGroup | 做了 | `E/script_host/mod.rs`。选择组可设策略，仅自动测试组可重测 | 宿主、`set_select_group_policy_updates_and_persists_select_only`、`retest_group_runs_only_on_automatic_groups` | M4/3 |
| FR-SCR-04 | setOutboundMode、setHTTPCaptureEnabled、setRewriteEnabled | 做了 | `E/script_host/mod.rs`。拒绝 proxy，接受 direct，保存开关 | 宿主、`set_http_capture_and_rewrite_enabled_persist_to_state` | M4/3 |
| FR-SCR-04 | setEnhancedModeEnabled、setCellularModeEnabled | 差异 | `E/script_host/mod.rs`。增强模式仅限本机来源，蜂窝模式恒为 false | `set_enhanced_mode_allows_anywhere_and_blocks_downloaded_with_warn`、`set_cellular_mode_enabled_always_returns_false` | — |
| FR-SCR-04 | logbook | 差异 | `E/script_host/mod.rs` logbook 当前写 INFO，持久化 Logbook 在阶段 6 | `logbook_truncates_at_512_kib_utf8_boundary_and_redacts_non_plain_script_name` | — |
| FR-SCR-04 | console.log 对象格式化、512 KiB 截断 | 做了 | `S/globals.rs` `install_console`、`S/logs.rs` `truncate_record` | `console_only_exposes_log_and_formats_all_value_kinds`、`S/logs.rs` `a_long_record_is_cut_on_a_char_boundary` | M2/1 |
| FR-SCR-04 | setTimeout、clearTimeout，24 小时、64 个 | 做了 | `S/globals.rs` `install_timers`、`S/engine.rs` `invoke_timer` | `set_timeout_and_clear_timeout_boundary_inputs`、`S/engine.rs` `timers_fire_in_order_and_clear_in_same_tick_skips_cancelled` | M2/4 |
| FR-SCR-05 | fetch 重定向、读取正文与重复读取 | 做了 | `S/webapi/fetch.rs`、`S/bindings/host.js`。非流式，重复读取失败 | `fetch_redirect_follow_and_manual_modes`、JS `fetch_decodes_headers_as_utf8_and_rejects_invalid_json_bytes`、往返 | M4/2 |
| FR-SCR-05 | TextEncoder、TextDecoder、atob、btoa | 做了 | `S/webapi`、`S/bindings/web.rs`。UTF-8、BOM、Latin-1 往返 | Web、`S/webapi/encoding.rs` `text_decoder_bom_handling_default_vs_ignore_bom`、`S/webapi/base64.rs` `btoa_and_atob_ascii_and_latin1_roundtrip` | M4/4 |
| FR-SCR-05 | URL 与 URLSearchParams | 做了 | `S/webapi`、`S/bindings/web.rs`。相对 URL、重复参数、排序 | Web、`S/webapi/url.rs` `parsed_url_mutators_update_href_and_sync_search_params`、`url_search_params_preserves_order_duplicates_delete_and_set` | M4/4 |
| FR-SCR-05 | getRandomValues、subtle 的 SHA 与 HMAC | 做了 | `S/webapi/crypto.rs`、`S/bindings/web.rs` `install_crypto` | Web、`get_random_values_fills_buffer_and_enforces_65536_quota`、`digest_matches_standard_rfc_vectors_for_sha1_256_384_512`、`hmac_sign_and_verify_detects_tampering` | M4/4 |
| FR-SCR-05 | AES-GCM 子集 | 差异 | `S/webapi/crypto.rs`。仅 128 或 256 位密钥、12 字节 IV 和 128 位标签 | `aes_gcm_128_and_256_roundtrip_with_aad_and_rejects_bad_tag`、`aes_gcm_rejects_192_bit_key_bad_key_len_non_12_iv_and_unsupported_tag_bits` | M4/4 |

## 四、四项 release 基准

Windows x86-64，`1.89.0-x86_64-pc-windows-msvc`。使用 [M5 测试模块](../../crates/rurge-script/src/engine/tests/m5.rs)的 `measure`，串行运行，单轮 JS 内存限制 256 MiB、截止时间 30 秒。按升序取第 `ceil(n × p)` 个耗时，取整到微秒。

| 项目 | 次数 | P50（毫秒） | P95（毫秒） | 校验 |
| --- | ---: | ---: | ---: | --- |
| 51,249 字节脚本冷启动 | 50 | 1.814 | 2.122 | 返回的表长度等于生成的项数 |
| 重复规则判断 | 500 | 1.073 | 1.402 | 每次都命中测试域名和 443 端口 |
| 10 MiB 二进制应答往返 | 20 | 211.435 | 224.697 | 首尾及全部中间字节相同 |
| 512 件商品的 JSON 应答改写 | 100 | 1.502 | 1.748 | 仅保留 256 个奇数 id，完整字符串相同 |

计时从调用 `QuickJs::run` 到它返回，含运行时和上下文、绑定、求值、结果转换和销毁。规则重复使用准备好的输入，每次仍新建 JS 环境。脚本在计时前读入，结果在计时后断言。未包含工作线程排队、策略求值、代理转发或真实网络。第一轮与工作区编译重叠，表中记录编译与测试分开后的复测值。二进制路径保留安全的 Latin-1 转换，这个数字不能单独归因于转码。基准默认忽略，不设机器相关的通过线。

## 五、兼容性复核

2026-12-28 复核[脚本总览](https://manual.nssurge.com/scripting/overview.html)、[脚本 API](https://manual.nssurge.com/scripting/api.html)、[规则](https://manual.nssurge.com/rules/script.html)、[事件](https://manual.nssurge.com/scripting/event.html)、[cron](https://manual.nssurge.com/scripting/cron.html) 和 [HTTP API](https://manual.nssurge.com/tools/http-api.html)。[11 月报告第 6 节](../reports/2026-11-12-manual-recheck.md)的 16 条已在[兼容性清单](../surge-compatibility-matrix.md)核对，按原编号列出，便于追查。

| 编号 | 清单 | 结论 |
| --- | --- | --- |
| 1–4 | 8.1 | 请求正文超限拒绝，应答超限直通并记备注。无效 pattern 舍弃该行。旧式匿名声明取路径末段。debug 只重读本地文件。 |
| 5–7 | 8.2、8.3 | HTTP 的裸 `$done()` 原样继续。请求帧有歧义时拒绝。应答默认在头部到达时运行，需要正文时先解码。 |
| 8–10 | 8.1、3 | 排队过期按超时结束。运行时缺失或关闭按不匹配，静态引用错误另行报告。SCRIPT 不支持 pre-matching，保留 E0014。 |
| 11–13 | 8.2 | `$httpClient` 仅收 HTTP(S)，显式头替换默认头，对象正文自动编码为 JSON。存储键为单个名字，成功写返 true。ipasn 查不到返 null。 |
| 14–16 | 8.1–8.3 | 缺 event-name 不触发，首次载入不算重载。通知省略缺项，桌面显示另行处理。普通触发不设 `$trigger`。cron 无工作且未调用 `$done` 时提前结束。 |

清单第 10 节将 `GET /v1/scripting` 与两个尚无路由的 `POST` 分开。`$persistentStore.write` 对非字符串值沿用 M2b 语义，需自动 JSON 化的脚本仍有差异，见[新版 API 手册](https://manual.nssurge.com/scripting/api.html)。模块指令与叠加对照[模块手册](https://manual.nssurge.com/profile/module.html)。第 3 节的两个“文字”项请在下次修订需求时区分导出与 diff、声明与触发。

**发行说明的覆盖范围**　[Surge 更新记录](https://t.me/s/SurgeChangelog)中的 iOS 测试构建 4032 与 4034 分别涉及客户端回调和模拟应答的尾部字段。对照[请求脚本手册](https://manual.nssurge.com/scripting/http-request.html)和[应答脚本手册](https://manual.nssurge.com/scripting/http-response.html)，当前 `$httpClient` 能读取上游尾部字段，`http_client_collects_trailers_on_chunked_http1_and_http2` 与“往返”验证了这条路径。2026-12-29 [补遗](../api/phase5.md#response-trailers)已接通直接应答的 `response.trailers` 和应答脚本的 `$response.trailers`。只读头的脚本不接收尾部字段。上游和脚本字段经过同一过滤步骤，最多 32 行，仅向 HTTP/2 发送。开启抓包后两种客户端的详情都能查看最终字段。[Mac 发行说明页](https://nssurge.com/support/mac/release-notes/)本次未能加载完整正文，未作全部版本均已核对的判断。

## 六、运行证据与未验收项

### 2026-12-28 首次验收

- `cargo fmt --all --check` 与 `cargo clippy --locked --offline -j 4 --all-targets -- -D warnings` 通过。
- 设置 `RUST_TEST_THREADS=4`，运行 `cargo test --locked --offline -j 4 --workspace --no-fail-fast`，退出码 0。98 组共 5,947 个通过、0 个失败、37 个忽略。当时第三节用例列直接引用的 135 个不同测试名均出现在通过日志中。四个忽略的 M5 基准已另跑，见第四节。
- 工作区构建 API 测试后，又扩展了 `modules_lists_what_the_load_found` 的元数据断言。重新检查格式和 Clippy，运行 `cargo test --locked --offline -j 4 --workspace --test api`，104 个全部通过。复跑数字不重复累加。
- 互操作测试有提前返回的情况。对照本轮 Cargo 日志中的可执行文件，用 `--nocapture --test-threads=1` 单独重跑 `tests/interop/tests` 的 14 组。测试框架报告 72 个通过，其中记录了 62 次缺少参照程序的跳过提示，分别是 sing-box 29、mihomo 7、trusttunnel_endpoint 6、snell-server 5、masque-server 3、ssserver 3、tuic-server 3、coredns 2、dnsproxy 2、xray 2。这些跳过也会计入工作区的通过数，不属于测试框架的 `ignored`。
- 首轮工作区测试中，`turning_it_on_and_off_through_the_api` 返回状态 0，`requests_carry_the_notes_of_their_sessions` 与 `select_on_an_automatic_group_overrides_it_until_cleared` 未读到预期响应头。另有两项长行计时断言失败，实测墙钟均超过 2,500 秒。上述 5 项单独复跑均通过，两项长行检查合计 3.30 秒。保留原断言，不据此推定单一根因。
- 七类脚本、环境探测和 `a_program_that_exits_ends_its_whole_tree` 各自单独连续运行 20 次通过。外部进程夹具只在同时要求派生子进程与限制服务次数时等待端口文件，最多 5 秒。原有进程树退出断言保留。

### 2026-12-29 尾部字段复测

- 用分块 HTTP/1.1 源站和 QuickJS 复现。旧实现进入测试脚本的失败分支，返回 599 和原正文。接通后收到 200 和改写后的正文，HTTP/1.1 客户端没有收到尾部字段。
- 使用本轮工作区测试程序，按[测试说明](../testing.md)中的尾部字段筛选条件分别串行复跑。HTTP 引擎与抓包存储 10 项、脚本宿主 2 项、实际脚本回环请求 1 项、抓包详情 API 2 项，均连续 20 轮通过。复测次数不累加到下方的工作区总数。
- 单独复跑全部 14 组互操作测试，72 项在框架中通过。缺少参照程序的跳过提示共 62 次，涉及的程序与次数和 12 月 28 日一致。不能将这 62 项当作真实互操作证据。
- 设置 `RUST_TEST_THREADS=4`，运行 `cargo test --locked --offline -j 4 --workspace --no-fail-fast`，退出码 0。共 98 组、5,953 个通过、0 个失败、37 个忽略。第三节用例列直接引用的 142 个不同测试名均出现在通过日志中。
- 全量测试结束后再运行 `cargo fmt --all --check` 和 `cargo clippy --locked --offline -j 4 --all-targets -- -D warnings`，均通过。

### 仍待验收

- 当前变更没有三平台 CI 结果。仓库[进度记录](../status.md)中第 28 次运行 `50779843201` 对应 `32f33c7`，覆盖到 M3b。M4b、M5 仍需 Linux、macOS 和 Windows 的新结果。
- [手工清单](phase5-manual.md)共 28 项，每项都要在三个平台执行。本次没有在真实设备上验证社区模块与脚本、浏览器、网络切换或平台权限。阶段 5 的本地结果不能证明社区样本已在三平台原样运行。
