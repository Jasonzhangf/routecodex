# 算子缺口审计片段：kernel/ 状态机与 tools/ 工具链

- **审计类型**：只读审计（未修改任何产品代码；本文件为唯一写入）
- **基线**：`main` @ `38aef46757`（`git log --oneline -1` 已核对）
- **审计范围**：
  - `v3/crates/routecodex-v3-runtime/src/kernel/`（16 个非测试 `.rs`，合计 12 429 行，见 E.1）
  - `v3/crates/routecodex-v3-runtime/src/tool_markup/`（parser 1136 / harvest 387 / sse_rewrite 1018 / mod 9）
  - `v3/crates/routecodex-v3-runtime/src/shared_custom_tool_function_sse.rs`（278）
  - `hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs`（463）
  - `hub_v1/operators/outbound_format/request_outbound_mcp_names.rs`（190）/ `request_outbound_tool_id.rs`（45）/ `request_outbound_builtin_tool_projection.rs`（733）
  - 两份 graph.json 声明核实
- **前置更正（重要）**：
  1. 本仓 **没有 `tools/` crate**。工具链实际分布在 `tool_markup/`（语法与重写）、`shared_custom_tool_function_sse.rs`（跨协议 SSE 兼容）、`hub_v1/operators/outbound_format/*`（请求侧工具投影）、`hub_v1/operators/chat_process_resp/*`（响应侧工具收割）、`hub_v1/sse_trees/*`（协议 SSE 树）。
  2. 基线报告所称「`kernel.rs`（父级聚合，653 行处有 `recover_post_selection_build_error!` 宏）」有误：`kernel.rs` 共 **1839 行**，`macro_rules! recover_post_selection_build_error` 定义在 **`kernel.rs:653`**（正确），但 `kernel/` 不是它的子目录子模块，而是用 `include!` 平铺进 `kernel` 模块（`kernel.rs:78-79`、`1836-1837`）。所以 `kernel/` 下文件的符号全部落在同一个 `crate::kernel` 模块里，`mod` 层级为 0。这一点直接决定「能否抽算子」的物理边界（见 C 卡片 RISK 栏）。

---

## 核心结论（先给判定）

| 结论 | 判定 |
| --- | --- |
| kernel/ 里「enum 状态 + 显式转换函数」的**教科书意义状态机** | **grep 全量只有 4 个 enum**，其中 2 个是请求级分类器（`V3DirectRequestProtocol`/`V3DirectRequestKeyKind`，非状态机），1 个是 2 值静态选择（`V3DirectDebugNodePublication`），1 个是策略步进结果（`V3DirectPolicyStepOutcome`）。真正带 u8 原子状态跃迁的 **2 个**（`V3ResponsesDirectRefillSignal` / `V3ResponsesRelayRefillSignal`），且它们不显式声明 enum，而是用 `const u8` 编码 |
| 真正的「状态机」在 kernel/ 里是**隐式的**：两个巨型 attempt 循环 | `kernel.rs:324`（1839 行文件的 1512 行循环体）与 `kernel/v3_direct_core.rs:251`（1633 行循环体）。二者 **difflib 等价行 875 / 1512，ratio 0.558，≥3 行公共块合计 794 行** |
| Direct 与 Relay 的 attempt 生命周期是否各写一遍 | **是，3 写**：Direct 无 codec 版（`kernel.rs:324`）、Direct codec 版（`v3_direct_core.rs:251`）、Relay 版（`relay_runtime_core.rs:1250`）。但 Relay 与 Direct 结构差异大（ratio 0.119），**不该强行合并为同一算子** |
| `direct_request_key_hooks.rs` 是否是 active-key 选择状态机的重复实现 | **不是**。名字里的 "key" 是 **system/developer/tools 提示词与工具声明键**，不是 API key。它与 `server/active_key_control.rs`（key 配置文件锁与 custody）和 `target/active_keys.rs`（`V3ActiveKeySelectionState`）**零交集** |
| tool_markup 三段管道边界是否清晰 / 是否已是算子形态 | **语法段（parser）边界最清晰、纯函数**；**收割段（harvest）纯函数但消费 `&mut Value`**；**重写段（sse_rewrite）纯函数但依赖 `V3DirectDsmlContext`**。三者都**不是 `Operator` 实现**，未接 DAGPipe |
| `resp_chat_process_tool_markup.rs` 与 tool_markup 的关系 | **是 Relay 侧平行实现，不是包装**：进程内第二套 `V3HubRelaySerializedToolContext`、第二套 `fresh_id`、第二套 `flush_message`、第二套 `known_part`，且 `tool_markup::normalize_v3_direct_dsml_response` 在 Relay 路径 **0 调用** |
| `shared_custom_tool_function_sse.rs` | **是**跨协议共享的 SSE 兼容缓冲层，但**只服务 provider SSE 观测流一条通路**（`shared_parts/sse_observation.rs:201/266`），与三个协议 sse_tree **不交叉**（0 命中） |
| 三个 `request_outbound_*` 工具投影是否共享同一边界 | **部分共享**：它们都在 `hub_v1` 命名空间下、都以 `&mut Value` 请求体为副作用载体，但**没有统一输入/输出类型**；合并为一个「tool projection 算子族」有价值，但优先级不是最高 |
| 两份 graph.json 声明的 operator 是否在 v3/crates 有实现 | **13 个节点里只 3 个有真实 Rust 实现**：`govern_chat_response`(有)、`frame_committed_client_response`(有)、`normalize_request_losslessly`(有)；**`project_completed_function_call_response` 0 命中、namespace roundtrip 图的 10 个 operator 全部 0 命中**。治理脚本仍报 12 graphs VALID —— **静态拓扑校验不等于实现存在** |

**候选算子计数：9 个（P0×1 / P1×3 / P2×3 / P3×2），另列 6 条「明确不该抽算子」的反向结论（NA-01…NA-06）。**

---

## A. kernel/ 状态机清单表

> 判定口径：「教科书状态机」= 有 enum（或等价 u8 编码）+ 显式转换函数 + 状态驻留；「隐式状态机」= 状态由多个 `mut` 变量组合承载，跃迁由巨型 `loop` 内的 `continue`/`return` 表达。

### A.1 真·显式状态机 / 状态枚举（grep 全量，只有这 4 个 enum）

| # | 状态机 | enum 定义（文件:行号） | 转换函数（文件:行号） | 是否算子化 | 重复度 |
| --- | --- | --- | --- | --- | --- |
| S1 | **Refill 信号状态机**（Direct 版）：`NONE(0) / DELIVER(1) / REQUEST_REFILL(2)`，原子驻留 | `kernel/direct_state.rs:21` `struct V3ResponsesDirectRefillSignal`（`value: Arc<AtomicU8>`，`direct_state.rs:22`） | `set` `direct_state.rs:29`；`take` `direct_state.rs:37`；`publish` `direct_state.rs:50`（内部调 `decide_v3_chat_process_refill`，`resp_chat_process_03_governed.rs:439`） | **否** | **与 S2 逐行重复**（见 A.3） |
| S2 | **Refill 信号状态机**（Relay 版）：同 3 状态 | `hub_v1/codecs/responses/responses_relay_types.rs:52` `struct V3ResponsesRelayRefillSignal` | `clear` `:63`；`set` `:65`；`take` `:73` | 否 | **重复 S1**，且多一个 `clear` |
| S3 | **Direct 调试节点发布模式**：`Runtime / ServerCloseout` | `kernel/direct_state.rs:67` `enum V3DirectDebugNodePublication` | 无转换函数，仅在构造处赋值（`direct_state.rs:95`，2 值 enum，非转换函数）；读取点在 `V3ResponsesDirectRuntimeSharedState` 内 | 否 | 单点、2 值，**不该抽** |
| S4 | **Direct 故障策略步进结果**：`Retry(Option<Selected>) / Return(V3ResponsesDirectRuntimeOutput)` | `kernel/direct_runtime_helpers.rs:1843` `enum V3DirectPolicyStepOutcome` | 生产者 `apply_v3_direct_policy_result` `direct_runtime_helpers.rs:1849`；消费者 2 处：`kernel.rs:758/762`、`v3_direct_core.rs:605/609` | 否 | **消费侧重复 2 处**（`match` 分支文本完全相同） |

> 说明：`grep -rn "enum " kernel/*.rs` 全量命中只有 4 条（`direct_request_key_hooks.rs:4`、`:12`、`direct_runtime_helpers.rs:1843`、`direct_state.rs:67`）。`direct_request_key_hooks.rs:4/12` 的两个 enum（`V3DirectRequestProtocol` = Responses/OpenAiChat/Anthropic/Gemini；`V3DirectRequestKeyKind` = System/Developer/Tools）是**协议维度与请求键维度分类器**，没有任何状态跃迁函数，**不构成状态机**，故不列入 A.1。

### A.2 隐式状态机（kernel/ 里真正的状态复杂度所在）

| # | 隐式状态机 | 状态驻留变量 | 跃迁表达 | 是否算子化 | 重复度 |
| --- | --- | --- | --- | --- | --- |
| S5 | **attempt 生命周期循环（Direct 无 codec 版）** | `retry_selected`(`kernel.rs:314`)、`retry_backoff_step`(`:321`)、`active_episode`(`:323`)、`send_attempts`(`:319`)、`last_external_http`(`:318`)、`failed_candidates`(上游 `:298`)、`initial_selection_time`(`:320`)、`provider_failure_events`(`:317`) | `loop` @ `kernel.rs:324`（循环体至 `:1835`，1512 有效行），`V3DirectPolicyStepOutcome::Retry→continue` / `Return→return` | **否** | **与 S6 高度重复**（A.3） |
| S6 | **attempt 生命周期循环（Direct codec 版）** | `retry_selected`(`v3_direct_core.rs:241`)、`active_episode`(`:242`)、`send_attempts`(`:245`) 等同一组 | `loop` @ `v3_direct_core.rs:251`（循环体至 `:1875`，1633 有效行） | 否 | **重复 S5** |
| S7 | **attempt 生命周期循环（Relay 版）** | `retry_selected`(`relay_runtime_core.rs:1221`)、`active_episode`(`:1220`) | `loop` @ `relay_runtime_core.rs:1250` | 否 | 与 S5/S6 **结构性不同**（ratio 0.119），**不该合并** |
| S8 | **SSE attempt 流式状态**（Direct）：`done` + `semantic_state.pending_closeout` | `struct StreamState` `kernel/direct_runtime_helpers_stream.rs:55`（字段 `done`） | `stream::unfold` 闭包 `direct_runtime_helpers_stream.rs:70/106` 起 | 否 | 与 S9/S10 **同构 3 写**（见 A.3） |
| S9 | **SSE 观测流状态**（provider 侧）：`done` + `terminal_observed` + `semantic_deadline` | `struct ObservedState` `shared_parts/sse_observation.rs:128` | `stream::unfold` `:140` 起 | 否 | 与 S8 同构 |
| S10 | **Relay 客户端 SSE usage 观测状态**：`done` | `struct StreamState` `hub_v1/skeleton/relay_runtime_shared.rs:1341` | `stream::unfold` `:1348` 起 | 否 | 与 S8/S9 同构 |

### A.3 重复度实证（difflib / grep 计数）

| 重复项 | 证据命令 | 结果 |
| --- | --- | --- |
| **Refill 信号 2 写** | `sed -n '21,66p' kernel/direct_state.rs` vs `sed -n '52,82p' hub_v1/codecs/responses/responses_relay_types.rs` | 逐行同构：同 3 个 `const u8`、同 `AtomicU8`、同 `swap(Self::NONE, Ordering::AcqRel)`。差异仅：Direct 版 `publish()` 多包装 `decide_v3_chat_process_refill`；Relay 版多一个 `clear()`。**去重收益 41 行** |
| **Direct attempt 循环 2 写** | difflib 等价行比对（`kernel.rs[323..1835]` vs `v3_direct_core.rs[250..1875]`，脚本见 E.2） | **等价行 875 / 1512；ratio 0.558；≥3 行连续公共块合计 794 行**。最长公共块 32 行（`kernel.rs:1599` ↔ `v3_direct_core.rs:1482`）、25 行（`kernel.rs:717` ↔ `v3_direct_core.rs:564`）、23 行（`kernel.rs:1041` ↔ `v3_direct_core.rs:878`） |
| **Direct 循环 vs Relay 循环** | difflib（`relay_runtime_core.rs[1249..2300]` vs `kernel.rs[323..1835]`） | 等价行 152、ratio **0.119**、最长公共块仅 8 行。→ **不构成可合并重复** |
| **`V3DirectPolicyStepOutcome` 消费侧 2 写** | `grep -n "V3DirectPolicyStepOutcome::Retry" kernel.rs kernel/v3_direct_core.rs` | `kernel.rs:758`、`v3_direct_core.rs:605`，`match` 文本完全相同（2 行） |
| **`recover_post_selection_build_error!` 调用点 2 写** | `grep -n "recover_post_selection_build_error!" kernel.rs` | 4 处：`:771`、`:793`、`:820`、`:832`。宏体在 `:653-`（约 60 行），**宏体只 1 写**，但**调用点语义在 `v3_direct_core.rs` 中被 codec 化重写（无宏）**，形成同一策略的两套表达 |
| **SSE 流 `stream::unfold` + `done` 状态 3 写** | `grep -rn "struct StreamState\|struct ObservedState" v3/crates --include=*.rs` | `direct_runtime_helpers_stream.rs:55`、`relay_runtime_shared.rs:1341`、`sse_observation.rs:128`（ObservedState）—— 3 处 |
| **SSE 帧边界扫描 2 写** | `grep -rn "b'\\\\r' if" v3/crates --include=*.rs` | `routecodex-v3-sse/src/frame_splitter.rs:17-21`（规范实现）与 `shared_custom_tool_function_sse.rs:26-29`（**手写重复 13 行**，缺 `sse_frame_json_is_closed` 判定） |
| **`fresh_id` 2 写** | `grep -n "fn fresh_id" tool_markup/harvest.rs hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs` | `harvest.rs:128`（前缀 `_dsml_`）与 `resp_chat_process_tool_markup.rs:5`（前缀 `_rcc_markup_`，且额外去重 `HashSet`） |
| **工具声明上下文构建 3 写** | `grep -rn "fn declared_parameter_kinds\|fn relay_declared_parameter_kinds\|fn from_registry\|fn from_request(" ` | `harvest.rs:31` / `resp_chat_process_03_governed.rs:1093` / `harvest.rs:64` / `resp_chat_process_03_governed.rs:1116` —— `NamespaceToolIdentityRegistry` 遍历 + `ambiguous` 去歧义循环 **2 写**（`harvest.rs:69-125` 与 `resp_chat_process_03_governed.rs:1116-1180`），`declared_parameter_kinds` **2 写** |

---

## B. tools/ 工具链现状表

> 本仓无 `tools/` crate。下表按「工具链七段管道」列出真实归属。

| 组件 | 文件:行号 | 输入/输出边界是否清晰 | 是否已算子形态 | 重复实现位置 |
| --- | --- | --- | --- | --- |
| **① 语法识别（parser）** | `tool_markup/parser.rs`，入口 `scan_tool_markup` `:587`；产出 `ToolMarkupScan`（含 `segments` / `opaque_invocation` / `incomplete_tool_invocation`） | **清晰**。输入 `(&str, &ToolMarkupDeclarations)`，输出借用切片 `ToolMarkupScan<'a>`，**零副作用、零 IO、零锁** | **纯函数形态，但不是 `Operator`**（未 derive/实现 `pipeline_runtime::Operator`，未注册进任何 graph） | 唯一实现，无重复 |
| **② 声明视图（declarations/identity）** | `harvest.rs:47` `impl V3DirectDsmlContext`；`from_request_with_aliases` `:53`、`from_request` `:64` | **半清晰**：输入 `&Value` 请求体 + inverse `HashMap`，输出 `V3DirectDsmlContext`（含 `tools` + `declarations`）。但内含 `ambiguous` 去歧义策略，**策略与数据结构混在同一构造函数** | 纯函数，非 Operator | **与 `resp_chat_process_03_governed.rs:1116` `V3HubRelaySerializedToolContext::from_registry` 重复同一遍历+去歧义逻辑**（2 写）；`declared_parameter_kinds` 2 写（`harvest.rs:31` / `resp_chat_process_03_governed.rs:1093`） |
| **③ 收割（harvest）** | `tool_markup/harvest.rs`：`normalize` `:170`、`normalize_with_protected` `:215`、`normalize_v3_direct_dsml_response` `:366` | **清晰但非纯**：签名 `(payload: &mut Value, context: &V3DirectDsmlContext) -> Result<Vec<Replacement>, V3DirectResponseHookFailure>`，**原地改写 + 返回替换计划**双输出 | 纯函数（无 IO），**非 Operator** | 唯一实现（Direct 路径）。Relay 路径使用 `resp_chat_process_tool_markup.rs` 的**平行实现**（不调用本文件） |
| **④ SSE 重写（rewrite）** | `tool_markup/sse_rewrite.rs`：`rewrite_v3_direct_dsml_attempt` `:209` | **清晰**：输入 `(&[Vec<u8>] frames, usize flushed, &V3DirectDsmlContext)`，输出 `V3DirectDsmlRewriteResult`。内部自建 `SseIncrementalDecoder`（`:215`） | 纯函数，非 Operator；**Streaming 形态但一次性整体重写**（先收齐所有 frames 再出） | 唯一实现 |
| **⑤ Relay 侧响应收割适配** | `hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs`：`govern` `:298`、`govern_thinking` `:313`、`harvest_chat_text` `:225`、`responses` `:144`、`chat` `:254` | **不清晰**：`govern` 输入 `&mut V3HubRespInbound02Normalized` + `&V3HubRelaySerializedToolContext`，**通过 `*input.provider_payload_mut() = Arc::new(next)` 写回**（`:311`） | 纯函数，非 Operator | **平行重实现写作**：`fresh_id`(`:5`) / `flush_message`(`:66`) / `known_part`(`:39`) vs `harvest.rs` 的 `fresh_id`(`:128`) / `flush_message`(`:354`) / `known_text_part`(`:318`) |
| **⑥ 协议 SSE 树** | `hub_v1/sse_trees/{responses,openai_chat,anthropic}_sse_tree.rs`、`stream_transducer.rs`（`SseStreamTransducer`） | 清晰（transducer 是单一语义状态机） | 纯结构，非 Operator | 见 ⑦ |
| **⑦ 跨协议 custom-tool SSE 兼容** | `shared_custom_tool_function_sse.rs`：`apply_custom_tool_function_sse_chunk_buffered` `:3`、`flush_custom_tool_function_sse_buffer` `:48`、`apply_custom_tool_function_sse_chunk` `:60`、`find_sse_frame_end` `:21` | **清晰**：`(&mut Vec<u8> buffer, &mut CustomToolFunctionSseState, &[u8] chunk) -> Vec<u8>` | **纯函数 + 显式状态对象 → 最接近算子形态的一个**，但非 Operator | `find_sse_frame_end`(`:21`) 手写重复 `routecodex-v3-sse/src/frame_splitter.rs:17-21` |
| **⑧ 请求侧工具名投影** | `outbound_format/request_outbound_mcp_names.rs`（10 个 `pub(super) fn`，全面见 E.4） | **中**：`project_*` 系列是 `&mut Value` 原地；`restore_*_namespace(object: &mut Map, ...) -> bool` 是有返回值的局部纯函数 | 纯函数，非 Operator | `restore_responses_namespace` (`:99`) 是**唯一真实现**，被 3 个协议转调（`responses_openai_chat_conversion.rs:505`、`anthropic_codec_tool_projection.rs:144`、`mcp_names.rs:147`） |
| **⑨ 工具 ID 规范化** | `outbound_format/request_outbound_tool_id.rs:5` `compact_tool_id` | **最清晰**：`(&str prefix, &str raw) -> String`，无副作用 | **纯函数，理想算子形态** | 唯一实现，1 处调用（`request_outbound_responses_items.rs:7`） |
| **⑩ 内建/托管工具投影** | `outbound_format/request_outbound_builtin_tool_projection.rs`：`collect_tool_search_output_tools` `:60`、`promote_tool_search_output_tools_to_provider_tools` `:113`、`promote_additional_tools_to_provider_tools` `:151`、`project_openai_responses_custom_tools_to_function_schema` `:192`、`project_openai_chat_provider_tools_for_web_search_mode_recording` `:242`、`normalize_openai_chat_provider_tool_with_drops` `:548` | **中**：11 个 `pub(super) fn`，多数 `&mut Value` 原地 + `Result<(), String>`；输入边界都是「provider 请求体」，输出边界都是「同一请求体的工具段」 | 纯函数族，非 Operator | 与 ⑧ 共享同一 `&mut Value` 请求体边界，但**无共享类型** |

---

## C. 候选算子卡片

### KT-GAP-01：Direct attempt 生命周期骨架（合并两套 Direct 循环）
- **当前实现路径**：
  - 无 codec 版：`v3/crates/routecodex-v3-runtime/src/kernel.rs:324`（循环体 → `:1835`，1512 有效行）
  - codec 版：`v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs:251`（循环体 → `:1875`，1633 有效行）
  - 共享策略出口：`apply_v3_direct_policy_result` `kernel/direct_runtime_helpers.rs:1849`
- **重复证据（2 处）**：difflib 等价行 **875/1512**，ratio **0.558**，≥3 行连续公共块合计 **794 行**；最长公共块 32 行（`kernel.rs:1599` ↔ `v3_direct_core.rs:1482`）；`V3DirectPolicyStepOutcome` 消费侧 `match` 2 写（`kernel.rs:758` / `v3_direct_core.rs:605`）；`recover_post_selection_build_error!` 4 个调用点（`kernel.rs:771/793/820/832`）在 codec 版被重写为无宏版本。脚本见 E.2。
- **建议算子名称**：`routecodex.v3.operation.direct_attempt_lifecycle`
- **算子边界**：
  - **输入**：`DirectAttemptSeed { standardized_body, target_source, attempt_budget, failed_candidates, active_keys, active_episode, retry_selected, initial_selection_time, provider_health_ref, hook_registry, request_execution_control }`
  - **输出**：`DirectAttemptOutcome { Retry(seed'), Deliver(V3ResponsesDirectRuntimeOutput), Terminate(source) }`
  - **副作用**：`&mut provider_health`（health mutation 保留在 Provider owner）、`&mut failed_candidates`、`&mut trace`、`&mut provider_failure_events`、`request_execution_control` 内的 attempt 计数。**不得**写客户端字节（客户端帧由 Server 独占）。
  - **Whole vs Streaming**：**Whole**（每次 attempt 是一个 Whole 单元；SSE 增量在算子内部委托 SSE 消费面，不拆为 Streaming 迭代器）
- **收益**：
  - 去重行数算式：`875 等价行 - 抽取后接口样板(约 120 行) ≈ 755 行净减少`；再叠加 `V3DirectPolicyStepOutcome` 消费侧 2×2 行 ≈ 759 行
  - 可测试性：attempt 生命周期从「必须起 kernel + transport」变为纯 `Future` 单测 + 注入 `ResponsesTransport` 假实现；当前两套 loop 只能靠 `kernel/tests.rs`(923 行) 端到端覆盖
  - 可组合性：可被 `dsh-responses-function-call-terminal.graph.json` 与 namespace roundtrip 图的 provider 节点复用为真实 operator
- **优先级**：**P0**
- **实施风险**：**高**。`kernel.rs` 与 `v3_direct_core.rs` 同时被 `include!` 进同一模块（`kernel.rs:1836-1837`），共享所有私有符号；抽算子必须先解耦共享私有 helper，否则等于做一次「同模块内函数搬迁」。且 `v3_direct_core.rs` 是 `V3DirectProtocolCodec` 泛型路径（4 协议共用），`kernel.rs` 是 Responses 专用路径，**二者不是冗余而是两条入口**——合并前必须先证明 Responses 入口可完全由 codec 入口表达（当前 `pinned_selected` / `initial_protocol_decision` / `retry_backoff_step` 仅 `kernel.rs` 有，`:311-323`）。若无法证明，应改为「下沉共享片段」而非「合并整循环」。

---

### KT-GAP-02：Refill 信号状态机统一
- **当前实现路径**：
  - Direct：`kernel/direct_state.rs:21`（struct）、`:25`（impl）、`set :29`、`take :37`、`publish :50`；Facts `:9`
  - Relay：`hub_v1/codecs/responses/responses_relay_types.rs:52`（struct）、`:56`（impl）、`clear :63`、`set :65`、`take :73`
  - 共享策略（已唯一）：`decide_v3_chat_process_refill` `hub_v1/resp_chat_process_03_governed.rs:439`
- **重复证据（2 处）**：同 3 个 `const u8`（`NONE=0 / DELIVER=1 / REQUEST_REFILL=2`）、同 `Arc<AtomicU8>`、同 `swap(Self::NONE, Ordering::AcqRel)` 的 `take`。Direct 版注释自称 "Mirrors the Relay refill signal"（`direct_state.rs:6-8`）——**自认重复**。41 行 ≈ 完全同构。
- **建议算子名称**：`routecodex.v3.operation.refill_signal`（非 `Operator`，而是共享 typed control 单元 `V3RefillSignal` + `V3RefillFacts`）
- **算子边界**：
  - **输入**：`set(V3ChatProcessRefillDisposition)` / `publish(&V3RefillFacts, refill_used)`
  - **输出**：`take() -> Option<V3ChatProcessRefillDisposition>`
  - **副作用**：仅进程内 `AtomicU8` 驻留；**不序列化进任何业务 payload**（两版注释均明确声明，`direct_state.rs:16-19` / `responses_relay_types.rs:48-51`）
  - **Whole vs Streaming**：**Whole**（请求级信号，与 attempt 同生命周期）
- **收益**：去重 `41 行 → 21 行`（净 -20 行）+ 消除「Direct 版忘记 `clear()`、Relay 版没有 `publish()`」的双向漂移风险；可测试性：一个单测覆盖 3 状态 + `publish` 策略门控
- **优先级**：**P1**（最小、最安全、收益确定性最高）
- **实施风险**：**低**。两个 struct 都是 `pub(crate)`，字段私有，无外部字段访问；替换后 `direct_kernel_entrypoints.rs:197/220/229/232` 与 `responses_relay_runtime_inner.rs:114/155`、`responses_relay_runtime.rs:284` 只需改类型名。

---

### KT-GAP-03：SSE attempt 观测/usage 流状态统一
- **当前实现路径**：
  - Direct attempt 流：`kernel/direct_runtime_helpers_stream.rs:39`（`wrap_direct_sse_provider_event_json_observation_stream_with_compat`），`struct StreamState` `:55`
  - Provider 观测流：`shared_parts/sse_observation.rs:428` 附近 `observe_sse_frame_chunk`，`struct ObservedState` `:128`
  - Relay 客户端 usage 观测：`hub_v1/skeleton/relay_runtime_shared.rs:1367` `wrap_v3_relay_client_sse_usage_observation`，`struct StreamState` `:1341`，`stream::unfold` `:1348`，chunk 处理 `:1395`
- **重复证据（3 处）**：均为 `stream::unfold` + `struct { ..., done: bool }` + `if state.done { return None }` + `SseIncrementalDecoder` + `decoder.finish()` 收尾同构骨架；`SseIncrementalDecoder::new(SseTransportLimits::default())` 出现 5 次（`sse_observation.rs:143/280`、`relay_runtime_shared.rs:1351/1383/1614`）。
- **建议算子名称**：`routecodex.v3.operation.sse_observation_unfold`
- **算子边界**：
  - **输入**：`(upstream: impl Stream<Item=Result<Bytes, Err>>, observation: V3RuntimeStreamObservation, profile: Option<&str>, protocol)`
  - **输出**：`impl Stream<Item=Result<Chunk, Err>>`（旁路写 observation）
  - **副作用**：写 `V3RuntimeStreamObservation`（typed control resource，不进业务 payload）；`compatibility_buffer` 与 `custom_tool_function_sse_state` 为流内私有状态
  - **Whole vs Streaming**：**Streaming**（这是本审计中唯一真正的 Streaming 候选）
- **收益**：去重 `3 × ~45 行 ≈ 135 行 → 1 × ~60 行`（净 -75 行）；可测试性：可用 `Vec<Result<Vec<u8>>>` 假流直接单测 done/finish/timeout 三条路径，无需真 provider；当前 `direct_runtime_helpers_stream_timing_tests.rs` 已 2113 行说明现状测试成本极高
- **优先级**：**P2**
- **实施风险**：**中高**。三处语义不同：`sse_observation.rs` 版额外带 `semantic_deadline` 超时与 `terminal_observed`；`relay_runtime_shared.rs` 版是**客户端** usage 观测（不改写字节），`direct_runtime_helpers_stream.rs` 版是**provider** 侧并同时做 compatibility 改写。抽取必须允许 hook 点，否则会把三种语义硬塞一个签名。

---

### KT-GAP-04：工具声明视图（declaration/identity view）唯一化
- **当前实现路径**：
  - Direct：`tool_markup/harvest.rs:47` `impl V3DirectDsmlContext`；`from_request_with_aliases` `:53`；`from_request` `:64`（`:69-125` 为 registry 遍历 + `ambiguous` 去歧义）
  - Relay：`hub_v1/resp_chat_process_03_governed.rs:1116` `V3HubRelaySerializedToolContext::from_registry`（`:1116-1180` 同构遍历）
  - `declared_parameter_kinds` 2 写：`harvest.rs:31` 与 `resp_chat_process_03_governed.rs:1093` `relay_declared_parameter_kinds`
- **重复证据（2 处主逻辑 + 1 处参数 kinds）**：`grep -c "ambiguous"` → `harvest.rs:3`、`resp_chat_process_03_governed.rs:14`；两段 `for identity in registry.identities()` + `is_namespaced()` + `ToolKind::Function/Custom → ToolMarkupKind::Function/Custom` + `parameter_kinds` 组装逐行同构。差异仅：Relay 版 keys 链顺序不同（`actual_wire_name` 优先），Direct 版 `leaf_name` 优先。
- **建议算子名称**：`routecodex.v3.operation.build_tool_declaration_view`
- **算子边界**：
  - **输入**：`(&Value request_body, &NamespaceToolAliases inverse, Option<ToolChoiceGate>)`（`tool_choice == "none"` 门控是 Direct 独有语义 `harvest.rs:67`，必须显式参数化而非隐式）
  - **输出**：`ToolDeclarationView { declarations: ToolMarkupDeclarations, identities: HashMap<wire_name, ToolIdentity{namespace, leaf, kind}>, ambiguous: BTreeSet<wire_name> }`（**输出 ambiguous 而非静默丢弃**，把 `harvest.rs:120-124` 的静默 remove 改为显式结果）
  - **副作用**：无
  - **Whole vs Streaming**：**Whole**
- **收益**：去重 `~57 行(from_request) + ~64 行(from_registry) + ~10 行(kinds) = 131 行 → ~70 行`（净 -60 行）；可测试性：单一契约覆盖 4 协议 × namespace/custom/plain 组合；当前两套各自散落在 1541 行（`tool_markup/tests.rs`）与 `resp_chat_process_03_governed_*` 测试里
- **优先级**：**P1**
- **实施风险**：**中**。keys 链顺序差异（`actual_wire_name` 优先 vs `leaf_name` 优先）会导致同名 wire⇄leaf 的绑定结果不同；必须先确认「哪个顺序是协议真值」，否则合并即引入行为变更。同时 Direct 版 `tool_choice=="none"` 早退必须参数化，不能默认继承到 Relay。

---

### KT-GAP-05：工具信封收割（harvest）单一 owner
- **当前实现路径**：
  - Direct：`tool_markup/harvest.rs:170` `normalize` / `:215` `normalize_with_protected`（被 `sse_rewrite.rs:311` 复用）
  - Relay：`hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs:144` `responses` / `:254` `chat` / `:225` `harvest_chat_text`，统一入口 `govern` `:298`
- **重复证据（2 处）**：`fresh_id` 2 写（`harvest.rs:128` / `resp_chat_process_tool_markup.rs:5`）；`flush_message` 2 写（`harvest.rs:354` / `resp_chat_process_tool_markup.rs:66`）；文本部件白名单 2 写（`harvest.rs:318 known_text_part` / `resp_chat_process_tool_markup.rs:39 known_part`，均校验 `type ∈ {text,output_text}` + 仅允许 `annotations/logprobs` 空）；`scan_tool_markup` 调用点 6 处（`harvest.rs:248`、`resp_chat_process_tool_markup.rs:59/346/373/432`、`resp_chat_process_03_governed.rs:1920`、`shared_direct_thinking_compat.rs:33`）。
- **建议算子名称**：`routecodex.v3.operation.harvest_tool_envelopes`
- **算子边界**：
  - **输入**：`(payload: &mut Value, view: &ToolDeclarationView, protected: &HashSet<usize>, protocol_shape: Responses|Chat)`
  - **输出**：`HarvestPlan { replacements: Vec<Replacement>, unharvestable: Option<V3ToolMarkupFailure> }`
  - **副作用**：**取消原地改写**——返回 `HarvestPlan` 由调用方决定是否 `apply`。这是当前最大的口径不一：Direct 就地改 `&mut Value`（`harvest.rs:215`），Relay 改的是 `Arc` 拷贝后整体回写（`resp_chat_process_tool_markup.rs:311`）。
  - **Whole vs Streaming**：**Whole**（Relay 版是「整段 provider payload 收齐后收割」，`resp_chat_process_tool_markup.rs:301` 一次性 clone）
- **收益**：去重 `~28 行(fresh_id) + ~14 行(flush_message) + ~18 行(known_part) ≈ 60 行 → ~25 行`（净 -35 行）；更重要的是消除「Direct 与 Relay 对同一模型输出得出不同收割结果」的语义漂移风险（此刻两套白名单字段集已不一致：Relay `message()` 允许 `output_index`（`resp_chat_process_tool_markup.rs:103`），Direct `known_message_item` 不允许（`harvest.rs:313`））
- **优先级**：**P1**
- **实施风险**：**高**。该字段集差异（`output_index`）不是笔误，而是「Responses SSE 归一化会附加位置关联」的显式说明（`resp_chat_process_tool_markup.rs:98-100`）。合并前必须按「Responses SSE 是否已附加 output_index」分叉，否则会把 Stream 语义塞进 Whole 契约。建议先在 KT-GAP-04 完成后做，便于以 view 为锚。

---

### KT-GAP-06：请求侧 tool projection 算子族（三文件合流）
- **当前实现路径**：
  - `outbound_format/request_outbound_mcp_names.rs`（190 行，10 个函数，namespace 名编解码 + `restore_responses_namespace :99`）
  - `outbound_format/request_outbound_tool_id.rs`（45 行，`compact_tool_id :5`）
  - `outbound_format/request_outbound_builtin_tool_projection.rs`（733 行，11 个函数，托管/内建工具提升与裁剪）
- **重复证据（边界重复，非代码重复）**：三者**无逐行重复**（`provider_function_name` 唯一实现在 `mcp_names.rs:5` 且被 `builtin_tool_projection.rs:11` 与 `request_outbound_responses_items.rs:6` 复用）。但**共享同一隐式边界**：`(&mut Value provider_request_body) -> Result<(), String>`。`restore_responses_namespace`(`mcp_names.rs:99`) 是唯一被 3 个协议转调的真实现（`responses_openai_chat_conversion.rs:505`、`anthropic_codec_tool_projection.rs:144`、`mcp_names.rs:147`）。
- **建议算子名称**：`routecodex.v3.operation.project_provider_tools`（族）
- **算子边界**：
  - **输入**：`ProviderToolProjectionInput { wire: &mut Value, request: &Value, target_protocol, web_search_mode, drops: &ProjectionDrops }`
  - **输出**：`ProviderToolProjectionResult { projected: usize, warned: Vec<UnmappedToolField>, dropped: Vec<DropRecord> }`
  - **副作用**：写 `wire` 工具段；写 `ProjectionDrops` 诊断（当前散落在 `request_outbound_format.rs` 调用点的 `drop_context`）
  - **Whole vs Streaming**：**Whole**
- **收益**：**去重收益小**（无逐行重复，净 -0~20 行）；主要收益是**可测试性与可组合性**：把 3 个文件 24 个 `pub(super) fn` 收敛为 1 个带显式 Unmapped/Dropped 结果的算子，使 `docs/architecture/v3-verification-map.yml` 声明的「allowlist 缺失只 warn + 局部诊断，不阻断 remainder」可被一次黑盒断言锁定（当前该语义分散在 `request_outbound_format.rs:1446/1592` 等调用点的副作用里）
- **优先级**：**P3**（重构收益 > 去重收益，且当前 45 行的 `request_outbound_tool_id.rs` 已是理想算子形态，重写风险大于收益）
- **实施风险**：**中**。733 行的 `builtin_tool_projection.rs` 承载「hosted web_search / tool_search / custom→function_schema」等大量协议语义，机械合并会把 3 个独立关注点耦合；建议**只抽输入/输出 envelope 类型**（不搬函数体），保留三文件物理分离。

---

### KT-GAP-07：Direct 侧请求改造「钩子链 + 原地编辑」收敛
- **当前实现路径**：`kernel/direct_request_key_hooks.rs`（1249 行）：`apply_v3_direct_request_key_hook :170`、`parse_v3_direct_request_key_view :183`、`apply_v3_direct_request_key_edits :391`，协议分支 `:193-247`；4 协议各自 collect/append/inject（`:276-590`，共 15 个私有函数）
- **重复证据（协议内 4 分支 + 跨模块 2 处复用）**：`parse_..._view` 按 4 协议手工分派（Responses/Chat/Anthropic/Gemini），`apply_..._edits` 再按 4 协议手工分派一次（`append_v3_direct_prompt_key :411` 内分支 + `append_v3_direct_anthropic_system :495` / `append_v3_direct_gemini_system :512` / `append_v3_direct_role_item :463`）；调用点 3 处（`hooks.rs:595`、`hooks.rs:920`、`v3_direct_anthropic_codec.rs:284`、`v3_direct_gemini_codec.rs:342`）。
- **建议算子名称**：`routecodex.v3.operation.apply_request_key_edits`
- **算子边界**：
  - **输入**：`(body: Value, view: V3DirectRequestKeyView, edits: V3DirectRequestKeyEdits)`
  - **输出**：`Value`（新 body）+ `Vec<UnappliedEdit>`（当前是 `Result<(), String>`，**不可定位失败**）
  - **副作用**：无（当前 `apply` 已返回新 `Value`，`:170-181`）
  - **Whole vs Streaming**：**Whole**
- **收益**：`parse`(65 行) + `apply`(约 200 行) 的 4×2 协议分派可收敛为「1 协议描述表 × 2 次遍历」≈ 净 -90 行；可测试性：4 协议 × 3 编辑类型 = 12 组合可由参数化表驱动
- **优先级**：**P2**
- **实施风险**：**中**。`hooks.rs:595/920` 是 Direct/Relay 双路径共用入口，改签名会波及 `hooks_tests.rs`（569+ 行）。且 Anthropic/Gemini 的 system 结构与 OpenAI 不同，表驱动需要为「结构形状」留显式分支，不能纯数据化。

---

### KT-GAP-08：SSE 帧边界切的唯一 owner
- **当前实现路径**：规范实现 `v3/crates/routecodex-v3-sse/src/frame_splitter.rs:13` `FrameScanner::next_end`（`:17-21` 含 `sse_frame_json_is_closed` 判定）；重复实现 `shared_custom_tool_function_sse.rs:21` `find_sse_frame_end`（`:26-29` 仅 LF/CRLF/CR，**无 JSON 闭合判定**）
- **重复证据（2 处）**：`grep -rn "b'\\\\r' if" v3/crates --include=*.rs` → `frame_splitter.rs:18/19/20` 与 `shared_custom_tool_function_sse.rs:27/28/29`。后者注释（`:19-20`）声称"Providers may terminate lines with LF, CRLF, or CR"，**已意识到该问题但另写了一份**。
- **建议算子名称**：`routecodex.v3.operation.split_sse_frames`（直接复用 `SseBytesFrames`，删除手写副本）
- **算子边界**：
  - **输入**：`(&mut Vec<u8> buffer)`
  - **输出**：`impl Iterator<Item = Bytes>` + `remaining_bytes()`
  - **副作用**：消费 buffer
  - **Whole vs Streaming**：**Streaming**（帧级增量）
- **收益**：去重 `13 行 → 0`（净 -13 行）+ **消除一处语义漏洞**：手写版不校验 JSON 闭合，遇到 `data: {"a":` 后紧跟空行会**误判为完整帧**，而 `frame_splitter.rs:26-27` 会拒绝。这是**正确性收益 > 行数收益**
- **优先级**：**P2**
- **实施风险**：**低-中**。`SseBytesFrames` 要求 `Bytes`（`bytes` crate），而 `shared_custom_tool_function_sse.rs` 当前操作 `Vec<u8>`；需要一个 `Vec<u8> → Bytes` 适配（`Bytes::from` 零拷贝接管），且需确认 `routecodex-v3-runtime` 的 `bytes` 依赖方向合法（`sse_observation.rs` 已使用 Bytes，`:188` `chunk` 直接进 `apply_custom_tool_function_sse_chunk_buffered`，故依赖存在）。

---

### KT-GAP-09：Thinking-tag 投影与 tool-markup 的交叉守卫
- **当前实现路径**：`shared_direct_thinking_compat.rs:29` `project_v3_thinking_tag_text_with_tools`（`<thinking>` 抽取），在 `:33` 调 `scan_tool_markup` 做「opaque 则不算 thinking」守卫；Relay 侧同守卫 3 处（`resp_chat_process_tool_markup.rs:346/373/432`），Direct 侧 1 处（`shared_direct_thinking_compat.rs:33`）
- **重复证据（4 处同守卫）**：`scan_tool_markup(text, &ToolMarkupDeclarations::default()).opaque_invocation` 出现 4 次（`shared_direct_thinking_compat.rs:33`、`resp_chat_process_tool_markup.rs:346/373/432`），且都硬编码 `ToolMarkupDeclarations::default()`（**无声明视图**——这是刻意的，因为此时工具名已不可知）。
- **建议算子名称**：`routecodex.v3.operation.is_opaque_tool_text`（3 行谓词，**不建议抽为 Operator**）
- **算子边界**：输入 `&str`，输出 `bool`；无副作用；Whole
- **收益**：去重 4×4 行 = 16 → 4 行（净 -12 行）；但**真正的收益是把这个「为什么用 default declarations」的隐式约定写成命名谓词 + 文档**
- **优先级**：**P3**
- **实施风险**：**低**。纯提取，无签名变化风险。
- **附加说明**：这一项与 KT-GAP-05 高度相关——如果 KT-GAP-05 把 Relay 收割统一到 `harvest` owner，本项会自动消解 3 处。故**建议跟随 KT-GAP-05 一起做，不单独立项**。

---

### 「明确不该抽算子」的结论（同等有价值的反向结论）

| 编号 | 对象 | 为什么不该抽 |
| --- | --- | --- |
| **NA-01** | `kernel/direct_execution_control.rs`（13 行，`resolve_v3_direct_request_execution_control :3`） | 单函数 3 行主体（`match control { Some → Ok, None → from_manifest }`），**1 处调用**（`kernel.rs:150`）。抽算子只增加一层间接。 |
| **NA-02** | `kernel/direct_runtime_timing.rs`（32 行，`finish_v3_direct_runtime_timing :3`） | 单函数，主体 5 个语句，**1 处调用**（`kernel.rs:1757`）。已是纯函数 + typed error，形态已达标，无需再引入 Operator 包装。 |
| **NA-03** | `kernel/default_transport.rs`（42 行） | 2 个 `OnceLock` accessor + 2 个 timeout 透传；**单例状态（`OnceLock`）与 Operator 的 Whole/Streaming 纯函数契约冲突**，抽了只会把全局态藏进算子内部，更不可测。 |
| **NA-04** | `kernel/direct_client_sse_collapse.rs`（261 行，`collapse_direct_client_sse_to_json :12`） | **1 处生产调用**（`v3_direct_core.rs:1591`），其余 6 处均为同文件 `#[cfg(test)]` 测试（`:66/88/110/137/170/196/215`）。单调用点 + 已含 typed Error01 收口，抽算子无组合价值。 |
| **NA-05** | `hub_v1/operators/outbound_format/request_outbound_tool_id.rs`（45 行，`compact_tool_id`） | 已经是**理想算子形态**（`(&str, &str) -> String`，零副作用、零依赖），但**只有 1 个调用点**（`request_outbound_responses_items.rs:7`）。它是「已被正确切的边界」，不是「待抽的缺口」——应作为 KT-GAP-06 的**形态参考**而非改造对象。 |
| **NA-06（补充）** | Relay attempt 循环 `hub_v1/skeleton/relay_runtime_core.rs:1250` 与 Direct 循环合并 | difflib ratio **0.119**，最长公共块仅 8 行。二者选择/决策/协议投影机制不同（Relay 有 `V3ResponsesRelayRuntimeSeeds` 与 codec 层，Direct 有 `target_source` 与 plan_execution 直连）。**强行合并会造出一个承载两套语义的巨型算子**，违背「骨架 + 算子」中算子应小而原子的前提。 |

---

## D. 已登记 graph.json 实现真伪判定

### D.1 治理校验实跑（拓扑有效性 ≠ 实现存在）

```
$ node v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs
[verify:v3-operation-runner-dagpipe] ok
- required graphs: 1
- deferred graphs present: 2
- operator_version checks: passed

$ node scripts/architecture/verify-v3-dagpipe-governance.mjs
[v3-dagpipe] VALID dsh-responses-function-call-terminal: docs/architecture/dagpipe/dsh-responses-function-call-terminal.graph.json
[v3-dagpipe] VALID responses-namespace-shell-roundtrip: docs/architecture/dagpipe/graphs/responses-namespace-shell-roundtrip.graph.json
[v3-dagpipe] governance checked; 12 static graphs registered (4 modules, 8 extensions)
```

两份图**均通过静态治理**，`modules.json` 将其登记为 `extensions`（`modules.json:52-55`、`:62-65`）。但下表的 Rust 实现核查显示**绝大多数 operator 名字在 `v3/crates` 里 0 命中**。

### D.2 `dsh-responses-function-call-terminal.graph.json`（3 节点，`docs/architecture/dagpipe/`，非 `graphs/` 子目录）

| 节点 | 声明 operator | 版本 | `v3/crates` 实现命中 | 判定 |
| --- | --- | --- | --- | --- |
| 保留工具调用响应 | `routecodex.v3.operation.govern_chat_response` | 1 | **3 命中**：`hub_v1/resp_chat_process_03_governed.rs:24`（`define_graph_callback_operator!`）、`operation_runner/precompiled.rs:36`（`OPERATOR_NAMES` 注册）、`operation_runner/tests.rs:588` | **真实实现**（`impl Operator` 经 `define_graph_callback_operator!` 宏生成；该算子属响应链，`run_precompiled_response_graph` 已接线） |
| 投影为已结束的工具调用响应 | `routecodex.v3.operation.project_completed_function_call_response` | **2** | **0 命中**（`grep -rn "project_completed_function_call_response" v3/crates --include=*.rs` 空；且 `operation_runner/precompiled.rs:20-42` 的 `OPERATOR_NAMES` 白名单**不含**该名） | **仅声明，无实现**。版本号 `2` 也无对应 `version() == "2"` 的 claim 可核对（`operator_version checks: passed` 只校验图内一致，不校验实现） |
| 交付完整工具调用 | `routecodex.v3.operation.frame_committed_client_response` | 1 | **3 命中**：`hub_v1/server_resp_outbound_06_client_frame.rs:7`（`const OPERATOR_NAME`）、`operation_runner/precompiled.rs:34`、`operation_runner/tests.rs:604` | **真实实现** |

**结论**：3 节点中 **2 个真、1 个假**（`project_completed_function_call_response@2`）。即该图的**中段**是断的——链 1→2→3 里第 2 环无 Rust 实现。注意此图节点 1 的 `writes` 声明 `v3.operation_runner.execution_disposition`，而节点 2 依赖该资源，实现缺位意味着该图当前**不可整体执行**。

### D.3 `responses-namespace-shell-roundtrip.graph.json`（13 节点，`docs/architecture/dagpipe/graphs/`）

| 节点 | 声明 operator | `v3/crates` 命中 | 判定 |
| --- | --- | --- | --- |
| 接收首轮请求 | `routecodex.v3.server.receive_responses_request` | **0** | 仅声明 |
| 保留请求与工具声明 | `routecodex.v3.inbound.normalize_request_losslessly` | **4 命中前缀**：`resp_chat_process_03_governed.rs` 无；实际在 `operation_runner/precompiled.rs:39`（`...operation.normalize_request_losslessly`）、`operation_runner/tests.rs:483`、`hub_v1/req_inbound_02_normalized.rs:76`（错误文本）、`req_inbound_02_normalized_tests.rs:516` | **存在但名字不一致**：图里是 `routecodex.v3.inbound.*`，代码里是 `routecodex.v3.operation.*`。按字面 `"routecodex.v3.inbound.normalize_request_losslessly"` **0 命中**（E.3 已实跑），属**命名漂移**；同一能力有实现 |
| 绑定声明与目标名称 | `routecodex.v3.operation.bind_namespace_declarations` | **0** | 仅声明。实现散在 `tool_markup/harvest.rs:53` + `outbound_format/request_outbound_mcp_names.rs:9/25`（即 KT-GAP-04/06 的对象），**未封装为该名** |
| 完成首轮上游尝试 | `routecodex.v3.provider.complete_first_attempt` | **0** | 仅声明。实际在 `kernel.rs:324` / `v3_direct_core.rs:251` 循环内（KT-GAP-01） |
| 还原客户端工具身份 | `routecodex.v3.response.restore_declared_tool_identity` | **0** | 仅声明。实际在 `request_outbound_mcp_names.rs:152` `restore_v3_responses_namespace_in_value`（经 `hub_v1.rs:204` 别名 `restore_v3_responses_namespace_identities`） |
| 写出首轮工具调用 | `routecodex.v3.server.write_client_frame` | **0 作为 operator 名**；`write_client_frame` 作为函数名 7 命中，但全部在 `routecodex-v3-hooks/src/appserver.rs:731/745/768/820`（**WebSocket appserver 帧写入，语义不同**） | **名字碰撞，实现无关**。图声明的 server writer 是 responses 客户端帧写出，与 hooks 的 websocket `write_client_frame` 不是同一 owner |
| 执行声明中的客户端工具 | `test.consumer.execute_declared_shell_tool` | **0** | 测试消费方占位（`test.consumer.*` 前缀），预期不在 `v3/crates` |
| 读取实际执行结果 | `test.consumer.read_shell_marker` | **0** | 同上 |
| 接收配对后续请求 | `routecodex.v3.server.receive_paired_followup` | **0** | 仅声明 |
| 关联后续历史身份 | `routecodex.v3.operation.bind_responses_history_identity` | **0** | 仅声明 |
| 完成后续上游尝试 | `routecodex.v3.provider.complete_followup_attempt` | **0** | 仅声明 |
| 写出最终业务响应 | `routecodex.v3.server.write_client_frame` | **0**（同上） | 同 6 |
| 提交成功处置并释放请求资源 | `routecodex.v3.runtime.finalize_successful_roundtrip` | **0** | 仅声明。生命周期文档（`responses-namespace-shell-roundtrip.lifecycle.md`）明确指出该终态语义，但实现是 Server/Runtime 边界的内联逻辑，未封装 |

**结论**：13 节点中 **11 个 0 命中、1 个命名漂移（有实现、名不同）、1 个名字碰撞（实现无关）**。即**该图当前纯属设计契约，无实现支撑**。生命周期文档末段自认：「静态图的 `successful-roundtrip-disposition` 只描述这一成功输出；**它不证明 SDK compile、Operator 注册或 live runtime 接线**」——本审计与之吻合，并进一步指出**连 operator 名都未落地为代码符号**。

### D.4 与基线的对齐

基线 `2026-12-02-v3-operator-ization-progress-audit.md` 的核心结论「20/20 算子名称均已注册；响应链 5/5 已接线；请求链仅 3/9 真正接线」在 `v3.operation_runner.{request,response,error}.graph.json` 三张主图范围内成立（`precompiled.rs:20-42` 的 `OPERATOR_NAMES` 20 项可核对）。但**两张 extension 图不在该白名单内**，其 operator 名从未进入 `OPERATOR_NAMES`，因此**「20/20 已注册」不覆盖本审计的两张图**——这正是 D.2/D.3 出现大量 0 命中的结构性原因。

---

## E. 证据索引（可复现命令 + 输出摘要）

### E.1 kernel/ 全量清单（`ls` + `wc -l`，非测试 16 个 / 12 429 行）

```bash
cd /Users/fanzhang/Documents/github/routecodex
wc -l v3/crates/routecodex-v3-runtime/src/kernel/*.rs
```
摘要（生产代码，已排除 `*_tests.rs` / `tests.rs` / `tests/`）：
```
  42 default_transport.rs          261 direct_client_sse_collapse.rs
  13 direct_execution_control.rs   572 direct_kernel_entrypoints.rs
 689 direct_protocol_plan.rs      1249 direct_request_key_hooks.rs
 572 direct_response_thinking_compat.rs
1928 direct_runtime_helpers.rs    2792 direct_runtime_helpers_stream.rs
  32 direct_runtime_timing.rs      425 direct_sse_consumers.rs
 397 direct_state.rs              1883 v3_direct_core.rs
 649 v3_direct_anthropic_codec.rs  351 v3_direct_protocol_codec.rs
 574 v3_direct_gemini_codec.rs
```
> 测试文件另计：`tests.rs` 923、`direct_response_thinking_compat_tests.rs` 372、`direct_runtime_helpers_stream_timing_tests.rs` 2113、`direct_sse_consumers_tests.rs` 424、`tests/` 目录。
> 与任务书给出的行数逐项一致（397 / 13 / 572 / 1928 / 2792 / 32 / 1883 / 1249 / 689 / 425 / 261 / 572 / 42），`kernel.rs` 为 **1839**（任务书称「653 行处有宏」，宏确在 `:653`；文件总长 1839）。

### E.2 Direct attempt 循环重复度（difflib 精确比对）

```bash
python3 - <<'PY'
import difflib
a=open('v3/crates/routecodex-v3-runtime/src/kernel.rs').read().splitlines()[323:1835]
b=open('v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs').read().splitlines()[250:1875]
na=[l.strip() for l in a]; nb=[l.strip() for l in b]
sm=difflib.SequenceMatcher(None,na,nb,autojunk=False)
print("equal lines:",sum(m.size for m in sm.get_matching_blocks()),"of",len(na),len(nb),"ratio",round(sm.ratio(),3))
print("blocks>=3:",sum(m.size for m in sm.get_matching_blocks() if m.size>=3))
for m in sorted(sm.get_matching_blocks(),key=lambda m:-m.size)[:5]:
    if m.size>=8: print(m.size,"kernel:",324+m.a,"v3_direct_core:",251+m.b)
PY
```
输出：
```
equal lines: 875 of 1512 1625 ratio 0.558
blocks>=3: 794
32 kernel: 1599 v3_direct_core: 1482
25 kernel: 717 v3_direct_core: 564
23 kernel: 1041 v3_direct_core: 878
22 kernel: 412 v3_direct_core: 328
22 kernel: 1269 v3_direct_core: 1119
```
反向对照（Direct vs Relay，证明不该合并）：
```bash
# relay_runtime_core.rs[1249..2300] vs kernel.rs[323..1835]
equal lines: 152 ratio 0.119 blocks>=3: 76   # 最长公共块仅 8 行 (relay:1303 / kernel:485)
```

### E.3 graph.json operator 实现命中（逐名 `grep`，0 命中已注明）

```bash
cd /Users/fanzhang/Documents/github/routecodex
for op in routecodex.v3.server.receive_responses_request \
          routecodex.v3.inbound.normalize_request_losslessly \
          routecodex.v3.operation.bind_namespace_declarations \
          routecodex.v3.provider.complete_first_attempt \
          routecodex.v3.response.restore_declared_tool_identity \
          routecodex.v3.server.write_client_frame \
          routecodex.v3.server.receive_paired_followup \
          routecodex.v3.operation.bind_responses_history_identity \
          routecodex.v3.provider.complete_followup_attempt \
          routecodex.v3.runtime.finalize_successful_roundtrip \
          routecodex.v3.operation.govern_chat_response \
          routecodex.v3.operation.project_completed_function_call_response \
          routecodex.v3.operation.frame_committed_client_response; do
  echo "$op -> $(grep -rn "\"$op\"" v3/crates --include=*.rs | wc -l | tr -d ' ')"
done
```
输出（摘要）：
```
routecodex.v3.server.receive_responses_request -> 0
routecodex.v3.inbound.normalize_request_losslessly -> 0
routecodex.v3.operation.bind_namespace_declarations -> 0
routecodex.v3.provider.complete_first_attempt -> 0
routecodex.v3.response.restore_declared_tool_identity -> 0
routecodex.v3.server.write_client_frame -> 0
routecodex.v3.server.receive_paired_followup -> 0
routecodex.v3.operation.bind_responses_history_identity -> 0
routecodex.v3.provider.complete_followup_attempt -> 0
routecodex.v3.runtime.finalize_successful_roundtrip -> 0
routecodex.v3.operation.govern_chat_response -> 3
routecodex.v3.operation.project_completed_function_call_response -> 0
routecodex.v3.operation.frame_committed_client_response -> 3
```
命名漂移核查（去掉 `routecodex.v3.` 前缀搜 capability 名）：
```bash
grep -rn normalize_request_losslessly v3/crates --include=*.rs
# operation_runner/precompiled.rs:39  "routecodex.v3.operation.normalize_request_losslessly"
# operation_runner/tests.rs:483
# hub_v1/req_inbound_02_normalized.rs:76 / req_inbound_02_normalized_tests.rs:516
grep -rn write_client_frame v3/crates --include=*.rs | head
# 全部在 v3/crates/routecodex-v3-hooks/src/appserver.rs:731/745/768/820（websocket 帧，语义不同）
```
`project_completed_function_call_response` 额外核查（`OPERATOR_NAMES` 白名单不含）：
```bash
sed -n '20,42p' v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
# OPERATOR_NAMES 20 项：err01..err06 + adjust_provider_private_* / capture_client_json /
# construct_transport_request / encode_provider_wire / frame_committed_client_response /
# govern_chat_request / govern_chat_response / inverse_project_client_response /
# normalize_provider_response / normalize_request_losslessly / plan_execution /
# project_standard_provider_request / resolve_target
# —— 不含 project_completed_function_call_response
```

### E.4 状态枚举全量（`enum` 只有 4 条）

```bash
grep -rn "enum " v3/crates/routecodex-v3-runtime/src/kernel/*.rs
```
```
direct_request_key_hooks.rs:4:pub enum V3DirectRequestProtocol {
direct_request_key_hooks.rs:12:pub enum V3DirectRequestKeyKind {
direct_runtime_helpers.rs:1843:pub(crate) enum V3DirectPolicyStepOutcome {
direct_state.rs:67:enum V3DirectDebugNodePublication {
```

### E.5 Refill 信号 2 写对照

```bash
sed -n '21,66p' v3/crates/routecodex-v3-runtime/src/kernel/direct_state.rs
sed -n '52,82p' v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs
grep -n "decide_v3_chat_process_refill" v3/crates/routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs
# 439:pub(crate) fn decide_v3_chat_process_refill(
```
两版同构：`const NONE/DELIVER/REQUEST_REFILL: u8` + `Arc<AtomicU8>` + `swap(Self::NONE, Ordering::AcqRel)`；Direct 版多 `publish()`，Relay 版多 `clear()`。

### E.6 SSE 流状态 3 写 + 帧切 2 写

```bash
grep -rn "struct StreamState\|struct ObservedState" v3/crates --include=*.rs
# direct_runtime_helpers_stream.rs:55   struct StreamState
# hub_v1/skeleton/relay_runtime_shared.rs:1341  struct StreamState
# shared_parts/sse_observation.rs:128   struct ObservedState
grep -rn "SseIncrementalDecoder::new(SseTransportLimits::default())" v3/crates/routecodex-v3-runtime/src
# sse_observation.rs:143, :280 ; relay_runtime_shared.rs:1351, :1383, :1614
grep -rn "b'\\\\r' if" v3/crates --include=*.rs
# routecodex-v3-sse/src/frame_splitter.rs:18,19,20   (含 sse_frame_json_is_closed)
# shared_custom_tool_function_sse.rs:27,28,29        (无 JSON 闭合判定)
```

### E.7 工具链重复（fresh_id / flush_message / known_part / declarations 遍历）

```bash
grep -rn "fn fresh_id" v3/crates --include=*.rs
# tool_markup/harvest.rs:128
# hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs:5
grep -n "fn flush_message" v3/crates/routecodex-v3-runtime/src/tool_markup/harvest.rs \
     v3/crates/routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs
# harvest.rs:354 ; resp_chat_process_tool_markup.rs:66
grep -n "fn known_part\|fn known_text_part\|fn known_message_item" \
     v3/crates/routecodex-v3-runtime/src/tool_markup/harvest.rs \
     v3/crates/routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs
# harvest.rs:304 known_message_item / :318 known_text_part
# resp_chat_process_tool_markup.rs:39 known_part
grep -rn "fn declared_parameter_kinds\|fn relay_declared_parameter_kinds\|fn declared_parameter_objects" v3/crates --include=*.rs
# harvest.rs:23, :31 ; resp_chat_process_03_governed.rs:1093
grep -rn "fn from_registry\|fn from_request_with_aliases" v3/crates/routecodex-v3-runtime/src --include=*.rs
# resp_chat_process_03_governed.rs:1116 ; harvest.rs:53
grep -c "ambiguous" v3/crates/routecodex-v3-runtime/src/tool_markup/harvest.rs \
     v3/crates/routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs
# harvest.rs:3 ; resp_chat_process_03_governed.rs:14
```
`scan_tool_markup` 调用点（6 处，证明语法 owner 是单点、消费者分散）：
```bash
grep -rn "scan_tool_markup" v3/crates --include=*.rs | grep -v "tool_markup/parser.rs\|tool_markup/tests.rs"
# shared_direct_thinking_compat.rs:33
# hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs:59, :346, :373, :432
# hub_v1/resp_chat_process_03_governed.rs:1920
# tool_markup/harvest.rs:248
```

### E.8 `direct_request_key_hooks.rs` 与 active-key 无交集（Q3 证据）

```bash
grep -rn "active_key\|ActiveKeySelection" v3/crates/routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs
# (无输出，0 命中)
grep -n "pub enum V3DirectRequestKeyKind" -A5 v3/crates/routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs
# 12:pub enum V3DirectRequestKeyKind {  System, Developer, Tools }
grep -rn "struct V3ActiveKeySelectionState" v3/crates --include=*.rs
# routecodex-v3-target/src/active_keys.rs:122
ls v3/crates/routecodex-v3-server/src/active_key_control.rs
# 存在：key custody/存储锁，与请求 Prompt 键无关
```
结论：`direct_request_key_hooks.rs` 的 "key" 指 **system/developer/tools 请求键**（`V3DirectRequestKeyView { protocol, system, developer, tools }`，`:26-31`），做的是「读出请求键 → 钩子 `notify`/`rewrite` 产出 `V3DirectRequestKeyEdits` → 原地应用编辑」（`:170-181`）。它与 `server/active_key_control.rs`（API key 配置文件锁 + custody）、`target/active_keys.rs`（`V3ActiveKeySelectionState` 队列/冷却状态机）**是三个完全不同的 "key"**，不存在重复实现。

### E.9 `shared_custom_tool_function_sse.rs` 与 sse_tree 无交叉（Q5 证据）

```bash
grep -rn "apply_custom_tool_function_sse_chunk_buffered\|flush_custom_tool_function_sse_buffer" \
  v3/crates --include=*.rs | grep -v "shared_custom_tool_function_sse.rs"
# shared_parts/sse_observation.rs:9 (import), :201 (chunk), :266 (flush)
grep -rn "CustomToolFunctionSse\|custom_tool_function_sse" v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/ --include=*.rs
# (无输出，0 命中)
```
结论：该模块**只被 `shared_parts/sse_observation.rs` 在 `state.compatibility_profile == CUSTOM_TOOL_FUNCTION_PROFILE` 分支调用**（`:190-205`、`:257-272`），是 provider SSE 兼容层的一段；三个协议的 `*_sse_tree.rs` (responses / openai_chat / anthropic) 与 `stream_transducer.rs` **完全不引用它**（0 命中）。它共享的是 `provider_compat_core::CustomToolFunctionSseState`（`provider-compat-core/src/lib.rs:36`），而 `provider-compat-core/src/restore.rs:123` 另有一条 `apply_custom_tool_function_sse_event_compat` 调用路径——即同一 compat 能力的 2 个入口（runtime 缓冲层 + compat-core restore 层）。

### E.10 三个 request_outbound_* 的调用面

```bash
grep -rn "request_outbound_mcp_names::\|request_outbound_tool_id::\|request_outbound_builtin_tool_projection::" \
  v3/crates/routecodex-v3-runtime/src/ --include=*.rs | grep -v "_tests.rs"
```
摘要：
```
# mcp_names: 8 处外部调用
responses_openai_chat_conversion.rs:505  restore_responses_mcp_namespace
responses_relay_json_hooks.rs:189         restore_responses_mcp_tool_identities
anthropic_codec/namespace_tool_names.rs:7 / responses_to_anthropic.rs:920  provider_function_name
anthropic_codec_tool_projection.rs:144    restore_responses_mcp_namespace
request_outbound_format.rs:1446           normalize_openai_chat_namespace_history_names
request_outbound_format.rs:1592           project_openai_chat_namespace_wire_names
hub_v1.rs:204                             re-export restore_v3_responses_namespace_identities
# builtin_tool_projection: 5 个 use（request_outbound_format.rs:28-32）+ hub_v1.rs:85 re-export
# tool_id: 1 处（request_outbound_responses_items.rs:7 compact_tool_id）
```
`restore_responses_namespace`（`mcp_names.rs:99`）是唯一真实现，被 3 个协议（Responses→Chat / Anthropic / MCP item 级）复用——**已是共享边界**，但**输入类型是 `&mut Map<String, Value>` + 闭包解析器**，无统一 canonical tool 类型。

---

## F. 汇总

| 项 | 数量 / 结论 |
| --- | --- |
| kernel/ 生产文件 | 16 个 / 12 429 行（测试文件另计 3 832 行：`tests.rs` 923 + `direct_response_thinking_compat_tests.rs` 372 + `direct_runtime_helpers_stream_timing_tests.rs` 2113 + `direct_sse_consumers_tests.rs` 424） |
| 显式 enum 状态机 | **2 个**（S1 Direct refill、S2 Relay refill，且互为重复）；2 个非状态枚举（S3 debug publication、S4 policy step outcome） |
| 隐式状态机（giant loop / unfold 状态） | **6 个**（S5–S10）；其中 S5↔S6 ratio 0.558 属重复，S7 与它们 ratio 0.119 属异构 |
| **候选算子** | **9 个**：P0×1（KT-GAP-01）、P1×3（KT-GAP-02/04/05）、P2×3（KT-GAP-03/07/08）、P3×2（KT-GAP-06/09） |
| **明确不该抽算子** | **6 条**（NA-01…NA-06） |
| graph.json 实现真伪 | `dsh-*`：2 真 1 假；`namespace-shell-roundtrip`：11 个 0 命中 + 1 命名漂移 + 1 名字碰撞 → **设计契约，无实现** |
| 静态治理 vs 实现 | 治理校验 `12 static graphs VALID` 与实现命中率无关联；`OPERATOR_NAMES`（`precompiled.rs:20-42`）20 项白名单**不覆盖**两张 extension 图的 operator 名 |
