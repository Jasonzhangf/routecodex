# tkt-user-0002 原始需求锚点：Gemini 单帧客户端 SSE

**结论：原文完整找回。** 历史合并结果确实保留了分支侧的 synthetic 单帧实现，而不是当时主干父提交的 Builder+seal；但它是从第一父提交继承的，并非合并相对第一父提交又改写了该文件。当前 HEAD 已恢复票面要求的 Builder+seal，不需要重复恢复。当前 `origin/main` 已进一步把完整 attempt 的预算与封口留给 Relay 骨架，不能再当作票面所描述的旧主干。

范围：本轮只做取证和锚点落盘。**用户票 0007 不属本票范围**；本文未引用其结论，也不执行原票中的派发、修复、改状态或关闭动作。

## 1. 原始派单（逐条）

一手来源：`~/.humanagent/tickets.jsonl:802`，`kind=ticket.created`、`data.ticketId=tkt-user-0002`、`data.linkedTaskId=task-1e3adfb5`。下表 `描述:n` 指该 JSON 记录的 `.data.description` 解码后行号，不是 JSONL 的物理行号。同一派单的送达副本见 `~/.humanagent/chat/proj--Users-fanzhang-Document_explicit.jsonl:1476`。

| 来源 | 原始要求或主张 |
| --- | --- |
| 802 `data.title` | `[BUG-proj--Users-fanzha-0001] Gemini 单帧客户端 SSE 投影丢失主干 Builder+seal 预算语义（22e723e889 合并取用分支侧整函数）`。 |
| 802 / 描述:1 | 来自 Bug 中心人工派发；一批 3 个独立单据，各由独立隐式 Agent 并发处理，避免串行阻塞。 |
| 802 / 描述:4 | 项目显式 Agent 立即接单，独立派给一个空闲或新建的隐式 Agent，执行根因修复和真实入口验证。 |
| 802 / 描述:5 | 完成后调用 `bug.update` 更新状态并关闭本 Ticket。 |
| 802 / 描述:8 | 缺陷位置为 Gemini 的 `gemini_relay_runtime.rs` 中 `project_v3_gemini_client_sse_stream`（约 633–644 行）。 |
| 802 / 描述:10–12 | 票面 HEAD/工作树以 `from_synthetic_single_frame(frame)` 后直接返回；票面 `origin/main` 用 `with_budget(V3AttemptBudget::process_default())` → `push(frame)` → `mark_last_frame_as_terminal()` → `seal_after_validated_terminal()`，逐级 `map_err`。 |
| 802 / 描述:14 | 票面归因于 `22e723e889` 取用分支侧整函数，丢失单帧 attempt 的 process-default 预算预留、帧数/字节限额与终态索引校验，非等价重构。 |
| 802 / 描述:16–17 | 唯一修复 owner 为 Runtime 的 Gemini 客户端 SSE 投影闭包；恢复 Builder+seal，保留 `Result<(Value, V3ResponsesRelayClientStream), String>` 签名。 |
| 802 / 描述:18 | 帧字节仍须来自共享 `execute_v3_operation_runner_response_frame_committed_client_sse`（`ResponseStage::Frame`），不得在 Gemini 目录手写 `data: {json}` 帧。 |
| 802 / 描述:19 | 不新增第二个帧算子入口，不改共享入口签名。 |
| 802 / 描述:20 | 保留 `execution_control.rs` 的 `from_synthetic_single_frame`；票面理由为 Anthropic 仍依赖。 |
| 802 / 描述:21 | Gemini 投影测试只验 API/输出，不声称 attempt 封口或 N+1→1 节点次数；真实节点次数只由 precompiled 生产 hook 探针承担。 |
| 802 / 描述:22 | 暂存区的 `-5/-74/-27` 三处删除须按 HEAD 恢复，不得作为修复产物提交；对应 `operation_runner/mod.rs` 探针导出、`precompiled.rs` 探针与用例、`gemini_sse_attempt_public.rs` 真实入口断言。 |

复取原文：

```sh
rg -n -F 'tkt-user-0002' "$HOME/.humanagent/tickets.jsonl" | grep '^802:'
jq -r 'select(.kind=="ticket.created" and .data.ticketId=="tkt-user-0002" and .data.linkedTaskId=="task-1e3adfb5") | .data.description' "$HOME/.humanagent/tickets.jsonl" | nl -ba
```

## 2. `22e723e889` 的实际改动面

以下 `G` 指 `v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs`。

- 第一父提交为分支侧 `27b5603a51`；第二父提交为当时合入的主干 `f3e308dad3`。相对第一父提交，合并改动 18 个文件（+764/−86），涉及验证映射、命名空间/Responses 兼容、运行时路由与 provider 策略、轮转及公开测试；**不含 `G`**。
- 相对第二父提交，合并改动 6 个文件（+774/−13）：`package.json`、Runtime 的 `execution_control.rs`、`G`（+91/−11）、`operation_runner/mod.rs`、`operation_runner/precompiled.rs`、Server 的 `tests/gemini_sse_attempt_public.rs`。
- `22e723e889:G` 与 `22e723e889^1:G` 整文件 blob 相同（`b63f8f910a6f16f48233982dd0fafb4bf3ec6473`）；两者 `G:633–644` 的第 640 行均用 synthetic 构造器。第二父提交 `G:633–654` 则在 640–650 行逐级 Builder+seal。故“合并结果保留了分支实现、缺少当时主干闭包中的预算/终态步骤”成立；树对象不能证明曾手工选择整函数或解决过冲突。仅凭默认 `git show --stat` 没列出 `G`，也不能否定两个父提交之间的差异。

```sh
G=v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs
M=22e723e889
 git show -s --format='%H%n%P%n%s' "$M"
 git show --stat --oneline "$M"
for parent in "$M^1" "$M^2"; do
  git diff --stat "$parent" "$M"
  git diff "$parent" "$M" -- "$G"
done
for ref in "$M^1" "$M^2" "$M"; do
  git rev-parse "$ref:$G"
  git show "$ref:$G" | nl -ba | sed -n '633,654p'
done
```

## 3. 票面与当前源码逐项对照

取证时 `HEAD=a088f72a95e0f54f2f2767d800fccf9719f0d8ad`，本地跟踪引用 `origin/main=a2f008b50058807c0ba3804928519224527dd719`，未刷新远端引用。工作树的 `G` 与 HEAD 无差异。

| 锚点 | 当前事实与证据 |
| --- | --- |
| 缺陷主张 / 修复 1 | **历史成立，当前 HEAD 的“丢失”不成立。** `935a6d66cb` 恢复了 Builder+seal，且为当前 HEAD 祖先。HEAD `G:633–654` 保持签名，`G:640–650` 已有完整调用链；其函数与历史对照点 `514a1b4410` 相同。当前主干则没有这个旧函数；`f154a0adbb` 后，现主干 `G:639–651` 的 `project_v3_gemini_client_sse_frame` 只产帧，Relay `hub_v1/skeleton/relay_runtime_core.rs:1381,2586,2726,47–72` 取请求预算、收集并封口。这不是退回 synthetic 路径。 |
| 修复 2–3：共享入口与签名 | **当前 HEAD 保持。** `G:636–639` 调原共享函数并由 `encode_sse_data` 产生字节；Runtime `hub_v1/server_resp_outbound_06_client_frame.rs:18–29,41–43` 定义该共享签名、调用 `ResponseStage::Frame` 并编码。当前主干 `G:639–651` 直接调用 `ResponseStage::Frame.run`，仍用同一编码器，但不再由 Gemini 调票面点名的共享函数；不可用旧入口口径描述现主干。 |
| 修复 4：保留 synthetic | **当前 HEAD 无对象，历史依赖理由也未得到支持。** 在 `22e723e889` 的 Runtime 中对该标识符的命中仅在定义、Gemini 生产/测试和 `precompiled.rs`，无 Anthropic 命中；HEAD 的 `v3/crates` 跟踪源码零命中。`a088f72a95` 删除了测试专用构造器。 |
| 修复 5：测试与生产探针 | HEAD `G:1439–1503` 的 Gemini 投影用例只断言 payload、帧数与格式，明确不观测节点执行次数。`G:1403–1437` 另有直接 Builder 用例，验证单帧快照与回放至 EOF，不证明 Gemini 生产 attempt 封口。当前 HEAD 未找到票面探针标识；`935a6d66cb` 已提交移除，不是本轮待恢复项目。本轮没有运行真实入口测试，不能据静态证据断言节点次数。 |
| 修复 6：暂存三处删除 | `git diff --cached --numstat` 无输出，**没有待恢复的暂存差异**。`935a6d66cb` 的提交记录显示 `mod.rs` 为 `0/5`、`precompiled.rs` 为 `0/74`，公开测试为 `19/42`。这是提交差异，不能用来断言原票所报 `-5/-74/-27` 的历史暂存状态。 |

```sh
R=v3/crates/routecodex-v3-runtime/src
G="$R/hub_v1/codecs/gemini/gemini_relay_runtime.rs"
git rev-parse HEAD origin/main
git merge-base --is-ancestor 935a6d66cb HEAD  # 退出 0
git show --numstat --oneline 935a6d66cb
git show --stat --oneline a088f72a95
git show --stat --oneline f154a0adbb
for ref in 935a6d66cb 514a1b4410 HEAD origin/main; do
  git show "$ref:$G" | nl -ba | sed -n '626,654p'
done
git diff HEAD -- "$G"
git diff --cached --numstat
git grep -n -F from_synthetic_single_frame 22e723e889 -- "$R"
git grep -n -E 'from_synthetic_single_frame|V3SyntheticSingleFrameReplay|FRAME_COMMITTED_CLIENT_RESPONSE_EXECUTIONS|single_frame_projection_runs_frame_node_exactly_once|v3_test_.*execution_count' HEAD -- v3/crates  # 退出 1：无匹配
git show "HEAD:$R/hub_v1/server_resp_outbound_06_client_frame.rs" | nl -ba | sed -n '18,43p'
git show "HEAD:$G" | nl -ba | sed -n '1403,1503p'
git grep -n -E 'with_budget|frame_projected_sse_attempt|request_execution_control.attempt_budget\(' origin/main -- "$R/hub_v1/skeleton/relay_runtime_core.rs"
```

交付边界：仅新增本文；未修改生产代码、测试、暂存区、Ticket 或 Bug 状态。

## 4. 创建者侧独立复核（2026-12-07T05:1xZ，未转述票面措辞）

复核命令与输出（全部自跑，非引用上文结论）：

| 核验项 | 自跑命令 | 输出 |
| --- | --- | --- |
| 交付物存在 | `ls -la docs/patrol/2026-12-07-tkt-user-0002-origin-anchor.md`；`wc -l` | 11117 字节；**104 行**（含结论段、原始派单逐条表、`22e723e889` 改动面、逐项对照表，以及本第 4 节复核记录）。注：本节落盘前的快照为 8853 字节 / 88 行 |
| 工作树洁净 | `git status --porcelain v3/` | 空 |
| HEAD 基线 | `git rev-parse --short HEAD` | `a088f72a95`，且 `git merge-base --is-ancestor a088f72a95 HEAD` 退出 0 |
| HEAD 分支侧 Builder+seal 确实在位 | `git show HEAD:v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs \| nl -ba \| sed -n '630,655p'` | 636–639 调共享入口 `execute_v3_operation_runner_response_frame_committed_client_sse` 并用 `encode_sse_data` 产帧；640–650 `with_budget(V3AttemptBudget::process_default())` → `push` → `mark_last_frame_as_terminal` → `seal_after_validated_terminal`，逐级 `map_err`；签名仍为 `Result<(Value, V3ResponsesRelayClientStream), String>` |
| synthetic 构造器已不在跟踪源码 | `git grep -n -F from_synthetic_single_frame HEAD -- v3/crates` | 无匹配（与第 3 节「修复 4」一致） |
| 远端主支没有退回 synthetic，而是把封口上移到 Relay 骨架 | `git ls-remote origin refs/heads/main`；`git grep -n -E 'with_budget\|seal_after_validated_terminal\|mark_last_frame_as_terminal' origin/main -- .../hub_v1/skeleton/relay_runtime_core.rs` | `origin/main=a2f008b500`；骨架命中 `relay_runtime_core.rs:72,2586,2604`，即完整 attempt 预算与封口归 Relay 骨架 |
| 本地相对远端 | `git rev-list --count origin/main..HEAD` | 16（本地分支领先，非落后） |

复核结论：**与本票结论一致，通过验收。** 关键分界是「HEAD（分支侧，`a088f72a95`）」与「`origin/main`（`a2f008b500`）」两棵树语义不同：前者保留 Gemini 闭包内 Builder+seal，后者已把预算与封口上移 Relay 骨架。两条都不是退回 synthetic 路径，因此「票面要求在 HEAD 恢复 Builder+seal」在当前 HEAD 是空操作、在现主干则是有害操作（会 reintroduce 已被 `f154a0adbb` 修复的问题）。用户票 0007 不属本票范围，本文未引用其结论。