# BUG-0002（评审 F3）处置日志

长期目标：`gemini_sse_attempt_public.rs` 的公开用例与文档必须忠实描述其真实覆盖路径；`seal_after_validated_terminal` 的封口负向契约必须有显式单测覆盖。零生产代码改动。

关联：BUG-proj--Users-fanzha-0002 / tkt-user-0021 / task-e2536aeb / PR #743

---

## 第 1 轮（2026-12-07T14:48Z–15:26Z）

### 目的
核实票面事实，实施 docstring 订正与封口负向契约，产出可验收 PR。

### 证据（全部实测，基线 origin/main = a4b9b37d8）

1. **票面事实更正**：票面称「文件内 5 个用例，endpoint 均在 :698/:906/:1021/:1159/:1257」。实测该文件 762 行，**只有 1 个** `#[tokio::test]`（:565），endpoint 在 :576。票面引用的 5 个行号不存在。历史提交（a7df3a5b1…7f9639e91）逐一核对，始终为 1 个用例。

2. **入口 owner 判定**：
   - `/v1/responses` → `endpoint_handlers.rs:443-466` → `execute_v3_responses_relay_runtime_with_default_transport_health`
   - `execute_v3_gemini_relay_runtime` 仅由 `handlers/non_responses.rs:366-367` 调用，且被 `entry_protocol == "gemini"` gate
   - 该公开用例的 manifest 是 `entry_protocol = "responses"`，故**从未进入** gemini_relay_runtime

3. **Gemini wire 在 Responses Relay 内的真实 owner**：`responses_relay_runtime/provider_stream_materialization.rs:188-217` `materialize_gemini_provider_events`。`/v1/responses` + `type="gemini"` 走这条线，**不经过** gemini_relay_runtime 的任何客户端 SSE 投影函数。

4. **`project_v3_gemini_client_sse_frame` 的两个生产调用点**：
   - `:403` — `project_sse` 非 Gemini wire 单帧分支（`provider_wire_protocol != Gemini`，判据在 :377）
   - `:1008` — `project_sse_stream` → `enqueue_sse_client_chunks` 流式分支
   两者都不被 `/v1/responses` 触发。

5. **单帧非 wire 分支的真实覆盖 owner（已在仓内）**：
   `v3/crates/routecodex-v3-runtime/tests/gemini_relay_runtime_integration.rs:704`
   `cross_protocol_upstream_sse_reaches_gemini_client_frame_contract`
   （openai_chat 上游 → 单帧分支，即 BUG-0003 A5）。其注释已明确「不声称 attempt 封口次数或节点次数」。

6. **封口负向契约现状**：`seal_after_validated_terminal`（`execution_control.rs:1086-1114`）有两条 Err 路径（空流 / 无终帧）。仓内**唯一**负向断言是 `hub_v1/skeleton/unified_attempt/tests.rs:303`（隐式覆盖「无终帧」，且耦合在 provider-health 场景里，不是独立契约用例）。

7. **重复 terminal 的真实语义**：`mark_last_frame_as_terminal`（:978-989）为幂等（`if self.terminal_frame_index.is_none()`），重复调用返回 Ok 且不移动已验证索引。**票面原设想的「重复 terminal → Err」与生产契约不符。**

### 进展差异
- 完成：docstring 订正（+21/-1）；三条封口契约用例（+62）；V1/V2/V3/V4/V5 全部实测通过；commit 8a0dcabba；push；PR #743。
- 偏离票面并要求裁决：票面要求的「重复 terminal → Err」不成立，已按生产真实语义（幂等 + 保留首次索引）断言。票面 (a) 的 Gemini 原生入口驱动方案未实施（成本与重复覆盖，已在 PR 中提出待裁决）。

### 缺口
- 独立 review 尚未返回（task-7e89db73）。
- 票面 V5 字面命令 `git diff --stat origin/main -- 'v3/**/src/**'` 非空（命中 `src/execution_control/tests.rs` 单测）。已在 PR 中显式说明并按排除单测后的 diff 为空来证明零生产改动。

### 阻塞
无外部阻塞。等 review。

### 下一步
1. 收 review 回执；rejected 则按逐条修复项回改（同分支），最多 2 轮后上行。
2. ok 后交 manager 决定是否合并（本票交付政策：不自行 merge）。
3. 收口 BUG-0002 与 tkt-user-0021，清理 worktree。

---

## 第 2 轮（2026-12-07T15:51Z–15:58Z）

### 目的
处理第 1 轮 review 的两条 blocking：入口符号写错、缺「预算耗尽 → 无 committed stream」用例。

### 证据（全部实测，同分支 @ b9ccb125c，基线 a4b9b37d8）

1. **第 1 轮 verdict=rejected**，两条 blocking：B1 docstring 把入口写成 `_with_default_transport`，真实调用点是 `_with_default_transport_health`；B2 缺预算耗尽负向用例。
2. **修正落地**：gemini_sse_attempt_public.rs 原 7–26 行逐字替换为精确入口 + 完整 scope boundary；execution_control/tests.rs 末尾追加 `seal_after_exhausted_attempt_budget_yields_no_committed_stream`（:417，test_limits(4,4,4)，先 push 4B 占满预算，再 push 8B 触发 LocalResourceExhausted，seal 返回 InvalidAttemptState 且 reservation 归零）。
3. **V1** 1 passed EXIT=0；**V2** 24 passed EXIT=0（基线 20 + 第 1 轮 3 + 第 2 轮 1）；**V3** EXIT=0。
4. **V4** 变异（预算 4→64）FAILED EXIT=101，失败锚点在 unwrap_err 收到 Ok(())，即直接命中「预算未耗尽」这个被测条件；还原后 PASS EXIT=0，`git diff` 与变异前正式改动逐字节一致。
5. **V5** `git diff --name-only origin/main` 只有两测试文件；排除 tests.rs 与 tests/** 的生产 Rust stat 为空。票面字面命令 `'v3/**/src/**'` 非空是事实：`execution_control.rs:1115` `#[cfg(test)]` + `:1116` `mod tests;`，单测文件位于 src/ 下。
6. **第 2 轮 verdict=ok**，R1–R8 全部 PASS，两条 blocking 均已解决，无新增缺陷（reviewer task-bf6c4e75）。

### 进展差异
- 完成：commit b9ccb125c + push（`8a0dcabba..b9ccb125c`）；PR #743 head 已更新到 b9ccb125c，state=OPEN，mergeable=MERGEABLE。
- 完整回执已贴到 PR：https://github.com/Jasonzhangf/routecodex/pull/743#issuecomment-7487807844
- BUG-0002 status=resolved（证据链已登记）；tkt-user-0021 已附结案注记。

### 缺口
- CI 中 `v3-fast-gates` / `repo-sanity` / `scope` 已 pass，`test` 作业仍 pending。属上游 CI 观察，不是本票阻断。
- 未实施 Gemini 原生入口驱动方案（第 1 轮已提出，成本与重复覆盖，交上游裁决）。

### 阻塞
无。

### 下一步
1. 等 PR #743 CI 完整结论与上游合并裁决（本票不自行 merge）。
2. 合并后按回执补登规则把 mergeCommit / mergedAt / CI 结论补登进 BUG-0002。
3. 清理 worktree `/Users/fanzhang/.codex/worktrees/bug0002-gemini-sse-test-truth-20261207`（保留远端分支与 PR）。
