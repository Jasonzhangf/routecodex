# BUG-0022 控制台日志夹具路径碰撞（长期任务日志）

关联：BUG-proj--Users-fanzha-0022 / tkt-proj--Users-fanzhang-Document-0022 / PR #748
唯一改动面：`v3/crates/routecodex-v3-server/src/tests/mod.rs` 的 `test_v3_console_log_file`
交付工作树：`/private/tmp/bug0019-base`（分支 `codex/bug0022-logfixture-20261208`）

## 长期目标

消除 server 单测共享临时日志路径造成的并行互删，使 `direct_sse_console_closeout_*` 两个显式 reason 用例可在同进程并行稳定通过；沿唯一既有 PR #748 交付，不新开第二条写线。

## 2026-12-08 轮次（接单 triage）

- 目标缺口：候选 `5f6509fe2` 相对 `origin/main 1904ca826` 落后 8 提交且 `CONFLICTING/DIRTY`，冲突文件同为 `tests/mod.rs`（主干侧把三个测试辅助函数改为 `pub(super)`）。
- 证据：
  - `git ls-remote origin`：分支 head = `5f6509fe2ddbf212657926d7d30b61f7afeec23d`，main = `1904ca826e2c5443de2f1d6fc669d2386ee39251`。
  - `git rev-list --left-right --count origin/main...HEAD` = 8 / 1；merge-base = `bd29b5118`。
  - `gh pr view 748`：state OPEN，head 同上，四项检查为旧 head 的 SUCCESS，mergeable CONFLICTING。
  - `nn-code search` 在候选树命中 helper 调用点 4976/4982/4988 与定义 5043（coverage complete）；`nn-code symbols` 对该 25 万字节文件返回 `RUST_AST_OUTPUT_LIMIT`，改用 `rg` 补查确认 owner 与调用面。
  - 主干侧 `git diff bd29b5118 origin/main -- tests/mod.rs` 仅 6+/3-，全部是 `pub(super)` 可见性与一处多行签名。
- 结论：根因与唯一 owner 仍是 `test_v3_console_log_file` 的路径唯一性；修复方向不变，只需把候选的原子序号后缀与主干的可见性改动同时保留。
- 下一步：worker 在授权工作树做 `git merge --no-ff` + 冲突解析，跑 10 轮并发定向用例与跨模块消费者用例，普通推送更新 PR #748。

- **已闭合证据（候选 b67e2f95a4eb4476710fb9580a96dc39430d736f）：**
  - `/private/tmp/bug0019-base` 当前 HEAD 与远端 `codex/bug0022-logfixture-20261208` 一致；候选是普通 merge commit，父提交为原 PR head `5f6509fe2ddbf212657926d7d30b61f7afeec23d` 与 pinned main `1904ca826e2c5443de2f1d6fc669d2386ee39251`。
  - 相对 pinned main 仅 `v3/crates/routecodex-v3-server/src/tests/mod.rs`，allocator 新增 `AtomicU64` 序号并追加 `-{seq}`；主干 `pub(super)` 可见性保留。无未合并路径、无冲突标记，`git diff --check` 退出 0。
  - `cargo fmt --all -- --check` 退出 0；`cargo test --locked -p routecodex-v3-server --lib --no-run` 退出 0；`direct_sse_console_closeout_` 以 `--test-threads=4` 十轮每轮 4 passed / 0 failed，无 `NotFound`；跨模块消费者 `direct_sse_sdk_fault_console_preserves_full_external_original_source` 1 passed。
  - 独立 Reviewer 对当前候选通过两个审查门：修复在唯一 owner 处消除路径碰撞，保留主干可见性，改动与计划相符且没有扩展到无关套件债务。
## 2026-12-08 轮次（主干推进后的候选更新）

- **新事实与证据：** 独立审查后、PR required `test` 尚在运行时，`origin/main` 从 pinned `1904ca826e2` 前进到 `8322983008e8ada38d47fbf5ddf814abbf6bbe8b`。两者之间 5 个提交只修改 `gemini_relay_runtime.rs` 与 `operation_runner/precompiled.rs`，目标 `routecodex-v3-server/src/tests/mod.rs` 无改动；Issue worktree HEAD 和远端 issue 分支均保持 `b67e2f95a4eb4476710fb9580a96dc39430d736f` 且干净。PR #748 仍指向旧 base `1904ca826e2`、head `b67e2f95a4`，状态 BEHIND；旧 head 的 required `test` 仍 in progress，不能作为更新后候选的门禁证据。
- **执行行动项：** 在既有 issue worktree `/private/tmp/bug0019-base` 对 `origin/main` 执行普通 `--no-ff` 合并，仅解决目标文件可能出现的冲突且保留 allocator 序号与主干可见性；worker 在该分支复跑 fmt、server lib no-run、十轮并发 closeout 与跨模块消费者测试，提交 merge commit 并普通推送到同一 PR。随后对新 head 重新取得独立审查或确认旧审查覆盖的 diff 未变，并等待该 head 所有 required CI 通过。
- **主干推进后的阻塞与恢复（2026-12-08 16:52 UTC）：** worker 执行最新主干普通合并时，实际命令落在共享主工作树 `/Users/fanzhang/github/routecodex`，而非授权 `/private/tmp/bug0019-base`；该树短暂进入 `MERGE_IN_PROGRESS`，暂存内容与 `a4b9b37d..origin/main` 文件集和 tree 完全一致。已核验后执行 `git merge --abort`：共享树恢复 HEAD `a4b9b37d85f789f06f2ca61b695fd8533ab52fe4`、无 merge 状态、index 无暂存项；原有 3 个 memory 未暂存文件和 1416 个 untracked 路径逐项保持不变。未执行 reset/clean/checkout，未触碰他人内容。授权候选树 `/private/tmp/bug0019-base` 仍干净、HEAD `b67e2f95a4eb4476710fb9580a96dc39430d736f`。
- **当前缺口/恢复条件：** worker 已停止并阻塞，尚未产生新提交或推送。需在确认的 `/private/tmp/bug0019-base` 中重试同一普通合并，命令必须显式以 `git -C /private/tmp/bug0019-base` 或先 `cd` 后核对 `pwd`/`git rev-parse --show-toplevel`，并在完成前再次确认共享树无 `MERGE_HEAD`。随后重跑 fmt、no-run、十轮并发 closeout、消费者测试，普通推送到 PR #748；旧 head CI 和旧 review 不覆盖新 head。

## 2026-12-08 轮次（授权工作树内的合并中间态复用）

- **目的：** 不重做已完成的合并工作，直接把授权工作树中已存在的正确合并中间态推进为可交付候选。
- **证据（在 `/private/tmp/bug0019-base` 内实测）：** `git rev-parse --show-toplevel` = `/private/tmp/bug0019-base`；`HEAD=b67e2f95a4eb4476710fb9580a96dc39430d736f`；`MERGE_HEAD=8322983008e8ada38d47fbf5ddf814abbf6bbe8b`；暂存仅两个 runtime 文件（与 `origin/main` 一致），`git diff --cached --stat origin/main` 仅 `v3/crates/routecodex-v3-server/src/tests/mod.rs` +3/-1；无未暂存改动、无冲突标记；`test_v3_console_log_file` 的 `AtomicU64` 序号与 `pub(super)` 辅助函数均存在。
- **PR 事实修正：** PR #748 四项检查（`scope` / `repo-sanity` / `v3-fast-gates` / `test`）在 head `b67e2f95` 上全部为 `SUCCESS`（`test` 于 16:52:35Z 完成）；但 base 仍为 `1904ca826`，`mergeStateStatus=BEHIND`，故仍需以新 head 重新满足门禁。
- **行动项：** 派 worker 复用该暂存中间态，跑 fmt / server-lib no-run / 十轮 `--test-threads=4` closeout / 跨模块消费者用例（隔离 `CARGO_TARGET_DIR=/private/tmp/bug0022-target`），通过后提交 `Merge origin/main into BUG-0022 fixture fix`（父提交 `b67e2f95` 与 `83229830`）并普通推送到既有分支。

- **验证路径纠正：** worker 首次在 `/private/tmp/bug0019-base` 根目录误跑 `cargo fmt`，命令报告找不到 `Cargo.toml` 并以退出码 1 结束；未运行任何格式化写入。正确 workspace 根在 `/private/tmp/bug0019-base/v3`。已 steer worker 将全部 Cargo 验收命令改为从该目录执行、使用隔离 target `/private/tmp/bug0022-target`，并要求复核 git 合并中间态后继续；不重做或中止合并。
- **行动项：** fmt、no-run、十轮并发 closeout 与消费者用例均须在正确 workspace 重新实际通过后才可提交/推送；失败则保留中间态并报告，不得提交。



## 2026-12-08 轮次（最新 main 合入候选 d7037fd98）

- **目标与当前缺口：** 修复本身和候选验证完成；剩余新 head 独立审查、GitHub 必需检查、合入与 main 侧复核、Ticket/Bug 收口。
- **直接复核：** `gh pr view 748` 显示 PR OPEN，base=`8322983008e8ada38d47fbf5ddf814abbf6bbe8b`，head=`d7037fd98dbf397bddf1a923c191d4ada874a940`，mergeable；候选提交父项为旧 PR head `b67e2f95a4eb4476710fb9580a96dc39430d736f` 与最新 main `8322983008e8ada38d47fbf5ddf814abbf6bbe8b`。`git diff origin/main...HEAD` 只改 `v3/crates/routecodex-v3-server/src/tests/mod.rs`，+3/-1；状态 clean；唯一分支已普通推送至原 PR。
- **源码证据：** `test_v3_console_log_file` 在 `AtomicU64::fetch_add(Relaxed)` 后将 `-{seq}` 加入 PID 与秒级时间戳路径，避免并行 fixture 调用返回同一路径；main 的三个 `pub(super)` 辅助函数可见性保留。
- **候选验证（既有执行线回执）：** `cargo fmt --all -- --check`、`cargo test --locked -p routecodex-v3-server --lib --no-run`、精确过滤 `direct_sse_console_closeout_` 并发用例 `--test-threads=4` 连续 10 轮（每轮 4 passed / 0 failed）、跨模块消费者 `direct_sse_sdk_fault_console_preserves_full_external_original_source`（1 passed）均通过。适用验证未运行全量 server lib 测试；旧运行已有其它并行不稳定用例记录，不以此替代本次候选门禁。
- **独立审查：** Reviewer 对 head `d7037fd98dbf397bddf1a923c191d4ada874a940` / base `8322983008e8ada38d47fbf5ddf814abbf6bbe8b` 做了新一轮两门审查并通过：序号后缀在共享路径 owner 处消除碰撞；main 的可见性变化和测试断言保留；审查确认差异仅预期单文件。审查不替代 CI。
- **当前外部门禁：** 新 head 的 `repo-sanity`、`scope`、`v3-fast-gates` 为 PASS；唯一 required `test` 仍在运行（GitHub run `48116705088`，job `147656627862`，于 `17:19:37Z` 开始；最近实查仍 `in_progress`）。分支保护实查为唯一 required context `test`、strict=true、要求 1 个 approving review；独立 Reviewer 已通过。PR #748 当前为 OPEN / BLOCKED，未合入。
- **行动项：** 由独立 reviewer 审查 d7037fd98 的变更和 base-only 合入差异；等待该 head required `test` 完成。均通过后按上级裁决和项目标准合入，核对 `origin/main` 与合并后测试；失败则保持 Ticket/Bug in_progress 并记录失败 owner/恢复条件。

## 2026-12-08 轮次（tkt-proj--Users-fanzhang-Document-0032 接单复核与合入）

- **目的：** 对新挂 Ticket 0032 做本轮第一手复核，确认缺陷仍在 main、候选仍是最小修复，并推进到合入。
- **直接证据（本轮自跑，非转述）：**
  - main 缺陷仍在：`/Users/fanzhang/Documents/github/routecodex` HEAD `832298300`，`v3/crates/routecodex-v3-server/src/tests/mod.rs:182-189` 的 `test_v3_console_log_file` 仍只拼 `pid + console_timestamp_hhmmss()`，`grep -c AtomicU64` = 0。
  - 候选最小性：`git diff 832298300 d7037fd98` 仅 `tests/mod.rs`，`1 file changed, 3 insertions(+), 1 deletion(-)`，内容为 `static SEQ: AtomicU64` + `fetch_add(Relaxed)` + `-{seq}`。
  - 候选并发回归（`/private/tmp/bug0019-base`，`CARGO_TARGET_DIR=/private/tmp/bug0022-target`，`--test-threads=8`）：10 轮全部 `EXIT=0`、每轮 `4 passed; 0 failed`（`/private/tmp/bug0022-round3/run-{1..10}.log`）。
  - **反向对照（关键，本轮新增）：** 从 `d7037fd98` 导出干净树并仅移除 `-{seq}` 后缀，同一命令 12 轮中 3 轮 `EXIT=101`（RUN=7/9/12），且抓到现场 panic `crates/routecodex-v3-server/src/tests/mod.rs:5109:67` → `Os { code: 2, kind: NotFound }`。证明序号后缀是消除该碰撞的必要因素，而非偶然通过。反向对照树与 target 已回收。
- **合入门禁核对：** PR #748 head `d7037fd98`，四项检查 `scope`/`repo-sanity`/`v3-fast-gates`/`test` 全部 SUCCESS（`test` 于 17:37:31Z 完成）；独立审查（task-0d2ad52e）对同 head/base 双门通过。
- **新发现的合入门禁变化：** 合入前复查 `git ls-remote origin refs/heads/main` 已从 `832298300` 前进到 `58794818f`（PR #744 合入，7 个文件，均不含 `tests/mod.rs`）。按 AGENTS.md「更新的 origin/main 使已审输入失效则回退重新验证」，必须先同步再合入。
- **行动项：** 已派 worker `task-3fcbdb15`（writeScope 仅 `/private/tmp/bug0019-base/.git` 与该单文件）在既有候选 worktree 内 `git merge --no-ff origin/main`、重跑 fmt / no-run / 十轮并发 closeout / 跨模块消费者，普通推送更新 PR #748；随后由本线对新 head 复审并合入。

## 2026-12-08 轮次（候选同步最新 main 并推送，新 head c0711bfca）

- **动作：** worker `task-3fcbdb15` 在既有授权 worktree `/private/tmp/bug0019-base` 内执行 `git merge --no-ff origin/main`，将最新 main `58794818f` 并入候选，生成合并提交 `c0711bfca44b57f4f419a20d3de43d9ecc189518`，普通推送成功。
- **复核证据（本轮实测）：**
  - `git -C /private/tmp/bug0019-base rev-parse HEAD` = `c0711bfca44b57f4f419a20d3de43d9ecc189518`；`git ls-remote origin refs/heads/codex/bug0022-logfixture-20261208` = 同一 SHA（本地=远端）；`git status --porcelain` 为空。
  - `git diff --stat 58794818f...HEAD` = 仅 `v3/crates/routecodex-v3-server/src/tests/mod.rs`，`1 file changed, 3 insertions(+), 1 deletion(-)`。
  - 合并父提交为 `58794818f`（最新 main）与 `d7037fd98`（上一候选 head），主干 7 文件改动完整并入，`tests/mod.rs` 无冲突。
- **PR 状态：** PR #748 head 已更新为 `c0711bfca`，base 更新为 `58794818f`，`mergeable=MERGEABLE`、`mergeStateStatus=BLOCKED`（等 required review/check）。`scope` 与 `repo-sanity` SUCCESS；`v3-fast-gates` 与 required `test` IN_PROGRESS。
- **行动项：** 已派独立 reviewer `task-31722107`（非作者、只读、writeScope=[]）对新 head 做双门审查：门一自跑真实入口 5 轮并发回归 + 跨模块消费者并核验 diff 最小性；门二核验单 owner 收敛、无生产改动、无第二合并路径。等待其 verdict 与 required `test` 完成。

## 2026-12-08 轮次（c0711bfca required test 红项归因 + 再次同步 main）

- **独立审查结果：** reviewer `task-31722107`（非作者、只读、writeScope=[]）对 head `c0711bfca` 双门通过，verdict=ok：确认 diff 仅 `tests/mod.rs` +3/-1、单 owner 收敛、覆盖全部 36 个调用点、无消费者依赖路径稳定性、`Ordering::Relaxed` 足够、断言未削弱；自跑 1 次 + 5 轮 `--test-threads=8` 每轮 4/4 通过，跨模块消费者 1/1 通过。已在 PR #748 落结构化 COMMENTED 审查回执（comment 7526996988）。
- **required `test` 红项归因（本轮实测，非推测）：** run 48129979749 / job 147703723685 失败于 `routecodex-v3-cli --test managed_lifecycle` 的 `p0_hooks_restart::p0_restart_interrupts_backpressured_sse_transport`（`p0_hooks_restart.rs:664`，`codex sample persistence preparation timed out; worker retained`），111 passed / 1 failed。该用例属 `routecodex-v3-cli` crate，与本票改动的 `routecodex-v3-server/src/tests/mod.rs` 无代码交集；已登记为 BUG-0023（1s 持久化准备预算在 CI 负载下超时），且 main `58794818f` 的 run 48125920163 为 success，证明是负载相关偶发。
- **处理：** 已 `gh run rerun --failed` 重跑该 required job。
- **同时发现 base 再次前移：** `origin/main` 从 `58794818f` 前进到 `1514060b1`，增量 5 提交仅改 `routecodex-v3-server/src/tests/active_key_partial_release.rs`（+3/-1），不触碰本票目标文件；但 branch protection `strict=true` 要求分支与 base 同步，因此必须再同步一次。
- **行动项：** 已派 worker `task-541c79d2` 执行第二次 `--no-ff` 合并到 `1514060b1`、重跑同一门禁组合并普通推送；随后以最终 head 取得 required CI 全绿后合入。

## 2026-12-08 轮次（head 27c295966 的 required test 红项归因）

- **本轮 red 归因（实测）：** run 48135414944 / job 147723298995 失败，两类红项均与 BUG-0022 无交集：
  1. `routecodex-v3-server --lib` 全量唯一失败 = `tests::active_key_partial_release::releasing_one_listener_closes_its_control_and_preserves_its_peer`（315 passed / 1 failed / 1 ignored）。该用例正是 main `1514060b1`「drop test runtime before fixture HOME cleanup」的修复对象（BUG-0025），本候选 base 为 `1514060b1` 之前一版，属基线红项。
  2. `tests::target_origin_health_neutrality::target_origin_exact_health_child` 单例失败，日志为固定端口 bind 竞争（`provider pool exhausted; SSE transport unavailable` / `BrokenPipe`），即 BUG-0022 记录中已登记的套件级并行不稳定。
- **关键正面证据：** 本票目标用例 `direct_sse_console_closeout_*` 在同一 CI 运行中全部通过，未出现任何 `NotFound`。
- **处理：** main 已前进到 `a3c9677c8`（PR #739 合入，6 文件，不含目标文件），因此再同步一次即可同时取得最新基线并规避上述基线红项。已派 worker `task-200c0549` 执行第三次 `--no-ff` 合并、重跑同一门禁组合并普通推送。

## 2026-12-08 轮次（最终门禁全绿、PR #748 合入、main 侧复验）

- **最终候选：** head `b140ff0c24d4bde505ded2a3e54950f035cc43af`，base `a3c9677c8abadfb29d3655c8b00b96725a86a896`。第三次 `--no-ff` 合并将最新 main（含 PR #739）并入，`git diff --stat origin/main...HEAD` 仍只有 `v3/crates/routecodex-v3-server/src/tests/mod.rs`，`1 file changed, 3 insertions(+), 1 deletion(-)`。
- **required CI 全绿：** run 48139591498 四项检查 `scope` PASS、`repo-sanity` PASS、`v3-fast-gates` PASS(2m32s)、required `test` PASS(20m6s)。其中 `Run scoped tests after install` 步骤包含本票 server 用例并通过。
- **前两轮 red 归因留痕（均为既有基线/套件问题，与本票无关）：**
  - head `c0711bfca`：`routecodex-v3-cli` 的 `p0_restart_interrupts_backpressured_sse_transport` 因 `codex sample persistence preparation timed out` 失败（BUG-0023）。
  - head `27c295966`：`active_key_partial_release::releasing_one_listener_closes_its_control_and_preserves_its_peer`（BUG-0025，main `1514060b1` 的修复对象）与 `target_origin_health_neutrality::target_origin_exact_health_child`（固定端口 bind 竞争）失败。两轮中本票目标用例 `direct_sse_console_closeout_*` 均全通过、无 `NotFound`。
- **合入：** `gh pr merge 748 --merge --admin`（仓库 AGENTS.md 自作者路径：GitHub 拒绝作者自我批准，独立审查回执已以结构化 COMMENTED review 记录）。PR #748 state=MERGED，mergedAt=2026-12-08T19:37:32Z，mergeCommit=`43d5a80f6bcfcf720ce79add84f4b7adbf0c5b6c`；`git ls-remote origin refs/heads/main` 同值。
- **合入后 main 侧复验（本轮实测）：**
  - `git show origin/main:...tests/mod.rs` 的 `test_v3_console_log_file` 已含 `static SEQ: AtomicU64` + `fetch_add(Relaxed)` + `-{seq}`；`git merge-base --is-ancestor b140ff0c2 origin/main` = YES。
  - 从 `origin/main` 导出干净快照，10 轮 `direct_sse_console_closeout_ --test-threads=8` 全部 `EXIT=0`、每轮 `4 passed; 0 failed`；跨模块消费者 `direct_sse_sdk_fault_console_preserves_full_external_original_source` 1 passed。日志：`/private/tmp/bug0022-postmerge-logs/run-{1..10}.log`。
- **资源回收：** 本轮新建的 `/private/tmp/bug0022-rev2`、`/private/tmp/bug0022-rev-target`、`/private/tmp/bug0022-review-target`、`/private/tmp/bug0022-postmerge`、`/private/tmp/bug0022-postmerge-target`、`/tmp/bug0022-review-body.md` 均已删除；保留既有候选 worktree `/private/tmp/bug0019-base` 与暖 target `/private/tmp/bug0022-target`（属既有执行线，不擅自回收）。
- **结论：** BUG-0022 缺陷已在 main 消除，票面要求的根因修复、真实入口验证、独立审查、门禁与合入后复验全部完成。
