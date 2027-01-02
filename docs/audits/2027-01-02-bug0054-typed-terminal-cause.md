# BUG-0054 candidate — durable typed terminal cause on the existing V4 lifecycle log

Date: 2027-01-02. Baseline `main` = `origin/main` = `178b7517ce043e2b0c1fe483ad8e38c4ccd44ce5`. Worktree `/Volumes/extension/playground/routecodex/bug0054-typed-cause-20270102` on branch `fix/bug0054-typed-cause-20270102`.

## Ticket scope

`BUG-proj--Users-fanzha-0054` (P1, open): upstream HTTP 200 + SSE `event:error` is projected as a 200 stream with no terminal block, and the terminal record is downgraded to `network_error`, dropping the `rate_limit_error` decision signal. Two sub-defects:

- (a) client projection: a committed Responses stream must end with a visible terminal failure frame and a normal body close. Owned by PR #1142 (merged `e427937a1e`); verified again on this main by the existing probes.
- (b) durable classification: the terminal record must carry the typed upstream cause. This candidate covers (b).

## Review rework round 2 (this revision)

| # | Reviewer item | Resolution |
| --- | --- | --- |
| 1 | `run_stream_forwarder` must not settle `terminal_error=None` on a post-commit read error or client close | Read error records `UPSTREAM_STREAM_READ_ERROR: {err}` via `get_or_insert_with` and forwards the protocol error frame; `tx.closed()` and dropped sends set `CLIENT_DISCONNECT` when no typed cause exists. Settlement is always sent (`stream_client.rs:231-248`). |
| 2 | Need public-entry red/green for truncation AFTER the client observed a delta; disconnect must be asserted too | Harness modes `committed-truncated` and `client-disconnect` added; both assert the durable row. Red captured on unmodified main binary, green on candidate (table below). |
| 3 | Remove raw `eprintln` of the terminal cause so the sanitized access-log owner is the only emitter | Three raw prints deleted (post-commit terminal boundary, read error, tail terminal scan). The only remaining `eprintln` in the file is the pre-existing translator-finish drop note. |
| 4 | `transport_tests.rs` duplicated auth helper | `mint_settlement_auth` deleted; `stream_client_tests::tests::mint_test_dispatch_auth` reused. |

## Current-main reproduction (RED)

Pre-fix binary = main `178b7517ce` product code (built in a separate worktree, no local edits), harness extended with the durable-classification assertion (`v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py`).

| Mode | rc | Durable row observed | Receipt |
| --- | --- | --- | --- |
| `committed-error` | 1 | `event=completed status=200`, no typed cause | `docs/audits/evidence/2027-01-02-bug0054-durable-cause/red-committed-error/` |
| `committed-truncated` (client saw a delta) | 1 | `event=completed status=200`, no typed cause | `docs/audits/evidence/2027-01-02-bug0054-durable-cause-rework/red-committed-truncated/` |
| `client-disconnect` (client closed after a delta) | 1 | `event=completed status=200`, no typed cause | `docs/audits/evidence/2027-01-02-bug0054-durable-cause-rework/red-client-disconnect/` |

```
AssertionError: {'endpoint': '/v1/responses', 'entry_protocol': 'openai-responses', 'event': 'completed',
 'key_alias': '', 'latency_ms': 1, 'port': 58027, 'req_seq': 1, 'route_pool': 'default', 'server_id': 'test',
 'status': 200, 'stream': True, 'target_model': 'm1', 'target_provider': 'synthetic', 'ts': 1798886644594}
```

Root cause: the streaming forwarder already detects the terminal SSE error (`stream_client.rs:166-170`) and sends the settlement to the runtime, but only the usage summary crossed that boundary. `driver_settle.rs:146-158` therefore logged `event=completed` with `error_hint: None`.

## Fix (4 owners already present, no new logger, no new heartbeat)

| File | Change |
| --- | --- |
| `v4/operators/v4-transport/src/http_client.rs:46-68` | `StreamSettlement { usage, terminal_error }` replaces the bare usage payload on the existing oneshot; `ProviderAttemptOutcome::StreamingSuccess.settlement_rx`. |
| `v4/operators/v4-transport/src/stream_client.rs:29,55,64,166-170,186-187,231-248` | `PreCommitBuffer.terminal_error` records the first observed terminal SSE error (frame scan and tail scan); read error and client close are settled as typed causes; forwarder always sends `StreamSettlement` on the existing channel. |
| `v4/operators/v4-transport/src/lib.rs:18` | Export `StreamSettlement`. |
| `v4/skeleton/v4-runtime/src/driver_settle.rs:146-158` | The existing settlement log derives `event` from the typed cause via `mux::mux2(hint.is_some(), "failed", "completed")` and sets `error_hint` through the existing `sanitize_error_hint`. |

Regression tests: `stream_client_tests.rs` (`read error settles a typed cause`) and `transport_tests.rs::post_commit_terminal_error_is_carried_into_settlement` (loopback SSE body with `response.output_text.delta` then `event: error` + `rate_limit_error`), plus the client-disconnect settlement assertion in the existing disconnect test.

## Verification on the candidate tree

Full gate matrix re-run on the exact final tree (`build-control/final/`, all `rc=0`):

| Gate | Result | Receipt |
| --- | --- | --- |
| `cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins` | rc 0; 17 v4-transport tests pass incl. new assertions | `build-control/final/workspace.log` `.rc` |
| `cargo build -p v4-runtime --bin rccv4` | rc 0 | `build-control/final/build.log` `.rc` |
| `cargo run -p v4-ast-gate -- --root v4` | rc 0; `violation_count: 0`, max file 691 | `build-control/final/ast.log` `.rc` |
| `appsdk verify v4` | rc 0; `status: ok`, `bloat_status: clean`, `zero_debt: true`, `shell_ratio: 0.2464` | `build-control/final/appsdk-v4.log` `.rc` |
| `appsdk verify .` | rc 0; `status: ok` | `build-control/final/appsdk-root.log` `.rc` |
| `table_tool.py check-standard --root v4 --strict` | rc 0; `Findings: 0` | `build-control/final/table-standard.log` `.rc` |
| `table_tool.py audit --root v4 --live --check-code --strict` | rc 0; `0 errors, 0 warnings` | `build-control/final/table-audit.log` `.rc` |
| `chip-netlist build --strict` | rc 0 | `build-control/final/chip.log` `.rc` |
| `verify-v4.sh all` (public harness, 44 checks, 50 mock requests) | rc 0; `status: pass` | `build-control/final/verify-v4-all.log` `.rc`; run `run-final-20270102T104313Z` |

Public-entry probes on the candidate binary, fresh run after the last source edit (all receipts under `docs/audits/evidence/2027-01-02-bug0054-durable-cause-rework/`):

| Mode | rc | Durable lifecycle row |
| --- | --- | --- |
| `committed-error` | 0 | `event=failed status=200`, `error_hint=type=rate_limit_error message=synthetic busy` |
| `coalesced-error` | 0 | `event=failed status=200`, `type=rate_limit_error` |
| `mixed-newline` | 0 | `event=failed status=200`, `type=rate_limit_error` |
| `native-failure` | 0 | `event=failed status=200`, `type=invalid_request_error code=native_code` |
| `committed-truncated` | 0 | `event=failed status=200`, `error_hint=UPSTREAM_STREAM_READ_ERROR: error decoding response body` |
| `client-disconnect` | 0 | `event=failed status=200`, `error_hint=CLIENT_DISCONNECT` |
| `error` | 0 | `event=failed`, `type=rate_limit_error` |
| `truncated` | 0 | `event=failed`, `UPSTREAM_STREAM_READ_ERROR` |
| `error --stream false` (buffered) | 0 | non-streaming abort-before-headers path unchanged |

Success paths stay `completed`: the full public harness run produced `event=completed` rows for ordinary 200 responses (`/v1/images/generations`, chat JSON, chat SSE) and a single `event=failed` row for its intentional empty-200 case.

## Boundaries and non-claims

- Source and loopback public-entry evidence only. No install, no production restart, no live provider traffic, no ledger write from this worktree.
- The ticket's ledger row is read from the local ledger service and filtered to `projectId == proj--Users-fanzhang-Document`; the read still mixes other projects, so no filter claim.
- (a) is not re-opened by this candidate; its earlier review and merge receipt is PR #1142.
- `verify-v4.sh all` retention: the run summary lives under `v4/.appsdk-control/verification/routecodex-v4/evidence/run-final-20270102T104313Z/summary.json` and is build output, not committed; the gate log and rc are retained in `build-control/final/`.
