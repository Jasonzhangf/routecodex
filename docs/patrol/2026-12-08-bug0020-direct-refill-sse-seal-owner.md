# BUG-0020（tkt-user-0023）Direct 多轮 refill SSE 封口收口日志

长期目标：客户端 SSE attempt 的“已封口”凭据只能由封口类型的唯一 owner（`execution_control.rs`，`V3CommittedClientSseBuilder::seal_after_validated_terminal`）铸造；任何 kernel/codec 模块不得在 owner 之外为已投递字节重新建 builder + reservation + seal。成功响应客户端字节与 FIFO 顺序保持不变，不新增 Provider 冷却路径。

关联：BUG-proj--Users-fanzha-0020 / tkt-user-0023 / task-c2776b5e
工作树（本轮）：`/Users/fanzhang/.codex/worktrees/bug0020-refill-assembly-20261208/routecodex`，分支 `codex/bug0020-refill-assembly-20261208`，基线 main `a4b9b37d8`
独占提交：`0fbad7f60ad3f5a95a60a4be8b40beae9d57d3aa`

---

## 第 1 轮（2026-12-08T00:08Z 起）：只读分类与写域交集

### 目的
在不违反写域互斥的前提下，判定 5 处 `.seal_after_validated_terminal()` 生产站点各自的性质，并算出本票可写切片。

### 证据（gh / 源码实测，非票面转述）
- 生产封口站点仍为 5 处，与票面一致：`relay_runtime_core.rs:72`、`anthropic_relay_runtime_helpers.rs:122`、`responses_relay_runtime.rs:1110`、`direct_runtime_helpers_stream.rs:482`、`direct_kernel_entrypoints.rs:618`。
- PR #740（anthropic/responses codec + `relay_runtime_core.rs`）：`state=OPEN`、`isDraft=true`、`v3-fast-gates=FAILURE`、`test=FAILURE`、`mergeCommit=null` ⇒ 两个 codec 目录一行未写。
- PR #744（含 `kernel/direct_runtime_helpers_stream.rs`）：`state=OPEN`、CI 全绿 ⇒ 该文件禁动（且分类上它是 Direct 自身的合法首次封口，不是重复封口）。
- PR #743（`execution_control/tests.rs` + `gemini_sse_attempt_public.rs`）：`state=OPEN`、CI 全绿；其 head 已含「空流封口必 Err / 无终帧封口必 Err / 预算耗尽后不得封口」三条负向契约 ⇒ 票面 A5 不需要我再写生产探针，等 #743 合流即可。
- 11 个 open PR 中，只有 `kernel/direct_kernel_entrypoints.rs` 无归属，写域可用。

### 关键判定（推翻票面 A3 的字面形状）
`direct_kernel_entrypoints.rs:618` 的 `rebuild_direct_committed_sse` 只在 `rounds > 0 || inherited_prefix` 的多轮 Chat Process refill SSE 交付分支被调用；该分支必须先把已投递帧做 `rewrite_direct_sse_terminal_output_items`（终帧承载累积 items/usage）与 `shift_direct_sse_output_index`（避免复用前几轮 index），再重新声明终帧。`V3CommittedClientSseStream` 的字段全私有、公开面只有 `observe` 与 `pub(crate) sealed_frames`，因此票面「改为直接透传已封口流」会丢帧，违反 V1「字节与 FIFO 不变」。正确形态是把跨轮装配收口到封口类型 owner 模块，kernel 只调用。

### 进展差异
本轮 0 处已修；5 处全部保留并逐点给出分类与恢复条件。已升级为需要执行侧裁决。

---

## 第 2 轮（2026-12-08T00:24Z 起）：Option A 获准并实施

### 裁决
派发方明确选用 Option A：在 `execution_control.rs` 新增唯一跨轮装配入口，kernel 删除本地 rebuild 只调用它；其余四处按原合同处理，不得宣称全仓仅剩 1 处。

### 实施（commit 0fbad7f60，仅两文件，+18/−21）
- `v3/crates/routecodex-v3-runtime/src/execution_control.rs:883` 新增 `pub(crate) fn assemble_refill_rounds(frames: &[Vec<u8>], budget: V3AttemptBudget) -> Result<Self, V3AttemptStoreError>`，函数体只复用既有 `V3CommittedClientSseBuilder::with_budget` → `push` → `mark_last_frame_as_terminal` → `seal_after_validated_terminal`，错误原样透传，未新增第二套 builder/reservation/seal，未改 `V3AttemptStoreLimits`，未新增 pub 面或配置开关。
- `v3/crates/routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs:417` 改调该入口；`Err(reason)` 由 `String` 变 `V3AttemptStoreError` 并以 `reason.to_string()` 传给原位置，`V3ChatProcessRefillDeliveryAssembly` 两处字符串、trace/failures 处理、帧顺序/终帧判定/rewrite/shift/预算实参/输出 body 处理全部未改。
- 删除整个 `rebuild_direct_committed_sse`（原 :603-620）。核验：该文件对 `rebuild_direct_committed_sse|V3CommittedClientSseBuilder|seal_after_validated_terminal` **零命中**（grep EXIT=1），旧四条 `failed to ...` 诊断文案无任何仓内消费者（grep 仅命中被删函数本身）。

### 验证（真实命令与退出码）
- `cargo fmt --manifest-path v3/Cargo.toml --all -- --check` → EXIT=0
- `cargo check -p routecodex-v3-runtime --all-targets` → EXIT=0
- `cargo test -p routecodex-v3-runtime --lib execution_control -- --test-threads=1` → 20 passed, EXIT=0（含 `execution_control::tests::sealed_replay_holds_reservation_until_stream_drop` 等）
- `cargo test -p routecodex-v3-runtime --lib` 全量 → 1575 passed, 0 failed, EXIT=0
- 真实入口字节/FIFO 对照组（同命令、同工具链、同 `RUST_MIN_STACK=33554432`）：
  - 基线 main `a4b9b37d8`：`no_response_adjudication_blackbox refill_direct` → 5 passed, EXIT=0
  - 候选 `0fbad7f60`：同一过滤器 → 5 passed, EXIT=0
  - 覆盖的 stable IDs：`refill_direct_crlf_multi_event_chunk_keeps_every_event_public`、`refill_direct_relay_content_parity_public`、`refill_direct_sse_keeps_item_identity_public`、`refill_direct_sse_round_ordering_terminal_then_incremental_public`、`refill_direct_sse_summary_after_diagnostic_cap_public`
  - 说明：默认线程栈下该套件在**基线与候选**都会 `stack overflow (SIGABRT)`，属既有环境事实，不是本提交回归；两侧用同一 `RUST_MIN_STACK` 后等价通过。
- V4 变异自证：把 `assemble_refill_rounds` 内 `builder.mark_last_frame_as_terminal()?;` 删掉后，`refill_direct_sse_round_ordering_terminal_then_incremental_public`（`--exact`）失败 EXIT=101（`both rounds must deliver` / `provider pool exhausted; SSE transport unavailable`）；还原后同命令 EXIT=0。

### 进展差异
Direct 侧第二封口点已消除：`direct_kernel_entrypoints.rs` 再自建 builder + reservation 铸造 committed proof，跨轮装配收口到封口类型 owner。

### 缺口（仍成立，不得写成已完成）
1. `codecs/anthropic/anthropic_relay_runtime_helpers.rs:122` 与 `codecs/responses/responses_relay_runtime.rs:1110` 仍是 codec 内自封口，恢复条件 = PR #740 MERGED 且其 head 与最新 main 核对后重锚（该 PR 还改 `relay_runtime_core.rs` 的 trait 与两处 buffered 调用点，需一并裁决）。
2. `direct_runtime_helpers_stream.rs:482` 保持为 Direct 合法首次封口（与 Relay 不同生命周期）；`relay_runtime_core.rs:72` 仍是 Relay 唯一合法外层封口。
3. 因此**当前全仓生产封口站点仍为 4 处**（原 5 处减去已消除的 kernel 二次重封），不得宣称「仅剩 1 处」。
4. 二次 reservation 计费问题（rebuild 用 `with_budget` 重新申请额度）随函数删除而消失于该站点，但 `direct_runtime_helpers_stream.rs` 的首次封口计费属 #744 面，未核对。

### 阻塞
- 无外部阻塞。架构门禁（`npm run verify:v3-architecture-ci`）需在同一 lock 条件下基线与候选**顺序**各跑一次做逐项对照，本轮以独立后台任务执行，结果见下轮补登。

### 下一步
1. 独立 reviewer 两门复核（结果正确性 + 合同一致性）。
2. push 独占分支 + 唯一 base main PR（不合并、不安装/重启）。
3. 回填 BUG-0020 与 tkt-user-0023：分项陈述已修站点与待 #740 项。

---

## 第 3 轮（2026-12-08T01:40Z 起）：原作者验收、对照与交付

### 目的
消费 worker 已交付的 `0fbad7f60`，亲自核对差异、定位 `refill_direct_sse_round_ordering_terminal_then_incremental_public` 失败的首次偏离，用同配置最小对照区分「基线既有环境事实 / 变异 / 未变异候选」，并交付唯一 main-base PR。

### 真实 Git 核对（第一手）
- `git rev-parse HEAD` = `0fbad7f60ad3f5a95a60a4be8b40beae9d57d3aa`；`merge-base origin/main HEAD` = `a4b9b37d8`；`rev-list --count origin/main..HEAD` = 1；`git status --porcelain` 空。
- `git diff a4b9b37d8..HEAD --stat`：仅 `execution_control.rs (+16)` 与 `kernel/direct_kernel_entrypoints.rs (+1/−20, 含删函数)`，共 2 files / +18 −21。逐 hunk 核对：新增函数只复用既有 builder 四步；kernel 仅改调用点、`reason.to_string()`、删除 `rebuild_direct_committed_sse` 全函数，无越界、无多余语义变化。
- `origin/main` 已前移至 `fbd2584f9`，其 `a4b9b37d8..origin/main` 只改 3 个 architecture 脚本，与本提交两文件零交集 ⇒ 无需 rebase。

### 失败首次偏离（原始输出，非计划文字）
用两侧各自独立 target 的**预编译测试二进制**做最小对照，二进制来源用旧错误文案区分：
`grep -a -c "failed to seal the delivered SSE stream"` → base=`1`、cand=`0`（证明 base 二进制确为旧代码，cand 为新代码）。

| 二进制 | 默认线程栈 | `RUST_MIN_STACK=33554432` |
|---|---|---|
| base `bug0020-base-target/...`（16:55 构建） | `has overflowed its stack` / `fatal runtime error` / **EXIT=134** | 1 passed, **EXIT=0** |
| cand `bug0020-target/...`（17:12 构建） | `has overflowed its stack` / `fatal runtime error` / **EXIT=134** | 1 passed, **EXIT=0** |

结论：该 test ID 的失败**首次偏离在默认线程栈溢出**，且基线与候选完全一致 ⇒ 既有环境事实，不是 `0fbad7f60` 引入的回归。留档：`/private/tmp/b0020-{base,cand}-defaultstack.log`、`/private/tmp/b0020-{base,cand}-stack32m.log`。

### 变异-还原闭环（同一 target、同一 `--exact` test ID）
1. 变异：把 owner 内 `builder.mark_last_frame_as_terminal()?;` 注释掉 → 重建二进制，32MiB 栈下 **EXIT=101**，原始输出：`both rounds must deliver: ConsumedResponse { status: Some(200), body: ":\n\n", transport_error: Some("error decoding response body") }`，并伴随 `provider pool exhausted; SSE transport unavailable`。日志 `/private/tmp/b0020-mutant32m.log`。
2. 还原（`git diff` / `git status` 均空，确认逐字回到提交内容）→ 重建二进制 → 同一 test ID **EXIT=0**，日志 `/private/tmp/b0020-restored32m.log`。
⇒ 终帧 mark 是多轮 refill 交付的真实依赖，未被本次迁移削弱；计划文字推断不成立，本轮以日志为准。

### 本轮重跑的门禁（真实退出码）
- `cargo fmt --manifest-path v3/Cargo.toml --all -- --check` → **EXIT=0**
- `cargo check -p routecodex-v3-runtime --all-targets`（独立 `CARGO_TARGET_DIR`）→ **EXIT=0**
- `no_response_adjudication_blackbox refill_direct`（32MiB）：base **5 passed EXIT=0**、cand **5 passed EXIT=0**、还原后 **5 passed EXIT=0**；覆盖 `refill_direct_crlf_multi_event_chunk_keeps_every_event_public`、`refill_direct_relay_content_parity_public`、`refill_direct_sse_keeps_item_identity_public`、`refill_direct_sse_round_ordering_terminal_then_incremental_public`、`refill_direct_sse_summary_after_diagnostic_cap_public`（逐字节等价与 FIFO/index 断言以既有断言为准，未改写任何断言）。
- 架构门禁 `verify:v3-architecture-ci` 基线与候选逐项 diff：`diff` 退出 0，PASS 各 15、FAIL 各 5 且条目完全相同（`v3-client-sse-head-commit`、`v3-client-transport-boundary`、`v3-build-test-artifact-budget-red-fixtures`、`v3-provider-session-cooldown`、`v3-p5-router-target`），其中后两项的候选/基线红因外部进程占用 canonical 测试锁（exit=86），非本提交引入。日志 `/private/tmp/bug0020-logs/arch-{base,cand}.log`。
- grep 门禁：kernel 文件对 `rebuild_direct_committed_sse|V3CommittedClientSseBuilder|seal_after_validated_terminal` **EXIT=1 零命中**；owner 内 `assemble_refill_rounds` 命中 `execution_control.rs:883`，kernel 调用点命中 `:417`。
- 生产封口站点现状（`grep -rn '\.seal_after_validated_terminal()' --include=*.rs v3/crates/*/src/` 去 tests）：`execution_control.rs:892`（owner 内，Option A 新增路径）、`relay_runtime_core.rs:72`、`anthropic_relay_runtime_helpers.rs:122`、`responses_relay_runtime.rs:1110`、`direct_runtime_helpers_stream.rs:482` ⇒ **原 5 处 − kernel 二次重封 1 处 = 4 处**，不多不少。

### 预算 / 负向 / NoResponse 语义（候选与基线同配置各跑一次）
| 组 | base `EXIT` | cand `EXIT` | 结果 |
|---|---|---|---|
| `refill_limit_zero_public` + `refill_default_exactly_two_public` + `refill_concurrent_cancel_public` | 0（3 passed） | 0（3 passed） | 预算上限、每请求独立预算、并发取消隔离均不变 |
| `empty_attempt_adjudication_blackbox`（4 项：prior delta 存活、anthropic 空文本拒答保业务终帧、direct/relay 空 JSON 502、direct null 重选） | 0（4 passed） | 0（4 passed） | NoResponse 与空 attempt 语义不变 |
| `execution_control` lib（候选侧重跑，含 `--test-threads=1`） | — | 0（20 passed / 1555 filtered） | 封口 owner 单测全绿 |

负向契约（空流封口必 Err、无终帧封口必 Err、预算耗尽后不得封口）本轮未新增生产探针：`assemble_refill_rounds` 未新增任何校验或放宽，只复用既有 builder 三步 + seal，其负向行为由既有 `execution_control` 单测与 `gemini_sse_attempt_public`（#743 面）承载；变异实验（删终帧 mark）反向证明「无终帧时 seal 必 Err」在本次迁移后的路径上仍然生效。


### 独立审查
`task-8f0b398b`（reviewer，两门）`verdict=ok`，对应 SHA `0fbad7f60`，与当前 HEAD 一致；其结论同样记录「四处在场、只是不再宣称全仓单点」。

### 交付
- 分支已推送：`codex/bug0020-refill-assembly-20261208` → `0fbad7f60`（首次 push 报 `cannot lock ref`，核验远端 SHA 与本地一致，属分支先由另一入口建好的幂等情形，未强推、未改写历史）。
- 唯一 main-base PR：**https://github.com/Jasonzhangf/routecodex/pull/747**（base `main`，head `0fbad7f60`，`isDraft=false`，`mergeable=MERGEABLE`，files 恰为两文件）。**未合并、未安装、未重启。**

### 资源清理与残留进程
- 未终止任何进程。核查到 canonical 测试锁 `owner.json` 记录 `pid=56616`，其父子链为 `25214 → 25399 → 56616`，命令是另一条任务的 `test:v3-protocol-conversion-field-parity` 串行套件（cwd 虽同在本 worktree），**不属本任务独占**，按约束不置 `pkill`、不动该进程；本轮改用独立 `CARGO_TARGET_DIR=/private/tmp/bug0020-target` 与 `/private/tmp/bug0020-base-target` 避让锁，不改共享 target。
- 变异探针已完整还原（`git status`/`git diff` 空）；变异与还原二进制仅存在于 `/private/tmp/bug0020-target`，不污染仓库。

### 进展差异
Direct 多轮 refill 第二封口点在 Git 层与真实入口层均已被验证消除，并已作为唯一 PR 交付；整票仍未完成。

### 缺口（仍成立）
1. `anthropic_relay_runtime_helpers.rs:122`、`responses_relay_runtime.rs:1110` 待 PR #740 合流后重锚收口。
2. `relay_runtime_core.rs:72` 为 Relay 合法外层封口；`direct_runtime_helpers_stream.rs:482` 为 Direct 合法首次封口（其计费面属 #744），本票不改。
3. 因此全仓生产封口站点仍为 4 处，禁止宣称「仅剩 1 处」。
4. PR #747 的 CI 结果与合并由集成方处置，本轮不合并。

### 下一步
1. 待 CI 反馈；如出现与本次两文件相关的新失败，仅在授权两文件内修正。
2. #740 合流后按原合同处理 codec 两处。
3. 整票状态维持未完成，直到 codec 两处与生命周期梳理收口。
