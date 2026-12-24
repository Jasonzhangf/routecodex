# BUG-0011 剩余项分流（2026-12-08，基线 0c0b5f304 / PR #752）

本轮把票面剩余项按「可独立安全推进 / 被在途写域占用 / 已在既有提交闭合」三类重新实测分流。
所有数字均为第一手实测，命令附在每项末尾。

## 一、本轮可推进（写域空闲）

### P2-3 provider_failure_runtime_policy 目录与同前缀文件双命名并存 —— 本轮实施

基线 `v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs` 用六处跨目录 `#[path]` 挂载同层兄弟文件：

```
1427:#[path = "provider_failure_runtime_policy_health.rs"]      mod health;
1429:#[path = "provider_precool_hold.rs"]                       mod precool_hold;
2578:#[path = "provider_cooldown_rescue.rs"]                    mod cooldown_rescue;
2580:#[path = "provider_probe_lifecycle.rs"]                    mod probe_lifecycle;
2648:#[path = "provider_failure_runtime_policy_events.rs"]      mod events;
2651:#[path = "provider_failure_runtime_policy_configured.rs"]  mod configured;
```

六个被挂载文件行数：health 1055 / events 43 / configured 27 / precool_hold 165 / cooldown_rescue 160 / probe_lifecycle 508。
目标态：六个文件物理迁入 `provider_failure_runtime_policy/`，声明为普通子模块，跨目录 `#[path]` 归零。

引用面实测（`git grep`，排除 `docs/architecture/evidence/` 历史取证与 `docs/audits`/`docs/design` 历史文档）：

| 文件 | 命中数 |
|---|---|
| `v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs` | 6 |
| `v3/crates/routecodex-v3-server/src/tests/mod.rs` | 1 |
| `v3/scripts/architecture/verify-v3-provider-action-gate.mjs` | 1 |
| `v3/scripts/tests/v3-provider-action-gate-red-fixtures.mjs` | 6 |
| `docs/architecture/repository-filesystem-module-registry.yml` | 1 |
| `docs/architecture/v3-function-map.yml` | 14 |
| `docs/architecture/v3-mainline-call-map.yml` | 16 |
| `docs/architecture/v3-verification-map.yml` | 2 |
| `docs/architecture/manifests/v3.provider_action_gate.mainline.yml` | 2 |
| `docs/architecture/wiki/v3-mainline-caller-flow.md` / `.html`（生成物） | 3 / 2 |

不改动项：`docs/architecture/evidence/v3-provider-cooldown-hold-recovery-source.json:19`（历史提交 `dd634ba6` 的取证范围，非现行输入）、`tests/scripts/no-fallback-rust-test-scope.test.mjs:46,50,53`（临时目录内自建同名合成夹具，非生产树）。

命令：`grep -n '^#\[path' v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs`

### P2-4 测试内嵌生产模块 —— 本轮并行规划

实测 runtime `src/` 下 `*_tests.rs` 42 个（审计报告 57 是 514a1b4410 基线口径），`#[path = "..._tests.rs"]` 挂载点 36 处。
`codecs/responses/` 18 个文件中测试占比与审计口径一致。
最大正确性风险：迁移改变模块嵌套深度会使测试文件内 `super::` 链失效，须逐文件核对。

命令：`find v3/crates/routecodex-v3-runtime/src -name '*_tests.rs' | wc -l`；`grep -rn 'path = ".*_tests\.rs"' v3/crates/routecodex-v3-runtime/src | wc -l`

## 二、本轮不触碰（写域被在途分支占用）

### P2-2 relay_runtime_shared / relay_runtime_core

- `relay_runtime_shared.rs` 1860 行，仍有 18 个 `pub fn` 平铺；`relay_runtime_core.rs` 3075 行。
- 占用证据：worktree `/private/tmp/bug0008-740/codex`（分支 `codex/bug0009-responses-shared-relay`）工作区当前即修改这两个文件 + `responses_relay_codec.rs`。
- 并发改写同一文件会产生不可合并冲突，本轮不进入。

命令：`git -C /private/tmp/bug0008-740/codex status --porcelain`

## 三、已在既有提交闭合（无需重做）

- **P2-1** `resp_chat_process_03_governed.rs` 巨文件：c66c52dfd 抽出 `operators/chat_process_resp/resp_chat_process_03_refill.rs`（703 行），父文件 3242 → 2558 行。
- **P2-5 双错误响应**：`frames/http_json.rs` 现为 `error_output_response_for_server` 单一入口（:503），基线 :500/:511 两函数已合并（9bf77b3ab）。
- **P2-5 executors 半废弃面**：`executors.rs` 1111 行仅剩 `lib.rs:38 pub use executors::*;` 一个引用点；零调用函数已在 634eecc0f「retire three zombie executors」中删除。
- **P2-6 config 五阶段**：`parse_v3_config_02_authoring` 与 `compile_v3_config_05_manifest` 是 crate 根仅有的两个 `pub` 阶段入口，中间三阶段（validate/build/publish）已收窄为 `pub(crate)`，外部无法跳过顺序（9bf77b3ab）。
- **P3 SSE IN01 双入口**：`build_v3_sse_transport_in_01_raw_chunk` 保留为唯一构造入口，`routecodex-v3-sse/src/lib.rs` 已收敛（本轮 diff 可见 sse lib.rs 34 行改动）。

## 四、剩余未闭合（需后续轮次）

- **P3 sse_trees 死导出**：`openai_chat_sse_tree.rs` 28 个 `pub` 项中 12 个类型在生产代码零引用（仅测试引用或完全零引用）；`responses_sse_tree.rs` 10 个类型零引用。收窄需逐个判定「测试唯一引用」与「完全零引用」，且 `hub_v1.rs` 对两个模块使用 `pub use *_tree::*` 通配导出，收窄面会外溢到 crate 公开 API，属独立切片。
- **P1-9 `SseStreamTransducer` 与 `sse_object_pipeline::SseObjectFrame` 双解码状态机**：`SseObjectFrame` 48 处引用、`SseStreamTransducer` 生产 17 处引用，两者均有真实消费者，收敛需先统一语义模型，非纯结构搬运。
- **剩余 4 处生产 `include!`**：`anthropic_relay_runtime.rs:933`、`openai_chat_relay_runtime.rs:1162`、`request_outbound_format.rs:697`、`resp_chat_process_03_governed.rs:24`。前三处 include 的文件内 `super::` 依赖父模块作用域，改为标准 `mod` 需同步重写全部内部路径限定；第四处已在 c66c52dfd 的复审中被明确判定「本切片不需要该改动」并整段撤回，属独立切片。
- **P2-4 后半**：`tests/` 目录 26 个文件与 `codecs/responses/` 的测试占比收敛，随 P2-4 主体规划一并评估。
