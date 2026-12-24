# 交付、Review 与合并生命周期

本页是 [AGENTS.md](../../AGENTS.md) 的详细交付合同拆页。`rcc-dev-skills` 负责缺陷流程的命令和路由；本页固定责任边界、终态和 PR 合并路径。

## Evidence Boundary

Report source, test, build, install, restart, health, same-entry replay, review, merge, and remote receipt separately. Never infer a later level from an earlier one.

## Standard Defect Delivery Flow

`rcc-dev-skills` owns the V3 defect procedure; see
`.agents/skills/rcc-dev-skills/references/60-defect-lifecycle.md` for its
issue, sample-audit, and resource-close DAGs. AppSDK's installed
`appsdk-project-governance` Skill owns minimal governance verification (`appsdk verify .`).
This section fixes the project contract and terminal conditions; it does not define a second command flow.

Every execution-bound local defect, including one found in post-restart Codex
samples, must be deduplicated or recorded in the project bug tracker and carry
its authoritative issue ID to a solution receipt. Every repeated regression
requires a regression test in the mapped required gate. Each issue runs in its
own Git worktree and branch from the latest `origin/main`; create it only when
the resulting project total is at most 20. Reuse requires explicit owner
handoff and confirmation that the workline is idle with no undelivered content;
a clean state alone is not a separate admission gate. Do not reproduce or fix
separate issues in one shared branch.
Classify provider sample errors from their typed cause and a probe bound to the same provider,
interface, auth-key identity, and model. A later probe success is an independent
attempt, not proof that an earlier payload failure was local. Confirmed local
failures and unresolved causes keep the sample gate open. Confirmed upstream
capacity failures or transport failures may be recorded as upstream exceptions;
they are not passing payloads or local fixes. The sole classification procedure
and retention limits are in
`.agents/skills/rcc-dev-skills/references/60-defect-lifecycle.md`.

Do not start issue work until canonical AppSDK intake/dedup returns the bug ID.
If intake is unavailable, report the blocker and recovery condition before
opening a task branch/workspace; never substitute a local tracker or fabricated ID. The
issue owner carries the issue through its gates and cleanup, independent
reviewers own their review verdicts, the authorized delivery owner handles
merge/push, and the master owns the separate residual-resource inventory.

Each issue run has one entry and one disposition exit:

```text
bug intake/dedup -> issue-owned Git worktree and branch from latest `origin/main`
   (create only if the resulting project total is at most 20; reuse only after
   explicit owner handoff and confirmed idle with no undelivered content)
-> reproduce + bind feature DAG/maps, first divergence, unique owner, and regression evidence
-> minimal owner-scoped fix -> fetch/combine latest origin/main
-> mapped tests/build + author debug + real-entry E2E or scoped consumer verification
-> when runtime-impacting: install/restart candidate, check health/replay, audit Codex samples
-> independent overall architecture review under the global host contract -> candidate commit
-> applicable PR CI PASS -> recheck origin/main -> merge validated candidate into clean main -> push
-> remote receipt
-> post-merge verification: runtime path rebuild/install/restart -> health -> real-entry replay -> sample audit; otherwise scoped consumer check
-> issue-owner cleanup of its task branch/workspace and temporary resources
-> one bug disposition receipt: solved or open
```

The global host orchestrator owns delivery order and independent review roles.
Author verification and applicable candidate runtime acceptance precede the
independent overall review; review and applicable CI must pass before integration.
Fix blocking findings in their owner and revalidate the affected behavior.
Required repository checks and Git protection remain enforced.

## Unified PR Review and Merge Path

Every candidate change follows one review-then-merge carrier. Do not merge a
candidate into a protected `main`/`master` directly, and do not run a private
merge path beside the PR.

- After the owner finishes the scoped fix, author tests, and any applicable
  runtime acceptance, an independent overall review covers the actual diff under
  the global host contract. The independent review must pass before the
  candidate enters the merge carrier.
- Once independent review passes, push the issue-owned branch and open one pull
  request against the latest `origin/main`. The PR is the single review and
  merge carrier: it carries the diff, the independent-review receipt, and the
  applicable CI checks together.
- The PR merge gate is: applicable CI PASS (including the repository's required
  checks), independent review PASS, and a recheck that `origin/main` has not
  invalidated the reviewed inputs. Only then merge the validated candidate into
  a clean `main` and push, or let the repository's merge automation do so.
- A red required check, a review finding, or a newer `origin/main` that changes
  the reviewed behavior sends the candidate back to its owner for a scoped fix
  and a fresh review of the affected behavior; it never merges as-is.
- `git push` to a protected ref and direct commits on `main`/`master` stay
  blocked by `.githooks`. Master owns consolidating such contract/metadata edits
  on the main workline into a future commit and PR; they remain unstaged until
  then and never bypass the PR carrier.

Self-authored variant: GitHub rejects a self-approval on the author's own pull
request with HTTP 422, while branch protection still requires at least one
approving review that cannot be auto-satisfied. Record a structured
COMMENTED review on the PR (per-item findings, CI check verdicts, local test
results) so the independent-review receipt stays auditable, state the
self-authored path in the PR description or the merge commit message, then
merge with `gh pr merge --admin` under owner admin permission. Do not use this
path to skip the review itself: when required checks are red, review evidence is
missing, or a newer `origin/main` invalidates the reviewed inputs, return the
candidate to its owner for a scoped fix and a fresh review instead of an admin
merge.

Before merge, a newer `origin/main` or any candidate change invalidates only
evidence whose bound inputs changed. Record the new candidate under the same
bug ID and rerun affected gates and E2E. The independent review covers the
tested changes; do not reuse results for changed behavior. Before external
release preparation, do not compute or compare SHA/checksums, freeze snapshots,
bind candidate identities, reconstruct patches, or add packaging checks. Use
necessary diffs, actual behavior results and ordinary Git receipts. Release
checks cover actual distribution needs only.

`solved` requires every applicable test/build/E2E and runtime gate, an effective
independent architecture review, merge and remote receipts,
post-merge replay and sample audit after any managed restart, and
verified removal of the issue owner's resources. The applicable gate set and
DoR/DoD dimensions follow [完成合同](05-foundation-contract.md); changes touching
failure paths or state mutations also require the error and idempotency
evidence from [错误与幂等合同](16-error-and-idempotency-contract.md). Post-merge verification uses
the real entrypoint for runtime changes and the scoped consumer for non-runtime
changes; sample audit covers every managed restart in the issue run. Any failed
or unavailable gate, resource-cleanup failure, review finding,
unresolved/local regression sample, merge/push failure, or
cancellation reaches the same `open` disposition with cause, owner, recovery
condition, and retained-resource state. Keep an active or blocked task branch/workspace; do
not clean resources still needed for recovery. A candidate commit, review,
artifact, restart, or health result alone never proves the bug solved.

## Residual-Resource Inventory

The master has a separate residual-resource DAG at scheduling close:

```text
inventory remaining Git worktrees, LayerFS task branches/workspaces, tmp/logs/forwards/processes
-> bind each to owner, active/stale status, and evidence
-> coordinate the owner's authorized terminal disposition
-> remove only resources proven stale and authorized for cleanup
-> verify absence; retain unknown/active resources as open items
-> one residual-resource inventory receipt
```

The master owns the inventory and its receipt; resource owners perform cleanup
within their ownership. Never delete an unknown, active, shared, or other-owner
resource by assumption. No applicable node may be skipped or inferred from an
earlier node.