# RouteCodex V3 Contract

## Highest Priority: Transparent Proxy

- RouteCodex is a transparent proxy. Its primary product goal is to increase the success rate of forwarding real client requests and returning real provider responses. For any parseable request or response, local validation must not impose narrower rules than the actual target protocol and reject traffic that the provider or client can handle.
- Preserve request, response, tool name, arguments, call ID, history, and matched tool result across the complete round trip. An invalid tool call returned by a model and the client's corresponding error result remain paired and are forwarded into the next turn so the model can correct itself; they are not grounds for a proxy-generated 502.
- Validation may diagnose and classify, but it must not become an extra admission boundary for otherwise forwardable business payload. Unrepresentable protocol data and genuine failures remain truthful in internal typed error resources and diagnostic evidence. The current provider-error terminal rule is declared in `.appsdk/requirements.json` under `routecodex-client-provider-error-decoupling` v10. No invented rejection, silent truncation, or success-wrapped error is permitted.

## Provider HTTP Errors and Provider Business Responses Are Different

- **Provider HTTP error response:** Keep its actual status, headers, body and cause in the typed Error chain. A failed business attempt excludes that Provider ID, including all its keys, models and interfaces, for the current request. Follow the declared classification pool, default pool and eligible cooldown candidates for other Providers. When the last eligible Provider fails, project a qualifying `V3ExternalHttpWitness` via `V3ProviderTerminalDisposition::ProjectExternalHttp(witness)` before client business commit. Otherwise terminate transport detectably. The single or final eligible Provider failure remains health-neutral. Account rotation and active-key queue transitions choose accounts for independent requests.
- **Provider correct/business response:** once a Provider has returned a response as model/business content, RouteCodex is not a semantic judge. Do not reject, suppress, or reinterpret that response because model arguments or tool parameters are invalid. Preserve the content and return it to the client as faithfully as the client protocol allows, so the client can report the issue and the model can correct it in a later turn.
- These rules are not in conflict: the first concerns Provider HTTP/error-channel responses; the second concerns business/model content returned by a Provider. Never classify model-generated invalid arguments as a Provider HTTP error, Provider health failure, or reason to switch Providers.
- Compatibility projection may perform only the transformations required by the target protocol. An allowlist/denylist field-selection mechanism does its declared mechanical job and makes no judgment: it does not judge model meaning, validate business correctness, classify errors, or decide whether a response is acceptable. If a target field is string-valued and the Provider returned a structured value, serialize that complete value faithfully. Do not turn a schema/parser preference mismatch into a locally generated `502 network_error` or a closed stream when the content can be represented.
- The protocol terminal `content_filter` is the Provider's own content filter reporting that it filtered the response. It is a legal Provider terminal, not a Provider failure: forward it (`status=incomplete` with `incomplete_details.reason=content_filter`; OpenAI Chat `finish_reason=content_filter`).
- Internal routing, cooldown, retry, and transport diagnostics stay in typed control/error resources. They must not rewrite, suppress, or fabricate business response semantics.
- Request failures and local response-processing failures enter the same typed Error chain. Preserve the request source, internal response 599, and actual upstream status separately. After all declared filtering and tool harvesting, a complete attempt without visible body, a complete tool call, refusal, content_filter or another independent business result becomes internal 502 and follows declared retry/reselection. Preserve reasoning alongside deliverable results; reasoning alone, pre-filter content and a normal terminal do not authorize success. Recognized tool-call leakage that cannot be completely harvested also fails the whole attempt through internal 502; representable model-generated invalid arguments remain business content. Whitespace, invisible characters and recognized protocol-only residue cannot fabricate a visible result; do not judge ordinary prose by meaning. Exhaustion terminates only the request transport detectably, without client error numbers, error payloads or a normal empty completion.
- Public-entry regression tests must prove that non-final Provider HTTP errors stay internal while another Provider is eligible. On exhaustion, verify projection of the last qualifying complete HTTP witness and detectable transport termination for local, truncated, or transport failures. Verify that successful model content with invalid tool arguments reaches the client and remains paired with its correction in the next turn.

## Mandatory: Runtime Lifecycle — Only `rcc restart`, Never stop/start

- **禁止把 `rcc stop` + `rcc start`（或 `rcc start --restart`）当作重启手段。** 需要让新构建生效时，只调用一次 `rcc restart`（或 `rcc restart --port <locator-port>`），由**原进程/原 supervisor 在原 session 内**重新拉起 server child。
- 正式 `rccv3 restart`（含兼容入口 `rcc restart`）无需另行人类授权。每次加载新构建只执行一次正式 restart；失败后先查明原因，不盲目重复。禁止自行 spawn `start --restart` 接管。
- `rccv3 stop`、`rccv3 start`（含所有参数及兼容入口）仍须人类明确批准；不得用 stop+start 代替 restart。
- 4444/7777 承载用户与其他 agent 的实时流量。restart 前必须说明预计中断；stop/start 前必须说明中断并取得批准。禁止 `pkill`、`killall`、`kill $(...)`。
- 依据：`docs/loops/runtime-lifecycle/gate-matrix.md`（Blackbox 层）与 `docs/design/server-runtime-lifecycle-ssot.md`（`rcc restart` 第 6、9、10 条）。
- 反例（2026-10-04）：用 stop+start 代替 `rcc restart`，导致 4444 中断并触发 supervisor 二次拉起，用户明确抗议。禁止重犯。

## Project Truth

- RouteCodex V3 is the only active production implementation.
- RouteCodex V4 is a refactor of V3 and is not connected to the production baseline.
- RouteCodex V2 is retired completely. Do not retain or restore a V2 runtime, V2 config reader, V2 migration path, or V2 backup.
- Runtime, routing, protocol projection, provider execution, lifecycle, and CLI live in the `v3/` Rust workspace.
- Installed command: `rccv3`. Default V3 authoring file and active local 4444 route config: `~/.rcc/config.toml`; verify with `rccv3 config check -c ~/.rcc/config.toml` and `rccv3 status -c ~/.rcc/config.toml`. Debug samples: `~/.rcc/codex-samples`; locate a failing request by endpoint, port and request ID before replay.
- `routecodex` and `rcc` are compatibility shims; do not create new runtime or config ownership under them.

## Semantic Invariants

- **Highest protocol priority: RouteCodex is a transparent proxy whose goal is to maximize successful pass-through.** Field and protocol-shape validation selects mappings and supplies diagnostics; it is never, by itself, a reason to reject a client request or provider response. Inbound conversion remains complete and lossless. An Outbound complete business field with no target allowlist mapping is warned, recorded as scoped local diagnostic evidence, omitted only from provider wire, and does not block the mapped remainder. Allowlist absence alone never causes provider reselection, a synthetic status, or request abort. A model-generated semantic/tool error and a provider response that is validly preservable must reach the client; they must not become a proxy-generated `502 network_error`. Malformed registered values, invalid pairings, control leaks, source-schema invalidity, capability failures, and genuinely unrepresentable boundaries remain explicit in their owning error path. Repair the responsible mapping; do not silently drop unmatched fields, change their meaning, or invent a fallback.
- General safety, ablation, rule precedence, and review policy inherit the global AGENTS.md. This section adds RouteCodex protocol and ownership constraints.
- The runtime is a fixed skeleton configured by typed declarations. Data-plane payloads and control-plane resources remain physically separate.
- Proxy behavior stays transparent: maximize cross-protocol compatibility and connectivity while preserving request, response, history, and observable protocol meaning. Extra semantic validation must not reject a passable request or intercept a compatible response.
- Every request enters as JSON. Inbound only performs lossless request/response normalization into Chat Process: it preserves every field, maps Chat semantics into the canonical Chat shape, and carries non-Chat semantics as extensions. Inbound never filters or rewrites payload meaning.
- Relay payload rewriting is owned only by request/response Chat Process. Direct payload rewriting is owned only by registered Direct hooks. No other stage rewrites payloads.
- Outbound projects canonical Chat plus extensions into the target standard protocol using the declared allowlist mechanically. A complete valid business field with no target allowlist mapping produces a warning and scoped local diagnostic evidence, then is omitted while the mapped remainder continues. Allowlist absence alone does not cause conversion failure, provider reselection, a synthetic status, or request abort. This rule does not cover malformed registered values, invalid pairings, control leaks, source-schema invalidity, capability failures, or unrepresentable protocol boundaries; each keeps its existing owner and outcome.
- Provider Compat performs only provider-private adjustments after standard outbound projection and before or after provider transport as declared. It is not a second Chat Process or a general Outbound implementation.
- Request-shape regressions require a real public-entry black-box test that asserts the selected provider accepts the first attempt, preserves tools and paired history, and completes actual client tool execution plus follow-up. A final client 200 after provider switching does not prove shape compatibility. Cover the failing combination of hosted declarations and tool history; a fixture that unconditionally returns 200 cannot lock this regression. Explicit gateway profiles and their required tests are bound in `docs/architecture/v3-verification-map.yml`.
- No guessed repair, fallback, downgrade, silent drop, hidden history rewrite, or success-wrapped error.
- Control state uses typed control resources or Error chain only. Business payload cannot carry or reconstruct it.
- Request, response, and error graphs remain separate.
- Internal request and response classifications remain in the typed Error chain, which owns Provider switching, health and exhaustion. The terminal disposition carries the last qualifying HTTP witness before business commit. Internal and transport failures use the transport termination disposition.
- SSE is the client communication boundary and is decoupled from Provider. The Server may establish the transport and send transport-only keepalives before the Runtime outcome. The Runtime privately buffers every Provider attempt and completes protocol validation, declared response governance and deliverable-result checks before projecting business frames. A failed attempt contributes no business frames to the client. Error records its typed cause and selects another declared eligible identity when available. A client receives the accepted attempt in protocol order, once. Complete tool items, protected business text, refusal, content_filter and associated reasoning retain their protocol semantics.
- Request admission imposes no queueing or blocking gates: remove business capacity leases, FIFO permits, capability admission, Deferred admission, and Server/session admission waits. An accepted parseable request immediately reaches declared routing and transport. The unified Virtual Router / Target selection table evaluates `in_flight < max_in_flight` (from `V3InFlightTracker` and `provider.concurrency.max_in_flight`) as a candidate-eligibility rule: when an identity reaches `max_in_flight`, subsequent requests immediately route to the next eligible candidate/tier without waiting, and the slot is released only when the in-flight response/stream guard drops. Only when all remaining candidates in the pool are unavailable and at least one candidate is `ConcurrencySaturated` does the request wait (bounded by `concurrency.acquire_timeout_ms` and the request residence deadline) for a `V3InFlightTracker` slot release before re-selecting; if the wait expires or no saturated candidate exists, the pool exhausts. Empty tiers and pools immediately continue to declared successors. Requests never wait for Provider cooldown, probes or recovery, and never enter Deferred admission. Remove artificial attempt ceilings and sleep-to-residence-deadline branches. Consecutive retryable errors within a request back off along the table-driven `2s -> 5s -> 9s` ladder (`CONSECUTIVE_ERROR_BACKOFF_TABLE` in `routecodex-v3-error::backoff_chip`) before retrying or switching to the next candidate, bounded by the request residence deadline. Real business success resets session error state. Other requests and sessions remain independent. Preserve actual transport timeouts, cancellation, byte-memory accounting and independently bounded explicit diagnostics. Request failures remain request-local.
- Repeated provider transport/runtime failures are not closed by `switch_provider` alone. The first confirmed repeat pattern must become a typed provider policy/config change that restricts the failed identity until its matching real recovery trial delivers a complete business success. The fix requires a regression test and live same-entry evidence.
- Remote provider first-byte wait is capped at 120 seconds: `sse_first_frame_timeout_ms` above 120000 is rejected at config compile. Only a provider declared `local = true` may exceed this cap. A remote candidate that produces no first frame within 120 seconds is a failed candidate; the request continues with the next tier or pool. `request_timeout_ms` independently bounds request setup and non-streaming HTTP bodies. Once an upstream SSE stream starts producing frames, use the rolling idle timeout and allow the stream to run past the request and residence deadlines.
- P0: Apply `routecodex-precool-observation-and-healthy-alternative` v8 in `.appsdk/requirements.json`. A failed attempt excludes the whole Provider ID for this request. Health belongs to the listener/provider/interface/model/key identity. The final or only eligible Provider failure creates no penalty or probe. Provider timeouts and transport failures switch directly without an hour-long health penalty.
- Count ordinary real HTTP 429 separately, measuring first-to-latest span. Reduce scheduling weight early (`score_milli` delta `<= -30`, success `+25`, clamped `[10, 150]`). At ten responses within 120 seconds inclusive, cool for 15 seconds and restore at expiry. At ten over 120 seconds keep routing. From eleven onwards, a span strictly over 120 seconds triggers one hour.
- Count consecutive real HTTP 403, confirmed unrecoverable authentication, permission, account and quota failures (including HTTP 401 and 402), and other recoverable HTTP errors (including 500, 502 and 503) in separate streaks with a unified 5-consecutive-error threshold. A different real HTTP error or matching complete business success breaks the active streak. The first time a key reaches 5 consecutive errors, it enters Stage 1 (30-minute timer-only cooldown, resetting the streak at expiry); hitting 5 consecutive errors again without an intervening matching business success escalates to Stage 2 (one-hour cooldown requiring an exclusive business recovery trial). Under the same `(listener, provider_id, interface_id, model_id)`, 11 distinct keys (> 10) entering cooldown consecutively with the same error signature (no intervening business success) trigger a Provider-level Stage 1 (30m) cooldown; after expiry, each exclusive business trial rotates through 1 untested fresh key (evicting the failed trial key to the tail of `account_rotation` when `active_size > 1`), clearing Provider correlation on success or escalating/renewing Provider-level Stage 2 (1h) on the same error without cooling the remaining standby keys.
- After a Stage-2 one-hour cooldown and recovery cadence, the next eligible real business attempt may exclusively own a trial. Only its complete Runtime success receipt atomically clears the matching episode. Failure retains it and defers the next trial. Cancellation only releases ownership. Stale receipts cannot mutate a newer episode. Other requests immediately continue to eligible successors. Automatic recovery sends no standalone requests. Explicit operator diagnostics only record observations and never change recovery timing or health.

## Runtime Ownership

- Explicit active-key scheduling is owned by Target, with listener-local custody supplied by Server and typed attempt outcomes supplied by Runtime/Error. The fourth consecutive dispatched delivery failure for a listener/group/pool/complete identity invalidates all matching session preferences and applies the configured hold or tail transition once. The streak survives request-local Provider exclusion. Accepted business success resets it. Client cancellation and pre-send local failures are neutral. Queue state is separate from Provider health. Details are in `docs/design/v3-active-key-selection.md` and `routecodex-active-key-queue` v3.

- Provider health has two states for each complete identity in a listener. An identity is routable or visible in that listener's cooldown pool. Trial-ready and in-flight recovery remain cooldown substates. A 15-second HTTP 429 cooldown restores routing at expiry. For a one-hour cooldown, the matching owned business trial restores normal routing and removes the entry atomically once its complete business result succeeds.

- Server: listener, HTTP/WebSocket framing, body limits, client disconnect.
- Runtime: complete request lifecycle, fixed skeleton/node/hook order, provider transport relay, and complete attempt buffering and validation before client projection.
- Inbound: lossless request/response normalization only; no filtering or payload rewriting.
- Chat Process: Relay-only payload rewriting, standard Chat semantic mapping, non-Chat extension governance, tool/history governance, and continuation restore/save boundaries.
- Outbound: canonical Chat and extension projection to the target standard protocol; declared allowlists/denylists select compatible mappings. A complete valid unmatched business field is warned, recorded as scoped local diagnostic evidence, and omitted without blocking the mapped remainder; allowlist absence alone does not reselect a provider, synthesize a status, or abort the request.
- Compat: provider-private protocol adjustments only.
- Virtual Router: classify and select one opaque route target.
- Target Interpreter: expand candidates and reselect only inside selected target.
- Provider: wire construction, auth, transport, and provider health mutation.
- SSE: own client-facing framing and project committed business payloads or a qualifying terminal HTTP witness using the client protocol. End an uncompletable transport detectably.
- Error: classify the source, plan recovery, decide exhaustion and publish the typed terminal disposition for the client protocol boundary.
- Debug: logs, snapshots, dry-run, replay; never business truth.
- Direct: default for a same-protocol target unless configuration explicitly selects Relay; all payload rewrites occur inside registered Direct hooks.
- Relay: selected for cross-protocol execution or by explicit configuration; all payload rewrites occur inside Chat Process.
- Direct still reaches Provider through the runtime provider transport relay. That transport relay is distinct from the Relay protocol-conversion execution mode.

## Architecture Truth

- DAGPipe 业务目标、逐模块接入状态与静态图治理入口：`docs/architecture/dagpipe/README.md`。先审业务图，再核对现有 map 和代码；未登记图不代表模块已接入。DAGPipe CLI 校验只证明静态拓扑，不能证明 Operator 编译或代理真实入口。
- Resource relations: `docs/architecture/v3-resource-operation-map.yml`.
- Feature owner and allowed/forbidden paths: `docs/architecture/v3-function-map.yml`.
- Request/response/error caller edges: `docs/architecture/v3-mainline-call-map.yml`.
- Required tests, gates, and runtime evidence: `docs/architecture/v3-verification-map.yml`.
- Human review surface: `docs/architecture/wiki/v3-mainline-caller-flow.md`.
- Maps, source anchors, generated review surfaces, and gates must agree. Unbound or ambiguous ownership blocks implementation.

## Git Protection

- `.githooks/pre-commit` rejects protected-branch commits; `.githooks/pre-push` rejects protected-ref pushes.
- Bootstrap with `npm run setup:git-main-protection`; verify minimal AppSDK layout with `appsdk verify .`.
- PASS proves Git protection only.

## Task Routing

Use `rcc-dev-skills` as the sole V3 development workflow; generic skills supply methods only. This contract describes V3; work under a separately governed subtree must load its scoped AGENTS.md and skill before applying V3 commands or gates.

| Need | Read |
| --- | --- |
| completion evidence | `docs/agent-routing/05-foundation-contract.md` |
| development/debug | `.agents/skills/rcc-dev-skills/SKILL.md` |
| runtime owner lookup | `docs/agent-routing/10-runtime-ssot-routing.md` |
| build/install/restart | `docs/agent-routing/20-build-test-release-routing.md` |
| ordinary tools, hosted search, bounded refill and servertool retirement | `docs/agent-routing/30-servertool-lifecycle-routing.md` |
| task memory | `docs/agent-routing/40-task-memory-routing.md` |
| AppSDK governance and legacy ablation | installed `~/.agents/skills/appsdk-project-governance/SKILL.md` |

## Git Worktree and LayerFS Sync Workflow

RouteCodex issue code work uses an issue-owned Git worktree and branch from the latest `origin/main`. Create a new worktree only when the resulting project total is at most 20. Reuse an existing workline only after an explicit owner handoff and confirmation that it is idle with no undelivered content. A clean state alone is not a separate admission gate.

- Each issue workline has one writer. New issue worktrees start from the latest `origin/main`; create one only when the resulting total is at most 20. Reuse requires explicit owner handoff and confirmation that the line is idle with no undelivered content.
- Git main 由 master 管理。Git 同步工作线只负责 Git main 与 LayerFS main 之间的同步（从 Git 获取主线变化，保存 LayerFS commit，并 publish 到 LayerFS main）。具体同步步骤以 `layerfs` Skill 为准。
- 每次 LayerFS publish 前，在实际待发布候选上运行并通过项目本地 CI。CI 失败时保留原错，修复并重新验证后再 publish；不得 publish 或绕过失败。
- master 管理独立 Git 元数据与任务提交捕获；多个任务提交可汇合为一个 PR。PR 合并并核对远端后，由 Git 同步工作线更新 LayerFS main。
- 已有 Git worktree 继续由原 owner 完成原任务和 PR；合并后按规则关闭。不强删、不覆盖、不中断活动、dirty 或尚有未交付内容的工作树；不动他人资源或共享 base。
- 项目专属事实（`rccv3`、4444/7777、`~/.rcc/config.toml`）记录于本规则；通用分支复用、publish、Git 同步流程引用 `layerfs` Skill，不写入其他项目的路径、Store 或运行入口。
- 运行入口使用通用 `layerfs --project routecodex`（或 `LAYERFS_PROJECT=routecodex`），项目的 Store 与运行环境差异由项目配置承载；不再写入项目专用命令包装或其他项目的固定路径。

## Evidence Boundary

Report source, test, build, install, restart, health, same-entry replay, review, merge, and remote receipt separately. Never infer a later level from an earlier one.

## Standard Defect Delivery Flow

`rcc-dev-skills` owns the V3 defect procedure; see
`.agents/skills/rcc-dev-skills/references/60-defect-lifecycle.md` for its
issue, sample-audit, and resource-close DAGs. AppSDK's installed
`appsdk-project-governance` Skill owns minimal governance verification (`appsdk verify .`).
This section fixes the project
contract and terminal conditions; it does not define a second command flow.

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
verified removal of the issue owner's resources. Post-merge verification uses
the real entrypoint for runtime changes and the scoped consumer for non-runtime
changes; sample audit covers every managed restart in the issue run. Any failed
or unavailable gate, resource-cleanup failure, review finding,
unresolved/local regression sample, merge/push failure, or
cancellation reaches the same `open` disposition with cause, owner, recovery
condition, and retained-resource state. Keep an active or blocked task branch/workspace; do
not clean resources still needed for recovery. A candidate commit, review,
artifact, restart, or health result alone never proves the bug solved.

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
