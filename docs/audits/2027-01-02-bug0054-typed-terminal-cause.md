# BUG-0054 candidate — durable typed terminal cause on the existing V4 lifecycle log

Date: 2027-01-02. Baseline `main` = `origin/main` = `178b7517ce043e2b0c1fe483ad8e38c4ccd44ce5`. Worktree `/Volumes/extension/playground/routecodex/bug0054-typed-cause-20270102` on branch `fix/bug0054-typed-cause-20270102`.

## Ticket scope

`BUG-proj--Users-fanzha-0054` (P1, open): upstream HTTP 200 + SSE `event:error` is projected as a 200 stream with no terminal block, and the terminal record is downgraded to `network_error`, dropping the `rate_limit_error` decision signal. Two sub-defects:

- (a) client projection: a committed Responses stream must end with a visible terminal failure frame and a normal body close. Owned by PR #1142 (merged `e427937a1e`); verified again on this main by the existing probes.
- (b) durable classification: the terminal record must carry the typed upstream cause. This candidate covers (b).

## Current-main reproduction (RED)

Pre-fix binary = main `178b7517ce` product code, harness extended with the durable-classification assertion (`v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py`).

Command: `python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --mode committed-error --output docs/audits/evidence/2027-01-02-bug0054-durable-cause/red-committed-error`

Observed: exit 1; client received the terminal `response.failed` frame, but the durable row was `event=completed status=200` with no typed cause.

```
AssertionError: {'endpoint': '/v1/responses', 'event': 'completed', 'latency_ms': 451, 'port': 49694,
 'req_seq': 1, 'route_pool': 'default', 'server_id': 'test', 'status': 200, 'stream': True,
 'target_model': 'm1', 'target_provider': 'synthetic', 'ts': 1798882628338}
```

Raw receipts: `docs/audits/evidence/2027-01-02-bug0054-main-178b7517ce/red-committed-error/` and `docs/audits/evidence/2027-01-02-bug0054-durable-cause/red-committed-error.log` + `.rc`.

Root cause: the streaming forwarder already detects the terminal SSE error (`stream_client.rs:163-169`) and sends the settlement to the runtime, but only the usage summary crosses that boundary. `driver_settle.rs:145-158` therefore logs `event=completed` with `error_hint: None`.

## Fix (4 owners already present, no new logger, no new heartbeat)

| File | Change |
| --- | --- |
| `v4/operators/v4-transport/src/http_client.rs:46-68` | `StreamSettlement { usage, terminal_error }` replaces the bare usage payload on the existing oneshot; `ProviderAttemptOutcome::StreamingSuccess.settlement_rx`. |
| `v4/operators/v4-transport/src/stream_client.rs:49-61,163-165,192-195,241-249` | `PreCommitBuffer.terminal_error` records the first observed terminal SSE error (frame scan and tail scan); the forwarder sends `StreamSettlement` on the existing channel. |
| `v4/operators/v4-transport/src/lib.rs:18` | Export `StreamSettlement`. |
| `v4/skeleton/v4-runtime/src/driver_settle.rs:145-158` | The existing settlement log derives `event` from the typed cause via `mux::mux2(hint.is_some(), "failed", "completed")` and sets `error_hint` through the existing `sanitize_error_hint`. |

Regression test: `v4/operators/v4-transport/src/transport_tests.rs` — `post_commit_terminal_error_is_carried_into_settlement` (loopback SSE body with `response.output_text.delta` then `event: error` + `rate_limit_error`; asserts the settlement carries `rate_limit_error`).

## Verification on the candidate tree

| Gate | Result | Receipt |
| --- | --- | --- |
| `cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins` | rc 0; includes the new regression test | `build-control/gates/workspace.log` `.rc` |
| `cargo test --manifest-path v4/Cargo.toml -p v4-transport --lib` | rc 0 | `build-control/gates/transport.log` `.rc` |
| `cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4` | rc 0; `violation_count: 0` | `build-control/gates/ast.log` `.rc` |
| `appsdk verify v4` | rc 0; `status: ok`, `bloat_status: clean`, `zero_debt: true` | `build-control/gates/appsdk-v4.log` `.rc` |
| `appsdk verify .` | rc 0 | `build-control/gates/appsdk-root.log` `.rc` |
| `python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py check-standard --root v4 --strict` | rc 0; `Findings: 0` | `build-control/gates/table-standard.log` |
| `... table_tool.py audit --root v4 --live --check-code --strict` | rc 0; `0 errors, 0 warnings` | `build-control/gates/table-audit.log` |
| `chip-netlist build --strict` | rc 0 | `build-control/gates/chip.log` `.rc` |

Public-entry probes on the candidate binary, fresh run after the last source edit (all retained under `docs/audits/evidence/2027-01-02-bug0054-durable-cause/`):

| Mode | rc | Durable row |
| --- | --- | --- |
| `committed-error` | 0 | `event=failed status=200`, `error_hint=type=rate_limit_error message=synthetic busy` |
| `coalesced-error` | 0 | `event=failed status=200`, `type=rate_limit_error` |
| `mixed-newline` | 0 | `event=failed status=200`, `type=rate_limit_error` |
| `native-failure` | 0 | `event=failed status=200`, `type=invalid_request_error code=native_code` |
| `error` | 0 | `event=failed`, `type=rate_limit_error` |
| `truncated` | 0 | `event=failed`, `UPSTREAM_STREAM_READ_ERROR` |
| `error` with `--stream false` (buffered) | 0 | non-streaming abort-before-headers path unchanged |

## Boundaries and non-claims

- Source and loopback public-entry evidence only. No install, no production restart, no live provider traffic, no ledger write.
- The ticket's ledger row is read from the local ledger service and filtered to `projectId == proj--Users-fanzhang-Document`; the read still mixes other projects, so no filter claim.
- (a) is not re-opened by this candidate; its earlier review and merge receipt is PR #1142.
- Full workspace harness (`verify-v4.sh all`) was run on this candidate earlier (status `pass`, 50 mock requests, expected `abort_meta 000 rc=52`); the retained summary is under `v4/.appsdk-control/verification/routecodex-v4/evidence/run-20270102T094342Z-11497/summary.json` and is not committed (build output).
