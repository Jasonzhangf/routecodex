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
