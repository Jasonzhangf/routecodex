# BUG-0015 层间循环遗留 —— 只读判据 + 分阶段搬迁方案（零生产代码改动）

- 票：tkt-user-0017 / BUG `BUG-proj--Users-fanzha-0015`
- 基线：`origin/main a4b9b37d85f789f06f2ca61b695fd8533ab52fe4`（`git rev-parse HEAD` == `git rev-parse origin/main`）
- 只读工作树：`/tmp/bug0015-audit-63748`（`git worktree add --detach ... a4b9b37d8`）
- 口径：`/Users/fanzhang/github/routecodex` 与 `/Users/fanzhang/Documents/github/routecodex` 为同一 inode（`stat -f '%i'` 均为 `156994226`）
- 本轮零生产代码改动、零 push、零 PR。

---

## 0. 结论先行（五条判定）

| # | 判定 | 依据 |
|---|---|---|
| J1 | 原审计主张的 8 组「双向循环」**全部成立**，且是**生产代码**双向（非测试独有） | §2 表 P 列，20 条边 prod 计数均 > 0 |
| J2 | 但 `shared_parts` 不是「L0 基元层」，它是**混合层**：`stream_idle_budget.rs` 是 L0 基元，`protocol_helpers.rs`/`sse_observation.rs` 是 L2 算子级 | §1 + §4.1 |
| J3 | `hub_v1 ↔ nodes` 是真环，但 `hub_v1 → nodes` 的 **80%（36/45）是经 `nodes` 门面转发的 `execution_control` 类型**，真源在 `execution_control.rs`；`nodes` 只是二次转发者 | §3.3 |
| J4 | 「五层 DAG（L0 primitives ← L1 policy_and_operators ← L2 operation_runner ← L3 codecs ← L4 skeleton & hooks）」**与代码实际不符**：真实拓扑是 1 个 14 模块大 SCC + 4 个 2-cycle，`hub_v1` 同时是 L3 codecs 与 L4 skeleton 的宿主 | §4.2 / §4.3 |
| J5 | `V3HubProviderWireProtocol` 不需要「下沉到第三个业务层」——`protocol_tables.rs`（921 行、零 `crate::` 出边）已是天然的 L0 协议契约宿主 | §5.1 |

---

## 1. 层定义依据（先定层，才谈环）

`v3-runtime-module-registry.yml` 只有 `module_id / owner_feature_id / owned_paths`，**无任何 layer 字段**（`rg -n "layer|tier|level" docs/architecture/v3-runtime-module-registry.yml` = 0 命中）。现有设计文档 `docs/design/v3-routecodex-rust-module-boundaries.md` 只有 **crate 级** ownership，没有 runtime 内模块分层。

因此本轮以**实测出边**（生产代码 `crate::<mod>::` 引用）作为层的客观判据，得到「零生产依赖模块」= 事实上的 L0：

```
diagnostics, internal, projection_drop_log, protocol_tables,
provider_error_policy_matching, provider_failure_runtime_policy_configured,
route_policy, runtime_timing, selected_provider_model_binding,
shared_custom_tool_function_sse, sse_object_pipeline, token_estimation
```
（`protocol_tables.rs` 921 行、`rg -n 'crate::' ` = 0 命中，是其中最干净的一个。）

---

## 2. V2 证据：10 组（20 条）边实测明细

复现命令（在只读工作树执行，逐条只读）：

```bash
WT=/tmp/bug0015-audit-63748; RT=$WT/v3/crates/routecodex-v3-runtime/src
# 边计数（生产/测试分离）
rg -n "crate::hub_v1::" $RT/shared_parts --glob '*.rs'
rg -n "crate::shared_parts::" $RT/hub_v1 --glob '*.rs'
rg -n "crate::kernel::" $RT/hub_v1 --glob '*.rs'
rg -n "crate::hub_v1::" $RT/kernel --glob '*.rs'
rg -n "crate::hub_v1::" $RT/nodes.rs
rg -n "crate::nodes::" $RT/hub_v1 --glob '*.rs'
rg -n "crate::operation_runner::" $RT/hub_v1 --glob '*.rs'
rg -n "crate::hub_v1::" $RT/operation_runner --glob '*.rs'
rg -n "crate::hub_v1::" $RT/hooks.rs
rg -n "crate::hooks::" $RT/hub_v1 --glob '*.rs'
rg -n "crate::hooks::" $RT/kernel --glob '*.rs'
rg -n "crate::kernel::" $RT/hooks.rs
rg -n "crate::provider_failure_runtime_policy::" $RT/hub_v1 --glob '*.rs'
rg -n "crate::hub_v1::" $RT/provider_failure_runtime_policy* --glob '*.rs'
rg -n "crate::provider_failure_runtime_policy::" $RT/operation_runner --glob '*.rs'
rg -n "crate::operation_runner::" $RT/provider_failure_runtime_policy* --glob '*.rs'
rg -n "crate::shared_parts::" $RT/operation_runner --glob '*.rs'
rg -n "crate::operation_runner::" $RT/shared_parts --glob '*.rs'
rg -n "crate::shared_parts::" $RT/execution_control.rs
rg -n "crate::execution_control::" $RT/shared_parts --glob '*.rs'
```

判定口径：**`PROD` = 排除 `tests.rs` / `*_tests.rs` / `_tests_extra.rs` / `/tests/` 的文件**；`TEST` 单列，不计入环成立性。

| # | A→B | PROD | TEST | 判定 | 根因类型 |
|---|---|---|---|---|---|
| 1 | `shared_parts → hub_v1` | **18** | 24 | PROD 双向 | ② 契约归属错误（`V3HubProviderWireProtocol` 13 处）+ ③ 合法算子调用（`classify_v3_responses_sse_event`、`v3_provider_json_attempt_has_deliverable_business_content`） |
| 1R | `hub_v1 → shared_parts` | **30** | 0 | 同上 | ③ 合法（`direct_plain_error` 18、`V3DirectSourceError` 3、`direct_internal_error` 3、`*_strip_client_response_id*` 4 等，全是下游用 L0 基元） |
| 2 | `hub_v1 → kernel` | **3** | 0 | PROD 双向 | ② 契约归属错误（编排层持有业务契约被上层消费，**非**越权裸调） |
| 2R | `kernel → hub_v1` | **153** | 44 | 同上 | ① 枚举缺中性层归属（`V3HubEntryProtocol` 12、`V3HubProviderWireProtocol` 11）+ ② 契约（`V3ToolThinkingTurnContext` 6）+ ③ 合法编排调用 |
| 3 | `hub_v1 → nodes` | **49** | 4 | PROD 双向 | **① 幻影边：80%（36/45 符号提及）是 `nodes` 转发 `execution_control` 的 9 个类型**（§3.3） |
| 3R | `nodes → hub_v1` | **13** | 0 | 同上 | ① 枚举缺中性层归属（`V3HubProviderWireProtocol` 8 处）+ ② 契约（`V3ToolThinkingTurnContext` 4 处）+ ③ 合法（`provider_wire_protocol_for_provider_type` 1 处） |
| 4 | `hub_v1 → operation_runner` | **71** | 4 | PROD 双向 | ③ 合法编排（`plan_execution`、`ResponseStage::Frame`、`run_v3_err01_source_raised_operator`、`define_graph_callback_operator!`） |
| 4R | `operation_runner → hub_v1` | **12** | 0 | 同上 | ② 契约（`V3HubProviderWireProtocol` 4）+ ③ 合法（`AdjustProviderPrivateResponseGraphOperator` 等算子类型） |
| 5 | `hooks → hub_v1` | **40** | 0 | PROD 双向 | ② 契约（`V3HubProviderWireProtocol` 14、`V3ProviderCompatProfileId` 3）+ ③ 合法 hook 调用 |
| 5R | `hub_v1 → hooks` | **6** | 0 | 同上 | ③ 合法（`build_v3_provider_error_source` 5、`source_code_for_external_provider_error` 1，全是 hook 提供的 L0 能力） |
| 6 | `kernel → hooks` | **59** | 13 | PROD 双向 | ③ 合法（`register_responses_direct_hooks` 45 次调注册表） |
| 6R | `hooks → kernel` | **2** | 0 | 同上 | ① 类型归属（`V3DirectSseTypedHookCatalog`、`direct_request_key_hooks`，hook 结构体本身定义在 kernel 侧） |
| 7 | `hub_v1 → provider_failure_runtime_policy` | **80** | 1 | PROD 双向 | ③ 合法（error 算子/冷却/健康查询） |
| 7R | `provider_failure_runtime_policy → hub_v1` | **5** | 4 | 同上 | ② 契约（`V3RuntimeProviderFailureObservation` 3、`V3RuntimeProviderFailedAttemptEvidence` 1）+ ③ 合法（`external_http_witness_from_provider_error` 1） |
| 8 | `operation_runner → provider_failure_runtime_policy` | **11** | 11 | PROD 双向 | ③ 合法 + ① 类型（`V3RelayErrorOperatorFault` 5） |
| 8R | `provider_failure_runtime_policy → operation_runner` | **4** | 2 | 同上 | ② 契约（`OperationRunnerError` 2）+ ③ 合法（`run_v3_error_02_to_05_decision_operators_with_target_recovery`） |
| 9 | `operation_runner → shared_parts` | **7** | 0 | PROD 双向 | ③ 合法（`raise_v3_runtime_failure_source`、`direct_plain_error`） |
| 9R | `shared_parts → operation_runner` | **6** | 0 | 同上 | ① 类型归属（`V3Err01SourceInput` 5，`stream_idle_budget.rs` 用算子层枚举）+ ③ 合法（`ResponseStage::Compat.run` 1） |
| 10 | `execution_control → shared_parts` | **3** | 0 | PROD 双向 | ③ 合法（`V3DirectSourceResult` 3） |
| 10R | `shared_parts → execution_control` | **2** | 0 | 同上 | ①② 混合（`V3SharedProviderAttemptSseStream` 2 处：`sse_observation.rs:1`、`protocol_helpers.rs:2`） |

**关键订正（相对既有票面叙述）**：
- 票面写「`shared_parts → hub_v1` 共 3 个文件 42 处」，**42 是含测试的总计数**；生产代码为 **18**（`protocol_helpers.rs` 11 + `sse_observation.rs` 7），`tests.rs` 24 处是测试。
- 票面写「`shared_parts/tests.rs` 24 处」——精确，但需明确它**不构成生产环**。
- `V3HubProviderWireProtocol` 精确计数：`rg -o` = **832**（`routecodex-v3-runtime/src` 内），`rg -c` 按行求和 = 819（同文件多行/一行多次差异）；`v3/crates` 全仓 `-o` = **893**。票面「832 处」与 `-o` 口径一致，可用。

---

## 3. 逐条边的根因分类（含反例）

### 3.1 真根因只有两类

- **① 枚举/纯标识类型缺中性层归属**：`V3HubEntryProtocol`、`V3HubProviderWireProtocol`、`V3HubExecutionMode`、`V3HubInvocationSource`、`V3HubTransportIntent`、`V3ProviderCompatProfileId`、`V3HubResponseNormalizedKind`、`V3HubResponseTerminality`、`V3ChatProcessRefillDisposition`、`V3HubRelayToolKind`、`V3HubResponseToolCall`、`V3HubTargetResolution`、`V3HubRequestSemanticProtocol`、`v3_feature_enabled_for_server`、`v3_tool_thinking_enabled_for_server` —— 全在 `hub_v1/common.rs`（152 行）。
- **② 业务契约定义在编排层**：`V3ResponsesRefillPrefix`、`protocol_candidate_keys_for_decision_mode`（在 `kernel`）；`V3RuntimeStreamObservation`、`V3ProviderResponsesJsonFrameOutcome`、`V3RuntimeProviderFailureObservation`、`V3RuntimeProviderFailedAttemptEvidence`、`V3RuntimeUsageSummary`、`OperationRunnerError`（在 `hub_v1`/`operation_runner`）。

### 3.2 不是环的（严禁改造）

- `hub_v1 → shared_parts`（30）：全是下游消费 L0 错误构造基元 —— 合法。
- `hub_v1 → operation_runner`（71）：编排层调用算子层 —— 合法，且 `operation_runner` 是**算子层**（`define_graph_callback_operator!`、`ResponseStage`、`run_v3_err01_source_raised_operator`）。
- `kernel → hooks`（59）：resident kernel 调 hook 注册表 —— 合法（`module-boundaries` 现有断言已承认这条边，见 `responsesDirectPrepareCallWitness`）。
- `operation_runner → shared_parts`（7）、`execution_control → shared_parts`（3）：上层用 L0 基元 —— 合法。

### 3.3 `hub_v1 ↔ nodes` 是「幻影边」（本轮最重要的新发现）

`nodes.rs` 第 14–25 行只做两件事：

```rust
pub(crate) use crate::execution_control::{V3AttemptBudget, V3AttemptStoreError,
    V3CommittedClientSseBuilder, V3SseAttemptFrame, V3SseFrameDisposition};
pub use crate::execution_control::{V3AttemptSuccessReceipt, V3CommittedClientSseStream,
    V3CommittedSseTerminal, V3RequestExecutionControl};
```

实测（生产、排除测试）`hub_v1 → nodes` 45 处符号提及中：

| 符号 | 真源 | 提及 | 性质 |
|---|---|---|---|
| `V3AttemptBudget` | `execution_control.rs:129` | 9 | 转发 |
| `V3RequestExecutionControl` | `execution_control.rs:140` | 9 | 转发 |
| `V3AttemptSuccessReceipt` | `execution_control.rs` | 6 | 转发 |
| `V3CommittedClientSseStream` | `execution_control.rs:765` | 6 | 转发 |
| `V3AttemptStoreError` | `execution_control.rs` | 4 | 转发 |
| `V3CommittedClientSseBuilder` | `execution_control.rs:938` | 2 | 转发 |
| **小计（转发）** | | **36（80%）** | |
| `V3RequestPurpose` / `estimate_history_turns` / `V3Resp15ClientPayload` / `V3ClientBody` / `V3Execution11ProtocolDecisionMode` | `nodes.rs` 自有 | 9（20%） | 真依赖 |

`nodes` 的 `defs=72 / reexport_only=9`（脚本实测），是**转发占比最高的模块**（另有 `direct_response_hooks` reexport_only=4、`provider_failure_runtime_policy`=2、`kernel`=1，但它们的被转发符号都是同层/下层真源，不构成「上层经门面读下层」的幻影边）。因此 `hub_v1 ↔ nodes` 环的**可消部分 = 36/45**；`nodes → hub_v1` 的 13 处里 8 处是 `V3HubProviderWireProtocol`、4 处是 `V3ToolThinkingTurnContext`（真源 `hub_v1/operators/chat_process_resp/tool_thinking_hooks.rs:6`）、1 处是 `provider_wire_protocol_for_provider_type`。

---

## 4. 全量拓扑实测（不是只测这 10 组）

### 4.1 SCC 结果（生产代码，37 个顶模块）

```
[14] attempt_recovery, direct_response_hooks, execution_control, hooks, hub_v1,
     image_history, kernel, nodes, operation_runner, provider_failure_global_probe,
     provider_failure_runtime_policy, shared_direct_thinking_compat,
     shared_parts, tool_markup
```

即：**raw 审计主张的 8 组只是这个 14 元 SCC 的一个子集**。完整 2-cycle 共 **18 组**（生产双向直连）：

`attempt_recovery↔hub_v1`、`direct_response_hooks↔shared_parts`、`direct_response_hooks↔tool_markup`、`direct_response_hooks↔kernel`、`direct_response_hooks↔hub_v1`、`execution_control↔image_history`、`execution_control↔shared_parts`、`hooks↔kernel`、`hooks↔hub_v1`、`hub_v1↔operation_runner`、`hub_v1↔kernel`、`hub_v1↔shared_parts`、`hub_v1↔image_history`、`hub_v1↔provider_failure_runtime_policy`、`hub_v1↔nodes`、`operation_runner↔provider_failure_runtime_policy`、`operation_runner↔shared_parts`、`provider_failure_global_probe↔provider_failure_runtime_policy`

另有 4 组 3 元环（SCC 内非直连反向）：`shared_parts→tool_markup→direct_response_hooks→shared_parts`、`shared_direct_thinking_compat→tool_markup→direct_response_hooks→shared_direct_thinking_compat`、`provider_failure_global_probe` 系列。

**结论：raw 审计的 8 组 + 本轮 2 组（`shared_parts↔hub_v1`、`hub_v1↔kernel`）= 10 组，只覆盖 18 组 2-cycle 的 55%，且未覆盖 4 组 3 元环。** 这是 `BUG-0015` 范围必须扩到「全量 SCC」的理由，而不是只清 10 组。

### 4.2 五层 DAG 主张核对 —— **不成立**

| 主张 | 实测 | 判定 |
|---|---|---|
| L0 primitives | 存在 15 个零生产出边模块（§1），**但 `shared_parts` 不在其中**（出边 6：`direct_response_hooks`/`execution_control`/`hub_v1`/`operation_runner`/`provider_failure_runtime_policy`/`shared_custom_tool_function_sse`） | ✗ `shared_parts` 不是 L0 |
| L1 policy_and_operators | `operation_runner` 出边 7、`provider_failure_runtime_policy` 出边 7 —— 二者互相引用（2-cycle #16） | ✗ 不是同层 |
| L2 operation_runner | `operation_runner → hub_v1` 12（`V3HubProviderWireProtocol` 4 + 算子类型）→ kernel 级 codecs | ✗ 上穿 L3 |
| L3 codecs | `hub_v1` 一个模块**同时**承载 codecs（`hub_v1/codecs/` 48 文件）、skeleton（`hub_v1/skeleton/` 11 文件）、operators（`hub_v1/operators/`）、sse_trees（`hub_v1/sse_trees/`） | ✗ L3 与 L4 共享一个宿主模块 |
| L4 skeleton & hooks | `hooks` 出边 11，含 `hub_v1`/`kernel`/`nodes`/`operation_runner`/`provider_failure_runtime_policy`；`kernel` 出边 16，含 `hooks`/`hub_v1` | ✗ hooks↔kernel、hooks↔hub_v1 双向 |

**根因**：`hub_v1` 是 127 文件、2544 个定义的**超级模块**，内部分层（codecs/skeleton/operators/sse_trees）**只靠 `#[path]` 挂载，模块层只有 `hub_v1` 一个节点**，所以任何「hub_v1 是 L3」或「hub_v1 是 L4」的二分都必然错。必须先**拆 `hub_v1` 子模块为独立顶模块**，五层 DAG 才可能成立。

`hub_v1` 内部子模块互边实测（生产）：仅 `codecs→skeleton` 2 处、`skeleton→skeleton` 2 处。**内部几乎无环**，说明拆分成本低于外表（§5.4 阶段 0）。

### 4.3 隐性边（会绕过文本 grep 的）

| 机制 | 实测 | 影响 |
|---|---|---|
| `#[path]` 强挂 | `v3/crates` 内 127 处 | `hub_v1.rs:128/132/135/158/161/...` 用 `#[path = "hub_v1/sse_trees/..."] mod X;` 把 `sse_trees/`、`operators/` 挂到 `hub_v1` 根。**按目录路径分层会把这 48+ 文件算成 `hub_v1` 的私有实现**，真实跨层边被吞掉。 |
| `include!` | `v3/crates` 内 24 处；本票相关 2 处：`hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:972 include!("anthropic_relay_runtime_helpers.rs")`、`openai_chat_relay_runtime.rs:1176 include!("openai_chat_relay_runtime_sse.rs")` | 这两个文件**没有 `mod` 声明**，只被 `include!`。按 `mod` 图扫会**完全漏掉** `anthropic_relay_runtime_helpers.rs` 的 7 处 `hub_v1 → shared_parts` 与 7 处 `hub_v1 → provider_failure_runtime_policy`。 |
| crate 根 re-export | `lib.rs:35 pub use hub_v1::*;`、`lib.rs:57 pub use nodes::*;`、`lib.rs:56 pub use image_history::{...}` | 若某处写 `crate::V3CommittedClientSseStream`（不经模块前缀），**模块级 DAG 扫不到**。本轮实测 `hub_v1` 内此类隐式 edge = **0**（9 个 root 导出 kernel 符号均未被 `hub_v1` 以 `crate::<sym>` 形式使用），但门禁必须防住。 |
| `pub use *` 符号泄漏 | `hub_v1.rs` 内 `pub use responses_sse_tree::*;`、`openai_chat_sse_tree::*`、`provider_req_outbound_08_wire_payload::*` 等 | 顶层 `hub_v1::X` 的符号实际定义可能在 `hub_v1/sse_trees/`，按符号真源判层会失真。 |

---

## 5. 中性层归属方案

### 5.1 `V3HubProviderWireProtocol` 下沉目标：**`protocol_tables.rs` 同源的新 `protocol_contract` 模块（同 crate、同层）**

**为什么不是「第三个业务层」**：

1. `protocol_tables.rs` 已经是这个 crate 里**唯一零 `crate::` 出边的协议基础设施**（921 行，`rg -n 'crate::'` = 0）。它承载「协议映射的声明式真源」，语义正是「proto 标识 ↔ 映射」，与 `V3HubProviderWireProtocol` 的语义同族。
2. 它是 `pub mod protocol_tables;`（`lib.rs:14`），**已被 `hub_v1` 以 `crate::protocol_tables::` 消费**，加一个 `protocol_contract` 子模块等于在同一 L0 宿主内落两个只读契约面，**不新增层、不新增 owner**。
3. 真正需要下沉的**不止一个枚举，是 `common.rs` 里 15 个纯标识项**（§3.1 ①）。全量实测跨层消费面：

| 符号 | hub_v1 内 | 外部 PROD | 外部 TEST | 处理 |
|---|---|---|---|---|
| `V3HubProviderWireProtocol` | 602 | 492 | 340 | **阶段 1 必做**（环的直接成因） |
| `V3HubEntryProtocol` | 286 | 172 | 145 | 阶段 2 |
| `V3HubTransportIntent` | 179 | 136 | 45 | 阶段 2 |
| `V3HubInvocationSource` | 70 | 42 | 35 | 阶段 2 |
| `V3HubExecutionMode` | 60 | 49 | 21 | 阶段 2 |
| `V3ProviderCompatProfileId` | 39 | 39 | 6 | 阶段 2（含 `impl` 4 个方法，纯字符串归一，无外部依赖） |
| `V3ChatProcessRefillDisposition` | 27 | 28 | 8 | 阶段 2 |
| `V3HubResponseTerminality` | 18 | 16 | 2 | 阶段 2 |
| `V3HubRelayToolKind` | 18 | 17 | 1 | 阶段 2 |
| `V3HubResponseToolCall` | 10 | 13 | 0 | 阶段 2（纯 DTO） |
| `V3HubTargetResolution` | 18 | 11 | 7 | 阶段 2 |
| `V3HubRequestSemanticProtocol` | 11 | 10 | 1 | 阶段 2 |
| `V3HubOpaquePayload` / `V3HubResponsePayload` | 20 | 19 | 1 | 阶段 2（`Arc<Value>` 包装，纯 L0） |
| `V3HubResponseNormalizedKind` | 9 | 9 | 0 | 阶段 2 |
| `v3_feature_enabled_for_server` / `v3_tool_thinking_enabled_for_server` | 9 | 16 | 0 | 阶段 2（依赖 `routecodex_v3_config::V3Config05ManifestPublished`，属 crate 外依赖，仍在 L0 合法） |

**为什么不是「独立新 crate」**：`V3HubProviderWireProtocol` 的 893 处引用**全部在 `routecodex-v3-runtime` 内**（`rg -l` 84 文件分 crate：84/84 都在 runtime）。新建 crate 只会造出第二个 crate 边界并让 832 处 import 全部重写 → 违反最小必要性，且 `AGENTS.md` 禁止为消计数而造层。

### 5.2 `V3ResponsesRefillPrefix` 的契约上移目标

现状三处定义/持有：

| 位置 | 内容 | 性质 |
|---|---|---|
| `kernel/direct_state.rs:349` | `pub(crate) struct V3ResponsesRefillPrefix { items: Vec<Value>, usage: Option<V3RuntimeUsageSummary> }` | **唯一真源** |
| `kernel/direct_state.rs:317` | `V3ResponsesProtocolRelayHandoff.refill_prefix` 字段 | 编排层持有 |
| `kernel/direct_state.rs:357` | `V3ResponsesProtocolExecutionPlan.refill_prefix` 字段 | 编排层持有 |
| `hub_v1/codecs/responses/responses_relay_types.rs:99` | `V3ResponsesRelayRuntimeSeeds.refill_prefix` | **消费方（唯一的跨层处）** |
| `hub_v1/codecs/responses/responses_relay_runtime.rs:410` | 构造回写 | 消费方 |
| `kernel/direct_kernel_entrypoints.rs:101/:492` | 解构 / 构造 | 同层 |
| `kernel.rs:120` | `pub(crate) use direct_state::V3ResponsesRefillPrefix;` | re-export |

**上移目标**：与 `V3RuntimeUsageSummary` 一起移到中性契约层（`protocol_contract` 或 `shared_parts/stream_idle_budget.rs` 旁的独立 `refill_contract` 子模块）。

**关键约束（不可违反）**：
- `usage` 字段类型 `V3RuntimeUsageSummary` 真源在 `hub_v1/codecs/responses/responses_relay_types.rs:191`，字段全是 `Option<u64>`（7 个数值字段）—— 必须**同时上移**，否则 `V3ResponsesRefillPrefix` 上移后仍指向 `hub_v1`，环不变。
- `hub_v1 → kernel` 3 处里 `protocol_candidate_keys_for_decision_mode`（`kernel/direct_protocol_plan.rs:300`）依赖 `routecodex_v3_target::V3Target09CandidateSetExpanded`、`V3Execution11ProtocolDecisionMode`（`nodes`）、`crate::shared_parts::V3DirectSourceResult`。**它上移前必须先完成 §5.1 阶段 2（`V3Execution11ProtocolDecisionMode` 相关枚举归位）**，否则上移只是把 import 从 `kernel` 换成 `nodes`，环不动。
- `relay_runtime_seeds()`（`kernel/direct_state.rs:332/:394`）的交接语义**保持不变**，签名不变，只是字段类型路径从 `crate::kernel::V3ResponsesRefillPrefix` 改为中性路径。

### 5.3 re-export 兼容垫片：生命周期与自证

**做法**（每阶段只对 1 个符号启用）：

```rust
// hub_v1.rs 或 hub_v1/common.rs（阶段 1 临时垫片，带退出票号）
pub use crate::protocol_contract::V3HubProviderWireProtocol;   // 旧路径 crate::hub_v1::V3HubProviderWireProtocol 仍可用
```

**为什么这不是新的转发层**（三条可证伪判据，必须全部成立）：

1. **零新增语义**：垫片行内只有 `pub use`，无 `fn`、无 `type`、无 `struct`。判据：`rg -n "pub use crate::protocol_contract::" hub_v1.rs` 命中行的右值为单一标识符（无 `{`、无 `=`、无 `fn`）。
2. **单真源**：`V3HubProviderWireProtocol` 全仓 `pub enum` 定义数 = **1**。判据：`rg -c "^pub enum V3HubProviderWireProtocol" v3/crates` 输出 1。阶段代码合入后此判据必须由门禁自动断言（§6.3 G3）。
3. **可机械删除**：删除垫片行 + 全局 `crate::hub_v1::V3HubProviderWireProtocol` → `crate::protocol_contract::V3HubProviderWireProtocol` 替换后，`cargo check` 必须 0 error。这意味着垫片不承担任何运行时转换职责。

**退出条件（三条全部满足才删）**：
- `rg -c "crate::hub_v1::V3HubProviderWireProtocol" v3/crates` == 0；
- `rg -c "crate::hub_v1::V3HubEntryProtocol|crate::hub_v1::V3HubTransportIntent|..."`（阶段 2 全部符号）== 0；
- 删除垫片后 `cargo check -p routecodex-v3-runtime` 与 `cargo test -p routecodex-v3-runtime --lib` 全绿。
- **垫片存活期上限 = 1 个阶段**（阶段 N 引入、阶段 N 的引用替换完成即删），禁止跨阶段累积。票号写进行尾注释。

### 5.4 `hub_v1` 超级模块的拆分（前置，不是旁支）

五层 DAG 成立的必要条件是 `hub_v1` 内部按职责拆成独立顶模块。实测内部几乎无环（`codecs→skeleton` 仅 2 处），可行：

| 目标顶模块 | 来源 | 依据 |
|---|---|---|
| `hub_codecs` | `hub_v1/codecs/**`（48 文件） | 已通过 `#[path]` 挂载，物理目录独立 |
| `hub_skeleton` | `hub_v1/skeleton/**`（11 文件） | 同上 |
| `hub_operators` | `hub_v1/operators/**` | 同上 |
| `hub_sse_trees` | `hub_v1/sse_trees/**`（12 文件） | 同上 |
| `hub_v1`（保留） | `hub_v1.rs` 的 40+ 顶层节点文件 | 生命周期节点编排 |

**这一步属 BUG-0015 主线**（不拆则无层可判、无环可断），但**必须晚于 PR #740 合流**（见 §7 前置）。

---

## 6. 门禁设计：`module-boundaries` 增加「零双向环」断言

### 6.1 层定义（声明式，不猜）

新增 `docs/architecture/v3-runtime-layer-registry.yml`（与 `v3-runtime-module-registry.yml` 同风格，单真源）：

```yaml
version: 1
status: active
# 层号越小越底层；同一层内禁止跨模块引用，只能向下引用层号更小的模块。
layers:
  - layer: 0
    id: v3.runtime.l0_primitives
    modules: [protocol_contract, protocol_tables, route_policy, token_estimation,
              runtime_timing, projection_drop_log, selected_provider_model_binding,
              provider_error_policy_matching, shared_custom_tool_function_sse,
              sse_object_pipeline, diagnostics, internal]
  - layer: 1
    id: v3.runtime.l1_kernel_primitives
    modules: [execution_control, shared_parts, tool_markup, shared_direct_thinking_compat]
  - layer: 2
    id: v3.runtime.l2_operators
    modules: [operation_runner, provider_failure_runtime_policy,
              provider_failure_global_probe, provider_failure_runtime_policy_health,
              provider_failure_runtime_policy_events, provider_failure_runtime_policy_configured,
              provider_action_gate, provider_cooldown_rescue, provider_precool_hold,
              provider_probe_lifecycle, attempt_recovery, image_history]
  - layer: 3
    id: v3.runtime.l3_hooks_and_policy
    modules: [hooks, direct_response_hooks, nodes, foundation]
  - layer: 4
    id: v3.runtime.l4_codecs_and_skeleton
    modules: [hub_codecs, hub_sse_trees, hub_operators, hub_skeleton]
  - layer: 5
    id: v3.runtime.l5_orchestration
    modules: [hub_v1, kernel, routing_topology]
```

**必须同时声明的两条豁免**（否则门禁必然红）：

```yaml
exemptions:
  - id: kernel-hooks-registration
    from: kernel
    to: hooks
    symbols: [register_responses_direct_hooks, V3HookRegistry,
              V3DirectCompleteResponseError, direct_complete_response_error_source,
              responses_direct_prepare_before_send, run_direct_wire_in_outbound_graph,
              chat_direct_outbound_hooks, chat_direct_response_projection_hook,
              build_v3_provider_error_source]
    reason: resident kernel 通过 hook 注册表接入静态 hook，是 module-boundaries 现有
            responsesDirectPrepareCallWitness 已承认的合法边；hooks 不持有编排状态。
  - id: hooks-typed-catalog
    from: hooks
    to: kernel
    symbols: [V3DirectSseTypedHookCatalog, direct_request_key_hooks]
    reason: hook 结构体真源在 kernel，属类型归属缺失，随阶段 3 归位后删除本豁免。
```

### 6.1bis 关键订正：**严禁**把门禁做成「严格单向五层 DAG」

本轮用 §6.1 层表对当前基线做了**实测模拟**（生产边、排除测试）：

```
生产边总数 = 105     违规（向上或同层）= 43
  L5 kernel -> L5 hub_v1 (153)
  L3 hooks -> L5 hub_v1 (40)
  L1 shared_parts -> L5 hub_v1 (18)
  L2 operation_runner -> L3 nodes (15)
  L3 nodes -> L5 hub_v1 (13)
  L2 operation_runner -> L5 hub_v1 (12)
  L2 operation_runner -> L2 provider_failure_runtime_policy (11)
  L1 shared_parts -> L2 operation_runner (6)
  ... 共 43 条
```

**其中大量是正常同层协作**：`operation_runner ↔ provider_failure_runtime_policy`（算子层内部协作，本票判定为合法）、`provider_failure_runtime_policy_health/events/probe_lifecycle → provider_failure_runtime_policy`（policy 子模块集群）、`hooks ↔ direct_response_hooks`、`foundation → nodes`。

**结论（写入本票规则，防后人误做）**：
1. 硬门禁**只卡双向环**（`a→b` 且 `b→a`），即票面要求的「零双向环」；**不卡**同层引用、也不卡单向上行引用。
2. §6.1 层表保留为**诊断/期望方向声明**，门禁输出违规时区分两级：
   - `FAIL`（硬）：存在双向环对；
   - `WARN`（软，不 exit 1）：上行/同层单向边 —— 输出清单供后续票收敛，但**不得**阻断合流。
3. 若强行做「严格单向 DAG」，需先拆 `hub_v1`（§5.4）并把 policy 子系统（6 个模块）重组为一个，属**远超本票范围**的架构手术。这也是为什么「五层 DAG 建议」在本轮实测下不成立（§4.2）。

### 6.2 判定算法（伪代码，硬门禁 = 零双向环）

```text
INPUT:  root = v3/crates/routecodex-v3-runtime/src
        layers = v3-runtime-layer-registry.yml
        exemptions = 同上

1. 建模块图 M（不是目录图）
   for each file f in walk(root, "*.rs"):
       owner_mod = resolve_module(f, root)      # 见 2
       code = mask_comments_and_strings(read(f)) # 复用 v3-module-boundaries-lib.mjs 已有实现
       for each hit in regex('/\bcrate::([A-Za-z_]\w*)::([A-Za-z_]\w*)?/g', code):
           dep[owner_mod].add({target: hit[1], symbol: hit[2] ?? null,
                               file: rel(f), line: line_of(hit)})
           # 关键：symbol 为 null 说明是 grouped use / 模块级 re-export 面，必须展开
   # 隐式边：crate 根 re-export
   root_exports = parse_lib_rs_pub_use(root)
   for each hit in regex('/\bcrate::([A-Za-z_]\w*)/g', code):
       if hit[1] in root_exports and hit[1] not in known_modules:
           dep[owner_mod].add({target: root_exports[hit[1]], symbol: hit[1], implicit: true})

2. resolve_module(f, root)  # 必须处理 #[path] 与 include!
   base = first path segment of rel(f, root)   # 如 hub_v1 / kernel / shared_parts
   # (a) #[path] 强挂：在 owner 文件里 grep `#[path = "<rel>"] mod <name>;`
   for each (owner_file, path_attr, mod_name) in scan_path_attrs(root):
       physical = resolve(dirname(owner_file), path_attr)
       if f == physical: return mod_name          # 模块名由 #[path] 声明决定，不由目录决定
   # (b) include!：include! 的文本属于 include 它的文件的模块
   for each include_site in scan_includes(root):
       physical = resolve(dirname(include_site), included_path)
       if f == physical: return resolve_module(include_site, root)   # 继承宿主模块身份
   return base

3. 违规判定
   for each (a, b) in edges(dep):
       if a == b: continue
       if not both_declared_in_layers(a, b): FAIL "undeclared module in layer registry: a|b"
       if layer(b) >= layer(a):
           if is_exempt(a, b, symbols) : continue
           FAIL "{a}(L{layer(a)}) -> {b}(L{layer(b)}) violates downward-only dependency"
   # 零双向环是上述规则的推论，额外显式断言一次以给出更清晰的诊断：
   for each unordered pair {a,b} with dep[a]∋b and dep[b]∋a:
       if not (whole pair exempted): FAIL "bidirectional cycle {a} <-> {b}"

4. 自检（防扫描面穿透静默失守）
   covered = set of .rs files touched by step 1
   expected = set of .rs files under root
   if covered != expected: FAIL "scan surface hole: {expected-covered}"
   # 用 §4.3 的三个陷阱做正例断言：
   assert resolve_module(hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs) == 'anthropic_relay_runtime_helpers'
   assert resolve_module(hub_v1/sse_trees/provider_sse_json_codec.rs) == 'provider_sse_json_codec'
```

**处理 `#[path]` 的要点**：`#[path = "hub_v1/sse_trees/provider_sse_json_codec.rs"] mod provider_sse_json_codec;` 写在 `hub_v1.rs`，物理文件在 `hub_v1/sse_trees/`，按目录会归到 `hub_v1`，按 `#[path]` 归到独立模块名。**必须按 `#[path]` 归**，这正是 §5.4 拆分后可分层的前提。若暂时不拆，则 §6.1 里 `hub_codecs` 等层条目暂时写作 `hub_v1`，门禁对 `hub_v1` 内部一律视为同模块（**此时门禁只剩「同模块内不算环」这一条，等于放行**）—— 这也是 §5.4 必须作为阶段 0 的理由。

**处理 `include!` 的要点**：`include!("anthropic_relay_runtime_helpers.rs")` 的文本身份属于 `anthropic_relay_runtime`（宿主文件所在模块）。若按文件独立���模块，会出现 `anthropic_relay_runtime_helpers → shared_parts`（7 处）和 `anthropic_relay_runtime → shared_parts`（0 处）两个节点，前者是幻影。**必须让 include 的目标继承宿主模块身份**。

**避免误报的三条**：
1. 只统计 `crate::<mod>::`（本 crate 顶模块前缀），不含 `self::`/`super::`/`routecodex_v3_*::`（外部 crate 不在本图）。
2. 测试文件（`tests.rs`/`*_tests.rs`/`_tests_extra.rs`/`/tests/`）**单列不参与环判定**，但**计入扫描面自检**（防止把测试当生产）。
3. 豁免必须绑定 `(from, to, symbol 集合)` 三元组，**不允许 `(from, to)` 二元豁免** —— 否则一处豁免会永久放行整条边（这是 `module-boundaries` 现有 `responsesDirectAlternateAssociations` 已用的做法，本轮沿用）。

### 6.3 红样例设计（必须落在真实定义文件，变异不得空转）

新增 `scripts/tests/v3-runtime-layer-cycle-red-fixtures.mjs`，**加载真实源码 → 内存变异 → 断言门禁报错文案**。每个 case 必须自证变异真的改到了内容（`assert(mutated !== baseline)`），并且断言的门禁诊断文本来自真实定义位置：

| # | 名称 | 变异（真实文件 + 真实符号） | 期望诊断 |
|---|---|---|---|
| R1 | `shared_parts` 重新引用 hub_v1 枚举 | `shared_parts/stream_idle_budget.rs`（当前 0 处 hub_v1 引用）末尾追加 `fn _probe(_: crate::hub_v1::V3HubProviderWireProtocol) {}` | `shared_parts(L1) -> hub_v1(L5) violates downward-only dependency` |
| R2 | `nodes` 去掉 `V3RequestExecutionControl` 转发 | `nodes.rs:22-25` 的 `pub use crate::execution_control::{...}` 里删 `V3RequestExecutionControl`，并把字段改成 `crate::execution_control::V3RequestExecutionControl` | **不报错**（这是正向变异：证明幻影边消除后环减少；用它做「环比对下降」的证据） |
| R3 | `kernel` 再次使用 `crate::hub_v1::V3HubProviderWireProtocol` | `kernel.rs` 内追加 `fn _probe(_: crate::hub_v1::V3HubProviderWireProtocol) {}` | `kernel(L5) -> ...` 若同层则 FAIL `intra-layer reference` |
| R4 | `hub_v1` 反向用 `kernel` refill 契约 | `hub_v1/codecs/responses/responses_relay_types.rs:99` 把 `crate::kernel::V3ResponsesRefillPrefix` 改回（阶段 2 完成后此变异即恢复旧状） | `hub_v1(L5) -> kernel(L5) intra-layer reference` |
| R5 | 垫片变成转发层（G3 判据） | `hub_v1.rs` 追加 `pub fn strip(_: crate::protocol_contract::V3HubProviderWireProtocol) -> crate::protocol_contract::V3HubProviderWireProtocol { _ }` | `re-export shim must be a single-identifier pub use; found fn` |
| R6 | 双真源（G3 第二条） | `hub_v1/common.rs` 重新 `pub enum V3HubProviderWireProtocol { ... }` | `V3HubProviderWireProtocol must have exactly 1 enum definition; found 2` |
| R7 | 扫描面穿透（`#[path]`） | 把 `hub_v1.rs:128` 的 `#[path = "hub_v1/sse_trees/provider_sse_json_codec.rs"]` 改成 `#[path = "hub_v1/common.rs"]`（**故意制造重复 mod**） | `scan surface hole` 或 `duplicate module owner` |
| R8 | 扫描面穿透（`include!`） | 在 `hub_v1/codecs/anthropic/anthropic_relay_runtime.rs:972` 的 `include!` 前插入 `mod anthropic_relay_runtime_helpers;`（同时保留 include!） | `duplicate module owner: anthropic_relay_runtime_helpers` |

**自证要求（写进脚本头注释并强制断言）**：
- 每个 case 的 `mutate()` 必须返回与 baseline **字节不等**的字符串（`if (mutated === baseline) throw`）；
- `mutate()` 命中的锚点必须用**真实存在的定义文本**（如 `pub use crate::execution_control::{` 而非行号），锚点缺失时抛错而非静默通过；
- R2 是**唯一允许不报错**的 case（它是「环比下降」的正向证据），脚本必须显式断言「R2 后该对不再出现在 cycle 列表」。

---

## 7. 分阶段实施计划（每阶段可独立 review / 独立回归）

外部串行前置（先于一切阶段）：

| 前置 | 状态（本轮实测 `git merge-base --is-ancestor`） |
|---|---|
| `PR #740` / `codex/bug0009-responses-shared-relay`（`0ee6f172a`） | **NOT MERGED**（`origin/main..0ee6f172a` = 1 commit，`0ee6f172a..origin/main` = 0） |
| 该分支改动文件 | 5 个：`anthropic_relay_runtime.rs`、`responses_relay_codec.rs`(A)、`responses_relay_runtime.rs`、`responses_relay_runtime_inner.rs`、`relay_runtime_core.rs` |
| 与 BUG-0015 写域交集 | `grep -cE 'shared_parts|kernel/direct_state|kernel/direct_protocol_plan|hub_v1/common|nodes\.rs'` = **0** |

→ **因此写域上 PR #740 与 BUG-0015 并不冲突**，可以并行；但 PR #740 会改 `responses_relay_runtime*.rs`（3 个文件），而阶段 1/2 需要改这三个文件里的 `crate::hub_v1::V3HubProviderWireProtocol` → 无论如何需**等其合流后再改这三文件**（避免 rebase 冲突与二次 review）。

| 阶段 | 内容 | 写域 file:line | 验收判据 | 回滚 | 前置 |
|---|---|---|---|---|---|
| **P0** | 只读基线固化（本片段 + 门禁红样例基线 + 计数快照） | `docs/audits/fragments/**`（本文件）、`scripts/tests/v3-runtime-layer-cycle-red-fixtures.mjs`（新增，先只含 R1/R2 两个 case 并 `skip`） | 片段合入；`git status --porcelain` 只含本片段 | 删文件 | 无 |
| **P1** | 落 `protocol_contract` 模块 + 下沉 `V3HubProviderWireProtocol`（含垫片） | 新增 `src/protocol_contract.rs`（`pub enum V3HubProviderWireProtocol`，~15 行）；`hub_v1/common.rs:50-57` 删除定义改 `pub use crate::protocol_contract::V3HubProviderWireProtocol;`；`lib.rs:14` 后加 `pub mod protocol_contract;` | ①`rg -c "^pub enum V3HubProviderWireProtocol" v3/crates` == 1；②`cargo check -p routecodex-v3-runtime`；③`cargo test -p routecodex-v3-runtime --lib`；④`npm run verify:v3-module-boundaries` | 删 `protocol_contract.rs` + 还原 `common.rs` 定义 | **PR #740 合流** |
| **P2** | 替换 `shared_parts`（18 处）+ `nodes.rs`（8 处）2 个直接成因点的路径 | `shared_parts/protocol_helpers.rs:3/119/144/148/515/563/582/667/692`、`sse_observation.rs:2/59/89/101/122/386/587`、`nodes.rs:225/226/681/734/737/740/743/746` | ①`rg -c "crate::hub_v1::V3HubProviderWireProtocol" v3/crates` == 0；②`rg -c "shared_parts.*hub_v1"` 生产 == 0；③`cargo test --lib`；④`verify:v3-module-boundaries` | revert P2 单 commit | P1 完成且垫片已验证 |
| **P3** | 替换剩余 809 处引用（分模块 4 个子批：`hub_v1` 内 602、`kernel` 42、`direct_response_hooks` 26、其他 139） | `hub_v1/**`、`kernel/**`、`direct_response_hooks.rs`、`hooks.rs:82/564/...`、`image_history.rs`、`shared_parts/tests.rs:35...1031` | ①`rg -c "crate::hub_v1::V3HubProviderWireProtocol"` == 0；②全绿 | 逐子批 revert | P2 完成 |
| **P4** | **删垫片**（退出条件 §5.3） | `hub_v1/common.rs` 删 `pub use`；`hub_v1.rs` 若有 re-export 一并删 | ①删后 `cargo check`/`cargo test --lib` 全绿；②G3 三条判据全绿 | revert P4 | P3 完成 |
| **P5** | 阶段 2 枚举批量下沉（`common.rs` 其余 14 符号） | `hub_v1/common.rs` 全 152 行（迁移到 `protocol_contract.rs`）；消费点 172+136+49+42+39+28+17+16+13+11+10+9+9+16 处按符号分批 | 每符号独立 commit，逐个 `crate::hub_v1::<sym>` == 0 | 逐符号 revert | P4 完成 |
| **P6** | `V3RuntimeUsageSummary` + `V3ResponsesRefillPrefix` 上移 | `hub_v1/codecs/responses/responses_relay_types.rs:191`（usage 定义，30 行）、`kernel/direct_state.rs:349`（refill 定义）、`kernel.rs:120`（re-export）、`kernel/direct_state.rs:317/357`（字段）、`hub_v1/codecs/responses/responses_relay_types.rs:99`、`responses_relay_runtime.rs:410`、`kernel/direct_kernel_entrypoints.rs:6/101/492` | ①`rg -c "crate::kernel::V3ResponsesRefillPrefix"` == 0；②`relay_runtime_seeds()` 签名不变；③`cargo test --lib` | revert P6 | P5 完成（需 `V3Execution11ProtocolDecisionMode` 已归位） |
| **P7** | `protocol_candidate_keys_for_decision_mode` 上移 | `kernel/direct_protocol_plan.rs:300`（定义）、`:275`（自身调用）、`kernel/tests.rs:461/472/482`、`kernel.rs:77`、`hub_v1/codecs/responses/responses_relay_runtime_inner.rs:619` | ①`rg -c "crate::kernel::protocol_candidate_keys_for_decision_mode"` == 0；②`cargo test --lib` | revert P7 | P6 完成 |
| **P8** | `hub_v1` 超级模块拆分（§5.4） | `hub_v1.rs` 的 40+ `#[path]` 声明 → 5 个顶模块；`lib.rs` 加 5 个 `mod` | ①`rg -c "crate::hub_v1::"` 里 codecs/skeleton/operators/sse_trees 归零；②全绿 | revert P8 | P7 完成；与 BUG-0011（共享 parts 职责划分）串行 |
| **P9** | 门禁上线（零双向环 + 层声明） | 新增 `docs/architecture/v3-runtime-layer-registry.yml`；`v3/scripts/architecture/verify-v3-module-boundaries.mjs` 增 1 个 section；`scripts/tests/v3-runtime-layer-cycle-red-fixtures.mjs` 全 8 case 启用；`package.json` 加 `verify:v3-runtime-layer-cycle` | ①门禁 `ok`；②8/8 red case 报出期望诊断；③R2 证明环比下降；④R7/R8 证明扫描面无洞 | revert P9 | P8 完成 |
| **P10** | 剩余 8 组 2-cycle（`direct_response_hooks↔*`、`image_history↔*`、`tool_markup↔*`、`provider_failure_global_probe↔*`）与 4 组 3 元环 | 按 SCC 逐个定 | `verify:v3-runtime-layer-cycle` ok | 逐 SCC revert | P9 完成 |

**阶段粒度说明**：P1–P7 每阶段最多 2 类文件、单 commit、可 `git revert` 单点回滚；P8/P9 为题述「结构性」阶段，各自独立 review。**P10 不在本票必做范围**（属新增 SCC 成员，需另立票，见 §8）。

---

## 8. 本轮不做 + 恢复条件

| # | 不做 | 恢复条件 |
|---|---|---|
| N1 | 任何 `v3/crates/**`、`v3/scripts/**`、`Cargo.toml` 改动 | P1 前置（PR #740 合流）满足后由新票开工 |
| N2 | `hub_v1` 超级模块拆分（P8） | P7 完成 + BUG-0011（`shared_parts` 职责划分）串行排期 |
| N3 | 剩余 8 组 2-cycle（P10）与 4 组 3 元环 | P9 门禁上线后，按 SCC 另立票逐组处理 |
| N4 | `shared_parts` 内部职责重新划分（`stream_idle_budget` 属 L0、`protocol_helpers`/`sse_observation` 属 L2） | BUG-0011 明确 owner 后 |
| N5 | `nodes` 门面 9 个转发类型的去处（是否全部改直连 `execution_control`） | 需先定 `nodes` 是否保留为 L3 门面（属 BUG-0011 边界） |
| N6 | 复制类型 / 新增转发层「消掉」计数 | **永久不做**（`AGENTS.md` 「同义重复实现/包装转发层」铁律） |
| N7 | 修改 `module-boundaries` 现有已通过的断言 | P9 只允许**新增 section**，不得改动现有 `responsesDirect*` 断言 |

---

## 9. 洁净度与验收证据

```
$ git -C /tmp/bug0015-audit-63748 status --porcelain
（空）
$ git -C /tmp/bug0015-audit-63748 rev-parse HEAD
a4b9b37d85f789f06f2ca61b695fd8533ab52fe4
$ git -C /Users/fanzhang/github/routecodex rev-parse HEAD origin/main
a4b9b37d85f789f06f2ca61b695fd8533ab52fe4
a4b9b37d85f789f06f2ca61b695fd8533ab52fe4
```

- 只读工作树零写（`git worktree add --detach` 于 `a4b9b37d8`，未做任何写操作）
- 产品代码零改动；未跑 `cargo`（无构建产物污染）
- 唯一写入 = 本片段文件（`docs/audits/fragments/2026-12-07-bug0015-layer-cycle-only-read-verdict.md`，属既有 `docs/audits/fragments/` untracked 目录）
- 零 push、零 PR
- 未触碰在途分支：`9b1c5e1f4`、`4e061de01`、`5af238622`、`0ee6f172a`、`55e7d21c0`、`f154a0adb`（其中 `f154a0adb` 已并入 main）
