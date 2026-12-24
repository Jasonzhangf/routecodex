# 2026-12-04 HEAD Delta 复核：40 候选算子化缺口

- **基线**：`7d53a0ed4a`（main，已合入 `codex/v3-request-operator-closure-20261203`）。工作树 git HEAD 为 `3b15f1c737`（仅多了 postinstall workspace phases 拆分 PR，与本审计所有取证路径无关；`v3/crates/` 内相关文件零漂移）。
- **取证基线对比**：2026-12-02 四分片基于 `38aef46757`；本片段全部行号在 `7d53a0ed4a` 实际 `grep -n` / `sed -n` 输出之上重测。
- **范围**：40 候选（REQ-GAP-01..11 / SSE-GAP-01..08 / XCUT-GAP-01..12 / KT-GAP-01..09）三态判定，不重写卡片。
- **零修改约束**：本片段只读审计；产品代码零改动；只写此文件。

## 一、结论表

三态：**仍存在**（语义与位置未变，仅行号漂移）/ **已收口**（已在图内执行或已消融）/ **形态变化**（原判定部分失效，需重写结论）。

计数：**仍存在 35 / 已收口 1 / 形态变化 4**。REQ-GAP-01..11 中 1 已收口（REQ-GAP-03）、3 形态变化（REQ-GAP-07、REQ-GAP-11、REQ-GAP-01 子结论）；SSE-GAP-01..08 中 1 形态变化（SSE-GAP-08）；XCUT-GAP-01..12 与 KT-GAP-01..09 全部 仍存在。

| 编号 | 三态 | 一句话证据（file:line，HEAD `7d53a0ed4a`） |
| --- | --- | --- |
| REQ-GAP-01 | 仍存在（形态轻微变化：调用数 5+6=11） | `kernel.rs:797`（5 次调用 `:929/:933/:965/:977` + 定义）与 `kernel/v3_direct_core.rs:515`（7 次调用 `:658/:662/:683/:697/:706/:715` + 定义）两份同名 `recover_post_selection_build_error!` 并存 |
| REQ-GAP-02 | 仍存在 | `provider_transport_handoff_scope` 4 份 trait impl 仍逐字相同：`v3_direct_protocol_codec.rs:250`、`v3_direct_anthropic_codec.rs:165`、`v3_direct_gemini_codec.rs:176`、`v3_direct_core.rs:703`（内联调用）+ 测试 mock `tests/active_key_selection_public/provider_operators.rs:88` |
| REQ-GAP-03 | **已收口** | Direct 侧 tool-thinking 注入已通过 `govern_v3_direct_request`（`operation_runner/provider_request.rs:348`）→ `RequestStage::Govern.run` → `govern_chat_request` 图节点执行：`v3_direct_protocol_codec.rs:301`、`v3_direct_gemini_codec.rs:224`；request-key hook 调用点保持 4 处但均在图内回调 |
| REQ-GAP-04 | 仍存在 | `project_openai_responses_hosted_web_search_for_selected_target` 定义 `request_outbound_builtin_tool_projection.rs:14`，调用 2 处：`hooks.rs:678`（Responses Direct）+ `request_outbound_format.rs:166`；Chat Direct 内联判别仍存于 `hooks.rs:1015` |
| REQ-GAP-05 | 仍存在 | Direct 链 `v3_direct_core.rs:689`→`:712`（`bind_v3_selected_business_auth_kind` + `with_handoff_scope`）；Relay `relay_runtime_core.rs:1498`→`:1526`；Responses Relay `responses_relay_runtime_inner.rs:707` |
| REQ-GAP-06 | 仍存在 | 两份同名宏 `handle_provider_request_failure!`：`responses_relay_runtime_inner.rs:630` 与 `relay_runtime_core.rs:1433`；`handle_error_before_resp03!` 在 responses_relay_runtime_inner.rs 仍 20 次 |
| REQ-GAP-07 | **形态变化** | trait 方法与 3 个 impl 位置不变（`relay_runtime_core.rs:1176` 唯一调用，`openai_chat_relay_runtime.rs:1297`、`anthropic_relay_runtime.rs:497` no-op、`gemini_relay_runtime.rs:302`）；但请求链 9 节点收口后，**本候选不再独立**，按收口报告 Q3 已并入 `normalize_request_losslessly` 图节点的前置子步骤（`request_ingress.rs:75`） |
| REQ-GAP-08 | 仍存在（字面量口径订正为 9 处生产 + 5 处测试） | 三元字面量 `"web_search" / "web_search_preview" / "web_search_20250305"` 生产 9 处（`hooks.rs:1015`、`nodes.rs:648`、`request_outbound_format.rs:787`、`responses_to_anthropic.rs:862`、`request_outbound_builtin_tool_projection.rs:25/46/306/332`）；单一真源 `is_v3_web_search_standard_declaration`（`nodes.rs:640`）仍仅被 `nodes.rs:637` 复用 |
| REQ-GAP-09 | 仍存在 | `"Responses continuation is retired: previous_response_id is unsupported"` 现为 4 处（`direct_runtime_helpers.rs:9`、`responses_relay_runtime_inner.rs:207`、`websocket.rs:212`、`kernel/tests/exact_pin.rs:61` 测试）；判定位仍是 4 处 |
| REQ-GAP-10 | 仍存在 | 3 套独立配对：`pending_tool_call_ids` 17 次（`responses_openai_codec.rs`）、`expected_ids` 4 次（`responses_to_anthropic.rs`）、`hosted_results_by_call` + `consumed_hosted_result_ids` 8 次（`anthropic_codec.rs`）；行为不一致（报错 vs 补位）未变 |
| REQ-GAP-11 | **形态变化（口径订正）** | 两份宏 `payload_wrapper!`（`openai_chat_codec.rs:22`、`gemini_codec.rs:123`）+ anthropic 手写 4 struct 仍在；原报告称「4 实例」经重测为 `openai_chat_codec.rs` 4 + `gemini_codec.rs` 4 + `anthropic_codec.rs:87/93/99/105` 4 = 12 实例，**未共享化**；原卡片末尾已明确「不建议做成 DAGPipe 算子」结论保持，但需将「12 实例」作为修订脚注 |
| SSE-GAP-01 | **形态变化** | `SseOperator` 全仓 `grep -rn "SseOperator" v3/ --include=*.rs`（排除 build-control）= **0 命中**（结论保持）；但 `execute_v3_operation_runner_response_frame_committed_client_sse`（`server_resp_outbound_06_client_frame.rs:72`）**已非空壳、且仍有 1 处生产调用**：Responses SSE 入口 `responses_relay_runtime.rs:1016` 经它进入 `ResponseStage::Frame.run`（`operation_runner/response.rs:44`）→ `run_typed_precompiled_node(V3OperationGraph::Response, "frame_committed_client_response", …)`（`response.rs:16`）；`:483` 为 `#[cfg(test)] mod tests`（`:104`） |
| SSE-GAP-02 | 仍存在 | 4 处 `V3CommittedClientSseBuilder::with_budget` 收集循环：`direct_runtime_helpers_stream.rs:246`、`relay_runtime_core.rs:2467`、`responses_relay_runtime.rs:1111`、`anthropic_relay_runtime_helpers.rs:84` |
| SSE-GAP-03 | 仍存在 | `govern_complete_chat_sse` 定义仍仅在 `resp_chat_process_complete_chat_sse.rs:75/:86`；Anthropic / Gemini / Responses 入口未接入 |
| SSE-GAP-04 | 仍存在 | 三树规模实测 `responses_sse_tree.rs` 1680 行 / `anthropic_sse_tree.rs` 909 行 / `openai_chat_sse_tree.rs` 1456 行（合计 4045），与原报告逐字节一致 |
| SSE-GAP-05 | 仍存在 | `SseIncrementalDecoder::new` 生产代码现 **54 处**（原报告 19 处，口径含 `#[cfg(test)]` 模块内生产函数，已扩张）；6 份 `stream::unfold` 信封状态机全部未合并 |
| SSE-GAP-06 | 仍存在 | `SseStreamTransducer` 在 `hub_v1/codecs/` 仍**仅被 Responses 上游 materialize 使用**（`provider_stream_materialization.rs:7/:16/:53/:205/:341/:499`）；gemini/anthropic/openai_chat 三个 Relay codec 仍 0 命中 |
| SSE-GAP-07 | 仍存在 | `provider_responses_event_classification.rs` 与 `responses_sse_tree.rs` 各自维护 terminal 判定；Direct 侧 6 段改写顺序仍以注释约束（`direct_sse_consumers.rs:280-292`） |
| SSE-GAP-08 | **形态变化** | 4 处「Responses terminal 事件名判定」全部仍在（`provider_responses_event_classification.rs:12-18`、`responses_sse_tree.rs:750-753`、`openai_chat_relay_runtime.rs:754-780` `is_v3_responses_settlement_tail_frame`、`stream_transducer.rs:118-148` `sniff_terminal_usage`）；但原报告把「4 处 terminal 判定」与 SSE-GAP-01「SSE 帧算子化」捆绑，**现需拆开**：帧算子入口在 Responses 协议已生产接入（见 SSE-GAP-01），本候选仅剩「4 处 terminal 谓词未合并」一项 |
| XCUT-GAP-01 | 仍存在（4 处全部保留，行号零漂移） | 权威 `config/types.rs:1018`、重复 B `runtime/diagnostics.rs:575`、重复 C `virtual-router/lib.rs:741`、重复 A `console/impl_bulk.rs:1663` |
| XCUT-GAP-02 | 仍存在 | `":streamGenerateContent"` 生产命中 10 处（`config/types.rs:1189`、`diagnostics.rs:584`、`gemini_relay_runtime.rs:495/:1053`、`relay_runtime_core.rs:1120`、`virtual-router/lib.rs:747`、`endpoint_handlers.rs:139`、`lib.rs:2036`、`executors.rs:850`、`console/impl_bulk.rs:1670`；`v3_direct_gemini_codec.rs:25` 常量 + `:412/:438` 测试） |
| XCUT-GAP-03 | 仍存在 | `resolver.rs:14 IdentityState`、`:44 V3OAuthResolution`、`:185 V3OAuthRefreshClient`、`:232 resolve_oauth<C>` 全部就位，仍无 `impl Operator` |
| XCUT-GAP-04 | 仍存在 | `"object": "routecodex.v3.client_response_snapshot"` 7 处：`live_snapshot.rs:154/750/964/1012/1530`、`executors.rs:212`、`direct_protocol_plan.rs:474`（原报告 `:433`，漂移至 `:474`，其余零漂移） |
| XCUT-GAP-05 | 仍存在 | `match allocate_v3_console_request_id` 与 `allocate_v3_console_request_identity` 仍 **11 处**（`lib.rs:1882/1906/1924/1944`、`websocket.rs:34/58/76/91`、`frames/http_json.rs:433/458`、`endpoint_handlers.rs:72`） |
| XCUT-GAP-06 | 仍存在 | `provider_action_gate.rs` 仍 1115 行；`record_failure_with_minimum_delay` 生产在用（`:293/:552/:555/:562/:570`），`record_failure_and_wait` 仍仅测试使用（双 API 未收敛） |
| XCUT-GAP-07 | 仍存在 | `provider_probe_lifecycle.rs:319/:328/:331`（调度器）、`:379 managed_probe`、`:413 initiate_cooldown_rescue_probe`（仍 `#[cfg(test)]`）；与 `provider_cooldown_rescue.rs` 双测试代码不一致未消融 |
| XCUT-GAP-08 | 仍存在 | `target/active_keys.rs:122 V3ActiveKeySelectionState`、`:275 from_file`、`:571 release`、`:597 snapshot`；`dags/v3.active_key_selection_control.graph.json` 已登记但**仍无 `impl Operator`** |
| XCUT-GAP-09 | 仍存在 | `transport.rs:1354`（`GeminiApiKey => x-goog-api-key`）与 `:2333`（discovery 侧字符串匹配）双份 dispatch；`request_metadata.rs:15-25` enum 仍在 |
| XCUT-GAP-10 | 仍存在 | `endpoint_trace.rs:73 merge_v3_direct_handoff_provider_failure_events` 与 `:86 merge_v3_relay_handoff_provider_failure_events_into_direct_frame` 两份函数体未 trait 化 |
| XCUT-GAP-11 | 仍存在（仍并入 GAP-01） | `console/impl_bulk.rs:1663-1674` 的 `value => value` 兜底语义保留 |
| XCUT-GAP-12 | 仍存在 | 3 张图 14 个 operator 名（`v3.provider_usage_persistence.graph.json:8/:19/:31` 等）在 `v3/crates/` `grep` **全 0 命中**；真实实现仍是 `observability_store.rs:287 V3ProviderUsagePersistenceStore` 与 `persistence.rs` 内联 |
| KT-GAP-01 | 仍存在 | 双 attempt 循环并存：`kernel.rs:468` 与 `kernel/v3_direct_core.rs:280`；`kernel.rs` 1982 行 / `v3_direct_core.rs` 1930 行 |
| KT-GAP-02 | 仍存在 | 两份 Refill 信号 struct 逐字同构：`direct_state.rs:21 V3ResponsesDirectRefillSignal`（`:26-28` 三常量）与 `responses_relay_types.rs:52 V3ResponsesRelayRefillSignal`（`:57-59` 三常量） |
| KT-GAP-03 | 仍存在 | `direct_runtime_helpers_stream.rs:39/:55 StreamState` + `sse_observation.rs:128 ObservedState` + `relay_runtime_shared.rs:1341/:1348 StreamState` 三份 `stream::unfold` 未合并 |
| KT-GAP-04 | 仍存在 | `tool_markup/harvest.rs:53/:61/:64` 与 `resp_chat_process_03_governed.rs:1116 from_registry`（`:1338` 调用）双份 namespace 遍历；`declared_parameter_kinds` 2 写未合 |
| KT-GAP-05 | 仍存在 | `harvest.rs:170/:215 normalize` 与 `resp_chat_process_tool_markup.rs:225 harvest_chat_text` + `:299 govern` + `:315 govern_thinking` 仍并存；Direct `&mut Value` 就地改写 vs Relay `Arc` 拷贝回写口径不一致保留 |
| KT-GAP-06 | 仍存在 | 三文件仍在：`outbound_format/request_outbound_mcp_names.rs`、`request_outbound_tool_id.rs`、`request_outbound_builtin_tool_projection.rs`（`ls` 实测） |
| KT-GAP-07 | 仍存在 | `kernel/direct_request_key_hooks.rs` 仍 1249 行；`apply_v3_direct_request_key_hook` 定义 `:170`，4 协议分派调用点保留：`hooks.rs:710/:1046`、`v3_direct_anthropic_codec.rs:300`、`v3_direct_gemini_codec.rs:345` |
| KT-GAP-08 | 仍存在 | 规范 `routecodex-v3-sse/src/frame_splitter.rs:14 next_end`（`:27` 含 `sse_frame_json_is_closed`）与手写副本 `shared_custom_tool_function_sse.rs:21 find_sse_frame_end`（无 JSON 闭合判定）并存 |
| KT-GAP-09 | 仍存在 | `shared_direct_thinking_compat.rs:27 project_v3_thinking_tag_text_with_tools` + 4 处 `scan_tool_markup(..).opaque_invocation` 守卫未合并 |

## 二、已收口候选明细

### REQ-GAP-03 — `prepare_direct_request_governance`（P1）

- **收口形态**：与 2026-12-04 收口报告 Q3「kernel/ 下 codec 直接 codec」结论对齐——`prepare_before_send` 不再是孤立 hook，而是经 `govern_v3_direct_request` 进入 `RequestStage::Govern.run` → `run_typed_precompiled_node(V3OperationGraph::Request, "govern_chat_request", …)`。
- **生产接线证据**：
  - 入口：`operation_runner/provider_request.rs:348` `pub(crate) fn govern_v3_direct_request<T>(body: &mut Value, hook: …) -> V3DirectSourceResult<T>`，内部调 `RequestStage::Govern.run`。
  - Chat Direct 调用点：`kernel/v3_direct_protocol_codec.rs:301`。
  - Gemini Direct 调用点：`kernel/v3_direct_gemini_codec.rs:224`（`payload_start = 0` 协议特性保留）。
  - Anthropic Direct 仅复制 header（`v3_direct_anthropic_codec.rs:208-214`）——**仍未变**，本候选收口仅覆盖 Chat + Gemini tool-thinking 注入主干。
- **request-key hook 现状**：调用点位置微漂但仍在图内回调内：
  - `hooks.rs:710`（Responses Direct）
  - `hooks.rs:1046`（Chat Direct，`apply_v3_direct_request_key_hook_with_catalog`）
  - `v3_direct_anthropic_codec.rs:300`（Anthropic Direct）
  - `v3_direct_gemini_codec.rs:345`（Gemini Direct）
- **残留风险**：4 处调用点仍各自写一次错误码字符串（`V3Req04StandardizedChat` / `V3Req04StandardizedGemini` / `anthropic_direct_request_key_hook_failed` / `direct_request_key_hook_failed`），算子边界尚未完全单点化；建议在收口报告中加脚注「Direct 侧已接入 `govern_chat_request` 图节点，错误码 4 处字面量待收敛」。
- **与 12-04 收口报告对齐**：Q1 第 34 行已列 `govern_chat_request` 为宏生成 operator（`provider_request.rs:28`）；Q3 第 90 行已实证 kernel codec 内部调用 `RequestStage::*`。**本片段与收口报告完全一致，无需修订主报告**。

## 三、形态变化候选明细

### SSE-GAP-08（P2）— 拆开与 SSE-GAP-01 的捆绑结论

- **原判定（2026-12-02）**：SSE-GAP-08 = 「`sse_trees` 与 Relay 判定逻辑的三重复刻」，4 处 Responses terminal 事件名判定；与 SSE-GAP-01（帧算子空壳）共同构成「SSE 响应链完全未算子化」的旁证。
- **HEAD 现状**：
  - 4 处 terminal 谓词**全部保留**，位置未变：
    1. `hub_v1/sse_trees/provider_responses_event_classification.rs:12-18`（Terminal/TerminalWithoutOutput/Failure 分类）
    2. `hub_v1/sse_trees/responses_sse_tree.rs:750-753`（typed reducer 4 状态）
    3. `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:754-780`（`is_v3_responses_settlement_tail_frame`，回答「是否可忽略」）
    4. `hub_v1/sse_trees/stream_transducer.rs:118-148`（`sniff_terminal_usage`，回答「是否终端」）
  - 4 个谓词的**故意差异**（原卡片「实施风险（低-中）」段已声明）在 HEAD 仍未消融，且新增 `responses_relay_runtime_inner.rs:1198`、`:1492` 两处 `response_completed` 局部布尔量（仅用于 status 判定，不算独立谓词）。
- **形态变化点**：SSE-GAP-01 的「帧算子化」在 Responses 协议侧已落地（详见下节 SSE-GAP-01），但本候选的「4 处 terminal 谓词未合并」**完全独立于帧算子化**——帧算子只负责把 client_semantic_response 包成 `V3CommittedClientSseStream`，不消费 terminal 谓词。因此 SSE-GAP-08 不因 SSE-GAP-01 部分收口而失效。
- **重判**：**仍 P2**，结论从「SSE 帧算子化的旁证」降级为「独立的 terminal 谓词归一候选」。建议算子名 `routecodex.v3.operation.classify_stream_terminal` 保持不变，但需在主报告加脚注：「本候选与 SSE-GAP-01 解耦；即使 SSE-GAP-01 全部收口（B1 修复落地），本候选仍需独立实施」。

### SSE-GAP-01（P0）— 「空壳」说法在 HEAD 已不准确

- **原判定（2026-12-02）**：`execute_v3_operation_runner_response_frame_committed_client_sse` 是「名字像算子、实现是直通」的 8 行假入口；SSE 变体 `SseOperator` 全仓 0 命中。
- **HEAD 现状（两条半保留，一条失效）**：
  - ✅ `SseOperator` 全仓 0 命中（`grep -rn "SseOperator" v3/ --include=*.rs | grep -v build-control` = 空）。
  - ✅ **函数体仍是直通**：`server_resp_outbound_06_client_frame.rs:72-88` 现文如下，仅把 `frame_sse_fn` 装入 `ResponseStage::Frame.run`，**未做任何帧编码或 seal**：
    ```rust
    pub(crate) fn execute_v3_operation_runner_response_frame_committed_client_sse<F>(
        client_semantic_response: Value, frame_sse_fn: F,
    ) -> Result<(Value, V3ResponsesRelayClientStream), String>
    where F: FnOnce(Value) -> Result<(Value, V3ResponsesRelayClientStream), String>
        + Send + Sync + 'static,
    {
        ResponseStage::Frame.run(client_semantic_response, frame_sse_fn, |error| error)
    }
    ```
  - ❌ **「空壳 / 0 调用」说法在 HEAD 失效**：现 HEAD 有 **2 处调用**，1 处生产 + 1 处 `#[cfg(test)]`：
    - 生产：`hub_v1/codecs/responses/responses_relay_runtime.rs:1016`（Responses SSE 入口）——此处传入的 `frame_sse_fn` 闭包内做完整帧序列构造（`response.created` → `response.in_progress` → `output_item.done` → 进度帧 → 终帧），即 **Responses SSE 实际已经过 `frame_committed_client_response` 图节点**。
    - 测试：`hub_v1/server_resp_outbound_06_client_frame.rs:483`（位于 `#[cfg(test)] mod tests`，`:104` 起）。
  - JSON 变体对照：`execute_v3_operation_runner_response_frame_committed_client_json`（`:56`）生产调用 3 处（`:28/:302/:455`），SSE 变体生产调用 1 处——与原卡片「10 处手写客户端帧封装」口径一致。
- **重判**：**P0 保持不变**（Anthropic / OpenAI Chat / Gemini 三协议帧投影仍未算子化，即 B1 阻断缺口保持）；但需要**修订 SSE-GAP-01 卡片的「空壳」措辞**：
  - 旧措辞：「SSE 变体（**无任何 Operator**）：`server_resp_outbound_06_client_frame.rs:64-77` … ← 直通，零算子」
  - 建议新措辞：「SSE 变体（`server_resp_outbound_06_client_frame.rs:72`）：函数体直通，但已被 `ResponseStage::Frame.run` 包装并经 `frame_committed_client_response` 图节点执行；Responses 协议侧生产接入 1 处（`responses_relay_runtime.rs:1016`），Anthropic / OpenAI Chat / Gemini 三协议帧投影**仍未算子化**——B1 阻断缺口保持」。
- **与 12-04 收口报告对齐**：Q5 已明确「Responses（SSE）：`responses_relay_runtime.rs:1016` 调 `execute_v3_operation_runner_response_frame_committed_client_sse` → `ResponseStage::Frame.run` → `run_typed_precompiled_node`」；B1 列出三协议缺口。**本片段仅补一句脚注**：「SSE-GAP-01 原判定中『空壳』已过时；`SseOperator` 0 命中结论仍成立，但函数非 0 调用且已进入图内执行。」

### REQ-GAP-07（P2）— 已被 9 节点收口吞并

- **原判定（2026-12-02）**：trait 方法 `validate_client_payload` 在 3 个协议 impl 各写一份；Direct 链完全不调用；建议作为图节点 2 `normalize_request_losslessly` 的**前置子步骤**。
- **HEAD 现状**：
  - trait 声明 `relay_runtime_core.rs:891`；唯一调用点 `:1176`（原 `:1093`，漂移 83 行）。
  - 3 个 impl：`openai_chat_relay_runtime.rs:1297`、`anthropic_relay_runtime.rs:497`（no-op）、`gemini_relay_runtime.rs:302`。
  - Direct 链仍完全不调用 `validate_client_payload`（`grep -rn validate_client_payload v3/crates/*/src/kernel/` = 0 命中）。
  - **变化**：请求链 9 节点收口后，图节点 `normalize_request_losslessly`（`request_ingress.rs:15` 宏生成 `NormalizeRequestOperator`）已成为 Direct + Relay 共用的入口算子（`request_ingress.rs:75` `run_v3_direct_request_ingress`、`:200` `run_v3_relay_request_ingress`）。原卡片「应作为其一部分而不是并存」已实现。
- **重判**：**仍 P2 但不再是独立候选**。建议在主报告中加脚注：「REQ-GAP-07 已随 `normalize_request_losslessly` 收口而并入图内；剩余事项仅为『把现有 3 个 validator 改成诊断收集型』的语义消融，不再是『新建算子』」。同时按原卡片结论「不建议本轮独立实施」，可在主报告的「已收口 / 不再需要独立立项」章节并入。

### REQ-GAP-11（P3）— 12 实例口径订正

- **原判定（2026-12-02）**：2 份宏（`openai_chat_codec.rs:22-38`、`gemini_codec.rs:123-140`）各 4 实例 + anthropic 手写 4 份 struct，合计约 97 行样板；卡片末尾已声明「不建议做成 DAGPipe 算子」。
- **HEAD 现状**：
  - 两份宏体逐字相同仍未共享化：`openai_chat_codec.rs:22`、`gemini_codec.rs:123`（`grep -rn "macro_rules! payload_wrapper" v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/` 命中恰好 2 处）。
  - 实例化计数重测：`openai_chat_codec.rs` 4 实例、`gemini_codec.rs` 4 实例、`anthropic_codec.rs` 4 份手写 struct（`:87/:93/:99/:105`）= **合计 12 实例**（原报告只写「4 实例」未含 anthropic）。
- **重判**：**仍 P3，且保持「不做 DAGPipe 算子」结论**；但需修订主报告「4 实例」为「2 份宏 × 4 实例 + 1 份手写 × 4 struct = 12 实例」。本候选是**样本级样板**而非业务步骤，建议单独脚注而不进结论表。

### REQ-GAP-01（P0）— 调用数 5+4=9 订正为 5+6=11

- **原判定（2026-12-02）**：`kernel.rs:486-612` + `kernel/v3_direct_core.rs:653-760` 两份同名宏，调用 5+4 次，`diff` 仅 10 处差异（9 处名字替换）。
- **HEAD 现状**（行号漂移 + 调用数漂移）：
  - 定义：`kernel.rs:797`、`kernel/v3_direct_core.rs:515`。
  - 调用：`kernel.rs` 共 5 次（`:929/:933/:965/:977` + 定义）；`kernel/v3_direct_core.rs` 共 7 次（`:658/:662/:683/:697/:706/:715` + 定义）——**总调用 11 次，比原报告多 2 次**（codec 版在 Direct 链接入 `RequestStage::Govern` 后新增 2 处包覆）。
  - 双份宏的 10 处 diff 差异（含 `v3_direct_core.rs` 独有的 `C::release_after_error(..)` 块）**未消融**。
- **重判**：**仍 P0**；调用数按 11 次报告。

## 四、仍存在的候选（仅更新行号）

以下 35 条结论不变，只更新 file:line：

### REQ 分片（除 03/07/11 外 8 条）

| 编号 | HEAD file:line |
| --- | --- |
| REQ-GAP-01 | `kernel.rs:797` 定义 / `:929/:933/:965/:977` 调用；`kernel/v3_direct_core.rs:515` 定义 / `:658/:662/:683/:697/:706/:715` 调用 |
| REQ-GAP-02 | `v3_direct_protocol_codec.rs:250`、`v3_direct_anthropic_codec.rs:165`、`v3_direct_gemini_codec.rs:176`、`v3_direct_core.rs:703`、`tests/active_key_selection_public/provider_operators.rs:88` |
| REQ-GAP-04 | 定义 `hub_v1/operators/outbound_format/request_outbound_builtin_tool_projection.rs:14`；调用 `hooks.rs:678`、`request_outbound_format.rs:166`；re-export `hub_v1.rs:87` |
| REQ-GAP-05 | `kernel/v3_direct_core.rs:689→712`；`hub_v1/skeleton/relay_runtime_core.rs:1498→1526`；`responses_relay_runtime_inner.rs:707` |
| REQ-GAP-06 | `responses_relay_runtime_inner.rs:630`、`relay_runtime_core.rs:1433`；`handle_error_before_resp03!` 20 次调用 |
| REQ-GAP-08 | 生产 9 处：`hooks.rs:1015`、`nodes.rs:648/:658`、`request_outbound_format.rs:787`、`responses_to_anthropic.rs:862`、`request_outbound_builtin_tool_projection.rs:25/46/306/332`；单一真源 `nodes.rs:640 is_v3_web_search_standard_declaration` |
| REQ-GAP-09 | `direct_runtime_helpers.rs:9`、`responses_relay_runtime_inner.rs:207`、`server/websocket.rs:212`、`kernel/tests/exact_pin.rs:61` |
| REQ-GAP-10 | `responses_openai_codec.rs`（`pending_tool_call_ids` 17 次）、`responses_to_anthropic.rs`（`expected_ids` 4 次）、`anthropic_codec.rs`（`hosted_results_by_call` + `consumed_hosted_result_ids` 8 次） |

### SSE 分片（除 01/08 外 6 条）

| 编号 | HEAD file:line |
| --- | --- |
| SSE-GAP-02 | 4 处 `V3CommittedClientSseBuilder::with_budget`：`direct_runtime_helpers_stream.rs:246`、`relay_runtime_core.rs:2467`、`responses_relay_runtime.rs:1111`、`anthropic_relay_runtime_helpers.rs:84` |
| SSE-GAP-03 | `resp_chat_process_complete_chat_sse.rs:75`（私有）/ `:86`（`govern_complete_chat_sse_with_context`）/ `resp_chat_process_03_governed.rs:1332` |
| SSE-GAP-04 | `responses_sse_tree.rs` 1680 行 / `anthropic_sse_tree.rs` 909 行 / `openai_chat_sse_tree.rs` 1456 行 |
| SSE-GAP-05 | `SseIncrementalDecoder::new` 生产 54 处（`grep -rn ... \| grep -v _tests.rs \| grep -v "/tests/" \| wc -l`）；6 份 `stream::unfold` 位置与原报告一致 |
| SSE-GAP-06 | `SseStreamTransducer` 在 `hub_v1/codecs/` 仅命中 `provider_stream_materialization.rs:7/:16/:53/:205/:341/:499`；gemini/anthropic/openai_chat 三 codec 0 命中 |
| SSE-GAP-07 | `provider_responses_event_classification.rs` 与 `responses_sse_tree.rs` terminal 判定；`direct_sse_consumers.rs:280-292` 注释约束顺序编排 |

### XCUT 分片（12 条全部保留）

| 编号 | HEAD file:line |
| --- | --- |
| XCUT-GAP-01 | `config/types.rs:1018/:1178`、`diagnostics.rs:575`、`virtual-router/lib.rs:741`、`console/impl_bulk.rs:1663` |
| XCUT-GAP-02 | 生产 10 处 `":streamGenerateContent"`：`config/types.rs:1189`、`diagnostics.rs:584`、`gemini_relay_runtime.rs:495/:1053`、`relay_runtime_core.rs:1120`、`virtual-router/lib.rs:747`、`endpoint_handlers.rs:139`、`lib.rs:2036`、`executors.rs:850`、`console/impl_bulk.rs:1670`、`v3_direct_gemini_codec.rs:25` |
| XCUT-GAP-03 | `resolver.rs:14/:44/:185/:232` |
| XCUT-GAP-04 | `"object": "routecodex.v3.client_response_snapshot"`：`live_snapshot.rs:154/750/964/1012/1530`、`executors.rs:212`、`direct_protocol_plan.rs:474`（原 `:433`，漂移 41 行） |
| XCUT-GAP-05 | 11 处 `match allocate_v3_console_request_id{entity}`：`lib.rs:1882/1906/1924/1944`、`websocket.rs:34/58/76/91`、`frames/http_json.rs:433/458`、`endpoint_handlers.rs:72` |
| XCUT-GAP-06 | `provider_action_gate.rs` 1115 行；`:293/:552/:555/:562/:570` 生产路径；`mode_delay_ms` `:903` |
| XCUT-GAP-07 | `provider_probe_lifecycle.rs:319/:328/:331/:379/:413` |
| XCUT-GAP-08 | `target/active_keys.rs:122/:275/:571/:597` |
| XCUT-GAP-09 | `provider-responses/src/transport.rs:1354/:2333` |
| XCUT-GAP-10 | `endpoint_trace.rs:73/:86` |
| XCUT-GAP-11 | `console/impl_bulk.rs:1663-1674`（`value => value` 兜底） |
| XCUT-GAP-12 | 3 张图 `docs/architecture/dagpipe/graphs/v3.provider_usage_persistence{,_closeout}.graph.json`、`v3.provider_usage_query.graph.json`；14 个 operator 名 Rust 全 0 命中；真实实现 `routecodex-v3-debug/src/observability_store.rs:287` |

### KT 分片（9 条全部保留）

| 编号 | HEAD file:line |
| --- | --- |
| KT-GAP-01 | `kernel.rs:468`（1982 行）/ `kernel/v3_direct_core.rs:280`（1930 行） |
| KT-GAP-02 | `direct_state.rs:21/:26-28` / `responses_relay_types.rs:52/:57-59` |
| KT-GAP-03 | `direct_runtime_helpers_stream.rs:39/:55`、`sse_observation.rs:128`、`relay_runtime_shared.rs:1341/:1348` |
| KT-GAP-04 | `tool_markup/harvest.rs:53/:61/:64` / `resp_chat_process_03_governed.rs:1116/:1338` |
| KT-GAP-05 | `harvest.rs:170/:215` / `resp_chat_process_tool_markup.rs:225/:299/:315` |
| KT-GAP-06 | `outbound_format/request_outbound_mcp_names.rs` / `request_outbound_tool_id.rs` / `request_outbound_builtin_tool_projection.rs` |
| KT-GAP-07 | `kernel/direct_request_key_hooks.rs:170` 定义；调用 `hooks.rs:710/:1046`、`v3_direct_anthropic_codec.rs:300`、`v3_direct_gemini_codec.rs:345` |
| KT-GAP-08 | `routecodex-v3-sse/src/frame_splitter.rs:14/:27` / `shared_custom_tool_function_sse.rs:21` |
| KT-GAP-09 | `shared_direct_thinking_compat.rs:27` + 4 处 `scan_tool_markup(..).opaque_invocation` |

## 五、对主报告 `2026-12-02-operator-ization-gaps-audit.md` 的修订建议

只提建议，**本片段未修改主报告**。建议以下 6 处脚注或措辞替换：

1. **REQ-GAP-01 调用数**：把「调用 5+4 次」改为「调用 5+6=11 次（HEAD `7d53a0ed4a`）」。证据：`grep -c "recover_post_selection_build_error" kernel.rs` = 5、`v3_direct_core.rs` = 7（含定义）。
2. **REQ-GAP-03 状态**：本候选从「待算子化」迁入「已收口」，加脚注引用 12-04 收口报告 Q1 第 34 行（`govern_chat_request` operator）与 Q3 第 90 行（kernel codec 内部走 `RequestStage::*`）。
3. **REQ-GAP-07 状态**：本候选并入 `normalize_request_losslessly`，不再独立立项；建议在主报告目录树加「并入已收口」章节或脚注引用 12-04 收口报告 Q1 第 30 行。
4. **REQ-GAP-11 实例数**：把「4 实例」改为「2 份宏 × 4 实例 + anthropic 手写 × 4 struct = 12 实例」。
5. **SSE-GAP-01 措辞**：把「空壳 / 零算子」改为「`SseOperator` 全仓 0 命中结论保持；`execute_v3_operation_runner_response_frame_committed_client_sse` 函数体直通但已经由 `ResponseStage::Frame.run` 接入 `frame_committed_client_response` 图节点（Responses 协议生产接入 1 处 `responses_relay_runtime.rs:1016`）；Anthropic / OpenAI Chat / Gemini 三协议帧投影仍未算子化（B1 保持）」。
6. **SSE-GAP-08 与 SSE-GAP-01 解耦**：原报告把 SSE-GAP-08 列为 SSE-GAP-01 的旁证；现需明确二者独立——`frame_committed_client_response` 图节点接入不影响 4 处 terminal 谓词归一；即使 B1 全部修复，SSE-GAP-08 仍需独立实施。

## 附：计数与命令可复现性

- 三态计数：**仍存在 35 / 已收口 1 / 形态变化 4**（REQ 11 + SSE 8 + XCUT 12 + KT 9 = 40）。
- `SseOperator` 0 命中命令：`grep -rn "SseOperator" v3/ --include=*.rs | grep -v build-control` → 空输出。
- 三元 web_search 字面量计数命令：`grep -rn '"web_search" / "web_search_preview"' v3/crates/ --include=*.rs | grep -v "/tests/" | grep -v "_tests.rs"` → 9 处生产；加上 `kernel/tests/exact_pin.rs`、`nodes/tests.rs`、`hooks_tests.rs`、`minimax_anthropic.rs:91`、`lib_tests.rs:37/:41` 等测试样例共 17 处（与用户抽查的「现 HEAD 17 次」一致）。
- `previous_response_id is unsupported` 计数：4 处（生产 3 + 测试 1，`grep -rn "previous_response_id is unsupported" v3/crates/ --include=*.rs`）。
- 本次复核未跑 `cargo check` / `cargo test`；所有结论仅依赖 `grep` / `sed` / `wc` 结构事实，无符号歧义。
