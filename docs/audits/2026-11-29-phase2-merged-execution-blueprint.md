# RouteCodex V3 Phase 2 Merged Execution Blueprint (2026-11-29)

- **Worktree Baseline**: `origin/main` @ `5e82fa1442` (ancestor includes `8696da6d21`, PR #669 `P2-WS1`, PR #670, PR #671 `P2-WS2`, PR #672 `P2-WS3`).
- **Pre-Merged Overlaps**:
  - `WS-C.3` (`adaptive_concurrency.rs` & `transport_admission.rs` ablation into `in_flight_tracker.rs`): landed in PR #671.
  - `WS-C.5` (root `scripts/` orphan removal + `sharedmodule/` cleanup): mostly landed in PR #669; re-verify zero-ref remainder in WS-C.
  - `WS-C.2` (`shared.rs` ablation, `tool_markup/` unification, `hub_v1/` layering, initial relay plan-stop deduplication): landed in PR #672; complete full `relay_runtime_core` convergence + map/DAGPipe/script-path cleanups in WS-C.

## Hard Constraints & Safety Rails
1. Never run `rcc stop`, `rcc start`, `rcc restart`, `pkill`, `killall`, or touch `~/.rcc/` daemon.
2. All integration/black-box tests bind `127.0.0.1:0` with isolated `TempDir`.
3. Never create `tools/`, `docs/archive/`, `deprecated/`, `src/`, `bin/`, `*.bak`, or untracked unignored files.
4. Run Rust tests via `CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs ...`.

## Workstreams

### WS-A (P0): Authoritative Routing, Cooldown Revival, 30s Backoff Cap & 3-Failure Terminal
- **Anchors**:
  - `v3/crates/routecodex-v3-virtual-router/src/lib.rs` & `docs/architecture/v3-verification-map.yml`
  - `v3/crates/routecodex-v3-provider-responses/src/health.rs` (`complete_provider_business_recovery_success_with_permit`, `record_key_success`)
  - `v3/crates/routecodex-v3-provider-responses/src/health/runtime_projection.rs` (`complete_provider_probe_success_at_generation`)
  - `v3/crates/routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs`
  - `v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs` & `codecs/responses/responses_relay_runtime_inner.rs`
  - `v3/crates/routecodex-v3-error/src/lib.rs` (`V3ProviderTerminalDisposition::ProjectExternalHttp(witness)`)
  - `AGENTS.md`, `.appsdk/requirements.json`, `v3/crates/routecodex-v3-server/tests/no_response_adjudication_blackbox.rs`
- **Acceptance**:
  1. 4-level routing: non-`default` classification pool (tier priority DESC) -> `default` pool fallback -> cooldown pool revival rotation `(attempt_count ASC, cooldown_until_ms ASC, tier_rank DESC, effective_priority DESC)` for auto-cooldown-only candidates with request `attempt_count < 3`.
  2. Immediate atomic revival on `V3AttemptSuccessReceipt` regardless of `now_ms < blocked_until_ms` / `not_before_ms`: clear `provider_cooldown_probes`, `rate_limit_episode`, session `cooldowns`, `consecutive_failures`, reset `failure_streak = 0`, call `publish_availability_change()`.
  3. Unified Direct/Relay reselection (remove `.available == true`-only `remaining` filter in `direct_runtime_helpers.rs`), `0ms` round-1 healthy switching, `[1_000, 2_000, 5_000, 10_000, 20_000, 30_000]` ms backoff (30s cap, interruptible by `ClientDisconnect` & `residence_deadline`) on cooldown rotation / round 2-3 retries.
  4. Request-level `BTreeMap<String, u8>` keyed by `provider:interface:key:model`; terminate only when all tryable candidates reach `attempt_count >= 3`; project `V3ProviderTerminalDisposition::ProjectExternalHttp(witness)` when uncommitted and external HTTP witness exists, else close transport cleanly; ablate `precool_hold`.

### WS-B (P1): 4 Transparent-Proxy Protocol Bug Fixes (Red-Test First)
- **Anchors**:
  - `v3/crates/routecodex-v3-runtime/src/sse_object_pipeline.rs` (`SseObjectConsumerAction::RewriteData` multi-line `data:` deduplication)
  - `v3/crates/routecodex-v3-provider-responses/src/transport.rs` & `src/transport/websocket.rs` (`response.incomplete` as legal terminal)
  - `v3/crates/routecodex-v3-provider-responses/src/transport.rs` (`send_http` bounded first non-whitespace byte sniffing on HTTP 2xx)
  - `v3/crates/provider-compat-core/src/lib.rs` (`apply_glm_response_compat` preserve `message.content`, merge `tool_calls`, conditional `finish_reason`)
- **Acceptance**: Red test written and verified failing before each fix, then all green.

### WS-D: Control-Plane Concurrency & Silent-Failure Hardening
- **Anchors**:
  - `v3/crates/routecodex-v3-hooks/` (avoid holding core `Mutex` across blocking `wait_with_output()`)
  - `v3/crates/routecodex-v3-config-mgmt/` (atomic sequence + entropy temp names, ms+seq backup names, `sync_all()` revision snapshot before `rename`, remove `.ok()` error swallowing)
  - `v3/crates/routecodex-v3-provider-responses/src/health/persistence.rs` (structured warn + `.corrupt` backup on corrupt state)
  - `v3/crates/routecodex-v3-sample-capture/` (`sample_store.rs` enforce `0700`/`0600` permission check)
  - `v3/crates/routecodex-v3-lifecycle/` (`pid_scan.rs` refuse signal on empty/non-zero second `lsof`)

### WS-C: Skeleton Truth & Deep Code Ablation
- **Anchors**:
  - `v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/resource_hooks.rs` (ablate 30-slot `not_implemented_static_hook` ceremonial table)
  - `v3/crates/routecodex-v3-runtime/src/hub_v1/` (`relay_runtime_core.rs` convergence across `responses_relay_runtime*.rs`, `openai_chat_relay_runtime.rs`, `gemini_relay_runtime.rs`)
  - `docs/architecture/dagpipe/modules.json` (register `v3.managed_restart.graph.json`), `docs/architecture/v3-function-map.yml` (`v3/scripts/run-v3-cargo-test.mjs` path fix), `docs/architecture/v3-mainline-call-map.yml` (stale symbols)
  - `v3/crates/routecodex-v3-debug/src/observability_store.rs` -> `observability_store/{mod,schema,ingest,query_requests,query_usage,retention}.rs`
  - `v3/crates/routecodex-v3-server/src/console/impl_bulk.rs` -> split by subcommand & remove `#[allow(dead_code)]`
  - Remaining zero-ref `scripts/` verification & `git rm` + filesystem registry update.

### WS-E: Admin WebUI Modernization & Responsive Refactor (`v3/admin-webui/`)
- **Anchors**: `v3/admin-webui/app/views/usage.js`, `providers.js`, `styles.css`, `v3/admin-webui/tests/`
- **Acceptance**:
  1. Split `usage.js` and `providers.js` into single-responsibility submodules (`< 500` lines), refactor `styles.css` design tokens.
  2. Desktop (compact sidebar, global health/cooldown summary bar, right slide-out detail drawer) & mobile `< 768px` (bottom nav, high-density status cards instead of horizontal overflow tables, bottom sheet).
  3. Live per-identity health state, cooldown countdown, revival rank, and failure streak in `Providers` and `Dashboard`; all `v3/admin-webui/tests/` pass + new view assertions.

## Final Verification Gates
1. `npm run verify:repo-sanity && npm run verify:fs-governance`
2. `node v3/scripts/architecture/verify-v3-module-boundaries.mjs && node v3/scripts/architecture/run-declarative-gates.mjs`
3. `CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs --workspace`
4. All smoke tests in `v3/admin-webui/tests/`
