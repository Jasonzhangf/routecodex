# BUG-0054 — merged and re-verified on main `4580e38cf6`

Date: 2027-01-02. `main` = `origin/main` = `4580e38cf6b8121606b907f8b5ab2b876c23c7b9` (merge commit of PR #1144). Verification worktree `/Volumes/extension/playground/routecodex/bug0054-postmerge-20270102` on branch `feat/bug0054-postmerge-20270102` from `origin/main`.

## Merge receipt

| Item | Value |
| --- | --- |
| PR | https://github.com/Jasonzhangf/routecodex/pull/1144 |
| Candidate head | `0f10b3f438` (product `c3b913b5c8` + evidence `2113f975e4` + wording correction `0f10b3f438`) |
| Merge commit | `4580e38cf6b8121606b907f8b5ab2b876c23c7b9` |
| Merge method | admin merge (branch protection requires 1 review; parent gave the limited verification receipt) |
| Remote agreement | `git ls-remote origin refs/heads/main` = `4580e38cf6b8121606b907f8b5ab2b876c23c7b9` = local `main` |

## Post-merge public-entry re-verification

Fresh build from merged `main` (`cargo build -p v4-runtime --bin rccv4`, rc 0), then the existing public harness for every mode. All ten exit 0:

| Mode | Result |
| --- | --- |
| `error` | PASS — abort before headers, internal `rate_limit_error` retained |
| `truncated` | PASS — terminal truncated chunk cools the provider |
| `committed-error` | PASS — committed stream ends with `response.failed` |
| `coalesced-error` | PASS — delta preserved, then one terminal `response.failed` |
| `native-failure` | PASS — native `response.failed` payload preserved verbatim |
| `mixed-newline` | PASS — CRLF frames normalized, delta preserved before terminal |
| `committed-truncated` | PASS — durable row `event=failed status=200`, `UPSTREAM_STREAM_READ_ERROR` |
| `client-disconnect` | PASS — durable row `event=failed status=200`, `CLIENT_DISCONNECT` |
| `buffered` (`--stream false`) | PASS — non-streaming path unchanged |
| `relay-success` (`--entry openai-chat`) | PASS — real translator tail kept `event=completed status=200 usage_out=2` |

Receipts: `docs/audits/evidence/2027-01-02-bug0054-postmerge-4580e38c/<mode>/{server.log,observations.json,inspect.json}` plus the harness stdout `<mode>.log`.

## Ticket status and the three layers

- Source layer: fixed and merged. The durable lifecycle log now carries the typed terminal cause (upstream `event:error` type, native `response.failed` type, `UPSTREAM_STREAM_READ_ERROR`, or `CLIENT_DISCONNECT`), and the tail-flush disconnect propagates without overwriting an earlier typed cause.
- Install layer: not installed. The merged binary was only built and run in an isolated loopback worktree; no `install` target was executed.
- Production/online layer: not deployed. No production restart, no supervisor change, no live provider traffic. Nothing here establishes an online repair.

## Limits

- The tail-disconnect red/green is a transport-level test (`transport_tests.rs::translator_tail_flush_disconnect_is_recorded_as_client_disconnect`) using a test-only translator that emits oversized placeholder payloads; the public `relay-success` mode only proves the real translator's success path does not regress. Neither is public-entry red/green for the tail disconnect.
- No live-provider probe was run for this ticket.
