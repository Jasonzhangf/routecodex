# BUG-0053/0054 and BUG-0048 transport-terminal candidate

Baseline: `c096ea243f`. Candidate owner: `feat/bug0053-0054-v4-20270101`.

## Scope and behavior

Transport owns SSE wire decoding and error preservation. Error adjudication owns terminal health instructions. Runtime executes the instruction using the existing recovery-directive effect owner. No server framing change, precommit heartbeat, production install/restart or provider configuration change is included.

- Explicit SSE `event: error` is recognized even when the JSON `type` differs. The serialized error envelope retains `error.type`, code and message for internal classification/logging. No provider error is exposed as client business content.
- Buffered (`stream=false`) HTTP-200 SSE is checked for explicit terminal error before completion folding. It no longer becomes empty-model/refill on this path.
- Exhausted transport failures carry the exact provider identity and `TripCooldown` through the sealed terminal object. Runtime applies this once before abort. HTTP errors retain their existing driver cooldown path and receive no second terminal health instruction. Empty-response and request-invalid failures remain health-neutral.

This fixes only the reproduced terminal transport-health gap within BUG-0048. It does not prove the historical live failure rate, capacity or thinking cause. BUG-0048 remains reopened; BUG-0040 remains open. BUG-0011 remains reopened. No ledger state was changed by this candidate.

## Public-entry red/green evidence

Raw receipts are durably retained in [the evidence archives](evidence/2027-01-02-retained-bugs/README.md); original paths below name archive members. The fixture is `v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py`. It launches the built candidate with public `server serve`, isolated HOME, random loopback ports and synthetic upstreams. It calls public `POST /v1/responses` and `GET /_routecodex/inspect`; it terminates/waits its server, shuts down/joins/closes its mock and removes scratch in finally/context cleanup.

Commands, from repository root:

```sh
cargo build --manifest-path v4/Cargo.toml --bin rccv4
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --stream true --output build-control/final-stream
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --stream false --output build-control/final-buffered
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --mode truncated --output build-control/final-health
```

Red: `red-stream/server.log` lost `rate_limit_error` (only synthetic busy retained); `red-buffered/server.log` reported empty response instead of upstream error. `red-health.log` asserts one upstream call but observes two; `red-health/inspect.json` has empty provider health. The health red was run on the current-source candidate before the health repair, not inferred from installed 0.91.0.

Green: `final-stream.log` and `final-buffered.log` report `PASS: streaming/non-streaming abort before headers; internal rate_limit_error retained`. Their observations each contain one upstream request, pre-header client abort and no empty/refill log. The upstream sends a comment then waits 400ms before the explicit error: no client headers/heartbeat are emitted in that interval. `final-health.log` reports `PASS: terminal truncated chunk cools provider; next request skips it`; observations have two pre-header aborts, one actual upstream request, inspect provider `synthetic` in `CoolingDown`. Exit records: `stream-final.rc`, `buffered-final.rc`, `health-final.rc` all 0.

A unit regression covers exhausted transport versus HTTP/empty/request-invalid terminal health. Existing healthy-successor and protocol/failover controls also run through the project harness below.

## Gates and limitations

Worker-executed raw output is retained. Initial independent review requested removal of duplicate buffered parsing/error discard and correction of fixture cleanup ownership. Both are corrected; parsed events now feed terminal detection and folding once, and upstream teardown uses ExitStack callbacks registered before config setup. All affected gates and public probes were rerun; `review-*` archive members retain the output. Final independent re-review is pending.

- `cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins`: exit 0, `workspace-tests-final.log` / `.rc`.
- `cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4`: pass, zero violations, max source 972 lines (`ast-final.log`).
- `appsdk verify v4`: exit 0 after making the new verification helper executable (`appsdk-final.log` / `.rc`). Initial helper-mode failure was fixed, not an environment blocker.
- `appsdk verify .`: exit 1, `REQUIREMENTS_INVALID` (`root-appsdk-final.log` / `.rc`). Not an all-gates-green claim.
- `python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py check-standard --root v4 --strict`: PASS, zero findings (`table-final.log`).
- `python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py audit --root v4 --live --check-code --strict`: exit 0 (`audit-final.log` / `.rc`).
- `chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch`: exit 0, no topology/zero-branch errors (`chip-final.log`).
- `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`: exit 0 (`verify-final.log` / `.rc`), retained raw run `v4/.appsdk-control/verification/routecodex-v4/evidence/run-20270102T035209Z-18480/summary.json`.
- Payload-control and contract-drift node guards: exit 0 (`payload-final.log`, `contract-final.log`). `git diff --check`: exit 0.

Evidence-only c73ea29020 was cherry-picked as `1c93365a9d`; its report now labels installed observations as author reports, limits independently confirmed source findings to terminal transport health, qualifies root verification provenance, and separates reviewer-confirmed worktree absence from author-reported process cleanup. Exact document revision is retained at `build-control/evidence-report-review.diff`. No new Qwen probe was run.

## Handoff resources

No production process, browser or external session was created. Verification scratch is removed. Retain this candidate worktree, small raw receipt directory and built binary until the parent completes independent review and integration; the parent owns final worktree/build cleanup. Shared main dirty files and sibling worktrees are untouched. Source/test/build/public-loopback evidence is not an install, production replay, review or merge receipt.


## Independent review rework — coalesced events and native fidelity (2027-01-02)

Candidate `b8f7bcb291` received REWORK_REQUIRED on two P1 collateral cases. Neither was dismissed.

1. `forward_one_chunk` previously scanned a whole HTTP chunk and replaced all output when a terminal error was found. A second delta coalesced with the error was discarded. Fix: split complete SSE blocks first, forward each earlier block (with translator output when present), and terminalize only the error block. `next_frame_end` selects LF or CRLF block boundaries.
2. Native `response.failed` was rebuilt through the synthetic failure summary. Fix: `post_commit_terminal_frame` in `stream_observe.rs:372-380` keeps a block containing a native `response.failed` data payload byte-exact; only synthetic error events are projected through `format_explicit_responses_failure`. No new error-type branch was added; the previously suspected nested-type extraction was already correct and is unchanged.

Public fixture `verify_sse_failure.py` now has `coalesced-error` (two deltas in the same chunk followed by `event: error`) and `native-failure` (native `response.failed` carrying `id`, `output`, `usage`, `sequence_number` and `invalid_request_error` with custom code/message). Both were run on `b8f7bcb291`'s built binary before the fix:

- `coalesced-red.log` / `coalesced-red/observations.json`: exit 1; assertion `'"delta":"preserve-me"' in record["body"]` failed because the client only saw the synthetic failure.
- `native-red.log` / `native-red/observations.json`: exit 1; assertion `payload == NATIVE_FAILURE` failed with the synthetic `server_error/upstream_stream_failed` payload.

After the minimal fix, the rebuilt candidate passed all five public-entry modes (exit 0 each): `rework-coalesced-error.log`, `rework-native-failure.log`, `rework-committed-error.log`, `rework-error.log`, `rework-truncated.log`. The committed-error observation still shows the original delta, intentional upstream keepalive comment, then one synthetic `response.failed` with `rate_limit_error`; normal HTTP close and one upstream request. Coalesced observation shows `preserve-me` before `event: response.failed`. Native observation shows the original native payload byte content (`resp-native`, `msg-native`, `input_tokens: 17`, `invalid_request_error`, `native_code`, `native detail`). No claim of no comment frames is made: the upstream intentionally sends one.

Gates on the reworked tree: workspace lib/bin exit 0; AST gate exit 0 zero violations max 691; `appsdk verify v4` exit 0 clean; `appsdk verify .` exit 0; table standard/audit exit 0; chip-netlist exit 0; payload-control and contract-drift node guards exit 0; public harness `verify-v4.sh all` exit 0. Intermediate gate failure `BLOAT_FILE_LIMIT_EXCEEDED` (stream_client 404 LOC, stream_observe 460, crate 2506) was fixed by compacting the new helpers rather than waiving; final files are 400 and 448 lines and the crate is within budget.

Only wire/transport and the fixture are changed; ledger, install, production restart and live providers are untouched. The same reviewer is asked to recheck PR #1142 before any merge.

## Second independent review rework — earliest legal boundary and lazy native selection (2027-01-02)

Independent review of `0b0d27fa09` returned REWORK_REQUIRED with three items, all fixed on the same branch.

1. P1 completeness — `next_frame_end` at `v4/operators/v4-transport/src/stream_client.rs:28-31` preferred any LF-LF boundary over an earlier CRLFCRLF boundary. A chunk whose first complete delta ended with CRLFCRLF and whose trailing `event: error` ended with LFLF was treated as one frame, so the delta was again discarded. Fix: compute both candidate ends and take the minimum (`end(b"\n\n").into_iter().chain(end(b"\r\n\r\n")).min()`). Red/green for the mixed-newline case: `mixed-red.log` (exit 1, assertion `"delta":"preserve-me"` missing; `mixed-red/observations.json` shows only `probe` then the synthetic `response.failed`) and `mixed-green.log` (exit 0). Final candidate re-run: `final3-mixed-newline.log` / `.rc` 0, `final3-mixed-newline/observations.json` keeps the CRLF-terminated `preserve-me` delta before one `response.failed`.
2. P1 redundant flow — `post_commit_terminal_frame` at `v4/operators/v4-transport/src/stream_observe.rs:378` used eager `mux2_owned`, so the native branch still parsed and synthesized a discarded failure frame. Fix: shared `mux2_lazy` selection, so the native byte-exact path no longer runs the synthetic formatter.
3. Gate evidence consistency — the earlier `rework-appsdk-v4.log` failure (`BLOAT_FILE_LIMIT_EXCEEDED`, 404/400 LOC and crate 2506/2500) is retained verbatim in the evidence directory. The helper was compacted instead of waived; final `stream_client.rs` is exactly 400 LOC and `stream_observe.rs` 448 LOC. Final candidate `appsdk verify v4` exit 0 (`rework3-appsdk-v4.log` / `.rc`), `appsdk verify .` exit 0 (`rework3-appsdk-root.log` / `.rc`), AST gate exit 0 zero violations (`rework3-ast.log` / `.rc`), workspace lib/bin exit 0 (`rework3-workspace.log` / `.rc`), table standard/audit exit 0 (`rework3-standard.log`, `rework3-audit.log` / `.rc`), chip-netlist exit 0 (`rework3-chip.log` / `.rc`), payload-control and contract-drift node guards exit 0 (`rework3-payload.log`, `rework3-contract.log` / `.rc`), public harness `verify-v4.sh all` exit 0 (`rework3-public.log` / `.rc`), `git diff --check` exit 0. All raw receipts are retained in `docs/audits/evidence/2027-01-02-bug0053-main-2927b91d/`. The compiler still emits its pre-existing `rust-objcopy` missing-`libLLVM.dylib` warning; this is not a warning-free claim.

Final candidate also re-ran all public fixture modes on the rebuilt binary with exit 0: `error`, `truncated`, `committed-error`, `coalesced-error`, `native-failure`, `mixed-newline`, and `stream=false` (`final3-*.log` / `.rc`). The base candidate `b8f7bcb291` remains the recorded first-round red; `0b0d27fa09` is the reworked commit plus these final deltas. No ledger, install, restart or live-provider change is included in this branch.

## Pre-merge verification on main 8aecd794a6

Branch merged `origin/main` (`8aecd794a6`, docs-only #1140) into the candidate. The merge commit has the identical tree hash to the reviewed rebase (`60318b18...`), so no product diff was altered by integration. Pre-merge minimum acceptance on that tree, raw receipts in the same evidence directory:

- build `cargo build --manifest-path v4/Cargo.toml --bin rccv4` exit 0 (`build-control/premerge-build.log`)
- `premerge-workspace.log` / `.rc` 0; `premerge-ast.log` / `.rc` 0; `premerge-appsdk-v4.log` / `.rc` 0; `premerge-appsdk-root.log` / `.rc` 0; `premerge-standard.log` / `.rc` 0; `premerge-audit.log` / `.rc` 0; `premerge-chip.log` / `.rc` 0; `premerge-public.log` / `.rc` 0
- public fixture modes `premerge-{error,truncated,committed-error,coalesced-error,native-failure,mixed-newline,buffered}.log` / `.rc` all exit 0.

Still no install, production restart, ledger write or live-provider probe.

