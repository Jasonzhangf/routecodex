# Retained Bug disposition on main ac73420e9a

Date: 2027-01-02. Product baseline: `ac73420e9a2f5554396e17856a1976b5175609a8`, equal to `origin/main` when measured. This change adds evidence only. It does not install a binary, restart the supervisor, change provider configuration, or establish a production failure-rate improvement.

## Fresh public-entry verification

Raw receipts: [evidence/2027-01-02-currentmain-ac73420e](evidence/2027-01-02-currentmain-ac73420e/). All retained `.rc` files contain `0`. These receipts were generated on this baseline, not copied from an earlier candidate.

The existing `v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py` starts an isolated gateway and controlled upstream. The caller uses the public HTTP Responses entry, except `relay-success`, which uses `--entry openai-chat`. The harness assertions and raw `server.log` rows are retained in each `sse-*-ev` directory.

| Input | Expected and observed |
| --- | --- |
| `error`, `truncated` | Precommit typed failure, no fabricated completed response |
| `committed-error`, `coalesced-error`, `mixed-newline` | Protocol terminal response and normal transport close; lifecycle `failed`, status 200, `type=rate_limit_error` |
| `native-failure` | Native terminal cause `invalid_request_error`, `native_code`; usage retained |
| `committed-truncated` | After client observes a delta: lifecycle `failed`, `UPSTREAM_STREAM_READ_ERROR` |
| `client-disconnect` | Lifecycle `failed`, `CLIENT_DISCONNECT` |
| `relay-success` | Lifecycle `completed`, status 200, usage retained |
| buffered `stream=false` | Existing non-streaming failure behavior retained |

Workspace lib/bin tests, AST, root and V4 AppSDK verification, table standard/audit, strict chip-netlist, and `verify-v4.sh all` pass. Root AppSDK no longer reports `REQUIREMENTS_INVALID`; it reports requirements version 58. AST reports zero violations. These are source/build results, not installed-runtime results.

## Reproduce the fixed source baseline

All commands below run from the repository root at product commit `ac73420e9a2f5554396e17856a1976b5175609a8`. The evidence-only commit does not change this product baseline. Use an isolated checkout of that commit; do not run against an installed binary. The receipts above are the original measured run; the output directory below is for a new run.

```sh
cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins
cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4
appsdk verify v4
appsdk verify .
python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py check-standard --root v4 --strict
python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py audit --root v4 --strict
chip-netlist build --root v4 --strict
bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all
cargo build --manifest-path v4/Cargo.toml -p v4-runtime --bin rccv4
```

For each of `error`, `truncated`, `committed-error`, `coalesced-error`, `native-failure`, `mixed-newline`, `committed-truncated`, and `client-disconnect`, substitute its name for `MODE` in this invocation:

```sh
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --output build-control/replay/MODE --mode MODE --entry openai-responses --stream true
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --output build-control/replay/relay-success --mode relay-success --entry openai-chat --stream true
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --output build-control/replay/buffered --mode error --entry openai-responses --stream false
```

The retained [verify-v4-all summary](evidence/2027-01-02-currentmain-ac73420e/verify-v4-all-summary.json) is copied unchanged from run `run-20270102T120806Z-9826`: `status=pass`, 44 checks, 50 mock requests. Its PID is historical, not a live-resource claim. The absolute build-output path in `verify-v4-all.log` records the original run location; this committed summary remains readable after worktree cleanup.

## Per-ticket disposition

- BUG-0011: the original V3 production paths are absent from current main. Current production V4 has no `include!`, cross-directory `#[path]`, or glob `pub use`; the 11 production path mounts resolve to same-directory siblings. Maximum production file size is 448 lines. Ordinary inline `#[cfg(test)]` modules are not the original V3 mixed-responsibility defect. See the prior [structure receipt](2027-01-02-bug0011-current-v4-structure-verification.md). Source disposition: original anchors no longer applicable after V4 replacement. Root governance also passes now.
- BUG-0053: source defect fixed by PR #1142 and subsequent settlement work. Current public-entry replay confirms protocol terminal output, normal transport close, typed rate-limit cause, and unchanged precommit behavior. Historical RED and candidate GREEN remain under `evidence/2027-01-02-bug0053-main-2927b91d/`.
- BUG-0054: source defect fixed by PR #1144. The fresh receipts confirm typed durable lifecycle settlement for SSE error, committed read failure, and client disconnect; success still logs completed. Historical RED and GREEN remain under `evidence/2027-01-02-bug0054-durable-cause-rework/` and `evidence/2027-01-02-bug0054-tail-disconnect/`.
- BUG-0040: keep open for historical incident attribution. The [real same-entry Qwen pairing](2027-01-02-bug0040-same-entry-pairing.md) preserves the prompt and model and does not reproduce the original content mismatch. It is not the historical incident pair. The current port 10000 configuration declares only DeepSeek for its main route, so a new request naming Qwen there is not evidence of an isolated Qwen comparison or proof of a new model-routing defect.
- BUG-0048: keep open for A/B/D. Request-local zero-frame and abrupt-EOF failover is verified in [the retained probe](2027-01-02-bug0048-empty-failover-main-178b7517ce.md), but synthetic failover does not establish the original Dec 17 failure rate, relay/thinking causality, or an improvement after live capacity changes. The retained Jan 1 window is not the original incident window. Item C's requested health charging is superseded by active requirement `routecodex-provider-health-subsystem-removed` (created at requirements v55; health requirements revoked at v56-v58). Do not add health charging. Current V4 still has `HealthStore`, `CoolingDown`, and runtime cooldown writes (`v4/operators/v4-router/src/health_store.rs`, `v4/operators/v4-ontology/src/states/routing.rs`, `v4/skeleton/v4-runtime/src/driver_settle.rs:257-286`); removal is not complete and is not represented here as fixed.

## Source, installation, and production boundary

The installed `/Users/fanzhang/.local/bin/rccv4` is dated Jan 1 23:55 and lacks the `CLIENT_DISCONNECT` settlement marker present in this source build. The user's supervisor remains in place. No install or production restart was performed for this evidence refresh. Do not infer that production contains the merged fixes from a source replay. No synthetic receipt closes the historical 0040/0048 evidence gaps.
