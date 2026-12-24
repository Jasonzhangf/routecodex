# BUG-0007 Resource/Server 零调用入口退役 — 唯一进度日志

- 票：tkt-user-0093（rootTask task-5ed1aff7，本任务 task-2629652d）
- Bug：BUG-proj--Users-fanzha-0007
- 交付载体：分支 `codex/tkt-user-0010-zero-call-entries`，PR #737（base main，OPEN 未合并）
- 权威 worktree：`/Users/fanzhang/.codex/worktrees/tkt-user-0010-zero-call-entries-20261207/routecodex`
- 独占构建目录：`CARGO_TARGET_DIR=/private/tmp/rcc-bug0007-target`

## 长期目标

退役 runtime/server 中零生产调用的公开入口，使每协议只保留一条纵向入口
（gemini/anthropic/openai_chat 的 `_with_active_keys`、responses 的
`_with_default_transport_health`、以及真实 dispatch handlers），
不改变转发语义，不新增 gate/shim。

## 基线核对（2026-12-08 · 轮次 1）

- `origin/main` = `fbd2584f9`（Merge PR #745）。本地 main `a4b9b37d8` 落后 2。
- PR #737 head 原为 `4e061de01`，基于 `a4b9b37d8`；已 rebase 到 `fbd2584f9`，
  rebase 后 head `f3259f5f7`，内容仍只是 5 个包装 `pub` → `pub(crate)`（**非退役**）。
- 本票要求与 #737 的差异：把确无消费者的实现**删除**，而非仅收窄可见性。

## S1 消费者精确计数（本轮实测，`rg --no-ignore` 含 tests/scripts/fixtures，排除 target/.git/node_modules）

判定规则：`生产`=`v3/crates/*/src/` 内非定义行的调用；`测试`=`*/tests/` 与 `#[cfg(test)]`；
`脚本/文档`=`v3/scripts/`、`v3/fixtures/`、`docs/`（字符串绑定，不影响编译但影响门禁）。

### A. 13 个 relay 包装候选

| # | 符号 | 定义 | 生产调用 | 测试调用 | 脚本/fixtures | 结论 |
|---|---|---|---|---|---|---|
| 1 | `execute_v3_gemini_relay_runtime_with_default_transport_provider_health` | gemini_relay_runtime.rs:138 | 0 | 0 | 0 | **可退役**（批 2，等 BUG-0019） |
| 2 | `execute_v3_gemini_relay_runtime` | gemini_relay_runtime.rs:169 | 0（仅 :135 同文件转发 = 定义体内部） | 21（gemini_relay_runtime_integration.rs） | 门禁 :71 | **保留**（测试消费者 21 处，票面「零调用」不成立） |
| 3 | `execute_v3_anthropic_relay_runtime` | anthropic_relay_runtime.rs:339 | 0（仅 :81 同文件转发） | 22（4 个测试文件） | red-fixtures 2（字符串） | **保留**（测试消费者） |
| 4 | `execute_v3_anthropic_relay_runtime_with_default_transport_provider_health` | anthropic_relay_runtime.rs:84 | 0 | 0 | 0 | **可退役**（批 1） |
| 5 | `execute_v3_anthropic_relay_runtime_with_default_transport_client_headers_provider_health` | anthropic_relay_runtime.rs:113 | 0 | 0 | 0 | **可退役**（批 1） |
| 6 | `execute_v3_anthropic_relay_dry_run_runtime` | anthropic_relay_runtime.rs:150 | 0 | 0 | 0 | **可退役**（批 1） |
| 7 | `execute_v3_openai_chat_relay_runtime` | openai_chat_relay_runtime.rs:176 | 0（仅 :124 同文件转发） | 33 | 门禁 :55 | **保留**（测试消费者） |
| 8 | `execute_v3_openai_chat_relay_runtime_with_provider_health` | openai_chat_relay_runtime.rs:190 | 0（仅 :181 同文件转发） | 17（2 个测试文件） | 0 | **保留**（测试消费者） |
| 9 | `execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health` | openai_chat_relay_runtime.rs:128 | 0 | 0 | 0 | **可退役**（批 1） |
| 10 | `execute_v3_responses_relay_runtime` | responses_relay_runtime.rs:192 | 0（仅 :189 同文件转发） | 60（6 个测试文件） | fixtures 2 | **保留**（测试消费者） |
| 11 | `execute_v3_responses_relay_runtime_with_transport_health` | responses_relay_runtime.rs:206 | 0 | 9（active_key_retry_witness、final_boundaries、local599_consumer_blackbox） | 0 | **保留**（测试消费者 9 处） |
| 12 | `execute_v3_responses_relay_runtime_with_retry_policy` | responses_relay_runtime.rs:425 | 0（仅 :197 同文件转发） | 13 | 0 | **保留**（测试消费者） |
| 13 | `execute_v3_responses_relay_runtime_with_health_and_retry_policy` | responses_relay_runtime.rs:450 | 0 | 9 | 0 | **保留**（测试消费者） |

**票面数字订正**：票面称 13 个零调用，本轮实测只有 **4 个**同时满足「生产 0 + 测试 0 + 脚本 0」。
其余 9 个均有测试消费者（不是死入口），退役它们必须改写测试断言，超出本票「不删测试伪造零调用」的边界。
→ 按原合同 S3「先证明零生产调用再删」，本轮只退役 4 个；9 个测试专用入口补给上游裁决（见「待裁决」）。

批 1（无写域冲突，立即做）：
- `execute_v3_anthropic_relay_runtime_with_default_transport_provider_health`（anthropic:84）
- `execute_v3_anthropic_relay_runtime_with_default_transport_client_headers_provider_health`（anthropic:113）
- `execute_v3_anthropic_relay_dry_run_runtime`（anthropic:150）
- `execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health`（openai_chat:128）

### B. server/executors.rs 5 个 `execute_v3_*_request`

| # | 符号 | 定义 | 生产调用 | 测试调用 | 结论 |
|---|---|---|---|---|---|
| 1 | `execute_v3_anthropic_messages_request` | executors.rs:31 | **1**：bin/v3-anthropic-relay-driver.rs:35 | 0 | **保留**（唯一纵向消费者） |
| 2 | `execute_v3_anthropic_messages_request_with_client_headers` | executors.rs:38 | 0 | 0 | **可退役**（批 3，等 BUG-0004） |
| 3 | `execute_v3_openai_chat_completions_request` | executors.rs:51 | 0 | 0（仅 docs/architecture 字符串） | **可退役**（批 3） |
| 4 | `execute_v3_gemini_generate_content_request` | executors.rs:58 | 0 | 0（docs + 门禁脚本 :131/:147 字符串） | **可退役**（批 3，需同步门禁字符串） |
| 5 | `execute_v3_responses_relay_request` | executors.rs:85 | 0 | 0 | **可退役**（批 3） |

注：:69 `append_v3_openai_chat_relay_sse_done` 与 :77 `build_v3_openai_chat_relay_json_sse_frame`
已是 `#[cfg(test)]`，不在退役面。

### C. Direct Kernel 三个候选（账本增补，本轮只读核对）

| 符号 | 定义 | 生产调用 | 测试调用 | 结论 |
|---|---|---|---|---|
| `execute_v3_direct_runtime_kernel_core` | kernel/v3_direct_core.rs:81 | 0（server/executors.rs:239 仅是注释） | 5（provider_operators.rs:214、fa22072_direct_relay_handoff:462/:864、fa22072_direct_relay_handoff/handoff.rs:483/:887、fa22072_direct_failure_evidence/recovery.rs:79） | **保留**（测试 + 公开 re-export lib.rs:56 / kernel.rs:2061） |
| `execute_v3_direct_runtime_kernel_core_with_key_catalog` | v3_direct_core.rs:115 | 0（仅 v3_direct_core.rs:100 同文件） | 0 | **可退役**（批 4，等 BUG-0020） |
| `execute_v3_direct_runtime_kernel_core_with_active_keys` | v3_direct_core.rs:152 | **3**：server/executors.rs:325 / :666 / :878 | 2（active_key_retry_witness.rs:144、final_boundaries.rs:167） | **禁止删**（票面「零调用」误判，与任务书第 2 条警告一致） |

## 写域顺序（不得并发写同文件）

| 文件 | 在途 owner | 释放后才做 |
|---|---|---|
| anthropic/openai_chat relay_runtime.rs | 无（本轮独占） | 批 1 ✅ 现在 |
| gemini_relay_runtime.rs | BUG-0019 / task-af20a653 | 批 2 |
| server/executors.rs | BUG-0004 / task-8f8d84ca | 批 3 |
| kernel/v3_direct_core.rs + re-export | BUG-0020 / task-c2776b5e | 批 4 |
| responses_relay_runtime.rs | BUG-0008 / task-ff89cc28 | 批 5（且本票实测 responses 4 个候选全有测试消费者 → 见待裁决） |
| hub_v1.rs / lib.rs 导出与模块迁移 | BUG-0011 / task-23de31a1 | 只做必要死重导出清理，整体迁移排后 |

## 待裁决（交显式，不自行扩面）

1. 9 个「仅测试消费者」的 relay 包装（表 A 第 2/3/7/8/10/11/12/13 项）是否纳入退役：
   需要同步把测试改为直连 `_with_active_keys` / `_with_default_transport_health`，
   属改写测试面，超出「不删测试伪造零调用」的原授权边界。
2. responses 4 个包装（:206/:425/:450 + :192）同样只被测试消费，退役需改 91 处测试调用。

## 轮次记录

### 轮次 1（2026-12-08）
- 目的：核实写域与既有载体，产出 S1 消费者精确计数表。
- 证据：`git fetch` + `git log --oneline origin/main`；`gh pr list --head codex/tkt-user-0010-zero-call-entries`；`rg --no-ignore -n -e '\b<symbol>\b'` 逐符号扫描（详见上表）；`git worktree list`。
- 进展差异：票面「13 个零调用」实测仅为 4 个；#737 仅收窄可见性未退役。
- 缺口：批 2–5 被在途写域阻塞；9 个测试专用入口待裁决。
- 阻塞：无（批 1 可立即推进）。
- 下一步：批 1 机械实施 + 独立复核。
