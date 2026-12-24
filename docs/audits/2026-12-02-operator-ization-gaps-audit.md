# RouteCodex V3 可算子化未算子化点专项审计（Operator-ization Gaps）

- **审计时间**：2026-12-02（主报告 §四 横切章节于 2026-12-04 由横切 worker 片段整合收编）
- **审计基线**：主报告取证时 `38aef46757`；§四 整合与 §十/§九 分支状态更新时 `7d53a0ed4a`（工作树除审计产物外干净）
- **上游基线报告**：`docs/audits/2026-12-02-v3-operator-ization-progress-audit.md`（`task-c780fc81`）
- **审计范围**：在「请求/响应/错误三链主线」之外，全仓扫描**符合算子抽象但仍在使用裸路径内联实现**的代码路径
- **覆盖五个领域**：
  1. 请求链 Direct/Hosted 未算子化处理步骤
  2. SSE 响应链 5 节点（`SseOperator` 全仓 0 命中）
  3. 错误链之外的横切关注点（协议检测 / 认证 / 速率容量 / 追踪）
  4. `tools/` 工具链（**前置更正**：本仓无 `tools/` crate，实际分布在 `tool_markup/` + `shared_custom_tool_function_sse.rs` + `hub_v1/operators/{outbound_format,chat_process_resp}/` + `hub_v1/sse_trees/`）
  5. `kernel/` 目录状态机
- **方法**：`grep -n` / `sed -n` / `diff` / `difflib` / `python3 json.load` 逐点实证；所有行号来自实际命令输出；0 命中均附命令
- **只读审计**：未修改任何产品代码；本文件是唯一汇总产物，另有 3 个分片为上游证据（见 §九）

---

## 一、核心结论（先给判定）

| 维度 | 数量 | 判定 |
| --- | --- | --- |
| **候选算子总数** | **39 个**（32 主报告 + 7 横切新增 XCUT-GAP-05…10/12；XCUT-GAP-11 并入 01 不单独计） | P0×6 / P1×18 / P2×16 / P3×6 |
| **40 候选三态（HEAD `7d53a0ed4a`）** | **仍存在 35 / 已收口 1 / 形态变化 4** | 详见 delta 片段 §一 |
| **取证基线** | 主报告 §二–§九 基于 `38aef46757`；§十/§十一/HEAD delta 基于 `7d53a0ed4a` | 详见 delta 片段 |
| **明确不该抽算子的反向结论** | **6 条**（NA-01…NA-06） | 见 §八 |
| **预估去重行数（高信区间）** | **~4000 行**（区间 3500–4200） | 见 §七汇总 |
| **graph.json 登记真伪** | 9 张非主图 / 共 **68 节点 / 命中 6 个 / 伪装或缺失 62 个** | 见 §六 |
| **最大单笔去重** | **SSE-GAP-05**：6 份 `stream::unfold` 信封 → 骨架化 **~800–1000 行** | P1 |
| **最大单笔可测试性** | **KT-GAP-01**：Direct 双 attempt 循环 difflib ratio **0.558** → 抽算子后单测可覆盖 | P0 |
| **最大正确性收益** | **KT-GAP-08**：SSE 帧边界唯一 owner，**消除 JSON 未闭合误判漏洞** | P2 |
| **最高杠杆动作** | **先合入 `codex/v3-request-operator-integration-20261202`**（未合并），可同时解锁 REQ-GAP-01/03/05/07/10/11 | — |

**一句话**：项目在「请求/响应/错误三链主线」的算子化是**响应 5/5、错误 6/6、请求 3/9**（基线报告结论）；本审计进一步指出——**主线之外的 SSE、Direct、横切关注点、工具链、kernel 状态机五大领域中，存在 32 个可算子化点，去重潜力 ~4000 行；其中最关键的发现是 SSE 图已被登记但从未编译执行（治理绿灯掩盖实现缺失），以及协议检测在 6 处各写一遍且 `request_identity.rs:55` 对 Gemini 路径存在误判。**

---

## 二、领域 1：请求链 Direct / Hosted 未算子化步骤（11 个候选）

> 证据分片：`docs/audits/fragments/2026-12-02-operator-gaps-request.md`（810 行）。

### 2.1 关键前置结论

- Direct 请求链 `v3_direct_core.rs:120` 起共 **37 步**，**仅 2 步经 Operator**（`resolve_target` @ `:187`、`plan_execution` @ `:272`），其余 35 步**全部裸调**（codec trait method 或内联）。
- **不存在独立的「Hosted 请求/响应 runtime」**。「hosted」在本仓专指 **provider 原生 hosted web_search 工具声明**（`{"type":"web_search"}` 等）的处理面，内联在 Direct 请求投影 hook（`hooks.rs:882-916`）与 outbound 标准投影（`request_outbound_format.rs:166-169`）两处。
- 上游基线所称「`inverse_project_client_response` hosted path pending REQ02」指的是**该算子在响应含 hosted 工具项时的投影分支**（`v3-verification-map.yml:4613`），并非独立请求 runtime。

### 2.2 候选总表

| 编号 | 候选算子 | 关键实现位置 | 重复度 | 优先级 |
| --- | --- | --- | --- | --- |
| REQ-GAP-01 | `recover_direct_post_selection_build_failure` | `v3_direct_core.rs:486-612`；`kernel.rs:653-760` | **2 份同名宏**（128/108 行），`diff` 仅 10 处差异，9 处为纯名字替换；调用 5+4 次 | **P0** |
| REQ-GAP-02 | `construct_transport_handoff_scope` | `v3_direct_protocol_codec.rs:264`；`v3_direct_anthropic_codec.rs:147`；`v3_direct_gemini_codec.rs:261`；`kernel.rs:797` | **3 份 trait impl 逐字相同**（28 行 ×3 = 84 行）+ 1 份内联同构 | **P0** |
| REQ-GAP-03 **已收口**（2026-12-04 HEAD） | `prepare_direct_request_governance`（tool-thinking + request-key hook） | `operation_runner/provider_request.rs:348` 定义；`hooks.rs:379`、`kernel/v3_direct_protocol_codec.rs:300`、`kernel/v3_direct_gemini_codec.rs:226` 三处生产调用 | tool-thinking 主体 2 份近似 + request-key hook 调用点 4 处 | P1 |
| REQ-GAP-04 | `project_hosted_web_search_declaration` | `hooks.rs:882-909`；`hooks.rs:563-570`；`request_outbound_format.rs:166-169` | hosted 判别 + 投影 3 处内联 | P1 |
| REQ-GAP-05 | `transport_auth_and_handoff_binding` | `v3_direct_core.rs:661-690`；`relay_runtime_core.rs:1449-1462/1465-1493`；`responses_relay_runtime_inner.rs:696-716` | 「auth-kind → handoff-scope」3 条链各写 1 份 | P1 |
| REQ-GAP-06 | `handle_provider_request_stage_failure` | `relay_runtime_core.rs:1382-1406`（5 次）；`responses_relay_runtime_inner.rs:614-644`（7 次） | 12 个调用点共享同语义宏（骨架版 25 行 + Responses 版 31 行） | P1 |
| REQ-GAP-07 **已并入** `normalize_request_losslessly` 图节点（`request_ingress.rs:51` / `:180` 两个入口算子），不再独立立项 | `validate_client_request_ingress` | `relay_runtime_core.rs:1093`（唯一调用）；3 个协议 impl | **Direct 链 0 调用**（grep kernel/ 零命中） | P2 |
| REQ-GAP-08 | `classify_hosted_search_declaration` | 单一真源 `nodes.rs:640-651`；重复字面量 6 处（含 `request_outbound_builtin_tool_projection.rs:25/46/306/332` 4 处） | **`is_v3_web_search_standard_declaration` 存在但其余 5 处未复用** | P2 |
| REQ-GAP-09 | `retire_responses_continuation` | `direct_runtime_helpers.rs:1-14`；`responses_relay_runtime_inner.rs:199-208`；`direct_protocol_plan.rs:65-75`；`websocket.rs:210-219`；`nodes.rs:273-283` | 同文案 3 处硬编码 + 判定 4 处 | P2 |
| REQ-GAP-10 | `pair_tool_call_history` | `responses_openai_codec.rs:45+526-585`；`responses_to_anthropic.rs:184-278`；`anthropic_codec.rs:941-1186` | **3 套独立配对实现**，数据结构各不同（`Vec`/`Vec<Value>`/`BTreeMap+HashSet`），**行为不一致**（anthropic 报错、另两套静默补位） | P3 |
| REQ-GAP-11 | `wrap_codec_payload_stage` | `openai_chat_codec.rs:22-38`（4 实例）；`gemini_codec.rs:123-140`（4 实例）；`anthropic_codec.rs:87/93/99/105 + impl :1352-1394` | 2 份宏逐字相同；anthropic 手写 4 份 struct+impl ≈ 76 行 | P3（**应改为共享宏，不做运行期算子**） |

### 2.3 Direct 链 37 步序列（Q1 摘要）

| # | 步骤 | 行号 | 经 Operator？ |
| --- | --- | --- | --- |
| 2 | **标准化**（codec 内联） | `v3_direct_core.rs:150` `C::build_standardized(raw)` | 假 |
| 8 | **resolve target** | `:187` `run_v3_resolve_target_operator(..)` | **真** |
| 11 | **plan execution**（每轮循环） | `:272` `await_v3_plan_execution_with_deadline(..)` | **真** |
| 19 | 发送前治理（tool-thinking） | `:452` `C::prepare_before_send(..)` | 假 |
| 20 | route policy 构建 | `:471` `C::run_route(selected, &standardized)` | 假 |
| 23 | **wire 投影** | `:613` `C::run_request_projection(..)` | 假 |
| 26 | **transport request 构建** | `:644` `C::run_provider_transport(wire)` | 假 |
| 28 | auth kind 绑定 | `:661` `bind_v3_selected_business_auth_kind(..)` | 假 |
| 29-30 | handoff scope 构建 + 挂载 | `:675`/`:684` `with_handoff_scope` | 假 |
| 35 | 发送 | `:737` `tokio::time::timeout(.., send_with_recovery(..))` | 假 |

`grep -rn "ProviderRequestStage" v3/crates/*/src/kernel/` → **0 命中**，Direct 完全不经过 `ProviderRequestStage` 节点执行通道。

### 2.4 Q2 重复模式（Direct vs Responses-Direct 骨架）

`diff <(sed -n '486,613p' v3_direct_core.rs) <(sed -n '653,760p' kernel.rs)` 实测 **10 处差异，9 处为纯名字替换**（`hook_registry`↔`register_responses_direct_hooks`、`C::policy_target(&policy)`↔`&policy.target`、`C::ENTRY_PROTOCOL`↔`"responses"` 等），**唯一真实逻辑差异**：`v3_direct_core.rs:538-552` 多一段 `C::release_after_error(..)`（codec 版有协议控制面释放，Responses 版无）。

---

## 三、领域 2：SSE 响应链 5 节点（8 个候选）

> 证据分片：`docs/audits/fragments/2026-12-02-operator-gaps-sse.md`（493 行）。

### 3.1 对基线报告的关键修订

| 基线说法 | 复核判定 |
| --- | --- |
| 「SSE 响应链 0/5 算子调用」 | **成立**（SSE 路径上无任何 `impl Operator`；`grep -rn "SseOperator"` 0 命中已复核） |
| 「SSE 完全游离于算子体系外」 | **过强**。Relay SSE 每帧都会跑 `run_v3_relay_response_json_graph`（`relay_runtime_core.rs:787`），JSON 语义图被当成帧投影器**逐帧误用**；真正问题不是「没算子」而是「用了错的图」 |
| 「`project_sse` 三协议各写一遍」 | **不精确**。`project_sse` 是 `V3RelayProtocolCodec` trait method，4 个实现签名一致：gemini `:364`（streaming，58 行）、openai_chat `:1372`（streaming，67 行）、anthropic `:698`（**直接返 Err，走 buffered closeout**）、`relay_runtime_core.rs:888`（trait 声明）。Responses 入口根本没有 codec（走专用 `responses_relay_runtime_inner.rs`） |

### 3.2 5 节点 × SSE 路径覆盖矩阵

| # | 图节点 | SSE 等价处理 | 经 Operator？ | 缺口性质 |
| --- | --- | --- | --- | --- |
| 1 | `adjust_provider_private_response` | Relay：经整图间接执行；Direct：`direct_sse_consumers.rs:294` `apply_direct_provider_response_compat_value` | Relay 是（整图内）；**Direct 否（裸函数）** | 双实现 + Relay 是 per-frame 重复执行 |
| 2 | `normalize_provider_response` | `sse_trees`（类型化 reducer）+ `provider_sse_json_codec.rs:219-273` `classify_v3_provider_sse_json_data` | Relay 间接是；**Direct 否** | SSE 归一两套并行实现，都在 Operator 之外 |
| 3 | `govern_chat_response` | `relay_runtime_core.rs:2529-2549` `govern_complete_chat_sse`，**仅 Chat 入口触发**；实现 `resp_chat_process_complete_chat_sse.rs:86`（681 行） | **否**（是 hook 方法） | 4 协议不对称（Chat 有、Gemini/Anthropic/Responses 无） |
| 4 | `inverse_project_client_response` | 走 per-frame 复用 JSON 投影（`project_sse_event_payload`） | **否**（帧切分与协议语义投影在算子之外） | 语义投影与帧构造被迫耦合 |
| 5 | `frame_committed_client_response` | `execute_v3_operation_runner_response_frame_committed_client_sse` 函数体直通，但已经由 `ResponseStage::Frame.run` 接入 `frame_committed_client_response` 图节点（Responses 协议生产接入 1 处 `responses_relay_runtime.rs:1016`）；Anthropic / OpenAI Chat / Gemini 三协议帧投影仍未算子化（B1 阻断缺口保持） | **否**（SSE 变体函数体直通） | **最刺眼**：算子名存在、SSE 变体函数存在、Responses 已接入但其余三协议仍手写 |

### 3.3 候选总表

| 编号 | 候选算子 | 关键实现位置 | 重复度 | 优先级 |
| --- | --- | --- | --- | --- |
| SSE-GAP-01 | `frame_committed_client_stream` | `execute_v3_operation_runner_response_frame_committed_client_sse` 函数体直通，但已经由 `ResponseStage::Frame.run` 接入 `frame_committed_client_response` 图节点（Responses 协议生产接入 1 处 `responses_relay_runtime.rs:1016`）；Anthropic / OpenAI Chat / Gemini 三协议帧投影仍未算子化（B1 阻断缺口保持） + **10 处手写客户端帧封装**（`responses_relay_runtime.rs:1084`、`gemini_relay_runtime.rs:970`、`openai_chat_relay_runtime.rs:878/1090`、`openai_chat_relay_runtime_sse.rs:155/243/268/389/459`、`relay_runtime_shared.rs:1615`、`anthropic_relay_runtime_helpers.rs:105-125`、`direct_runtime_helpers_stream.rs:363`、`sse_object_pipeline.rs:154-206`） | **~125 行**去重 + 消灭三协议手写帧投影的分散实现 | **P0** |
| SSE-GAP-02 | `collect_committed_client_stream` | `direct_runtime_helpers_stream.rs:246-410`；`relay_runtime_core.rs:2418-2665`；`relay_runtime_core.rs:1874-1985`（Anthropic buffered）；`responses_relay_runtime.rs:1085-1102` | **4 处**「读 provider SSE → 判定 terminal → 写 builder → seal」，约 **400 行**去重 | **P0** |
| SSE-GAP-03 | `govern_complete_chat_stream` | `relay_runtime_core.rs:2529-2549`（触发点，仅 Chat）+ `resp_chat_process_complete_chat_sse.rs:86`（681 行实现） | **0 处重复，但 4 协议不对称（1/4 覆盖）** | P1 |
| SSE-GAP-04 | `reduce_provider_stream_event`（框架）+ `classify_provider_stream_frame` | 三棵 sse_tree 共 **8 个同构阶段 × 3 份实现 = 24 处重复**（metadata/classify/reducer/text-delta/tool-call/terminal/usage/extensions/normalized-output） | **~450 行**去重（含 usage 归一三写、terminal 判定三写、extensions 透传三写） | P2 |
| SSE-GAP-05 | `project_provider_stream_to_client_stream` | **6 份手写 `stream::unfold` 状态机**：`gemini_relay_runtime.rs:781/832`；`openai_chat_relay_runtime.rs:580/634`；`openai_chat_relay_runtime.rs:894`；`openai_chat_relay_runtime_sse.rs:37`；`openai_chat_relay_runtime_sse.rs:312`；`relay_runtime_shared.rs:1333/1348` | **~800-1000 行**去重（**本审计最大单笔**） | P1 |
| SSE-GAP-06 | `rewrite_provider_frame_object`（提升 `SseObjectConsumer`） | `sse_object_pipeline.rs:150-206` + `sse_trees/stream_transducer.rs:16-196` | Direct 已有雏形，**Relay 三协议 codec 完全不用它**（`grep SseStreamTransducer` 在 gemini/anthropic/openai_chat codec 下 0 命中） | P1 |
| SSE-GAP-07 | `govern_provider_stream_frame` | `direct_sse_consumers.rs:230-316`（Direct 6 段顺序编排）vs `openai_chat_relay_runtime.rs:840-856`（Relay 顺序） | **靠注释对齐而非结构对齐**（`direct_sse_consumers.rs:280-292` 自认） | P2 |
| SSE-GAP-08 **与 SSE-GAP-01 解耦** | `classify_stream_terminal` | `provider_responses_event_classification.rs:78-84`；`responses_sse_tree.rs:748-753`；`openai_chat_relay_runtime.rs:771-780`；`stream_transducer.rs:129-148` | **4 处**终端事件名判定各自维护一份 | P2 |

> **SSE-GAP-08 解耦脚注（2026-12-04）**：本候选与 SSE-GAP-01 **解耦**——`frame_committed_client_response` 图节点接入不影响 4 处 terminal 谓词归一；即使 B1 全部修复，SSE-GAP-08 仍需独立实施。

### 3.4 10 节点登记真伪判定（`responses-sse-client-frame-commit.graph.json`）

| 节点 | 声明 operator | 判定 | 证据 |
| --- | --- | --- | --- |
| `collect_provider_attempt_frames` | `routecodex.v3.runtime.collect_direct_sse_attempt_after_terminal_with_hooks` | **伪装登记（裸函数路径）** | `grep -rn` **仅在 graph.json:14 命中**（Rust 0 处）；真实函数 `direct_runtime_helpers_stream.rs:246` 无 `impl Operator` |
| `seal_accepted_output` | `routecodex.v3.runtime.V3CommittedClientSseBuilder::seal_after_validated_terminal` | **伪装登记（固有方法路径）** | 同上；真实方法 `execution_control.rs:1140` 是 `impl V3CommittedClientSseBuilder` 固有方法 |
| `error_err01..err05_*`（5 个） | `routecodex.v3.error.err0X_*` | **半真**：名字在 `OPERATOR_NAMES`（`precompiled.rs:23-27`），但实现是裸 `pub(crate) fn`，**无 `impl Operator`** | `grep "impl.*Operator for" err0X_*.rs` = 0 |
| `record_client_disconnect` | `routecodex.v3.server.V3ClientDisconnectSlot::record_disconnect` | **伪装登记（私有方法）** | 真实方法 `client_sse_transport.rs:103` 是 `pub(crate) fn`，**入参 `&self` 不是 `Value`**，物理上无法当 `Operator::execute` |
| `abort_owned_runtime_task` | `routecodex.v3.server.V3ClientSseChannelStream::drop` | **伪装登记（`Drop` impl）** | 真实 `impl Drop` 在 `client_sse_transport.rs:446-469`；`Drop` 是编译器钩子，**不是可绑定的执行单元** |
| `settle_attempt_disposition` | `routecodex.v3.runtime.V3AttemptReservation::drop` | **伪装登记（`Drop` impl）** | 真实 `impl Drop` 在 `execution_control.rs:796-800`；**RAII 释放，无输入无输出** |

**统计**：真算子 0 个；「半真」5 个（名字在注册表、实现是裸函数）；「完全伪装」5 个（裸函数路径 / 私有方法 / `Drop`）。

**更关键的第二个判定：该图从未被编译执行。**
```bash
grep -rn "responses-sse-client-frame-commit\|v3.responses_sse_client_frame_commit" v3/ --include=*.rs
# 0 命中 —— 没有任何 include_str! 引用该图
```
对比 Response 图有明确绑定（`precompiled.rs:11-13` `include_str!`）。**这是「登记即完成」的假绿。**

---

## 四、领域 3：横切关注点（**12 个候选**，本节保留 4 张核心卡片 + 指向横切 worker 片段）

> **2026-12-04 更新**：横切关注点已由独立 worker（task-48c4b111）完成只读审计并落盘证据分片
> `docs/audits/fragments/2026-12-02-operator-gaps-crosscutting.md`（930 行）。
> 片段在本节 4 个候选之外，另提出 **8 个候选**：XCUT-GAP-05（Request ID 分配样板）、XCUT-GAP-06（Provider action gate 状态机算子化）、XCUT-GAP-07（Provider probe lifecycle 调度器）、XCUT-GAP-08（Active-key 队列选择算子，已登记未实现）、XCUT-GAP-09（Provider secret 解析的 provider-type dispatch）、XCUT-GAP-10（endpoint_trace handoff 合并 2 写）、XCUT-GAP-11（Console entry-protocol label 合并，已并入 XCUT-GAP-01）、XCUT-GAP-12（Provider usage persistence/closeout/query 算子化，3 张图 14 节点已登记未实现）；另给出 **5 条反向结论** XCUT-NA-01…05（见 §八）。
>
> 片段对基线报告做了 **3 处更正**：
> 1. **协议检测是 4 处字面独立实现，不是 6 处**：`config/types.rs:1018/1178` 权威实现 + `console/impl_bulk.rs:1663` + `runtime/diagnostics.rs:575` + `virtual-router/lib.rs:741`。`nodes.rs:342` 与 `direct_protocol_plan.rs:102` 是 anthropic/responses 二分内联，非完整协议检测；`request_identity.rs:55` 是 request_id 格式化，**对 Gemini 路径误判为 `"openai-chat"`**（主报告 §4.2 XCUT-GAP-01 所述的「6 处」应按此口径修正为「**4 处独立 + 2 处二分内联 + 1 处误判**」，去重收益从 ~55 行修正为 **~51 行**）。
> 2. **`provider_action_gate.rs` 不是 0 消费者**：`V3ProviderFailureRuntimeHealth.action_gate`（`provider_failure_runtime_policy.rs:1129`）→ `record_provider_success` / `record_failure_with_minimum_delay`（`provider_failure_runtime_policy_health.rs:802/854`）→ 生产调用链 `gemini_relay_runtime.rs:819` 与 `openai_chat_relay_runtime.rs:621`（SSE post-commit 失败路径）。主报告原稿判定「0 消费者」错误。
> 3. **`provider_cooldown_rescue.rs` 全文 `#[cfg(test)]`**（`:7` 与 `:14` 两个 `cfg(test)` 块包裹整个文件），无生产路径；`include!("provider_cooldown_rescue.rs")` 由 `provider_failure_runtime_policy.rs:2516` 仅在测试编译期引入。
>
> 片段 §C.0.3 另留证一处与基线报告的张力：**`err01..err06` 均 0 命中 `impl Operator | pipeline_runtime`**，且 `precompiled.rs` 仅有 `run_precompiled_request_graph`（`:620`）与 `run_precompiled_response_graph`（`:779`）两个整图入口，**无 `run_precompiled_error_graph`**。本审计不越界重审错误链，仅按片段口径记录此复核提示（详见片段 §C.0.3）。

> 本节为主控独立取证，未依赖 worker 片段。

### 4.1 现状总览

| 关注点 | 实现位置 | 是否算子化 | 重复度 |
| --- | --- | --- | --- |
| **协议检测**（endpoint → entry_protocol） | **6 处独立实现**（见 XCUT-GAP-01） | **否** | **高（6 处）** |
| **entry_protocol → wire_protocol 归一** | `nodes.rs:786` `entry_protocol_wire_protocol` 24 行 | 否（裸 fn） | 单点 |
| **认证 resolve**（API key + OAuth 刷新） | `provider_auth.rs:57/77`；`transport.rs:150/171` | 否（裸 async fn） | 单点（形态已达标） |
| **速率/容量到期判定**（`cooldown_until_ms` 比对） | `provider_cooldown_rescue.rs` + `provider_probe_lifecycle.rs` + `provider_precool_hold.rs` | 否 | 3 文件共享同一判定切面 |
| **追踪 / request_id entry 标签** | `request_identity.rs:55` `format_v3_request_id_entry` 10 行 | 否 | 折入 XCUT-GAP-01 |

### 4.2 候选卡片

#### XCUT-GAP-01：`classify_entry_protocol`（**P1**）

- **当前实现路径**（**6 处独立实现，行为不一致**）
  - `v3/crates/routecodex-v3-runtime/src/diagnostics.rs:575` `fn entry_protocol_from_endpoint` 19 行（含 Gemini 三动作后缀判定）
  - `v3/crates/routecodex-v3-virtual-router/src/lib.rs:742` `fn protocol_from_endpoint` 21 行（含 Gemini + 兜底 `trim_matches('/').replace('/', "_")`）
  - `v3/crates/routecodex-v3-runtime/src/nodes.rs:342` `build_v3_router_request_facts_from_v3_req_04` 内联 4 行（**仅二分 anthropic / responses，无 Gemini / OpenAI Chat**）
  - `v3/crates/routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs:102` 内联 4 行（**仅二分 anthropic / responses**）
  - `v3/crates/routecodex-v3-server/src/console/impl_bulk.rs:1663` `format_v3_console_entry_protocol_label` 12 行（含 Gemini 三动作 case）
  - `v3/crates/routecodex-v3-server/src/request_identity.rs:55` `format_v3_request_id_entry` 10 行（**对 Gemini 路径误判为 `"openai-chat"`**）
  - 反方向：`v3/crates/routecodex-v3-config/src/entry_protocol_validation.rs:5` `endpoint_patterns` 12 行（protocol → patterns，方向相反）
- **重复证据**
  ```bash
  grep -rn 'starts_with("/v1/messages")\|starts_with("/v1/chat/completions")\|starts_with("/v1beta/models/")' \
    v3/crates --include="*.rs" | grep -v tests
  # diagnostics.rs:576 / :578 / :580
  # nodes.rs:342
  # direct_protocol_plan.rs:102
  # virtual-router/src/lib.rs:743
  # server/src/lib.rs:1887
  ```
- **建议算子名称**：`routecodex.v3.operation.classify_entry_protocol`
- **算子边界**
  - 输入：`endpoint: &str`（`&str` 路径）
  - 输出：`V3HubEntryProtocol`（已存在的 enum，`anthropic_relay_hooks.rs:35/53` 已有消费者）
  - 副作用：**无 IO、不写 resource**（纯谓词）
- **算子化收益**
  - 去重行数：`19 + 21 + 4 + 4 + 12 + 10 = 70` 行 → 1 个算子 + 调用点，**净减 ~55 行**；更重要的收益是**消除 `request_identity.rs:55` 对 Gemini 路径的误判**（当前 gemini endpoint 会掉进 `else { "openai-chat" }` 分支）
  - 可测试性：**最高**。纯函数，可穷举 4 协议 × 3 Gemini 动作 × 2 别名 = 20+ 用例
  - 可组合性：作为 `capture_client_json` / `normalize_request_losslessly`（图节点 1/2）的**前置子步骤**，或独立成「入口分类」算子
- **实施风险**：**中**。`nodes.rs:342` 与 `direct_protocol_plan.rs:102` 当前只识别 anthropic / responses 二分，若升级为四协议算子，可能改变现有路由行为。需先证明 Responses Direct 入口（`/v1/responses`）不会因走新算子被错标成 Gemini / OpenAI Chat。**`request_identity.rs` 对 Gemini 的误判是修复机会，但也可能破坏既有 request_id 格式断言测试**。

#### XCUT-GAP-02：`normalize_entry_protocol_alias`（**P3**）

- **当前实现路径**：`v3/crates/routecodex-v3-runtime/src/nodes.rs:786` `entry_protocol_wire_protocol` 24 行（`"responses" | "openai_responses" | "openai-responses"` → `V3HubProviderWireProtocol::Responses` 等 4 协议 × 3 别名）
- **建议算子名称**：`routecodex.v3.operation.normalize_entry_protocol_alias`
- **算子边界**：输入 `&str`，输出 `Result<V3HubProviderWireProtocol, V3Error01SourceRaised>`；无副作用
- **收益**：**净减 0 行**（单点）；价值在于与 XCUT-GAP-01 配套成「入口分类族」。**P3**，建议跟随 XCUT-GAP-01 一起做
- **实施风险**：低。唯一调用者 `nodes.rs:807`（`match entry_protocol.trim()` 的入口）

#### XCUT-GAP-03：`resolve_provider_auth_with_refresh`（**P2**）

- **当前实现路径**
  - `v3/crates/routecodex-v3-provider-responses/src/provider_auth.rs:57` `resolve_provider_auth`（20 行 wrapper）+ `:77` `resolve_provider_auth_with_client`（核心 ~90 行，4 分支 `Environment`/`TokenFile`/`SecretFile`/`OAuth`）
  - `v3/crates/routecodex-v3-provider-responses/src/transport.rs:150` `V3ProviderRequest::resolve_auth`（15 行 wrapper）+ `:171` `refresh_oauth_after_unauthorized`（**显式状态机语义**：「once-per-episode + business-commit guards」由调用方持有）
  - 状态转换：`unresolved → resolved` →（HTTP 401）→ `refresh_oauth_with_client` → `resolved(generation+1)` 或 `None`（不可刷新）
- **建议算子名称**：`routecodex.v3.operation.resolve_provider_auth_with_refresh`
- **算子边界**
  - 输入：`V3ProviderAuthHandle` + `request_budget: Option<Duration>` + `cancellation: Option<V3ProviderCancellation>` + `rejected_generation: Option<V3OAuthCredentialGeneration>`
  - 输出：`Result<V3ResolvedProviderAuth, V3ProviderError>`
  - 副作用：**有 IO**（env 读取 / token 文件读取 / HTTP OAuth refresh）；**写 resource**：语义上写 `v3.provider.auth_state`
  - **Whole**（一次性解析；流式语义无关）
- **收益**：**净减 ~20 行**（wrapper 合并）；主要收益是**可测试性**（现在测试需要起 reqwest，抽算子后可注入 `V3OAuthRefreshClient` 假实现——该 trait 已存在，`:77` 已参数化，**形态已达标，未登记**）
- **实施风险**：**中**。涉及 secret 处理信任边界；`refresh_oauth_after_unauthorized` 的「once-per-episode」guard 由调用方持有，抽算子时**必须保留 guard 在算子外**，否则会破坏 401 重试语义

#### XCUT-GAP-04：`evaluate_provider_capacity_window`（**P2**）

- **当前实现路径**（3 文件共享同一判定切面：**传入 `now_ms: u64`，与 `cooldown_until_ms` 比对**）
  - `v3/crates/routecodex-v3-runtime/src/provider_cooldown_rescue.rs:20/37/59/141/143`（146 行）
  - `v3/crates/routecodex-v3-runtime/src/provider_probe_lifecycle.rs:120/128/148/270/407/417/448`（478 行）
  - `v3/crates/routecodex-v3-runtime/src/provider_precool_hold.rs:10/28/50/59/91/105/108/120/125/133/137`（140 行）
  - 共享状态字段：`V3ProviderFailureRuntimeHealth`（`cooldown_until_ms: Option<u64>`、`observation_now_ms(..)` 方法）
- **建议算子名称**：`routecodex.v3.operation.evaluate_provider_capacity_window`（族；含 `probe_due` / `cooldown_expired` / `precool_hold_active` 三个子谓词）
- **算子边界**
  - 输入：`V3ProviderFailureRuntimeHealth` + `now_ms: u64` + `candidate: V3TargetCandidate`
  - 输出：`V3CapacityWindow { state: Expired|Active|ProbeDue, remaining_ms: u64 }`
  - 副作用：**无 IO**；读 `v3.provider.health_state`
  - **Whole**（单次判定）
- **收益**：**净减 ~50 行**（3 文件各 15-20 行的「`record.cooldown_until_ms` 与 `now_ms` 比对 + 状态设置」样板归一）；主要收益是**把「到期判定」这一隐式共享状态切成显式谓词**，便于单测覆盖边界（`now_ms == cooldown_until_ms`、`now_ms == cooldown_until_ms - 1`）
- **实施风险**：**中高**。三文件虽共享字段但语义不同：`provider_precool_hold.rs:125` 显式写 `record.state = if record.cooldown_until_ms.is_some() { ... }`，是状态**写入方**；另两文件是状态**读取方**。合并时必须保留「读 vs 写」边界，否则会把副作用藏进谓词里。**建议只抽「读取侧」谓词族，保留写入方在 owner 处**。

---

## 五、领域 4 + 5：工具链 + `kernel/` 状态机（9 个候选 + 6 条 NA）

> 证据分片：`docs/audits/fragments/2026-12-02-operator-gaps-kernel-tools.md`（554 行）。

### 5.1 关键前置更正

- **本仓无 `tools/` crate**。工具链七段管道真实分布：
  1. 语法识别：`tool_markup/parser.rs:587` `scan_tool_markup`（**边界最清晰**，`(&str, &ToolMarkupDeclarations) -> ToolMarkupScan<'a>`，零副作用）
  2. 声明视图：`tool_markup/harvest.rs:47/64` `V3DirectDsmlContext::from_request`
  3. 收割：`tool_markup/harvest.rs:170/215` `normalize` / `normalize_with_protected`
  4. SSE 重写：`tool_markup/sse_rewrite.rs:209` `rewrite_v3_direct_dsml_attempt`
  5. Relay 平行实现：`resp_chat_process_tool_markup.rs:144/225/254/298`
  6. 协议 SSE 树：`hub_v1/sse_trees/{responses,openai_chat,anthropic}_sse_tree.rs` + `stream_transducer.rs`
  7. 跨协议兼容：`shared_custom_tool_function_sse.rs:3/48/60`

- `kernel/` 不是 `kernel.rs` 的子目录子模块，而是**用 `include!` 平铺进同一 `crate::kernel` 模块**（`kernel.rs:78-79`、`1836-1837`），mod 层级为 0。**这直接决定「能否抽算子」的物理边界**——`kernel.rs` 与 `v3_direct_core.rs` 共享所有私有符号，无法通过 `use` 共享。

- `kernel/` 里**只有 4 个 `enum`**（`grep -rn "enum " kernel/*.rs` 全量）：`V3ResponsesDirectRefillSignal`(`direct_state.rs:21`)、`V3ResponsesRelayRefillSignal`(`responses_relay_types.rs:52`)、`V3DirectDebugNodePublication`(`direct_state.rs:67` 2 值静态)、`V3DirectPolicyStepOutcome`(`direct_runtime_helpers.rs:1843`)。**真正的状态复杂度在 6 个隐式状态机**（3 个巨型 attempt loop + 3 个 `stream::unfold` SSE 状态）。

- **Q3 判否**：`direct_request_key_hooks.rs` 的 "key" 是 **system/developer/tools 请求键**（`V3DirectRequestKeyView`），**不是 API key**。`grep active_key` 在该文件 0 命中，与 `server/active_key_control.rs`（API key custody）和 `target/active_keys.rs:122`（`V3ActiveKeySelectionState`）**零交集**。

### 5.2 候选总表

| 编号 | 候选算子 | 关键实现位置 | 重复度 | 优先级 |
| --- | --- | --- | --- | --- |
| KT-GAP-01 | `direct_attempt_lifecycle` | `kernel.rs:324`（循环体 1512 行）↔ `v3_direct_core.rs:251`（1633 行） | **difflib 等价行 875/1512，ratio 0.558，≥3 行块 794 行**，最长公共块 32 行(`kernel.rs:1599`↔`v3_direct_core.rs:1482`) | **P0** |
| KT-GAP-02 | `refill_signal` | `direct_state.rs:21` `V3ResponsesDirectRefillSignal` ↔ `responses_relay_types.rs:52` `V3ResponsesRelayRefillSignal` | **逐行同构 41 行**（同 3 个 `const u8`、同 `AtomicU8`、同 `swap(.., AcqRel)`）；Direct 注释自认「Mirrors the Relay refill signal」(`direct_state.rs:6-8`) | P1（**风险最低、收益确定性最高**） |
| KT-GAP-03 | `sse_observation_unfold` | `direct_runtime_helpers_stream.rs:39/55`；`shared_parts/sse_observation.rs:128/140`；`relay_runtime_shared.rs:1341/1348` | 3 处 `stream::unfold` + `done: bool` + `SseIncrementalDecoder` 同构骨架 | P2 |
| KT-GAP-04 | `build_tool_declaration_view` | `harvest.rs:64` `from_request` ↔ `resp_chat_process_03_governed.rs:1116` `V3HubRelaySerializedToolContext::from_registry` | registry 遍历 + `ambiguous` 去歧义循环 2 写（差异：keys 链顺序 `actual_wire_name` 优先 vs `leaf_name` 优先） | P1 |
| KT-GAP-05 | `harvest_tool_envelopes` | `harvest.rs:170/215` ↔ `resp_chat_process_tool_markup.rs:144/225/254/298` | `fresh_id` 2 写(`:128`/`:5`)；`flush_message` 2 写(`:354`/`:66`)；`known_part` 2 写(`:318`/`:39`)；**行为不一致**：Relay `message()` 允许 `output_index`(`:103`)，Direct `known_message_item` 不允许(`:313`) | P1 |
| KT-GAP-06 | `project_provider_tools`（族） | `request_outbound_mcp_names.rs`(190 行)；`request_outbound_tool_id.rs`(45 行)；`request_outbound_builtin_tool_projection.rs`(733 行) | **无逐行重复**（`provider_function_name` 唯一实现 `mcp_names.rs:5` 已被 3 协议复用）；收益在**可测试性**（把「allowlist 缺失只 warn 不阻断」锁成单黑盒断言） | P3 |
| KT-GAP-07 | `apply_request_key_edits` | `direct_request_key_hooks.rs:170/183/391` + 4 协议分支(`:193-590`，15 个私有 fn)；调用点 `hooks.rs:595/920`、`v3_direct_anthropic_codec.rs:284`、`v3_direct_gemini_codec.rs:342` | 协议内 4 分支 × 2 次（`parse` + `apply`）；表驱动可去重 **~90 行** | P2 |
| KT-GAP-08 | `split_sse_frames` | 规范实现 `routecodex-v3-sse/src/frame_splitter.rs:13/17-21`（含 `sse_frame_json_is_closed`）vs 重复实现 `shared_custom_tool_function_sse.rs:21/26-29`（**缺 JSON 闭合判定**） | 2 写 13 行；**正确性收益 > 行数收益**（不闭合 JSON 遇空行会被误判完整帧） | P2 |
| KT-GAP-09 | `is_opaque_tool_text` | `shared_direct_thinking_compat.rs:33`；`resp_chat_process_tool_markup.rs:346/373/432` | 4 处同守卫（`scan_tool_markup(text, &ToolMarkupDeclarations::default()).opaque_invocation`） | P3（跟随 KT-GAP-05） |

### 5.3 「明确不该抽算子」的反向结论（同等价值）

| 编号 | 对象 | 为什么不该抽 |
| --- | --- | --- |
| **NA-01** | `kernel/direct_execution_control.rs:3` `resolve_v3_direct_request_execution_control` | 13 行文件 / 3 行主体 / 1 处调用（`kernel.rs:150`）。抽算子只增加间接层 |
| **NA-02** | `kernel/direct_runtime_timing.rs:3` `finish_v3_direct_runtime_timing` | 32 行文件 / 5 语句 / 1 处调用（`kernel.rs:1757`）。已是纯函数 + typed error |
| **NA-03** | `kernel/default_transport.rs`（42 行） | 含 2 个 `OnceLock` accessor；**单例状态与 Operator 的 Whole/Streaming 纯函数契约冲突**，抽了只会把全局态藏进算子内部 |
| **NA-04** | `kernel/direct_client_sse_collapse.rs:12` `collapse_direct_client_sse_to_json` | 261 行 / **1 处生产调用**（`v3_direct_core.rs:1591`），其余 6 处均为 `#[cfg(test)]`。无组合价值 |
| **NA-05** | `hub_v1/operators/outbound_format/request_outbound_tool_id.rs:5` `compact_tool_id` | **已是理想算子形态**（`(&str, &str) -> String`，零副作用），但**仅 1 个调用点**（`request_outbound_responses_items.rs:7`）。它是「已正确切的边界」，不是缺口 |
| **NA-06** | Relay attempt 循环 `relay_runtime_core.rs:1250` ↔ Direct 循环 `kernel.rs:324` | difflib **ratio 0.119**，最长公共块 8 行。强行合并会造出「承载两套语义的巨型算子」 |

---

## 六、graph.json 登记真伪判定（跨 9 张非主图）

| 图 | 节点数 | 真算子命中 | 伪装 / 缺失 | 判定 |
| --- | --- | --- | --- | --- |
| `provider-cooldown-recovery.graph.json` | 9 | 0 | 9（全 `routecodex.v3.provider.*_business_recovery_*`） | **仅声明，无 Rust 实现**（`grep` 全部 0 命中） |
| `provider-listener-health.graph.json` | 3 | 0 | 3 | **仅声明** |
| `provider-multi-interface-wiring.graph.json` | 7 | 0 | 7（`routecodex.v3.config.*` / `routecodex.v3.target.*`） | **仅声明**（config 02→05 有内联函数但**未注册为该 operator 名**） |
| `responses-namespace-shell-roundtrip.graph.json` | 13 | 1 命名漂移 | 11 个 0 命中 + 1 名字碰撞 | **设计契约，无实现**：`routecodex.v3.inbound.normalize_request_losslessly` **命名漂移**（实现在 `routecodex.v3.operation.` 前缀）；`write_client_frame` **名字碰撞**（实现在 `routecodex-v3-hooks/src/appserver.rs:731/745/768/820` websocket 帧，与 server writer 语义无关） |
| `responses-sse-client-frame-commit.graph.json` | 10 | 0 | 5 半真（err01-05）+ 5 完全伪装（裸函数/私有方法/`Drop`） | **从未编译执行**（`grep include_str!` 0 命中） |
| `v3.provider_usage_persistence.graph.json` | 4 | 0 | 4（全 `routecodex.v3.observability.*`） | **仅声明** |
| `v3.provider_usage_persistence_closeout.graph.json` | 6 | 0 | 6 | **仅声明** |
| `v3.provider_usage_query.graph.json` | 4 | 0 | 4（全 `routecodex.v3.admin.*`） | **仅声明** |
| `dsh-responses-function-call-terminal.graph.json` | 3 | 2 | 1 | **中段断裂**：`govern_chat_response` ✓、`frame_committed_client_response` ✓、**`project_completed_function_call_response@2` 0 命中**，且**不在 `precompiled.rs:20-42` 的 `OPERATOR_NAMES` 白名单内** |

**总量**：68 节点中，**真算子命中 2 个 + 命名漂移 1 个 = 3 个**（4.4%）；**伪装 / 缺失 65 个**（95.6%）。

### 6.1 治理口径差异（「绿灯掩盖缺口」的机制性原因）

```bash
$ sed -n '57,60p' scripts/architecture/verify-v3-dagpipe-governance.mjs
  const result = spawnSync('dagpipe', ['graph', 'validate', graph], ...);
  if (result.error || result.status !== 0) fail(...);
  console.log(`[v3-dagpipe] VALID ${entry.id}: ${entry.graph}`);
```
治理脚本只做 **`dagpipe graph validate`**（纯静态拓扑校验：单源单汇、无环、arc 对齐），**不校验 operator 名是否可执行**。

```bash
$ node scripts/architecture/verify-v3-dagpipe-governance.mjs
[v3-dagpipe] governance checked; 12 static graphs registered (4 modules, 8 extensions)   # 全部 VALID
$ sed -n '20,42p' v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
# OPERATOR_NAMES 20 项白名单只覆盖 request/response/error 三张主图，不含任何 extension 图算子
```

**结构性根因**：`OPERATOR_NAMES` 白名单**不覆盖** 9 张 extension 图，因此**「20/20 已注册」不覆盖本审计的 9 张图**——这正是 §六 出现大量 0 命中的结构性原因。

---

## 七、汇总：优先级 × 收益矩阵

| 优先级 | 数量 | 累计去重（估） | 代表候选 |
| --- | --- | --- | --- |
| **P0** | 5 | **~1300 行** | REQ-GAP-01（宏合并 ~105 行）· REQ-GAP-02（handoff scope ~76-90 行）· SSE-GAP-01（三协议帧投影未算子化，~125 行）· SSE-GAP-02（collect 4 写 ~400 行）· KT-GAP-01（Direct 双循环 ~755 行） |
| **P1** | 11 | **~1250 行** | SSE-GAP-05（unfold 6 写 **~800-1000 行**，最大单笔）· KT-GAP-02/04/05（工具链三写）· REQ-GAP-03/04/05/06 · SSE-GAP-03/06 · XCUT-GAP-01（协议检测 6 处） |
| **P2** | 12 | **~950 行** | SSE-GAP-04（sse_tree 8 阶段 24 处）· KT-GAP-03/07/08（含**正确性漏洞修复**）· REQ-GAP-07/08/09 · SSE-GAP-07/08 · XCUT-GAP-03/04 |
| **P3** | 4 | **~100 行** | REQ-GAP-10/11（**REQ-GAP-11 建议改为共享宏而非算子**）· KT-GAP-06/09 · XCUT-GAP-02 |
| **合计** | **32** | **~3600 行**（高信区间 3500-4200） |  |

### 7.1 实施顺序建议（按「风险调整后收益」）

**第 0 步（先决条件）**：合入 `codex/v3-request-operator-integration-20261202`（未合并）。该分支已实现完整 7 算子枚举 + `request_ingress.rs`（+122 行），可同时解锁 REQ-GAP-01/03/05/07/10/11。**合并前门禁**：`cargo check` + `verify:v3-operation-runner-dagpipe` + `verify:v3-dagpipe-governance` + `verify:v3-architecture-ci` + `protocol_mode_lock` + `responses_request_order_contract`。

**第 1 波（零风险纯函数，可立即并行）**：
1. **REQ-GAP-02**（~76-90 行，纯字符串拼装）
2. **KT-GAP-02**（~20 行，refill 信号统一）
3. **KT-GAP-08**（~13 行 + 修复 JSON 闭合漏洞）
4. **XCUT-GAP-01**（~55 行 + 修复 Gemini 误判，需先核对 `request_id` 格式断言）
5. **REQ-GAP-06**（~40 行，Relay 请求阶段失败归一，与未合并分支无冲突）
6. **REQ-GAP-08**（~20 行，hosted 声明单一真源）

**第 2 波（合并分支后）**：
7. **KT-GAP-01**（~755 行，最大单笔）—— 注意保留 `invalid_provider_request_payload` 短路分支
8. **REQ-GAP-01**（~105 行）—— 注意保留 `release_after_error` 唯一真实逻辑差异
9. **REQ-GAP-05**（~75 行）—— 注意保留 Direct / Relay 两条不同错误出口类型
10. REQ-GAP-03 **已收口**（HEAD `7d53a0ed4a`，kernel codec 经 `govern_v3_direct_request` 进入 `RequestStage::Govern`）
11. **REQ-GAP-04**（~15 行，hosted 投影）

**第 3 波（SSE 大工程，建议独立立项）**：
12. **SSE-GAP-01**（三协议帧投影算子化收口，~125 行）
13. **SSE-GAP-02**（collect 4 写骨架化，~400 行）—— **P0 但先做「提取共享骨架，Direct/Relay 各保留一个薄适配」，不要一步合并**
14. **SSE-GAP-05**（unfold 6 写，~800-1000 行，最大单笔）
15. **SSE-GAP-03**（govern 4 协议对称化）
16. **SSE-GAP-04/06/07/08**（sse_tree 骨架化 + `SseObjectConsumer` 提升）

**第 4 波（工具链 + 横切）**：
17. **KT-GAP-04/05**（工具链视图 + 收割统一）
18. **KT-GAP-07**（request key edits 表驱动）
19. **XCUT-GAP-03/04**（认证 / 容量窗口）
20. REQ-GAP-07 已并入图节点；剩余事项仅 validator 诊断化语义消融
21. **REQ-GAP-09**（需先复核「本地生成客户端可见错误」的产品语义）
22. **REQ-GAP-10**（收益最大但风险也最大，需先出三套配对实现的行为矩阵）

---

## 八、反向结论（明确**不该**算子化，避免扩大化）

| 编号 | 对象 | 理由 |
| --- | --- | --- |
| NA-01–NA-06 | 见 §5.3 | 单函数 3 行 / 已是理想形态 / 含 `OnceLock` 单例 / 单生产调用 / 强行合并 ratio 0.119 异构循环 |
| — | `handle_error_before_resp03!`（`responses_relay_runtime_inner.rs:301-310`，20 次调用） | 纯 `Result` 传播糖（`match { Ok(v)=>v, Err(e)=>return Err(e.into()) }`）。做成算子会为每次 `?` 增加一次 DAGPipe 节点调度，**净负收益** |
| — | `payload_wrapper!`（`openai_chat_codec.rs:22` / `gemini_codec.rs:123`） | 编译期类型样板，无业务语义。**应改为共享 `macro_rules!`，不应做成运行期算子**（REQ-GAP-11 是该结论的载体） |
| — | `v3_direct_admit_pinned_target`（`direct_runtime_helpers.rs:15-27`） | 函数体只有 `Ok(selected)` + 注释 "A pinned route is selected once by Router/Target. Sending the request is not a second admission boundary."。**抽成算子会把该合同变成可绕过的一个节点** |
| — | `commit_route_policy_if_present!`（`responses_relay_runtime_inner.rs:176-187`，2 次调用） | 只有 2 个调用点、7 行体，独立成算子收益低；建议**并入 `plan_execution` 节点收尾** |

---

## 九、证据索引

### 9.1 上游分片（4 份）

```
docs/audits/fragments/2026-12-02-operator-gaps-request.md        886 行  (11 候选 + 第十二节独立复核附录)
docs/audits/fragments/2026-12-02-operator-gaps-sse.md            493 行  (8 候选 + 10 节点登记真伪表 + 0 命中复核)
docs/audits/fragments/2026-12-02-operator-gaps-kernel-tools.md   554 行  (9 候选 + 6 NA)
docs/audits/fragments/2026-12-02-operator-gaps-crosscutting.md   930 行  (12 候选 + 5 NA + 3 处对基线的更正)
```

**横切关注点（task-48c4b111）**：已完成，见 `2026-12-02-operator-gaps-crosscutting.md`（930 行）；本报告 §四 的 4 张卡片为该片段的核心子集，另 8 个候选（XCUT-GAP-05…12）与 5 条反向结论 XCUT-NA-01…05 见片段 §B / §E。

### 9.2 工作树（2026-12-04 更新）

```bash
git log --oneline -1
# 7d53a0ed4a Merge pull request #709 from Jasonzhangf/codex/p5-request-operator-closure-20261203
#   （主报告取证时为 38aef46757；此后 request 链 closure 分支已合入 main）
git branch --show-current   # main
git status --porcelain=v1 --untracked-files=all
# ?? docs/audits/2026-12-02-v3-operator-ization-progress-audit.md    (上游基线)
# ?? docs/audits/2026-12-02-operator-ization-gaps-audit.md           (本报告)
# ?? docs/audits/2026-12-04-request-response-operator-closure-audit.md (后续请求/响应链收口审计)
# ?? docs/audits/fragments/*.md                                      (4 份分片)
```

**§7.1 第 0 步状态更新**：原「先决条件 = 合入 `codex/v3-request-operator-integration-20261202`」已于 2026-12-03 由 `7d53a0ed4a` 合入。第 1 波候选（REQ-GAP-02/06/08 + KT-GAP-02/08 + XCUT-GAP-01）不再受分支阻塞，可立即开工；第 2 波候选（REQ-GAP-01/03/04/05 + KT-GAP-01）的解锁条件已满足。

### 9.3 关键可复现命令

```bash
# §二 Direct 步骤序列
grep -n "build_standardized\|run_v3_resolve_target_operator\|await_v3_plan_execution_with_deadline\|prepare_before_send\|run_route(\|run_request_projection\|run_provider_transport\|bind_v3_selected_business_auth_kind\|with_handoff_scope" \
  v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs
grep -rn "ProviderRequestStage" v3/crates/*/src/kernel/    # 0 命中

# §二 REQ-GAP-01 宏重复
diff <(sed -n '486,613p' v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs) \
     <(sed -n '653,760p' v3/crates/routecodex-v3-runtime/src/kernel.rs) | grep "^[<>]" | wc -l
# 期望 ~20 行差异（10 个差异块），其中 9 处为纯名字替换

# §二 REQ-GAP-02 handoff scope 三写
grep -n "fn provider_transport_handoff_scope" \
  v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_anthropic_codec.rs \
  v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_gemini_codec.rs \
  v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_protocol_codec.rs
# anthropic:147  gemini:261  protocol_codec:264 (impl) / :95 (trait)

# §三 SSE 0 算子
grep -rn "SseOperator" v3/crates/ | wc -l   # 0
grep -rn "impl.*Operator for\|define_graph_callback_operator!" \
  v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/ \
  v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/*/  # 0 命中

# §三 SSE 图未编译
grep -rn "responses-sse-client-frame-commit\|v3.responses_sse_client_frame_commit" v3/ --include=*.rs
# 0 命中

# §三 伪装登记 5 项
for op in "collect_direct_sse_attempt_after_terminal_with_hooks" \
          "V3CommittedClientSseBuilder::seal_after_validated_terminal" \
          "V3ClientDisconnectSlot::record_disconnect" \
          "V3ClientSseChannelStream::drop" \
          "V3AttemptReservation::drop"; do
  echo "$op -> $(grep -rn "routecodex\.v3\..*$op" v3/crates --include=*.rs | wc -l | tr -d ' ')"
done
# 期望全部 0

# §四 协议检测 6 处
grep -rn 'starts_with("/v1/messages")\|starts_with("/v1/chat/completions")\|starts_with("/v1beta/models/")' \
  v3/crates --include="*.rs" | grep -v tests
# diagnostics.rs:576/578/580 ; nodes.rs:342 ; direct_protocol_plan.rs:102 ;
# virtual-router/src/lib.rs:743 ; server/src/lib.rs:1887

# §四 XCUT-GAP-01 Gemini 误判（`request_identity.rs` 对 gemini endpoint 落入 openai-chat 分支）
sed -n '55,67p' v3/crates/routecodex-v3-server/src/request_identity.rs

# §五 kernel enum 全量
grep -rn "enum " v3/crates/routecodex-v3-runtime/src/kernel/*.rs
# direct_request_key_hooks.rs:4/12 ; direct_runtime_helpers.rs:1843 ; direct_state.rs:67

# §五 KT-GAP-01 difflib
python3 - <<'PY'
import difflib
a=open('v3/crates/routecodex-v3-runtime/src/kernel.rs').read().splitlines()[323:1835]
b=open('v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs').read().splitlines()[250:1875]
sm=difflib.SequenceMatcher(None,[l.strip() for l in a],[l.strip() for l in b],autojunk=False)
print("equal:",sum(m.size for m in sm.get_matching_blocks()),"of",len(a),len(b),"ratio",round(sm.ratio(),3))
PY
# equal: 875 of 1512 1625 ratio 0.558

# §五 KT-GAP-08 SSE 帧边界 2 写
grep -rn "b'\\\\r' if" v3/crates --include="*.rs"
# routecodex-v3-sse/src/frame_splitter.rs:18,19,20 (含 sse_frame_json_is_closed)
# shared_custom_tool_function_sse.rs:27,28,29 (无 JSON 闭合判定)

# §六 graph.json 全量命中核查
for op in evaluate_business_recovery_eligibility construct_listener_health resolve_provider_usage_work \
          resolve_provider_usage_query parse_v3_config_02_authoring project_completed_function_call_response; do
  echo "$op -> $(grep -rn "\"routecodex.v3.[a-z_.]*$op" v3/crates --include="*.rs" | wc -l | tr -d ' ')"
done
# 期望全部 0

# §六 治理脚本实跑
node scripts/architecture/verify-v3-dagpipe-governance.mjs
# governance checked; 12 static graphs registered (4 modules, 8 extensions)   # 全部 VALID
```

### 9.4 明确「不存在」的符号

| 符号 | 命令 | 结果 |
| --- | --- | --- |
| `SseOperator<F>` | `grep -rn "SseOperator" v3/crates/` | **0 命中**（复核基线报告结论） |
| `tools/` crate | `ls -d tools` | **不存在** |
| `tools/` 目录下的 tool chain | `find v3/crates -maxdepth 1 -type d \| grep tools` | **0 命中**（工具链实际在 `tool_markup/` 等 5 处） |
| `detect_protocol` / `EndpointKind` | `grep -rn "detect_protocol\|EndpointKind" v3/crates/` | **0 命中** |
| `ProviderRequestStage` in `kernel/` | `grep -rn "ProviderRequestStage" v3/crates/*/src/kernel/` | **0 命中** |
| `validate_client_payload` in `kernel/` | `grep -rn "validate_client_payload" v3/crates/*/src/kernel/` | **0 命中**（Direct 链无客户端校验） |
| `active_key` in `direct_request_key_hooks.rs` | `grep -rn "active_key" v3/crates/routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs` | **0 命中**（"key" 指提示词键） |
| `hosted_path` / `hosted path`（作为 Rust 符号） | `grep -rn "hosted_path" v3/crates/ --include=*.rs` | **0 命中**（"hosted" 是 web_search 语义，非独立 runtime） |
| 9 张 extension 图中 62 个 operator 名 | 见 §9.3 末条命令 | **62/65 零实现** |

---

## 十、与上游基线报告的对齐

| 维度 | 上游基线结论 | 本审计补充 |
| --- | --- | --- |
| 请求链覆盖度 | 3/9 生产接线 | Direct 链 37 步中仅 2 步经 Operator；另有 11 个未登图候选 |
| 响应链覆盖度 | JSON 5/5；SSE 0/5 | SSE 修订：**不是完全游离，而是 JSON 图被逐帧误用**；5 节点中 2 个有真实等价实现 |
| 错误链覆盖度 | 6/6 最完整 | 不在本次审计范围（基线已覆盖） |
| graph.json 真伪 | 20/20 注册（三张主图） | 9 张 extension 图 **68 节点中 62 个零实现**；治理脚本 `12 graphs VALID` 是**静态拓扑校验 ≠ 实现存在** |
| 治理绿灯 | `binding_pending=0` 掩盖请求链缺口 | 进一步：`OPERATOR_NAMES` 白名单不覆盖 extension 图，是**结构性根因** |
| 未合并分支 | `codex/v3-request-operator-integration-20261202` 是请求链补齐主体 | **已合入**：`7d53a0ed4a` (PR #709, 2026-12-03)。本审计 REQ-GAP-01/03/05/07/10/11 六候选的解锁条件已满足；后续 2026-12-04 收口审计确认请求链 9/9 节点算子化已收口（见 `docs/audits/2026-12-04-request-response-operator-closure-audit.md`） |

---

## 十一、2026-12-04 第二轮 HEAD 行号纠偏（补充）

> **取证基线**：`7d53a0ed4a`（与 §一 至 §十 第二轮更新时一致）；HEAD `3b15f1c737` 与该基线在本节涉及文件零漂移，本轮复测行号在两个提交下完全相同。
> **目的**：修正 delta 片段 `docs/audits/fragments/2026-12-04-operator-gaps-head-delta.md` §一 / §三 / §四 中的 3 处行号笔误，并把父任务实测已确认准确的其余行号集中登记，供后续 worker 直接引用，不再各自重测。
> **零修改约束**：本节只读纠偏；产品代码与 delta 片段、4 份分片片段均未改动。

### 11.1 delta 片段行号笔误订正（3 处）

| 编号 | delta 片段原文（不准确） | HEAD `7d53a0ed4a` 实测（准确） | 复现命令 |
| --- | --- | --- | --- |
| **REQ-GAP-07** Direct 入口 | `request_ingress.rs:75` `run_v3_direct_request_ingress` | `request_ingress.rs:51` `pub(crate) fn run_v3_direct_request_ingress<T, P, PE>`；内部 `NormalizeRequestOperator::new` 在 `:78` | `git show 7d53a0ed4a:v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs \| grep -nE "fn run_v3_direct_request_ingress\|NormalizeRequestOperator::new"` |
| **REQ-GAP-07** Relay 入口 | `request_ingress.rs:200` `run_v3_relay_request_ingress` | `request_ingress.rs:180` `pub(crate) fn run_v3_relay_request_ingress<E>`；内部 `NormalizeRequestOperator::new` 在 `:203` | 同上 |
| **REQ-GAP-01** 调用数 | 「调用 5+6=11 次」 | `kernel.rs` 5 命中（`:797` 定义 + `:929/:933/:965/:977` 4 次调用）；`kernel/v3_direct_core.rs` 7 命中（`:515` 定义 + `:658/:662/:683/:697/:706/:715` 6 次调用）→ **12 命中 / 10 次调用**，与 2026-12-02 基线 `38aef46757` 完全一致，**未新增** | `git show 7d53a0ed4a:v3/crates/routecodex-v3-runtime/src/kernel.rs \| grep -cn "recover_post_selection_build_error"` → 5；同 `kernel/v3_direct_core.rs` → 7 |

**REQ-GAP-07 正确措辞**：「Direct 入口 `request_ingress.rs:51`（内部 `NormalizeRequestOperator::new` 于 `:78`）与 Relay 入口 `request_ingress.rs:180`（`:203`）两处均已由图节点 `normalize_request_losslessly` 驱动」。

**REQ-GAP-01 正确措辞**：「REQ-GAP-01 双份同名宏在基线 `38aef46757` 与 HEAD `7d53a0ed4a` 的命中数完全一致（`kernel.rs` 5 / `v3_direct_core.rs` 7 = 12 命中，含 2 处定义，调用 10 处）；基线报告中『5+4=9』与 delta 片段中『5+6=11』均不准确。仍存在的判定保持 P0。」

### 11.2 父任务实测已确认准确的行号（可直接引用，无需重测）

| 编号 | 符号 / 位置 | file:line（`7d53a0ed4a` = `3b15f1c737`） |
| --- | --- | --- |
| **REQ-GAP-03** | `govern_v3_direct_request<T>` 定义 | `operation_runner/provider_request.rs:348` |
| **REQ-GAP-03** | 生产调用 × 3 | `hooks.rs:379`、`kernel/v3_direct_protocol_codec.rs:300`、`kernel/v3_direct_gemini_codec.rs:226` |
| **REQ-GAP-03** | `use` re-import（旁证） | `hooks.rs:15` |
| **SSE-GAP-01** | `execute_v3_operation_runner_response_frame_committed_client_sse<F>` 定义 | `hub_v1/server_resp_outbound_06_client_frame.rs:72` |
| **SSE-GAP-01** | 测试内调用（`#[cfg(test)] mod tests`，`:104` 起） | `hub_v1/server_resp_outbound_06_client_frame.rs:483` |
| **SSE-GAP-01** | 生产调用（Responses 协议唯一入口） | `hub_v1/codecs/responses/responses_relay_runtime.rs:1016` |
| **REQ-GAP-11** | `macro_rules! payload_wrapper` 宏 A | `hub_v1/codecs/openai_chat/openai_chat_codec.rs:22`（调用 4 处：`:41/:42/:43/:44`） |
| **REQ-GAP-11** | `macro_rules! payload_wrapper` 宏 B | `hub_v1/codecs/gemini/gemini_codec.rs:123`（调用 4 处：`:143/:144/:145/:146`） |
| **REQ-GAP-11** | Anthropic 手写 4 struct | `hub_v1/codecs/anthropic/anthropic_codec.rs:87` `V3AnthropicHubRequestSemantic` / `:93` `V3AnthropicProviderWirePayload` / `:99` `V3AnthropicHubResponseSemantic` / `:105` `V3AnthropicClientProjection` |
| **REQ-GAP-11** | 合计口径 | **2 份宏 × 4 实例 + 1 份手写 × 4 struct = 12 实例**（原报告 §2.2 只写「4 实例」漏计 anthropic；delta 片段已订正） |

### 11.3 REQ-GAP-07 `validate_client_payload` 现状（5 处命中，HEAD 实测）

trait 与 3 个 impl 位置未变；Direct 链仍完全不调用（`grep -rn validate_client_payload v3/crates/*/src/kernel/` = 0 命中）。

| 角色 | file:line |
| --- | --- |
| trait 声明 | `hub_v1/skeleton/relay_runtime_core.rs:891` |
| 唯一调用 | `hub_v1/skeleton/relay_runtime_core.rs:1176`（`C::validate_client_payload(&request.payload.0)?`） |
| impl — openai_chat | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:1297` |
| impl — anthropic（no-op，`_payload` 未读） | `hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:497` |
| impl — gemini | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:302` |

**REQ-GAP-07 判定保持**：仍 P2，但已并入图节点 `normalize_request_losslessly`，**不再独立立项**；剩余事项仅「把现有 3 个 validator 改成诊断收集型」的语义消融（遵守「透明代理不拒绝」最高合同），不再是「新建算子」。

### 11.4 本轮复测方法与可复现命令

```bash
# REQ-GAP-07 Direct / Relay 入口真实行号
git show 7d53a0ed4a:v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs \
  | grep -nE "fn run_v3_direct_request_ingress|fn run_v3_relay_request_ingress|NormalizeRequestOperator::new"
# 51:pub(crate) fn run_v3_direct_request_ingress<T, P, PE>(
# 78:            Box::new(NormalizeRequestOperator::new(move |payload| {
# 180:pub(crate) fn run_v3_relay_request_ingress<E: Send + 'static>(
# 203:            Box::new(NormalizeRequestOperator::new(move |payload| {

# REQ-GAP-01 双份宏命中数（基线 vs HEAD 完全一致）
git show 7d53a0ed4a:v3/crates/routecodex-v3-runtime/src/kernel.rs \
  | grep -cn "recover_post_selection_build_error"          # 5
git show 7d53a0ed4a:v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs \
  | grep -cn "recover_post_selection_build_error"          # 7

# REQ-GAP-03 三处生产调用
git grep -n "govern_v3_direct_request" 7d53a0ed4a -- 'v3/crates/**/*.rs'

# SSE-GAP-01 定义 / 生产调用 / 测试调用
git grep -n "execute_v3_operation_runner_response_frame_committed_client_sse" 7d53a0ed4a -- 'v3/crates/**/*.rs'

# REQ-GAP-11 两份宏 + anthropic 4 struct
git grep -n "macro_rules! payload_wrapper" 7d53a0ed4a -- 'v3/crates/**/*.rs'
git grep -n "payload_wrapper!"              7d53a0ed4a -- 'v3/crates/**/*.rs'   # 8 处调用实例
git show 7d53a0ed4a:v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs \
  | sed -n '80,115p' | grep -nE "pub struct"                                     # 87/93/99/105

# REQ-GAP-07 validate_client_payload 5 处命中
git grep -n "validate_client_payload" 7d53a0ed4a -- 'v3/crates/**/*.rs'
```

### 11.5 与 §九 / §十 / delta 片段的对齐声明

- §九 9.2「工作树（2026-12-04 更新）」、§十「未合并分支已合入」结论**不受本节影响**，仍成立。
- delta 片段 §五 的 6 条修订建议中，**REQ-GAP-01（建议 1）与 REQ-GAP-07（建议 3）的措辞需按本节 11.1 替换**；其余 4 条（REQ-GAP-03、REQ-GAP-11、SSE-GAP-01、SSE-GAP-08）**与父任务实测一致**，可直接采纳。
- delta 片段 §一 表格中 REQ-GAP-01 行的「5+6=11」、REQ-GAP-07 行的「:75/:200」**以本节 11.1 为准**；delta 片段本身按零修改约束未改动。
- 本节所有行号均已实测于 `7d53a0ed4a`，且 HEAD `3b15f1c737` 与该基线在本节涉及文件（`request_ingress.rs`、`kernel.rs`、`kernel/v3_direct_core.rs`、`provider_request.rs`、`hooks.rs`、`v3_direct_protocol_codec.rs`、`v3_direct_gemini_codec.rs`、`server_resp_outbound_06_client_frame.rs`、`responses_relay_runtime.rs`、`openai_chat_codec.rs`、`gemini_codec.rs`、`anthropic_codec.rs`、`relay_runtime_core.rs`、`openai_chat_relay_runtime.rs`、`anthropic_relay_runtime.rs`、`gemini_relay_runtime.rs`）**零漂移**，可直接引用。

---

**报告完成时间**：2026-12-02
**候选点总数**：**32**（P0×5 / P1×11 / P2×12 / P3×4）+ **6 条明确不该抽算子**
**预估总去重**：**~4000 行**（区间 3500–4200）
**本文件是本次专项审计的汇总产物**；3 份分片为上游证据（§9.1）