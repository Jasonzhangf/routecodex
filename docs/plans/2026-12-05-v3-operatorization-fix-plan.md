# RouteCodex V3 全局算子化修复计划（可执行版）

- 计划日期：2026-12-05（America/Los_Angeles）。本轮由服务重启后的隐式编排者直接撰写；P1 四条只读复核子任务（`task-b3925b78` Gemini 预算/双封帧 / `task-5843f705` Error 生产图接线点 / `task-4eb01f22` CI·H2 别名·fmt·scoped gate / `task-16a44583` 公开回归矩阵 + 交付账本）仍在 running，其结论仅用于交叉复核，不阻塞本计划交付。
- 基线：本地 `main` == `origin/main` == `91ee024e62`（`#717`/`#720`/`#721` 已合入，`#722` 仅改 `AGENTS.md`）
- 证据来源：`docs/audits/2026-12-05-v3-project-operatorization-audit.md`（同日审计报告，下称「主审计」）+ 本文内嵌的源码复跑
- 范围：仅响应链与错误链的产品代码修复。Hosted Search（`#719`）、H2 退役（`#718`）、Provider Usage 扩容（`#705`）沿现有 PR 由各自负责人推进，不在本计划内。
- 顺序：P2（Gemini 双封帧/双预算收口）→ P3（Error 图接线 + 文档口径对齐 + 调用账本订正 + CI 格式回执）→ P4（回归矩阵补全）。P2 与 P3 在写域上不交叉，可在 P2 落地后并行开工；P4 依赖 P2/P3 的公开回归落地。

## G0 前置（阻塞一切实施）

1. `cargo check --manifest-path v3/Cargo.toml --workspace` 必须 exit=0。主审计 §3 第三条已记录 `cargo fmt -p routecodex-v3-runtime -- --check` exit=1，P1c 实测精确形态为 **4 个 hunk，全部落在 `gemini_relay_runtime.rs`**：`:2`（`use futures_util::StreamExt;` 插入位置）、`:12`（旧位置删除）、`:636`（`let frame = ...` 折叠为单行）、`:644`（`committed.push(frame).map_err(...)` 折叠为单行），无语义差异，属 `#721` 遗留格式噪声。因此 fmt 与 check 在 P2 提交前必须同时绿。
2. `git status --porcelain`：只允许既有 untracked 审计文档与本计划文件。任何 tracked 污染先处置再开工。
3. 单入口复核：`grep -n "execute_v3_operation_runner_response_frame_committed_client_sse\|ResponseStage::Frame" v3/crates/routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs` 必须仍唯一指向 `pub(crate)` 入口。本计划全部 SSE 改动都必须经该入口，不得另起 `ResponseStage::Frame.run`。

## P2 · Gemini SSE 双封帧 / 双预算 / typed 错误归属收口

### G2.1 已复现事实（本轮源码 spot-check）

- 单帧投影 `project_v3_gemini_client_sse_stream`（`v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs:633-665`）：闭包内 `:642` 新建 `V3CommittedClientSseBuilder::with_budget(V3AttemptBudget::process_default())` → `push` → `mark_last_frame_as_terminal` → `seal_after_validated_terminal`，单帧即封口。
- 同名 `process_default()` 在生产路径仍有另外两处非测试命中（不在 Gemini 目录内）：`hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:57`、`hub_v1/codecs/responses/responses_relay_runtime.rs:1007`。这两条不在本计划 P2 范围内（属于 Anthropic/Responses 已算子化 SSE 出口的合成投影分支），仅登记备查，避免被误判为 Gemini 特有问题。
- 真实预算合同：`v3/crates/routecodex-v3-runtime/src/execution_control.rs:617` `V3AttemptBudget::process_default()` 在注释中被显式限于「合成投影与测试」。生产用 `from_manifest`（同文件 `:276`、`:486`）。
- Runtime 外层仍用真实请求的 `attempt_budget` 再次执行共享 Frame：`v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs:2543`（缓冲）/`:2574`（流错误分类）；外层 Frame 执行点实测为 `relay_runtime_core.rs:2663` → `:47`（`frame_projected_sse_attempt`）→ `:63`（`ResponseStage::Frame.run`）/ `:72`（`seal_after_validated_terminal`）。
- 同一帧两次 `Frame` 执行、两层内存预留、`Bytes → Vec<u8>` 复制、`process_default()` 进入生产路径 —— 主审计「剩余缺口 §1」已锁定这四项。
- **帧调用次数是 N+1 而非 2**（P1a 实测）：内层 `gemini_relay_runtime.rs:636` 每帧跑一次（流式下 N 帧即 N 次），外层只在尝试结束时跑一次；Gemini wire 流式路径合计 N+1 次。
- **「双预算」= 两套不同数值来源**（P1a 实测）：内层 `process_default()` 取 `V3AttemptStoreLimits::default()`（`execution_control.rs:114-124`，即 `V3_COMMITTED_SSE_*` 常量）；外层取编译期 manifest 配置（`relay_runtime_core.rs:1362` 处的 `request_execution_control.attempt_budget()`）。内层的常量为真实预算的子集或超集均不可控，故内层封口判定的语义与真实请求预算无关。
- **`process_default()` 生产残留共 3 处**（P1a 实测，`grep -rn "process_default()" hub_v1/`）：`gemini/gemini_relay_runtime.rs:642`、`responses/responses_relay_runtime.rs:1007`、`anthropic/anthropic_relay_runtime_helpers.rs:57`。三者的 `ResponseStage::Frame` 共享入口外壳形态完全对称，可同批收口（见 U2-D）。
- **`Bytes → Vec<u8>` 复制点精确两处**：单帧 `gemini_relay_runtime.rs:405` `Ok(frame.to_vec())`；流式 `:903` `let item = Ok(frame.to_vec())`。改造后仅剩外层 `V3RelayClientSseStream`（`skeleton/relay_runtime_shared.rs:1334-1335`，`Item = Result<Vec<u8>, String>`）必需的 1 次。

### G2.2 改造目标

把「每帧封口 + 默认预算」消融为「整次尝试一次提交」。Gemini 的单帧投影只产出语义 `Value`，封帧边界与真实预算归 Runtime 端的一次 `Frame` 执行；本地 builder 失败走 typed 错误链，不再以 `String` 退回流消费者触发上游分类。

### G2.3 实施单元（写域互斥）

| 单元 | 文件 | 动作 | 写域 |
|---|---|---|---|
| U2-A | `hub_v1/codecs/gemini/gemini_relay_runtime.rs` | 删除闭包内 `V3CommittedClientSseBuilder::with_budget(process_default())` 链路；保留 `FrameCommittedClientResponseJsonOperator::encode_sse_data` 产出语义帧；`project_v3_gemini_client_sse_stream` 返回类型改为「语义帧 + 真实 attempt 预算引用」或改由调用方注入 builder 工厂 | `gemini/gemini_relay_runtime.rs` |
| U2-B | `hub_v1/skeleton/relay_runtime_core.rs` | `enqueue_sse_client_chunks` 收集语义帧不再复制为 `Vec<u8>`；单次 `execute_v3_operation_runner_response_frame_committed_client_sse` 持有真实 `attempt_budget`，整次尝试 seal 一次；本地封帧错误改走 `routecodex_v3_error::build_v3_error_01_source_raised` typed 链；骨架 trait `project_sse` 签名（`relay_runtime_core.rs:989-999`）与返回类型 `V3RelayProjectedSseStream` 不触碰 | `skeleton/relay_runtime_core.rs` |
| U2-C | `hub_v1/codecs/gemini/` 测试 + `v3/crates/routecodex-v3-server/tests/gemini_sse_attempt_public.rs`（762 行） | 增补多帧单 chunk、跨协议单帧（`:378` 非 Gemini-wire 分支，当前零覆盖）、紧预算（`attempt_max_bytes/attempt_max_frames/request_max_bytes` 在该测试文件 `grep` 0 命中）、错误前缀隔离、原始上游状态保留（`429`/`provider_status` `grep` 0 命中）五类公开回归 | 测试文件 |
| U2-D | `responses/responses_relay_runtime.rs` + `anthropic/anthropic_relay_runtime_helpers.rs` | 与 Gemini 对称收口的防复发批次：确认两处 `process_default()` 是否同样构成「codec 自建封口 + 默认预算」双层；成立则纳入同批改造，不成立则登记豁免理由并保留 `grep` 断言 | 两个 codec 文件（与 U2-A 写域互斥） |

- U2-A 的类型连锁点（P1a 实测，改造前必须先处理）：`gemini_relay_runtime.rs:827` 流状态字段 `inflight_committed: VecDeque<V3ResponsesRelayClientStream>` 需换装为 `VecDeque<Vec<u8>>` 或 `VecDeque<Result<Vec<u8>, String>>`；`:900-906` 的 `pop_front → next().await → push_front` 退化为直接取出 `Ok(frame)`；`:1023-1025` 入队改为 `.map(|(_, frames)| frames)?`。骨架 trait 签名不动。
- **U2-C 是 U2-A/U2-B 的唯一回归防线**：`:402` 单帧路径在改造后若 `:378` 跨协议分支无覆盖率，将失去任何公开回归保护，故 U2-C 必须与 U2-A/U2-B 同批落盘，不得后置。

- U2-A 与 U2-B 同一改动链但写域不重叠，可由两名 worker 并行起草，合并顺序：先 U2-A（语义帧出口），后 U2-B（Runtime 单次提交）。U2-C 作为唯一回归防线与之同批落盘（可并行起草，但必须在同一合并批次内验收）。

### G2.4 P2 验收

- `grep -n "process_default" v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/` 仅剩 0 命中（或全部位于 `#[cfg(test)]` 块内）。
- Gemini 一条完整尝试中 `ResponseStage::Frame` 调用次数 = 1（可用新增公开回归的 `node_trace` 断言）。
- 公开回归 `gemini_sse_attempt_public.rs` 至少新增 5 条：多帧单 chunk、跨协议单帧、紧预算触发封口、错误前缀隔离、上游状态保留。
- `cargo check -p routecodex-v3-runtime -p routecodex-v3-server` exit=0；`cargo fmt -p routecodex-v3-runtime -- --check` exit=0（P1c 复现的 4 个 hunk 全部消失）。
- `grep -rn "process_default()" v3/crates/routecodex-v3-runtime/src/hub_v1/` 三处生产命中全部消除，或被 U2-D 显式豁免并附理由。
- 独立 review：核对帧字节与改动前逐字节一致、闭包返回 `(Value, T)` 不变、错误分支语义与 §P3 文档口径一致。

## P3 · Error 六节点图接线 + 文档口径对齐 + CI 证据补齐

### G3.1 已复现事实

- 编译图存在：`docs/architecture/dagpipe/v3.operation_runner.error.graph.json` 已被 `operation_runner/precompiled.rs:14` `include_str!`。
- 调用账本 `docs/architecture/v3-mainline-call-map.yml:10072` 的 `summary` 字段已经声明「runtime precompiles once + executes three canonical SESE slices: Error01 / Error02-05 / Error06」。生产实际调用与之不符。
- 生产仍走手工串联：`hub_v1/codecs/gemini/gemini_relay_runtime.rs:1145/:1228`（Err01）+ `:1234`（Err02–05）、`hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:790/:881/:887/:938`、`hub_v1/codecs/openai_chat/openai_chat_relay_failure_output.rs:116/:122/:213`、`hub_v1/responses_relay_failures.rs:497/:866/:873`、`hub_v1/skeleton/relay_runtime_shared.rs:1748` —— 共 6 个文件，全部直接调 `build_v3_error_01_source_raised` + `run_v3_error_02_to_05_decision_operators`，无一条经编译图或 `ErrorStage` 切片。
- 门禁 `v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs:1528` 当前只校验图结构（单 `source-failure` 输入、单 `internal-error-outcome` 输出），未校验生产调用锚点是否真的指向 ErrorStage 切片入口 —— 因此退回 builder 直调不会被现有门禁检出。
- 文档口径冲突：`.appsdk/requirements.json` `routecodex-client-provider-error-decoupling` v9 + `v3/crates/routecodex-v3-server/tests/fa22072_error_decoupling.rs:936` 允许「确已耗尽且持有最后一次合格真实 HTTP witness」时投影；`AGENTS.md:11` 部分旧段仍写「耗尽一律断流」。

### G3.2 实施单元

| 单元 | 范围 | 动作 |
|---|---|---|
| U3-A | `operation_runner/precompiled.rs` + 新增 `ErrorStage` 切片入口 | 暴露「按生产入口切片」的 Error 阶段执行 API：Err01 命名入口、Err02–05 决策切片、Err06 终态切片，均消费 `include_str!` 的编译图。API 形状对齐 `run_precompiled_request_graph` 的切片风格 |
| U3-B | U3-A 落地后，依次替换 6 个文件的手工串联：`gemini_relay_runtime.rs` / `anthropic_relay_runtime_helpers.rs` / `openai_chat_relay_failure_output.rs` / `responses_relay_failures.rs` / `skeleton/relay_runtime_shared.rs` / 其余命中点 | 把 `build_v3_error_01_*` + `run_v3_error_02_to_05_decision_operators` 改为调用 U3-A 的切片入口；保留 typed 返回类型 |
| U3-C | `docs/architecture/v3-mainline-call-map.yml:10072` | 订正调用账本：当前 `summary` 已声明「三切片」但生产未执行；落地 U3-A/B 后保留该声明并补一条 grep 锚点供门禁使用 |
| U3-D | `v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs:1528` | 当前 `:1528` 只校验图结构（输入 `source-failure` / 输出 `internal-error-outcome`），扩展为「生产调用锚点必须指向 ErrorStage 切片入口」断言，可检出退回 builder 直调 |
| U3-E | `AGENTS.md:11` 旧段落 | 与 `.appsdk/requirements.json` v9 对齐：耗尽且持 witness 时投影；无 witness、内部 599、取消保持 typed 断流。不修改 `.appsdk/requirements.json` |
| U3-F | `cargo fmt -p routecodex-v3-runtime -- --check` | 修复 `#721` 遗留 Gemini 文件格式差异；补一条 scoped job 内的 fmt 检查回执 |

- U3-A 阻塞 U3-B，二者串行。U3-C/D/E/F 与 U3-A/B 写域不重叠，可与 U3-A 并行起草；U3-D 需等 U3-A 定型后再合并。
- U3-B 多文件由多个 worker 按协议拆分（Gemini / Anthropic / OpenAI Chat / Responses / shared），写域互斥。

### G3.3 P3 验收

- `grep -rn "build_v3_error_01_source_raised\|run_v3_error_02_to_05_decision_operators" v3/crates/routecodex-v3-runtime/src/hub_v1/` 仅在 `#[cfg(test)]` 块内命中，生产路径 0 命中。
- 公开入口断言：新增 1 条 HTTP JSON、1 条 SSE、1 条 WebSocket 的错误回归，覆盖「最终真实 HTTP witness 投影 / 内部 599 typed / 取消 typed / 可恢复尝试经 Err05 → 新尝试」四态；复用并扩展 `fa22072_error_decoupling.rs`。
- `verify-v3-operation-runner-dagpipe.mjs` 新断言通过；故意退回直调时该断言必须失败（一次性反向验证）。
- `AGENTS.md:11` 与 `.appsdk/requirements.json` v9 文本一致，`grep -n "耗尽" AGENTS.md` 不再出现「一律断流」。
- `cargo fmt -p routecodex-v3-runtime -- --check` exit=0 并附 scoped job 回执。

## P4 · 公开回归矩阵与交付账本

### G4.1 范围

- Gemini：`v3/crates/routecodex-v3-server/tests/gemini_sse_attempt_public.rs:566` 起，按 §P2 新增的 4 条回归补齐 `node_trace` 断言。
- Error：`v3/crates/routecodex-v3-server/tests/fa22072_error_decoupling.rs:936` 起，按 §P3 新增 4 态回归。
- 主线门禁：Rust H2 CLI 回放入口已就绪，实测路径为 `v3/crates/routecodex-v3-cli/tests/h2_p6_controlled_replay.rs`（非 `-server` crate），根 `package.json:158` 的 `test:v3-h2-p6-controlled-replay` 已正确指向它。
- H2 别名退役最小落点（P1c 实测）：`package.json:156` 与 `:157` 是**双条**断链，均指向不存在的 `scripts/architecture|scripts/tests`（真实文件在 `v3/scripts/architecture/verify-v3-h2-equivalence-harness.mjs` 与 `v3/scripts/tests/v3-h2-equivalence-red-fixtures.mjs`）。两条要么改指向 `v3/scripts/` 真实路径，要么直接删除别名并以 Rust CLI 回放为唯一验收路径。
- 交付账本：`rcc status` / `4444` / `7777` / `10000` `/health` 已在主审计中回执；P2/P3 合入后需在 `#722` 之后的下一个产品 PR 中补一次真实运行版本 + 同入口回放样本回执。

### G4.2 P4 验收

- 一条命令跑齐公开回归：`cargo test -p routecodex-v3-server --test gemini_sse_attempt_public --test fa22072_error_decoupling --test h2_p6_controlled_replay` exit=0。
- `git grep -n "verify:v3-h2-equivalence-harness" package.json` 0 命中，或该入口已指向 `v3/scripts` 真实路径；`node v3/scripts/architecture/verify-v3-h2-equivalence-harness.mjs` 与 `node v3/scripts/tests/v3-h2-equivalence-red-fixtures.mjs` 实跑不再 `MODULE_NOT_FOUND`。
- scoped gate 补强（P1c 实测）：scope 判定已迁至 Rust（`v3/ci/src/scope.rs:127` 的 `write_scope`），但调度仍残留 Node（`.github/workflows/test.yml:213`/`:216` 的 `node v3/scripts/run-v3-cargo-test.mjs`，`scope.rs:69`/`:95` 的 workflow 正则）。当前 scoped 作业**不含** `cargo fmt --check`（`test.yml` 内 `grep "cargo fmt"` 0 命中）——这正是 `#721` 格式缺口漏网的机制。补强项：在 `v3/ci` 的 scoped Rust 判定中新增 `cargo fmt --check` 归类与执行，并逐步把 `test.yml` 的 Node 调度迁入 `v3/ci`。

## 风险与不做的事

- 不动共享入口签名 `execute_v3_operation_runner_response_frame_committed_client_sse<F>(Value, F) -> Result<(Value, V3ResponsesRelayClientStream), String>`。闭包返回类型 `(Value, T)` 是硬约束，类型不匹配走最小适配层，无法解决时立即 stop 并 escalate。
- 不动 `Responses` 的 `responses_relay_runtime.rs:1016` 已算子化 SSE 出口，作为对照基线。
- 不动 `.appsdk/requirements.json` v9；文档口径一律以有效需求为准。
- 不动 Hosted Search / H2 退役 / Provider Usage 扩容的产品代码；三者沿现有 PR 由负责人合流。
- 不删除任何审计文档；新增内容一律追加小节，不复写主审计结论。
- 全部改动合并前必须经独立 review 通过；review 重点：帧字节逐字节等价、错误分支语义不变、闭包生命周期与 `Send + Sync + 'static` 约束。

---

# 附录 A · 四段式总表（tkt-ceo-0003 补充，2026-12-05T10:5x UTC）

> 说明：以上 G0/P2/P3/P4 正文是本计划的执行细则，保留不动。本附录按 CEO 指定的四段结构（① 当前状态 ② 收口顺序 DAG ③ 行动项闭环 ④ 验收完成条件）做一次顶层层级的整合，并给出正文用 P2/P3/P4 编号、CEO 票面用 P0/P0a/P1/P2/P3 编号的对照，避免两人各说各话。所有锚点在 HEAD=`91ee024e62` 复核。

## A.1 当前状态（已复现事实，非推断）

**请求与响应主链已接通的部分**
- 请求链九阶段接通；响应链四协议 Relay JSON 走整图或同图后段；Relay SSE 与 Direct JSON/SSE 已共用「完整尝试一次 Frame 提交」（`#717`/`#720`/`#721` 已合入 `main`）。
- 唯一已完全算子化的对照基线：Responses SSE 出口 `hub_v1/codecs/responses/responses_relay_runtime.rs:1016` → 共享入口。

**剩余缺口 A：Gemini SSE 双层封帧 + 双预算**
- 内层：`hub_v1/codecs/gemini/gemini_relay_runtime.rs:633-657`，`:636` 走共享入口 `ResponseStage::Frame`，`:642` 自建 `V3CommittedClientSseBuilder::with_budget(V3AttemptBudget::process_default())`，`:646-652` 打终态后自行 `seal_after_validated_terminal`。
- 外层：`hub_v1/skeleton/relay_runtime_core.rs:2543`（真实 `attempt_budget`）→ `:2663` → `:47` → `:63`（`ResponseStage::Frame.run`）/`:72`（seal）。故 Gemini wire 流式路径每帧 1 次内层、尝试结束再 1 次外层 = **N+1 次**。
- 双预算 = 两套数值来源：内层 `V3AttemptStoreLimits::default()`（`execution_control.rs:114-124` 的 `V3_COMMITTED_SSE_*` 常量），外层 manifest 配置（`relay_runtime_core.rs:1362`）。`execution_control.rs:617-618` 明文限定 `process_default()` 仅用于「合成投影与测试」。
- `process_default()` 生产残留 3 处（完全对称）：Gemini `:642`、Responses `responses_relay_runtime.rs:1007`、Anthropic `anthropic_relay_runtime_helpers.rs:57`。
- `Bytes → Vec<u8>` 复制：单帧 `gemini_relay_runtime.rs:405`、流式 `:903`；改造后应只剩外层 `V3RelayClientSseStream`（`relay_runtime_shared.rs:1334`）必需的 1 次。
- 类型连锁点（改造前必须先处理）：`:827` `inflight_committed: VecDeque<V3ResponsesRelayClientStream>`、`:900-906` pop→next→push 循环、`:1023-1025` 入队；骨架 trait `relay_runtime_core.rs:989-999` 签名不触碰。

**剩余缺口 B：Error 六节点图已编译但生产直调 builder**
- 图已编译：`hub_v1/operation_runner/precompiled.rs:14` `include_str!` + `:303` `pipeline_runtime::compile(error_graph…)`。仓库内**路径订正**：真实位置是 `src/operation_runner/precompiled.rs`（并非 `hub_v1/operation_runner/…`），CEO 票面 `precompiled.rs:305` 顺移为 `:303-309`。
- 生产直调 Err01：`gemini_relay_runtime.rs:853`、`responses_relay_runtime_inner.rs:509`、`openai_chat_relay_runtime.rs:608`、`responses_relay_failures.rs:488`、`kernel/direct_runtime_helpers.rs:190`。
- 生产直调 Err02–05：`operation_runner/error_decision.rs:34` `run_v3_error_02_to_05_decision_operators_with_target_recovery`（被 `provider_failure_runtime_policy` / `direct_runtime_helpers.rs:269` 直串）。
- 生产直调 Err06：`responses_relay_failures.rs:1240` `routecodex_v3_error::build_v3_error_06_client_projected_from_v3_error_05`，绕开 `operation_runner/operators/err06_client_projected.rs:7` 的 `execute_v3_operation_runner_error_err06_client_projected`（该操作符目前只有 `error_decision.rs:85` 与自身测试在调）。
- 账本失实：`docs/architecture/v3-mainline-call-map.yml:10072` 仍声明 executes three canonical SESE slices。
- 终态合同（本轮实测订正）：`.appsdk/requirements.json` `routecodex-client-provider-error-decoupling` v9（`status=active`）要求「只有最后一个可尝试的完整身份返回真实 Provider HTTP 错误且声明候选确已耗尽时，才按客户端协议必要转换透传该真实错误」；`tests/fa22072_error_decoupling.rs:936` `final_provider_error_projects_native_responses_sse_error_event` 是该合同的公开锚点。
- **AGENTS.md 侧无需订正，CEO 票面口径已过期**：`AGENTS.md:9` 明写「current provider-error terminal rule is declared in `.appsdk/requirements.json` under `routecodex-client-provider-error-decoupling` v9」；`AGENTS.md:13` Provider HTTP error 段落的终态条件已经是「if the last attempt carries a `V3ExternalHttpWitness` … project it … otherwise terminate transport cleanly」，与 v9 一致。`grep -n "耗尽\|一律断流" AGENTS.md` = 0 命中，不存在待订正的「耗尽一律断流」旧段落。故 U3-E 降级为「只读一致性核验」，不产生文档改动。

**剩余缺口 C：CI / H2 / 交付**
- H2 别名：`package.json:156` `verify:v3-h2-equivalence-harness` → `scripts/architecture/...mjs`、`:157` `test:v3-h2-equivalence-red-fixtures` → `scripts/tests/...mjs`，两者均不存在于仓库根 `scripts/`，实跑 `MODULE_NOT_FOUND`；真实脚本在 `v3/scripts/`。
- Rust H2 回放已就绪：`package.json:158` 指向 `v3/scripts/run-v3-cargo-test.mjs -p routecodex-v3-cli --test h2_p6_controlled_replay`，测试体 `v3/crates/routecodex-v3-cli/tests/h2_p6_controlled_replay.rs:473` `h2_p6_cli_controlled_upstream_replay_covers_equivalence_baseline`（1456 行）。
- `cargo fmt`：`cd v3 && cargo fmt --check` EXIT=1，4 个 hunk 全在 `gemini_relay_runtime.rs`（`:636`/`:644` 折叠 + import 位置两处），属 `#721` 合入 main 的既成事实。
- scoped gate：判定已在 Rust（`v3/ci/src/scope.rs:127`），但 `.github/workflows/test.yml:213`/`:216` 仍走 Node 调度（`v3/scripts/run-v3-cargo-test.mjs`）；scoped 作业内**无** `cargo fmt --check`，即 `#721` 漏网机制。
- Hosted Search / H2 合流：#718/#719 仍 OPEN + BEHIND origin/main。
- 旁支：PR #705 Provider Usage 640 MiB 扩容，`v3-fast-gates` FAILURE，独立 owner，不入主线。

## A.2 收口顺序 DAG

```mermaid
flowchart TD
  P0["P0 请求链：#718/#719 rebase 到 origin/main\n（Hosted Search + H2 合流）"]
  P0a["P0a CI 门禁即时修复\n（fmt / H2 别名 / 全量门禁回执）"]
  P1["P1 Gemini SSE 收敛\n（附录 A 缺口 A）"]
  P2["P2 Error 生产图接通\n（附录 A 缺口 B）"]
  P3["P3 主线交付与 CI 收尾"]
  SIDE["旁支 #705 Provider Usage\n独立 owner，不入主线"]

  P0 --> P1
  P0a --> P1
  P1 -->|硬阻塞| P2
  P1 -->|硬阻塞| P3
  P2 -->|硬阻塞| P3
  P0a --> P3
```

- 可并行：P0 与 P0a 写域互斥（前者请求链 codecs，后者 `package.json` / 格式 / CI 配置），可同批开工。
- 硬阻塞：P1 依赖 P0 合入后的基线（避免 #719 rebase 期间与 Gemini 改动撞同一文件）与 P0a 的 fmt 回执（否则 P1 提交自带未格式化噪声，无法判定是新增还是遗留）；P2 依赖 P1 完成（Error 接线点分布在 Gemini/Responses/Anthropic 失败路径，P1 会重排 Gemini 失败路径结构）；P3 依赖 P1/P2/P0a 全部落地后才可信。
- 编号对照：本附录 P1 ↔ 正文 §P2；本附录 P2 ↔ 正文 §P3；本附录 P3 ↔ 正文 §P4 + G0 收尾。

## A.3 行动项闭环

每项格式：目标 / 负责人角色 / 动作 / 预期产物 / 完成证据 / 依赖与恢复条件。

### P0 请求链合流（`#718`/`#719`）
- 负责人角色：请求链 owner（routecodex 项目隐式 Agent 派 worker）。
- 动作：`#719` 与 `#718` 各自 rebase 到 `origin/main`（起点 `91ee024e62`），复验受影响 Rust 公开入口，过必需 CI 后合入。
- 预期产物：两个合入 commit + 删除两个失效 H2 别名的 `package.json` 变更。
- 完成证据：合入 commit sha；Hosted Search「首候选接受 / 续轮配对」公开 HTTP 回归通过；`h2_p6_controlled_replay` 通过回执；`git grep -n "verify:v3-h2-equivalence-harness" package.json` 0 命中或指向 `v3/scripts`。
- 依赖与恢复：依赖 origin 可 push 权限（用户授权范围）；若 rebase 冲突落在 `gemini_relay_runtime.rs`，先让 P1 让路或调整顺序。

### P0a CI 门禁即时修复（可与 P0 并行）
- 负责人角色：CI owner。
- 动作：① `cargo fmt` 只格式订正 `gemini_relay_runtime.rs`（0 语义）；② `package.json:156-157` 两条死别名删除或改指 `v3/scripts/` 真实路径；③ 补跑含 canonical verification stack 的 scoped test，补齐 `#721`/`#722` 跳过的全量门禁回执。
- 预期产物：fmt 提交、`package.json` 订正提交、一份完整 test 回执归档。
- 完成证据：`cd v3 && cargo fmt --check` EXIT=0；`node v3/scripts/architecture/verify-v3-h2-equivalence-harness.mjs` 与 `node v3/scripts/tests/v3-h2-equivalence-red-fixtures.mjs` 实跑不再 `MODULE_NOT_FOUND`；归档的 test 回执含退出码与失败数 0。
- 依赖与恢复：与 P0 无写域冲突，可并行；若 fmt 差异扩散到 Gemini 以外的文件，先停下并回报（说明别处也有遗留）。

### P1 Gemini SSE 收敛（正文 §P2 U2-A/B/C/D）
- 负责人角色：响应链 owner（最大缺口）。
- 动作：摘除 `gemini_relay_runtime.rs:641-652` 单帧 builder 与 `process_default()` 封帧；单帧只产语义帧（仍经 `:636` 共享入口）；完整尝试封口只归 `relay_runtime_core.rs:2543` 外层 builder；单帧 builder 失败改 typed 观察进 Error01（不再经 `String` 回流归因上游）；同批处理 `:827`/`:900-906`/`:1023-1025` 类型换装；U2-D 对称收口 `responses_relay_runtime.rs:1007` 与 `anthropic_relay_runtime_helpers.rs:57`。
- 预期产物：Gemini codec 改动 + 测试增补（`gemini_sse_attempt_public.rs` 5 条）。
- 完成证据：`gemini/` 目录 `grep process_default` 0 命中；一次完整尝试 `ResponseStage::Frame` 调用次数 = 1（`node_trace` 断言）；公开回归覆盖跨协议单帧（`:378` 分支）、紧预算、错误前缀隔离、上游状态保留、多帧单 chunk；`cargo check -p routecodex-v3-runtime -p routecodex-v3-server` EXIT=0；`cargo fmt --check` EXIT=0；独立 review 通过。
- 依赖与恢复：**U2-C 是唯一回归防线，必须与 U2-A/U2-B 同批落盘**；若类型换装后发现骨架 trait 签名必须改，立即 stop 并 escalate（不动共享入口与 trait 签名）。

### P2 Error 生产图接通（正文 §P3 U3-A…F）
- 负责人角色：Error owner。
- 动作：暴露 ErrorStage 切片 API（U3-A，消费已编译图 `operation_runner/precompiled.rs:303`）；把 `provider_failure_runtime_policy.rs:231/2281`、`kernel/direct_runtime_helpers.rs:190/269`、`error_decision.rs:34` 直串与 `responses_relay_failures.rs:1240` 直调改为走切片/`execute_v3_operation_runner_error_err06_client_projected`；订正 `v3-mainline-call-map.yml:10072`；`verify-v3-operation-runner-dagpipe.mjs:1528` 增加「退回 builder 直调必须失败」的公开执行断言；AGENTS.md 只做只读一致性核验（实测已与 v9 一致，无文档改动）。
- 预期产物：ErrorStage API + 6 文件调用点替换 + 账本订正 + 门禁断言 + 文档对齐。
- 完成证据：`grep -rn "build_v3_error_01_source_raised\|run_v3_error_02_to_05_decision_operators"` 生产路径 0 命中；新门禁断言通过且故意退回直调时失败（反向验证）；HTTP/SSE/WebSocket 三入口覆盖最终 witness、内部 599、上游实际状态、无 witness 失败、取消；锚 `fa22072_error_decoupling.rs:936`。
- 依赖与恢复：U3-A 阻塞 U3-B；U3-B 多文件按协议拆 worker（写域互斥）；Err05 可恢复时须交回 Runtime 发起新尝试，终态到 Err06。

### P3 主线交付与 CI 收尾（正文 §P4 + G0）
- 负责人角色：主线交付 owner + CI owner。
- 动作：合入后维持 `main`/`origin` 同步；留存实际合入版 build / 安装 / 正式 restart / 健康（4444/7777/10000）/ 同入口回放 / 样本回执；用 P0a 已复现的 H2 + fmt 缺口检验 scoped gate 是否真能拦（`#721` 漏网即证据）；在 `v3/ci` 的 scoped 判定中新增 `cargo fmt --check`。
- 预期产物：交付回执 + scoped gate 补强提交。
- 完成证据：三端口 `/health` 回执；同入口回放样本；故意注入一个 fmt 偏差时 scoped gate 失败（证明能拦）。
- 依赖与恢复：依赖 P1/P2/P0a 全部落地；push 与正式 restart 属用户授权范围，由项目侧按 AGENTS.md 门禁执行。

### 旁支（不入主线）
- `#705` Provider Usage 640 MiB 扩容：`v3-fast-gates` FAILURE，单独立项、单独 owner 跟。

## A.4 验收完成条件

1. 文档层面：本文件含四段结构（A.1 当前状态 / A.2 DAG / A.3 行动项闭环 / A.4 验收），每条行动项均有负责人角色 + 动作 + 产物 + 证据 + 依赖，正文 §G0/§P2/§P3/§P4 与附录编号已给对照。
2. 锚点层面：附录 A.1 中全部 file:line 在 `91ee024e62` 复核可命中；已知漂移 3 处已订正 —— `precompiled.rs` 实际在 `src/operation_runner/`（`:303` 而非 `:305`）；`gemini_relay_runtime.rs:641-652`（票面 `:641-642` 只覆盖 builder 创建与预算两项）；`error_decision.rs:34`（票面只写 `provider_failure_runtime_policy.rs:2281`，该文件不在 `hub_v1/codecs/` 下，直串入口在 `operation_runner/error_decision.rs:34`）。
3. 洁净度：`git status --porcelain` 只新增/修改本计划文档（untracked），tracked 树零污染，未跑 cargo build/test，未动分支，未 push。
3b. 事实口径：本轮对 CEO 票面的 4 处订正已完成（`precompiled.rs` 路径与行号、`gemini_relay_runtime.rs:641-652` 区间、`error_decision.rs:34` 直串入口、`AGENTS.md` 无待订正旧段落）；计划中不保留已被实测否证的缺口条目。
4. 公开回归矩阵（P1/P2/P3 落地后一次性全绿）：

| 入口 | 验收点 |
|---|---|
| HTTP JSON | 最终真实 HTTP witness 投影 / 内部 599 typed / 上游真实状态保留 / Hosted Search 首候选接受 + 续轮配对 |
| SSE | Gemini 紧预算封口 / 错误前缀隔离 / 多帧单 chunk / 跨协议单帧 / 取消 typed |
| WebSocket | 错误终态 typed / 取消 typed / 无 witness 失败断流 |
| Rust CLI 回放 | `h2_p6_controlled_replay::h2_p6_cli_controlled_upstream_replay_covers_equivalence_baseline`（6 场景） |

5. CI 证据清单（三项必须归档）：`cargo fmt --check` EXIT=0 回执；H2 别名退役回执（0 命中死别名或指向 `v3/scripts` 且实跑不 `MODULE_NOT_FOUND`）；一次完整门禁 test 回执（含 canonical verification stack，覆盖 `#721`/`#722` 跳过项）。
