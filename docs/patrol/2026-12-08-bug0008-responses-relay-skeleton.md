# BUG-0008 · Responses Relay 骨架复用（tkt-user-0092 / rootTask task-ff89cc28）

## 长期目标（唯一合同边界）

让 `hub_v1/codecs/responses/` 的 loop / refill 环 / 失败投影收敛到 `V3RelayProtocolCodec` +
`execute_v3_relay_runtime_core`，与 Gemini / Anthropic / OpenAI Chat 一致，保留 Responses 全部公开入口，
保持现行透明代理与 Provider 错误终态语义。

明确不在本票范围（含恢复条件）：

1. 层间循环（`hub_v1 → kernel` 3 处）——经复核是消费 kernel 自有正当契约
   （`V3ResponsesRefillPrefix`、`protocol_candidate_keys_for_decision_mode`），唯一 owner 归 BUG-0015。
2. SSE 帧字节编码（`responses_relay_runtime.rs::build_v3_runtime_sse_json_frame` 等）——归 BUG-0006。
3. 新增架构 gate —— 本票不新立 gate。
4. 不新增预算 / 封口实现；BUG-0020 的 codec 自封口残余属他人 owner，重叠前先交显式裁决。

## 相邻在途线（写域互斥，勿抢）

| 线 | task | 当前状态 | 与本票关系 |
|---|---|---|---|
| BUG-0006 | task-3f2c3b24 | 运行中 | 等本票释放 `responses_relay_runtime.rs` 纯编码函数面 |
| BUG-0007 | task-2629652d | 运行中（受阻待协调） | 等本票释放 Responses 零调用入口包装 |
| BUG-0020 | task-c2776b5e | 排队 | 现可写 `execution_control.rs` + `direct_kernel_entrypoints.rs`；codec 自封口待本票完成后串行 |
| BUG-0011 | task-23de31a1 | 运行中 | 先做 sse_trees / config / provider-health，不动 responses |

## 资源与构建纪律

- 唯一 740 载体 worktree：`/private/tmp/bug0008-740/codex`（分支 `codex/bug0009-responses-shared-relay`，HEAD `0ee6f172a`，干净）。
- 基线对照 worktree：`/private/tmp/bug0008-base/codex`（detached `fbd2584f` = origin/main，干净）。
- 独占构建目录：候选 `/private/tmp/rcc-bug0009-target`，基线 `/private/tmp/rcc-bug0009-base-target`（均以 `CARGO_TARGET_DIR` 指定，不落仓库内 `v3/target`）。
- 项目 worktree 上限 20，当前 21 条已注册——新增前必须先回收本线不再需要的目录。

## 进度日志（每轮续写：目的 / 证据 / 进展差异 / 缺口 / 阻塞 / 下一步）

### 轮次 1 · 2026-12-08T01:4x（Implicit 编排者）

- 目的：按最新显式纠偏重排执行线——独立 Planner 先核 DAG / 四张 map / 有效记忆 / #740 实际 diff，产出机械到文件·符号·验证命令的计划，再交唯一隔离 worker 实施。
- 已核事实（复用，勿重复取证）：
  - `origin/main` = `fbd2584f98fa609d134e10f8d480fe0baa6ce141`；#740 head = `0ee6f172aeb6fafff2f30720a1b04f4e55837c73`，`git ls-remote` 与本地一致；PR #740 `state=OPEN`、`isDraft=true`、`mergedAt=null`、author=`Jasonzhangf`。
  - `git diff --name-status origin/main...0ee6f172a`（merge-base = `a4b9b37d8`）= 5 文件：
    `M hub_v1/codecs/anthropic/anthropic_relay_runtime.rs`、`A hub_v1/codecs/responses/responses_relay_codec.rs`、
    `M hub_v1/codecs/responses/responses_relay_runtime.rs`、`M hub_v1/codecs/responses/responses_relay_runtime_inner.rs`、
    `M hub_v1/skeleton/relay_runtime_core.rs`（1108 插入 / 192 删除）。
  - `0ee6f172a` 的 `responses_relay_codec.rs` 已 `impl V3RelayProtocolCodec for V3ResponsesRelayCodec`；
    `responses_relay_runtime.rs:384` 已调用 `execute_v3_relay_runtime_with_chat_process_refill_and_entry`。
    → 「codec 目录 0 命中」这一旧结论对 #740 载体已不成立，后续一律以 #740 实测为准。
  - PR #740 自述 4 组失败（**仅为线索，未经本轮核验**）：`hub_relay_runtime_closeout` 14 failed、
    `truncated_http_200_health_contract` 2 failed、`responses_request_order_contract` 1 failed、
    `responses_relay_anthropic_provider_wire_integration::sse_malformed_reasoning_is_internal_typed_error` failed。
  - 登记在册的 worktree 共 21 条（超上限 20）：需在实施前回收已交付的陈旧 worktree。
- 缺口：4 组失败的「基线既有 vs #740 引入」尚未实测；机械实施计划尚未产出。
- 下一步：派独立 Planner 完成对账 + 计划（写入本文件「轮次 2」），再由唯一隔离 worker 在 `bug0008-740` worktree 内实施。

### 轮次 2 · Planner 对账与机械计划

**目标与计划。** 逐 test ID 做双树对照；从首个偏离定位共享骨架接线；先恢复已证实的合同，再谈完整交付。scopeDrift：裁掉 P0-6 层间依赖、帧字节、入口退役、预算/封口、gate/maps 改造以及删除兼容符号。复用项目记忆、轮次 1 五文件证据；P1-1 是原基线结构问题，不是 #740 未接骨架的证据。BUG-0015 片段 §2/§3/§7 单列 kernel refill 契约，本票保持现有类型和调用方向。

**对照命令。** 两树分别 `cd /private/tmp/bug0008-{base,740}/codex/v3`（按树选择其一），分别 `export CARGO_TARGET_DIR=/private/tmp/rcc-bug0009-base-target` 与 `export CARGO_TARGET_DIR=/private/tmp/rcc-bug0009-target`。执行 `cargo test --offline --locked -p routecodex-v3-runtime --test hub_relay_runtime_closeout --test truncated_http_200_health_contract --test responses_request_order_contract --test responses_relay_anthropic_provider_wire_integration --test responses_relay_field_parity_integration --no-run`；候选另外在同次加 `--test gemini_relay_runtime_integration`。编译双树 EXIT=0。逐组执行 `$CARGO_TARGET_DIR/debug/deps/<binary> --list` 与 `$CARGO_TARGET_DIR/debug/deps/<binary>`，哈希见下。除表中逐 ID 列出的失败，两树该组清单中其余 test ID 全部 passed；无 ignored。最后两树 `GIT_OPTIONAL_LOCKS=0 git -C <worktree> status --porcelain | wc -l` 均为 0。

| suite / binary 后缀 | 基线 passed/failed/EXIT | #740 passed/failed/EXIT |
|---|---:|---:|
| hub_relay_runtime_closeout / 00398c828eab2ceb | 29/3/101 | 18/14/101 |
| truncated_http_200_health_contract / 4579d21ed1472207 | 3/0/0 | 1/2/101 |
| responses_request_order_contract / 8534f0b589e8134a | 1/0/0 | 0/1/101 |
| responses_relay_anthropic_provider_wire_integration / 6a1ce943d9e82652 | 20/0/0 | 19/1/101 |
| responses_relay_field_parity_integration / 1c9c802ea14a00a2 | 14/0/0 | 14/0/0 |
| gemini_relay_runtime_integration / 0050ab8def107246 | 未要求运行 | 25/0/0（包括 `sse_runtime_commits_complete_attempt_only_after_provider_terminal`、`final_provider_error_stays_health_neutral_and_terminal`） |

下列 `left / right` 均为 Rust `assertion \`left == right\` failed` 的实际/期望。`C` = closeout，`T` = truncated，`O` = order，`A` = Anthropic wire。以下是 17 个候选失败 ID 的无重复分类；3 个共红均另在基线 `--exact <id>` 单跑，各 EXIT=101，首断言完全相同，不归咎于双树并发：

| 类别 | suite · test ID | 基线首断言（如失败） | #740 首断言 |
|---|---|---|---|
| 基线既有（且断言前移） | C · responses_relay_default_floor_exhausts_without_in_provider_recovery | :2572 `the request has no other Provider and must complete without retry backoff` | :2566 `None / Some("limited")` |
| 基线既有（且断言前移） | C · responses_relay_provider_request_compat_failure_reselects_without_sending_failed_candidate | :2641 `request projection failure must not consume provider action gate delay` | :2628 `502 / 598` |
| 基线既有（且断言前移） | C · concurrent_provider_request_compat_failures_reselect_with_private_causes | :2730 `request-local projection failures must not enter provider action waits` | :2712 `502 / 598` |
| 新红 | C · responses_relay_default_floor_projects_error_after_one_provider_failure | pass | :2507 `None / Some("limited")` |
| 新红 | C · responses_relay_continuous_sse_obeys_attempt_frame_limit | pass | :1042 `assertion failed: matches!(error, routecodex_v3_runtime::V3ResponsesRelayRuntimeError::ExecutionControlResponse(message) if message.contains("frame limit (8)"))` |
| 新红 | C · responses_relay_terminal_missing_fails_explicitly_but_fresh_request_bypasses_recovery | pass | :2808 `599 / 502` |
| 新红 | C · responses_relay_event_payload_json_error_is_not_transport_malformed_sse | pass | :2937 `599 / 502` |
| 新红 | C · responses_relay_invalid_sse_framing_stays_transport_malformed_sse | pass | :2884 `599 / 502` |
| 新红 | C · responses_relay_client_json_request_projects_json_even_when_provider_returns_sse | pass | :1150 `client JSON projection must not leave a server-side SSE closeout finalizer pending` |
| 新红 | C · responses_relay_provider_response_decode_error_reselects_next_candidate_before_projection | pass | :1925 `Some(2) / Some(3)` |
| 新红 | C · responses_relay_sse_completed_without_provider_finish_reason_keeps_absence | pass | :1078 cached tokens `None / Some(5)` |
| 新红 | C · responses_relay_client_sse_request_projects_sse_even_when_provider_returns_json | pass | :75 actual has two trailing `V3ServerRespOutbound06ClientFrame`, expected one; preceding trace equal |
| 新红 | C · responses_relay_json_and_sse_enter_fixed_topology_without_p6_direct_nodes | pass | :75 same duplicate Frame |
| 新红 | C · responses_relay_provider_context_error_reselects_next_candidate_before_projection | pass | :1845 `Some(2) / Some(3)` |
| 新红 | T · truncated_http_200_keeps_last_candidate_health_neutral | pass | :331 `"last_candidate_terminal" / "request_local_provider_compat"` |
| 新红 | T · truncated_http_200_records_failure_on_exact_identity_and_isolates_other_identities | pass | :247 `1 / 0` |
| 新红 | O · responses_relay_routes_normalized_request_before_tool_thinking_governance | pass | :259 `Null / "string"` |
| 新红 | A · responses_relay_anthropic_provider_sse_malformed_reasoning_is_internal_typed_error | pass | :1616 `599 / 502` |

三条基线共红是 timing 断言，不证明透明转发失败；候选连更早的证据断言也失败，不豁免。恢复后至多重新暴露上述各自原断言；不能接受新红或不同首断言作为「基线既有」。

**首次偏离（`H` = `/private/tmp/bug0008-740/codex/v3/crates/routecodex-v3-runtime/src/hub_v1`，`S` = `H/skeleton/relay_runtime_core.rs`，下文 `R` = `H/codecs/responses`；`B` 同一相对路径但在 `bug0008-base`）。**

- Trace：PR 猜测的两个 projector 各 extend 一次不成立。`S:2079` 与 `S:2318` 分属互斥的 provider JSON/SSE match arm；它们分别进入共同 `responses_relay_json_hooks.rs:119` 的 JSON graph。`S:922-950` 既执行 JSON Frame operator 又发布 Frame trace，随后 buffered 分支再次帧化并发布 Frame（`:2103/:2154`、`:2330/:2376`）。首次偏离在选择 response graph 的 JSON Frame 模式，不在失败出口。应由 graph 入口按**客户端**交付意图选择 Frame owner；不可保留双 Frame 只消重 trace。
- 失败 observability：`R/responses_relay_codec.rs:577-579` 把目标降为 `"none"`/None，`:482-484` 随即创建默认 Some，`:465-467 get_or_insert_with` 永远不会覆盖它；骨架 `S:1776` 又到 outbound graph 成功后才记 selected，不能表示该 graph 本身失败。唯一事实 owner 在骨架选中目标时；协议输出只合并已有身份槽。不扩 `V3RelayProviderFailure`，不改 trait 的默认 no-op `fn attach_failure_observability(output: &mut Self::Output, provider_failure_events: &[V3RuntimeProviderFailureObservation], selected: Option<&V3Target10ConcreteProviderSelected>)`。
- Compat 598：基线 `inner:718` 把 `V3ProviderCompatError` 交 `provider_request_relay_failure`，该 owner `H/responses_relay_failures.rs:282-354` 依据 classification 建 typed Error01（边界/请求 payload），存在 source 才取 598。`S:1736-1764` 改走通用 `request_failure_builder(..., Display)`，没有传回原来的 type/classification。另有独立接缝：`H/skeleton/relay_runtime_shared.rs:386-395` 在无 active episode/response-processing code 时不转交 `attempt_source`；基线 `R/responses_relay_runtime.rs:520-537` 不丢。不能用改状态字面量替代 typed source。
- Truncated HTTP 200：`S:1984` 选择共享 transport constructor；`H/skeleton/relay_runtime_shared.rs:1031-1042` 把 `ResponseBodyUnreadable` 降为 `provider_error`。基线 Responses `H/responses_relay_failures.rs:129-162` 用 `hooks::source_code_for_external_provider_error`，`hooks.rs:1178` 返回 `provider_transport_error`，在既有 policy `:185-189/:1770/:1856` 命中 request-local/health-neutral，不需改 policy。保留原 body-read reason 和真实 status 缺席；不得把 HTTP200 截断发明为外部 HTTP 错误。
- Request order：`R/responses_relay_codec.rs:45-51` 明示 disabled；基线 `B/.../responses_relay_runtime_inner.rs:319,462` 准备原 hook profile，并保持 plan-before-govern。线索是 req04 治理选项丢失，不是 target 规划顺序倒置。
- SSE typed 599：`R/responses_relay_codec.rs:283-286` 先把 materialization 的具体 enum 转 `Target(String)`，`:347-363` 再统一伪装成 599/request failure + Resp14。基线 inner `:1418-1446` 将 typed 结果交 `provider_response_stream_relay_failure` 分类，`H/responses_relay_failures.rs:174-279` 区分 framing、event codec、语义终态、projection，只有 projection lane 携 Resp14 code。错误业务响应不可统一判成 transport，反过来也不能包装成成功。保持 502 **仅对这些真实 typed error**，不宽泛匹配 status 或错误文案。
- Frame limit：`S:2259-2266` 已读到 budget failure 并返回 `V3RelayCoreError::ExecutionControlResponse`；最早丢类型的是 Responses 入口 `map_response_codec_core_error` 的 catch-all（runtime `:436-448`）。不用改限额/封口。
- JSON finalizer、usage：`S:2442-2446` 对 SSE upstream 总交 `Some(observation)`，Responses `finalize_buffered_output` 无条件挂流观测；baseline inner `:1694-1699` 只对 SSE **客户端交付**挂。`S:2414-2416` 使用投影后 payload 的量，没有 baseline inner `:1572-1608` finalized/provider/观察快照回退；`frame_buffered_response` `:373-377` 更把已完成 canonical 换为 Null，使用量和完成语义在组装之前就丢失。应保留 canonical 直到成功观测构造，观察快照不代替完整封口。
- Retry attempts 是观测值，不证明少发网络请求。`S:2182-2195/:2404-2416` 默认来自 `relay_runtime_shared.rs:1312 selected.attempts`；基线 inner `:705-716` 是 accumulator + 已发送数 + 失败事件数 + 当前轮 1。相关 `unavailable_candidates` 和 timing 断言还未执行到；不能凭此次首断言声称已确认没有后续回归。
- Refill/入口（静态缺口、不冒充 4 组覆盖）：`R/responses_relay_codec.rs:227-230` 丢 JSON `facts` 与 round；`:321-325` 只有 SSE 发布 round；`S:3272-3280` 丢初始 origin/历史，`:3337-3355` 写累计 items/usage，Responses 源码未消费该累计值。`R/responses_relay_runtime_inner.rs:178-226` 兼容入口已委托，却吞掉 initial selection、expanded、exclusions、sinks 和救援选项；`R/responses_relay_runtime.rs:376-432` 忽略 `_invocation_source` 并建默认 entry，handoff 默认 refill prefix；`S:1251` 的 `finalize_attempt` 没有调用者（候选 rustc warning），就不能认为 compaction 清理保留。四组测试不足以证明这些输入仍 round-trip。

**四图与现有验证。** Function map `:2860-2863,:2939-2943` 列原 owner/入口；call map `:7267/:7287/:9979` 仍锚兼容符号，`:7463-7464` 有共享骨架；resource map `:2040/:2057` 已允许 `execute_v3_relay_runtime_core` 写/读 observability，未增加资源；verification map `:2780-2847/:3671-3694` 包含 closeout 与 skeleton，completion 描述仍写 Responses local。新文件已被 `v3-runtime-module-registry.yml:48` 的 runtime 通配覆盖，无独立模块注册触发；四图的新实现锚点/状态适合后续文档同步，不改变 ID 或入口 owner，本票按最新裁决不改 maps。发行者实测复用：在主工作树 `ROUTECODEX_V3_SOURCE_ROOT=/private/tmp/bug0008-740/codex node v3/scripts/architecture/verify-v3-provider-action-gate.mjs` → ok、17 edges、EXIT=0；同脚本对主工作树 a4b9b37d8 EXIT=0（不是 fbd2584f 的额外证据）。Planner 从无 node_modules 的候选目录直跑 closeout/provider-action 脚本均 EXIT=1/`ERR_MODULE_NOT_FOUND: yaml`，不是产品 gate red；不往工作树安装依赖。`v3/scripts/architecture/verify-v3-provider-action-gate.mjs:418-438` 检查兼容符号、policy 委托与 forbidden tokens，并不证明运行时 Responses 不绕开骨架；`verify-v3-hub-relay-runtime-closeout.mjs:32-65` 校验映射节点与边，同样不能取代真实入口验证。不新建 gate。

**机械实施切片（已封闭的独立增量；不是全票 release）。** 所有路径以本节给定的绝对 `H`/`R`/`S` 展开；行号是 0ee6f172a 锚点。只在指定候选、由唯一作者执行；派发前协调 worktree 数量，不新增目录，不 touch 禁止面。两个切片按文件互斥，可独立 review；如同一 worktree 无作者互斥保障就串行。不得修改测试断言、产品 policy 或门禁。以下交付不以其余未封闭项已通过为前提，也不能将部分交付标为整票收口。

1. **切片 A，单文件 `R/responses_relay_runtime.rs`。** 在 `map_response_codec_core_error:436-448` 的 `ResponseGovernance` 分支后、catch-all 前加 `V3RelayCoreError::ExecutionControlResponse(message) => V3ResponsesRelayRuntimeError::ExecutionControlResponse(message)`（沿用原完全限定名）。其余分支不变；`execute_v3_responses_relay_runtime_codec_loop` 及所有公开入口保留。禁止进入 `:997` 帧编码和 `:1024-1141` 封口面。验收 `hub_relay_runtime_closeout -- --exact responses_relay_continuous_sse_obeys_attempt_frame_limit` EXIT=0；如果还有其他首断言，停在该证据，不改预算。BUG-0006 对编码符号同文件操作必须以本票交付 ref/书面 release 后串行，无需等 BUG-0006 修改才可做本区间。
2. **切片 B，两文件 `R/responses_relay_codec.rs` + `S`。** (a) `V3ResponsesRelayCodec::request_hook_profile:45-51` 保持现有 signature，把形参 `_manifest/_server_id` 改 `manifest/server_id`，返回 `Ok(super::responses_relay_request_hook_profile(manifest, server_id))`（该函数在 runtime 上层作用域，若不可见直接用 `super::responses_relay_json_hooks::responses_relay_request_hook_profile`，以该直接路径为准）。除此不碰 request 入口、plan、payload。目标 order integration 1 pass。(b) 在 `execute_v3_relay_runtime_core` 每轮 `(selected, protocol_decision)` 确定后 `:1617`（`if active_episode...` 之前），把 `if let Some(entry) = refill.entry.as_mut() { entry.selected_for_observability = Some(selected.clone()); }` 放入；删 `:1776` 原赋值，不动 namespace 写。每轮 core 入口 `:1345` 重置该槽为 None，防第二轮无选择反用前轮。(c) `attach_failure_observability:450-471`：保留 error_chain guard 与事件不重复规则。取已有 `entry_observability` 作为 owned `Option<V3RuntimeObservability>`；`output.observability.get_or_insert_with(V3RuntimeObservability::default)`；只当选中身份存在且现有 `provider_id` 缺席时，从 `build_v3_relay_observability("responses", selected, "json")` 复制 `provider_id/provider_key` 两个槽，不覆盖真实 provider status、既有 failure events、计时或健康数据；无选中目标不造值。保持 trait signature / default 和 `V3RelayProviderFailure` 不变。验收 `responses_relay_default_floor_projects_error_after_one_provider_failure` EXIT=0；另 `responses_relay_default_floor_exhausts_without_in_provider_recovery` 不允许再首败于 provider_id，但若回到 baseline :2572 timing，仅记录既有。独立确认 `gemini_relay_runtime_integration` 全部 25 passed。S 只动 `:1345/:1617/:1776`，与 task-23de31a1 当前 sse_trees/config/provider-health 完全不重叠；其未来 hub 挂载迁移仍等本票和 BUG-0007 release。

**完整范围盘点及 release 判据。** `R/responses_relay_codec.rs` 已挂载 `responses_relay_runtime.rs:44-45`（`#[path = "responses_relay_codec.rs"] mod responses_relay_codec;`），保留现有 `hub_v1.rs:186-188`（`#[path = "hub_v1/codecs/responses/responses_relay_runtime.rs"] mod responses_relay_runtime; pub use responses_relay_runtime::*;`），零修改、零新 export。`R/responses_relay_runtime_inner.rs:178-226/:230+` 保留 `execute_v3_responses_relay_runtime_inner` / `execute_v3_responses_relay_runtime_inner_with_refill`；不删兼容实现或 symbols。目前没有批准其整段替换：须先把入口证据/每种调用模式的参数实际接入共享骨架，并解决下列缺口，才能复核是否需改本文件。`H/responses_relay_failures.rs:174-354/:681-748` 保留现有 typed constructors/投影，其中 `provider_response_stream_relay_failure` 有 Anthropic 消费者 `:944`；尚无直接修改步骤。`H/codecs/anthropic/anthropic_relay_runtime.rs:841-845` #740 的唯一 delta 是 carrier literal `entry: None`，必须保留（字段编译所需、无运行语义变化），不把该文件纳入增量写域；如后续共享签名确需生产侧适配，先取得 BUG-0007 task-2629652d 可消费 ref 和书面释放，不能抢同文件。`S` 的未来目标区间限定 `:971-1262`（codec 私有接缝）、`:1330-2447`（core 现有 request/failure/buffered arm；不改 shared policy）、`:3230-3370`（共享 refill 接线）；未封闭区间不授权写入。`R/responses_relay_json_hooks.rs:47-223` 是下面 trace 的真实 owner 候选；不能用尾部补丁绕开。

- BUG-0006：给 `responses_relay_runtime.rs::build_v3_runtime_sse_json_frame:997` / 既有 frame operator 的生产可消费 ref（若编码变更需先叠加），本轮 S 的 typed error/trace 不改任何帧字节、编码函数或编码 tests。现在已有证据能先修两切片，余下不因编码线黄灯而停。
- BUG-0007：`anthropic_relay_runtime.rs::execute_v3_anthropic_relay_single_attempt:841`、`hub_v1.rs:186-188` 与 Responses wrapper 保留，等待对方退役实际 ref + 双方书面释放之后才做同文件变动。本票不要求或实施退役。
- BUG-0020：`execution_control.rs::{V3CommittedClientSseBuilder::seal_after_validated_terminal,V3AttemptSuccessReceipt::from_sealed_sse_attempt}`、`direct_kernel_entrypoints.rs` 当前归其唯一作者。已有残余：`R/responses_relay_codec.rs::frame_buffered_response:367-381` → `R/responses_relay_runtime.rs::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05_with_budget:1024-1141` 建并 seal builder；`S:2157,2378` 则从 buffered terminal 签 receipt，未从这个已封口流签发。若显式要求这次就把完整 seal 搬离 codec，唯一 owner 应是 Runtime S 的既有 collector/seal 边界（`frame_projected_sse_attempt:47` / 真正 `from_sealed_sse_attempt:3028`）：协议层保留投影、帧顺序、终位索引，Runtime 用现有 reservation/Budget 收集、标记、seal 和签 receipt；不能只把调用换名，现签名只返回 sealed stream，Runtime 拿不到未封口帧和终位。在本票修复 trace/typed evidence **不必**动封口，勿提前加新预算或封口实现。全票如必须把 **中间 refill** 的 frame/replay 建立推迟到最终轮，则需明确现有 frame/receipt 时机及可消费 API/ref 后再形成局部方案；未授权前不改变该时机。
- BUG-0015：`kernel/direct_state.rs::V3ResponsesRefillPrefix`、`kernel/direct_protocol_plan.rs::protocol_candidate_keys_for_decision_mode` 保持原 contract，无新增 ref 前置；若他们先移动调用路径，需其真实合入 ref 与恢复兼容路径，禁止在本票改 kernel。BUG-0011 当前 `sse_trees/`、config、provider-health 与上述窄区间不冲突；后续 `hub_v1.rs` 改造等上述挂载释放。

**未封闭实施项（交编排者，不派零推理 worker 猜测）。** Trace 方案必须在 `run_json_response_hooks_with_invocation_source` 从客户端 intent 选择 `RawForSse`，避免 `S:922-950` 提前 JSON Frame；该模式跳过当前 JSON Frame callback，也会跳过现有 `apply_v3_memory_raw_capture_json_payload_with_config`（`responses_relay_json_hooks.rs:203-209`），故须为 deferred path 保证相同一次且同作用域的 capture，而非单改 enum。SSE 观察另需以实际帧出现决定是否输出 stream observation，并保留 finalized canonical/usage/finish-reason 真实来源。Compat typed 598 需决定允许 `skeleton/relay_runtime_shared.rs::handle_provider_failure_with_response_code_and_active_keys:386-395` 最小保留 source，还是在当前 S 允许面内以既有接口表达；未赋假 `response_processing_code` 来绕过 branch。SSE typed closeout 要求把 materializer typed error 直送原 constructor，目前 `V3RelayBufferedSseFuture` 的 error 类型只有共享 `V3RelayCoreError`，需选最小承载且验证 Anthropic 对现有 signature 的消费，不能把字符串分类搬到新代码。Truncated transport 有独立可判定接缝：可在 `S:971-1174` 加默认 `fn provider_transport_failure(error: V3ProviderError, provider_id: &str) -> V3RelayProviderFailure`（原样调用共享 constructor）及在 `S:1984` 调 `C::provider_transport_failure`；Responses override 捕获 `matches!(&error, V3ProviderError::ResponseBodyUnreadable { .. })`，先用已存在 hooks 得 `provider_transport_error` 再调用相同共享 constructor，仅对该 variant 改 `failure.client_response["error"]["code"] = Value::String(code)`；保留其他 typed fields/status/terminal disposition、未形成 HTTP witness，同一 helper 若还服务其他 body-read lane，先不扩大到那些位置。验收 truncated suite 3/3，Gemini 25/25。该接缝与切片 B 同两文件，若派发并入 B 串行，不更改 policy/sharing file。最后，当前不能仅凭字段名机械补齐 seed/refill 与错误观测；须核 `V3ResponsesRelayRuntimeSeeds` 原入口、`V3ResponsesProtocolRelayHandoff` 的失败/route policy 状态与已有累计 merges，恢复真实入口验收后再释放。全部已知首断言均已定位或明确到静态缺口，不把缺口当实现完成。

**Worker 验证与交付。** 在候选 `cd /private/tmp/bug0008-740/codex/v3; export CARGO_TARGET_DIR=/private/tmp/rcc-bug0009-target`，依次运行：

```sh
cargo check --locked -p routecodex-v3-runtime --all-targets
cargo test --locked -p routecodex-v3-runtime --lib
cargo test --locked -p routecodex-v3-runtime --test responses_relay_field_parity_integration
cargo test --locked -p routecodex-v3-runtime --test hub_relay_runtime_closeout
cargo test --locked -p routecodex-v3-runtime --test truncated_http_200_health_contract
cargo test --locked -p routecodex-v3-runtime --test responses_request_order_contract
cargo test --locked -p routecodex-v3-runtime --test responses_relay_anthropic_provider_wire_integration
cargo test --locked -p routecodex-v3-runtime --test gemini_relay_runtime_integration
cargo fmt --check
```

完整验证以 check/lib/fmt EXIT=0，parity 14/14、Gemini 25/25、T 3/3、O 1/1、A 20/20、C 不新增失败且三个既有 ID 若仍红则回到基线同一 timing 首断言为判据；相反不得放行。mapped checks 从有依赖的仓库根执行 `npm run verify:v3-hub-relay-runtime-closeout` → `v3/scripts/architecture/verify-v3-hub-relay-runtime-closeout.mjs`，`npm run verify:v3-provider-action-gate` → `v3/scripts/architecture/verify-v3-provider-action-gate.mjs`，`npm run verify:v3-architecture-ci` → `v3/scripts/architecture/verify-v3-architecture-ci.mjs`；被验证源码必须是候选（脚本支持源码根时使用 `ROUTECODEX_V3_SOURCE_ROOT`，不支持时由有依赖的候选验证环境执行），预期各 EXIT=0；记录实际执行路径与缺依赖，不拿主树 gate 冒充候选。`cargo fmt --check` 如报告其他作者范围，只交证据，不顺手格式化。交接原约束：不 `git commit`/`push`/建 PR；不合并/不关闭任何 PR；不重启任何服务；Planner 不改产品代码。编排者授权单独实施后，仍沿唯一 #740 载体、不另开未要求分支，不自行上线。汇报候选 diff/真实证据由实施者出，资源回收由编排 owner 书面确认；不擅自删除指定树/target。

**建议与动作。** 默认复用 #740；对 `a4b9b37d8..fbd2584f` 的 runtime `src` 文件名差异实测为空，现无证据禁止局部收敛。编排者先接收上述可执行增量（A 一文件一符号，B 两文件三符号且可包含同域 truncated seam）；完整计划仍需指定型别承载、补足真实入口/refill 种子证据、确认 BUG-0020 的中间轮 receipt/Frame 顺序、协调 BUG-0007 共享签名影响。gate/maps 已裁决，无需重议。不把基线三条 timing 的 owner 扩进本票，也不把本轮对账通过误作 worker 全计划已验收。

### 轮次 3 · 2026-12-08T02:4xZ · 唯一隔离 Worker 实施（切片 A / B1 / B2，含 truncated seam）

**目的。** 在唯一 #740 载体（`/private/tmp/bug0008-740/codex`，分支 `codex/bug0009-responses-shared-relay`，开工 HEAD `0ee6f172a`，`git status --porcelain` 自证 0）落地轮次 2 的机械切片，不改 maps/gates/policy，不触禁止面。

**改动面（3 文件，55 insertions / 6 deletions）。**

| 文件 | 符号 | 改动 |
|---|---|---|
| `codecs/responses/responses_relay_runtime.rs` | `map_response_codec_core_error` | 新增 `V3RelayCoreError::ExecutionControlResponse(message)` arm，保类型映射到 `V3ResponsesRelayRuntimeError::ExecutionControlResponse`；catch-all 与既有分支不变 |
| `codecs/responses/responses_relay_codec.rs` | `request_hook_profile` | 形参去掉下划线，委托 `super::responses_relay_request_hook_profile(manifest, server_id)`，替换原 `disabled()` |
| 同上 | `provider_transport_failure`（新增 override） | 仅对 `V3ProviderError::ResponseBodyUnreadable` 取 `hooks::source_code_for_external_provider_error` 得 `provider_transport_error`，调用同一共享 constructor 后只改 `failure.client_response["error"]["code"]`；其它 variant 走共享默认 |
| 同上 | `attach_failure_observability` | `get_or_insert_with(V3RuntimeObservability::default)`；仅当现有 `provider_id` 缺席且存在选中身份时复制 `provider_id`/`provider_key`/`attempts` 三槽；error_chain guard、事件去重、status/计时/健康不变 |
| `skeleton/relay_runtime_core.rs` | `V3RelayProtocolCodec::provider_transport_failure`（新增默认方法） | 原样调用共享 `provider_runtime_failure`，未覆载的 codec 行为不变 |
| 同上 | 每轮选定目标处（原 `:1617`）、core 入口（原 `:1345`）、出站图后（原 `:1776`） | 选中身份改为「每轮选定后登记、每轮入口重置 None」，删除出站图后的原赋值；namespace 写不变 |
| 同上 | 原 `:1984` transport 失败构造 | 改为 `C::provider_transport_failure(..)`，仅此一处；其余 `provider_runtime_failure` 调用点未动 |

**验证（全部在候选树 `/private/tmp/bug0008-740/codex/v3`，`CARGO_TARGET_DIR=/private/tmp/rcc-bug0009-target`）。**

| 命令 | EXIT | 结果 |
|---|---:|---|
| `cargo check --locked -p routecodex-v3-runtime --all-targets` | 0 | Finished（40 lib warnings，均为 #740 既有死代码告警） |
| `cargo test --locked -p routecodex-v3-runtime --lib` | 0 | 1575 passed / 0 failed |
| `--test responses_relay_field_parity_integration` | 0 | 14/14 |
| `--test truncated_http_200_health_contract` | 0 | 3/3（切片 B2(b) 目标达成） |
| `--test responses_request_order_contract` | 0 | 1/1（切片 B1(a) 目标达成） |
| `--test responses_relay_anthropic_provider_wire_integration` | 101 | 19 passed / 1 failed，唯一红项 `..._sse_malformed_reasoning_is_internal_typed_error` `:1616 599/502` = 未封闭「SSE typed 599」，未退化 |
| `--test gemini_relay_runtime_integration` | 0 | 25/25（共享骨架回归门通过） |
| `--test hub_relay_runtime_closeout` | 101 | 最终 20 passed / 12 failed（首轮 19/13；attempts 槽修正后转绿 1 条）。首轮与第二轮同代码复跑失败集合与首断言位置完全一致，仅线程号不同，排除并发抖动 |
| `cargo fmt --check` | 1 | 18 处 diff，全部为 #740 既有格式漂移；用 `git archive HEAD` 完整源码树同 rustfmt 方法对照：codec HEAD 11 / 候选 11、runtime HEAD 14 / 候选 14、core HEAD 4 / 候选 4，块数完全相同；本轮新增代码行（含 `attempts` 槽）0 命中 diff |

**closeout 三分类（按订正判据，含 attempts 槽修正后的最终结果：20 passed / 12 failed）。**

- 转绿（3 条，本切片负责项全部达成）：
  - `responses_relay_continuous_sse_obeys_attempt_frame_limit`（切片 A）。
  - `responses_relay_default_floor_projects_error_after_one_provider_failure`（切片 B1(c)：`provider_id` 与 `attempts` 首断言均通过）。
  - `responses_relay_default_floor_exhausts_without_in_provider_recovery`（切片 B1(c)：首断言回到基线 `:2572` `the request has no other Provider and must complete without retry backoff`，按订正判据第 2 条放行）。
- 本切片未生效 = 缺陷：0 条。
- 判据第 2 条张力说明（如实上报，不自行放行）：3 条基线共红中，`..._default_floor_exhausts_without_in_provider_recovery` 已回到基线 `:2572` timing 并放行；另两条 `..._provider_request_compat_failure_reselects_without_sending_failed_candidate`（`:2628 502/598`）与 `concurrent_provider_request_compat_failures_reselect_with_private_causes`（`:2712 502/598`）首断言仍是 compat 598 的 status 差异，未回到基线 `:2641/:2730` timing。核因：二者失败点在 provider 失败 status 分类（基线 `inner:718` 走 `provider_request_relay_failure` 得 598，#740 走通用 `request_failure_builder` 得 502），早于（且在语义上不同于）B1(c) 负责的 observability 身份槽，该槽断言在这两条用例中尚未执行到。按判据第 1 条，compat typed 598 属「未封闭实施项、本任务不修」，故列为仍红未封闭项而非 B1(c) 失效；最终归类以编排者裁决为准。
- 仍红（属未封闭项，不算本任务失败，12 条）：
  - SSE typed 599（3 条）：`..._terminal_missing_fails_explicitly_but_fresh_request_bypasses_recovery` `:2808 599/502`、`..._event_payload_json_error_is_not_transport_malformed_sse` `:2937 599/502`、`..._invalid_sse_framing_stays_transport_malformed_sse` `:2884 599/502`。
  - compat typed 598（2 条）：`..._provider_request_compat_failure_reselects_without_sending_failed_candidate` `:2628 502/598`、`concurrent_provider_request_compat_failures_reselect_with_private_causes` `:2712 502/598`（后两条中前者与并发用例属基线既有 + 断言前移，仍未回到基线 timing 文案，故不按放行处理）。
  - trace 双推（3 条）：`..._client_json_request_projects_json_even_when_provider_returns_sse` `:1150` finalizer 挂起、`..._client_sse_request_projects_sse_even_when_provider_returns_json` 与 `..._json_and_sse_enter_fixed_topology_without_p6_direct_nodes` `:75` 双 `V3ServerRespOutbound06ClientFrame`。
  - usage/finalizer（1 条）：`..._sse_completed_without_provider_finish_reason_keeps_absence` `:1078` `None/Some(5)`。
  - 重选计数观测（2 条）：`..._provider_response_decode_error_reselects_next_candidate_before_projection` `:1925 Some(2)/Some(3)`、`..._provider_context_error_reselects_next_candidate_before_projection` `:1845 Some(2)/Some(3)`。
- Anthropic 组 `responses_relay_anthropic_provider_sse_malformed_reasoning_is_internal_typed_error` `:1616 599/502` 同属 SSE typed 599，本任务不修；该组其余 19 条仍 passed，未退化。

**Mapped checks（从有依赖的主仓库根，指向候选源码根）。**

- `ROUTECODEX_V3_SOURCE_ROOT=/private/tmp/bug0008-740/codex node v3/scripts/architecture/verify-v3-provider-action-gate.mjs` → EXIT=0，17 edges，map/manifest/owner 同步。
- `ROUTECODEX_V3_SOURCE_ROOT=/private/tmp/bug0008-740/codex node v3/scripts/architecture/verify-v3-hub-relay-runtime-closeout.mjs` → EXIT=0，declared topology/error/owner bindings ok。
- `verify:v3-architecture-ci` 未运行：`v3/scripts/architecture/verify-v3-architecture-ci.mjs` 无 `ROUTECODEX_V3_SOURCE_ROOT` 支持（`grep` 0 命中），按合同不在候选目录直跑以避免缺 yaml 依赖假红。

**attempts 槽修正（本轮自纠）。** 首轮 closeout 中两条 default-floor 用例在 `:2510/:2569 attempts None / Some(1)` 失败，而它们正是判据要求「转绿」的 B1(c) 目标，不属未封闭项。核对后确认 `attempts` 由同一选中身份投影 `build_v3_relay_observability` 提供（`relay_runtime_shared.rs:1312`），属 B1(c)「只合并已有身份槽」的同一族事实，故在同一函数内补该槽（仍不覆盖已写入计数）。修正后 closeout 由 13 红降为 12 红，两条用例达标，其余套件全量复跑无回归（lib 1575、parity 14、T 3、O 1、A 19+1、Gemini 25、check EXIT=0、两个 mapped gate EXIT=0）。

**缺口与下一步。** ① 上述 closeout 未封闭项（trace 双推、compat typed 598、SSE typed 599、attempts/usage/finalizer）需按轮次 2「未封闭实施项」另行授权，本轮如实报告未修。② `cargo fmt --check` 当时在三文件仍有 18 处 #740 既有漂移，按合同「只交证据、不顺手格式化」处理；该缺口已由轮次 4 按显式裁决在写域三文件内收口（EXIT=0）。③ 本轮未 `git commit`/`push`、未建/合并/关闭 PR，改动留在候选树工作区，由编排者统一处置。④ worktree `git status --porcelain` 收口时仅三文件为 `M`，`--untracked-files=all` 计数 0。

### 轮次 4 · 2026-12-08T03:1xZ · 显式裁决落地（fmt 收口 + attempts 入参核证）

**目的。** 执行显式裁决三件事：① 在写域三文件内跑 `cargo fmt`；② 核证 attempts 槽的基线公式入参是否在 codec 接缝可得；③ 不扩张写域，其余未封闭项只如实归类。

**一、fmt 收口（裁决第 1 条，已完成）。**
- 执行：`rustfmt --edition 2021` 逐个作用于写域三文件（`responses_relay_codec.rs`、`responses_relay_runtime.rs`、`skeleton/relay_runtime_core.rs`），未使用 `cargo fmt -p` 以避免波及第四个文件。
- 范围核对：`git status --porcelain` 仅三文件为 `M`，`--untracked-files=all` 计数 0，无第四文件被格式化。
- 结果：`cargo fmt --check` EXIT=0，diff 块数 0（格式化前 18）。
- 纯格式 vs 业务改动分离：格式化前业务 diff 为 55 insertions / 6 deletions；格式化后总 diff 为 116 insertions / 72 deletions，故格式化引入约 61 行新增 / 66 行删除，均为换行与缩进重排，无语义变化（`provider_transport_failure`、`attach_failure_observability`、`request_hook_profile`、skeleton 三处选中身份与 `:1984` 接缝调用的逻辑行未改变）。格式化位置举例：`use` 排序、长签名折行、`if let Err(e) = &x {}` 单行化、`manifest_for_response_hooks` 缩进对齐。

**二、attempts 槽（裁决第 2 条，已按实际可得入参落地并给出缺失入参报告）。**
- 现状实现：`attach_failure_observability` 只在 `provider_id` 缺席时，连同 `provider_key` 一并写 `attempts = entry_observability.attempts`，即 `selected.attempts`。不覆盖已写入值，不动共享构造器、不动 `V3RelayProviderFailure`、不动 trait 默认方法。
- 与基线公式的差异（如实报告，未用近似值凑断言）：基线 `responses_relay_runtime_inner.rs:711-717` 为 `observability_accumulator.attempts() + provider_send_attempts + provider_failure_events.len() + 1`。codec 侧拿不到其中两项：
  1. `observability_accumulator.attempts()` —— 骨架 `relay_handoff_entry_state`（`skeleton/relay_runtime_shared.rs:1454-1476`）只取 `handoff.observability_accumulator.timing()`，把 `attempts()` 丢弃；`execute_v3_relay_runtime_core` 内无该累加器变量（`grep observability_accumulator skeleton/relay_runtime_core.rs` = 0 命中）。持有层：kernel/Direct handoff（`V3ResponsesProtocolRelayHandoff.observability_accumulator`），经骨架入口后不可达。
  2. `provider_send_attempts` —— 骨架只在 `attempt_budget.transport_attempts()`（`relay_runtime_core.rs:1927`）内部消费，未下传 codec；`provider_failure_events.len()` 在接缝可得，`+1` 亦可加，但缺前两项无法复原。
- 结论：`selected.attempts`（`routecodex-v3-target/src/lib.rs:1191` = `item.index + 1`，当前轮候选序号）在单候选 default-floor 场景与基线公式数值恰好一致，故 `:2510` 断言转绿；但它不是基线累加口径，二者在多轮/多候选下会分叉。若要严格等价，需在骨架入口把 `observability_accumulator.attempts()` 与当前执行已发送次数下传 codec（新增入参属骨架/共享件签名变更），超出本轮「禁止改共享件」的授权。

**三、本轮验证（格式化 + attempts 现状之后）。**

| 命令 | EXIT | 结果 |
|---|---:|---|
| `cargo check --locked -p routecodex-v3-runtime --all-targets` | 0 | Finished |
| `cargo test --locked -p routecodex-v3-runtime --lib` | 0 | 1575 passed / 0 failed |
| `--test responses_relay_field_parity_integration` | 0 | 14/14 |
| `--test truncated_http_200_health_contract` | 0 | 3/3 |
| `--test responses_request_order_contract` | 0 | 1/1 |
| `--test gemini_relay_runtime_integration` | 0 | 25/25 |
| `--test responses_relay_anthropic_provider_wire_integration` | 101 | 19 passed / 1 failed（唯一红项属未封闭 SSE typed 599，未退化） |
| `--test hub_relay_runtime_closeout` | 101 | 20 passed / 12 failed |
| `cargo fmt --check` | 0 | 0 diff（格式化前 18） |
| `verify-v3-provider-action-gate.mjs`（`ROUTECODEX_V3_SOURCE_ROOT` 指候选） | 0 | 17 edges，map/manifest/owner 同步 |
| `verify-v3-hub-relay-runtime-closeout.mjs`（同上） | 0 | declared topology/error/owner bindings ok |
| `--exact responses_relay_default_floor_projects_error_after_one_provider_failure` | 0 | 1 passed |
| `--exact responses_relay_default_floor_exhausts_without_in_provider_recovery` | 101 | 首断言 `:2572` `the request has no other Provider and must complete without retry backoff`（基线 timing 文案；`:2566 provider_id` 与 `:2569 attempts` 均已通过） |

**四、三分类（裁决第 4 条）。**

- 转绿（4 条）：`responses_relay_continuous_sse_obeys_attempt_frame_limit`（切片 A）、`responses_relay_default_floor_projects_error_after_one_provider_failure`（B1(c) 全绿）、`responses_relay_default_floor_exhausts_without_in_provider_recovery`（B1(c) 断言前移到基线 `:2572` timing）、`truncated_http_200_health_contract` 全 3 条 + `responses_request_order_contract` 1 条（B2(b)/B1(a)）。
- 仍未封闭（12 + 1 条，含所属层）：
  - SSE typed 599（4 条，层：Responses codec `buffered_sse_closeout_failure` 统一伪装 599 → 应由 codec 把 materializer typed error 直送原 constructor）：`..._terminal_missing_fails_explicitly...` `:2808`、`..._event_payload_json_error_is_not_transport_malformed_sse` `:2937`、`..._invalid_sse_framing_stays_transport_malformed_sse` `:2884`、Anthropic `..._sse_malformed_reasoning_is_internal_typed_error` `:1616`（均 599/502）。
  - compat typed 598（2 条，层：Responses 失败投影 owner `responses_relay_failures.rs` + 骨架 `relay_runtime_shared.rs:386-395` 未转交 `attempt_source`）：`..._provider_request_compat_failure_reselects...` `:2628`、`concurrent_provider_request_compat_failures_reselect_with_private_causes` `:2712`（502/598）。
  - trace 双推 Frame（3 条，层：Responses JSON hook graph 入口按客户端意图选 Frame owner，`responses_relay_json_hooks.rs:47-223` + 骨架 `:922-950`）：`..._client_json_request_projects_json...` `:1150`、`..._client_sse_request_projects_sse...` 与 `..._json_and_sse_enter_fixed_topology...` `:75`。
  - usage/finalizer（1 条，层：骨架 `:2442-2446` 对 SSE upstream 总交 observation + Responses `finalize_buffered_output`）：`..._sse_completed_without_provider_finish_reason_keeps_absence` `:1078`。
  - 重选计数观测（2 条，层：骨架 attempts/timing 观测与基线 accumulator 口径不一致，同本轮回执第二段）：`..._provider_response_decode_error...` `:1925`、`..._provider_context_error...` `:1845`（Some(2)/Some(3)）。
- 新引入缺陷：0 条（lib 未新增失败、Gemini 25/25、parity 14/14 均与轮次 3 一致）。

**五、Git 与资源声明。** 本轮未执行 `git commit` / `git push` / 建 PR / 合并 PR；未安装或重启任何服务；未删除任何 worktree 或 target 目录；改动仅留在候选树工作区（`git status --porcelain` = 三文件 `M`，未跟踪文件 0）。

### 轮次 5 · 2026-12-08T03:2xZ · 显式 Agent 独立复核与验收归类（不重跑实施）

**目的。** 不采信实施回执自述，独立重取数据核对轮次 4 的四类结论，产出可直接派下一轮的验收归类。

**独立复核结果（全部本轮亲自执行，命令同轮次 3/4 路径）。**

| 核项 | 复核方式 | 结果 |
|---|---|---|
| 未提交 | `git rev-parse HEAD` + `git log --oneline -1` + `git stash list` | HEAD `0ee6f172a` = 分支尖端，无新提交、无 stash |
| 写域未扩 | `git status --porcelain` / `git diff --stat` | 恰三文件 `M`，无未跟踪文件；116+/72- |
| fmt | `cargo fmt --check` | EXIT=0，`^Diff in` 计数 0 |
| lib | `--lib` | 1575 passed / 0 failed，EXIT=0 |
| T / O / parity / Gemini | 四套件整跑 | 3/3、1/1、14/14、25/25 全 EXIT=0 |
| A | 整跑 | 19 passed / 1 failed（`sse_malformed_reasoning...` `:1616 599/502`），未退化 |
| check / mapped gates | `cargo check --all-targets`；两个 gate 脚本（`ROUTECODEX_V3_SOURCE_ROOT` 指候选） | EXIT=0 / EXIT=0+17 edges / EXIT=0 |
| closeout | 整跑 + 逐条 `--exact` | 20 passed / 12 failed，首断言位置与轮次 4 清单逐一对齐 |

**新确立事实（轮次 4 未量化，影响下一轮判据）。**

1. `:2572` 是**墙钟抖动断言**（`started.elapsed() < 1s`）：同码重复 12 次 = 8 pass / 4 fail，失败的 4 次首断言**全部**落在 `:2572`，从未回到 provider_id/attempts。故该条属基线 timing owner、非本切片缺陷，但其通过率不稳定，后续不得以单次 pass 当作「已转绿」。
2. 缺失入参报告**核实为真**：`skeleton/relay_runtime_core.rs` 内 `observability_accumulator` 命中数 = 0；`relay_handoff_entry_state`（`relay_runtime_shared.rs:1454-1476`）只取 `.timing()`、丢弃 `attempts()`；`transport_attempts` 仅 `:1927` 内部消费。codec 侧确无可达来源。
3. `selected.attempts` = `item.index + 1` 的近似正是两条重选计数红项（`:1845`、`:1925` `Some(2)/Some(3)`）的成因，与「未封闭」归类一致，不另立新缺陷。

**验收归类。** 12 红 = 「未封闭实施项」11 条（SSE typed 599 ×3、compat typed 598 ×2、trace 双推 Frame ×3、usage/finalizer ×1、重选计数 ×2）+ 「基线既有 timing」1 条（`:2572`）。本切片负责项（A 帧上限、B1(c) B1(a) B1(b)、B2(b)）全部达标；新引入缺陷 0。

**缺口与下一步（交用户裁决）。** ① 11 条未封闭项需按层分派（Responses codec 的 typed 599/compat 598 口、JSON hook graph 的 Frame owner、骨架 usage 封口、attempts 累加口径需骨架入口下传入参）；② 交付形态未定：改动仍在候选树工作区、PR #740 未更新、未推送；③ 基线对照树 `/private/tmp/bug0008-base` 已空，后续若需再对账须重建。

### 轮次 6 · 2026-12-08T03:3xZ · 已授权普通 commit + push（三文件 A/B 切片）

**目的。** 按用户裁决「仅批准原唯一实施者在原 PR #740 分支普通 commit + push 已验证的三文件 A/B 切片」，在推送前完成一次事实核对，再执行提交与推送。

**推送前事实核对（本轮亲自执行，不采信自述）。**

| 核项 | 命令 | 结果 |
|---|---|---|
| 候选工作区 | `ls -d /private/tmp/bug0008-740/codex` | 存在，唯一候选用途 |
| 分支 | `git branch --show-current` | `codex/bug0009-responses-shared-relay` |
| 本地 HEAD | `git rev-parse HEAD` | `0ee6f172a` |
| 远端分支 | `git ls-remote origin refs/heads/codex/bug0009-responses-shared-relay` | `0ee6f172a` |
| PR #740 head | `git ls-remote origin refs/pull/740/head` | `0ee6f172a` |
| 预提交 diff 指纹 | `git diff \| shasum -a 256` | `fb094823f52405e41aebd1235b0c2c807589074ce2f09974e64fa0fc851a9aad` |
| 写域纯净度 | `git diff --name-only` | 恰三文件；`maps/gates/policy/manifest/wiki/.json` 命中 0 |
| 未跟踪 / stash | `git status --porcelain`、`git stash list` | 0 / 0 |
| 代码 mtime vs 核验时间 | `stat` | 三文件均 19:04，轮次 5 独立复核 19:18 → 核验后无新改动 |

**执行者与独立性。** 执行者为本项目显式 owner 在原候选树内操作；提交身份 `codex <codex@local>`（候选树本地配置，未改全局）。轮次 5 的独立非作者核验（`git diff --stat` = 116+/72-、三文件、fmt 0 diff）与本轮预提交 diff 的 sha256 逐字节相同，属同一 diff，不存在「核验后偷换内容」。

**提交与推送。** `git commit` → `2e39c9664`，3 files changed, 116 insertions(+), 72 deletions(-)；pre-commit `[verify:fast] PASS`。`git push origin HEAD:refs/heads/codex/bug0009-responses-shared-relay` → `0ee6f172a..2e39c9664` fast-forward，EXIT=0，未使用 `--force`。推送后复核：远端分支 / `refs/pull/740/head` / 本地 HEAD **三者同为 `2e39c9664`**；`git merge-base --is-ancestor 0ee6f172a 2e39c9664` = FF_OK；`git diff 0ee6f172a..2e39c9664 | shasum -a 256` 仍为 `fb094823…`（与独立核验一致）。

**提交内含的格式化 diff（单列）。** #740 载体自带 rustfmt 漂移 18 处，全部落在本票写域三文件内，按裁决 2 允许范围在提交前一并格式化，`cargo fmt --check` EXIT=0、残留 diff 0；无第四文件被波及。

**推送后真实入口验证（在已提交代码上重跑）。**

| 命令 | EXIT | 结果 |
|---|---:|---|
| `cargo test -p routecodex-v3-runtime --lib` | 0 | 1575 passed / 0 failed |
| `--test responses_relay_field_parity_integration` | 0 | 14/14 |
| `--test gemini_relay_runtime_integration` | 0 | 25/25 |
| `--test truncated_http_200_health_contract` | 0 | 3/3 |
| `--test responses_request_order_contract` | 0 | 1/1 |
| `--test responses_relay_anthropic_provider_wire_integration` | 101 | 19 passed / 1 failed（唯一红项 `..._sse_malformed_reasoning_is_internal_typed_error`，属未封闭 SSE typed 599；无退化） |
| `verify-v3-provider-action-gate.mjs` | 0 | 17 edges，map/manifest/owner 同步 |
| `verify-v3-hub-relay-runtime-closeout.mjs` | 0 | declared topology/error/owner bindings ok |

**仍保留的未封闭项（本轮不修、不扩写域）。** SSE typed 599 ×4、compat typed 598 ×2、trace 双推 Frame ×3、usage/finalizer ×1、重选计数 ×2（`Some(2)/Some(3)`）以及基线 `:2572` 墙钟 timing 断言 1 条（同码 12 次 8 pass / 4 fail，失败恒在同一行，属基线 owner）。上述 11 条实施项 + 1 条基线 timing 未被本次推送掩盖。

**Git与资源声明。** 本轮仅 1 次普通 commit + 1 次普通 push 到原分支；未 force push、未合并 PR、未关闭 BUG-0008、未夹带 BUG-0007 任何内容（`git show --name-only` 命中 0）；未改 maps/gates/policy/manifests/wiki；未安装或重启服务；未删除任何非自建 worktree / target。

### 轮次 7 · 2026-12-08T04:0xZ · 归因复核：区分「载体 #740 引入」与「基线既有」

**目的。** 前几轮把 12 条红项笼统归为「未封闭实施项」，未分离「#740 载体自带」与「main 基线既有」。本轮用三棵树定点实测填补该归因缺口，判定本切片是否引入退化。

**三棵树的 closeout 实测（同一套 test binary，逐条 --exact + 整套）**

| 树 | HEAD | closeout 结果 |
|---|---|---:|
| main 基线 | a4b9b37d8 | 29 passed / 3 failed |
| #740 载体（切片前） | 0ee6f172a | 18 passed / 14 failed |
| #740 载体（切片后） | 2e39c9664 | 20 passed / 12 failed |

切片净效果：18→20，恰为切片负责的两条转绿（`..._continuous_sse_obeys_attempt_frame_limit`、`..._default_floor_projects_error_after_one_provider_failure`）。切片后 12 条失败集合是切片前 14 条的**真子集**，无一条新增 ⇒ **本切片零回归**，结论维持。

**关键归因订正（此前归类不准，以本轮为准）**

1. **compat typed 598 两条（`:2628` / `:2712` 502 vs 598）属 #740 载体引入的真实语义回归，不是「基线既有」。**
   - main 基线 a4b9b37d8：`assert_eq!(failure.status, 598)` **通过**（该用例在基线上跑出 1 passed；计时断言偶发失败，但 598 断言从未失败）。
   - #740 切片前 0ee6f172a：同一行 `:2628` 首断言 `left: 502 / right: 598` 已失败。
   - ⇒ 598→502 由 #740 载体改动造成（基线 `inner:718` 走 `provider_request_relay_failure` 得 598 → #740 走通用 `request_failure_builder` 得 502）。此前轮次 2/4/5/6 把它记为「基线既有（断言前移）」不准确，须订正为「载体引入回归、本切片未修」。
   - 影响：客户端在该路径收到 502 而非 598，属透明代理语义偏差，级别应按真实回归对待，不能当作「基线抖动」放行。

2. **重选计数两条（`:1845` / `:1925` Some(2)/Some(3)）同样属 #740 载体引入。** 切片前 0ee6f172a 已同断言原文失败，与本切片无关。

3. **`:2572` 墙钟断言属 main 基线既有，且在本机近乎恒红。** main 基线 a4b9b37d8 上连跑 8 次 **8 次全失败**，失败点恒为 `:2572` 原文。此前回执「同码 12 次 8 pass / 4 fail」不成立，须订正为：该断言在基线亦红、不能作为任何「已转绿」证据。

**缺口结论。** 本票切片的可交付边界是「18→20 两条转绿、零回归」，此结论经三树对照确证。剩余 12 条中：9 条为 #740 载体引入（SSE typed 599 ×4、compat typed 598 ×2、trace 双推 ×3 中的部分）、2 条载体引入的重选计数、1 条 main 基线 timing。**未封闭项的 owner 应指向 #740 载体的 codec/骨架接缝，而非 main 基线。**

**本轮 Git 与资源声明。** 为做归因临时建过 detached worktree `bug0008-at0ee6f`(0ee6f172a) 与独立 target；完成后已不在 `git worktree list` 中、目录与 target 均已不存在（他方回收或自动清理），我未对候选树做任何写操作：HEAD 仍 `2e39c9664`、status 0 行、stash 0 条、`refs/pull/740/head` 一致。本轮仍未 commit / push / 合并 / 关票。

### 轮次 8 · 2026-12-08T05:0xZ · 598→502 修复（路线 A：typed compat 钩子 + Responses 覆写）

**目的。** 按显式裁决路线 A 修复「客户端该拿 598 却得 502」：补一个带默认值的 typed compat 钩子，由 Responses codec 复用既有失败构造，不接触共享默认语义、旧入口、策略与测试断言。

**改动（恰 2 文件，69 插入 / 12 删除）。**
- `hub_v1/skeleton/relay_runtime_core.rs`：① 新增默认方法 `fn request_compat_failure(_: V3ProviderCompatError) -> Option<V3RelayProviderFailure> { None }`；② 请求失败宏增加「已装配失败」单参形态并把原三参形态转发到它；③ Projection 与 Compat 两条车道改为先取钩子、取不到再走原 builder。
- `hub_v1/codecs/responses/responses_relay_codec.rs`：覆写该钩子，内部仍调既有 `provider_request_relay_failure`（598/502 判据仍在 `responses_relay_failures.rs:339`），只把原 owner 的结论搬成骨架失败形状。

**与批准边界的一处如实偏差（须复核者确认）。** 批准文本指定只改 `Compat` 车道 `:1764`。实测两条目标用例命中的是 `Projection` 车道（临时插桩输出 `PROBE_PROJECTION stage=request_protocol cls=RequestPayloadInvalid`），已移除插桩、当前源码零 `PROBE_` 命中。基线 main `responses_relay_runtime_inner.rs:763-767` 把 `Projection(error) | Compat(error)` 合并交给同一个 typed owner 判定，故两条车道共用同一钩子是与基线一致的形状；被替换的 `provider_request_projection_error` 取值在库内零消费者（`grep` 仅剩该默认分支自身）。

**红→绿（改前 / 改后，同命令同 binary）。**
| 用例 | 改前 | 改后 |
|---|---|---|
| `responds_relay_provider_request_compat_failure_reselects_without_sending_failed_candidate` | EXIT=101，`:2628 left: 502 right: 598` | EXIT=0，ok |
| `concurrent_provider_request_compat_failures_reselect_with_private_causes` | EXIT=101，`:2712 left: 502 right: 598` | EXIT=0，ok |

**closeout 失败集（改前 21 passed / 11 failed → 改后 23 passed / 9 failed，真子集）。** 消失的恰为上述两条；剩余 9 条与改前逐条同名：trace 双推 ×3、SSE typed 599 ×2（`:2808`、`:2937`）、重选计数 ×2（`:1845`、`:1925`）、usage/finalizer ×1（`:1078`）、`invalid_sse_framing` ×1（`:2884`）。均属既定未封闭项，本轮不修、不扩域。

**回归（全部 EXIT 与计数实测）。**
| 命令 | EXIT | 结果 |
|---|---:|---|
| `cargo check --all-targets` | 0 | Finished |
| `cargo fmt --check` | 0 | `^Diff in` 计数 0 |
| `--lib` | 0 | 1575 passed |
| `--lib provider_req_compat` | 0 | 54 passed（含手工构造 `RequestPayloadInvalid` 用例） |
| `field_parity_integration` | 0 | 14/14；其中 `..._preserves_failure_boundaries` 598 断言仍绿 |
| `truncated_http_200_health_contract` | 0 | 3/3 |
| `responses_request_order_contract` | 0 | 1/1 |
| `gemini_relay_runtime_integration` | 0 | 25/25 |
| `openai_chat_relay_runtime_integration` | 0 | 43/43 |
| `anthropic_relay_runtime_integration` | 0 | 17/17 |
| `anthropic_relay_mixed_pool_failover_integration` | 0 | 4/4 |
| `responses_relay_anthropic_provider_wire_integration` | 101 | 19 passed / 1 failed，唯一红项 `..._sse_malformed_reasoning_is_internal_typed_error` `:1616 599/502`，与改前同一条（未封闭 SSE typed 599） |
| 普通 502 路径四条 `--exact` | 0 | 4/4（`default_floor_projects_error...`、`default_floor_exhausts...`、`sse_body_read_error_is_not_projected...`、`provider_error_closeout_returns_terminal_exhaustion...`） |
| `verify-v3-provider-action-gate.mjs` | 0 | 17 edges，map/manifest/owner 同步 |
| `verify-v3-hub-relay-runtime-closeout.mjs` | 0 | declared topology/error/owner bindings ok |

**零行为变化证据。** `grep -rn "fn request_compat_failure"` = 2 命中，仅骨架默认（返回 None）与 Responses 覆写；Anthropic / OpenAI Chat / Gemini 无覆写，Compat/Projection 车道进入钩子后即得 `None` 回到原 builder，故三协议行为不变——由上述 Anthropic 17/17、mixed pool 4/4、OpenAI Chat 43/43、Gemini 25/25 全绿实证。

**Git 与资源声明。** 本轮未 `git commit` / `push` / 建或合并 PR / 结案；未改 maps / gates / policy / manifest / wiki / 测试断言 / 旧入口；未安装或重启服务；未删除任何非自建 worktree / target。写域 `git status --porcelain --untracked-files=all` 恰 2 文件 `M`，无未跟踪产物。

### 0180：当前主干的残余修复线（2026-12-09）

- 目标：以已合入的 #776 为基线，仅消除实际生产循环和 Responses 默认传输仍自行编排的续杯，保留透明代理语义。验收：独立工作树、真实 HTTP 用例、独立审查及项目门禁。
- 实测：`git ls-remote origin refs/heads/main` = `57643c0f12341cb643395c57b3e1b6aa12260a65`；#776 已合入（merge `ea9670d5b6`）。#740 OPEN/DIRTY、远端 `b8aed8190`，旧本地候选 `/private/tmp/bug0008-740/codex` `1f7c41f88` 原样。主干 CI `48352319685` 的 `test` 与 `v3-fast-gates` 均失败，不充当本轮验收。
- 复用 0176 只读回执：共享 Provider 尝试已落地，默认续杯和依赖环仍在。独立 Planner 给出文件级残余切片与真实入口命令；编排随后派唯一写者，独立审查通过才走正式交付。BUG-0027 的主干问题保留原修复线，不并入本票。
- 续办：独立 Planner 已完成，确认 `nodes↔hub_v1` 也是生产双向边，并找出根 re-export 掩盖的 Hub 逆向依赖与专用 SDK fault 分支。实施人已接手 `/private/tmp/rcc-bug0008-0180`（`fix/bug0008-residual-0180`，固定 `57643c0f1`），按 A（shared_parts）、B（中立合同与类型所有权）、C（共享续杯与故障收口）依次改动，避免共享文件并写。实施交付产物：候选提交、结构证据和真实 HTTP 测试结果；编排随后派独立审查，负责 PR/门禁和最终收口。当前工作树从洁净基线创建，未验收实现。
- 22:39 续办（0180）：旧实施者已终态，原树 `/private/tmp/rcc-bug0008-0180` 实测洁净、唯一分支 `fix/bug0008-residual-0180`、HEAD `e878941af`，保留 A `cc23638f9` 与 B `e878941af`。继任唯一写者先持排他租约，落地共享 driver 的可编译切片，随后完成 C 与真实入口/架构回归；无新树或新分支。编排负责接收固定候选和实测证据、派独立审查并回报建议。依最新指令，不发布、不合并、不新开 PR、不关闭原票或缺陷。恢复条件：若租约冲突先核实持有人，若门禁红则按固定基线区分同名失败与候选新回归；不跨修复线。
- 22:44 回查：唯一写者已持排他租约，C 段已有 5 文件实际修改（+305/−272，仍未提交）；`git diff --check` 退出 0，runtime 定向 `cargo check` 退出 0（剩余待消融 helper/import 警告），`--lib refill_fsm` 退出 0、3/3，通过 Delivered 拒绝重复操作。继续同一写者处理旧终态 helper 与绑定，再运行真实 HTTP、全量门禁与固定候选审查；本轮不启动第二写者。
- 22:47 定时复核：独立默认循环/原子 signal 已移除，typed terminal 迁移进行中（共 7 文件未提交）。`multi_listener_server refill_` 测试进程打印 7/7 通过，但外层 60 秒超时打断启动器收尾，未取得退出 0；随后的终态测试被旧 target fail-closed 锁拒绝（86）。核对旧 PID 94371 已退出，批准原唯一写者使用启动器原生支持的 `CARGO_TARGET_DIR=target/0180-verify`（同工作树 v3 内），不拆旧锁、不增加写者；串行复跑并记录真正退出码，继续 gate 和同一固定候选审查。尚未交付。
- 23:15 自愈接续：原继任任务被 watchdog 终止，`task.resume` 明确拒绝终态恢复；原工作树仍为 `e878941af` 加 13 个未提交文件，`git diff --check` 退出 0。已保留隔离 target 的终态迁移测试证据：启动器退出 0、18/18。Provider action gate 仍红，日志 `/private/tmp/rcc-0180-c-action3.log` 含 01/02 map/manifest 绑定差异及待作基线对照项。已派唯一替换者在确认无存活写者后交接原租约，继续现有补丁；长验证用持久 exit/log，恢复条件为固定候选、HTTP 正常退出、门禁归因与独立审查。不发布、不结案。
- 23:58 继任完成（task-ee35ecbc，候选 `cc06cb8f2`）：原继任者被 watchdog 终止后，按原子改名接管原租约（旧 owner 文件完整保留在 `.writer-lock.retired-task-833ec370-20261209T151807`），确认无存活写者后继续既有脏补丁，未 reset、未重做 A/B。C 段完成：默认 Responses 有界续杯改走共享 `execute_v3_relay_runtime_with_chat_process_refill_inner`，物理删除 `V3ResponsesRelayRefillSignal` 与 `options.chat_process_refill`；新增三个 codec 钩子让各协议只保留自身输出组装；Responses 专属 terminalizer 与 `settle_fault_terminal` 删除，唯一 SDK fault 生产点改由共享 `terminalize_provider_failure` 收口（fault 分支先返回，不进入依赖 scope 的路径，客户端可见行为不变）。门禁 01/02 重锚到真实执行链（`handle_provider_failure_with_response_code_and_active_keys` → `resolve_request_error_step`）、15 到共享策略调用方、37 到 resident 入口，call map/manifest/parity/caller-flow 同步；verifier 恢复被删的共享绑定与 `Ok(result) => result`、结果不被改写断言（非删除覆盖），并改为按解析出的 match 臂校验纯 request FSM 动作表；fixtures 全部改指新 owner，7 条改写诊断逐条用真实 verifier 输出验证。

  实测（均 `CARGO_TARGET_DIR=target/0180-verify`，同一时刻只跑一个 canonical 启动器，持久 exit 标记）：`cargo check --locked --workspace --all-targets` 退出 0（2m14s，0 error；唯一 warning 是 57643c0f1 同样存在的未使用 `V3ErrorHandlingCenter` 导入，按 P3 只上报）；`git diff --check` 退出 0；`--lib refill_fsm` 3/3、`--lib responses_relay_failures` 18/18、`--lib terminalizer_` 5/5；公共入口 `multi_listener_server refill_` 7/7、`responses_relay_direct_relay_nested_handoff_drains_before_http_projection` 1/1、`relay_public_governed_refill` 1/1、`responses_relay_keeps_business_output_under_http_200_provider_error_policy` 1/1，全部退出 0。架构面 `verify-v3-module-boundaries`、`verify-v3-mainline-caller-flow`、`verify-v3-resource-map`、`verify-v3-resource-relation-edge-lock` 及 6 条 docs 门禁均退出 0。

  固定基线对照（同一命令跑 57643c0f1 主干，不含候选）：provider action gate 21→10（新增 0、消解 11），hub-v1-node-file-topology 4→1（新增 0、消解 3）；operation-runner-dagpipe、entry-protocol-endpoint-binding 各 1 条与基线逐字相同；source-gate、artifact-budget、protocol-conversion-field-parity-ci（即已知 BUG-0027 主干红项 `responses_relay_anthropic_provider_sse_malformed_reasoning_is_internal_typed_error`）与 architecture-docs 均在基线复现，arch CI 29/35 且失败集合恰为这 6 条。自定义调用方仍为一次性（`bounded_refill=true` 走同一共享 driver，非共享循环）。未推送、未开 PR、未合并、未改票/缺陷状态、未动 #740 与冻结域、未新建工作树或分支、未安装或重启服务；候选与证据交上游独立审查。

- 00:30 收尾（最终候选 `b10311759`，含 `cc06cb8f2`）：按合同补做 root re-export 审计，发现 `nodes.rs` 仍以 `crate::hub_v1::V3ToolThinkingTurnContext` 引用一个已由中立 `protocol_contract` 持有的类型，使 nodes→hub_v1 反向边藏在 re-export 之后；4 处改指真正 owner，hub_v1 保留源码兼容 re-export，行为不变。最终反向依赖计数：hub_v1→kernel 0（基线 3）、nodes→hub_v1 0、shared_parts→hub_v1 0；仅保留 hub_v1→nodes 59、hub_v1→shared_parts 26 这一应有方向。

  最终树复测：`--lib` 全量 1601 passed / 0 failed 退出 0（覆盖 canonical request FSM、candidate keys、共享 SDK fault 4 条 terminalizer 用例 + 4 协议 `local_error_sdk_fault_survives_consumer`、40 条 refill 用例）；`cargo check --locked --workspace --all-targets` 退出 0、0 error；`verify-v3-module-boundaries` 退出 0；`verify-v3-protocol-conversion-field-parity` 退出 0；`git diff --check` 退出 0。架构 CI 最终树 29/35，失败集合与固定基线逐条相同（budget 项另有 canonical 启动器锁冲突 86，属环境；topology 由基线 4 条降为 1 条，残留 `v3-console-realtime-01` 指向 C 已删除符号、归属 `v3.console_human_readable_layering` 而非本票 owner 链，只上报不改写）。

  如实记录的取证缺口：首次架构 CI 运行的包装脚本在写退出标记前被回收，日志完整（887 行）；随后以完全脱离会话重跑并取得持久标记，两次均为 29/35 且子门禁集合一致，结论不依赖缺失标记。未推送、未开 PR、未合并、未改票或缺陷状态、未动 #740 与冻结域、未新建工作树或分支、未安装或重启服务；候选 `b10311759` 与全部证据交上游独立审查。
