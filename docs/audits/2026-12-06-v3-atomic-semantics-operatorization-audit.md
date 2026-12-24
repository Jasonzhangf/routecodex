# V3 原子化语义 / 算子化分层审计（2026-12-06）

- 审计基线：`origin/main` = `514a1b4410`（2026-12-06，`#734` 合入后）。本地分支 `codex/v3-gemini-sse-single-frame-20261205`（`a088f72a95`）落后 13、领先 16，**未合入**，本文不对其单独评价。
- 审计视角：用户给定规则——项目原子化语义；代码算子化分层；功能分模块；每个功能全局唯一入口与唯一出口；不同层次之间唯一入口与唯一出口。
- 方法：只读。在 `.tmp/audit-main`（`origin/main` 的分离 worktree）上按「生产代码（排除 `#[cfg(test)]` 与 `tests/`）」口径逐项取证，全部结论附 `file:line`。未改动产品代码、未 push、未重启服务。
- 规模快照：runtime crate 生产 LOC 98,265 / src 内测试 LOC 44,746；`hub_v1.rs` 单文件挂载 40 个 `#[path]` 模块；`kernel.rs` 用 `include!` 拼接 4 个实体文件。

## 一、总体判定

| 维度 | 完成度 | 说明 |
| --- | --- | --- |
| 请求链（Capture → Normalize → Resolve → Plan → Govern → Project → Compat → Wire → Transport） | 高 | 九阶段均有生产调用，入口切片与整图并存且入口唯一（`operation_runner/request_ingress.rs`、`plan_execution.rs`、`provider_request.rs`）。 |
| 响应链（Compat → Govern → Project → Frame） | 中 | Frame 算子已被四协议接入，但存在 **6 个并列封口点**，且 Gemini 原生流仍是「每帧自建 builder + `process_default()`」的双层预算。 |
| 错误链（Err01–Err06） | 中高 | Err02–Err05 已经 `run_precompiled_error_02_to_05` 走编译图；Err01 仍是「裸构造函数 + 算子」双入口；Err06 有第二实现路径；**Server 域仍直接调 `build_v3_error_01_*`（3 处）**，越过 Runtime 唯一出入口。 |
| 分层唯一性 | 低 | `kernel ↔ hub_v1` 双向引用（144 / 3），`nodes → hub_v1` 反向依赖，`hub_v1 → nodes` 正向依赖，`hooks → hub_v1` 40 次；`shared_parts` 与 `hub_v1` 互为依赖。 |
| 模块化 | 中 | 19 个 crate 划分清楚，但 runtime 内部 `hub_v1`（128 文件）与 `kernel`（24 文件）为两大巨型域，且 **Responses Relay 自成一整套骨架**（不复用 `V3RelayProtocolCodec`）。 |
| 唯一入口 | 低 | 32 个 `execute_v3_*_relay_runtime*` 公开入口中 **13 个无任何生产调用者**；四协议 codec 有 23 组同名函数（`assemble_failure_output` / `provider_failure_output` / `project_json_response` 等）各自实现。 |
| 唯一出口 | 中 | 客户端 SSE 帧字节有 2 处手写生产者（`provider-responses/transport/websocket.rs`、`debug` 侧）；`data: [DONE]` 有 2 处字面量真源。 |

---

## 二、按严重度排序的违背项

### P0 — 直接破坏「每个功能唯一入口/出口」且在真实流量路径上

#### P0-1　Runtime 公开入口面存在 13 个零调用者兼容包装（入口膨胀）

`hub_v1/codecs/*/` 四协议共 32 个 `pub async fn execute_v3_*_relay_runtime*`，生产代码（非测试）调用统计如下（定义处自减 1）：

**零生产调用者（13 个）**
- `gemini_relay_runtime.rs`：`execute_v3_gemini_relay_runtime`（:169）、`execute_v3_gemini_relay_runtime_with_default_transport_provider_health`（:138）
- `anthropic_relay_runtime.rs`：`execute_v3_anthropic_relay_runtime`（:339）、`_with_default_transport_provider_health`（:84）、`_with_default_transport_client_headers_provider_health`（:113）、`execute_v3_anthropic_relay_dry_run_runtime`（dry-run 组）
- `openai_chat_relay_runtime.rs`：`execute_v3_openai_chat_relay_runtime`（:176）、`_with_provider_health`（:190）、`_with_default_transport_provider_health`（:128）
- `responses_relay_runtime.rs`：`execute_v3_responses_relay_runtime`（:192）、`_with_transport_health`（:206）、`_with_retry_policy`（:425）、`_with_health_and_retry_policy`（:450）（后两个仅测试用）

**唯一真实入口**（Server 侧实际调用）：`execute_v3_{gemini,anthropic,openai_chat}_relay_runtime_with_active_keys` + `execute_v3_responses_relay_runtime_with_default_transport_health`（`server/src/handlers/non_responses.rs:106/237/367`、`endpoint_handlers.rs:466`、`websocket.rs:394/409`）。

违背点：同层内同一功能（协议 relay 执行）暴露 6–8 个组合变体，每新增一个横切能力就追加 `_with_x_and_y` 后缀，而不是把变化点收敛到一个配置对象。

#### P0-2　客户端 SSE 帧字节存在第二、第三处手写生产者

唯一真源声明在 `hub_v1/server_resp_outbound_06_client_frame.rs:37`（`seal_done_sentinel`）/`:41`（`encode_sse_data`）。但生产代码中仍有：

- `provider-responses/src/transport/websocket.rs:281`：`Bytes::from_static(b"data: [DONE]\n\n")` —— provider 侧 WS→SSE 适配自造终结帧
- `provider-responses/src/transport/websocket.rs:585`：`format!("event: {event_type}\ndata: {data}\n\n")` —— 自造事件帧
- `debug/src/flight_record_sanitize.rs:258-261`：再次识别/重写 `data: [DONE]`

违背点：同一语义（SSE 帧字节格式）在 runtime 之外有两处独立实现，`[DONE]` 关键字面量共 2 处真源、`event:/data:` 手写 2 处。这是「同层功能未收口到唯一出口」。

#### P0-3　Server 域越过 Runtime 唯一入口，直接调用 Error01 构造函数（3 处）

- `server/src/handlers/health_meta.rs:24`：`record_v3_transport_disconnect_cancelled` 内 `build_v3_error_01_source_raised(...)`
- `server/src/console/impl_bulk.rs:1144`：`build_v3_error_01_source_raised_external(...)`（SSE 缺终态）
- `server/src/lib.rs:1426/1477/1506/1527` 与 `endpoint_handlers.rs:86/190/213/231` 使用的是正确的 `project_v3_server_boundary_error_via_sdk`，说明**同类问题已有唯一入口，只是两处漏网**

违背点：层次间唯一入口被旁路——Server 不应构造 Error01，只能通过 `foundation::project_v3_*_error_via_sdk` 进入。

#### P0-4　Err01 存在「裸构造函数 / 算子入口」双入口，且生产主要走裸构造函数

- 算子入口：`operation_runner/operators/err01_source_raised.rs:18 run_v3_err01_source_raised_operator`（走 `ErrorStage::Source` 编译图切片）
- 生产调用算子入口的只有 4 处：`gemini_relay_runtime.rs:851`、`responses_relay_runtime_inner.rs:595`、`openai_chat_relay_runtime.rs:608`、`kernel/direct_runtime_helpers.rs:189`
- 生产**直接调裸构造函数**的（非 `#[cfg(test)]`）：
  - `kernel/direct_runtime_helpers.rs:198/206/225`
  - `kernel/direct_runtime_helpers_stream.rs:1448`（`sdk_fault_leaf_source`）`/2516`（`debug_error_output`）
  - `nodes.rs:667/690/704/714/748`（`build_v3_execution_11_protocol_decision_from_v3_target_10`）
  - `operation_runner/request_ingress.rs:40`、`operation_runner/resolve_target.rs:230`、`operation_runner/plan_execution.rs:594`
  - `provider_failure_runtime_policy.rs:207/213/223/248/279`

违背点：`nodes.rs` 更是**下层反向**构造上层错误类型——`nodes` 是请求/响应节点层，却 `use crate::hub_v1::`（13 处），并直接产出 `V3Error01SourceRaised`。算子化只剩「有图在跑」，而**入口并不唯一**，任何新来源都可能绕过图。

#### P0-5　客户端 SSE 尝试封口有 6 个并列 owner（唯一出口缺失）

`V3CommittedClientSseBuilder::with_budget` + `mark_last_frame_as_terminal` + `seal_after_validated_terminal` 三连在**生产代码**中出现在 6 处：

| # | 位置 | 场景 | 预算来源 |
| --- | --- | --- | --- |
| 1 | `hub_v1/skeleton/relay_runtime_core.rs:2586/2604/72` | Relay 整次尝试封口（外层） | 真实 `attempt_budget`（`:1381`） |
| 2 | `hub_v1/codecs/gemini/gemini_relay_runtime.rs:641/647/650` | Gemini 单帧投影 | **`process_default()`**（`:642`） |
| 3 | `hub_v1/codecs/responses/responses_relay_runtime.rs:1099/1105/1110` | Responses 语义帧重封 | 传入 budget（`:1000` 的 `_with_budget`） |
| 4 | `hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:107/117/122` | Anthropic 帧封口 | `_with_budget` 传入 |
| 5 | `kernel/direct_runtime_helpers_stream.rs:283/342/462` | Direct SSE 尝试 | 真实 budget |
| 6 | `kernel/direct_kernel_entrypoints.rs:590/598/601`（`rebuild_direct_committed_sse`） | Direct 已投递帧重建 | 真实 budget |

`execution_control.rs:595` 明确写着 `process_default()` 仅限「Synthetic protocol projections and tests only. Request execution must use from_manifest」。**第 2 条在原生 Gemini 流的生产主路径上**（`enqueue_sse_client_chunks:1022` → `gemini_relay_runtime.rs:403`），且外层 Runtime 又对整次尝试封一次：Gemini wire 流式下总计 **N+1 次** `ResponseStage::Frame` 执行、**2 套预算**、`Bytes→Vec<u8>` 多一次复制（`:405`、`:903`）。Gemini 的非 wire 单帧分支同样复用该函数（`:403` 同路径的不同上游协议）。

> 结论：SSE 尝试的「谁封口」在 6 处各自实现，其中 1 处使用了源码明确禁止的生产默认预算。这是本审计中**唯一带资源语义风险**的项（尝试预算与外层不一致 → 内层可能先于真实预算放行，或超限后回退成 `String` 错误再被上游分类）。

#### P0-6　层间双向依赖（144 : 3）与 `shared_parts ↔ hub_v1` 循环

`kernel → hub_v1` 生产引用 **144** 处（`kernel/direct_runtime_helpers_stream.rs` 47 处、`v3_direct_core.rs` 20+ 处）；`hub_v1 → kernel` 3 处：

- `hub_v1/codecs/responses/responses_relay_types.rs:99`：`pub(crate) refill_prefix: crate::kernel::V3ResponsesRefillPrefix`
- `hub_v1/codecs/responses/responses_relay_runtime_inner.rs:619`：`crate::kernel::protocol_candidate_keys_for_decision_mode(...)`
- `hub_v1/codecs/responses/responses_relay_runtime.rs:410`：`crate::kernel::V3ResponsesRefillPrefix`

另有 `shared_parts → hub_v1` 18 处、`hub_v1 → shared_parts` 30 处，构成循环。分层职责（Direct kernel / Relay skeleton / 共享部分）已无法用依赖方向表达。

### P1 — 模块内同义重复实现，功能未向唯一算子收口

#### P1-1　Responses Relay 自建骨架，绕过 `V3RelayProtocolCodec`

- 通用骨架：`relay_runtime_core.rs:1173 execute_v3_relay_runtime_core`，由 Gemini（`:208`）、Anthropic（`anthropic_relay_runtime.rs:847/882`）、OpenAI Chat（`:243`）实现 codec 后复用
- Responses：`execute_v3_relay_runtime_core` / `V3RelayProtocolCodec` 在其两个文件中 **0 次引用**；自己实现 `loop {` 重试环（`responses_relay_runtime.rs:268`）、自己的 refill 环（`responses_relay_runtime_inner.rs:517`）、自己的失败投影（`hub_v1/responses_relay_failures.rs`，1537 行，含 `provider_failure_output:681`、`error_output:749`、`local_error_output_from_projection:777`）
- 但两者又共用 `provider_failure_runtime_policy::V3RelayProviderFailurePolicyState`（`:615`）与 `terminalize_provider_failure`（12 处调用），说明**策略已共享而编排未共享**

后果：`Approach` 语义（一次尝试何时算完成、失败如何回到策略）存在两套实现，任何对尝试生命周期的修改需改两处。

#### P1-2　四协议 codec 23 组同名函数各自实现

`hub_v1/codecs/{gemini,anthropic,openai_chat}` 中同名同义函数（≥3 个协议各实现一次）：

```
from / is_sse / into_v3_resp_15_client_payload / fix(fmt) / wire_protocol /
request_hook_profile / provider_http_failure / model_from_endpoint_path /
validate_client_payload / project_json_response / build_sse_outcome / project_sse /
assemble_json_output / assemble_sse_output / assemble_failure_output / provider_failure_output /
validate_provider_error / require_object / new
```

其中 `assemble_failure_output` 三个实现全部是「转调各自局部的 `provider_failure_output`」，而三份 `provider_failure_output`（`gemini:1061`、`anthropic_helpers:409`、`openai_chat_relay_failure_output:3`）输出结构（`status: 599` + `terminal_disposition` + `diagnostic_source/cause`）几乎逐字相同；`responses_relay_failures.rs:681` 是第四份。**`status: 599` 字面量在生产代码出现 8 处**（gemini 2 / anthropic 3 / openai_chat 2 / responses 2 … 按文件计）。

#### P1-3　Provider 失败 → 终态投影有两条语义等价路径

- `hub_v1/skeleton/relay_runtime_shared.rs:1164 terminalize_provider_failure` / `:1109 terminalize_provider_failure_with_source`
- `provider_failure_runtime_policy.rs:295 finish_v3_relay_error_projection`

两者都会产出 `V3ProviderTerminalDisposition::ProjectExternalHttp(witness)`（构造点共 6 处生产位置：gemini 1167、anthropic 821/837、openai_chat 279、responses 954/1160）。requirement v10 的「最后一个合格 Provider 真实 HTTP 证据才投影」判定散落在 6 处分支中，没有唯一判定函数。

#### P1-4　`hub_v1` 扁平挂载 40 个 `#[path]` 模块 + 28 个 `pub use *`

`hub_v1.rs`（213 行）用 `#[path = "hub_v1/..."]` 把 `codecs/`、`operators/`、`sse_trees/`、`skeleton/` 下的 40 个文件直接拉平到 `hub_v1` 命名空间，并对其中 28 个模块 `pub use module::*`；`codecs/` 目录本身**没有 `mod.rs`**，只有 `hub_v1.rs` 里的 `#[path]` 全限定。

后果：
1. `hub_v1` 的公开面 = 40 个文件公开项的并集，无法从模块结构判断题文件归属；
2. `use super::*`（139 处）与 `use crate::*`（21 处，全部在 server）使「谁在调用谁」不可静态推断；
3. 新增 codec 文件必须同时改 `hub_v1.rs` 的 `#[path]` 与 `pub use`，是手工注册点。

#### P1-5　`kernel.rs` 用 `include!` 把 4 个文件拼进同一模块作用域

`kernel.rs:83-84`（`direct_kernel_entrypoints.rs`、`direct_state.rs`）、`:2002-2003`（`direct_runtime_helpers.rs`、`v3_direct_core.rs`）。同类 `include!` 还出现在 `provider_failure_runtime_policy.rs:1419/1420/2568/2569/2636/2638`、`config/validate.rs:823/1602`、`provider-responses/health.rs:2713-2714`、`config/types.rs:1449`。

后果：模块边界在源码层面不存在（同一 `mod` 内共享私有项），无法做单向依赖检查，也无法在代码检索/symbol 工具中定位真实定义文件（定义显示在 `kernel.rs`）。

#### P1-6　`nodes.rs` 承担了不该属于「节点层」的职责并反向依赖

`nodes.rs`（759 行、18 个 `pub fn`）中 `build_v3_execution_11_protocol_decision_from_v3_target_10`（:656）内含 5 处 Error01 构造与协议字符串解析（`entry_protocol_wire_protocol:727` 手写 `"openai_responses"/"anthropic-messages"/"chat-completions"` 映射），同时 `use crate::hub_v1::{V3HubProviderWireProtocol, V3ToolThinkingTurnContext, ...}`（13 处）。

违背点：协议枚举的真源在 `hub_v1/common.rs:50`，节点层反向持有它 → 分层方向倒置。

#### P1-7　`executors.rs` 是已废弃的第三套 dispatch（4 个入口 3 个零调用）

`server/src/executors.rs:31/38/51/58/85` 定义 5 个 `execute_v3_*_request`；其中 `execute_v3_openai_chat_completions_request`、`execute_v3_gemini_generate_content_request`、`execute_v3_responses_relay_request`、`execute_v3_anthropic_messages_request_with_client_headers` 生产调用 **0**（只有 `v3-anthropic-relay-driver.rs:35` 用第一个）。真实 dispatch 在 `handlers/non_responses.rs`（3 处直连 runtime）与 `endpoint_handlers.rs:466`。

#### P1-8　`routecodex-v3-retention` crate 零消费者

`Cargo.toml:15` 登记为 workspace member、`:69` 登记为 workspace 依赖，但 19 个 crate 中无一在自身 `Cargo.toml` / 源码中引用它（`BoundedTtlMap`、`DiskRingQuota` 全仓 0 引用）。`config/src/types.rs:259/1358` 的 `retention` 字段属于配置 schema，与此 crate 无关。

#### P1-9　`hub_v1/sse_trees` 内三个模块病态

- `openai_chat_sse_tree.rs`（53.7 KB）只导出 `V3OpenAiChatSseReducerState`（`provider_stream_materialization.rs:514`、`direct_client_sse_collapse.rs:15` 各用一次），其余 38 个导出项全仓零生产引用
- `responses_sse_tree_projection.rs` 由 `responses_sse_tree.rs:1674-1676` `pub use *` 再导出，但外部无任何符号使用（仅转发）
- `stream_transducer.rs` 的 `SseStreamTransducer` 与 `sse_object_pipeline::SseObjectFrame`（`:204`）职责重叠：两者都在把 validated frame 转成语义对象，前者用于 Responses/OpenAI（`provider_stream_materialization.rs:16/215/351/509`），后者用于 Responses/OpenAI（`responses_provider_event_codec.rs:104/551`、`openai_chat_relay_runtime.rs:785/805`）**同一协议内两套解码状态机并存**

#### P1-10　`hub_v1` 双目录并存：`provider_*_0N_*.rs`（阶段文件）与 `operators/*`（算子目录）

`hub_v1/` 下平铺 `req_inbound_01…req_outbound_07…provider_req_compat_06…provider_req_outbound_08/09…provider_resp_inbound_01…resp_outbound_05/06`（阶段命名），同时存在 `operators/{chat_process_resp, outbound_format, provider_compat}`。同一阶段（如 provider request compat）在 `provider_req_compat_06_provider_compat.rs:61` 与 `operators/provider_compat/provider_attempt_business_content.rs` 各有实现入口。

### P2 — 结构性债务，未直接影响单次请求正确性

- **P2-1** `hub_v1/resp_chat_process_03_governed.rs` 3242 行 / 78 个 fn，混合了 resp03 治理、chat-process refill 决策（`:435`）、refill 请求构造（`:569`）、refill 累积（`:938/964/1036/1078`）、hook 注册（`:1392`）五类职责。
- **P2-2** `relay_runtime_shared.rs` 35 个 `pub fn` 平铺（provider_failure 6 个变体、terminalize 2 个变体、error_output 1 个），`relay_runtime_core.rs` 3075 行 + 18 方法 trait；`V3DirectProtocolCodec` 亦 18 方法（`kernel/v3_direct_protocol_codec.rs`），后者是合理接口尺寸，前者把骨架与工具函数混在同一模块。
- **P2-3** `provider_failure_runtime_policy/` 目录 + 6 个同前缀文件（`.rs`、`_configured`、`_events`、`_health`、`_precool_hold`、`_cooldown_rescue`、`_probe_lifecycle`）通过 `include!` 拼进同一模块——目录与文件两套命名并存。
- **P2-4** 测试代码内嵌生产模块：runtime `src/` 下 `*_tests.rs` 57 个 + `tests/` 26 个，共 44,746 行（生产 98,265 行）；`codecs/responses/` 目录 20 个文件里 9 个是测试。
- **P2-5** `routecodex-v3-server` 有 3 套请求处理肌理并存：`endpoint_handlers.rs`（真实入口）、`handlers/non_responses.rs`（真实分支）、`executors.rs`（半废弃）、`frames/{http_json,ws_frames,sse_frames}.rs`（输出构造）；同一语义（错误响应）在 `frames/http_json.rs:500/511` 两个函数。
- **P2-6** `routecodex-v3-config` 与 `routecodex-v3-config-mgmt` 的 `store.rs` 双侧存在：前者 `V3ConfigStore`（`config/src/store.rs`），后者 `config_mgmt/src/store.rs` 复用前者但自带 revision 层（符合分层），然而 `config/src/lib.rs:83-115` 把 `parse→validate→build→publish→compile` 五个阶段全量 `pub` 到 crate 根，管理侧与运行侧都可直接调任意阶段，阶段顺序无门禁。

### P3 — 命名/表达噪声，建议随相关改动顺手收敛

- `routecodex-v3-sse/src/lib.rs:205` 与 `:209` 同名同义双入口：`build_sse_transport_in_01_raw_chunk` 与 `build_v3_sse_transport_in_01_raw_chunk`（后者纯转发），生产代码 2 个都用（`stream_transducer_tests` 用前者、runtime 生产用后者）。
- `hub_v1/codecs/responses/responses_relay_runtime.rs:972 build_v3_runtime_sse_json_frame` 与 `FrameCommittedClientResponseJsonOperator::encode_sse_event`（`server_resp_outbound_06_client_frame.rs:45`）同为「按字段重建 SSE 帧」，前者仅供 Responses 使用。
- `relay_runtime_core.rs` 内 `fn error_output` 与 `kernel/direct_runtime_helpers_stream.rs:1584 error_output` 同名不同义（各 1 个语义），易误读。
- `AppSdk` 侧 `provider-compat-core` 91 个 `pub fn`、`health.rs` 2721 行、`transport.rs` 2395 行，粒度与 runtime 其他模块不一致。

---

## 三、修复顺序建议（按上面的运行风险与收敛收益排序）

1. **P0-5（Gemini 双封口/双预算）** —— 先做，因为它同时消除资源语义风险与两个 owner。落点：`gemini_relay_runtime.rs:634-654` 只产出语义帧，封口上移到 `relay_runtime_core.rs:2586` 的外层 builder；`process_default()` 在 `hub_v1` 生产路径清零（`execution_control.rs:595` 的注释即验收条文）。验收：单次尝试 `ResponseStage::Frame` 调用 = 1、`grep process_default hub_v1/` = 0、`gemini_sse_attempt_public` 补多帧单 chunk / 紧预算 / 错误前缀隔离。
2. **P0-3（Server 直调 Error01）** —— 2 处改成 `project_v3_server_boundary_error_via_sdk`，`grep -rn "routecodex_v3_error::build_v3_error_01" server/src` = 0。
3. **P0-4 + P1-6（Err01 双入口 + nodes 反向依赖）** —— `nodes.rs` 的 5 处、`resolve_target/request_ingress/plan_execution` 的 3 处、`direct_runtime_helpers*` 的 4 处全部改走 `run_v3_err01_source_raised_operator`（或其 typed wrapper），并给门禁加「生产路径禁止出现 `routecodex_v3_error::build_v3_error_01_*`」断言（现有门禁 `verify-v3-operation-runner-dagpipe.mjs:1472-1528` 只校验图结构，不校验调用点）。
4. **P0-2（SSE 字节第二生产者）** —— provider WS→SSE 适配改为构造 validated frame 后走 `build_v3_sse_transport_out_04_*`；`debug` 侧只做识别不做重写。
5. **P0-1 + P1-7（入口膨胀 + 废弃 dispatch）** —— 每协议只保留 1 个 `..._with(manifest, input, options: V3XxxRuntimeOptions)` 入口，把 `provider_health / handoff / active_keys / execution_mode / client_headers / transport` 收进一个 options 结构；删除 13 个零调用包装与 `executors.rs` 的 4 个零调用函数。
6. **P0-6（层间循环）** —— 把 `V3HubProviderWireProtocol` / `V3ToolThinkingTurnContext` 下沉到独立 `protocol_types`（或 `nodes` 依赖 `sse` 层），`hub_v1 → kernel` 的 3 处 refill 前缀类型改为选项层注入；`shared_parts` 只允许被上游引用。
7. **P1-1（Responses 骨架统一）** —— 把 Responses 的 attempt loop / refill loop / failure projection 收敛为 `V3ResponsesRelayCodec: V3RelayProtocolCodec`，删除 `responses_relay_failures.rs` 的 4 个重复投影函数。此项改动面最大，建议单独一批、单独评审。
8. **P1-2 / P1-3（失败投影唯一化）** —— 新增 `build_v3_relay_provider_failure_output(failure, protocol, trace) -> V3RelayFailureOutput`，四协议只保留 wire 差异（body 形状、`error.type` vs `error.code`），`ProjectExternalHttp` 判定收敛到 `provider_failure_runtime_policy` 单函数。
9. **P1-4 / P1-5 / P1-10（模块肌理）** —— `codecs/` 各加 `mod.rs`、删除 `hub_v1.rs` 的 40 个 `#[path]` 与 28 个 `pub use *`；`kernel.rs` / `provider_failure_runtime_policy.rs` 的 `include!` 改为正常 `mod` + 显式 `use`。此项纯结构，风险低但需一次性完成，否则半途状态更差。
10. **P1-8 / P1-9 / P2 / P3** —— 删除 orphan crate 与死导出、拆 `resp_chat_process_03_governed.rs`、收敛测试目录，随上述改动批次顺手做。

## 四、验收口径（建议）

| 项 | 可机检断言 |
| --- | --- |
| 唯一出口（SSE 帧字节） | `grep -rn 'data: \|\[DONE\]' v3/crates/*/src --include=*.rs` 生产命中仅 `server_resp_outbound_06_client_frame.rs` 与 sse crate 的帧构造 |
| 唯一出口（尝试封口） | `grep -rn seal_after_validated_terminal v3/crates/routecodex-v3-runtime/src` 生产命中数 = 1（Relay）+ 1（Direct）或收敛为 1 |
| 唯一预算 | `grep -rn "process_default()" v3/crates/routecodex-v3-runtime/src/hub_v1` = 0 |
| 唯一入口（relay） | 每协议 `pub async fn execute_v3_*_relay_runtime` ≤ 1，其余为 `pub(crate)` |
| 层间单向 | `crate::hub_v1::` in `kernel/**` 与 `crate::kernel::` in `hub_v1/**` 不同时非零；`nodes` 不引用 `hub_v1` |
| Error01 单入口 | `grep -rn "build_v3_error_01_" v3/crates/*/src` 生产命中仅 `routecodex-v3-error` 定义处与 `operators/err01_source_raised.rs` |
| 模块边界 | `hub_v1.rs` 无 `#[path]`、无 `pub use *`；`kernel.rs` 无 `include!` |

## 五、边界说明

- 本审计只看 `origin/main`。本地 `codex/v3-gemini-sse-single-frame-20261205` 的 Gemini 单帧改造**尚未合入**，其 `935a6d66cb` 提交的说明相当于「为保留预算/字节校验而回退到单帧自封」，与该分支最初目标（单帧不再自封）相反，合入前需要单独裁决（不属本审计范围）。
- 请求链九阶段、`operation_runner/precompiled.rs` 的切片 API（`run_precompiled_request_ingress/planning/outbound`、`run_precompiled_response_graph`、`run_precompiled_normalized_response_graph`、`run_precompiled_error_02_to_05`）**结构上是干净的**，可作为后续收口的样板：入口按生命周期切片、算子按阶段注册、图在编译期一次装订。
- 未运行任何构建/测试；所有数字来自源码静态统计（Python 脚本按 `#[cfg(test)] mod` 与 `tests/` 路径排除后计数）。
