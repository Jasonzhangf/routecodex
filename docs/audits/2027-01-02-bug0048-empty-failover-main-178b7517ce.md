# BUG-0048 current-main probe — request-local failover, empty-200 first candidate

Date: 2027-01-02. Baseline `main` = `origin/main` = `178b7517ce043e2b0c1fe483ad8e38c4ccd44ce5`.
Worktree `/Volumes/extension/playground/routecodex/bug0048-empty-failover-20270102` (branch `feat/bug0048-empty-failover-20270102`). Evidence only, no product change, no config change, no install, no production restart, no live provider traffic, no ledger write from this worktree.

## What the original ticket asks

`BUG-proj--Users-fanzha-0048` (P1, reopened): on 2026-12-17 02:41–02:48Z the 4444 gateway lost about half of `goaichat/deepseek-v4.1-flash` requests with `provider.stream_error` / `network_error` / zero-frame EOF. Four action items:

- A — check whether the goaichat relay + `thinking = "max"` combination triggers the interruption (needs the same key straight to upstream, original request/response kept).
- B — raise devsail (and possibly goaichat) capacity or reorder the 4444 default/tools/coding tiers so the healthy upstream absorbs the traffic.
- C — make `network_error` / `provider_response_empty` charge goachat's health circuit breaker.
- D — keep a config backup and provide real probe evidence after any change.

## What current main does for the remaining behaviour

Item C is superseded by an active requirement: `.appsdk/requirements.json` version 55 `routecodex-provider-health-subsystem-removed` ("Provider 跨请求 health 子系统整块删除，只保留当前请求内失败候选排除与快速切换 ... 不存在 health state store、四态状态机、故障处置表、冷却、恢复 trial、探测、跨请求持久化 ... provider.health.enabled 等健康配置"). Versions 56–58 revoke the three remaining health/cooldown requirements. The current contract is therefore request-local failover only, with no cross-request health memory. Charging goachat health (item C) must not be implemented.

What remains in scope for 0048 on current main is the request-local behaviour: does an empty-200 attempt rotate to the next declared candidate, and does the client get the real answer instead of a fabricated success?

## Probe

`build-control/0048/empty_failover_probe.py` starts an isolated `rccv4` on loopback with a two-candidate single tier: `first` (upstream returns HTTP 200 with `choices: []`, i.e. an empty model response) and `second` (upstream returns a real completion). The client posts one non-streaming chat request to `/v1/chat/completions`.

Run: `python3 build-control/0048/empty_failover_probe.py --binary v4/target/debug/rccv4 --output build-control/0048/run1`
Result: `PASS: empty-200 candidate failed over to the next candidate; client received the real answer` (rc 0).

Observed:

| Observation | Value |
| --- | --- |
| Client response | `status 200`, body contains `SECOND_CANDIDATE_ANSWER` |
| `first` upstream requests | 1 (the empty-200 attempt) |
| `second` upstream requests | 1 (the failover attempt) |
| Durable lifecycle row 1 | `event=failed status=502 error_hint=EMPTY_MODEL_RESPONSE target_provider=first` |
| Durable lifecycle row 2 | `event=completed status=200 target_provider=second`, no `error_hint` |
| Retained receipts | `build-control/0048/run1/{server.log,observations.json,inspect.json}` |

Code path: `v4/skeleton/v4-runtime/src/driver_settle.rs:203-210` captures `EMPTY_MODEL_RESPONSE` on the empty attempt and adjudicates `empty_502_facts`; `v4/operators/v4-error/src/adjudicate_circuit.rs:118-121` maps the `[NOT, ANY, IS, IS]` flag row to `ErrorPlan::RecoverHealthNeutral` ("empty response 502; rotating health-neutrally"), so the attempt rotates to the next candidate without charging cross-request health.

So the request-local half of 0048 is already satisfied on current main: an empty-200 candidate rotates to the next candidate, the client receives the real answer, and the durable log records the typed 502 cause. The earlier probe recorded in `docs/audits/2027-01-02-bug0040-0048-window-and-structure.md` covers the terminal transport-failure half.

## What is still missing (not fixable from here)

- The original 2026-12-17 02:41–02:48Z window has zero retained rows in `/Volumes/extension/.rcc/logs/server-v3-4444.request-records.jsonl`. The retained window (2027-01-01, 6h44m) shows 56 terminal failures out of 20,898 unique requests (0.268%): 54 DNS lookup failures, 1 TLS close_notify, 1 context length. That is a different failure signature from the ticket's "HTTP 200 + SSE event:error / zero-frame EOF" and does not prove or disprove the original cause.
- Item A needs the same goachat key straight to upstream with the original request/response kept — that is live provider traffic and credential use, outside this loopback scope.
- Item B is a production configuration change to the 4444 tiers/devsail capacity. Changing `/Volumes/extension/.rcc/config.toml` and re-probing against live providers is a production action that this worker did not take; no config file was touched.
- Therefore the historical root cause and the capacity/routing remedy remain open, and this ticket cannot be closed from loopback evidence alone.

## Boundaries

Source and loopback public-entry evidence only. No install, no production restart, no live provider traffic, no production config change, no ledger write from this worktree. The original 4444 config and logs were read only.
