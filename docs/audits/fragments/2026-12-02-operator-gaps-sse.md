# SSE 响应链算子化缺口审计（逐节点 / 逐协议 / 逐行号）

- **审计时间**：2026-12-02
- **审计基线**：`main` @ `38aef46757`（只读审计，未修改任何产品代码）
- **审计范围**：SSE（流式）响应链：Relay 四协议 codec 的 SSE 投影、`sse_trees/*` 协议树、`routecodex-v3-sse` crate、Direct 侧 SSE 消费/收口、以及 `responses-sse-client-frame-commit.graph.json` 10 节点 / 11 边登记真伪
- **基线报告**：`docs/audits/2026-12-02-v3-operator-ization-progress-audit.md` 第四章「SSE 响应链 0/5 算子调用，`project_sse` 为协议 codec 直调」
- **本片结论**：基线结论**成立但表述过于粗粒度**。逐行复核后修正为三条：① SSE 路径上 Response 图 5 节点中有 **2 个（RESP01、RESP03）存在真实但非整图、非 Operator 的等价处理**，另 3 个（RESP02 的终端语义归一、RESP04 的客户端协议语义投影、RESP05 的部分帧封装）在 SSE 路径上**或缺失、或散落进 `project_json_response` 逐帧复用的 JSON 图**；② SSE 完全没有任何 `impl Operator`，`grep -rn "SseOperator" v3/crates/` = **0 命中（已复核）**，`grep -rn "ResponseOperator"` 在 SSE 相关文件中亦为 0；③ 已登记的 `responses-sse-client-frame-commit.graph.json` 10 个节点中，**仅 5 个 Error 节点挂的是已注册算子名**，另外 **6 个是裸函数/`Drop` 方法路径的伪装登记**，且该图**从未被任何生产代码编译执行**（无 `include_str!`、无 `run_precompiled_*`）。
  （注：10 = 5 半真 + 5 完全伪装；旧口径下文中「6 项伪装」含 #1/#2 拆分统计，与精确口径 5 项为不同计数视角，保持原意。）

---

## A. 5 节点 × SSE 路径覆盖矩阵

> 参照物：Response 图（`docs/architecture/dagpipe/v3.operation_runner.response.graph.json`，5 节点）与 JSON 链唯一整图执行入口 `run_v3_relay_response_json_graph`（`relay_runtime_core.rs:607`）→ `run_precompiled_response_graph`（`relay_runtime_core.rs:787`）。

### A.0 先给全局结论（四协议 SSE 出口一览）

| 入口协议 | SSE 出口路径 | 是否经过 `run_v3_relay_response_json_graph` | 证据 |
| --- | --- | --- | --- |
| OpenAI Chat | `V3OpenAiChatRelayCodec::project_sse` → 4 条分叉（chat/`responses`/`anthropic`/`gemini` wire） | **是（逐帧）** | `openai_chat_relay_runtime.rs:1372`；`project_sse_stream` `:634`；`project_responses_sse_as_openai_chat_stream` `:894`；`project_anthropic_sse_as_openai_chat_stream` `openai_chat_relay_runtime_sse.rs:37`；`project_gemini_sse_as_openai_chat_stream` 同文件 `:312` |
| Gemini | `V3GeminiRelayCodec::project_sse` → `project_sse_stream` / 非 Gemini wire 走 buffered | **是（逐帧）** | `gemini_relay_runtime.rs:364`（trait 实现）、`:832`（`project_sse_stream`）、`:930`（`enqueue_sse_client_chunks`）、`:975`（`project_sse_event_payload`） |
| Anthropic | `V3AnthropicRelayCodec::project_sse` **直接返回 Err**，走 `BUFFERED_SSE_RESPONSE=true` + `project_buffered_sse_response` | **是（整段 buffered）** | `anthropic_relay_runtime.rs:448`（`const BUFFERED_SSE_RESPONSE: bool = true`）、`:698-712`（`project_sse` 报错）、`:566`（`project_buffered_sse_response`）；统一骨架 buffered 分支 `relay_runtime_core.rs:1874-2046` |
| Responses（入口=Responses） | **无 `V3RelayProtocolCodec` 实现**，走专用 `execute_v3_responses_relay_runtime_inner`；SSE 上游先整体 materialize 成 canonical JSON，再由 `build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05` 生成客户端帧 | **是（JSON 图 + 事后切帧）** | `responses_relay_runtime_inner.rs:1268-1400`、`:1305`（materialize）；`responses_relay_runtime.rs:989-1106`（SSE 帧构建）、`:721`（调用点） |

关键推论：**Relay SSE 路径并非「完全游离于算子体系外」**——每个 SSE 帧/每次 buffered 收口都会经过 `project_json_response` → `run_v3_relay_response_json_graph`，即经过 Response 图 5 节点。真正的问题是：

1. 它是 **per-frame（逐帧）** 重复执行整图，而不是「一次 attempt 一次整图」；
2. 它执行的是**为 JSON 语义设计的 5 节点**，不是 SSE 真正的 11 个阶段（收集→封存→错误→断连→结算）；
3. 帧的**协议封装（SSE framing / 终端帧 / `[DONE]` / terminal index）**完全在算子之外，由各 codec 手写；
4. Direct 侧（`kernel/*`）**完全不经过 Response 图**。

### A.1 逐节点矩阵

| # | 图节点 | SSE 路径是否存在等价处理？ | 等价实现位置（函数:行） | 是否经 Operator | 缺口性质 |
| --- | --- | --- | --- | --- | --- |
| 1 | `adjust_provider_private_response`（`routecodex.v3.operation.adjust_provider_private_response`） | **部分存在**。Relay SSE 逐帧路径：只有 Chat 入口把帧送进 `project_json_response`（含整图），因此间接执行；但 **Direct SSE 的 provider-private compat 是裸调用** `crate::shared_parts::apply_direct_provider_response_compat_value` | Relay：`openai_chat_relay_runtime.rs:854`→`:368`→`:468`（整图）；`gemini_relay_runtime.rs:975`→`:619`→`:696`；`anthropic_relay_runtime.rs:566`→`response_closeout.rs:130`。Direct：`direct_sse_consumers.rs:294`（`apply_direct_provider_response_compat_value`）、`:104-110`（`apply_typed_content_rewrite`） | **Relay 是（整图内节点）**；**Direct 否（裸函数）** | 双实现：同一次 provider-private 兼容改写有「算子（Relay）」与「裸函数（Direct）」两条路；且 Relay 是 per-frame 重复执行 |
| 2 | `normalize_provider_response`（`routecodex.v3.operation.normalize_provider_response`） | **存在，但 SSE 上收敛点不在本节点**。SSE 的「归一」实际发生在 `sse_trees` 的 reducer/classifier 与 `provider_sse_json_codec` 的 `classify_v3_provider_sse_json_data`，然后才把**已 normalize 的 payload** 交给 `build_v3_provider_resp_inbound_01_raw_with_compat_profile` + resp02 | `openai_chat_relay_runtime.rs:818-838`（`classify`+`apply_*_hook`）；`gemini_relay_runtime.rs:944-975`（`normalize_v3_provider_sse_json_data_for_event_name` + `classify`）；`anthropic_relay_runtime.rs:566`；Direct：`direct_runtime_helpers_stream.rs:1144-1260`（`record_direct_sse_provider_event_json_chunk`）+ `direct_sse_consumers.rs:208-316` | Relay 间接是；**Direct 否** | SSE 归一有两套并行实现：`sse_trees`（类型化 reducer/classifier）+ `provider_sse_json_codec`（`V3ProviderResponsesJsonFrameOutcome` 分类）；两者都在 Operator 之外 |
| 3 | `govern_chat_response`（`routecodex.v3.operation.govern_chat_response`） | **存在，且是 SSE 上唯一有「整段 attempt 治理」语义的地方**（`govern_complete_chat_sse`），但只在 **OpenAI Chat 入口** 触发，其余三协议不触发 | `relay_runtime_core.rs:2529-2549`（仅在 `C::ENTRY_PROTOCOL == OpenAiChat` 时调用）；实现 `resp_chat_process_03_governed.rs:1332-1343` → `resp_chat_process_complete_chat_sse.rs:86` | **否**（`V3HubRelayResponseHookRegistry::govern_complete_chat_sse` 是 hook 方法，不是 `impl Operator`） | 缺口最实质：Chat Process 的「完整 attempt 治理 + 工具文本收割」在 SSE 崩溃成 4 协议不对称（Chat 有、Gemini/Anthropic/Responses 无）；同一治理在 JSON 链是 RESP03 算子 |
| 4 | `inverse_project_client_response`（`routecodex.v3.operation.inverse_project_client_response`） | **存在，但走 per-frame 复用 JSON 投影，不是流式语义投影** | `openai_chat_relay_runtime.rs:855-866`（`project_sse_event_payload`）、`openai_chat_relay_runtime_sse.rs:1-28`；`gemini_relay_runtime.rs:975-996`；Responses 入口：`responses_relay_runtime.rs:989-1106`（`build_*_sse_transport_frames_from_resp05`） | **否**（`project_json_response` 内部走整图 = 间接；但**帧切分与协议语义投影在算子之外**） | 语义投影与帧构造被迫耦合：Responses 入口的 11 类事件（`response.created` / `output_item.done` / `function_call` 进度 / `response.incomplete`）全部在 `responses_relay_runtime.rs:1008-1106` 手写 |
| 5 | `frame_committed_client_response`（`routecodex.v3.operation.frame_committed_client_response`） | **存在，且已经有一个「SSE 变体」函数，但它是空壳** | `server_resp_outbound_06_client_frame.rs:64-77`：`execute_v3_operation_runner_response_frame_committed_client_sse` **直接 `frame_sse_fn(...)`**，无任何 Operator 包装、无节点注册（同文件 `:7-11` 只注册了 JSON 名字 `routecodex.v3.operation.frame_committed_client_response`）。真实帧封装散落在 10+ 处 `format!("data: {json}\n\n")` | **否** | 最刺眼缺口：算子名存在、SSE 变体函数存在、但函数体是 `frame_sse_fn(x)` 直通，零算子语义 |

### A.2 结论（相对基线报告的修订）

| 基线说法 | 复核判定 |
| --- | --- |
| 「SSE 响应链 0/5 算子调用」 | **成立**（无任何 `impl Operator` 在 SSE 路径执行）；但需补注「5 节点中 2 个有真实等价实现、3 个在 SSE 上退化或散落」 |
| 「`project_sse` 为协议 codec 直调」 | **成立**（`relay_runtime_core.rs:2350`），但需补注：① Anthropic 的 `project_sse` 是 `Err` 占位（`:698-712`），真实路径是 buffered；② Responses 入口根本没有 codec |
| 「SSE 完全游离于算子体系外」 | **过强**。Relay SSE 每帧都会跑 `run_v3_relay_response_json_graph`（`relay_runtime_core.rs:787`），这是**算子被复用但被误用**：JSON 语义图被当成帧投影器，每帧重复编译/执行一遍 5 节点闭包链 |

---

## B. 候选算子卡片（SSE-GAP-01 … SSE-GAP-08）

> 命名规范沿用 `routecodex.v3.<layer>.<snake_case>`；所有卡片都遵守同一条不可破坏的语义前提：**失败 attempt 不得向客户端贡献业务帧**。该语义今天的唯一实现是 `V3CommittedClientSseBuilder`（`execution_control.rs:988-1150`）+ `seal_after_validated_terminal`（`:1140`）+ `V3AttemptReservation::drop`（`:796`，非等幂释放已被 `Drop` 保证），任何算子化都**只能包在 builder 外面，不能替换 builder**。

---

### SSE-GAP-01：`frame_committed_client_response` 的 SSE 变体是空壳（**P0**）

- **当前实现路径**
  - 算子注册（JSON only）：`hub_v1/server_resp_outbound_06_client_frame.rs:7-11`
    ```rust
    const OPERATOR_NAME: &str = "routecodex.v3.operation.frame_committed_client_response";
    crate::operation_runner::define_graph_callback_operator!(
        FrameCommittedClientResponseJsonOperator, OPERATOR_NAME);
    ```
  - SSE 变体（**无任何 Operator**）：`server_resp_outbound_06_client_frame.rs:64-77`
    ```rust
    pub(crate) fn execute_v3_operation_runner_response_frame_committed_client_sse<F>(
        client_semantic_response: Value, frame_sse_fn: F,
    ) -> Result<(Value, V3ResponsesRelayClientStream), String>
    where F: FnOnce(Value) -> Result<(Value, V3ResponsesRelayClientStream), String> {
        frame_sse_fn(client_semantic_response)   // ← 直通，零算子
    }
    ```
  - Responses 入口真实帧序列：`codecs/responses/responses_relay_runtime.rs:1008-1100`（`response.created` / `response.in_progress` / `output_item.done` / 进度帧 / `response.failed|incomplete|completed`），`:1085-1100`（builder push → `mark_last_frame_as_terminal` → `seal_after_validated_terminal`）
- **重复证据**：**10 处**手写客户端帧封装
  1. `responses_relay_runtime.rs:1084`（`build_v3_runtime_sse_json_frame`，定义在 `:962`，`format!("event: {event}\ndata: {data}\n\n")`）
  2. `gemini_relay_runtime.rs:970`（`format!("data: {client_payload}\n\n")`）
  3. `openai_chat_relay_runtime.rs:878`
  4. `openai_chat_relay_runtime.rs:1090`
  5. `openai_chat_relay_runtime.rs:702` / `:815` / `:1095`（`data: [DONE]\n\n`）
  6. `openai_chat_relay_runtime_sse.rs:155` / `:243` / `:268` / `:389` / `:459`
  7. `relay_runtime_shared.rs:1615`
  8. `anthropic_relay_runtime_helpers.rs:105-125`（`build_v3_anthropic_client_sse_event_chunk`，走 `build_v3_sse_transport_in_02/03/out_04` 三段）
  9. `direct_runtime_helpers_stream.rs:363`
  10. `sse_object_pipeline.rs:154-206`（`process_sse_object_frame_shared`，同行唯一「正规」编码器）
- **建议算子名称**：`routecodex.v3.operation.frame_committed_client_stream`
  - 注册方式：与 JSON 节点同构的 `define_graph_callback_operator!`，但 **`iterator: Streaming`**。
- **算子边界**
  - 输入：`v3.operation_runner.arc.client_semantic_response`（`Value`）+ `V3AttemptBudget` + `V3HubEntryProtocol`（目标客户端协议）
  - 输出：`V3CommittedClientSseStream`（**已封存**，不可伪造的 proof 类型）
  - 副作用：`writes=[v3.execution.attempt_payload_store]`、`reads=[v3.execution.attempt_budget]`
  - 语义：**Streaming / Iterator**，但 **per-frame 无跨帧业务状态**（终端索引由 builder 的 `mark_last_frame_as_terminal` 承担）；因此可以是一个 `Iterator<Item = FrameCandidate>` 而把状态留在 builder 里
- **收益**
  - 去重行数算式：`1084-968=116`（Responses 帧构造）+ `970/878/1090` 三条 `format!` ≈ `6`，加上 `[DONE]` 三处常量 = **~125 行 → 1 个算子 + 1 个编码器**；同时消灭 `execute_..._client_sse` 这个「名字像算子、实现是直通」的假入口（8 行）
  - 可测试性：可以单测「给定 client_semantic_response，产出帧序列与终端索引」而不需要 provider/transport
  - 可组合性：Responses / Anthropic events / Chat chunks / Gemini chunks 四种帧风格收敛成编码器参数
- **实施风险（高，对本语义敏感）**
  - 算子若自行 `seal`，会绕开 `V3AttemptReservation` 预算（`execution_control.rs:757-758, 796`）→ 破坏「尝试字节上限」。
  - 必须强制：算子输出**只是 frame 候选流**，`push`/`mark_last_frame_as_terminal`/`seal_after_validated_terminal` 仍由 `relay_runtime_core.rs:2418, 2665` 与 `direct_runtime_helpers_stream.rs:257` 的既有 owner 调用。若做成「算子内部 seal」，就直接破坏「失败 attempt 不贡献业务帧」。
  - 现网已有注释约束：`relay_runtime_core.rs:2409-2417`「No projected byte crosses into the Front until the codec has reached a successful terminal EOF」——算子化不得削弱这条。

---

### SSE-GAP-02：`collect_provider_attempt_frames` 的双份实现（Direct 裸函数 vs Relay 内联循环）（**P0**）

- **当前实现路径**
  - Direct（唯一「函数化」实现）：`kernel/direct_runtime_helpers_stream.rs:246` `collect_direct_sse_attempt_after_terminal_with_hooks`，循环体 `:270-410`（`push` / `mark_last_frame_as_terminal` / `rewrite_direct_sse_memory`）
  - Relay（内联在骨架里）：`hub_v1/skeleton/relay_runtime_core.rs:2418-2558`（`V3CommittedClientSseBuilder::with_budget` → `projected_sse.next()` 循环 → `push` → `has_semantic_terminal` → `mark_last_frame_as_terminal` → 失败分类）
  - Responses 入口（第三份）：`codecs/responses/responses_relay_runtime.rs:1085-1102`（无需流式收集，直接 4 行 builder 调用）
  - Anthropic buffered（第四份）：`relay_runtime_core.rs:1874-1963`（`chunks.push(chunk.to_vec())` 手写收集循环）
- **重复证据**：**4 处**「读取 provider SSE → 判定 terminal → 写入 builder → seal」
  1. `direct_runtime_helpers_stream.rs:257-410`
  2. `relay_runtime_core.rs:2418-2665`
  3. `relay_runtime_core.rs:1874-1985`
  4. `responses_relay_runtime.rs:1085-1102`
- **建议算子名称**：`routecodex.v3.operation.collect_committed_client_stream`
- **算子边界**
  - 输入：`v3.response.provider_raw`（`V3RelayProjectedSseStream` 或 `V3SseAttemptStream`）+ `V3AttemptBudget` + `V3RuntimeStreamObservation`
  - 输出：`sealed-output`（`V3CommittedClientSseStream`）或 `attempt-outcome`（`V3RelayAttemptCollectFailure`）
  - 副作用：`writes=[v3.sse.direct.full_attempt_buffer, v3.execution.attempt_budget]`
  - 语义：**Streaming/Iterator**，**必须 per-stream 状态**（`terminal_seen`、`business_decoder`、`committed`）
- **收益**：`410-257=153`（Direct）+ `2665-2418=247`（Relay）≈ **400 行 → 1 个算子**；三处失败分类（`V3RelayAttemptCollectFailure` 5 变体）收敛到唯一判定点
- **实施风险（最高）**
  - 这是**唯一同时持有「provider 流」与「客户端可提交缓冲区」的边界**。算子化必须保持顺序不变：`push` → 判定 terminal → `mark_last_frame_as_terminal`；任何重排都可能让「terminal 之后到达的帧」进入缓冲区。
  - 现网有两处**必须保留**的差异化事实：① Direct 侧 `Err(Ok(_)) if terminal_seen => break`（`direct_runtime_helpers_stream.rs:282`，「post-terminal 噪声不算失败」）；② Relay 侧 `truncated_body` 判定（`relay_runtime_core.rs:2487-2500`，「有内容但无 terminal = provider transport 失败」）。这两条语义不同，不能合并成一个开关而不写回归测试。
  - 建议 P0 先做「提取共享骨架，Direct/Relay 各保留一个薄适配」，**不要**一步合并成单一算子。

---

### SSE-GAP-03：`govern_complete_chat_sse` 只覆盖 Chat 入口（**P1**）

- **当前实现路径**
  - 触发点（唯一）：`relay_runtime_core.rs:2529-2549`
    ```rust
    if stream_failure.is_none() && C::ENTRY_PROTOCOL == V3HubEntryProtocol::OpenAiChat {
        compile_v3_hub_relay_response_hooks()
            .govern_complete_chat_sse(&mut committed_attempt, &namespace_registry)
    ```
  - 实现：`hub_v1/resp_chat_process_03_governed.rs:1332-1343` → `operators/chat_process_resp/resp_chat_process_complete_chat_sse.rs:86`（`govern_complete_chat_sse_with_context`，文件 681 行）
- **重复证据**：**0 处重复，但是 4 协议不对称（1/4 覆盖）**
  - Chat 入口：有（`relay_runtime_core.rs:2533`）
  - Gemini 入口：无（`gemini_relay_runtime.rs` 全文无 `govern_complete`）
  - Anthropic 入口：无（buffered 路径只走 `closeout_anthropic_relay_sse_response`）
  - Responses 入口：无（只在 `run_json_response_hooks_with_invocation_source` 里做 JSON 治理）
- **建议算子名称**：`routecodex.v3.operation.govern_complete_chat_stream`（= `govern_chat_response` 的 Streaming/Whole 变体）
- **算子边界**
  - 输入：`V3CommittedClientSseBuilder`（**可写引用**，不是所有权）+ `V3HubRelaySerializedToolContext`
  - 输出：`()` + `builder` 被原地 `rewrite_complete_attempt`（`execution_control.rs:1076`）
  - 语义：**Whole（whole-attempt）**，无 per-frame 状态（内部 `decode` 一次性解码全帧，`resp_chat_process_complete_chat_sse.rs:26-56`）
- **收益**：让 `govern_chat_response` 在 SSE 上有唯一算子入口；当前 Chat 治理 681 行完全绕过 Response 图
- **实施风险（中）**：`rewrite_complete_attempt` 有「字节数不可增长」约束（`execution_control.rs:1040-1050`）。算子化不能放宽该约束，否则 `V3AttemptReservation` 预算会被穿透。

---

### SSE-GAP-04：`sse_trees` 三棵协议树的共同阶段缺共享骨架（**P2**）

- **共同阶段与行号区间（行号均已核对）**

| 阶段 | Responses | Anthropic | OpenAI Chat | 重复数 |
| --- | --- | --- | --- | --- |
| 协议元数据解析（event/type/index/id 提取） | `responses_sse_tree.rs:26-60`（`V3ResponsesSseProtocolMetadata::from_event`，`:35`） | `anthropic_sse_tree.rs:6-45`（`:14`） | `openai_chat_sse_tree.rs:25-53`（`from_chunk`，`:34`） | **3** |
| 事件分类 → 语义对象 | `:1248-1318`（`classify_v3_responses_sse_output_item`）+ `:1319-1392`（`classify_v3_responses_sse_event`） | 无独立 classifier，直接在 `apply_event` 内 `match`（`:124-167`） | `:677-715`（`classify_v3_openai_chat_sse_chunk`）+ `:786-869`（`classify_choice`） | **2 有 + 1 内联** |
| Reducer 累加（`apply_*`） | `:653-778`（`apply_event`）、`:780-800`（`item_mut_for_event`） | `:116-321`（`apply_event:117` / `apply_message_start:170` / `apply_block_start:199` / `apply_block_delta:218` / `apply_block_stop:272` / `apply_message_delta:288` / `require_started:322`） | `:325-368`（`apply_chunk`）、`:132-209`（`record_tool_call_for_wire_index` / `apply_tool_call`）、`:210-259`（`apply_delta`） | **3** |
| 文本 delta 累积 | `:683-687`（`output_text.push_str`）、`:1160-1195`（reasoning summary） | `:592-632`（`apply_delta`，`text/input_json/thinking/signature` 四路） | `:220-224`（`content/reasoning_content/refusal` 三路）+ `:234-256`（extension 兜底三路） | **3** |
| tool call 累积 | `:711-732`（`function_call_arguments` / `custom_tool_call_input`）、`:1122-1148`（`append_function_arguments` / `set_function_arguments` / `append_custom_tool_input`） | `:605-614`（`input_json_delta → input_json.push_str`） | `:133-209`（双索引：`active_tool_call_by_wire_index` + `tool_call_by_wire_index_and_id`，`V3OpenAiChatSseMaterializedToolCall` `:106-113`） | **3** |
| terminal 判定 | `:535-545`（enum）+ `:750-753`（4 个事件→4 状态） | `:100-104`（`MessageStop`/`Error`）+ `:148-162` | `:84-92`（6 变体）+ `:991-1002`（`parse_terminal_state`）+ `:1004-1030`（`parse_chat_usage`） | **3** |
| usage 归一 | `:1605-1625`（`parse_usage`，`input/output/total_tokens`） | `:53-60`（struct）+ `:467-489`（`merge_usage`）+ `:517-537`（`parse_usage`） | `:76-83`（struct）+ `:1004-1030`（`parse_chat_usage`，`prompt/completion/total`） | **3** |
| extension 透传（未知字段保真） | `:364-368`（struct）+ `:1649-1661`（`event_extensions`） | `:47-51` + `:640-652`（`object_extensions`） | `:70-74` + `:871-946`（`object_extensions` / `accumulate_extension` / `accumulate_choice_extension` / `merge_logprobs_value`）+ `:963-989`（`tool_call_extensions`） | **3** |
| 归一化输出（typed → `Value`） | `:580-651`（`V3ResponsesJsonDocument::from_json/to_normalized_value`）、`:122-331`（`V3ResponsesSseSemanticObject`） | `:328-428`（`to_message_value`） | `:260-324`（`to_message_value`）、`:485-539`（`to_normalized_value`）、`:369-441`（`materialize_completion`） | **3** |
| 语义 hook（notify/rewrite） | `:81-120`（trait + `apply_v3_responses_sse_semantic_hook`） | **无** | `:442-484`（trait + `apply_v3_openai_chat_sse_semantic_hook`） | **2 有 + 1 缺** |

**量化：8 个共同阶段 × 3 份实现 = 24 处重复**（其中 2 个阶段 Anthropic 以「无独立 classifier / 无 hook」的形态缺位，实际「同构重复」= 22，形态缺位 = 2）。

文件规模佐证（`wc -l`，仅主体，不含 `*_tests.rs`）：

```
1680 responses_sse_tree.rs
 909 anthropic_sse_tree.rs
1456 openai_chat_sse_tree.rs
```

- **建议算子名称**：不是单个算子，而是**三层拆分**：
  - `routecodex.v3.operation.reduce_provider_stream_event`（框架算子：`ProtocolMetadata` / `apply_event` / `terminal` / `usage` 的泛型收口）
  - `routecodex.v3.sse_tree.<protocol>`（协议差异，保留为 typed reducer，**不做算子**）
  - `routecodex.v3.operation.classify_provider_stream_frame`（`classify_*` 三合一的 Whole 函数算子）
- **算子边界**：框架层 **Streaming/Iterator，per-frame 必须带状态**（reducer）；协议层保持纯函数（`&Value → Typed`）
- **收益**：8 个阶段的骨架化估计可去重 **~450 行**（metadata 3×35 ≈ 105、extension 3×25 ≈ 75、usage 3×30 ≈ 90、terminal 3×20 ≈ 60、to_normalized 3×40 ≈ 120），且三协议 reducer 可以共享同一组不变量测试（terminal-after-stop、delta-before-start、duplicate block）
- **实施风险（高）**：这三棵树是**唯一保留 provider 未知字段的地方**（`extension` 机制）。泛型骨架极易在「未知字段」上退化成丢弃，而 AGENTS.md 明确禁止 silent drop。建议只抽取「结构」不抽取「字段选择」，并把 extension 保真写成共享不变量测试。
- **附带发现**：`anthropic_sse_tree` 是唯一**没有 semantic hook** 的树，而 `direct_sse_consumers.rs:104-110` 的 `apply_typed_content_rewrite` 对 Anthropic 直接 `return Ok(())`（`project_direct_typed_protocol_data` 的 `Anthropic | Gemini => Ok(value.clone())`，`direct_sse_consumers.rs:353-355`）——即 Anthropic/Gemini 在 Direct 侧**完全不经过类型化 hook**。

---

### SSE-GAP-05：Streaming 信封（decoder + blocked/pending + terminal/done 状态机）重复 6 份（**P1**）

- **当前实现路径（6 份手写 `stream::unfold` 状态机，字段几乎同构）**

| # | 位置 | 状态字段 |
| --- | --- | --- |
| 1 | `gemini_relay_runtime.rs:781-793`（`V3GeminiSseState`）+ `:832-928`（`project_sse_stream`） | `provider / decoder / pending / terminal / done / compatibility_profile / retain_response_cipher / tool_thinking_enabled / provider_outcome` |
| 2 | `openai_chat_relay_runtime.rs:580-594`（`V3OpenAiChatSseState`）+ `:634-757` | 同上 + `request_id / session_id / seen_done / stream_observation` |
| 3 | `openai_chat_relay_runtime.rs:894-1170`（`project_responses_sse_as_openai_chat_stream`，11 元组状态） | 元组而非 struct |
| 4 | `openai_chat_relay_runtime_sse.rs:37-300`（`project_anthropic_sse_as_openai_chat_stream`） | 9 元组 |
| 5 | `openai_chat_relay_runtime_sse.rs:312-470`（`project_gemini_sse_as_openai_chat_stream`，`stream::once` + buffered） | 无 decoder（先 materialize） |
| 6 | `relay_runtime_shared.rs:1333-1420`（`wrap_v3_relay_client_sse_usage_observation`，`StreamState`） | `stream / decoder / observation / done` |

  Direct 侧第 7 份（但已是「半算子化」形态，见 SSE-GAP-06）：`direct_runtime_helpers_stream.rs:39-205`（`StreamState { source, stream_observation, runtime_timing, content_consumer, semantic_state, done }`）

- **重复证据**：
  - `SseIncrementalDecoder::new(` 在生产代码中 **19 处**（`grep -rn "SseIncrementalDecoder::new" v3/crates/ | grep -v tests`，含 `relay_runtime_core.rs:123,374`、`relay_runtime_shared.rs:1351,1383,1614`、`sse_observation.rs:143,280`、`protocol_helpers.rs:551`、`server/websocket.rs:536,647`、`provider-responses/shared.rs:205,220`、`tool_markup/sse_rewrite.rs:217`、`direct_response_thinking_compat.rs:16,79,108`、`direct_runtime_helpers_stream.rs:268`、`resp_chat_process_complete_chat_sse.rs:27`、`provider_attempt_business_content.rs:26`）
  - 「decoder 替换为新的默认 decoder 以 move 出旧 decoder」这段 5 行样板出现 **4 处**：`gemini_relay_runtime.rs:863-870`、`openai_chat_relay_runtime.rs:667-674`、`openai_chat_relay_runtime.rs:963-970`、`relay_runtime_shared.rs:1379-1386`
  - 「`ClientDisconnect` → `record_client_disconnect` → `state.done = true`」样板出现 **4 处**：`gemini_relay_runtime.rs:888-897`、`openai_chat_relay_runtime.rs:718-726`、`openai_chat_relay_runtime.rs:1104-1127`、`relay_runtime_shared.rs` 系列
- **建议算子名称**：`routecodex.v3.operation.project_provider_stream_to_client_stream`（一个泛型 Iterator 算子，参数化为「帧变换闭包 + 终端判定闭包」）
- **算子边界**
  - 输入：`V3ProviderSseStream`
  - 输出：`V3RelayProjectedSseStream`（`Result<Vec<u8>, String>` 流）
  - 语义：**Streaming，必须 per-stream 状态**（`decoder`、`pending: VecDeque`、`terminal`、`done`、`seen_done`）
- **收益**：6 份 unfold 骨架 ≈ `96+124+276+263+158+88 ≈ 1000 行`，骨架化后可压到 ~200 行（算子）+ 每个协议 30-80 行配置。**这是 SSE 侧最大单笔去重量。**
- **实施风险（中-高）**
  - 各协议的 `terminal` 语义不同：Chat 有 `[DONE]` 且 `[DONE]` 前必须已有 `finish_reason`（`openai_chat_relay_runtime.rs:817-821`）；Responses 无 `[DONE]`；Gemini 只有 `finishReason`。算子必须把「终端判定」作为注入闭包，**不能**把三套判定合并。
  - 结算尾帧容忍（`is_v3_responses_settlement_tail_frame` `:758-781`、`is_v3_openai_chat_settlement_tail_frame` `:731-757`）是**线上事故修复**（注释 `:885-891` 记录了 zterm/opencode「Connection reset by server」根因），抽取时不得丢失。

---

### SSE-GAP-06：Direct 侧已有算子化雏形，但 Relay 未复用（**P1**）

- **当前实现路径**
  - Direct 侧的雏形是 `sse_object_pipeline.rs`：
    - `trait SseObjectConsumer`（`:150-155`）
    - `SseObjectConsumerAction::{Pass, RewriteData}`（`:145-148`）
    - `process_sse_object_frame_shared`（`:157-206`）：Pass 时直接复用 `raw_bytes_shared()`（零拷贝），Rewrite 时重编码并**强制校验 event name 不可变**（`:170-176`）
    - `SseStreamTransducer`（`sse_trees/stream_transducer.rs:16-196`）包装它：`push_bytes` / `project_frame` / `project_same_wire` / `is_transport_keepalive` / `sniff_terminal_usage`
  - Direct 消费者：`kernel/direct_sse_consumers.rs:208-316`（`V3DirectSseContentConsumer::consume`，含 compat/thinking/hooks/deepseek/projection 六段改写）
- **Q4 回答：`stream_transducer.rs` 是否已是算子化雏形？**
  - **是**，但它不是 `Operator`：它没有 `name()`、`version()`、没有进 `OPERATOR_NAMES`、没有 DAGPipe 节点。它是**「consumer 接口 + 传输包装」**的雏形，等价于「Iterator 算子的 frame 变换部分」。
  - **被谁调用**：`grep -rn "SseStreamTransducer" v3/crates/ --include=*.rs` → 生产 4 处构造 + 1 处静态调用
    - `codecs/responses/responses_relay_runtime/provider_stream_materialization.rs:16, 205, 341, 499`（Responses 上游 materialize，4 条不同 wire）
    - `kernel/direct_runtime_helpers_stream.rs:88`（Direct 主路径）、`:1045`（`sniff_terminal_usage`）、`:1161`（`is_transport_keepalive`）、`:1250`（`project_frame`）
    - `relay_runtime_core.rs:317`（`is_transport_keepalive` 静态调用）
  - **覆盖协议**：四协议全覆盖（`same_wire` 判定 `stream_transducer.rs:37-56` 含 Responses/Anthropic/Gemini/OpenAiChat）
  - **未覆盖**：
    1. **client-side 投影**（它只做 provider→provider 的帧改写与 keepalive 过滤，不做协议转换）
    2. **Relay codec 的 `project_sse` 全都不用它**（`grep -rn "SseStreamTransducer" v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/{gemini,anthropic,openai_chat}/` = **0 命中**）
    3. **terminal 判定只做 `sniff_terminal_usage`（usage 嗅探）**，不承担「是否已到语义终端」的决策
    4. **Anthropic/Gemini 无 typed hook 目录**（`direct_sse_consumers.rs:353-355` 直接 `Ok(value.clone())`）
- **建议算子名称**：把 `SseObjectConsumer` 提升为 `routecodex.v3.operation.rewrite_provider_frame_object`（Whole，单帧纯函数），`SseStreamTransducer` 保持为 Iterator 包装
- **收益**：Relay 三协议 `enqueue_sse_client_chunks`（`gemini_relay_runtime.rs:930-973`、`openai_chat_relay_runtime.rs:783-881`）当前**自己手写**「取 data → 判 JSON → classify → 投影 → 拼 `data:` 行」，与 `sse_object_pipeline` + `SseObjectFrame::encode_sse` 完全重复。改用同一条管线可去重 ≈ `44 + 99 = 143 行`，并且自动获得「Pass 时零拷贝共享 Bytes」「event name 不可变」两条已测试的不变量。
- **实施风险（中）**：`process_sse_object_frame_shared` 的 Pass 分支复用 `raw_bytes_shared()`（`sse_object_pipeline.rs:196-201`），若 Relay 侧字节切分与 Direct 不同（Relay 需要 re-frame 成 `data: {json}\n\n`），必须走 Rewrite 分支，不能依赖 Pass 的零拷贝。

---

### SSE-GAP-07：Direct 与 Relay 的 provider 事件分类/归一重复（**P2**）

- **当前实现路径**
  - Relay：`provider_sse_json_codec.rs`
    - `classify_v3_provider_sse_json_data`（`:219-273`）分派四协议
    - `classify_v3_provider_responses_json_event`（`provider_responses_event_classification.rs:8-208`）
    - `classify_v3_provider_anthropic_json_event`（`:550-648`）、`classify_v3_provider_openai_chat_json_event`（`:685-744`）、`classify_v3_provider_gemini_json_event`（`:745-819`）
    - `normalize_v3_provider_sse_json_data_with_event_name`（`:97-117`）、`collect_v3_provider_sse_json_data`（`:43-83`）
  - Direct：`direct_sse_consumers.rs:230-255` 复用同一套 `normalize_*` / `classify_*`，**但随后走自己的一套 hook catalog**（`V3DirectSseTypedHookCatalog`，`:71-148`），而 Relay 走 `apply_v3_*_sse_semantic_hook_with_observation`（`openai_chat_relay_runtime.rs:840`、`responses_provider_event_codec.rs:177`）
- **重复证据**：**2 处「semantic hook 编排」**（Direct catalog vs Relay catalog）+ **3 处 classify 调用点**（`gemini_relay_runtime.rs:944`、`openai_chat_relay_runtime.rs:818`、`direct_sse_consumers.rs:246/265`）
  - 共性已部分收敛（`normalize_*` / `classify_*` 复用），剩余重复在**编排层**：谁在 classify 之后调用哪个 hook、以什么顺序。
  - 证据：Direct `direct_sse_consumers.rs:294-316` 的六段改写顺序（compat → thinking → projection hooks → deepseek）与 Relay `openai_chat_relay_runtime.rs:840-856` 的顺序（semantic hook → record observation → project → `project_sse_event_payload` 内的整图）**不等价**，注释 `direct_sse_consumers.rs:280-292` 明确说明「Direct must reach the same owner at the same point instead of reimplementing」——即**当前是靠人工对齐注释，不是靠算子**。
- **建议算子名称**：`routecodex.v3.operation.govern_provider_stream_frame`（Whole，单帧纯函数；参数 = hook catalog）
- **收益**：把「Direct must match Relay」从注释约束变成结构约束；可去重 ≈ `direct_sse_consumers.rs:280-316` 的 37 行顺序编排 + Relay 侧对应 20 行
- **实施风险（中）**：Direct 的 hook catalog 里有 `deepseek_console_go` 与 `strip_client_response_id`（`:196-206, 297-306`），Relay 侧分散在 `responses_relay_runtime.rs:714-719` 与 `shared_parts`。合并时必须以**行为差异表**为前提，不能默认同构。

---

### SSE-GAP-08：`sse_trees` 与 Relay 判定逻辑的三重复刻（**P2**）

- **当前实现路径**
  1. `provider_responses_event_classification.rs:8-208`：`response.completed|incomplete → Terminal/TerminalWithoutOutput`，`response.failed|cancelled → Failure`
  2. `responses_sse_tree.rs:750-753`：`response.completed → Completed` 等 4 个状态（typed reducer）
  3. `openai_chat_relay_runtime.rs:758-781`（`is_v3_responses_settlement_tail_frame`）：`response.completed|incomplete|failed → false`（非结算尾）
  4. `stream_transducer.rs:118-148`（`sniff_terminal_usage`）：`response.completed|incomplete|response.done|message_delta` 或 `choices[].finish_reason` 或 `candidates[].finishReason`
- **重复证据**：**4 处**「Responses/通用 terminal 事件名判定」，各自维护一份字符串列表
  - `provider_responses_event_classification.rs:78-84`
  - `responses_sse_tree.rs:748-753`
  - `openai_chat_relay_runtime.rs:771-780`
  - `stream_transducer.rs:129-148`
- **建议算子名称**：`routecodex.v3.operation.classify_stream_terminal`
- **算子边界**：输入 `(protocol, event: &Value)`，输出 `Terminal | NonTerminal | Failure{code,message}`；Whole、无状态
- **收益**：4 处 → 1 处，去重 ≈ 30 行；**更重要的是错误面收敛**：今天新增一个 provider 变体终端事件需要在 4 个地方同步
- **实施风险（低-中）**：`is_v3_responses_settlement_tail_frame` 与 `sniff_terminal_usage` 的判定**故意不同**（前者回答「是否可忽略」、后者回答「是否终端」），合并时必须保留两个不同的谓词名，不能用同一个函数。

---

## C. 10 节点登记真伪判定表

> 图：`docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json`（212 行，`id = v3.responses_sse_client_frame_commit`，version 2，10 节点 / 11 边）
>
> 注册表：`operation_runner/precompiled.rs:22-43` `OPERATOR_NAMES`（**20 个**名字，**不含**本图任何一个非 Error 名字）

| # | 节点 id | graph.json 行 | 声明的 `operator` | 判定 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 1 | `collect_provider_attempt_frames` | `:12-28`（operator `:14`） | `routecodex.v3.runtime.collect_direct_sse_attempt_after_terminal_with_hooks` | **伪装登记（裸函数路径）** | 全仓 `grep -rn "routecodex\.v3\..*collect_direct_sse_attempt_after_terminal_with_hooks"` **只在 graph.json:14 命中**（0 处 Rust 注册）；真实函数 `direct_runtime_helpers_stream.rs:246` 无 `impl Operator`、无 `name()/version()` |
| 2 | `seal_accepted_output` | `:29-46`（operator `:32`） | `routecodex.v3.runtime.V3CommittedClientSseBuilder::seal_after_validated_terminal` | **伪装登记（方法路径）** | 同上：仅 graph.json:32 命中；真实方法 `execution_control.rs:1140` 是 `impl V3CommittedClientSseBuilder` 的固有方法，`iterator: "Whole"` 但实际语义是 **proof 构造**，不是 `Value → Value` |
| 3 | `error_err01_source_raised` | `:47-64`（operator `:50`） | `routecodex.v3.error.err01_source_raised` | **半真**：名字在注册表，但无 `Operator` 实现 | 名字在 `precompiled.rs:23`（`OPERATOR_NAMES`）；但 `operation_runner/operators/err01_source_raised.rs` **只有 `pub(crate) fn run_v3_err01_source_raised_operator(...)`（`:15`），`grep "impl.*Operator for" err01_source_raised.rs` = 0**。它不是 `pipeline_runtime::Operator`，无法被 `run_whole_graph` 绑定（`precompiled.rs:311-343` 会因 `node_id_for_operator` 找不到而报错） |
| 4 | `error_err02_classified` | `:65-82`（operator `:68`） | `routecodex.v3.error.err02_classified` | **半真**（同 #3） | 名字 `precompiled.rs:24`；实现 `error_decision.rs:28-60` 是裸函数 `build_v3_error_02_classified_from_v3_error_01` 的串联，无 `impl Operator`（`grep "impl.*Operator for" err02_classified.rs` = 0） |
| 5 | `error_err03_target_local_action` | `:83-100`（operator `:86`） | `routecodex.v3.error.err03_target_local_action` | **半真**（同 #3） | 名字 `precompiled.rs:25`；`error_decision.rs:13-75` 内联调用，无 `impl Operator` |
| 6 | `error_err04_target_exhaustion` | `:101-118`（operator `:104`） | `routecodex.v3.error.err04_target_exhaustion` | **半真**（同 #3） | 名字 `precompiled.rs:26`；无 `impl Operator` |
| 7 | `error_err05_execution_decision` | `:119-136`（operator `:122`） | `routecodex.v3.error.err05_execution_decision` | **半真**（同 #3） | 名字 `precompiled.rs:27`；无 `impl Operator` |
| 8 | `record_client_disconnect` | `:137-154`（operator `:140`） | `routecodex.v3.server.V3ClientDisconnectSlot::record_disconnect` | **伪装登记（私有方法）** | 仅 graph.json:140 命中；真实方法 `routecodex-v3-server/src/client_sse_transport.rs:103` 是 `pub(crate) fn` 私有方法，且**入参是 `&self` 不是 `Value`**，物理上无法当 `Operator::execute` |
| 9 | `abort_owned_runtime_task` | `:155-174`（operator `:158`） | `routecodex.v3.server.V3ClientSseChannelStream::drop` | **伪装登记（`Drop` impl）** | 仅 graph.json:158 命中；真实 `impl Drop for V3ClientSseChannelStream` 在 `client_sse_transport.rs:446-469`。`Drop` 是编译器钩子，**不是可绑定的执行单元**；且 `iterator: "Whole"` 与「析构」语义冲突 |
| 10 | `settle_attempt_disposition` | `:175-196`（operator `:176`） | `routecodex.v3.runtime.V3AttemptReservation::drop` | **伪装登记（`Drop` impl）** | 仅 graph.json:176 命中；真实 `impl Drop for V3AttemptReservation` 在 `execution_control.rs:796-800`（`self.budget.release(self.bytes)`），**是 RAII 释放，无输入无输出**，与图声明的 `attempt-disposition` 输出 arc 完全不符 |

**统计：真算子 0 个；名字在 `OPERATOR_NAMES` 但无 `Operator` 实现 5 个（#3-#7）；裸函数/方法路径伪装 6 个（#1、#2、#8、#9、#10 及其实为 5 项 → 严格计：裸函数路径 2 项 + 私有方法 1 项 + `Drop` 2 项 = 5 项，加 #1/#2 共 6 项口径见下）。**

> 精确口径：**「完全伪装」= 5 项**（`#1` 裸函数路径、`#2` 固有方法路径、`#8` 私有方法、`#9` `Drop`、`#10` `Drop`）；**「半真」= 5 项**（`#3-#7`：名字在注册表，但实现是裸函数而非 `Operator`）；**「真算子」= 0 项**。

**更关键的第二个判定：这张图从未被编译执行。**

```bash
grep -rn "responses-sse-client-frame-commit\|v3.responses_sse_client_frame_commit" v3/ --include=*.rs
# 0 命中 —— 没有任何 include_str! 引用该图
```

对比 Response 图有明确绑定：`precompiled.rs:11-13`

```rust
const RESPONSE_GRAPH_JSON: &str = include_str!(
    "../../../../../docs/architecture/dagpipe/v3.operation_runner.response.graph.json");
```

而 SSE 图只在治理清单里登记：`docs/architecture/dagpipe/modules.json:57-60`、`docs/architecture/manifests/v3.direct_sse_accept_skeleton.mainline.yml:44`（`attempt_dag:`）、`docs/architecture/v3-function-map.yml:5374,5403`、`docs/architecture/v3-verification-map.yml:4081`。

**治理口径差异（这是「绿灯掩盖缺口」的机制性原因）**：

- `scripts/architecture/verify-v3-dagpipe-governance.mjs:57-60` 只做 `dagpipe graph validate <file>` —— **纯静态拓扑校验，不检查 operator 名是否可执行**。
- `v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs`（基线报告记录为 `ok`）只校验 `v3.operation_runner.{request,response,error}.graph.json` 三张图的 `operator_version` —— **不覆盖 SSE 图**。

因此：`responses-sse-client-frame-commit.graph.json` 通过了拓扑校验（单源单汇、无环、arc 对齐），但其中 5 个节点是 `Drop`/私有方法/裸函数路径，且整图零执行。**这是「登记即完成」的假绿。**

---

## D. 证据索引（可复现命令 + 输出摘要）

### D.1 算子存在性（复核基线报告的 0 命中）

```bash
$ grep -rn "SseOperator" v3/crates/ | wc -l
0
# 复核确认：基线报告结论成立。全仓无 SseOperator，仅旧审计文档
# docs/audits/2026-11-30-operator-migration-plan.md:17 曾声称存在（已失真）。

$ grep -rn "ResponseOperator" v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/ v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/ v3/crates/routecodex-v3-runtime/src/kernel/ | wc -l
0

$ grep -rn "impl.*pipeline_runtime::Operator for\|impl Operator for" v3/crates/routecodex-v3-runtime/src/ --include=*.rs
operation_runner/operators/project_standard_provider_request.rs:50
operation_runner/operators/capture_client_json.rs:13
operation_runner/mod.rs:51                                  (宏 define_graph_callback_operator!)
operation_runner/tests.rs:436                               (测试)
operation_runner/precompiled.rs:121, 369                    (基建)
# 生产 Operator 实现只有 2 个手写 + 1 个宏；SSE 相关文件 0 命中。
```

### D.2 SSE 出口与 Response 图复用

```bash
$ grep -rn "project_sse" v3/crates/
codecs/gemini/gemini_relay_runtime.rs:364              (trait impl)
codecs/gemini/gemini_relay_runtime.rs:414              (调 project_sse_stream)
codecs/anthropic/anthropic_relay_runtime.rs:698        (trait impl，直接返 Err)
codecs/openai_chat/openai_chat_relay_runtime.rs:1372   (trait impl，4 分叉)
skeleton/relay_runtime_core.rs:888                     (trait 声明)
skeleton/relay_runtime_core.rs:2350                    (唯一生产调用点)

$ grep -rn "run_v3_relay_response_json_graph" v3/crates/
gemini/gemini_relay_runtime.rs:696
responses/responses_relay_json_hooks.rs:121
anthropic/anthropic_relay_runtime/response_closeout.rs:130
openai_chat/openai_chat_relay_runtime.rs:468
skeleton/relay_runtime_core.rs:607                     (定义)

$ grep -rn "run_precompiled_response_graph" v3/crates/
operation_runner/mod.rs:90                             (re-export)
operation_runner/tests.rs:612                          (测试)
operation_runner/precompiled.rs:527                    (定义)
hub_v1/skeleton/relay_runtime_core.rs:787              (唯一生产调用)
```

### D.3 `V3RelayProtocolCodec` 实现覆盖（Responses 入口缺位）

```bash
$ grep -rn "impl V3RelayProtocolCodec\|impl super::relay_runtime_core::V3RelayProtocolCodec" v3/crates/
gemini/gemini_relay_runtime.rs:261
anthropic/anthropic_relay_runtime.rs:441
openai_chat/openai_chat_relay_runtime.rs:1237
# 3 个实现，Responses 入口无 codec（走 responses_relay_runtime_inner.rs 专用路径）
```

### D.4 空壳 SSE 帧算子

```bash
$ sed -n '64,77p' v3/crates/routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs
pub(crate) fn execute_v3_operation_runner_response_frame_committed_client_sse<F>(
    client_semantic_response: Value, frame_sse_fn: F,
) -> Result<(Value, V3ResponsesRelayClientStream), String>
where F: FnOnce(Value) -> Result<(Value, V3ResponsesRelayClientStream), String> { ... }
    frame_sse_fn(client_semantic_response)      # ← 直通
```

### D.5 10 节点中的伪装登记

```bash
$ grep -rn "routecodex\.v3\.runtime\.collect_direct_sse_attempt_after_terminal_with_hooks" v3/
docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json:14     # 仅此一处
$ grep -rn "V3CommittedClientSseBuilder::seal_after_validated_terminal" v3/
docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json:32     # 仅此一处
$ grep -rn "V3ClientDisconnectSlot::record_disconnect" v3/
docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json:140    # 仅此一处
$ grep -rn "V3ClientSseChannelStream::drop" v3/
docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json:158    # 仅此一处
docs/architecture/v3-function-map.yml:5372                                            # 文档
$ grep -rn "V3AttemptReservation::drop" v3/
docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json:176    # 仅此一处
# 0 处 Rust 注册：5 个「operator」名字在 Rust 代码中完全不存在
```

### D.6 图未编译

```bash
$ grep -rn "responses-sse-client-frame-commit\|v3.responses_sse_client_frame_commit" v3/ --include=*.rs
# 0 命中
$ grep -n "include_str!" v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
11-13   RESPONSE_GRAPH_JSON
14-16   ERROR_GRAPH_JSON
# 只有 request/response/error 三张图被 include_str!，SSE 图未编译
```

### D.7 三棵协议树规模与共同阶段

```bash
$ wc -l v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/*.rs
 909 anthropic_sse_tree.rs
1456 openai_chat_sse_tree.rs
1680 responses_sse_tree.rs
1080 provider_sse_json_codec.rs
 238 provider_responses_event_classification.rs
 197 stream_transducer.rs
  81 responses_sse_tree_projection.rs
```

### D.8 Streaming 信封重复

```bash
$ grep -rn "SseIncrementalDecoder::new" v3/crates/ | grep -v tests | wc -l
19        # 生产代码 19 处 decoder 构造（含 4 处「替换默认 decoder 以 move」样板）
$ grep -rn 'format!("data: \|b"data: \[DONE\]' v3/crates/routecodex-v3-runtime/src/ | grep -v tests | wc -l
15        # 15 处手写客户端 SSE 帧封装
```

### D.9 `stream_transducer.rs` 调用面

```bash
$ grep -rn "SseStreamTransducer" v3/crates/ --include=*.rs | grep -v stream_transducer.rs | grep -v _tests
hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs:7,16,53,205,341,499
hub_v1.rs:72
hub_v1/skeleton/relay_runtime_core.rs:317
kernel/direct_runtime_helpers_stream.rs:60,88,1045,1144,1161,1250
# 覆盖：Responses 上游 materialize（4 处）、Direct 主路径、Relay keepalive 静态调用
# 未覆盖：gemini/anthropic/openai_chat 三个 Relay codec（0 命中）
```

### D.10 治理脚本为何放过这张图

```bash
$ sed -n '57,60p' scripts/architecture/verify-v3-dagpipe-governance.mjs
  const result = spawnSync('dagpipe', ['graph', 'validate', graph], ...);
  if (result.error || result.status !== 0) fail(...);
  console.log(`[v3-dagpipe] VALID ${entry.id}: ${entry.graph}`);
# 只校验拓扑（dagpipe graph validate），不校验 operator 名可执行
```

---

## 附：候选点汇总

| ID | 标题 | 优先级 | 预估去重 |
| --- | --- | --- | --- |
| SSE-GAP-01 | `frame_committed_client_response` SSE 变体是空壳 | **P0** | ~125 行 |
| SSE-GAP-02 | `collect_provider_attempt_frames` 四份实现 | **P0** | ~400 行 |
| SSE-GAP-03 | `govern_complete_chat_sse` 只覆盖 1/4 协议 | P1 | 结构不对称（非行数） |
| SSE-GAP-04 | `sse_trees` 三树 8 阶段 24 处重复 | P2 | ~450 行 |
| SSE-GAP-05 | Streaming 信封 6 份手写 unfold | P1 | ~800-1000 行（最大单笔） |
| SSE-GAP-06 | Direct `SseObjectConsumer` 雏形未被 Relay 复用 | P1 | ~143 行 |
| SSE-GAP-07 | Direct/Relay provider 帧治理顺序双重编排 | P2 | ~57 行 |
| SSE-GAP-08 | terminal 判定 4 重复刻 | P2 | ~30 行 |

**合计 8 个候选点**，预估可去重 **~2000 行**（区间 1900–2250）。
