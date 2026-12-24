# e3222484d3 SSE 重构增量对 B2 的影响（只读复核片段）

- 基线：HEAD `e3222484d3929570d59b43b0a7488326987452d0`
- 增量提交：`14a2fb5f89758d31c9386bc9111573bf8568c4e9`（refactor(v3): wire InverseProject and FrameCommitted operators across all 4 Relay JSON closeouts）
- 相关后继提交：`aee0d15c02`（converge 4 Relay JSON response closeouts onto run_v3_relay_response_json_graph）、`f1852cfc4a`、`95685b8603`、`31a46bdbb8`、`6aa11e50b8`
- 只读约束：产品代码零改动；唯一写入本文件（untracked）。

---

## 一、B2 当前判定：SSE 图仍无执行者（判定不变）

**`responses-sse-client-frame-commit.graph.json` 在 HEAD `e3222484d3` 仍然零执行者。** `14a2fb5f89` 没有触碰它，`e3222484d3` 也没有触碰它。

### 1.1 图拓扑实测（python3 + jq 双测，结论一致）

文件：`docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json`（212 行）

- `id = v3.responses_sse_client_frame_commit`（`:2`）
- `version = 2`（`:3`）
- **节点 10 个 / 边 11 条**（python3 `len(nodes)/len(edges)` 与 `jq '.nodes|length'`/`'.edges|length'` 均输出 10/11）

节点清单（`:13` collect_provider_attempt_frames / `:31` seal_accepted_output / `:49`-`:126` error_err01..err05 / `:139` record_client_disconnect / `:157` abort_owned_runtime_task / `:175` settle_attempt_disposition）；边清单 `:199-:209` 共 11 条。

### 1.2 该 graph id 在 Rust 侧的命中数：**0**

| 检索式 | 范围 | 命中 |
|---|---|---|
| `responses_sse_client_frame_commit` / `responses-sse-client-frame-commit` / `sse_client_frame_commit` | `v3/` + `crates/` 下 `*.rs` | **0** |
| `include_str!(...responses-sse-client-frame-commit...)` | 全仓 `*.rs` | **0**（include_str! 只加载 request/response/error 三张图，见 `operation_runner/mod.rs:108`、`precompiled.rs:10-14`） |
| `run_precompiled_*` 指向该图 | 全仓 `*.rs` | **0**（`V3OperationGraph` 枚举只有 `Request`/`Response`/`Error` 三个变体，`precompiled.rs:57-63`） |
| `parse_graph_json` 加载该图 | 全仓 `*.rs` | **0** |

命中的 `responses-sse-client-frame-commit` 字符串全部落在文档与 worker 运行日志（`docs/architecture/wiki/`、`docs/audits/*`、`.worker-runs/*`），无一是编译进生产的 Rust 路径。

### 1.3 图 json 自身历史

`git log -- docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json` 只有两个提交：`82e8f35016`、`a974308fac`。`git diff --stat 14a2fb5f89..HEAD -- <该文件>` **输出为空**，即 `14a2fb5f89` 及之后所有提交都未改这张图。它没有因为 SSE 重构而被重新登记、拆分或指向新的执行者。

**B2 结论：阻断缺口 B2（10 节点 SSE 图无执行者）在 HEAD `e3222484d3` 仍成立，形态与 `7d53a0ed4a` 时完全一致。**

---

## 二、`14a2fb5f89` 增量做了什么（file:line 实证）

提交标题虽写「across all 4 Relay JSON closeouts」，但**它接的不是 SSE 图，而是响应 JSON 图 `v3.operation_runner.response` 的两个节点算子**：`inverse_project_client_response`（RESP04）与 `frame_committed_client_response`（RESP06）。

### 2.1 新增的算子接线点（该提交引入，file:line 为提交内位置）

| 协议 | 函数 | InverseProject 接线 | FrameCommitted 接线 |
|---|---|---|---|
| Anthropic | `anthropic_relay_runtime/response_closeout.rs` | `:298` | `:336` |
| Gemini | `gemini_relay_runtime.rs` `project_json_response_with_source` | `:843` | `:883` |
| OpenAI Chat | `openai_chat_relay_runtime.rs` `project_json_response` | `:603` | `:644` |
| Responses | `responses_relay_json_hooks.rs` `run_json_response_hooks_with_invocation_source` | `:307` | `:327` |

配套改动：
- `resp_outbound_05_client_semantic.rs:19` 把 `struct InverseProjectClientResponseOperator` 从私有改为 `pub(crate)`，并新增 `new()` 构造器（`:23-27`）。
- `server_resp_outbound_06_client_frame.rs:53` 同样把 `FrameCommittedClientResponseJsonOperator` 改 `pub(crate)` 并加 `new()`（`:57-61`）。
- `responses_relay_json_hooks.rs` 删除了本地私有 `struct GraphNodeOp`（原 `:121-155`），把前 3 个节点换回共享 `closure_graph_op`，把后 2 个节点换成上面两个具名算子——净 -81/+53 行，消除了一份重复的 `impl Operator`。

**这 4 条 closeout 是「4 条 Relay JSON 响应出口」，全部走 `run_precompiled_response_graph`，与那张 10 节点 SSE 图没有任何引用关系。**

### 2.2 后继收敛（`14a2fb5f89` → HEAD）

`14a2fb5f89` 之后，`aee0d15c02`（2026-11-30）把这 4 处协议本地 closeout 统一收敛到骨架共享入口 `run_v3_relay_response_json_graph`（`relay_runtime_core.rs:656`）。在 HEAD `e3222484d3`：

- 4 条协议路径全部调用共享入口：`gemini_relay_runtime.rs:696`、`responses_relay_json_hooks.rs:121`、`anthropic_relay_runtime/response_closeout.rs:93`、`openai_chat_relay_runtime.rs:468`。
- 共享入口内构造两个算子：`relay_runtime_core.rs:792`（InverseProject）与 `:809`（FrameCommitted）。
- 共享入口末尾整图执行：`:816` `run_precompiled_response_graph`（raw）/ `:818` `run_precompiled_normalized_response_graph`（normalized）。
- `struct GraphNodeOp` 在 HEAD 全仓 `*.rs` 零命中——本地重复算子类型已被彻底消除。
- codec 本地 4 处 `InverseProjectClientResponseOperator::new` / `FrameCommittedClientResponseJsonOperator::new` 在 HEAD 也已归零，只剩共享入口 `relay_runtime_core.rs:792/809` 与 typed 切片入口 `operation_runner/response.rs:43/47`。

---

## 三、InverseProject 算子：定义 / 注册 / 生产调用（HEAD 实测）

- **定义**：`hub_v1/resp_outbound_05_client_semantic.rs:4`（`OPERATOR_NAME = "routecodex.v3.operation.inverse_project_client_response"`），`struct` 与 `impl Operator` 在同文件；`hub_v1.rs:150` `pub(crate) use` 导出。
- **注册白名单**：`operation_runner/precompiled.rs:39`（`OPERATOR_NAMES` 内）。
- **生产调用点**：
  - 整图接线：`relay_runtime_core.rs:792`（响应 JSON 图 RESP04 位）。
  - typed 单节点切片：`operation_runner/response.rs:46-47`（`ResponseStage::Project`）。
- **是否覆盖 4 协议 JSON 出口**：**是**。因 `aee0d15c02` 收敛后，4 条协议路径（anthropic/gemini/openai_chat/responses）都经由 `run_v3_relay_response_json_graph` 进入该算子，覆盖矩阵见 §四。

注：本任务范围为 B2，未复核 InverseProject 在 SSE 出口（`project_sse`）的覆盖——那是 B1 范围。

---

## 四、覆盖矩阵（区分「算子被调用」与「10 节点 SSE 图被执行」）

| 事项 | 状态 | 证据 |
|---|---|---|
| `frame_committed_client_response` 算子**在 JSON 路径被调用** | ✅ 已接入 | `relay_runtime_core.rs:809` 构造 + `:816/:818` 整图执行；`operation_runner/response.rs:43` typed Frame 切片 |
| `inverse_project_client_response` 算子**在 JSON 路径被调用** | ✅ 已接入 | `relay_runtime_core.rs:792` + `response.rs:47` |
| 4 条 Relay JSON closeout 是否引用 10 节点 SSE 图 | ❌ 均不引用 | 4 条全部走 `run_v3_relay_response_json_graph` → `run_precompiled_response_graph`/`..._normalized_...`，加载的是 `v3.operation_runner.response.graph.json`（`precompiled.rs:10-11`） |
| **10 节点 SSE 图被执行** | ❌ **仍零执行** | §1.2 全部检索 0 命中 |
| 10 节点 SSE 图的 10 个节点是否被生产调用（非整图） | ⚠️ 部分，且非以算子形态 | 见下表逐节点实证 |
| 三协议 SSE 帧出口（B1 范围）是否算子化 | ❌ 仍未 | Anthropic push/seal 循环仍手写于 `anthropic_relay_runtime_helpers.rs:61-99`；OpenAI Chat `project_sse` `:1364`；Gemini `project_sse` `:364` / `project_sse_stream` `:825` |

### 4.1 10 个节点在 HEAD 的真实形态（逐条实测）

| 图节点 | 登记 operator 名 | 真实实现位置与形态 | 是否 `impl Operator` |
|---|---|---|---|
| `collect_provider_attempt_frames` | `routecodex.v3.runtime.collect_direct_sse_attempt_after_terminal_with_hooks` | `kernel/direct_runtime_helpers_stream.rs:246` `pub(crate) async fn`（`kernel.rs:45` re-export） | ❌ 裸函数 |
| `seal_accepted_output` | `routecodex.v3.runtime.V3CommittedClientSseBuilder::seal_after_validated_terminal` | `execution_control.rs:1130` 方法；生产调用如 `anthropic_relay_runtime_helpers.rs:96-97` 手写直调 | ❌ 方法 |
| `error_err01_source_raised` | `routecodex.v3.error.err01_source_raised` | `operation_runner/operators/err01_source_raised.rs` `run_v3_err01_source_raised_operator`（`operators/mod.rs:18` re-export） | ❌ 裸函数（仅在 `OPERATOR_NAMES` 白名单 `precompiled.rs:23`，无 error 整图执行器） |
| `error_err02_classified` | `routecodex.v3.error.err02_classified` | `operators/err02_classified.rs` 普通 fn | ❌ 裸函数 |
| `error_err03_target_local_action` | `routecodex.v3.error.err03_target_local_action` | `operators/err03_target_local_action.rs:12` `run_v3_error_03_target_local_action_operator` | ❌ 裸函数 |
| `error_err04_target_exhaustion` | `routecodex.v3.error.err04_target_exhaustion` | `operators/err04_target_exhaustion.rs:8` `run_v3_error_04_target_exhaustion_operator` | ❌ 裸函数 |
| `error_err05_execution_decision` | `routecodex.v3.error.err05_execution_decision` | `operators/err05_execution_decision.rs:8` `execute_v3_operation_runner_error_err05_execution_decision` | ❌ 裸函数 |
| `record_client_disconnect` | `routecodex.v3.server.V3ClientDisconnectSlot::record_disconnect` | `routecodex-v3-server/src/client_sse_transport.rs:103` trait 方法（实现调用 `:462`） | ❌ trait 方法 |
| `abort_owned_runtime_task` | `routecodex.v3.server.V3ClientSseChannelStream::drop` | 同文件 `Drop` impl 路径（`client_sse_transport.rs:457-462`） | ❌ Drop impl |
| `settle_attempt_disposition` | `routecodex.v3.runtime.V3AttemptReservation::drop` | `execution_control.rs` `Drop` impl | ❌ Drop impl |

**0/10 是 `impl Operator`；10/10 是裸函数 / 方法 / trait 方法 / Drop impl。即使其中若干符号在生产路径被直接调用，也不是这张图被执行。**

**关键区分（避免混淆）：**
1. `FrameCommittedClientResponseJsonOperator` 已被调用，指的是**响应 JSON 图 RESP06 单节点**在 JSON 出口被执行。
2. 那张 10 节点 SSE 图（`v3.responses_sse_client_frame_commit`）是**另一张独立的图**，它的执行者仍不存在。`14a2fb5f89` 的「FrameCommitted across all 4 closeouts」**全部指第 1 件事**，对第 2 件事零影响。

---

## 五、与 B1 的边界声明

- **本片段（B2）**只判定「10 节点 SSE 图是否有执行者」——结论：仍无，阻断缺口 B2 成立。
- **B1**（三协议 SSE 帧投影算子化）是另一个缺口：三协议手写 `project_sse`/`project_sse_stream`/`finalize_buffered_output` 内的 push/seal 循环未走 `execute_v3_operation_runner_response_frame_committed_client_sse`（`server_resp_outbound_06_client_frame.rs:12`）。本片段仅在 §四 表格末行给出边界性存在性证据（`anthropic_relay_runtime_helpers.rs:61-99`、`openai_chat_relay_runtime.rs:1364`、`gemini_relay_runtime.rs:364/:825`），**不重判 B1 的落点与单元划分**——那由姊妹任务 task-4e2ebc08 负责。
- B2 不阻塞 B1 修复（B1 可复用 `frame_committed_client_response` 的 SSE 兄弟入口），B2 需另立立项。

---

## 六、可复现命令清单（全部在 HEAD `e3222484d3` 实测）

```bash
cd /Users/fanzhang/Documents/github/routecodex
git rev-parse HEAD   # e3222484d3929570d59b43b0a7488326987452d0

# 1. 图拓扑（python3 + jq 双测）
python3 - <<'PY'
import json
p='docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json'
d=json.load(open(p))
print(d['id'], 'v'+d['version'], 'nodes='+str(len(d['nodes'])), 'edges='+str(len(d['edges'])))
PY
jq -r '"id=\(.id) version=\(.version) nodes=\(.nodes|length) edges=\(.edges|length)"' \
  docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json

# 2. 该 graph id 在 Rust 侧命中（预期 0）
grep -rn --include=*.rs \
  -e 'responses_sse_client_frame_commit' -e 'responses-sse-client-frame-commit' \
  -e 'sse_client_frame_commit' v3 crates

# 3. include_str! 只加载 request/response/error 三图
grep -rn --include=*.rs 'include_str!' v3/crates/routecodex-v3-runtime/src/operation_runner | grep -i graph

# 4. 14a2fb5f89 接线点
git grep -n -e 'InverseProjectClientResponseOperator::new' \
          -e 'FrameCommittedClientResponseJsonOperator::new' 14a2fb5f89 -- '*.rs'

# 5. HEAD 收敛后的 4 条调用与共享入口
grep -rn --include=*.rs 'run_v3_relay_response_json_graph' v3 crates
grep -rn --include=*.rs -e 'InverseProjectClientResponseOperator::new' \
  -e 'FrameCommittedClientResponseJsonOperator::new' v3 crates

# 6. 图 json 在 14a2fb5f89 之后未改（预期空输出）
git diff --stat 14a2fb5f89..HEAD -- \
  docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json

# 7. GraphNodeOp 已被消除（预期 0）
grep -rn --include=*.rs 'struct GraphNodeOp' v3 crates

# 8. InverseProject 定义/注册/白名单
grep -rn --include=*.rs 'inverse_project_client_response' v3/crates/routecodex-v3-runtime/src
```

## 七、本片段改动边界

- 产品代码：**0 改动**。
- 唯一写入：`docs/audits/fragments/2026-12-04-sse-trees-increment-b2.md`（本文件，untracked）。
- `git status --porcelain` 中其它条目（`docs/audits/2026-12-02-*`、`2026-12-04-request-response-*`、`fragments/`）均为既有 untracked 审计文档，本任务未触碰。
