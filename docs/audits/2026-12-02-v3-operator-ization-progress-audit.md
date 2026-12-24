# RouteCodex V3 请求/响应算子化（Operator-ization）进度审计

- **审计时间**：2026-12-02
- **审计基线**：`main` @ `38aef46757`（工作树干净，无未提交改动）
- **审计范围**：请求链（Request 9 节点）、响应链（Response 5 节点）、错误链（Error 6 节点）的 Operator 实现与生产接线程度
- **方法**：源码实证（`impl Operator for` / `define_graph_callback_operator!` / 调用点检索）+ 治理脚本实跑 + `cargo check` 实跑 + 跨 worktree 分支比对
- **重要更正**：本报告不使用字面「算子2」搜索结论。项目术语体系中没有名为「算子2」的实体；编号形如 `REQ02 / RESP03 / ERR01` 是图节点序号，`v3-op-runner-req-02` 是调用账本步骤号。审计按「请求链 / 响应链」两段全量覆盖度展开。

---

## 一、核心结论

| 结论 | 判定 |
| --- | --- |
| 图契约完整度 | **20/20 节点已在 DAGPipe 静态图中定义并通过治理校验** |
| 算子实现存在性 | **20/20 算子名称均已注册**；但其中 **3 个请求节点在 main 上只有名称、无生产实现** |
| 生产接线完整度 | **响应 JSON 链 5/5 已接线；错误链 6/6 已接线；请求链仅 3/9 真正接线** |
| 整图执行 | **只有响应链走整图执行**（`run_precompiled_response_graph`，生产唯一入口）；**请求链整图执行 `run_precompiled_request_graph` 在生产中零调用，仅测试使用** |
| 未合入关键分支 | **`codex/v3-request-operator-integration-20261202` 未被合并**，它正是请求链剩余 6 个节点的接线主体 |
| 已知空白路径 | **SSE 响应链 0/5 算子调用**；**Direct 请求链中标准化/投影/封装全程绕过算子** |

一句话：**项目并非「请求响应已完整算子化」，而是「响应链基本完成、错误链完成、请求链半途，且最关键的一半停留在一个未合并分支上」。**

---

## 二、Work Tree 现状结论

### 2.1 主工作树

```
分支:        main
HEAD:        38aef46757  (Merge pull request #702 from Jasonzhangf/codex/p5-ws3-20261202)
git status:  审计开始时干净（--porcelain 空输出）
未跟踪文件:   审计开始时无；结束时唯一新增为本报告文件
             ?? docs/audits/2026-12-02-v3-operator-ization-progress-audit.md
冲突:        无
```

> 审计为纯只读操作，未修改任何产品代码、配置或架构真源文件。唯一写入是本报告自身。

**构建验证（实跑）**：
```
cd v3 && cargo check -p routecodex-v3-runtime --lib
-> Finished `dev` profile [unoptimized + debuginfo] target(s) in 28.49s   (PASS)
```

**治理验证（实跑）**：
```
node v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs
-> [verify:v3-operation-runner-dagpipe] ok
   required graphs: 1 / deferred graphs present: 2 / operator_version checks: passed

node scripts/architecture/verify-v3-dagpipe-governance.mjs
-> governance checked; 12 static graphs registered (4 modules, 8 extensions)   (PASS)
```

### 2.2 调用账本状态（`docs/architecture/v3-mainline-call-map.yml`）

- `binding_pending` 出现次数：**0**（历史由 12 → 6 → 0，已全部转为 `runtime_bound`）
- 唯一例外为整体状态项：`precompiled_sese_slices_runtime_bound_global_acceptance_pending`
  —— 即 **slices 已 runtime bound，但全局验收未完成**（`full_global_error_cutover_pending`）。

> **关键判读**：`binding_pending = 0` **不等于**「全链路已算子化」。该账本记录的是「节点→算子→调用点」的绑定登记，不校验该调用点是否位于生产主路径。请求链剩余节点的登记已由未合并分支预填，或由替代路径登记，因此账本绿灯与生产实况存在落差。

### 2.3 Worktree 全景（20 个，触顶 20 上限）

| worktree | 分支 | 与 main 关系 |
| --- | --- | --- |
| `/Users/fanzhang/github/routecodex` | `main` @ 38aef46757 | 主工作树 |
| `.../v3-response-operator-integration-20261202` | 同名 | **已合并**（HEAD 即 38aef46757，diff 为空） |
| `.../v3-request-operator-integration-20261202` | 同名 @ a39b1d9ad7 | **未合并**，领先 main 3 个提交 |
| 其余 17 个 | 混合 codex/* 与 detached | 历史任务线 |

**未合并分支内容（`git diff --stat main...codex/v3-request-operator-integration-20261202`）**：
```
60 files changed, 1655 insertions(+), 1205 deletions(-)
新增: v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs  (+122)
关键改动: relay_runtime_core.rs / provider_request.rs (+115) / precompiled.rs (+63)
          plan_execution.rs (167±) / hooks.rs (311±) / 全四协议 codec / kernel direct 全套
```
提交标题：
```
a39b1d9ad7 test(v3): verify the native projection to wire boundary
f41f5a3073 refactor(v3): close out native request operators
10e3a7d46b refactor(v3): share request pipeline operators
```

> 该 worktree 自身 `git status` 干净、无未提交内容，属**可交付但未交付**状态。

---

## 三、请求链算子化覆盖度（Request，9 节点）

### 3.1 逐节点实证

| # | 图节点 | 算子名 | 生产实现位置 | 生产接线 | 判定 |
| --- | --- | --- | --- | --- | --- |
| 1 | `capture_client_json` | `capture_client_json` | `operation_runner/operators/capture_client_json.rs` | `server/src/endpoint_handlers.rs:220`、`websocket.rs:191` | **已接线** |
| 2 | `normalize_request_losslessly` | 同名 | **无独立文件**（main） | 直调 `build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01` | **未算子化**（仅名字存在） |
| 3 | `resolve_target` | `resolve_target` | `operation_runner/resolve_target.rs` | Relay `relay_runtime_core.rs` / Direct `direct_protocol_plan.rs:110` / responses `responses_relay_runtime_inner.rs:258` | **已接线** |
| 4 | `plan_execution` | `plan_execution` | `operation_runner/plan_execution.rs` | Relay / Direct `direct_protocol_plan.rs:160` / responses `:342,439` | **已接线** |
| 5 | `govern_chat_request` | 同名 | **无独立文件**（main） | 直调 `compile_v3_hub_relay_request_hooks().run_from_normalized()` | **未算子化** |
| 6 | `project_standard_provider_request` | 同名 | `operation_runner/operators/project_standard_provider_request.rs` | 已定义，`define_graph_callback_operator!` | **实现存在，生产未串联** |
| 7 | `adjust_provider_private_request` | 同名 | `operation_runner/provider_request.rs:6` | `ProviderRequestStage::Compat.run` → `provider_req_compat_06_provider_compat.rs:69` | **已接线（Relay）** |
| 8 | `encode_provider_wire` | 同名 | `operation_runner/provider_request.rs:10` | `ProviderRequestStage::Wire.run` → `provider_req_outbound_08_wire_payload.rs:69` | **已接线（Relay）** |
| 9 | `construct_transport_request` | 同名 | `operation_runner/provider_request.rs:14` | `ProviderRequestStage::Transport.run` → `provider_req_outbound_09_transport_request.rs:61` | **已接线（Relay）** |

### 3.2 请求链关键实证

**(a) 请求整图执行在生产中零调用。**
```
grep -rn "run_precompiled_request_graph" v3/crates/
  operation_runner/mod.rs:90          (re-export)
  operation_runner/tests.rs:547       (测试)
```
生产代码无任何调用点。请求链实际是**逐节点手工串联**，而非整图 `run_precompiled_request_graph` 执行。

**(b) 节点 6/7/8/9 走的是「逐节点执行」而非整图。**
`provider_request.rs:68` 明确调用 `run_precompiled_request_node(node, input, operator, trace)`——单节点编译执行，不是 9 节点 SESE 整图。因此 `v3.operation_runner.request.graph.json` 声明的 8 条边从未被 Runtime 作为一个整体编译执行。

**(c) 节点 2 与 5 在 main 上是裸路径。**
```
relay_runtime_core.rs:1110   let mut req02 = C::req_inbound_02(req01)?;
relay_runtime_core.rs:1206   compile_v3_hub_relay_request_hooks().run_from_normalized(...)
responses_relay_runtime_inner.rs:233   build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01)
```
`routecodex.v3.operation.normalize_request_losslessly` 与 `routecodex.v3.operation.govern_chat_request` 在 main 上**仅出现于 `precompiled.rs` 的 `OPERATOR_NAMES` 常量与 `tests.rs`**，无生产 `Operator` 实现。

**(d) Direct 请求链基本绕过算子。**
`kernel/v3_direct_core.rs` 的请求处理链（注释原文 `standardize -> route -> select -> policy -> wire -> transport -> send`）中：
```
:150   C::build_standardized(raw)              // codec 内联，非算子
:613   C::run_request_projection(...)          // 直接产出 V3Provider12ResponsesWirePayload
:644   C::run_provider_transport(wire)         // 直接产出 transport request
```
`kernel/*` 目录下对 `ProviderRequestStage` 的引用为 **0**；`build_v3_provider_req_outbound_*` / `build_provider_req_compat_06*` 在 `kernel/**` 中调用为 **0**。Direct 只在 `resolve_target` / `plan_execution` / Error 链使用算子。

### 3.3 未合并分支能补到什么程度

`codex/v3-request-operator-integration-20261202` 的 `provider_request.rs` 已含完整 7 算子枚举：
```
routecodex.v3.operation.resolve_target / plan_execution / govern_chat_request
routecodex.v3.operation.project_standard_provider_request / adjust_provider_private_request
routecodex.v3.operation.encode_provider_wire / construct_transport_request
enum RequestStage { ... }
fn project_v3_direct_provider_request / govern_v3_direct_request / run_v3_encode_direct_provider_wire
```
外加新文件 `request_ingress.rs`（`normalize_request_losslessly` 算子 + `run_v3_relay_request_ingress` + `normalize_v3_direct_request`）。

**若该分支合并**：请求链可达 **9/9 生产接线，并覆盖 Direct 原生路径**（含 `normalize_v3_direct_request` / `project_v3_direct_provider_request` / `govern_v3_direct_request` / `run_v3_encode_direct_provider_wire`）。

---

## 四、响应链算子化覆盖度（Response，5 节点）

### 4.1 逐节点实证

| # | 图节点 | 实现文件 | 接线方式 | 判定 |
| --- | --- | --- | --- | --- |
| 1 | `adjust_provider_private_response` | `hub_v1/provider_resp_compat_02_provider_compat.rs:15` | 整图第 1 步 | **已接线** |
| 2 | `normalize_provider_response` | `hub_v1/resp_inbound_02_normalized.rs:13` | 整图第 2 步 | **已接线** |
| 3 | `govern_chat_response` | `hub_v1/resp_chat_process_03_governed.rs:22` | 整图第 3 步 | **已接线** |
| 4 | `inverse_project_client_response` | `hub_v1/resp_outbound_05_client_semantic.rs:8` | 整图第 4 步 | **已接线** |
| 5 | `frame_committed_client_response` | `hub_v1/server_resp_outbound_06_client_frame.rs:9` | 整图第 5 步 | **已接线** |

### 4.2 响应链是唯一真正整图执行的分支

```
relay_runtime_core.rs:607  run_v3_relay_response_json_graph(...)      // 单源单汇装配 5 算子
relay_runtime_core.rs:787  run_precompiled_response_graph(initial_payload, operators)   // 整图执行
```
四个 Relay 协议 JSON 收口全部走此函数（实证调用点）：
```
openai_chat/openai_chat_relay_runtime.rs:468
gemini/gemini_relay_runtime.rs:696
anthropic/anthropic_relay_runtime/response_closeout.rs:130
responses/responses_relay_json_hooks.rs:121
```

### 4.3 响应链三处缺口

**(a) SSE 响应链算子调用为 0。**
```
grep -c "ResponseOperator" 与 sse 相关 = 0
relay_runtime_core.rs:2350   C::project_sse(...)     // 协议 codec 直调，非算子
```
SSE 投影走 `V3RelayProtocolCodec::project_sse`（各协议各自实现：anthropic `:698`、gemini `:364`、openai_chat `:1372`），**完全不经 Response 图**。`docs/architecture/dagpipe/graphs/responses-sse-client-frame-commit.graph.json` 已登记但**无对应 Rust 算子实现**（`grep -rn "SseOperator"` 全仓 0 命中，仅在旧审计文档 `2026-11-30-operator-migration-plan.md:17` 中被声称存在——**该文档声称已过时失真**）。

**(b) `hosted path`（REQ02 hosted）仍未收口。**
`docs/architecture/v3-verification-map.yml:4613` 原文：
> `inverse_project_client_response has ordinary Anthropic Relay wiring through resp_outbound_05_client_semantic.rs; its hosted path remains pending REQ02 and is not a released API symbol`

**(c) 全局验收未完成。**
`v3-mainline-call-map.yml:9991` 状态：`precompiled_sese_slices_runtime_bound_global_acceptance_pending`，附注 `full_global_error_cutover_pending`。

---

## 五、错误链算子化覆盖度（Error，6 节点）

| # | 节点 | 实现 | 接线 |
| --- | --- | --- | --- |
| 1 | `err01_source_raised` | `operators/err01_source_raised.rs` | Relay + Direct `direct_runtime_helpers.rs:190` + disconnect/target-origin |
| 2 | `err02_classified` | `operators/err02_classified.rs` | `error_decision.rs` → `run_precompiled_error_02_to_05` |
| 3 | `err03_target_local_action` | `operators/err03_target_local_action.rs` | 同上 |
| 4 | `err04_target_exhaustion` | `operators/err04_target_exhaustion.rs` | 同上 + `direct_runtime_helpers.rs:129` |
| 5 | `err05_execution_decision` | `operators/err05_execution_decision.rs` | 同上 + `direct_runtime_helpers.rs:140` |
| 6 | `err06_client_projected` | `operators/err06_client_projected.rs` | `run_v3_error_06_terminal_projection_operator` |

**判定：错误链是三链中最完整的一条**——6/6 有独立 `impl Operator` 文件，且 Relay/Direct/连接断开/target-origin 四类生产入口全部接线。仅缺 `full_global_error_cutover` 的全局验收结论。

---

## 六、算子化覆盖度汇总

```
                    图定义   实现存在   生产接线   整图执行
Request   9 节点     9/9       9/9        3/9*      0/1
Response  5 节点     5/5       5/5        5/5       1/1 (唯一)
Error     6 节点     6/6       6/6        6/6       部分(02→05 子图)
合计     20 节点    20/20     20/20      14/20       -

* 请求链 3/9 指「真正经 Operator 执行」的节点；节点 6 实现存在但未串联，
  节点 2/5 在 main 上无实现。合并待交付分支后可达 9/9。
```

### 缺口清单（按影响排序）

| 优先级 | 缺口 | 位置 | 影响 |
| --- | --- | --- | --- |
| **P0** | 请求链整图未执行，节点 2/5 无算子实现，节点 6 未串联 | `relay_runtime_core.rs:1110,1206` | 请求链路一半未算子化；「请求响应完整算子化」目标的最大单点缺口 |
| **P0** | 关键分支 `codex/v3-request-operator-integration-20261202` 未合并 | worktree `.../v3-request-operator-integration-20261202` @ a39b1d9ad7 | 已完成的 60 文件改动未进入主线 |
| **P1** | SSE 响应链 0/5 算子 | `V3RelayProtocolCodec::project_sse` 各协议实现 | 流式路径完全游离于算子体系外 |
| **P1** | Direct 请求链绕过算子 | `kernel/v3_direct_core.rs:150,613,644` | Direct 仅 route/plan/error 算子化 |
| **P2** | `hosted path`（REQ02）未收口 | `v3-verification-map.yml:4613` | `inverse_project_client_response` 非 released API |
| **P2** | 全局验收未完成 | `v3-mainline-call-map.yml:9991` | slices 已 bound，但 cutover 未宣布 |
| **P3** | 文档失真 | `docs/audits/2026-11-30-operator-migration-plan.md:17` 称 `SseOperator<F>` 存在 | 实际全仓 0 命中，误导后续判断 |
| **P3** | stash 堆积 93 条 | `git stash list` | 含 `stash@{27}: req02-r382 before origin/main rebase` 等历史算子化候选，存在被遗忘的可用工作 |

---

## 七、后续建议

### 7.1 立即（本轮可决策）

1. **优先合入 `codex/v3-request-operator-integration-20261202`**。这是投入产出比最高的一步：60 文件、已构成完整 7 算子枚举 + `request_ingress.rs`，且该 worktree 自身干净。合并后请求链从 3/9 直接到 9/9，并顺带覆盖 Direct 原生路径。
   - **合并前门禁**：`cargo check -p routecodex-v3-runtime --lib` + `verify:v3-operation-runner-dagpipe` + `verify:v3-dagpipe-governance` + `verify:v3-architecture-ci` + `protocol_mode_lock` + `responses_request_order_contract`（负担真实入口证据）。
   - 该项目已有「20 个 worktree 上限」约束，合并后可回收一个 worktree 名额。

2. **区分「图执行」与「节点执行」的报告口径**。当前 `binding_pending=0` 与 `verify:*dagpipe = ok` 会被误读为「已完成算子化」。建议在 `v3-mainline-call-map.yml` 或独立台账中新增一个字段区分 `executed_as_whole_graph` / `executed_as_node_slice` / `bypassed`，否则治理绿灯持续掩盖 P0 缺口。

### 7.2 近期

3. **SSE 响应链立项**。`responses-sse-client-frame-commit.graph.json` 已登记但无实现。建议按「先 Responses 单协议打通，再横向四协议」推进，并在 `project_sse` 内接入 `frame_committed_client_response` 算子而非重写整个流式状态机。

4. **修正失真文档**。`docs/audits/2026-11-30-operator-migration-plan.md:17` 的 `SseOperator<F>` 声明需更正，并在 AGENTS.md 增加一条「审计文档中的实现存在性声明必须可被 `grep -rn` 复现」的教训。

### 7.3 治理性

5. **清理 93 条 stash**。其中 `stash@{27}: req02-r382 before origin/main rebase` 明确与请求链算子化相关。建议逐条判定「已合入 / 有价值待恢复 / 可丢弃」，避免算子化历史工作沉没。

6. **worktree 数量已达上限 20**。按 AGENTS.md「不强删活动/有未交付内容的工作树」，应先交付 `v3-request-operator-integration-20261202`，再清理已合并线（如 `v3-response-operator-integration-20261202` 与 main 同点，可直接回收）。

---

## 八、证据索引（可复现）

```bash
# 工作树
git status --porcelain=v1 --untracked-files=all        # 空
git branch --show-current                              # main
git rev-parse --short HEAD                             # 38aef46757
git worktree list                                      # 20 个

# 构建与治理
cd v3 && cargo check -p routecodex-v3-runtime --lib    # Finished 28.49s
node v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs   # ok
node scripts/architecture/verify-v3-dagpipe-governance.mjs            # 12 graphs PASS

# 请求链整图零生产调用
grep -rn "run_precompiled_request_graph" v3/crates/    # 仅 mod.rs:90 + tests.rs:547

# 请求链节点 2/5 无实现
grep -rn "routecodex.v3.operation.normalize_request_losslessly" v3/crates/
  # 仅 precompiled.rs:39 (常量) + tests.rs:483 (测试)
grep -rn "routecodex.v3.operation.govern_chat_request" v3/crates/
  # 仅 precompiled.rs:35 + tests.rs:507

# 响应链整图唯一生产调用
grep -rn "run_precompiled_response_graph" v3/crates/   # relay_runtime_core.rs:787 + tests.rs:612

# SSE 无算子
grep -rn "SseOperator" v3/crates/                      # 0 命中

# Direct 绕过
grep -rn "ProviderRequestStage" v3/crates/*/src/kernel/ # 0 命中

# 调用账本
grep -c "binding_pending" docs/architecture/v3-mainline-call-map.yml   # 0

# 未合并分支
git merge-base --is-ancestor codex/v3-request-operator-integration-20261202 main  # NO
git diff --stat main...codex/v3-request-operator-integration-20261202  # 60 files
```
