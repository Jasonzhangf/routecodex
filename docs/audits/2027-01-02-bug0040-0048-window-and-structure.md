# BUG-0040 / BUG-0048 evidence on main e427937a1e

Date: 2027-01-02. Baseline `main` = `origin/main` = `e427937a1e` (PR #1142 merged). No product change, no ledger write, no install, no production restart, no live provider traffic.

## BUG-0040 — Qwen pairing in the two retained 10000 samples

Read-only inspection of the two Qwen-named sample directories under `~/.rcc/codex-samples/openai-responses/ports/10000/`. Both are historical captures dated 2026-12-11 (Dec 11 03:42–03:46 PST), not the Dec 11 23:13 PST incident. Reading is redacted in this report: only structural fields, counts, and call-id links are quoted.

### Directory 1: `...-20261211T034259300-3347599-4866`

| File | Size | Structure |
| --- | --- | --- |
| `request.json` | 100,325 B | `model: omlx/Qwen4-35B-A3B-oQ8e-mtp`, `stream: true`, `tools: 39`, `input: 23` items |
| `provider-request.json` | 113,011 B | 1 attempt; `attempts[0].request.body` keys `max_completion_tokens, messages, model, prompt_cache_key, store, stream, stream_options, tools`; `messages: 16` |
| `provider-response.json` | 429,322 B | 1 attempt |
| `response.json` | 438,399 B | `status: 200`, `bodyKind: sse`, `materializedResponse.output: 4` items |

### Directory 2: `...-20261211T034636207-3347649-4916`

| File | Size | Structure |
| --- | --- | --- |
| `request.json` | 242,738 B | same model/stream/tools, `input: 29` items |
| `provider-request.json` | 185,617 B | 1 attempt; `messages: 19` |
| `provider-response.json` | 7,052 B | 1 attempt |
| `response.json` | 16,010 B | `status: 200`, `bodyKind: sse`, `materializedResponse.output: 3` items |

### Pairing checks

1. **User input reaches the provider unmodified.** The request's first user item text (`你读取当前任务，不要用外部的模型和 agent，独立内部完成任务，任务名为 qwen435bq8`) is present verbatim in the provider chat body at `messages[1]` in both directories (`contains full user text: True`). No template rewrite of the user instruction was observed on this path.
2. **Provider-request body is a faithful chat projection.** `provider-request.json:attempts[0].request.body` has `model: Qwen4-35B-A3B-oQ8e-mtp` (the `omlx/` prefix stripped, the model name preserved), `stream: true`, `tools: 39` — the same 39 tools declared by `request.json`.
3. **No dangling tool calls.** In directory 1 the request's `function_call` ids are `call_b07fe1fe, call_2be39ea0, call_34670546, call_e5df1eb2` and all four appear as `function_call_output`; there is no unanswered call. In directory 2 the same holds for `call_34670546, call_e5df1eb2, call_e5eda490, call_17c4d1f8`. Unanswered-call count is 0 in both.
4. **Response calls chain into the next request.** Directory 1's `response.json` output contains `function_call` ids `call_e5eda490` and `call_17c4d1f8`; both appear as `function_call_output` items in directory 2's `request.json`. `dir1 response ids subset of dir2 outputs: True`.
5. **Response model identity is the requested model.** Directory 1's `materializedResponse.model` is `Qwen4-35B-A3B-oQ8e-mtp` (not the DeepSeek model that the current port-10000 route serves). Directory 2's is the same.
6. **Output content corresponds to the request.** Directory 1's assistant message is a Chinese task-understanding reply (206 chars) about the `qwen435bq8` task and the `cat-fire-hoops-3d` workspace, followed by two `function_call` items (a todo update and a bash tool check). Directory 2 continues with a short Chinese reply about Chrome/Node availability and one `function_call`. Neither output mentions an unrelated task, and neither is empty. Directory 1 also carries a 67,606-char `reasoning` item whose content is about the same task.

### Conclusion and limit

On this retained sample pair the request, the provider chat body, the provider response and the next request all agree on model identity, input text and call-id chain. **No template rewrite or cross-request mismatch is reproduced on these two captures.** The original Dec 11 23:13 PST incident pair is not among the retained samples: the two directories are 03:42 and 03:46 PST, roughly 19.5 hours earlier. `response.json`'s `observability`/`node_trace` fields were not replayed through the current runtime. This is therefore evidence about the two retained captures only, not a closure of the historical BUG-0040 incident, and the exact incident input/upstream/client pairing remains missing. Do not treat this as "BUG-0040 fixed".

## BUG-0048 — retained 4444 window failure rate

Source: `/Volumes/extension/.rcc/logs/server-v3-4444.request-records.jsonl`, 32,227 lines, each wrapped as `{"row": {...}}`. Parsed `started_epoch_ms` range is `2027-01-01T00:53:52.153Z` through `2027-01-01T07:37:56.002Z` (the 07:37 end is the last recorded start; the window is a rolling retention, not a full day). This is the current retained window, not the original 2026-12-17 02:41–02:48Z incident window, which has zero retained rows.

### Row and request counts

| Metric | Value |
| --- | --- |
| Raw rows | 32,227 |
| Unique `request_key` | 20,898 |
| Requests with a terminal row (`request.completed`/`request.failed`/`request.cancelled`) | 20,895 |
| Requests with no terminal row | 3 |
| `request.completed` terminal rows | 20,535 |
| `request.cancelled` terminal rows | 304 |
| `request.failed` terminal rows | 56 |
| `request.provider_attempt_failed` rows | 11,332 |

Request-level failure rate in this window: 56 / 20,898 = 0.268% of unique requests (56 / 20,895 = 0.268% of terminal requests). Cancelled is a separate 304 (1.45%).

### Terminal failure classification (56 requests)

| `meta.error_category` | Count | Detail class |
| --- | --- | --- |
| `provider_transport_error` | 54 | 50 relaycore DNS lookup failure (`failed to lookup address information: nodename nor servname provided, or not known`), 4 goaichat_backup DNS lookup failure |
| `provider_response_body_error` | 1 | relaycore `peer closed connection without sending TLS close_notify` (truncated body during read) |
| `context_length_exceeded` | 1 | client/model context window exceeded (HTTP 200 category, not a transport failure) |

So in this window: 54 of 56 terminal failures are provider DNS resolution failures at connect time, 1 is a mid-body TLS close without close_notify, and 1 is a request-context limit. Zero terminal failures in this window match the original "HTTP 200 + SSE event:error rate-limit" or "zero-frame EOF" signature.

### Attempt-level classification (11,332 rows, not deduplicated per request)

Top categories: `provider_http_401` 5,987; `provider_http_429` 4,305; `provider_http_502` 265; `provider_transport_error` 239; `provider_http_400` 198; `upstream_http2_stream_error` 133; `provider_http_403` 102; `provider_response_header_timeout` 47; `provider_response_body_error` 23; `context_length_exceeded` 8; `provider_response_sse_first_event_timeout` 6; `invalid_tool_call_arguments` 4; `gateway_concurrency_limit` 3; `upstream_stream_read_error` 3; `provider_response_sse_inter_event_timeout` 2; remaining categories 1 each. Attempt-level rows are per attempt, not per request; they must not be summed into a request-level failure rate.

### Interpretation limits

- The window is 6h44m of retained rows, not the original Dec 17 incident; retention absence is not a zero failure rate for that incident.
- DNS failures are connect-time and are a different class from the original "HTTP 200 + SSE event:error" and "zero-frame EOF" symptoms. They do not prove or disprove the original cause.
- Attempt-level 429s (4,305) are retried or switched, and are not terminal request failures.
- The 3 requests without a terminal row are retention/truncation artifacts; they are excluded from the failure numerator and denominator.
- No config tuning is justified by these counts alone.

## BUG-0011 — current V4 structure debt, as facts only

No closing judgment is made here. Listed for the parent to decide.

1. **Test modules attached by `#[path]`.** 22 `#[path]` declarations remain under `v4/`, all naming sibling files in the same directory. 11 name test files (`*_tests.rs`), 11 name production sibling modules (`access_log_format.rs`, `route_expand.rs`, `driver_pipe.rs`, `driver_attempt.rs`, `driver_settle.rs`, `cli_args.rs`, `provider_toml.rs`, `sample_redact.rs`, `console_meta.rs`, `watch_render.rs`, `webui_views.rs`). None are cross-directory production fragments; all test attachments are guarded by `#[cfg(test)]`. The V3 ticket's "production function sourced from test support file" pattern is absent. Gate status: not a gate violation today (AST gate exit 0, zero violations).
2. **`include!`.** Zero occurrences in `v4/` production and tests (grep returns nothing).
3. **Glob re-exports (`pub use *`).** Zero occurrences in `v4/`.
4. **Giant files.** AST gate reports `max_file_lines: 691` (`webui/app.css`); the largest Rust source is under the 1000-line cap enforced by `v4/tools/v4-ast-gate/src/line_limit.rs:7,49-56`. No violation.
5. **Server handler muscles.** `v4/skeleton/v4-runtime/src/server.rs:283` owns `dispatch_http_proxy`, `:348` binds JSON protocol routes, `:406-424` declares the router. The retired V3 `endpoint_handlers`/`executors`/`non_responses`/`frames` stack is absent.
6. **Config stage ordering.** `v4/config/v4-config/src/publish_circuit.rs:368-395` binds typed stages; stage functions and constructors are private (`:264-267`, `:281-284`, `:319-322`, `:354-357`; `manifest.rs:99-157,183`). No public path to call stages out of order.
7. **Duplicate SSE entry / dead exports.** `v4/operators/v4-protocol/src/stream_translate.rs:100-153` owns the translator with a decoder table at `:33-36`; `chat_settle.rs:404` owns `format_sse_frame` with consumers `driver.rs:52`, `server.rs:312`, `ws.rs:66`. No exhaustive public-export liveness proof was produced in this pass.
8. **Root governance.** `appsdk verify .` now exits 0 on a clean tree (requirements_version 58, reuse clean) after #1138; on the dirty shared main checkout the same command reports `REUSE_CODE_DUPLICATE` for old `.worker-runs` files owned by others, which were not deleted or waived.

## Raw receipts

- Post-merge public-entry probes on `e427937a1e`: `docs/audits/evidence/2027-01-02-bug0053-postmerge-e427937a/postmerge-*.log` and `.rc` (error, truncated, committed-error, coalesced-error, native-failure, mixed-newline, buffered — all exit 0).
- Pre-merge gate receipts on `8aecd794a6`-based tree: `docs/audits/evidence/2027-01-02-bug0053-main-2927b91d/premerge-*.log` and `.rc` (workspace, ast, appsdk v4, appsdk root, standard, audit, chip, public).
- Qwen sample inspection: read-only over `~/.rcc/codex-samples/openai-responses/ports/10000/`; no copy of the raw samples was written to the repository.
- 4444 window statistics: computed in-memory from `/Volumes/extension/.rcc/logs/server-v3-4444.request-records.jsonl`; no file was written there.

## Resource accounting

The post-merge verification worktree `bug0053-postmerge-20270102` and its `v4/target` build output were created only for this pass; the `build-control/` scratch of `bug0053-terminal-20270101` was removed after its receipts were committed. Sibling worktrees `runtime-closure-20261229` and `timing-diagnosis-20261229` were not touched. Shared main dirty files were not modified.
