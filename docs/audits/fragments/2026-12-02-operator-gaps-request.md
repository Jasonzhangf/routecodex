# 算子缺口审计片段：请求链（Direct + Hosted）可算子化但尚未算子化的处理步骤

- **审计类型**：只读审计（未修改任何产品代码；本文件是唯一写入）
- **审计基线**：`main` @ `38aef46757`（`git log --oneline -1` → `38aef46757 Merge pull request #702 from Jasonzhangf/codex/p5-ws3-20261202`）
- **上级基线报告**：`docs/audits/2026-12-02-v3-operator-ization-progress-audit.md`（结论：Request 9 节点仅 3/9 生产接线；Direct 请求链绕过算子）
- **本片段范围**：请求侧（Request 9 节点图之外的**未登图处理步骤**），重点 Direct（`kernel/v3_direct_core.rs`）与 Hosted（`hooks.rs` / `req_outbound_07_provider_semantic.rs`）两条路径 + Relay 内联步骤 + 请求侧横切校验管道
- **方法**：`grep -n` / `sed -n` 逐点实证 + `diff` 比对宏重复度；所有行号均来自实际命令输出（见末节证据索引）

---

## 核心结论

| 结论 | 判定 |
| --- | --- |
| Direct 请求链经 Operator 的步骤 | **只有 2 步**（`resolve_target` @ `v3_direct_core.rs:187`、`plan_execution` @ `:272`）；`standardize` / `policy(run_route)` / `project(wire)` / `transport` / `auth-kind` / `handoff-scope` **6 步全部裸调** |
| Direct 链里最值得算子化的单点 | **`recover_post_selection_build_error!`（`v3_direct_core.rs:486`，128 行）**：它是一段重复 5 次调用的「请求构建失败 → ProviderFailure 重标 → Error05 策略 → Retry/Return」状态迁移，落在 `kernel.rs:653`（108 行）同一份实现的孪生副本上 |
| Direct vs Responses-Direct 骨架重复 | **两份 attempt 循环 + 两份同名宏**：`v3_direct_core.rs:486`(128 行) 与 `kernel.rs:653`(108 行) 经 `diff` 仅 10 处差异，且 9 处是 `hook_registry` ←→ `register_responses_direct_hooks()`、`C::policy_target(&policy)` ←→ `&policy.target`、`C::ENTRY_PROTOCOL` ←→ `"responses"` 这类**纯名字替换** |
| Direct 三协议 codec 的重复模式 | **`provider_transport_handoff_scope` 三份逐字相同**（`v3_direct_protocol_codec.rs:264`、`v3_direct_anthropic_codec.rs:147`、`v3_direct_gemini_codec.rs:261`，各 28 行）→ 3×28 = 84 行纯复制；`prepare_before_send` 的 tool-thinking 主体三份近似（chat `:300`、gemini `:297`、anthropic 走 `copy_anthropic_client_headers` `:208`） |
| Hosted 路径是什么 | **不存在独立的 hosted 请求/响应 runtime**。「hosted」在本仓是 **provider 原生 hosted web_search 工具声明** 的处理面，内联在 **Direct 请求投影 hook**（`hooks.rs:882-916`、`hooks.rs:563-570`）与 **outbound 标准投影**（`request_outbound_format.rs:166-169`）两处，**与 Relay 普通路径的 web_search 处理是两套** |
| Relay 请求链未登图的算子候选 | **3 个内联宏**：`handle_provider_request_failure!`（`relay_runtime_core.rs:1382`）、`active_failure!`（`:1222`）、`commit_route_policy_if_present!`（`responses_relay_runtime_inner.rs:176`）、`handle_error_before_resp03!`（`:301`，20 次调用）；另有 `payload_wrapper!` 宏在两个 codec 各写一遍（`openai_chat_codec.rs:22`、`gemini_codec.rs:123`），anthropic 则手写 4 份等价 struct（`anthropic_codec.rs:87/93/99/105` + impl `:1352/1366/1376/1386`） |
| 请求侧横切校验重复 | **至少 4 类重复**：① `previous_response_id` 退役检查 4 处（`direct_runtime_helpers.rs:4`、`responses_relay_runtime_inner.rs:201`、`direct_protocol_plan.rs:67`、`websocket.rs:210`）② hosted web_search 声明字面量 `"web_search" \| "web_search_preview" \| "web_search_20250305"` 出现 6 处 ③ tool_call ↔ tool_result 配对 3 套独立实现 ④ 客户端 payload 校验 3 个协议各自的 validator + 1 个 Relay trait 挂点 |

**候选算子计数：11 个（REQ-GAP-01 … REQ-GAP-11），P0×2 / P1×4 / P2×3 / P3×2。**

---

## 一、候选总表

| 编号 | 候选算子 | 当前实现路径（文件:行号） | 重复/内联证据 | 优先级 |
| --- | --- | --- | --- | --- |
| REQ-GAP-01 | `routecodex.v3.operation.recover_direct_post_selection_build_failure` | `kernel/v3_direct_core.rs:486-612`；`kernel.rs:653-760` | 2 份同名宏（128 / 108 行），`diff` 仅 10 处差异（9 处为名字替换）；调用 5+4 次 | **P0** |
| REQ-GAP-02 | `routecodex.v3.operation.construct_transport_handoff_scope` | `v3_direct_protocol_codec.rs:264-291`；`v3_direct_anthropic_codec.rs:147-174`；`v3_direct_gemini_codec.rs:261-288`；`kernel.rs:797-824`（第四份手写） | 3 份 trait impl 逐字相同（28 行 ×3 = 84 行）+ 1 份内联同构 28 行 | **P0** |
| REQ-GAP-03 | `routecodex.v3.operation.prepare_direct_request_governance`（tool-thinking + request-key hook） | `v3_direct_protocol_codec.rs:300-341`；`v3_direct_gemini_codec.rs:297-327`；`v3_direct_anthropic_codec.rs:208-214`；`hooks.rs:595`、`:920`；`v3_direct_anthropic_codec.rs:284`；`v3_direct_gemini_codec.rs:342` | tool-thinking 注入主体 2 份近似（chat/gemini）+ anthropic 1 份仅 header 复制；request-key hook 调用点 4 处（Responses/Chat/Anthropic/Gemini 各 1）分散在 3 个文件 | **P1** |
| REQ-GAP-04 | `routecodex.v3.operation.project_hosted_web_search_declaration` | `hooks.rs:882-909`（Chat Direct）；`hooks.rs:563-570`（Responses Direct 直调）；`request_outbound_format.rs:166-169`（outbound 标准投影内） | hosted 声明判别 + 投影 3 处内联；判别字面量在全仓 6 处重复（见 REQ-GAP-08） | **P1** |
| REQ-GAP-05 | `routecodex.v3.operation.transport_auth_and_handoff_binding`（auth-kind + handoff-scope 绑定） | `v3_direct_core.rs:661-690`（4 层 `recover_post_selection_build_error!` 包裹）；`relay_runtime_core.rs:1449-1462` + `:1465-1493`；`responses_relay_runtime_inner.rs:696-716` | 同一「bind auth kind → with_handoff_scope」序列 3 条链各写 1 份，且 Direct 版被同一个宏包裹 3 次 | **P1** |
| REQ-GAP-06 | `routecodex.v3.operation.handle_provider_request_stage_failure` | `relay_runtime_core.rs:1382-1406`，调用 5 次（`:1422/1427/1432/1437/1456`）；`responses_relay_runtime_inner.rs:614-644` | 同语义宏两份（Relay 骨架版按 `$stage/$kind` 参数化；Responses 版按 `$error` 单参数），且 Responses 版内部再嵌 `handle_error_before_resp03!` | **P1** |
| REQ-GAP-07 | `routecodex.v3.operation.validate_client_request_ingress` | `relay_runtime_core.rs:1093`（唯一调用点）；3 个 impl：`openai_chat_relay_runtime.rs:1305`、`gemini_relay_runtime.rs:302`、`anthropic_relay_runtime.rs:497`（no-op） | 校验逻辑在 3 个 codec 各 1 份 + Direct 链**完全没有调用点**（`grep validate_client_payload` 在 `kernel/` 0 命中） | **P2** |
| REQ-GAP-08 | `routecodex.v3.operation.classify_hosted_search_declaration`（纯判定谓词） | `nodes.rs:640-651`（已有正确实现 `is_v3_web_search_standard_declaration`）；重复字面量在 `hooks.rs:889`、`nodes.rs:648`、`nodes.rs:658`、`request_outbound_builtin_tool_projection.rs:25/46/306/332`、`request_outbound_format.rs:787`、`responses_to_anthropic.rs:862` | 三元字面量 `web_search \| web_search_preview \| web_search_20250305` 出现 6 处；二元子集 `web_search \| web_search_preview` 另 2 处。**`nodes.rs:640` 已是单一真源，其余 7 处未复用** | **P2** |
| REQ-GAP-09 | `routecodex.v3.operation.retire_responses_continuation` | `direct_runtime_helpers.rs:1-14`；`responses_relay_runtime_inner.rs:199-208`；`direct_protocol_plan.rs:65-75`；`server/src/websocket.rs:210-219`；另 `nodes.rs:273-283`（形状校验） | 同一句 `"Responses continuation is retired: previous_response_id is unsupported"` 出现 3 处（`direct_runtime_helpers.rs:9`、`responses_relay_runtime_inner.rs:205`、`websocket.rs:212`）；判定点 4 处 | **P2** |
| REQ-GAP-10 | `routecodex.v3.operation.pair_tool_call_history` | `responses_openai_codec.rs:45/526-585`（`pending_tool_call_ids` 状态机）；`responses_to_anthropic.rs:184-278`（`expected_ids` + `all_results_present`）；`anthropic_codec.rs:976-1186`（`hosted_results_by_call` + `consumed_hosted_result_ids`） | **3 套独立配对实现**，各自用不同数据结构表达同一不变量（call ↔ result 必须成对且序一致） | **P3** |
| REQ-GAP-11 | `routecodex.v3.operation.wrap_codec_payload_stage`（codec payload 包装器族） | `openai_chat_codec.rs:22-38`（`payload_wrapper!` 宏，4 实例 `:41-44`）；`gemini_codec.rs:123-140`（同名宏，4 实例 `:143-146`）；`anthropic_codec.rs:87/93/99/105` + impl `:1352-1394`（手写 4 份等价 struct） | 2 份宏逐字相同（仅 `V3OpenAiChatCodecTrace` ←→ `V3GeminiCodecTrace`）；anthropic 手写 4×（struct + 2 method impl）= 约 76 行 | **P3** |

---

## 二、Direct 请求链完整步骤序列（Q1）

`v3_direct_core.rs` 中 `execute_v3_direct_runtime_kernel_core_resident`（`:120`，函数体至 `:1875`）的请求侧步骤，按执行顺序：

| # | 步骤 | 函数/表达式 | 行号 | 经 Operator？ |
| --- | --- | --- | --- | --- |
| 1 | 客户端原始 body 句柄保留 | `client_original_body = Arc::new(raw.body.clone())` | `:147` | **假**（纯赋值） |
| 2 | **标准化**（codec 内联） | `C::build_standardized(raw)` | `:150` | **假** |
| 3 | 请求执行控制构造 | `V3RequestExecutionControl::from_manifest(manifest, C::server_id(..))` | `:163` | **假** |
| 4 | attempt budget 派生 | `request_execution_control.attempt_budget()` | `:177` | **假** |
| 5 | failure session scope | `C::failure_session_scope(&control, &standardized)` | `:178` | **假** |
| 6 | compaction generation 继承 | `request_execution_control.retain_compaction_generation(..)` | `:179-184` | **假** |
| 7 | session availability 快照 | `provider_health.session_bound_availability(..)` | `:186` | **假** |
| 8 | **resolve target** | `crate::operation_runner::run_v3_resolve_target_operator(..)` | `:187-208` | **真** ✅ |
| 9 | target 结果回写 body | `*C::body_mut(&mut standardized) = resolved_request` | `:225` | **假** |
| 10 | allowed execution modes | `direct_runtime_allowed_execution_modes(manifest, ..)` | `:249-250` | **假** |
| 11 | **plan execution**（每轮循环） | `await_v3_plan_execution_with_deadline(.. run_v3_plan_execution_operator_with_probes_active_keys(..))` | `:272-297` | **真** ✅ |
| 12 | plan 结果回写 body | `*C::body_mut(&mut standardized) = planned_request` | `:353` | **假** |
| 13 | exclusions 应用 | `failed_candidates.apply_plan_exclusions(..)` | `:356` | **假** |
| 14 | 候选就绪门 | `failed_candidates.prepare_candidate(..)` | `:358-373` | **假** |
| 15 | active-key episode 建立 | `V3ActiveKeyEpisode::new` | `:387-393` | **假** |
| 16 | 协议决策读取 | `let decision = plan.protocol_decision` | `:405` | **假**（plan 侧产出，此处仅读） |
| 17 | route selection 事件发布 | `sink(&observability)` | `:410-427` | **假** |
| 18 | Relay handoff 分流 | `relay_handoff_output(..)` | `:436-449` | **假** |
| 19 | **发送前治理**（tool-thinking / headers） | `C::prepare_before_send(..)` | `:452-471` | **假** |
| 20 | **route policy 构建** | `C::run_route(selected.clone(), &standardized)` | `:471` | **假** |
| 21 | projection drop context | `V3ProjectionDropContext::new(..)` | `:476-484` | **假** |
| 22 | **构建失败恢复宏定义** | `macro_rules! recover_post_selection_build_error` | `:486-612` | **假**（宏本身） |
| 23 | **wire 投影**（Projection） | `C::run_request_projection(&policy, request_key_catalog, &projection_drop_context)` | `:613-619` | **假** |
| 24 | 请求密文策略 | `apply_v3_request_cipher_policy(wire.body_mut(), ..)` | `:625-628` | **假** |
| 25 | transport intent / upstream SSE 判定 | `wire.stream_intent()`、`v3_provider_profile_requires_upstream_sse(..)` | `:633-641` | **假** |
| 26 | **transport request 构建**（Transport） | `C::run_provider_transport(wire)` | `:644-649` | **假** |
| 27 | provider wire protocol 解析 | `provider_wire_protocol_for_selected_candidate(..)` | `:650-659` | **假** |
| 28 | **auth kind 绑定** | `bind_v3_selected_business_auth_kind(..)` | `:661-673` | **假** |
| 29 | handoff scope 构建 | `C::provider_transport_handoff_scope(&standardized)` | `:675-682` | **假** |
| 30 | handoff scope 挂载 | `transport_request.with_handoff_scope(scope)` | `:684-690` | **假** |
| 31 | 请求证据快照 | `ProviderRequestEvidence::retain(&transport_request)` | `:694` | **假** |
| 32 | compaction block 门 | `provider_health.provider_blocked_until_compact(..)` | `:695-705` | **假** |
| 33 | 派发前健康/active-key 准备 | `prepare_selected_dispatch(..)` | `:707-728` | **假** |
| 34 | account rotation 绑定 | `account_rotation::bind_dispatch(..)` | `:731-736` | **假** |
| 35 | **发送**（带 timeout 与 recovery） | `tokio::time::timeout(.., send_with_recovery(..))` | `:737-753` | **假** |
| 36 | rotation 结果观测 | `account_rotation::observe_dispatch_result(..)` | `:754-776` | **假** |
| 37 | transport attempt 记账 | `attempt_budget.admit_transport_attempt()` | `:780-800` | **假** |

**统计**：请求侧 37 步中**仅 2 步**（#8 `resolve_target`、#11 `plan_execution`）经 Operator，**35 步裸调**。与上级基线「Direct 请求链基本绕过算子」一致，且本表给出逐步证据。

> 关键结构观察：`provider_request.rs` 定义的 `ProviderRequestStage::{Compat, Wire, Transport}`（`:20-24`）在 `kernel/` 目录 **0 命中**（`grep -rn "ProviderRequestStage" kernel/` 无输出），所以 #23/#26 的裸调不是「忘了加算子」，而是 **Direct codec 接口（`V3DirectProtocolCodec::run_request_projection` / `run_provider_transport`）本身就绕过了 `ProviderRequestStage` 的节点执行通道**。

---

## 三、候选卡片（详细）

### REQ-GAP-01 — `recover_direct_post_selection_build_failure`（P0）

- **当前实现路径**
  - `v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs:486-612`（codec 版宏定义，128 行）
  - `v3/crates/routecodex-v3-runtime/src/kernel.rs:653-760`（Responses 无 codec 版宏定义，108 行）
  - codec 版调用点 5 处：`v3_direct_core.rs:618`、`:647`、`:655`、`:669`、`:678`、`:687`（实为 6 处 `recover_post_selection_build_error!` 记号，其中 `:618` 与 `:647` 各 1 次、`:655/669/678/687` 各 1 次）
  - Responses 版调用点 4 处：`kernel.rs:771`、`:793`、`:820`、`:832`
- **重复/内联证据**
  ```
  diff <(sed -n '486,613p' kernel/v3_direct_core.rs) <(sed -n '653,760p' kernel.rs)
  ```
  实测仅 10 个差异块，其中 9 个是纯名字替换：
  - `:10` `&crate::hooks::register_responses_direct_hooks()` ←→ `&hook_registry`
  - `:28` `crate::kernel::build_v3_direct_source_raised_external` ←→ `self::build_v3_direct_source_raised_external`
  - `:37` `C::policy_target(&policy).candidate.provider_id` ←→ `policy.target.candidate.provider_id`
  - `:76` `expanded: Some(&expanded)` ←→ `expanded: expanded.as_ref()`
  - `:78` `C::policy_target(&policy)` ←→ `&policy.target`
  - `:104-105` `C::policy_target(&policy)` / `C::ENTRY_PROTOCOL` ←→ `&policy.target` / `"responses"`
  - `:107` `provider_failure_event_sink` ←→ `provider_failure_event_sink.as_ref()`
  - 唯一**真实逻辑差异**：`v3_direct_core.rs:539-552` 比 `kernel.rs` 多一段 `C::release_after_error(..)` 调用（codec 有协议控制面释放，Responses 版无）
- **建议算子名称**：`routecodex.v3.operation.recover_direct_post_selection_build_failure`
- **算子边界**
  - 输入：`V3PostSelectionBuildFailure { source: V3DirectSourceResult<..>, stage: &'static str, policy_target: V3Target10ConcreteProviderSelected, expanded: Option<&V3Target09CandidateSetExpanded>, last_external_http: Option<V3ExternalHttpWitness>, entry_protocol: &'static str, transport_label: &'static str }`
  - 输出：`V3DirectPolicyStepOutcome`（已存在，`direct_runtime_helpers.rs:1843`）
  - 副作用：**有 IO**（调用 `run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch`，会写 provider health resource `v3.provider.health_state` / `v3.provider.availability_projection`，并触发 `provider_failure_event_sink` 回调）；**写 resource**：`v3.provider.health_state`、`v3.operation_runner.request_local_exclusions`
- **算子化收益**
  - 去重行数：`min(128, 108) - 1（真实逻辑差异）≈ 107` 行；若把两个宏体合并为一份 `fn` + 两处薄适配，**净减 ~105 行**
  - 可测试性：现有 `apply_v3_direct_policy_result`（`direct_runtime_helpers.rs:1849`）已有返回值测试；抽为算子后可用纯输入断言 3 类迁移（fault → source_failure_output、非 provider kind → 直返、RuntimeFailure → ProviderFailure 重标 + Retry），无需起 HTTP transport
  - 可组合性：与 Error05 节点同构（`V3Error05ExecutionAction` @ `routecodex-v3-error/src/lib.rs:556`）。抽出后 `v3_direct_core.rs` 与 `kernel.rs` 的 attempt 循环可共享同一迁移函数，为后续把两个循环归一化铺路
- **实施风险**
  - **触碰透明代理语义：中**。宏内含 `if source.code == "invalid_provider_request_payload" || !matches!(kind, RuntimeFailure | ProviderFailure)` 的**短路直返**分支（`v3_direct_core.rs:504-512`）。这正是「模型生成的非法参数不得被本地判成 Provider 错误」的落地点，抽算子时必须**逐字保留**该谓词，不能顺手合并进「统一失败分类」
  - **真实入口验收负担：高**。涉及 provider health 写入与 Error05 决策，需 `docs/architecture/v3-verification-map.yml` 的 provider-error-terminal 与 request-shape 黑盒门禁；至少覆盖「post-selection 投影失败后仍重选并最终业务成功」的真实入口用例
  - **与未合并分支冲突：高**。`codex/v3-request-operator-integration-20261202` 已改动 `kernel/v3_direct_core.rs`（+87/−?）、`operation_runner/provider_request.rs`（+108），diff 中 `v3_direct_core.rs` 与本次候选点直接重叠
- **不在 9 节点图中的原因说明**：这是「失败恢复」维度，`v3.operation_runner.request.graph.json` 是单源单汇成功路径（`inputs: source-request` → `outputs: transport-request`，无错误边），所以恢复语义天然在图外。但这不构成「不需要算子」的理由——它是**纯状态迁移**，按 `direct_runtime_helpers.rs` 已有风格（`apply_v3_direct_policy_result`）就能抽出。

---

### REQ-GAP-02 — `construct_transport_handoff_scope`（P0）

- **当前实现路径**（4 份）
  - `v3_direct_protocol_codec.rs:264-291`（`V3ChatDirectCodec::provider_transport_handoff_scope`，28 行）
  - `v3_direct_anthropic_codec.rs:147-174`（`V3AnthropicDirectCodec::provider_transport_handoff_scope`，28 行）
  - `v3_direct_gemini_codec.rs:261-288`（`V3GeminiDirectCodec::provider_transport_handoff_scope`，28 行）
  - `kernel.rs:797-824`（Responses 无 codec 版，内联同样 28 行，`match (pipeline_id, port, runtime_generation)` 形式）
- **重复/内联证据**
  ```
  grep -n "fn provider_transport_handoff_scope" kernel/v3_direct_*.rs
  v3_direct_protocol_codec.rs:95   (trait 声明)
  v3_direct_protocol_codec.rs:264  (Chat impl)
  v3_direct_anthropic_codec.rs:147 (Anthropic impl)
  v3_direct_gemini_codec.rs:261    (Gemini impl)
  ```
  三份 impl 体逐字相同（`pipeline_id.clone().ok_or_else(|| "provider transport handoff pipeline_id is missing")` … `session_scope: format!("{}:{}:{}", ..)` … `runtime_generation: ..transport_handoff_scope().map(|(_, _, generation)| generation).ok_or_else(..)`）。Responses 版在 `kernel.rs:797-824` 用 `match` 元组表达同一逻辑，错误消息换成 `"provider transport handoff scope is missing"`。
- **建议算子名称**：`routecodex.v3.operation.construct_transport_handoff_scope`
- **算子边界**
  - 输入：`V3ProviderTransportHandoffInput { pipeline_id: Option<String>, server_id: String, port: Option<u16>, session_scope: V3ProviderFailureSessionScope }`
  - 输出：`Result<V3ProviderTransportHandoffScope, String>`
  - 副作用：**无 IO、不写 resource**（纯字符串拼装 + `Option` 收敛）
- **算子化收益**
  - 去重行数：`28 × 3 − 8（保留 trait 签名与 3 处转调）≈ 76` 行；若 4 处全用同一 helper，**净减 ~90 行**（含 `kernel.rs` 版）
  - 可测试性：**最高**。纯函数，无 IO、无 async，可直接对 3 个 `Option` 的 8 种组合做穷举单测（现有代码里 3 个 `.ok_or_else` 的失败路径几乎没被单测覆盖，因为都在 async 主循环内）
  - 可组合性：作为 `construct_transport_request`（图节点 9）的**前置装配步骤**天然对齐——图节点 9 的 `resources.writes` 含 `v3.provider.transport_request`，handoff scope 正是该 resource 的必填字段之一
- **实施风险**
  - **触碰透明代理语义：无**。只构造 transport 元数据，不读不写业务 payload
  - **真实入口验收负担：低**。行为完全等价，可用现有 `protocol_mode_lock` 与 Direct 四协议集成测试覆盖；但需核对 `kernel.rs` 版错误消息与 codec 版不同（`"provider transport handoff scope is missing"` vs 三个分项消息），合并后要不要统一措辞会影响既有日志断言
  - **与未合并分支冲突：中**。该分支改动了 `v3_direct_protocol_codec.rs`（±68）与 `v3_direct_gemini_codec.rs`（±213），`provider_transport_handoff_scope` 三个 impl 均在改动面内

---

### REQ-GAP-03 — `prepare_direct_request_governance`（P1）

- **当前实现路径**
  - tool-thinking 注入（Chat）：`v3_direct_protocol_codec.rs:300-341`（`prepare_before_send`，含 `current_v3_tool_thinking_payload_start` + `compile_v3_tool_thinking_turn_context_at_req04` + 2 处 `raise_v3_source_via_err01`，共 42 行）
  - tool-thinking 注入（Gemini）：`v3_direct_gemini_codec.rs:297-327`（31 行，`payload_start` 固定传 `0`）
  - tool-thinking 注入（Anthropic）：`v3_direct_anthropic_codec.rs:208-214`（仅 `copy_anthropic_client_headers(control, standardized)`，7 行）
  - tool-thinking 注入（Responses，独立通路）：`kernel.rs:629-643` 调 `crate::hooks::responses_direct_prepare_before_send(..)`
  - request-key hook 调用点 4 处：`hooks.rs:595`（Responses Direct）、`hooks.rs:920`（Chat Direct）、`v3_direct_anthropic_codec.rs:284`、`v3_direct_gemini_codec.rs:342`
- **重复/内联证据**
  ```
  grep -n "compile_v3_tool_thinking_turn_context_at_req04" -r v3/crates/
    v3_direct_protocol_codec.rs:317
    v3_direct_gemini_codec.rs:311
  ```
  两处结构相同（`if standardized.tool_thinking_turn_context.enabled_flag() { return Ok(true) }` → 编译 → `map_err(raise_v3_source_via_err01)` → `Ok(..enabled_flag())`），差异只有 `payload_start` 取值（chat 用 `current_v3_tool_thinking_payload_start(&body)?`，gemini 硬编码 `0`）与 stage/code 字符串。request-key hook 在 4 个协议实现里各写一次 `apply_v3_direct_request_key_hook_with_catalog / apply_v3_direct_request_key_hook(body, Protocol::X, &mut catalog)`，其中 `hooks.rs:38-46` 已有一层 `_with_catalog` 包装。
- **建议算子名称**：`routecodex.v3.operation.prepare_direct_request_governance`
- **算子边界**
  - 输入：`V3DirectGovernanceInput { body: Value, protocol: V3DirectRequestProtocol, tool_thinking_enabled_config: bool, tool_thinking_turn_context: V3ToolThinkingTurnContext, payload_start_selector: V3ToolThinkingPayloadStartSelector, key_catalog: &V3DirectRequestKeyHookCatalog }`
  - 输出：`Result<(Value /*governed body*/, bool /*tool_thinking_enabled*/), V3Error01SourceRaised>`
  - 副作用：**无 IO**；**写 resource**：语义上写 `v3.operation_runner.tool_thinking_turn_context`（图节点 5 `govern_chat_request` 的 `resources.writes` 已声明该 resource，见 graph.json）
- **算子化收益**
  - 去重行数：tool-thinking 2 份（42 + 31）合一 → 保留 selectable payload_start，**净减 ~35 行**；request-key hook 4 处调用点归一（每处 4-6 行包装）→ **净减 ~15 行**；合计 **~50 行**
  - 可测试性：现 `current_v3_tool_thinking_payload_start` 有独立错误路径（`direct_tool_thinking_req04_current_boundary_missing`），抽算子后可对「有/无当前边界」「enabled 已置位/未置位」做 4 组纯输入断言
  - 可组合性：**直接对应图节点 5 `govern_chat_request`**（`v3.operation_runner.request.graph.json` 中 `govern_chat_request` 的 `resources.writes` 正是 `v3.operation_runner.tool_thinking_turn_context`）。抽出后 `govern_chat_request` 在 Direct 侧才有真实落点，当前 Direct 完全不经过该节点
- **实施风险**
  - **触碰透明代理语义：低-中**。`compile_v3_tool_thinking_turn_context_at_req04` 会**改写** `standardized.body`（注入/剥离 thinking 历史），属于 Relay-only payload rewriting 的边界。抽算子时必须保留「Chat Process / Direct hook 是唯一改写 owner」的语义，不能让它变成第二个改写点
  - **真实入口验收负担：中**。tool-thinking 有既有 `protocol_mode_lock` 与 Responses Direct 集成测试，改动需重跑；Gemini 的 `payload_start = 0` 是**协议特性**（无 instructions 前缀），合并时不可被 chat 的 selector 覆盖
  - **与未合并分支冲突：高**。该分支已把 `govern_chat_request` 接入 `RequestStage::Govern`（见 `git show ..:operation_runner/provider_request.rs` 的 `govern_v3_direct_request`），本候选与之**目标重合**

---

### REQ-GAP-04 — `project_hosted_web_search_declaration`（P1）

- **当前实现路径**
  - Chat Direct 路径：`hooks.rs:882-916`（`chat_direct_request_projection_hook_with_key_catalog_and_drop_context` 内联）——先 `hosted_web_search_declared` 判别（`:882-891`），再二选一调 `build_v3_openai_chat_standard_request_for_selected_web_search_mode_recording`（`:893-899`）或 `build_v3_openai_chat_standard_request_from_chat_canonical_recording`（`:900-906`）
  - Responses Direct 路径：`hooks.rs:563-570`——`normalize_v3_openai_responses_provider_request_payload(..)` 之后**再调一次** `project_openai_responses_hosted_web_search_for_selected_target(&mut request_body, has_web_search_capability)`
  - Outbound 标准投影内：`request_outbound_format.rs:166-169`——`build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options` 尾部同一调用
- **重复/内联证据**
  ```
  grep -rn "project_openai_responses_hosted_web_search_for_selected_target" v3/crates/ --include=*.rs | grep -v tests
    hooks.rs:563
    request_outbound_format.rs:30 (use)
    request_outbound_format.rs:166 (调用)
    request_outbound_builtin_tool_projection.rs:14 (定义)
    hub_v1.rs:85 (re-export)
  ```
  即**定义 1 处、调用 2 处**（`hooks.rs:563`、`request_outbound_format.rs:166`），加 Chat 侧内联判别 `hooks.rs:882-891` 构成 3 条 hosted 处理路径。判别谓词 `has_web_search_capability` 在 3 处都是从 `candidate.model_capabilities.iter().any(|c| c == "web_search")` 现算（`hooks.rs:530 / :568 / :900`，另 `request_outbound_format.rs` 经参数传入）。
- **建议算子名称**：`routecodex.v3.operation.project_hosted_web_search_declaration`
- **算子边界**
  - 输入：`V3HostedSearchProjectionInput { body: Value, provider_protocol: V3HubProviderWireProtocol, has_web_search_capability: bool, web_search_execution_mode: V3WebSearchExecutionMode }`
  - 输出：`Result<(Value, Vec<V3ProjectionDropRecord>), String>`
  - 副作用：**无 IO**；**写 resource**：语义上写 `v3.request.provider_semantic`（图节点 6 的 `resources.writes`）；丢弃记录走 `V3ProjectionDropContext::restamp_and_emit`（已在调用侧，算子本身不落盘）
- **算子化收益**
  - 去重行数：Chat 侧判别块 `:882-891`（10 行）+ Responses 侧直调 `:563-569`（7 行）+ outbound 侧 `:166-169`（4 行）≈ **净减 12-15 行**；更重要的是**消除「Chat 与 Responses 两套 hosted 处理」的语义分裂风险**
  - 可测试性：现成 fixture（`openai_chat_relay_runtime_integration.rs:4493` `openai_chat_hosted_web_search_tool_use_passes_through_as_chat_tool_calls`、`hub_anthropic_codec_characterization.rs:1889` 起的 12 个 hosted 用例）可直接改为算子级断言
  - 可组合性：作为图节点 6 `project_standard_provider_request` 的**子步骤**（不是新图节点）；抽出后 `request_outbound_format.rs` 与 `hooks.rs` 共用同一实现，符合「Outbound 投影机械执行 allowlist」的架构真源
- **实施风险**
  - **触碰透明代理语义：高**。`project_openai_responses_hosted_web_search_for_selected_target`（`request_outbound_builtin_tool_projection.rs:14-39`）在 `has_web_search_capability == false` 时**删除** `tools` 中的 hosted 声明、`web_search_options`、以及 hosted 形状的 `tool_choice`。这是「按声明能力做机械过滤」，但一旦并入统一算子并被误用到不支持的路径，就会**丢弃客户端可表示的声明**。AGENTS.md 明确「allowlist 缺失不得导致 provider 重选或请求中止」，必须保留 `has_web_search_capability` 作为显式入参
  - **真实入口验收负担：高**。hosted web_search 有专门门禁：`npm run test:v3-goaichat-hosted-tool-history-blackbox`（`v3-verification-map.yml:574`）以及 4 个 blackbox 用例（`:576-580`）；还有 `v3-verification-map.yml:2322-2323` 的「hosted web_search 优先于 multimodal」路由断言
  - **与未合并分支冲突：低**。该分支改动集中在 `operation_runner/` 与 kernel codec，未触及 `hooks.rs` 与 `request_outbound_format.rs`（`git diff --stat` 无这两个文件）

---

### REQ-GAP-05 — `transport_auth_and_handoff_binding`（P1）

- **当前实现路径**
  - Direct codec 链：`v3_direct_core.rs:650-690`——`provider_wire_protocol_for_selected_candidate`（`:650-659`）→ `bind_v3_selected_business_auth_kind`（`:661-673`）→ `C::provider_transport_handoff_scope`（`:675-682`）→ `with_handoff_scope`（`:684-690`），**4 步中 3 步各自被 `recover_post_selection_build_error!` 包裹**
  - Relay 骨架链：`relay_runtime_core.rs:1449-1462`（`bind_v3_selected_business_auth_kind`）→ `:1465-1493`（`with_handoff_scope`，带 `failure_session_scope.transport_handoff_scope()` 分支）
  - Responses Relay 链：`responses_relay_runtime_inner.rs:696-716`（`bind_v3_selected_business_auth_kind` → `with_client_identity_headers` → transport intent 校验）
- **重复/内联证据**
  ```
  grep -n "bind_v3_selected_business_auth_kind" -r v3/crates/ --include=*.rs | grep -v tests
    kernel/v3_direct_core.rs:661
    hub_v1/skeleton/relay_runtime_core.rs:1449
    hub_v1/codecs/responses/responses_relay_runtime_inner.rs:697 (经 use 引入 :1)
  grep -n "with_handoff_scope" -r v3/crates/ | grep -v tests
    kernel/v3_direct_core.rs:684
    hub_v1/skeleton/relay_runtime_core.rs:1477
  ```
  同一「auth kind → handoff scope」序列 3 条链各写 1 份；Direct 版把 3 个失败出口压进同一宏（见 REQ-GAP-01），Relay 版则用 `handle_provider_request_failure!`，**错误分类语义不同**（前者进 Error05 lane，后者进 `V3RelayProviderFailure`）。
- **建议算子名称**：`routecodex.v3.operation.transport_auth_and_handoff_binding`
- **算子边界**
  - 输入：`V3TransportBindingInput { transport_request: V3Transport13ResponsesHttpRequest, candidate: V3TargetCandidate, provider_wire_protocol: V3HubProviderWireProtocol, manifest: &V3Config05ManifestPublished, handoff_scope_source: V3HandoffScopeSource }`
  - 输出：`Result<V3Transport13ResponsesHttpRequest, V3TransportBindingError>`
  - 副作用：**有 IO**（`bind_v3_selected_business_auth_kind` 会解析 secret 句柄，可能读 token 文件 / env）；**写 resource**：`v3.provider.transport_request`
- **算子化收益**
  - 去重行数：Direct 版 4 步约 40 行（含 3 次宏包裹）、Relay 版约 45 行、Responses 版约 20 行；归一后保留 3 个薄适配 ≈ 30 行 → **净减 ~75 行**
  - 可测试性：`provider_wire_protocol_for_selected_candidate` 与 `bind_v3_selected_business_auth_kind` 均可单测；`with_handoff_scope` 的失败路径（scope 不完整）现在深埋在 async 循环里，抽算子后可直接断言
  - 可组合性：与图节点 9 `construct_transport_request` 的收尾步骤天然一致；也是 REQ-GAP-02 的消费方
- **实施风险**
  - **触碰透明代理语义：中**。`bind_v3_selected_business_auth_kind` 涉及 auth secret 解析，属信任边界。抽算子不得改变「provider 私有 auth 只由该 owner 绑定」的语义，也不得在此处新增校验拒绝路
  - **真实入口验收负担：中-高**。三条链的错误分类不同（Error05 lane vs `V3RelayProviderFailure`），合并算子必须保留两条错误出口类型，否则会把 Relay 请求失败错投到 Direct lane
  - **与未合并分支冲突：中**。该分支改动了 `kernel/v3_direct_core.rs`（+87）与 `account_rotation.rs`（±130），auth/rotation 面有重叠

---

### REQ-GAP-06 — `handle_provider_request_stage_failure`（P1）

- **当前实现路径**
  - Relay 骨架版宏：`relay_runtime_core.rs:1382-1406`（25 行，双参 `$stage, $kind, $error`），调用 5 次：`:1422`（Projection）、`:1427`（Compat）、`:1432`（Wire）、`:1437`（Transport）、`:1456`（兜底 `Target`）
  - Responses Relay 版宏：`responses_relay_runtime_inner.rs:614-644`（31 行，单参 `$error`），内部再嵌 `handle_error_before_resp03!`（`:621`），调用 7 次：`:665`、`:676`、`:679`、`:701`、`:721` + 由 `:665` 覆盖的 `Projection|Compat` 合并分支
- **重复/内联证据**
  ```
  grep -rn "macro_rules! handle_provider_request_failure" v3/crates/ --include=*.rs
    relay_runtime_core.rs:1382
    responses_relay_runtime_inner.rs:614
  ```
  两份宏做同一件事：把 `V3RelayRequestGraphError`/`V3ResponsesRelayRuntimeError` 转成 provider failure → 走 `active_failure!`/`handle_v3_responses_relay_provider_failure` → 终态则 `assemble_failure_output`/`provider_failure_output`，非终态则 `continue`。骨架版用 `C::request_failure_builder($stage, $kind, $error)`（`:1387`）构造，Responses 版用 `provider_request_relay_failure($error, ..)`（`:616-620`）。
- **建议算子名称**：`routecodex.v3.operation.handle_provider_request_stage_failure`
- **算子边界**
  - 输入：`V3RequestStageFailureInput { stage: &'static str, kind: &'static str, error: V3RequestStageError, selected: V3Target10ConcreteProviderSelected, policy_context: &V3RelayProviderFailurePolicyContext, last_external_http: Option<&V3ExternalHttpWitness> }`
  - 输出：`V3RequestStageFailureOutcome { Terminal(V3RelayProviderFailure), Retry }`
  - 副作用：**有 IO + async**（调用 provider failure policy，写 `v3.provider.health_state`、`v3.target.active_key_state`，并推 `provider_failure_events`）；**写 resource**：`v3.provider.health_state`、`v3.operation_runner.request_local_exclusions`
- **算子化收益**
  - 去重行数：`min(25, 31) ≈ 25` 行，但**调用点归一收益更大**：12 个调用点（5 + 7）各自的 `continue` / `assemble_failure_output` 样板可收到算子里 → 总计**净减 ~40 行**
  - 可测试性：中。算子 async 且依赖 policy context，测试需构造 `V3ProviderFailureRuntimeHealth`；但至少能对「Terminal vs Retry」二分做表驱动测试，而现在这 12 个调用点**没有任何独立测试**
  - 可组合性：与 Error 链 `err03/err04/err05` 已算子化节点同层；抽出后可作为 `err01_source_raised` 的请求侧专用入口
- **实施风险**
  - **触碰透明代理语义：中**。`request_failure_builder` 的 status 固定 502 且构造 `client_response`（`openai_chat_relay_runtime.rs:1276-1299`、`relay_runtime_core.rs:926`）。按 AGENTS.md「provider HTTP error 不得投影给客户端」，算子必须只发布 typed internal outcome，不得让 `client_response` 变成实际响应体。合并两份宏时**最容易错误地统一 `error_type_fn` 风格**（Chat 用 `extract_error_type_style`，Gemini/Responses 用 `error.code` 风格，见 `openai_chat_relay_runtime.rs:1279-1284` 注释）
  - **真实入口验收负担：高**。这是 provider 错误终态判定主路径，必须过 `docs/architecture/v3-verification-map.yml` 的 provider-error-终态与 SSE 不泄漏门禁
  - **与未合并分支冲突：低**。该分支未改 `relay_runtime_core.rs` 的宏区（改动集中在 `:1110` 附近的 `req_inbound_02` 与 outbound graph 调用）

---

### REQ-GAP-07 — `validate_client_request_ingress`（P2）

- **当前实现路径**
  - trait 声明的唯一调用点：`relay_runtime_core.rs:1093`（`C::validate_client_payload(&req01.payload.0)?;`），紧跟 `:1110` 的 `C::req_inbound_02(req01)?`
  - 3 个协议 impl：
    - `openai_chat_relay_runtime.rs:1305-1308` → `validate_v3_openai_chat_client_input_payload(payload, V3HubEntryProtocol::OpenAiChat)`（`openai_chat_codec.rs:64-73`，内调 `validate_request`）
    - `gemini_relay_runtime.rs:302-305` → `validate_v3_gemini_client_input_payload(..)`（`gemini_codec.rs:202`）
    - `anthropic_relay_runtime.rs:497-499` → **no-op**（`Ok(())`），但 `anthropic_codec.rs:159` 的 validator 存在
- **重复/内联证据**
  ```
  grep -rn "validate_client_payload(" v3/crates/ --include=*.rs | grep -v tests
    relay_runtime_core.rs:853  (trait 声明)
    relay_runtime_core.rs:1093 (唯一调用)
    openai_chat_relay_runtime.rs:1305
    anthropic_relay_runtime.rs:497
    gemini_relay_runtime.rs:302
  grep -rn "validate_client_payload" v3/crates/*/src/kernel/  → 0 命中
  ```
  **Direct 链完全不调用任何 client payload validator**（Responses Direct 走 `build_v3_req_04_standardized_responses_from_v3_server_03`，`build_v3_chat_req_04_standardized_from_v3_server_03` 等，各自内联形状检查）。Anthropic Relay 的 impl 是空实现，但 `validate_v3_anthropic_client_input_payload` 被 `collect_v3_anthropic_request_shape_branch_semantics`（`anthropic_codec.rs:190`）内部调用。
- **建议算子名称**：`routecodex.v3.operation.validate_client_request_ingress`
- **算子边界**
  - 输入：`V3ClientIngressInput { payload: Value, entry_protocol: V3HubEntryProtocol }`
  - 输出：`Result<Value, V3IngressDiagnostic>`（注意：按架构真源，诊断**不得**直接成为拒绝；应为 `(Value, Vec<V3IngressDiagnostic>)`）
  - 副作用：**无 IO**；**写 resource**：`v3.request.normal_payload` 的只读视图（图节点 2 `normalize_request_losslessly` 的 `resources.reads` 已含该 resource）
- **算子化收益**
  - 去重行数：3 个 impl 各 3-4 行 + 调用点 1 行 ≈ **净减 6-8 行**（**收益小**），真正价值是**统一 Direct 与 Relay 的进入校验位置**
  - 可测试性：现有 3 个 validator 都有单测；抽算子后可直接和 `normalize_request_losslessly` 串成 1 条入口管道测试
  - 可组合性：应为图节点 2 `normalize_request_losslessly` 的**前置子步骤**，而不是新节点
- **实施风险**
  - **触碰透明代理语义：高（这是本候选最大的坑）**。AGENTS.md 与 `docs/design/v3-unified-operation-runner-design.md:20-27` 明确：「proxy admits client requests without using field or protocol-shape validation as a rejection gate」。而现有 3 个 validator 都是 `Result<(), Error>` 形式，天然是拒绝门。**若照现状抽成算子，会把 Direct 链也接到一个拒绝门上，直接违反最高优先级合同**。正确做法是先改成诊断收集型，再入算子
  - **真实入口验收负担：中**。需证明「畸形请求形状不被本地拒绝」——而现有 `anthropic_relay_runtime.rs:497` 的 no-op 恰恰是**有意跳过**拒绝
  - **与未合并分支冲突：中**。该分支新增 `request_ingress.rs`（+122 行，含 `NormalizeRequestOperator` 与 `run_v3_relay_request_ingress`），本候选应作为其一部分而不是并存
- **结论建议**：**不建议本轮独立实施**；应并入 REQ-GAP-07' 的 `normalize_request_losslessly` 收口（即上级基线 P0 缺口），且必须先完成 validator 的「诊断化」消融

---

### REQ-GAP-08 — `classify_hosted_search_declaration`（P2）

- **当前实现路径**（单一真源已存在但未被复用）
  - **已存在的正确实现**：`nodes.rs:640-651` `fn is_v3_web_search_standard_declaration(tool: &Value) -> bool`（含 `trim().to_ascii_lowercase()`，比其余各处更健壮）
  - 重复字面量（三元集合 `web_search | web_search_preview | web_search_20250305`）：
    - `hooks.rs:889`
    - `nodes.rs:648`（即上面那个真源自身的 `matches!`）
    - `request_outbound_builtin_tool_projection.rs:25`、`:46`、`:306`、`:332`
  - 二元子集（`web_search | web_search_preview`）：`nodes.rs:658`、`responses_to_anthropic.rs:862`、`request_outbound_format.rs:787`
- **重复/内联证据**
  ```
  grep -c '"web_search" | "web_search_preview" | "web_search_20250305"' \
    hooks.rs nodes.rs request_outbound_builtin_tool_projection.rs
    hooks.rs:1
    nodes.rs:1
    request_outbound_builtin_tool_projection.rs:4
  ```
  即**同一判别被独立重写 6 次**，其中 `request_outbound_builtin_tool_projection.rs` 一个文件内 4 次（`:25`、`:46`、`:306`、`:332`），且 `:25`/`:46` 就在同一定义文件的相邻函数里。
- **建议算子名称**：`routecodex.v3.operation.classify_hosted_search_declaration`
- **算子边界**
  - 输入：`Value`（单个 tool 声明对象）
  - 输出：`V3HostedSearchDeclaration { kind: V3HostedSearchKind /* WebSearch | WebSearchPreview | WebSearchDated */, is_hosted: bool }`
  - 副作用：**无 IO、不写 resource**（纯谓词）
- **算子化收益**
  - 去重行数：6 处 `matches!` 各 3-5 行 + 3 处二元子集 → **净减 ~20 行**，且消除「大小写敏感 vs 不敏感」的行为分裂（`nodes.rs:645` 有 `to_ascii_lowercase()`，其余 5 处没有）
  - 可测试性：**最高**（纯函数）。可直接断言 `{"type":" WEB_SEARCH "}` 等边界
  - 可组合性：作为 REQ-GAP-04 的**内部谓词**，不单独成本
- **实施风险**
  - **触碰透明代理语义：中**。现有 5 处大小写敏感的实现意味着 `{"type":"Web_Search"}` 在东侧被判为「非 hosted」、在 `nodes.rs` 被判为「是 hosted」——这已经是既存不一致。归一成大小写不敏感会**改变路由能力判定**，可能让某些请求被路由到 web_search pool
  - **真实入口验收负担：中**。`nodes/tests.rs:908`（`v3_routing_facts_anthropic_hosted_web_search_20250305_declaration_contributes_capability`）与 `:276`（`client_function_tool_named_web_search_does_not_contribute_hosted_capability`）依赖当前行为，须逐一核对
  - **与未合并分支冲突：低**（该分支未改 `nodes.rs`）

---

### REQ-GAP-09 — `retire_responses_continuation`（P2）

- **当前实现路径**（4 处判定，3 处相同文案）
  - `kernel/direct_runtime_helpers.rs:1-14` `fn v3_direct_retired_continuation_error(body: &Value) -> Option<V3DirectSourceError>`（唯一被调用点 `kernel.rs:170`）
  - `hub_v1/codecs/responses/responses_relay_runtime_inner.rs:199-208`（内联 `if payload.get("previous_response_id").is_some_and(..)` → `Err(V3ResponsesRelayRuntimeError::ClientInboundCanonical(...))`）
  - `kernel/direct_protocol_plan.rs:65-75`（内联，文案改为 `"protocol execution plan only handles non-continuation responses requests"`）
  - `server/src/websocket.rs:210-219`（内联，WS 入口，`send_responses_websocket_error(socket, "invalid_request", ..)`）
  - 另有形状校验：`nodes.rs:273-283`（`previous_response_id must be null or a non-empty string`）
- **重复/内联证据**
  ```
  grep -rn "Responses continuation is retired" v3/crates/ --include=*.rs | grep -v tests
    kernel/direct_runtime_helpers.rs:9
    hub_v1/codecs/responses/responses_relay_runtime_inner.rs:205
    server/src/websocket.rs:212
  ```
  **同一文案 3 处硬编码**；判定谓词 `.get("previous_response_id").is_some_and(|v| !v.is_null())` 4 处；`direct_protocol_plan.rs` 版本甚至用不同错误码。注意 `v3_direct_retired_continuation_error` **只被 `kernel.rs:170` 调用**（Responses 无 codec 版），codec 版 `v3_direct_core.rs` **没有**这个检查 —— 这本身是一处不一致（codec 链靠 `normalize_request_losslessly` 内部的形状校验兜底）。
- **建议算子名称**：`routecodex.v3.operation.retire_responses_continuation`
- **算子边界**
  - 输入：`Value`（请求 body）
  - 输出：`Result<(), V3ContinuationRetired { entry: V3RequestOriginKind }>`
  - 副作用：**无 IO、不写 resource**
- **算子化收益**
  - 去重行数：`direct_runtime_helpers.rs:1-14`（14 行）+ 3 处内联判定（各 8-10 行）→ **净减 ~20 行**
  - 可测试性：高（纯函数，4 种 null/非 null/缺失/空串组合）
  - 可组合性：作为图节点 2 `normalize_request_losslessly` 的前置守卫
- **实施风险**
  - **触碰透明代理语义：中-高**。这是**本地生成的客户端可见错误**（`websocket.rs:211` 直接回 `invalid_request`）。按 AGENTS.md「不得发明拒绝」，这条规则本身值得复核：它是产品决策（continuation 已退役）而非协议校验。若抽为算子，必须把「客户端可见错误投影」留在调用方（Server 边界），算子只返回 typed 判定
  - **真实入口验收负担：低-中**。文案断言可能被既有测试锁定
  - **与未合并分支冲突：低**（该分支的 `request_ingress.rs` 触碰 `req_inbound_02`，可能间接涉及）

---

### REQ-GAP-10 — `pair_tool_call_history`（P3）

- **当前实现路径**（3 套独立配对实现）
  - `hub_v1/codecs/responses/responses_openai_codec.rs:45`（`let mut pending_tool_call_ids: Vec<String>`）+ `:526-556`（`append_v3_openai_chat_tool_call_message`）+ `:559-585`（`append_v3_openai_chat_tool_result_message`，含 `pending_tool_call_ids.remove(position)` 与 `:576` 的 `if pending_tool_call_ids.is_empty() { *pending_tool_message_index = None; messages.extend(..) }`）
  - `hub_v1/codecs/anthropic/anthropic_codec/responses_to_anthropic.rs:184`（`let mut expected_ids = Vec::new()`）+ `:202`（push）+ `:261`（`if !expected_ids.iter().any(|expected| expected == &result_id)`）+ `:271`（`let all_results_present = expected_ids..`）
  - `hub_v1/codecs/anthropic/anthropic_codec.rs:941`（`hosted_results_by_call: BTreeMap<String, (usize, Value)>`）+ `:976`（`consumed_hosted_result_ids: HashSet`）+ `:1182-1186`（未消费检测 → `Err(V3AnthropicCodecError::UnpairedWebSearchToolResult { index, tool_use_id })`，定义在 `:156`）
- **重复/内联证据**
  ```
  grep -rn "pending_tool_call_ids" responses_openai_codec.rs | wc -l   → 14
  grep -rn "expected_ids" responses_to_anthropic.rs | wc -l            → 4
  grep -rn "hosted_results_by_call\|consumed_hosted_result_ids" anthropic_codec.rs | wc -l → 6
  ```
  三套实现用 3 种数据结构（`Vec<String>`、`Vec<Value>`、`BTreeMap+HashSet`）表达同一不变量：**assistant tool_call 必须与后续 tool_result 成对且顺序一致**。`anthropic_codec.rs:1184` 是唯一会**报错**的实现；`responses_openai_codec.rs:585` 与 `responses_to_anthropic.rs:261` 都是**静默补位**（`messages.push(message)`），行为不一致。
- **建议算子名称**：`routecodex.v3.operation.pair_tool_call_history`
- **算子边界**
  - 输入：`V3ToolPairingInput { items: &[Value], protocol: V3HubEntryProtocol }`
  - 输出：`V3ToolPairingOutcome { pairs: Vec<V3ToolPair>, orphans: Vec<V3ToolOrphan> }`（**只诊断，不拒绝**）
  - 副作用：**无 IO**；语义上写 `v3.operation_runner.explicit_history_pairing`（图节点 2 的 `resources.writes` 已声明）
- **算子化收益**
  - 去重行数：三套实现合计约 `31(526-556) + 27(559-585) + 95(184-278) + 210(941-1186) ≈ 363` 行；归一后保留协议适配 ≈ 120 行 → **净减 ~240 行**（本片段**最大绝对收益**，但风险也最大）
  - 可测试性：中-高。三套都有各自测试，但缺「同一 fixture 过三个实现、断言一致」的交叉测试
  - 可组合性：对应图节点 2 `normalize_request_losslessly` 的 `explicit_history_pairing` resource，是**图契约已声明但无实现**的 resource
- **实施风险**
  - **触碰透明代理语义：极高**。AGENTS.md 核心条款：「An invalid tool call returned by a model and the client's corresponding error result remain paired and are forwarded into the next turn」。三套实现的差异（报错 vs 补位）正是这条合同的边界。抽算子若统一为「报错」会**新造拒绝路**；统一为「补位」会**丢失 `UnpairedWebSearchToolResult` 的显式诊断**。这是本片段中**唯一建议先做行为矩阵、后做算子**的候选
  - **真实入口验收负担：极高**。涉及 `hub_anthropic_codec_characterization.rs:1889-2196`（12 个 hosted 配对用例）、`openai_chat_relay_runtime_integration.rs:4493`，以及 `v3-verification-map.yml:553-580` 的 hosted/history 门禁
  - **与未合并分支冲突：中**（该分支 `git diff --stat` 触及全四协议 codec，`responses_to_anthropic.rs` 与 `anthropic_codec.rs` 在改动面内）
- **优先级解释**：绝对收益最大但风险也最大，且**必须先统一行为语义才能抽**。给 P3 是因为它排在「先收口 REQ-GAP-01/02 的零风险去重」之后

---

### REQ-GAP-11 — `wrap_codec_payload_stage`（P3）

- **当前实现路径**（3 种写法）
  - `openai_chat_codec.rs:22-38` — `macro_rules! payload_wrapper { ($name:ident) => { ... payload: Value, trace: V3OpenAiChatCodecTrace ... } }`，实例化 4 次（`:41-44`：`V3OpenAiChatHubRequestSemantic` / `ProviderWirePayload` / `HubResponseSemantic` / `ClientProjection`）
  - `gemini_codec.rs:123-140` — **同名宏**，体逐字相同，仅 trace 类型换成 `V3GeminiCodecTrace`，实例化 4 次（`:143-146`）
  - `anthropic_codec.rs:87/93/99/105` — **手写 4 份 struct** + `:1352-1394` 手写 4 份 impl（每份 `payload()` + `trace()`，其中 `HubRequestSemantic` 额外有 `into_payload()`）
- **重复/内联证据**
  ```
  grep -rn "macro_rules! payload_wrapper" v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/
    gemini/gemini_codec.rs:123
    openai_chat/openai_chat_codec.rs:22
  grep -n "pub struct V3Anthropic" anthropic/anthropic_codec.rs
    :87 V3AnthropicHubRequestSemantic
    :93 V3AnthropicProviderWirePayload
    :99 V3AnthropicHubResponseSemantic
    :105 V3AnthropicClientProjection
  ```
  两份宏共 `(38-22) + (140-123) = 16 + 17 = 33` 行；anthropic 手写 4×(struct 5 行 + impl 11 行) ≈ `4×16 = 64` 行。**合计 ~97 行零逻辑样板**。
- **建议算子名称**：`routecodex.v3.operation.wrap_codec_payload_stage`（或更贴切：抽成 `macro_rules! v3_codec_payload_wrapper` 的**共享 crate 内宏**，而非 DAGPipe 算子）
- **算子边界**
  - 输入：`(Value, V3CodecStageTrace)`
  - 输出：`V3CodecPayloadStage<Trace>`
  - 副作用：**无 IO、不写 resource**（纯 newtype）
- **算子化收益**
  - 去重行数：**净减 ~80 行**（保留 1 份宏 + 12 处实例化）
  - 可测试性：**无增益**（样板无逻辑可测）
  - 可组合性：**无增益**（不是业务步骤，是类型样板）
- **实施风险**
  - **触碰透明代理语义：无**
  - **真实入口验收负担：无**（纯类型重构，`cargo check` + 既有 characterization 测试即可）
  - **与未合并分支冲突：高**（该分支 `git diff --stat` 显示 `v3_direct_gemini_codec.rs` ±213、`v3_direct_protocol_codec.rs` ±68，且 codec 全面改动）
- **诚实结论**：这一项**不建议做成 DAGPipe 算子**。它是编译期样板，做成运行期算子只会增加开销。正确做法是抽一个 `hub_v1/codecs/codec_payload_stage.rs` 里的 `macro_rules!`（或泛型 `V3CodecPayloadStage<T>` + 3 个 type alias）。列入本表是为了给「系统算子化」的边界划一条线：**样板不是算子**。

---

## 四、Q2 答案：Direct 请求链的重复模式清单

| 重复模式 | 是否重复 | 证据 |
| --- | --- | --- |
| 三个协议 codec（anthropic/gemini/protocol）共享同一套 standardize/project 骨架 | **是（骨架共享，方法体不共享）** | `V3DirectProtocolCodec`（`v3_direct_protocol_codec.rs:59-196`）已定义 `build_standardized` / `run_route` / `run_request_projection` / `run_provider_transport` / `run_response_projection` / `prepare_before_send` / `failure_session_scope` 共 12 个方法，3 个 codec 各自 impl。骨架本身只在 `v3_direct_core.rs:120-1875` 写一份。**但 3 个 impl 内部有明显复制**：`provider_transport_handoff_scope` 逐字相同（REQ-GAP-02）、`prepare_before_send` 的 tool-thinking 主体近似（REQ-GAP-03） |
| `direct_runtime_helpers.rs` / `direct_runtime_helpers_stream.rs` 中重复的 retry / retry-loop / attempt 装配 | **部分** | `direct_runtime_helpers.rs` 是**单一实现**（`run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch:1162`、`apply_v3_direct_policy_result:1849`），无自我重复。真正的重复在**调用侧**：`v3_direct_core.rs` 调 `run_v3_direct_provider_failure_policy_with_active_keys*` **6 次**（`:554`、`:868`、`:1109`、`:1284`、`:1472`、`:1640`），`kernel.rs` 调 5 次；`build_v3_direct_runtime_observability` 在 `v3_direct_core.rs` 出现 9 次、`kernel.rs` 8 次；`V3Error05ExecutionAction::` match 在 `v3_direct_core.rs` 出现 30 次、`kernel.rs` 24 次。**这 4 个 match 块（`v3_direct_core.rs:919`、`:1157`、`:1332`、`:1688`）是同一段 6 分支决策分派的复制**（REQ-GAP-01 的兄弟问题） |
| `v3_direct_core.rs:486` 与 `kernel.rs:653` 同名宏是否重复实现 | **是，确认重复（非等价复用）** | `diff` 实测 10 处差异，9 处为名字替换（`hook_registry` / `C::policy_target` / `C::ENTRY_PROTOCOL` / `provider_failure_event_sink` / `expanded` 的 `Option` 包装差异），**1 处真实逻辑差异**：`v3_direct_core.rs:538-552` 多一段 `C::release_after_error(..)`。因 `kernel/` 是通过 `include!` 平铺进 `kernel` 模块（`kernel.rs:78-79`），二者**无法通过 `use` 共享**，只能靠宏复制。⇒ 见 REQ-GAP-01 |

**补充：Direct 链第 4 类重复——`V3Error05ExecutionAction` 决策分派**

`grep -n "match &policy_result.decision.action"` 实测 8 处：`v3_direct_core.rs:919`、`:1157`、`:1332`、`:1688`；`kernel.rs:1078`、`:1308`、`:1467`、`:1644`。每处都是同样 6 个分支（`ReevaluateTarget` / `Reselect` / `WaitThenRetrySame` / `ProjectTerminal` / `ClientDisconnected` / `RejectNonProviderError`，枚举定义 `routecodex-v3-error/src/lib.rs:556-565`）。其中 `v3_direct_core.rs:919` 与 `:1157` 的 4 个 `continue` 分支**逐字相同**（含 3 处 `retryable_transient` 注释）。这属于 REQ-GAP-01 算子的**消费侧**，抽出算子时应一并收口。

---

## 五、Q3 答案：Hosted 路径是什么、内联在哪

### 5.1 「hosted」在本仓的真实含义

`grep -rn "hosted" v3/crates/ --include=*.rs -i` 全量 150+ 命中，**没有任何名为 "hosted path" 的 runtime 函数或模块**。全部命中归为 4 类：

| 类别 | 含义 | 代表位置 |
| --- | --- | --- |
| ① provider 原生 hosted web_search 工具声明 | `{"type":"web_search"}` / `web_search_preview` / `web_search_20250305`（Anthropic server tool） | `nodes.rs:640-651`、`request_outbound_builtin_tool_projection.rs:14-39`、`hooks.rs:882-891` |
| ② hosted 工具的历史配对 | hosted `web_search_call` / `tool_search` 与配对 output 的编码 | `responses_openai_codec.rs:1259-1460`（`V3OpenAiChatHostedToolHistoryKind` + 5 个 builder）、`anthropic_codec.rs:938-1186` |
| ③ 路由能力判定 | hosted 声明驱动 `web_search` pool 命中 | `nodes.rs:603-651` |
| ④ 配置/校验文案 | `web_search_execution_mode` 相关错误 | `v3-config/src/validate.rs:940-947` |

### 5.2 上级基线所称「hosted path 待在 REQ02」的真实所指

`v3-verification-map.yml:4613` 原文：`inverse_project_client_response has ordinary Anthropic Relay wiring through resp_outbound_05_client_semantic.rs; its hosted path remains pending REQ02 and is not a released API symbol`。结合 `v3-mainline-call-map.yml:9804`（`ordinary_path: wired through this sub-helper; hosted path pending REQ02`）可确认：这里的 "hosted path" 指 **`inverse_project_client_response` 算子在「响应含 hosted 工具项」时的投影分支**，而不是一条独立的请求 runtime。

**在请求侧，hosted 处理的现状是**：

| 处理 | 内联位置 | 行号 | 与 Relay 普通路径的关系 |
| --- | --- | --- | --- |
| Hosted 声明判别 + 选择 web_search_mode 投影 | `hooks.rs:882-891` | 10 行 | **Direct Chat 独占**。Relay 骨架不走此处；但 Responses 骨架（`responses_relay_runtime_inner.rs`）经 `run_v3_relay_request_outbound_graph` → `req_outbound_07_provider_semantic.rs:40`（`execute_v3_operation_runner_request_project_standard_provider_request`，图节点 6）另有一条 hosted 处理链 |
| Responses hosted 声明剥离（无能力时） | `hooks.rs:563-570` | 8 行 | **Direct 独占 + 与 outbound 重复**：`request_outbound_format.rs:166-169` 在标准投影尾部做同一件事 |
| hosted 历史配对（Responses → Chat） | `responses_openai_codec.rs:195-238`（`append_v3_openai_chat_hosted_tool_call_history_pair`） | 见 REQ-GAP-10 | **Relay 与 Direct 共用**（该 codec 属 hub_v1::codecs，被 inbound/outbound 两侧调用） |
| hosted 历史配对（Anthropic server_tool_use） | `anthropic_codec.rs:938-1186` | 249 行 | **Relay 与 Direct 共用** |

### 5.3 Hosted 相对 Relay 普通路径重复了哪些逻辑

1. **web_search 模式投影二选一**：`hooks.rs:893-906` 与 `req_outbound_07_provider_semantic.rs:113-120` 是**两条独立路径**做同一件事（选 `build_v3_openai_chat_standard_request_for_selected_web_search_mode_recording` 还是 `..._from_chat_canonical_recording`）。前者按 `hosted_web_search_declared` 布尔量（`hooks.rs:882-891` 现算工具声明），后者按 `selected.web_search_execution_mode`（配置声明）——**判定依据不同**：Direct 看客户端工具形状，Relay 看配置模式。
2. **`has_web_search_capability` 现算**：`hooks.rs:530`、`hooks.rs:568`、`hooks.rs:900` 三处各写一遍 `candidate.model_capabilities.iter().any(|c| c == "web_search")`（`grep -n 'any(|capability| capability == "web_search")' hooks.rs` → `:530 :568 :900`）。
3. **provider compat 阶段**：`hooks.rs:925-931` 注释明确写着 "Provider-private request compat (chat:\*) has exactly one owner … This is not a second implementation; the owner is invoked once here." —— 即 Chat Direct 路径**直接调** `apply_v3_provider_req_compat_to_provider_payload_with_drops`，而 Relay 路径走 `ProviderRequestStage::Compat`（`provider_req_compat_06_provider_compat.rs:69`）。**这是「同一 owner 两种调用通道」，算不算重复取决于口径**；代码注释主动声明了这一点，说明作者已知。

---

## 六、Q4 答案：Relay 请求链中未登图的内联处理步骤

| 内联步骤 | 位置 | 调用次数 | 是否已在 9 节点图 | 算子候选 |
| --- | --- | --- | --- | --- |
| `payload_wrapper!` 宏 | `openai_chat_codec.rs:22-38`（4 实例）、`gemini_codec.rs:123-140`（4 实例） | 2 份宏 × 4 实例 | 否 | REQ-GAP-11（建议改为共享宏而非算子） |
| `handle_error_before_resp03!` | `responses_relay_runtime_inner.rs:301-310` | **20 次**（`:334`、`:591`、`:621`、`:811`、`:860`、`:905`、`:965`、`:1001`、`:1011`、`:1056`、`:1064`、`:1127`、`:1153`、`:1165`、`:1333`、`:1341`、`:1415`、`:1441`、`:1453`，加定义行） | 否 | **本质是 `Result` 传播糖**（`match $expr { Ok(v) => v, Err(e) => return Err(e.into()) }`），**不建议算子化**——它是编译期控制流，不是业务步骤。列入本表作为反向结论 |
| `commit_route_policy_if_present!` | `responses_relay_runtime_inner.rs:176-187` | **2 次**（`:1229`、`:1546`） | 否。语义对应 `v3.route.opaque_target` resource 的 commit | **是**：`routecodex.v3.operation.commit_route_policy`（见下） |
| `handle_provider_request_failure!` | `responses_relay_runtime_inner.rs:614-644`；同名不同实现 `relay_runtime_core.rs:1382-1406` | 7 次 + 5 次 | 否 | REQ-GAP-06 |
| `active_failure!` | `relay_runtime_core.rs:1222-1241`（双 arity 递归宏） | 用于 `:1349`、`:1387` 等 | 否 | 与 REQ-GAP-06 同族，建议一并收口 |
| `responses_relay_request_hook_profile` 计算 | `responses_relay_runtime_inner.rs:1596`（`:233` 调用） | 1 次 | 否 | 可与 REQ-GAP-03 合并 |
| outbound 四阶段装配 | `relay_runtime_core.rs:511-605`（`run_v3_relay_request_outbound_graph`） | 每 attempt 1 次 | **节点 6/7/8 已由内部 `build_v3_hub_req_outbound_07..` / `build_provider_req_compat_06..` / `build_v3_provider_req_outbound_08..09..` 走算子**（`provider_request.rs:68` 的 `run_precompiled_request_node`） | 已覆盖 |
| `validate_client_payload` | `relay_runtime_core.rs:1093` | 1 次 | 否 | REQ-GAP-07 |
| `previous_response_id` 退役检查 | `responses_relay_runtime_inner.rs:199-208` | 1 次 | 否 | REQ-GAP-09 |

**追加候选（由上表推导，编入 REQ-GAP-01 同族）**：`commit_route_policy_if_present!` 只有 2 个调用点、7 行体，独立成算子收益低；建议并入 `plan_execution` 节点（其 `resources.writes` 含 `v3.route.opaque_target`）的收尾，而不是新建算子。

---

## 七、Q5 答案：请求侧横切校验管道的重复

| 校验类别 | 实现位置（文件:行号） | 重复次数 | 行为一致性 |
| --- | --- | --- | --- |
| **tool-call ↔ tool_result 配对** | `responses_openai_codec.rs:45`+`:526-585`；`responses_to_anthropic.rs:184-278`；`anthropic_codec.rs:941-1186` | **3 套独立实现** | **不一致**：anthropic 版报错（`:1184` `UnpairedWebSearchToolResult`），另两套静默补位 |
| **history 配对（turn 边界）** | `responses_openai_codec.rs:46-48`（`pending_tool_message_index` / `pending_tool_adjacent_deferred_messages` / `turn_assistant_tail_index`）；`openai_chat_codec.rs:149` 注释提及 orphan 拒绝 | **1 套主实现 + 1 处注释** | — |
| **字段 allowlist** | `hub_v1/skeleton/lossless_envelope.rs:77-110`（`CompiledAllowlistSpec`，唯一实现，`resources` 声明 absent_from_target_allowlist warning） | **1 套**（注：`grep -il "allowlist"` 命中 8 文件，但只有此文件是真 allowlist 投影） | 一致 |
| **客户端 payload 形状校验** | `relay_runtime_core.rs:1093`（唯一调用点）+ `openai_chat_codec.rs:64` / `gemini_codec.rs:202` / `anthropic_codec.rs:159` 三个 validator | **3 个 validator + 1 个挂点**；**Direct 链 0 调用** | **不一致**：Anthropic Relay impl 是 no-op（`anthropic_relay_runtime.rs:497`），但 validator 存在并被 `:190` 内部调用 |
| **`previous_response_id` 退役** | `direct_runtime_helpers.rs:1-14`、`responses_relay_runtime_inner.rs:199-208`、`direct_protocol_plan.rs:65-75`、`websocket.rs:210-219`、`nodes.rs:273-283` | **5 处判定 / 3 处同文案** | **不一致**：`direct_protocol_plan.rs` 用不同错误文案；codec Direct 链（`v3_direct_core.rs`）**没有**该检查 |
| **hosted web_search 声明判别** | 见 REQ-GAP-08，6 处 | **6 处** | **不一致**：`nodes.rs:645` 有 `to_ascii_lowercase()`，其余 5 处无 |
| **`has_web_search_capability` 计算** | `hooks.rs:530`、`hooks.rs:568`、`hooks.rs:900`（三处 `model_capabilities.iter().any(..)`）+ `req_outbound_07_provider_semantic.rs` 内部 | **4 处** | 一致（同一表达式） |

---

## 八、与未合并分支 `codex/v3-request-operator-integration-20261202` 的冲突映射

`git diff --stat main...codex/v3-request-operator-integration-20261202` 实测 `60 files changed, 1701 insertions(+), 1244 deletions(-)`。与本片段候选点的交集：

| 候选 | 冲突文件 | 冲突程度 | 处置建议 |
| --- | --- | --- | --- |
| REQ-GAP-01 | `kernel/v3_direct_core.rs`（+87） | **高** | 分支先合，再在其上做宏→算子抽离 |
| REQ-GAP-02 | `v3_direct_protocol_codec.rs`（±68）、`v3_direct_anthropic_codec.rs`、`v3_direct_gemini_codec.rs`（±213） | **中** | 同上；`provider_transport_handoff_scope` 三 impl 均在改动面 |
| REQ-GAP-03 | `v3_direct_protocol_codec.rs`、`v3_direct_gemini_codec.rs`、`operation_runner/provider_request.rs`（+108，含 `govern_v3_direct_request`） | **高（目标重合）** | 分支已实现 `RequestStage::Govern`，本候选应**并入而非另建** |
| REQ-GAP-04 | 无（分支未碰 `hooks.rs` / `request_outbound_format.rs`） | **低** | 可并行 |
| REQ-GAP-05 | `kernel/v3_direct_core.rs`、`target/account_rotation.rs`（±130） | **中** | 分支先合 |
| REQ-GAP-06 | 无（分支未改 `relay_runtime_core.rs` 宏区、未改 `responses_relay_runtime_inner.rs` 宏区） | **低** | 可并行 |
| REQ-GAP-07 | `operation_runner/request_ingress.rs`（+122，新增） | **中（目标重合）** | 分支已建 `NormalizeRequestOperator`，本候选应并入 |
| REQ-GAP-08 | 无（分支未碰 `nodes.rs`） | **低** | 可并行 |
| REQ-GAP-09 | `request_ingress.rs`（间接） | **低-中** | 可并行 |
| REQ-GAP-10 | `hub_v1/codecs/`（全四协议 codec，± 大） | **中** | 分支先合 |
| REQ-GAP-11 | `v3_direct_gemini_codec.rs`、`v3_direct_protocol_codec.rs`、全 codec | **高** | 分支先合 |

**结论**：REQ-GAP-01/03/05/11 **必须**在分支合并后进行；REQ-GAP-04/06/08 **可并行**。

---

## 九、实施顺序建议（按「风险调整后收益」排序）

1. **REQ-GAP-02**（零风险纯函数去重，~76-90 行）——先做，为后续铺路。
2. **REQ-GAP-04 + REQ-GAP-08**（hosted 声明单一真源，~30 行，风险可控但有门禁）——同期做，因二者是同一谓词的上下游。
3. **REQ-GAP-06**（Relay 请求阶段失败归一，~40 行，与未合并分支无冲突）——可立即并行。
4. 合并 `codex/v3-request-operator-integration-20261202` 后：
5. **REQ-GAP-01**（最大单点，~105 行）——注意保留 `invalid_provider_request_payload` 短路分支。
6. **REQ-GAP-05**（~75 行）——注意保留 Direct / Relay 两条不同错误出口类型。
7. **REQ-GAP-03**（并入分支已有 `RequestStage::Govern`）。
8. **REQ-GAP-09**（~20 行，需先复核「本地生成客户端可见错误」的产品语义）。
9. **REQ-GAP-07**（需先把 validator 诊断化，否则违反透明代理合同）。
10. **REQ-GAP-11**（改为共享宏，不做算子）。
11. **REQ-GAP-10**（收益最大、风险最高，需先出三套配对实现的行为矩阵）。

---

## 十、证据索引（可复现命令与实测输出摘要）

### E.1 基线与环境

```bash
git log --oneline -1
# 38aef46757 Merge pull request #702 from Jasonzhangf/codex/p5-ws3-20261202

wc -l v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs \
      v3/crates/routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs \
      v3/crates/routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs \
      v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs
#   1883 v3_direct_core.rs
#    689 direct_protocol_plan.rs
#   1249 direct_request_key_hooks.rs
#   2907 relay_runtime_core.rs

wc -l v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_*_codec.rs \
      v3/crates/routecodex-v3-runtime/src/kernel/direct_runtime_helpers*.rs
#    649 v3_direct_anthropic_codec.rs
#    574 v3_direct_gemini_codec.rs
#    351 v3_direct_protocol_codec.rs
#   1928 direct_runtime_helpers.rs
#   2792 direct_runtime_helpers_stream.rs
```

### E.2 Q1（Direct 步骤序列）

```bash
grep -n "build_standardized\|run_v3_resolve_target_operator\|await_v3_plan_execution_with_deadline\|\
prepare_before_send\|run_route(\|run_request_projection\|apply_v3_request_cipher_policy\|\
run_provider_transport\|bind_v3_selected_business_auth_kind\|provider_transport_handoff_scope\|\
with_handoff_scope\|run_response_projection\|send_with_recovery\|admit_transport_attempt\|\
plan.protocol_decision" v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs
#  150 build_standardized            187 run_v3_resolve_target_operator
#  272 await_v3_plan_execution..     274 run_v3_plan_execution_operator..
#  405 plan.protocol_decision         452 prepare_before_send
#  471 run_route                      614 run_request_projection
#  625 apply_v3_request_cipher_policy 644 run_provider_transport
#  661 bind_v3_selected_business_auth_kind
#  675 provider_transport_handoff_scope
#  684 with_handoff_scope             743 send_with_recovery
#  780 admit_transport_attempt        1246 run_response_projection
```

```bash
grep -rn "ProviderRequestStage" v3/crates/*/src/kernel/
# (no output)  → Direct 链完全不经过 ProviderRequestStage
```

### E.3 Q2（重复模式）

```bash
sed -n '486,613p' v3/crates/.../kernel/v3_direct_core.rs | wc -l   # 128
sed -n '653,760p' v3/crates/.../kernel.rs          | wc -l        # 108
diff <(sed -n '486,613p' .../kernel/v3_direct_core.rs) \
     <(sed -n '653,760p' .../kernel.rs)
# 10 个差异块：:10 :24 :28 :37 :48 :55,68d54 :76 :78 :104,105 :107 :118 :123,128d108
# 其中 :55,68d54 = Direct 版独有 release_after_error 块（唯一真实逻辑差异）
```

```bash
grep -n "fn provider_transport_handoff_scope" \
  v3/crates/.../kernel/v3_direct_anthropic_codec.rs \
  v3/crates/.../kernel/v3_direct_gemini_codec.rs \
  v3/crates/.../kernel/v3_direct_protocol_codec.rs
#  anthropic:147  gemini:261  protocol_codec:95(trait),264(Chat impl)
```

```bash
for f in kernel/v3_direct_core.rs kernel.rs; do
  echo "== $f"
  grep -c "source_failure_output" $f                      # 24 / 37
  grep -c "policy_failure_output_with_observability" $f   # 7 / 7
  grep -c "provider_terminal_output" $f                   # 5 / 5
  grep -c "register_responses_direct_hooks" $f            # 41 / 0
  grep -c "run_v3_direct_provider_failure_policy_with_active_keys" $f  # 6 / 5
  grep -c "build_v3_direct_runtime_observability" $f      # 9 / 8
  grep -c "V3Error05ExecutionAction::" $f                 # 30 / 24
done
```

```bash
grep -n "match &policy_result.decision.action" \
  v3/crates/.../kernel/v3_direct_core.rs v3/crates/.../kernel.rs
# v3_direct_core.rs:919,1157,1332,1688 ; kernel.rs:1078,1308,1467,1644
```

### E.4 Q3（hosted）

```bash
grep -rn "hosted" v3/crates/ --include=*.rs -i | wc -l          # 150+
grep -rn "hosted_path\|hosted path" --include=*.rs v3/crates/   # 0 命中
grep -n "hosted" v3/crates/.../hub_v1/codecs/anthropic/anthropic_codec.rs | head
# :938 :941 :965 :976 :1040 :1089 :1126 :1145 :1162 :1182
```

```bash
grep -n "hosted_web_search_declared\|project_openai_responses_hosted_web_search_for_selected_target" \
  v3/crates/.../hooks.rs
# hooks.rs:563  project_openai_responses_hosted_web_search_for_selected_target(..)
# hooks.rs:882  let hosted_web_search_declared = request_body
# hooks.rs:893  let projected = if hosted_web_search_declared {
```

```bash
grep -rn "project_openai_responses_hosted_web_search_for_selected_target" \
  v3/crates/ --include=*.rs | grep -v tests
# hooks.rs:563 ；request_outbound_format.rs:30(use) :166(调用) ；
# request_outbound_builtin_tool_projection.rs:14(定义) ；hub_v1.rs:85(re-export)
```

```bash
sed -n '4607p;4613p' docs/architecture/v3-verification-map.yml
# - frame acceptance covers only the existing Responses JSON caller; ...
# - inverse_project_client_response has ordinary Anthropic Relay wiring through
#   resp_outbound_05_client_semantic.rs; its hosted path remains pending REQ02 ...
```

### E.5 Q4（Relay 内联步骤）

```bash
grep -rn "payload_wrapper\|commit_route_policy_if_present\|handle_error_before_resp03\|handle_provider_request_failure" \
  v3/crates/ --include=*.rs
# gemini_codec.rs:123  payload_wrapper (macro)
# openai_chat_codec.rs:22  payload_wrapper (macro)
# responses_relay_runtime_inner.rs:176  commit_route_policy_if_present (macro)
# responses_relay_runtime_inner.rs:301  handle_error_before_resp03 (macro)
# responses_relay_runtime_inner.rs:614  handle_provider_request_failure (macro)
# relay_runtime_core.rs:1382        handle_provider_request_failure (macro)
```

```bash
grep -c "handle_error_before_resp03" \
  v3/crates/.../hub_v1/codecs/responses/responses_relay_runtime_inner.rs
# 20
```

```bash
grep -n "macro_rules! payload_wrapper" \
  v3/crates/.../hub_v1/codecs/gemini/gemini_codec.rs \
  v3/crates/.../hub_v1/codecs/openai_chat/openai_chat_codec.rs
# gemini_codec.rs:123 ; openai_chat_codec.rs:22
grep -n "pub struct V3Anthropic.*Semantic\|pub struct V3AnthropicProviderWirePayload\|pub struct V3AnthropicClientProjection" \
  v3/crates/.../hub_v1/codecs/anthropic/anthropic_codec.rs
# :87 :93 :99 :105   (手写，无宏)
```

### E.6 Q5（横切校验）

```bash
grep -rn "validate_client_payload(" v3/crates/ --include=*.rs | grep -v tests
# relay_runtime_core.rs:853(trait) :1093(唯一调用)
# openai_chat_relay_runtime.rs:1305 ; anthropic_relay_runtime.rs:497 ; gemini_relay_runtime.rs:302
```

```bash
grep -rn "pending_tool_call_ids" .../responses/responses_openai_codec.rs | wc -l   # 14
grep -rn "expected_ids" .../anthropic_codec/responses_to_anthropic.rs | wc -l      # 4
grep -rn "hosted_results_by_call\|consumed_hosted_result_ids" .../anthropic_codec.rs | wc -l  # 6
grep -n "UnpairedWebSearchToolResult" .../anthropic_codec.rs
# :156(定义) :1184(抛出)
```

```bash
grep -c '"web_search" | "web_search_preview" | "web_search_20250305"' \
  hooks.rs nodes.rs request_outbound_builtin_tool_projection.rs
# hooks.rs:1 ; nodes.rs:1 ; request_outbound_builtin_tool_projection.rs:4
grep -rn "is_v3_web_search_standard_declaration" v3/crates/ --include=*.rs | grep -v tests
# nodes.rs:640(定义) ；仅 nodes 内部调用 → 其余 5 处未复用
```

```bash
grep -rn "Responses continuation is retired" v3/crates/ --include=*.rs | grep -v tests
# kernel/direct_runtime_helpers.rs:9
# hub_v1/codecs/responses/responses_relay_runtime_inner.rs:205
# routecodex-v3-server/src/websocket.rs:212
```

```bash
grep -n "previous_response_id" \
  .../kernel/direct_runtime_helpers.rs .../responses_relay_runtime_inner.rs \
  .../kernel/direct_protocol_plan.rs .../server/src/websocket.rs .../nodes.rs
# direct_runtime_helpers.rs:4 ; responses_relay_runtime_inner.rs:201 ;
# direct_protocol_plan.rs:67 ; websocket.rs:210 ; nodes.rs:273,278,283
```

### E.7 未合并分支

```bash
git branch -a --list "*v3-request-operator*"
# + codex/v3-request-operator-integration-20261202
#   remotes/origin/codex/v3-request-operator-integration-20261202

git diff --stat main...codex/v3-request-operator-integration-20261202 | tail -20
# ...kernel/v3_direct_core.rs | 87 +++--
# ...kernel/v3_direct_gemini_codec.rs | 213 +++++------
# ...kernel/v3_direct_protocol_codec.rs | 68 ++--
# ...operation_runner/provider_request.rs | 108 +++++-
# ...operation_runner/request_ingress.rs | 122 +++++++  (新增)
# 60 files changed, 1701 insertions(+), 1244 deletions(-)

git show codex/v3-request-operator-integration-20261202:v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs | head -20
# 含 NormalizeRequestOperator + normalize_v3_direct_request + run_v3_relay_request_ingress
git show codex/v3-request-operator-integration-20261202:v3/crates/routecodex-v3-runtime/src/operation_runner/provider_request.rs | head -30
# 含 RequestStage::{Normalize,Resolve,Plan,Govern,Project,Compat,Wire,Transport}
```

### E.8 明确「不存在」的符号（grep 0 命中）

| 符号 | 命令 | 结果 |
| --- | --- | --- |
| `hosted_path` / `hosted path`（作为 Rust 符号） | `grep -rn "hosted_path" v3/crates/ --include=*.rs` | **0 命中** |
| `ProjectStandardProviderRequestOperator::new` | `grep -rn "ProjectStandardProviderRequestOperator::new" v3/crates/` | **0 命中**（算子 struct 已定义于 `operators/project_standard_provider_request.rs:38`，但无生产构造点） |
| `validate_client_payload` 在 `kernel/` | `grep -rn "validate_client_payload" v3/crates/*/src/kernel/` | **0 命中**（Direct 链无客户端校验） |
| `ProviderRequestStage` 在 `kernel/` | `grep -rn "ProviderRequestStage" v3/crates/*/src/kernel/` | **0 命中** |
| `SseOperator<F>`（上级基线已指出） | `grep -rn "SseOperator" v3/crates/` | **0 命中**（本片段复核确认） |
| `run_precompiled_request_graph` 生产调用 | `grep -rn "run_precompiled_request_graph" v3/crates/` | 仅 `mod.rs:90`(re-export) + `tests.rs:547`（本片段复核确认上级基线结论） |

---

## 十一、反向结论：明确**不该**算子化的步骤（避免扩大化）

| 步骤 | 位置 | 理由 |
| --- | --- | --- |
| `handle_error_before_resp03!` | `responses_relay_runtime_inner.rs:301-310` | 纯 `Result` 传播糖（`match { Ok(v)=>v, Err(e)=>return Err(e.into()) }`）。做成算子会为每次 `?` 增加一次 DAGPipe 节点调度，**净负收益** |
| `payload_wrapper!` | `openai_chat_codec.rs:22`、`gemini_codec.rs:123` | 编译期类型样板，无业务语义。应改为共享 `macro_rules!`，**不应**做成运行期算子（REQ-GAP-11 是该结论的载体） |
| `v3_direct_admit_pinned_target` | `direct_runtime_helpers.rs:15-27` | 函数体只有 `Ok(selected)` + 注释 "A pinned route is selected once by Router/Target. Sending the request is not a second admission boundary."。它存在的意义是**记录「不设第二道准入」这一合同**，抽成算子会把该合同变成可绕过的一个节点 |
| `provider_transport_handoff_scope` 的 `session_scope: format!("{}:{}:{}", ..)` 字符串模板 | 三份 codec impl | 已由 REQ-GAP-02 覆盖，不必再拆第二层 |
| Relay attempt 循环与 Direct attempt 循环强行合并 | `relay_runtime_core.rs:1250` vs `v3_direct_core.rs:251` | 上级片段已实测二者 `difflib ratio 0.119`（结构性不同）。本片段复核：Relay 循环内无 `protocol_decision`、无 `compaction_turn_limit_generation`、无 `request_key_catalog`，强行合会引入大量条件分支 |

---

---

## 十二、独立复核附录（主控 worker 复核；行号修正与补证）

> 本附录由第二个复核者（主控 worker）独立重跑命令后追加。**不修改上表任何内容**；仅对若干行号做精化，并补一条上表漏记的证据。复核基线同为 `main` @ `38aef46757`。本段是本文件最后一次追加写入。

### 12.1 行号精化（复核实测）

| 项 | 上表引用 | 复核实测 | 判定 |
| --- | --- | --- | --- |
| REQ-GAP-01 codec 宏体范围 | `486-612`（128 行） | `v3_direct_core.rs:486`（`macro_rules!`）→ `:612`（`}};` 闭合，`:613` 起 `let mut wire`） | ✅ 准确，127 行 |
| REQ-GAP-01 Responses 宏体范围 | `653-760`（108 行） | `kernel.rs:653`（`macro_rules!`）→ `:772`（`}};` 闭合；`:771` 是首个调用点，**在宏内**） | ⚠️ **修正**：宏体实为 `653-772`（**120 行**），上表 `653-760` 截断在了第一个调用点前 |
| REQ-GAP-01 差异块数 | 「10 处差异」 | `diff <(sed -n '486,612p' v3_direct_core.rs) <(sed -n '653,772p' kernel.rs)` → `grep -c '^[<>]'` = **42 行 diff**，归为 **10 个差异块**（10c10 / 10c24 / 10c28 / 10c37 / 10c48 / 55,68d54 / 76c62 / 78c64 / 104,105c90,91 / 107c93 / 118c104 / 122,127d107） | ✅ 「10 块」准确；按 diff 行计为 42 行 |
| REQ-GAP-01 codec 版调用点 | 「5 处（实为 6 处记号）」 | `grep -n "recover_post_selection_build_error!" kernel/v3_direct_core.rs` = **6 处**：`:618`、`:647`、`:655`、`:669`、`:678`、`:687` | ✅ 上表括注「实为 6 处」正确 |
| REQ-GAP-01 Responses 版调用点 | 「4 处：`:771/793/820/832`」 | `grep` 实测 **4 处**：`kernel.rs:771`、`:793`、`:820`、`:832` | ✅ 准确 |
| REQ-GAP-01 唯一真实逻辑差异 | `v3_direct_core.rs:538-552` 多 `C::release_after_error(..)` | 精化为 **`:540-551`**（`if let Err(release_error) = C::release_after_error(` 起，至 `}` 闭 `if let`）；另 codec 版在 **`:783/943/1183/1348/1548`** 还有 5 处同函数调用，Responses 版 **0 处** | ✅ 差异定性准确，行号精化 |
| REQ-GAP-02 Responses 第四份 | `kernel.rs:797-824` | `kernel.rs:797` `let handoff_scope = match (` → 元组三元素 → `_ =>` 分支构造 scope → `:824` `};` 闭合 | ✅ 准确 |
| REQ-GAP-04 outbound 路径 | `request_outbound_format.rs:166-169` | 真实路径为 **`hub_v1/operators/outbound_format/request_outbound_format.rs:166-169`**（上表漏掉 `operators/` 一层）；`project_openai_responses_hosted_web_search_for_selected_target` 定义在 **`hub_v1/operators/outbound_format/request_outbound_builtin_tool_projection.rs:14`** | ⚠️ **补全路径前缀** |
| REQ-GAP-04 判别字面量 6 处 | `hooks.rs:889`、`nodes.rs:648`、`request_outbound_builtin_tool_projection.rs:25/46/306/332` | `grep -rn '"web_search" \| "web_search_preview" \| "web_search_20250305"'` 实测 **6 处**：`hooks.rs:889`、`nodes.rs:648`、`operators/outbound_format/request_outbound_builtin_tool_projection.rs:25/46/306/332` | ✅ 准确（同上需补 `operators/`） |
| REQ-GAP-04 `has_web_search_capability` 三处现算 | `hooks.rs:530 / :568 / :900` | `grep -n 'any(\|capability\| capability == "web_search")' hooks.rs` = **3 处**：`:530`、`:568`、`:900` | ✅ 准确 |
| REQ-GAP-08 二元子集 2 处 | `nodes.rs:658`、`responses_to_anthropic.rs:862`、`request_outbound_format.rs:787` | `nodes.rs:658` 在 `is_v3_client_tool_declaration`（`matches! "web_search" \| "web_search_preview"` → `return false`）；`request_outbound_format.rs` 属 `hub_v1/operators/outbound_format/` | ⚠️ 第二项前缀同上 |
| REQ-GAP-05 Responses Relay 位置 | `responses_relay_runtime_inner.rs:696-716` | 精化为 **`:693-719`**：`:693` `bind_v3_selected_business_auth_kind(` → `:706` `with_client_identity_headers` → `:717` `validate_v3_responses_relay_provider_request_transport_intent` | ⚠️ **起始行 `:693`（上表 `:696` 略偏）** |
| REQ-GAP-07 调用点 | `relay_runtime_core.rs:1093` | **修正为 `:1109`**：`C::validate_client_payload(&req01.payload.0)?;`（`:1110` 紧跟 `C::req_inbound_02(req01)?`）。trait 声明在 `:853` | ⚠️ **修正 `1093 → 1109`** |
| REQ-GAP-07 三 impl | openai `:1305`、gemini `:302`、anthropic `:497` | `grep validate_client_payload`：`relay_runtime_core.rs:853`(trait) + `:1109`(唯一调用) + `openai_chat_relay_runtime.rs:1305` + `anthropic_relay_runtime.rs:497`(no-op) + `gemini_relay_runtime.rs:302` | ✅ 准确 |
| REQ-GAP-09 同文案 3 处 | `direct_runtime_helpers.rs:9`、`responses_relay_runtime_inner.rs:205`、`websocket.rs:212` | `grep -rn "Responses continuation is retired"` = **3 处生产 + 1 处测试**：`kernel/direct_runtime_helpers.rs:9`、`responses_relay_runtime_inner.rs:205`、`routecodex-v3-server/src/websocket.rs:212`、`kernel/tests/exact_pin.rs:61`（测试，不计数） | ✅ 准确 |
| REQ-GAP-10 anthropic 抛错点 | `:1184` | **`:1184`** `return Err(V3AnthropicCodecError::UnpairedWebSearchToolResult {`；枚举定义 `:156`；`hosted_results_by_call` 遍历起于 `:1181` | ✅ 准确 |
| REQ-GAP-10 responses_to_anthropic 关键行 | `:184/:202/:261/:271` | 实测 `expected_ids` 出现在 `:184`、`:202`、`:261`、`:271`、`:274`；`all_results_present` 在 `:271`、判定 `:274` | ✅ 准确 |
| Q2 表 V3Error05 match 位置 | `v3_direct_core.rs:919/1157/1332/1688`；`kernel.rs:1078/1308/1467/1644` | `grep -n "match &policy_result.decision.action"` = **8 处，行号逐一吻合**；`V3Error05ExecutionAction::` 计数：core=30、kernel=24（上表一致） | ✅ 准确 |

### 12.2 上表漏记的补证

**(a) `C::release_after_error` 是 codec 独有、Responses 无的第六处调用面（补强 REQ-GAP-01）**

```
kernel/v3_direct_core.rs:540 :783 :943 :1183 :1348 :1548   → 6 处 C::release_after_error
kernel.rs            → 0 处
```
即 codec 版宏体**内**的 `release_after_error` 只是把 attempt 循环其余 5 处同名调用中「投影/transport 阶段」的那一处搬进了宏内统一处理。这一结构性观察支持上表「宏→算子抽取时必须保留 codec 版多出的 release 分支」的风险结论，并给出**精确清单**：合并宏前必须决定 `release_after_error` 的 6 处调用面是否全部归算子所有。

**(b) Relay 请求链经 `run_v3_relay_request_outbound_graph` 已确实接入节点 6/7/8/9**

复核 `relay_runtime_core.rs:1408`（`run_v3_relay_request_outbound_graph`）+ `:1449`（auth binding）+ `:1477`（`with_handoff_scope`）+ `:1485`（trace `V3ProviderReqOutbound09TransportRequest`），与 `hub_v1/provider_req_compat_06_provider_compat.rs:69` / `provider_req_outbound_08_wire_payload.rs:69` / `provider_req_outbound_09_transport_request.rs:61` 三处 `ProviderRequestStage::{Compat, Wire, Transport}.run` 串成完整链路。**结论**：Relay 侧出站节点算子化是真实的（与基线「Relay 7/8/9 已接线」一致）；**缺口全部集中在 Direct 侧**（`grep -rn "ProviderRequestStage" kernel/` = 0 命中，已复测）。

**(c) `direct_runtime_helpers.rs` 头 27 行的两条合同函数**

- `:1-14` `v3_direct_retired_continuation_error` —— REQ-GAP-09 的真源函数（被 `kernel.rs:170` 调用）。
- `:15-27` `v3_direct_admit_pinned_target` —— 体只有 `Ok(selected)` + 注释 "A pinned route is selected once by Router/Target. Sending the request is not a second admission boundary."。这是**显式记录「不设第二道准入」的合同函数**，建议**不算子化**（与第十一节「反向结论」一致）。

**(d) `V3DirectPolicyStepOutcome` 已是「算子级返回类型」**

`kernel/direct_runtime_helpers.rs:1843` 定义 `pub(crate) enum V3DirectPolicyStepOutcome`（`Retry(next)` / `Return(output)`），`:1849` `apply_v3_direct_policy_result` 消费它。REQ-GAP-01 抽算子时，**直接以该 enum 为算子输出类型**即可，不必新造类型 —— 这是抽取成本低于上表预估的一个正向修正。

**(e) `run_precompiled_request_graph` 生产零调用已复测**

`grep -rn "run_precompiled_request_graph" v3/crates/routecodex-v3-runtime/src/` = **3 处**：`operation_runner/mod.rs:90`（re-export）、`operation_runner/precompiled.rs:483`（定义）、`operation_runner/tests.rs:547`（测试）。生产代码 0 调用，复核上级基线结论。

**(f) `hosted_path` / `HostedPath` 符号 0 命中已复测**

`grep -rn "hosted_path\|HostedPath" v3/crates/` = **0 命中**。上表 Q3 判断成立：所谓「hosted path pending REQ02」是响应链 `inverse_project_client_response` 的语义分支（见 `docs/architecture/v3-verification-map.yml:4613`、`v3-mainline-call-map.yml:9804`），**不是**独立的请求 runtime。

**(g) 未合并分支冲突判定复核**

`git branch -a --list "*v3-request-operator*"` → 本地 + 远端各 1 个 `codex/v3-request-operator-integration-20261202`；`git merge-base --is-ancestor ... main` → **NOT MERGED**（复核通过）。`operation_runner/request_ingress.rs` 与 `ProjectStandardProviderRequestOperator::new` 在 main 上 **0 命中**，确认这些是分支独有产物。

### 12.3 复核总判定

| 维度 | 判定 |
| --- | --- |
| 上表 11 个候选点的存在性 | **11/11 成立** |
| 行号准确性 | **绝大多数准确**；3 处需精化（REQ-GAP-01 Responses 宏体 `653-772` / REQ-GAP-05 起始 `:693` / REQ-GAP-07 调用 `:1109`），2 处需补路径前缀（`hub_v1/operators/outbound_format/…`） |
| 重复度计数 | `payload_wrapper!` 2 份、`handle_provider_request_failure!` 2 份、`commit_route_policy_if_present!` 定义 1 + 调用 2、`handle_error_before_resp03!` 计数 **20**、`recover_post_selection_build_error!` 调用 6 + 4 —— **全部复核通过** |
| 与透明代理合同的冲突判断 | REQ-GAP-07「校验不得成为拒绝门」与 REQ-GAP-10「tool_call↔tool_result 必须成对转发」的警告**完全符合** AGENTS.md 最高优先级条款，是本片段最有价值的部分 |
| 是否修改产品代码 | `git status --porcelain` 仅本片段 + 上游基线 + 另两份片段为 untracked；**未修改任何产品代码** |

---

**报告完成时间**：2026-12-02（追加独立复核附录于同日）
**候选点数**：11（REQ-GAP-01 … REQ-GAP-11），P0×2 / P1×4 / P2×3 / P3×2
**本文件是本次审计唯一写入产物**
