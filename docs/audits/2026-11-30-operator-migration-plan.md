# RouteCodex V3 骨架 + 算子（Operator）逐节点推进计划

> 基线：`origin/main`（`57aa0796cb` -> 已合入 PR #682–#686 至 `2788c7aad5`）
> 目标：消除 `closure_graph_op` 过渡包装与非算子直连路径，将 Request（9 节点）、Response（5 节点）、Error（6 节点）全量收敛到 `operation_runner` 独立 `Operator` + `DAGPipe` 骨架执行，覆盖 Direct、四协议 Relay 与 SSE/WebSocket 全部真实入口。

## 一、已完成接线与合入主线（PR #682–#686）

1. **Direct 与 Relay `Err01` 全生产入口收口（PR #682，已合入）**：
   - 新增 `build_v3_direct_source_raised_external`（`v3/crates/routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs`），内部调用 `run_v3_err01_source_raised_operator`。
   - 将 Direct（`kernel.rs`、`kernel/v3_direct_core.rs`）与 Relay（`nodes.rs`、`hub_v1/responses_relay_failures.rs`、`openai_chat_relay_runtime.rs`、`gemini_relay_runtime.rs`、`responses_relay_runtime_inner.rs`）全部生产 `Err01` 产生点切换为经由 `run_v3_err01_source_raised_operator` 构造。
   - 在 `relay_runtime_core.rs` 中将 `CaptureClientJsonOperator` 直接接入 `run_precompiled_request_graph`。
2. **四协议 Relay JSON 响应收口全算子贯通（PR #683 / #685，已合入）**：
   - 在 `openai_chat`、`gemini`、`anthropic`、`responses` 全部 4 条 Relay JSON 收口路径中：第 1 步接入 `AdjustProviderPrivateResponseOperator`（`build_provider_resp_compat_02_from_v3_provider_resp_inbound_01`），第 4–5 步接入 `InverseProjectClientResponseOperator` 与 `FrameCommittedClientResponseJsonOperator`，并消融 `responses_relay_json_hooks.rs` 中重复的 `GraphNodeOp`。
3. **架构调用账本收口（PR #684 / #686，已合入）**：
   - 将 `v3-op-runner-req-02/05`、`v3-op-runner-resp-03/04`、`v3-op-runner-err-01/05` 共 6 条边由 `binding_pending` 推进为 `runtime_bound`（`binding_pending` 总数由 12 降至 6），并同步 `v3-mainline-caller-flow` wiki。

> 核查注记：经 `impl.*Operator for` 全仓检索，Request（9/9）、Response（5/5，含泛型 `InverseProjectClientResponseOperator<F>` 与 `FrameCommittedClientResponseJsonOperator<F>` / `SseOperator<F>`）、Error（6/6）共计 **20/20 节点均已存在 `Operator` 实现**；当前主要差距在于 Direct/SSE 整图未接线与 Relay 整图仍以 `closure_graph_op` 包装调用。

---

## 二、逐节点算子化与接线推进计划（按依赖顺序分批）

### Phase A — Error 图剩余入口收口（6/6 算子已齐，补齐全部 `Err01` 产生点）
- **目标**：消除 `routecodex-v3-runtime` 生产路径中绕过 `Err01` 算子的直调 `build_v3_error_01_source_raised*`。
- **涉及文件**：
  - `v3/crates/routecodex-v3-runtime/src/nodes.rs`（`V3Execution11ProtocolDecision` 4 处）
  - `v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_failures.rs`（`terminal_failure_source`）
  - `v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs`
  - Client disconnect 与 target-origin `Err01` 入口
- **验收**：`v3-op-runner-err-01`、`v3-op-runner-err-05` 由 `binding_pending` 转为 `runtime_bound`；`routecodex-v3-runtime --lib` 与 `no_response_adjudication_blackbox` 全绿。

### Phase B — Request 图剩余 5 节点独立算子化与 Direct 接线（9 节点全收口）
按 Request DAG 顺序逐节点推进，每完成一个节点即替换 `relay_runtime_core.rs` 中的 `closure_graph_op` 与 Direct 各自实现：
1. **Batch B1 — `normalize_request_losslessly`**
   - 新建 `operation_runner/operators/normalize_request_losslessly.rs`，实现无损入站规范化 `Operator`（覆盖 OpenAI Chat / Responses / Anthropic / Gemini 四协议）。
   - 接入 `relay_runtime_core.rs` 与 Direct `v3_direct_core.rs` / `kernel.rs`。
2. **Batch B2 — `govern_chat_request`**
   - 新建 `operation_runner/operators/govern_chat_request.rs`，承载 Chat Process 治理、ToolThinking 上下文与扩展透传。
   - 接入 Relay 与 Direct，消融 `v3-op-runner-req-04` / `v3-op-runner-req-05` 的 `binding_pending`。
3. **Batch B3 — `adjust_provider_private_request`**
   - 新建 `operation_runner/operators/adjust_provider_private_request.rs`，封装 `provider-compat-core` 请求侧私有适配。
   - 替换 `relay_runtime_core.rs` 对应 `closure_graph_op` 并接入 Direct `direct_request_hooks`。
4. **Batch B4 — `encode_provider_wire` & `construct_transport_request`**
   - 新建 `operation_runner/operators/encode_provider_wire.rs` 与 `construct_transport_request.rs`。
   - 替换 `relay_runtime_core.rs` 尾部两个 `closure_graph_op`，并让 Direct `kernel.rs` / `v3_direct_core.rs` 切换至整图 `run_precompiled_request_graph`（消融 `v3-op-runner-req-02` ~ `05` 全部 `binding_pending`）。
- **验收**：`verify:v3-architecture-ci`（含 `verify:v3-protocol-conversion-field-parity-ci`）与 `protocol_mode_lock` 全绿。

### Phase C — Response 图 5 节点独立算子化与 SSE / Direct 接线（5 节点全收口）
按 Response DAG 顺序逐节点推进：
1. **Batch C1 — `adjust_provider_private_response` & `normalize_provider_response`**
   - 新建 `operation_runner/operators/adjust_provider_private_response.rs` 与 `normalize_provider_response.rs`。
   - 替换 4 条 Relay JSON/closeout 路径中的前两个 `closure_graph_op`。
2. **Batch C2 — `govern_chat_response`**
   - 新建 `operation_runner/operators/govern_chat_response.rs`，统一工具/历史/推理治理。
   - 替换 4 条 Relay JSON/closeout 路径中的第三个 `closure_graph_op`。
3. **Batch C3 — `inverse_project_client_response` & `frame_committed_client_response`**
   - 新建 `operation_runner/operators/inverse_project_client_response.rs`（含 REQ02 hosted path 闭环）与 `frame_committed_client_response.rs`。
   - 替换 4 条 Relay JSON/closeout 路径尾部 `closure_graph_op`，并将 Direct 响应路径与四协议 SSE 流式终结/帧提交路径接入 `run_precompiled_response_graph`。
   - 消融 `v3-op-runner-resp-03`、`v3-op-runner-resp-04`、`v3-responses-sse-tree-03` 的 `binding_pending`。
- **验收**：`verify:v3-architecture-ci`、`no_response_adjudication_blackbox`、`protocol_mapping_ontology_public`、`gemini_sse_attempt_public` 全绿。

### Phase D — 剩余骨架边与 `closure_graph_op` 清零
- 清理 `precompiled.rs::closure_graph_op`（当 Request/Response 图零剩余 `closure_graph_op` 调用点时物理移除）。
- 收口剩余 3 条骨架 `binding_pending` 边：`v3-tool-thinking-resp02-preserve-anthropic-input`、`v3-runtime-restart-handoff-01`、`v3-runtime-restart-handoff-02`。
- 更新 `docs/architecture/dagpipe/README.md` 验收进度从 `13/20` 至 `20/20` 并运行全套架构门禁。
