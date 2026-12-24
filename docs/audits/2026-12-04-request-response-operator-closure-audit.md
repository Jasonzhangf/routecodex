# 请求链 / 响应链算子化收口审计（2026-12-04）

- 审计对象：`main` @ `7d53a0ed4a`（含 #706 / #708 / #709 三次合入）
- 审计范围：只读；不修改任何产品代码
- 对比基线：2026-12-02 审计（HEAD=`38aef46757`），仅作背景，结论一律按本次实读重建
- 三层口径（全文严格区分）：
  - **图登记** = graph.json 中列出该 node 及其 operator 名；
  - **impl Operator 存在** = Rust 侧有 struct 满足 `pipeline_runtime::Operator`；
  - **生产调用点** = 非 `tests.rs` / 非 `#[cfg(test)]` 的代码路径会真正执行该图/该算子。

---

## 一、总体判定

- **请求链：已收口。** 9/9 节点三要素齐备（图登记 → impl Operator → 生产调用），生产主路径（Direct 与 Relay）已全部经 `PreparedOperationRunner` 的切片图执行；2026-12-02 时「`run_precompiled_request_graph` 生产零调用」的判定已过时——现由四个切片入口共同构成生产链，9 节点在生产路径上被 3 个切片 + 单节点切片完整覆盖。整图入口仅 `tests.rs` 调用（`operation_runner/tests.rs:547`，`#[cfg(test)]`）属**结构事实**；切片化为刻意设计已有架构 call-map 声明（`docs/architecture/v3-mainline-call-map.yml:9405` `compile_policy: request_graph_ingress_planning_outbound_segments_and_node_slices_compiled_once`），见 §五 订正 3。
- **响应链 JSON：已收口。** 5/5 节点三要素齐备，四协议（Responses / Anthropic / OpenAI Chat / Gemini）的 JSON 响应主路径都经 `run_v3_relay_response_json_graph` → `run_precompiled_response_graph` / `run_precompiled_normalized_response_graph` 执行整图。
- **响应链 SSE：仍未收口。** 只有 Responses 协议的逐帧 commit 接入 `frame_committed_client_response` 算子；Anthropic / OpenAI Chat / Gemini 三协议 SSE 帧仍由 `project_sse` 直接投影；已登记的 `responses-sse-client-frame-commit.graph.json` 仍无任何 Rust 执行者。

---

## 二、逐问证据表

### Q1 请求链 9 节点 → impl Operator 映射

图登记来源：`docs/architecture/dagpipe/v3.operation_runner.request.graph.json`（graph id `v3.operation_runner.request` v1，9 节点）。

| node id | operator 名 | impl Operator 定义（文件:行号） | 类型 |
|---|---|---|---|
| capture_client_json | routecodex.v3.operation.capture_client_json | `operation_runner/operators/capture_client_json.rs:13` `impl Operator for CaptureClientJsonOperator` | 独立 struct |
| normalize_request_losslessly | routecodex.v3.operation.normalize_request_losslessly | `operation_runner/request_ingress.rs:15` `define_graph_callback_operator!(NormalizeRequestOperator, …)` | 宏生成 struct |
| resolve_target | routecodex.v3.operation.resolve_target | `operation_runner/provider_request.rs:20` `define_graph_callback_operator!(ResolveTargetOperator, …)` | 宏生成 struct |
| plan_execution | routecodex.v3.operation.plan_execution | `operation_runner/provider_request.rs:24` `define_graph_callback_operator!(PlanExecutionGraphOperator, …)` | 宏生成 struct |
| govern_chat_request | routecodex.v3.operation.govern_chat_request | `operation_runner/provider_request.rs:28` `define_graph_callback_operator!(GovernChatRequestOperator, …)` | 宏生成 struct |
| project_standard_provider_request | routecodex.v3.operation.project_standard_provider_request | `operation_runner/provider_request.rs:32` `define_graph_callback_operator!(ProjectProviderRequestOperator, …)` | 宏生成 struct |
| adjust_provider_private_request | routecodex.v3.operation.adjust_provider_private_request | `operation_runner/provider_request.rs:37` `define_graph_callback_operator!(AdjustProviderPrivateRequestOperator, …)` | 宏生成 struct |
| encode_provider_wire | routecodex.v3.operation.encode_provider_wire | `operation_runner/provider_request.rs:41` `define_graph_callback_operator!(EncodeProviderWireOperator, …)` | 宏生成 struct |
| construct_transport_request | routecodex.v3.operation.construct_transport_request | `operation_runner/provider_request.rs:45` `define_graph_callback_operator!(ConstructTransportRequestOperator, …)` | 宏生成 struct |

结论：**9/9 impl Operator 存在**。宏展开后的 `impl<F> pipeline_runtime::Operator for $name<F>` 见 `operation_runner/mod.rs:33-63`（`define_graph_callback_operator!`）。运行时按 operator 名严格绑定校验（`operation_runner/precompiled.rs:99-118` `ScopedOperatorSlot::bind`，名/版本不匹配直接报错），因此「注册了 operator 名但 Rust 无对应 impl」在编译期/运行期都不可能通过。

可复现：
```
grep -n "operator:" docs/architecture/dagpipe/v3.operation_runner.request.graph.json
grep -n "define_graph_callback_operator!" v3/crates/routecodex-v3-runtime/src/operation_runner/provider_request.rs \
                                          v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs
grep -n "impl Operator for" v3/crates/routecodex-v3-runtime/src/operation_runner/operators/capture_client_json.rs
```

### Q2 请求链整图入口 `run_precompiled_request_graph` 的生产调用点

定义：`operation_runner/precompiled.rs:620`，内部 `precompiled_runner()?.run_whole_graph(V3OperationGraph::Request, …)`（`precompiled.rs:340` 起）。

全仓调用点（`grep -rn` 结果，仅 4 处）：
```
operation_runner/mod.rs:97        // re-export
operation_runner/precompiled.rs:620 // 定义
operation_runner/tests.rs:547     // #[cfg(test)]
```
→ **排除 tests 后生产调用点为 0。**

但整图入口零调用 **不等于** 请求链未算子化：`PreparedOperationRunner::compile`（`precompiled.rs:184-293`）一次性编译了 request 的三个生产切片图——
- `request_ingress`：`normalize_request_losslessly … resolve_target`（`precompiled.rs:202-211`）
- `request_planning`：`plan_execution … govern_chat_request`（`precompiled.rs:213-221`）
- `request_outbound`：`project_standard_provider_request … construct_transport_request`（`precompiled.rs:223-231`）

四个切片入口的生产调用链：

| 入口 | 生产调用点（文件:行号） | 调用方 |
|---|---|---|
| `run_precompiled_request_ingress` | `operation_runner/request_ingress.rs:75`（`run_v3_direct_request_ingress`）、`:200`（`run_v3_relay_request_ingress`） | `kernel/v3_direct_core.rs:160`、`kernel/v3_direct_protocol_plan.rs:65`、`kernel/v3_direct_gemini_codec.rs`（Direct 入口）；`hub_v1/skeleton/relay_runtime_core.rs:1173`、`hub_v1/codecs/responses/responses_relay_runtime_inner.rs:261`（Relay 入口） |
| `run_precompiled_request_planning` | `operation_runner/provider_request.rs:236`（`run_request_planning`） | `hub_v1/skeleton/relay_request.rs:293` |
| `run_precompiled_request_outbound` | `operation_runner/provider_request.rs:264`（`run_provider_request_outbound`） | `hub_v1/skeleton/relay_runtime_core.rs:548`（Relay outbound）、`hub_v1/skeleton/relay_runtime_core.rs:22` 引入、`hooks.rs:489`（Direct outbound 经 `V3DirectOutboundHooks::run` → `run_direct_provider_request_outbound`） |
| `run_typed_precompiled_node`（单节点切片） | `operation_runner/provider_request.rs:377`（`RequestStage::run`）、`operation_runner/request_ingress.rs:163`（`normalize_v3_direct_request`）、`operation_runner/response.rs:26`（`ResponseStage::run`） | 见 Q3/Q5 的 Direct 路径明细 |

结论：**整图入口无生产调用，但 9 节点在生产主路径上被 3 个切片 + 单节点切片完整覆盖，整图算子化成立。**

可复现：
```
grep -rn "run_precompiled_request_graph" v3/crates --include=*.rs
grep -rn "run_precompiled_request_ingress\|run_precompiled_request_planning\|run_precompiled_request_outbound\|run_typed_precompiled_node" v3/crates --include=*.rs | grep -v tests.rs
```

### Q3 请求链旁路逐条判定

| 旁路候选（2026-12-02 基线） | 现状证据 | 判定 |
|---|---|---|
| `C::build_standardized`（Direct 标准化） | 现作为 closure 传入 `run_v3_direct_request_ingress` 的 normalize hook（`kernel/v3_direct_core.rs:163`），由 `NormalizeRequestOperator`（graph 节点 `normalize_request_losslessly`）在图内回调（`operation_runner/request_ingress.rs:75-130`）。anthropic/gemini 仍保留 `build_standardized` 方法签名（`kernel/v3_direct_anthropic_codec.rs:59`、`v3_direct_gemini_codec.rs:67`）但只被 hook 调用 | **已收口**（语义在图内执行） |
| `run_request_projection` | 全仓（排除 `v3/build-control/admission-workspace/` 历史快照）仅剩文档注释：`kernel/v3_direct_protocol_codec.rs:9`。无任何函数定义或调用 | **已消融**（残留注释见 Q8-N3） |
| `run_provider_transport` | 同上，仅 `kernel/v3_direct_protocol_codec.rs:9` 注释 | **已消融** |
| kernel/ 下 codec 直接 codec | `kernel/v3_direct_anthropic_codec.rs:137`、`v3_direct_gemini_codec.rs:148` 调 `adjust_direct_provider_request`；`v3_direct_gemini_codec.rs:226`、`v3_direct_protocol_codec.rs:300` 调 `govern_v3_direct_request`；`provider_compat_shared.rs:133` 用 `RequestStage::Transport.run` | **已收口**：这些函数内部一律走 `RequestStage::*` → `run_typed_precompiled_node`（`operation_runner/provider_request.rs:371-385`），即仍然图内执行；codec 模块只是 hook 提供者 |
| relay_runtime_core 内联构建 | `hub_v1/skeleton/relay_runtime_core.rs:548` `run_provider_request_outbound`（切片图）；`hub_v1/codecs/…` 各协议 JSON 响应经 `run_v3_relay_response_json_graph` | **已收口** |
| `hub_v1/req_outbound_07_provider_semantic.rs:41` / `provider_req_compat_06_provider_compat.rs:61,187` / `provider_req_outbound_08_wire_payload.rs:37` | 全部 `RequestStage::Project/Compat/Wire.run` → 单节点算子切片 | **已收口** |

补充证据（旧旁路符号不存在）：
```
$ grep -rn "run_request_projection\|run_provider_transport" --include=*.rs v3/crates | grep -v build-control
v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_protocol_codec.rs:9://! - 出站 wire 与 transport（`run_request_projection` / `run_provider_transport`）
```
结论：**请求链不再存在绕过算子的生产旁路**。

### Q4 响应链 JSON 5 节点 → impl Operator 与生产整图入口

图登记来源：`docs/architecture/dagpipe/v3.operation_runner.response.graph.json`（graph id `v3.operation_runner.response` v1，5 节点）。

| node id | operator 名 | impl Operator 定义（文件:行号） |
|---|---|---|
| adjust_provider_private_response | routecodex.v3.operation.adjust_provider_private_response | `hub_v1/provider_resp_compat_02_provider_compat.rs:16` `define_graph_callback_operator!(AdjustProviderPrivateResponseGraphOperator, …)` |
| normalize_provider_response | routecodex.v3.operation.normalize_provider_response | `hub_v1/resp_inbound_02_normalized.rs:12-14` `define_graph_callback_operator!(NormalizeProviderResponseGraphOperator, OPERATOR_NAME)` |
| govern_chat_response | routecodex.v3.operation.govern_chat_response | `hub_v1/resp_chat_process_03_governed.rs:22-24` `define_graph_callback_operator!(GovernChatResponseGraphOperator, …)` |
| inverse_project_client_response | routecodex.v3.operation.inverse_project_client_response | `hub_v1/resp_outbound_05_client_semantic.rs:8-11` `define_graph_callback_operator!(InverseProjectClientResponseOperator, …)` |
| frame_committed_client_response | routecodex.v3.operation.frame_committed_client_response | `hub_v1/server_resp_outbound_06_client_frame.rs:9-12` `define_graph_callback_operator!(FrameCommittedClientResponseJsonOperator, …)` |

生产整图调用点：
- 定义：`operation_runner/precompiled.rs:779` `run_precompiled_response_graph`（整图）；`operation_runner/precompiled.rs:788` `run_precompiled_normalized_response_graph`（`govern_chat_response…` 后缀切片，用于 Relay 已归一入口）。
- 调用：`hub_v1/skeleton/relay_runtime_core.rs:816` / `:818`（`run_v3_relay_response_json_graph`，按 `is_raw` 选择整图或后缀切片）。
- 4 协议生产调用方（全部走 `run_v3_relay_response_json_graph`）：
  - Responses：`hub_v1/codecs/responses/responses_relay_json_hooks.rs:121`
  - Anthropic：`hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs:93`
  - OpenAI Chat：`hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:468`
  - Gemini：`hub_v1/codecs/gemini/gemini_relay_runtime.rs:696`

结论：**5/5 节点 impl Operator 存在，且 4 协议 JSON 响应生产路径均整图（或规范后缀）执行。**

可复现：
```
grep -n "operator:" docs/architecture/dagpipe/v3.operation_runner.response.graph.json
grep -rn "run_v3_relay_response_json_graph\|run_precompiled_response_graph\|run_precompiled_normalized_response_graph" v3/crates --include=*.rs | grep -v tests.rs
```

### Q5 响应链 SSE：算子接入 or 直接投影（逐协议）

SSE 相关的 graph 登记：`docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json`（id `v3.responses_sse_client_frame_commit` v2，10 节点 / 11 边：5 error（err01…err05）+ 5 非 error（`collect_provider_attempt_frames` / `seal_accepted_output` / `record_client_disconnect` / `abort_owned_runtime_task` / `settle_attempt_disposition`））。**全仓对该 graph id 无 `include_str!`、无 `run_precompiled_*`、无 `parse_graph_json` 引用**（`grep -rn "responses_sse_client_frame_commit\|responses-sse-client-frame-commit" v3/crates --include=*.rs` = 0 命中）。

四协议调用链：

**Responses（SSE）**：`hub_v1/codecs/responses/responses_relay_runtime.rs:1016` 调 `execute_v3_operation_runner_response_frame_committed_client_sse`（`hub_v1/server_resp_outbound_06_client_frame.rs:72-88`）→ `ResponseStage::Frame.run` → `run_typed_precompiled_node(V3OperationGraph::Response, "frame_committed_client_response", …)`。即 **Resp05（帧 commit）经算子**；上游语义链经 `materialize_v3_provider_sse_as_canonical_response_*` → `project_json_response` → `run_v3_relay_response_json_graph`（算子化）。

**Anthropic（SSE）**：`hub_v1/skeleton/relay_runtime_core.rs:2399` `C::project_sse` → `anthropic_relay_runtime.rs:698` 直接返回 `Err("Anthropic Relay uses buffered SSE closeout")`；最终走 `finalize_buffered_output`（`anthropic_relay_runtime.rs:751`）→ `project_v3_anthropic_client_sse_stream_with_budget`（`anthropic_relay_runtime_helpers.rs:61`）：纯手写 `V3CommittedClientSseBuilder` + `build_v3_anthropic_client_sse_event_chunk` 逐帧构造，**不经任何 Operator**。

**OpenAI Chat（SSE）**：`openai_chat_relay_runtime.rs:1364` `project_sse` → `project_sse_stream` / `project_anthropic_sse_as_openai_chat_stream` / `project_responses_sse_as_openai_chat_stream` / `project_gemini_sse_as_openai_chat_stream`，帧循环内 `project_json_response`（内部走 JSON 响应算子图，语义链算子化），随后在 `openai_chat_relay_runtime_sse.rs:380-459` 直接 `frames.push(format!("data: {encoded}\n\n")…)` + `data: [DONE]` 收尾，**帧 commit 不经算子**。

**Gemini（SSE）**：`gemini_relay_runtime.rs:364` `project_sse` → `project_sse_stream`（`gemini_relay_runtime.rs:825`）→ 逐帧 `project_sse_event_payload` → `project_json_response`（语义链算子化），帧封装为 `format!("data: {client_payload}\n\n")`（`gemini_relay_runtime.rs:974`），**帧 commit 不经算子**。

辅助证据：
```
$ grep -rn "SseOperator" --include=*.rs v3/ | grep -v build-control | wc -l
0
$ grep -rn "ResponseStage\|run_typed_precompiled_node\|V3OperationGraph::Response" --include=*.rs \
    v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/ \
    v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/ \
    v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/ \
    v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/ | grep -v tests
（无命中）
```

结论：**SSE 仍主要直接投影**。四协议里只有 Responses 的 SSE 帧 commit 接入了 `frame_committed_client_response` 算子；Anthropic / OpenAI Chat / Gemini 的 SSE 帧投影完全在 codec 内手写；`responses-sse-client-frame-commit.graph.json` 已登记但**从未被任何生产代码执行**。

### Q6 治理门禁的真实边界

**Q6.1 `binding_pending` 计数**
- 来源文件：`v3/scripts/architecture/v3-mainline-caller-flow-lib.mjs:284`、`:293-294`、`:510`、`:665`、`:1033`。语义（`:1070`）：「Map owner is declared but caller/callee or source evidence is not yet strong enough to claim closure」。
- 计数范围是 `docs/architecture/**` 的 mainline call map YAML **边状态**，**与 Rust `impl Operator` 存在性无耦合**：脚本只读 YAML/graph JSON/MD，不读 `.rs`。
- 现任审计脚本 `v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs` 中 `binding_pending` 仅出现在 call-map YAML 断言（`verify-v3-operation-runner-dagpipe.mjs:1285`、`:1360`、`:1311`），用于**强制保留**特定边的 `binding_pending` 状态（`v3-op-runner-req-01`、`v3-op-runner-req-02b`、capture first delivery 必须处于 `design_review_pending | runtime_bound`），**不检验 Rust 侧是否有 impl、是否有生产调用**。
- 结论：**`binding_pending` 计数只能证明「call-map 边的文档状态」，无法证明「算子已实现并在生产调用」；反之，0 个 binding_pending 也不代表请求/响应链算子化——两套口径不可互证。**

**Q6.2 `verify-v3-operation-runner-dagpipe.mjs` 实跑输出**
```
$ node v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs
[verify:v3-operation-runner-dagpipe] ok
- required graphs: 2
- deferred graphs present: 1
- operator_version checks: passed
real 0m0.606s
```
- 脚本行为：`requiredGraphs = [request, response]`、`deferredGraphs = [error]`（`verify-v3-operation-runner-dagpipe.mjs:14-23`）；`forEachGraph`（`:26`）对 graph JSON 做 schema/ARC/`operator_version` 校验，并 spawn `dagpipe graph validate`（`:230`）。
- **唯一 `spawnSync` 调用即 dagpipe CLI**（`grep -n "spawnSync\|rg \|grep" v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs` 仅 `:230` 一处）；脚本 **从不读 `.rs`**，对 20 个 canonical operator 名（`precompiled.rs:24-45` `OPERATOR_NAMES`）与 graph 中 `operator` 字段做静态字符串比对。
- 结论：**该脚本不能识别「仅登记未实现」**。它验证的是「graph JSON 结构合法 + operator 名/版本在 canonical 列表内」。

**Q6.3 `verify-v3-dagpipe-governance.mjs` 实跑输出**
```
$ node scripts/architecture/verify-v3-dagpipe-governance.mjs
[v3-dagpipe] VALID request:  …/v3.operation_runner.request.graph.json
[v3-dagpipe] VALID response: …/v3.operation_runner.response.graph.json
[v3-dagpipe] VALID error:    …/v3.operation_runner.error.graph.json
[v3-dagpipe] VALID provider_interface: …
[v3-dagpipe] VALID provider-usage-persistence: …
[v3-dagpipe] VALID provider-usage-persistence-closeout: …
[v3-dagpipe] VALID provider-usage-query: …
[v3-dagpipe] VALID provider-listener-health: …
[v3-dagpipe] VALID provider-cooldown-recovery: …
[v3-dagpipe] VALID dsh-responses-function-call-terminal: …
[v3-dagpipe] VALID responses-sse-client-frame-commit: …
[v3-dagpipe] VALID responses-namespace-shell-roundtrip: …
[v3-dagpipe] governance checked; 12 static graphs registered (4 modules, 8 extensions)
real 0m0.106s
```
- 脚本逻辑（`verify-v3-dagpipe-governance.mjs:1-81`）：读 `docs/architecture/dagpipe/modules.json`，要求 `target` 为 v3-proxy-pipeline-target.md；前 3 个 module 必须是 `request, response, error`（`:23`）；每个 module/extension 调 `dagpipe graph validate`；最后反向枚举 `dagpipe/` 目录，**未注册的 graph 文件直接 fail**（`:73`）。
- `modules.json` 现状：`request/response/error/provider_interface` 均 `status=graph`；`responses-sse-client-frame-commit` 与 `responses-namespace-shell-roundtrip` 作为 extension 均登记为 `graph`。
- 结论：**该脚本是「目录 ↔ manifest」注册一致性检查，只保证 graph JSON 被 manifest 收编、能被 `dagpipe graph validate` 通过；不检验 Rust impl、不检验生产调用点。** 它会让 `responses-sse-client-frame-commit.graph.json` 通过 `VALID` 输出，即便该图无任何 Rust 执行者——这正是「登记 ≠ 实现」的直接例证。

**综合：两个 verify 脚本都不会掩盖「仅登记未实现」，因为它们根本不做该维度检验；它们 pass 不构成算子化证据。**

### Q7 `cargo check` 实跑

```
$ cd v3 && cargo --version
cargo 1.96.1 (356927216 2026-06-26)

$ touch crates/routecodex-v3-runtime/src/lib.rs   # 强制重新 check 该 crate
$ time cargo check -p routecodex-v3-runtime --lib
   Compiling routecodex-v3-runtime v0.1.0 (…/routecodex/v3/crates/routecodex-v3-runtime)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.70s
real  0m2.770s
user  0m0.883s
sys   0m0.236s
```
无警告、无错误，**PASS**。

```
$ cargo check -p routecodex-v3-runtime --all-targets
    Checking routecodex-v3-runtime v0.1.0 (…)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.95s
```
（覆盖 tests / benches / examples，PASS，无首个错误可贴。）

工作树未受污染（仅历史审计报告 untracked，符合题面）：
```
$ git status --porcelain
?? docs/audits/2026-12-02-operator-ization-gaps-audit.md
?? docs/audits/2026-12-02-v3-operator-ization-progress-audit.md
?? docs/audits/fragments/
```

---

## 三、剩余缺口清单

### 阻断收口（2 条）

- **B1 — Anthropic / OpenAI Chat / Gemini SSE 帧投影未算子化**
  证据：`hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:61-101`（手写 `V3CommittedClientSseBuilder`）、`hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs:380-459`（手写 `data: {json}\n\n` + `[DONE]`）、`hub_v1/codecs/gemini/gemini_relay_runtime.rs:825-979`（`project_sse_stream` + 手写 `data: …\n\n`）。
  修复方向：把三协议的 SSE 帧 commit 收敛到 `ResponseStage::Frame`（复用 `frame_committed_client_response` 算子）或新增 SSE 专用 canonical 算子（如 `frame_committed_client_sse`），并让 `project_sse` 通过 `run_typed_precompiled_node` 进入切片图。

- **B2 — `responses-sse-client-frame-commit.graph.json` 已登记但无生产执行者**
  证据：`docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json`（10 节点，含 5 个非 error 节点挂的是裸函数/Drop 方法路径的伪装登记，如 `routecodex.v3.runtime.collect_direct_sse_attempt_after_terminal_with_hooks`、`routecodex.v3.runtime.V3CommittedClientSseBuilder::seal_after_validated_terminal`、`routecodex.v3.server.V3ClientDisconnectSlot::record_disconnect`、`routecodex.v3.server.V3ClientSseChannelStream::drop`、`routecodex.v3.runtime.V3AttemptReservation::drop`）；`grep -rn "responses_sse_client_frame_commit\|responses-sse-client-frame-commit" v3/crates --include=*.rs` = 0 命中。
  修复方向：要么为该图提供 `include_str!` + `run_precompiled_*` 执行入口并让上述 5 个伪装登记节点对应到真正的 `impl Operator`；要么按 B1 收口后将该图降级或并入 response 主图，避免长期「登记空转」。

### 不阻断（3 条）

- **N1 — `run_precompiled_request_graph` 整图入口生产零调用**
  证据：`operation_runner/precompiled.rs:620`（定义）、`operation_runner/tests.rs:547`（唯一非 re-export 调用，且为 `#[cfg(test)]`）。
  说明：三切片（ingress / planning / outbound）以承载 typed side output（`V3ResolveTargetSideOutput`、`V3PlanExecutionCompleted` 等），合起来覆盖 9/9 节点，故不构成算子化缺口——这一结论**只依赖结构事实**（切片定义 `precompiled.rs:202-231` + 生产调用点）。「切片化属刻意设计」有架构 call-map 显式声明（`docs/architecture/v3-mainline-call-map.yml:9405` `compile_policy: request_graph_ingress_planning_outbound_segments_and_node_slices_compiled_once`）；即使无视该声明，「9/9 节点在生产路径上被执行」的判定也不变。

- **N2 — 请求图 node id 前缀不一致**
  证据：请求图 node id 为 `capture_client_json / normalize_request_losslessly / …`（无 `req_` 前缀），与部分文档描述的 `req01…req09` 编号系统不同名；易造成跨文档检索失真。
  修复方向：在 `docs/architecture/dagpipe/v3-proxy-pipeline-target.md` 或 graph 文件头部加一份「node id ↔ 流水线编号」对照表。

- **N3 — 失真注释残留**
  证据：`v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_protocol_codec.rs:9` 仍写「出站 wire 与 transport（`run_request_projection` / `run_provider_transport`）」，而这两个符号已在 live 代码中消融（见 Q3）。
  修复方向：更新该 doc comment 为现行 hook 名（`V3DirectOutboundHooks` / `adjust_direct_provider_request` / `RequestStage::Transport`）。

---

## 四、证据索引（可复现命令）

```bash
cd /Users/fanzhang/Documents/github/routecodex

# 0. 仓库状态
git rev-parse --short HEAD; git branch --show-current; git status --porcelain

# 1. 请求/响应/错误图节点与 operator
python3 - <<'PY'
import json
for p in ["docs/architecture/dagpipe/v3.operation_runner.request.graph.json",
          "docs/architecture/dagpipe/v3.operation_runner.response.graph.json",
          "docs/architecture/dagpipe/v3.operation_runner.error.graph.json"]:
    d=json.load(open(p)); print("==",p)
    for n in d["nodes"]: print(" ", n["id"], "|", n["operator"], "@", n["operator_version"])
PY

# 2. impl Operator 全仓清单
grep -rn "impl Operator for\|impl pipeline_runtime::Operator for" v3/crates/routecodex-v3-runtime/src --include=*.rs
grep -rn "define_graph_callback_operator!" v3/crates/routecodex-v3-runtime/src --include=*.rs

# 3. 整图入口与切片入口的生产调用
grep -rn "run_precompiled_request_graph\|run_precompiled_response_graph" v3/crates --include=*.rs
grep -rn "run_precompiled_request_ingress\|run_precompiled_request_planning\|run_precompiled_request_outbound\|run_precompiled_normalized_response_graph\|run_typed_precompiled_node" v3/crates --include=*.rs | grep -v tests.rs
grep -rn "run_v3_relay_response_json_graph\|run_v3_direct_request_ingress\|run_v3_relay_request_ingress\|run_request_planning\|run_provider_request_outbound" v3/crates --include=*.rs | grep -v tests.rs

# 4. 旧旁路符号消融
grep -rn "run_request_projection\|run_provider_transport" v3/crates --include=*.rs | grep -v build-control
grep -rn "SseOperator" v3/crates --include=*.rs | wc -l   # 期望 0

# 5. SSE 算子接入 vs 直接投影
grep -rn "execute_v3_operation_runner_response_frame_committed_client_sse\|ResponseStage::Frame" v3/crates --include=*.rs
grep -rn "fn project_sse" v3/crates/routecodex-v3-runtime/src/hub_v1/codecs --include=*.rs
grep -rn "responses_sse_client_frame_commit\|responses-sse-client-frame-commit" v3/crates --include=*.rs   # 期望 0 命中

# 6. 治理门禁
node v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs
node scripts/architecture/verify-v3-dagpipe-governance.mjs
grep -n "binding_pending" v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs
grep -n "binding_pending" v3/scripts/architecture/v3-mainline-caller-flow-lib.mjs | head

# 7. cargo check
cd v3 && cargo check -p routecodex-v3-runtime --lib
cd v3 && cargo check -p routecodex-v3-runtime --all-targets
```

---

## 五、2026-12-04 复核订正

以下订正由 D1 任务在只读复核后做出，只订正事实性偏差，不改变总体判定（请求链已收口 / 响应链 JSON 已收口 / 响应链 SSE 未收口）。

**订正 1 — 第 132 行：SSE graph 节点清单由简写展开为完整 node id，补记边数 11**

- 旧值：`10 节点：5 error + 5 非 error（collect / seal / disconnect / abort / settle）`
- 新值：`10 节点 / 11 边：5 error（err01…err05）+ 5 非 error（collect_provider_attempt_frames / seal_accepted_output / record_client_disconnect / abort_owned_runtime_task / settle_attempt_disposition）`
- 依据：`python3 -c "import json; g=json.load(open('docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json')); print(len(g['nodes']),len(g['edges'])); [print(n['id']) for n in g['nodes']]"` → 输出 `10 11`，10 个 node id 与上列一致。
- 说明：节点总数「10」与非 error 数「5」与原文一致，未发生变化；本次仅将简写名展开为 graph 文件中的完整 node id，并补记边数 `11`。第 245 行（B2 证据）原文已写「10 节点，含 5 个非 error 节点」且完整列出 5 个 operatorRef，与文件一致，未改动。

**订正 2 — 确认无需订正的三项（复核结论）**

- `prepare_node_slice` 行号：报告全文无 `prepare_node_slice` / `486` 字样，不存在错误引用。定义实际位于 `v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs:482`（`grep -n "fn prepare_node_slice" …/precompiled.rs` → `482:fn prepare_node_slice(`）。报告 Q1/Q2 引用的切片定义行号（`:202-211` / `:213-221` / `:223-231`）指向 `PreparedOperationRunner::compile` 内部，与 `prepare_node_slice` 是不同符号，不冲突。
- `RequestStage::Resolve` 生产覆盖表述：报告 Q1 表第 31 行仅将 `resolve_target` 作为 graph 节点登记项列出；Q2 第 62 行将 `resolve_target` 归入 ingress 切片覆盖范围（`normalize_request_losslessly … resolve_target`，`precompiled.rs:202-211`），即生产覆盖来自 ingress 切片。报告未将 `RequestStage::Resolve` 当作生产覆盖证据，无需加注。实读确认 `RequestStage::Resolve` 带 `#[cfg(test)]`（`provider_request.rs:53` enum variant 与 `:394-395` bind 分支均标注），属于 test-only stage。
- 上述核查可复现命令：
  ```bash
  # SSE graph 节点/边核对
  python3 -c "import json; g=json.load(open('docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json')); print('id',g['id'],'ver',g['version'],'nodes',len(g['nodes']),'edges',len(g['edges'])); [print(' ',n['id'],'|',n['operator']) for n in g['nodes']]"
  # prepare_node_slice 定义行号
  grep -n "fn prepare_node_slice" v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
  # RequestStage::Resolve cfg(test) 核对
  grep -n "cfg(test)" v3/crates/routecodex-v3-runtime/src/operation_runner/provider_request.rs
  grep -n "Self::Resolve" v3/crates/routecodex-v3-runtime/src/operation_runner/provider_request.rs
  # 报告是否引用 prepare_node_slice / 486
  grep -n "prepare_node_slice\|:486" docs/audits/2026-12-04-request-response-operator-closure-audit.md
  ```

**订正 3 — C1 表述降级：「切片有意性」由断言改为结构事实 + 待 owner 确认**

- 触发：独立 reviewer 复核指出，「整图入口 `run_precompiled_request_graph` 生产零调用带「切片有意性」断言」在仓库内无任何文字证据（注释 / doc comment / 设计文档 / CHANGELOG / issue 链接均无明示），属结构推断。
- 已改：第 15 行与第 252 行（N1 说明）改为只断言可核查的结构事实，并显式标注「是否有意需 owner 确认」。
- 未变：请求链「9/9 节点三要素齐备、生产路径完整覆盖」判定不受影响（该判定由切片定义 + 生产调用点实证支撑）。
- 可复现：
  ```bash
  grep -rn "run_precompiled_request_graph" v3/crates --include=*.rs   # 3 处：定义 / re-export / tests.rs:547
  grep -rn "run_precompiled_request_graph" --include=*.md --include=*.yml . | grep -v build-control   # 无「有意」「刻意」类声明
  ```

**订正 4 — C3 行号视角澄清：Q5 段「帧拼装阶段」区间表述保留，函数级入口清单补充**

- 触发：独立 reviewer 提出 Q5 OpenAI Chat（`openai_chat_relay_runtime_sse.rs:380-459`）与 Gemini（`gemini_relay_runtime.rs:825-979`）行号需修正。
- 二次回源码复核结论：Q5 原文按「帧字节拼装阶段」描述，区间准确；reviewer 列的入口函数是不同视角，两者都对，Q5 无需订正。
- 函数级入口清单（供后续实施 worker 复用）：
  - OpenAI Chat trait 分派：`openai_chat_relay_runtime.rs:1364` `project_sse`
  - 原生 OpenAI Chat wire：`openai_chat_relay_runtime.rs:626` `project_sse_stream`
  - Responses → OpenAI Chat：`openai_chat_relay_runtime.rs:886` `project_responses_sse_as_openai_chat_stream`
  - Anthropic → OpenAI Chat：`openai_chat_relay_runtime_sse.rs:37` `project_anthropic_sse_as_openai_chat_stream`
  - Gemini → OpenAI Chat：`openai_chat_relay_runtime_sse.rs:312` `project_gemini_sse_as_openai_chat_stream`
  - Gemini 原生 wire：`gemini_relay_runtime.rs:825` `project_sse_stream` → `:923` `enqueue_sse_client_chunks` → `:963` `format!("data: {client_payload}\n\n")`（唯一 `data: ` 拼装点）→ `:968` `project_sse_event_payload`

**订正 5 — C3 Anthropic 算子化收益补充：不是纯形式统一**

- 触发：reviewer 质疑「Anthropic 已是 buffered closeout，帧 commit 算子化是否只是形式统一」。
- 复核结论：Anthropic 在 provider 全响应 drain 成单 Value 后（`hub_v1/skeleton/relay_runtime_core.rs:1916 / :2129`），由 `anthropic_relay_runtime.rs:751` 一次性重建 SSE 流（`anthropic_relay_runtime_helpers.rs:61-101`：尾帧 `message_stop` 校验 + `V3CommittedClientSseBuilder::push` 循环 + `seal_after_validated_terminal`）。帧 commit 算子化对 Anthropic 可将 `V3AttemptBudget` 扣减与尾帧合法性校验纳入算子合同，seal 前拒发非法流，**有真实但较小的收益**（小于 OpenAI Chat / Gemini 的逐帧路径）。
- 影响：B1 实施方案（gp-mvp task-838e2968）对 Anthropic 单独处理（Unit A 与 Unit D 联动改造 `finalize_buffered_output` 与 builder 调用次序）是必要的，不能与另两协议同等处理。

---

## 六、e3222484d3 增量复核

- 复核对象：`main` @ `e3222484d3`（Merge PR #714）
- 对比基线：§一至§五 的基线 `3b15f1c737`（Merge PR #712）
- 复核范围：只读 + 本节写入；不修改任何产品代码
- 本节动机：gp-mvp 方案（task-838e2968，B1 SSE 帧投影算子化修复方案）的旧落点表基于 `3b15f1c737`；`3b15f1c737 → e3222484d3` 之间有 `5c688deff7`（Retire superseded V3 Relay response builders）合入，需重核 B1 落点与 A/B/C/D 单元划分是否仍成立。

### 6.1 基线 diff 摘要

`3b15f1c737..e3222484d3` 在 `v3/crates/routecodex-v3-runtime/src/hub_v1/` 下共 6 个文件变化、+73/-651 行：

| 文件 | 旧基行数 | 新基行数 | 变化 |
|---|---|---|---|
| `hub_v1/resp_outbound_05_client_semantic.rs` | 241 | 6 | **大幅缩减**（-235）：仅保留 `InverseProjectClientResponseOperator` 宏定义，`V3HubRespOutbound05ClientSemantic` struct / `try_build_v3_hub_resp_outbound_05_*` / `client_payload()` / `previous` 字段全部删除 |
| `hub_v1/server_resp_outbound_06_client_frame.rs` | 496 | 177 | **大幅缩减**（-320）：仅保留 `FrameCommittedClientResponseJsonOperator` 宏定义 + `execute_v3_operation_runner_response_frame_committed_client_sse`；`V3ServerRespOutbound06ClientFrame` struct / `try_build_v3_server_resp_outbound_06_with_framer*` / `execute_v3_operation_runner_response_frame_committed_client_json` / `response_exit_node()` / `transport_intent()` 全部删除 |
| `hub_v1/codecs/anthropic/anthropic_relay_hooks.rs` | 139 | 63 | 缩减 -82/+6 |
| `hub_v1/resp_chat_process_03_governed.rs` | — | — | -4（小改） |
| `hub_v1/provider_resp_compat_02_provider_compat.rs` | — | — | +30/-30 之间（小改） |
| `hub_v1/skeleton/tests.rs` | — | — | +46/-46 之间（测试同步） |

`hub_v1/sse_trees/` 12 个文件在 `3b15f1c737..e3222484d3` 之间**字节零变化**（`git diff --stat 3b15f1c737..HEAD -- hub_v1/sse_trees/` = 空；`git ls-tree` 两基线文件名集合完全相同）。sse_trees 是 11 月 30 日由 `94f2b21ae0`（share stream transducer across protocols）等提交引入的，**在旧基 3b15f1c737 之前就已存在于仓库**，本轮基线切换对 sse_trees 本身无 delta。

提交祖先关系（`git merge-base --is-ancestor` 实测）：

- `14a2fb5f89` ∈ `3b15f1c737` ✓（InverseProject + FrameCommitted 接入 4 条 Relay JSON closeout）
- `94f2b21ae0` ∈ `3b15f1c737` ✓（share stream transducer）
- `5c688deff7` ∉ `3b15f1c737` ✗，但 `5c688deff7` ∈ `e3222484d3` ✓（**本轮基线切换的唯一实质变化源**）

### 6.2 sse_trees 结构说明

| 文件 | 行数 | 职责（一句话） |
|---|---|---|
| `sse_trees/stream_transducer.rs` | 197 | Attempt-local SSE 解码 / 帧切分 / keepalive 过滤 / terminal usage 嗅探；`pub(crate) struct SseStreamTransducer` |
| `sse_trees/stream_transducer_tests.rs` | 154 | stream_transducer 单元测试 |
| `sse_trees/anthropic_sse_tree.rs` | 909 | Anthropic 协议事件规约（`V3AnthropicSseReducerState`、`V3AnthropicSseProtocolMetadata`、`V3AnthropicSseTreeError`） |
| `sse_trees/openai_chat_sse_tree.rs` | 1456 | OpenAI Chat 传输对象规约（`V3OpenAiChatSseTransportObject`）+ Chat 协议事件注册表 |
| `sse_trees/openai_chat_sse_tree_tests.rs` | 834 | openai_chat_sse_tree 单元测试 |
| `sse_trees/responses_sse_tree.rs` | 1680 | Responses 协议事件规约（`V3ResponsesSseTransportObject`、`V3ResponsesSseReducerState`） |
| `sse_trees/responses_sse_tree_projection.rs` | 81 | Responses 内容重写（`rewrite_v3_responses_sse_content`） |
| `sse_trees/responses_sse_tree_tests.rs` | 709 | responses_sse_tree 单元测试 |
| `sse_trees/provider_sse_json_codec.rs` | 1080 | Provider SSE data JSON 解析与 outcome 分类（`parse_v3_provider_sse_json_data`、`classify_v3_provider_sse_json_data`、`normalize_v3_provider_sse_json_data_for_event_name`） |
| `sse_trees/provider_sse_json_codec_tests.rs` | 1378 | provider_sse_json_codec 单元测试 |
| `sse_trees/provider_sse_json_codec_mcp_namespace_tests.rs` | 48 | MCP namespace 子集测试（`#[cfg(test)]`） |
| `sse_trees/provider_responses_event_classification.rs` | 238 | Responses 事件分类（`classify_v3_provider_responses_json_event`、`is_v3_cross_protocol_anthropic_sse_event_type`） |

sse_trees 消费者（实测 `grep -rn "sse_trees\|SseStreamTransducer\|V3ResponsesSseTransportObject\|V3OpenAiChatSseTransportObject\|V3AnthropicSseReducerState"` 排除 sse_trees 自身）：

- `hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs:2,7,16,53,205,341,499`（Responses provider SSE → canonical response materialization，跨协议 reducer 共用 `SseStreamTransducer`）
- `hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs:168`（`V3ResponsesSseTransportObject::new`）
- `hub_v1/codecs/responses/responses_relay_json_hooks.rs:198`（`responses_sse_tree::V3ResponsesJsonDocument::from_json`）
- `hub_v1/codecs/openai_chat/openai_chat_codec.rs:796,811`（`responses_sse_tree::V3ResponsesSseReducerState`）
- `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:819`（`V3OpenAiChatSseTransportObject::new`）
- `hub_v1/operators/provider_compat/provider_attempt_business_content.rs:4`（`provider_sse_json_codec::has_non_empty_string`）
- `kernel/direct_sse_consumers.rs:115,130,330,345`（Direct 协议 SSE 消费侧引用 sse_tree 类型）
- `kernel/direct_runtime_helpers_stream.rs`（Direct SSE 流共用车）

**关键判定**：sse_trees 是 **provider SSE 入口侧的解码 + 协议事件规约共享库**，与 **客户端帧 commit 出口侧的 `frame_committed_client_response` 算子**是两件事；`grep -rn "frame_committed" v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/` = **0 命中**，sse_trees 内部**没有**任何 `FrameCommitted` / `ResponseStage` / `run_typed_precompiled_node` 调用。

### 6.3 B1 落点表（三协议 + 共享入口，均实测 `grep -n` 行号）

| 协议 | 入口函数 | 当前 file:line | 旧基行号 | 状态 | 与 sse_trees 关系 |
|---|---|---|---|---|---|
| **Anthropic** | `V3RelayProtocolCodec::finalize_buffered_output` | `hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:741` | :741 | **未变** | 无关 |
| **Anthropic** | `V3RelayProtocolCodec::project_sse`（故意 Err） | `hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:698` | :698 | **未变** | 无关 |
| **Anthropic** | `project_v3_anthropic_client_sse_stream_with_budget`（push/seal 循环） | `hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:61`（签名）；`:88` `committed.push(...)`；`:92` `mark_last_frame_as_terminal`；`:97` `seal_after_validated_terminal` | :61 / :88 / :92 / :97 | **未变** | 无关（用 `crate::nodes::V3CommittedClientSseBuilder`，不用 sse_trees） |
| **Anthropic** | `project_v3_anthropic_client_sse_stream`（pub 入口） | `hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:52` | — | 未变 | 无关 |
| **Anthropic** | `finalize_buffered_output` 内部 builder 调用 | `hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:751` `project_v3_anthropic_client_sse_stream_with_budget(...)` | :751 | **未变** | 无关 |
| **OpenAI Chat** | `V3RelayProtocolCodec::project_sse`（trait 分派） | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:1364` | :1364 | **未变** | 无关 |
| **OpenAI Chat** | `project_sse_stream`（原生 Chat wire 投影） | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:626` | :626 | **未变** | 无关（用裸 `routecodex_v3_sse::SseIncrementalDecoder`，不用 sse_trees） |
| **OpenAI Chat** | `project_responses_sse_as_openai_chat_stream` | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:886` | :886 | **未变** | 间接：下游经 `provider_stream_materialization` 用 sse_trees |
| **OpenAI Chat** | `V3OpenAiChatClientStream` type alias | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:11` `pub type V3OpenAiChatClientStream = V3RelayProjectedSseStream;` | — | 未变 | 无关 |
| **OpenAI Chat** | `project_sse_event_payload`（跨协议共享 payload 规约） | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs:1` | :1 | **未变** | 无关 |
| **OpenAI Chat** | `project_anthropic_sse_as_openai_chat_stream` | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs:37` | :37 | **未变** | 无关 |
| **OpenAI Chat** | Gemini→Chat 投影 | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs:312` `project_gemini_sse_as_openai_chat_stream` | :312 | **未变** | 无关 |
| **OpenAI Chat** | Gemini 子分支字节拼装 `data: {json}\n\n` | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs:389` | :389 | **未变** | 无关 |
| **OpenAI Chat** | 终帧 `[DONE]` 拼装 | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs:459` | :459 | **未变** | 无关 |
| **Gemini** | `V3RelayProtocolCodec::project_sse`（trait 分派） | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:364` | :364 | **未变** | 无关 |
| **Gemini** | `project_sse_stream`（原生 Gemini wire） | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:825` | :825 | **未变** | 无关 |
| **Gemini** | `enqueue_sse_client_chunks`（逐帧 payload + 终态判定） | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:923` | :923 | **未变** | **有关**：`:944` 调 `crate::hub_v1::classify_v3_provider_sse_json_data`（来自 `sse_trees/provider_sse_json_codec.rs`）、`:952` 调 `crate::hub_v1::parse_v3_provider_sse_json_data`（同上） |
| **Gemini** | 唯一 `data: ` 字节拼装点 | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:963` `format!("data: {client_payload}\n\n")` | :963 | **未变** | 无关 |
| **Gemini** | `project_sse_event_payload` | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:968` | :968 | **未变** | 无关 |
| **共享入口** | `execute_v3_operation_runner_response_frame_committed_client_sse` | `hub_v1/server_resp_outbound_06_client_frame.rs:12`（签名 `pub(crate) fn …<F>(client_semantic_response: Value, frame_sse_fn: F) -> Result<(Value, V3ResponsesRelayClientStream), String> where F: FnOnce(Value) -> Result<(Value, V3ResponsesRelayClientStream), String> + Send + Sync + 'static`，内部 `ResponseStage::Frame.run(client_semantic_response, frame_sse_fn, \|error\| error)`） | :72 | **行号漂移**（:72→:12，由 5c688deff7 删除前置 60 行旧 builder 代码导致） | 无关 |
| **共享入口可见性** | 同上 | `pub(crate)` **已经是** | :72 同样 `pub(crate)` | **未变**（gp-mvp 方案里的"需 pub(crate) 化"已不必要） | 无关 |
| **Responses** | `build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05_with_budget`（唯一已算子化的 SSE 帧 commit 入口） | `hub_v1/codecs/responses/responses_relay_runtime.rs:1016` `let (_, stream) = super::execute_v3_operation_runner_response_frame_committed_client_sse(...)` | :1016 | **未变** | 下游 `materialize_v3_responses_terminal_usage` 与闭包用 `sse_trees` 的 reducer（见 6.2） |

**结论**：旧报告 :61 / :389 / :459 / :963 四个帧字节拼装点**全部仍成立**；唯一行号漂移是共享入口 `execute_v3_operation_runner_response_frame_committed_client_sse` 从 :72 → **:12**（同文件 `pub(crate)` 可见性不变）。三协议 SSE 帧出口**没有任何一处迁移到 sse_trees**；sse_trees 只在 **provider 入站解码侧** 与 **Responses JSON materialization** 被消费。

### 6.4 14a2fb5f89 覆盖矩阵

`14a2fb5f89`（2026-11-30 06:53:07 -0800，"wire InverseProject and FrameCommitted operators across all 4 Relay JSON closeouts"）实际改动：

| 文件 | 改动 |
|---|---|
| `hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs` | ±10 行：`run_anthropic_response_graph` 的 operators 数组里，把 `closure_graph_op("…inverse_project_client_response", …)` 替换为 `Box::new(resp_outbound_05_client_semantic::InverseProjectClientResponseOperator::new(…))`；同法替换 `frame_committed_client_response` |
| `hub_v1/codecs/gemini/gemini_relay_runtime.rs` | ±10 行：`project_json_response_with_source` 的 operators 数组同上替换 |
| `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs` | ±10 行：`project_json_response` 的 operators 数组同上替换 |
| `hub_v1/codecs/responses/responses_relay_json_hooks.rs` | ±84 行：删除局部 `struct GraphNodeOp<F>`（一个手写 `impl Operator` 的重复实现），其它 4 个 closure 也改为 `closure_graph_op`；InverseProject / FrameCommitted 两个改用 typed operator struct |
| `hub_v1/resp_outbound_05_client_semantic.rs` | +18 行：`InverseProjectClientResponseOperator` 加 `pub(crate)` + `impl new` |
| `hub_v1/server_resp_outbound_06_client_frame.rs` | +18 行：`FrameCommittedClientResponseJsonOperator` 加 `pub(crate)` + `impl new` |

**覆盖矩阵（14a2fb5f89 vs B1 = 三协议 SSE 帧投影算子化）**：

| 协议 | Relay **JSON** closeout 是否接入 InverseProject + FrameCommitted | Relay **SSE** 帧投影是否接入 FrameCommitted | 14a2fb5f89 对 B1 的覆盖 |
|---|---|---|---|
| Responses | **已接入**（`responses_relay_json_hooks.rs`；SSE 侧另有 `responses_relay_runtime.rs:1016` 调 `execute_v3…_sse`） | **已接入**（`responses_relay_runtime.rs:1016`，由 `materialize_v3_responses_terminal_usage` + `build_v3_responses_client_progress_response` 等闭包承担 frame_sse_fn） | B1 Responses 分支**已覆盖** |
| Anthropic | **已接入**（`anthropic_relay_runtime/response_closeout.rs:295,332`） | **未接入**（`anthropic_relay_runtime.rs:751` `project_v3_anthropic_client_sse_stream_with_budget` 是裸函数调用，不经 `ResponseStage::Frame`；`finalize_buffered_output` :741 内部直接 wrap） | B1 Anthropic 分支**未覆盖** |
| OpenAI Chat | **已接入**（`openai_chat_relay_runtime.rs:600,640`） | **未接入**（`project_sse` :1364 直接返回 `V3OpenAiChatClientStream` 裸字节流，无算子包装） | B1 OpenAI Chat 分支**未覆盖** |
| Gemini | **已接入**（`gemini_relay_runtime.rs:840,879`） | **未接入**（`project_sse` :364 直接返回 `V3RelayProjectedSseStream`，`:963` 手写 `format!("data: …")`；无算子包装） | B1 Gemini 分支**未覆盖** |

**结论**：14a2fb5f89 只覆盖 **Relay JSON closeout 侧的算子接线一致性**（让 4 条 JSON 路径都走 typed `InverseProject` / `FrameCommitted` 算子而非手写 `GraphNodeOp`），**没有触及 SSE 帧投影侧**。B1（三协议 SSE 帧投影算子化）**未被子任务 E 部分覆盖**，重复实施风险**低**；gp-mvp 方案的 A/B/C 三协议 SSE 分支**仍需独立实施**。B1 与 14a2fb5f89 唯一的接触面是共享入口 `execute_v3_operation_runner_response_frame_committed_client_sse`（`server_resp_outbound_06_client_frame.rs:12`），该入口 `pub(crate)` 已就位（`hub_v1.rs:152-155` re-export），可直接复用，无需再做可见性改造。

### 6.5 单元划分修订版

| 单元 | 文件 | 动作 | 验收点 | 是否仍成立 |
|---|---|---|---|---|
| **A — Anthropic SSE 帧 commit 算子化** | `hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:741`（`finalize_buffered_output`）+ `hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:52,61,88,92,97`（`project_v3_anthropic_client_sse_stream*`） | 新增 1 个文件级函数（如 `execute_v3_anthropic_relay_frame_committed_client_sse`）把 `project_v3_anthropic_client_sse_stream_with_budget` 包成 `FnOnce(Value) -> Result<(Value, V3ResponsesRelayClientStream), String>` 闭包，传入 `execute_v3_operation_runner_response_frame_committed_client_sse`（`server_resp_outbound_06_client_frame.rs:12`）；`finalize_buffered_output` 内部 :751 改调新函数 | Anthropic SSE 帧出口经 `ResponseStage::Frame` 算子；`V3AnthropicRelayClientBody::Sse(stream)` 持有的是 committed stream；现有 anthropic relay 测试全过 | **成立**（行号与旧方案一致） |
| **B — OpenAI Chat SSE 帧 commit 算子化** | `hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs:1364`（trait `project_sse`）+ `:626`（`project_sse_stream`）+ `openai_chat_relay_runtime_sse.rs:1,37,312,389,459` | 同 A：新增 1 个文件级函数，把 `project_sse_stream`（4 个 wire 分支）包成闭包，接入共享入口；trait `project_sse` 返回类型 `V3OpenAiChatClientStream = V3RelayProjectedSseStream`（`:11` type alias）需与新 committed stream 类型对齐 | OpenAI Chat 四个 wire 分支（原生/Responses/Anthropic/Gemini）帧出口经 `ResponseStage::Frame`；`[DONE]` 终帧仍由 codec 在闭包内拼装 | **成立**（行号与旧方案一致） |
| **C — Gemini SSE 帧 commit 算子化** | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:364`（trait `project_sse`）+ `:825`（`project_sse_stream`）+ `:923`（`enqueue_sse_client_chunks`）+ `:953`（`parse_v3_provider_sse_json_data`，来自 sse_trees）+ `:963`（`data:` 字节拼装）+ `:968`（`project_sse_event_payload`） | 同 A/B：新增 1 个文件级函数把 `project_sse_stream` 包成闭包，接入共享入口 | Gemini 帧出口经 `ResponseStage::Frame`；`:963` 唯一 `data:` 拼装点在闭包内 | **成立**（行号与旧方案一致） |
| **D — 共享入口可见性 + 可选 core 分支** | `hub_v1/server_resp_outbound_06_client_frame.rs:12`（`execute_v3…_sse`，已是 `pub(crate)`）+ `hub_v1.rs:152-155`（re-export 已就位） | **可见性无待办**（原方案"需 pub(crate) 化"已被 14a2fb5f89 + 5c688deff7 完成）；可选：在 `operation_runner/response.rs` 的 `ResponseStage` 增设 `FrameSse` variant 以区分 JSON / SSE 两条 Frame 路径（graph 节点同为 `frame_committed_client_response`） | 三协议 SSE 分支调共享入口无可见性障碍；如加 `FrameSse` variant，graph 契约不变 | **成立且比原方案更轻**（可见性已完成） |
| **E — sse_trees 内 FrameCommitted 接线（是否需要第五单元）** | `hub_v1/sse_trees/*`（12 文件） | **不需要**。sse_trees 是 provider 入站解码 + 协议事件规约库，与客户端帧 commit 出口是不同边界；`grep -rn "frame_committed\|ResponseStage\|run_typed_precompiled_node" sse_trees/` = 0 命中 | — | **不新增第五单元** |

**单元划分结论**：A/B/C/D **四单元仍成立**，无需第五单元。唯一与原方案的差异是 D 单元工作量减少（共享入口 `pub(crate)` + `hub_v1.rs` re-export 在 e3222484d3 已就位）。

### 6.6 结论与剩余待确认项

**B1 状态**：**仍成立**。三协议（Anthropic / OpenAI Chat / Gemini）SSE 帧投影在 e3222484d3 上仍为裸 codec 路径，未走 `frame_committed_client_response` 算子；14a2fb5f89 只覆盖了 4 条 Relay **JSON** closeout，对 B1 SSE 分支无侵入。实施前剩余待确认项：

1. **Anthropic committed stream 类型对齐**：当前 `project_v3_anthropic_client_sse_stream_with_budget` 返回 `crate::nodes::V3CommittedClientSseStream`（`anthropic_relay_runtime_helpers.rs:61`），而 `execute_v3_operation_runner_response_frame_committed_client_sse` 的 `F` 返回 `(Value, V3ResponsesRelayClientStream)`（= `crate::nodes::V3CommittedClientSseStream`，见 `responses_relay_types.rs:10` type alias）。两类型别名指向同一底层，但 `V3AnthropicRelayClientBody::Sse(...)` 与 `V3ResponsesRelayClientStream` 的包装层是否可直接互换，需在实施前实测一次 `cargo check`。
2. **OpenAI Chat `V3OpenAiChatClientStream = V3RelayProjectedSseStream`**（`openai_chat_relay_runtime.rs:11` + `relay_runtime_shared.rs:1306`）与 `V3ResponsesRelayClientStream` 是否同底层：`V3RelayProjectedSseStream = V3RelayClientSseStream`（裸字节流），`V3ResponsesRelayClientStream = V3CommittedClientSseStream`（committed-sealed），**两者不同**——OpenAI Chat 现有出口是裸字节流，B1 实施时 push/seal 步骤必须搬进闭包内部，与 gp-mvp 原方案一致。
3. **Gemini 同上**：`project_sse` 返回 `V3RelayProjectedSseStream`（裸字节流），push/seal 需搬进闭包。

**B2 状态**：**仍成立**。`docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json` 在 e3222484d3 上仍为 v2、10 节点 / 11 边（python3 实测）；`grep -rn "responses_sse_client_frame_commit\|responses-sse-client-frame-commit" v3/crates --include=*.rs` = **0 命中**；`docs/architecture/dagpipe/modules.json` 是该 graph id 在非 Markdown/YAML 文件中的**唯一**引用点（治理 manifest 收编，非 Rust 执行者）。B2 与 B1 边界不变：B1 让三协议 SSE 帧走 `ResponseStage::Frame` 切片；B2 是那张独立 10 节点图的执行者立项，**B2 不阻塞 B1**。

**实施顺序建议**：D（已基本就位，无需改动）→ A（Anthropic 单协议最简，buffered closeout）→ B（OpenAI Chat 四 wire 分支）→ C（Gemini 原生 + 跨协议）。与 gp-mvp 原方案顺序一致。

**可复现命令清单**：

```bash
cd /Users/fanzhang/Documents/github/routecodex

# 6.1 基线 diff
git diff --stat 3b15f1c737..HEAD -- v3/crates/routecodex-v3-runtime/src/hub_v1/
git diff --stat 3b15f1c737..HEAD -- v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/   # 期望空
git merge-base --is-ancestor 5c688deff7 3b15f1c737 && echo IN || echo NOT_IN
git merge-base --is-ancestor 5c688deff7 e3222484d3 && echo IN || echo NOT_IN

# 6.2 sse_trees 结构与消费者
wc -l v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/*.rs
grep -rn "sse_trees\|SseStreamTransducer\|V3ResponsesSseTransportObject\|V3OpenAiChatSseTransportObject\|V3AnthropicSseReducerState" \
  v3/crates/routecodex-v3-runtime/src/ --include=*.rs | grep -v "src/hub_v1/sse_trees/"
grep -rn "frame_committed\|ResponseStage\|run_typed_precompiled_node" \
  v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/ --include=*.rs   # 期望 0 命中

# 6.3 三协议落点行号
grep -n "fn project_sse\|fn finalize_buffered_output\|fn project_v3_anthropic_client_sse_stream" \
  v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs \
  v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs
grep -n "fn project_sse\|fn project_sse_stream\|fn project_responses_sse_as\|type V3OpenAiChatClientStream" \
  v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs
grep -n "data: \|fn project_sse_event_payload\|fn project_anthropic_sse_as\|fn project_gemini_sse_as" \
  v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs
grep -n "fn project_sse\|fn project_sse_stream\|fn enqueue_sse_client_chunks\|fn project_sse_event_payload\|data: " \
  v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs
grep -n "pub(crate) fn execute_v3_operation_runner_response_frame_committed_client_sse" \
  v3/crates/routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs
grep -n "pub(crate) use server_resp_outbound_06_client_frame\|pub(crate) use resp_outbound_05_client_semantic" \
  v3/crates/routecodex-v3-runtime/src/hub_v1.rs

# 6.4 14a2fb5f89 覆盖矩阵
git show --stat 14a2fb5f89
git show 14a2fb5f89 -- v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs
git show 14a2fb5f89 -- v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs
git show 14a2fb5f89 -- v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs
git show 14a2fb5f89 -- v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs

# 6.6 B2 现状
python3 -c "import json; g=json.load(open('docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json')); print(g['id'],'v'+str(g['version']),'nodes',len(g['nodes']),'edges',len(g['edges']))"
grep -rn "responses_sse_client_frame_commit\|responses-sse-client-frame-commit" v3/crates/ --include=*.rs   # 期望 0 命中
grep -rln "responses-sse-client-frame-commit" . --include=*.rs --include=*.json 2>/dev/null                # 期望仅 modules.json
```
