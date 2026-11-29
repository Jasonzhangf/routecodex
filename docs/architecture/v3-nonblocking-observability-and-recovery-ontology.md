# V3 Non-Blocking Observability and Post-Selection Recovery Ontology

Status: approved for implementation; binds non-blocking observability/WebUI isolation and Direct post-selection provider recovery.
Owner feature: `v3.operation_runner.nonblocking_observability_and_recovery`.

## Objects

### `v3.observability.side_effect_record`

- Definition: advisory timing, WebUI observability store, or route-policy commit side effect emitted during server startup or request/response execution.
- Identity: `(listener_scope, request_id, side_effect_kind)`.
- Owner: `routecodex-v3-server` (WebUI/startup) and `routecodex-v3-runtime` (`runtime_timing`, `route_policy_pending`).
- Attributes: non-fatal status, diagnostic message, optional sample path.
- Perception: stderr/diagnostic warning log and preserved business response.
- Must have: explicit failure log when a side effect fails.
- Must not have: authority to abort server startup, abort an in-flight request, or discard a completed business response.

### `v3.direct.post_selection_request_attempt`

- Definition: provider-specific request projection, wire encoding, transport construction, and auth binding executed after `V3Target10ConcreteProviderSelected` inside `execute_v3_direct_runtime_kernel_core`.
- Identity: `(request_id, attempt_ordinal, selected_candidate)`.
- Owner: `routecodex-v3-runtime` (`kernel/v3_direct_core.rs`).
- Attributes: selected candidate identity, typed `V3Error01SourceRaised` on failure.
- Perception: `Error01..05` transition, candidate exclusion/switch, and `provider_failure_events` observability.
- Must have: routing through the typed error-decision and provider-switch loop when remaining eligible candidates exist.
- Must not have: premature session termination on the first candidate when untried candidates remain.

## Behaviors

### `v3.observability.nonblocking_failure_isolation`

- Owner: `routecodex-v3-server` and `routecodex-v3-runtime`.
- Precondition: business listener binding succeeds or provider attempt produces a deliverable business result.
- Input: non-fatal observability, WebUI store, timing, or route-policy commit error.
- Output: diagnostic warning logged; startup or business response continues uninterrupted.
- Transition: `(business_ready, side_effect_error) -> (business_delivered, side_effect_degraded, warning_logged)`.
- Effects: emits diagnostic log; never mutates business payload or status.
- Perception: business listener `/health` ok and client receives completed response.
- Must have: explicit diagnostic warning instead of silent `let _ =` or fatal `?`.
- Must not have: `std::io::Error` or `V3RelayCoreError` propagation that drops business listeners or responses.

### `v3.direct.post_selection_error_recovery`

- Owner: `routecodex-v3-runtime` (`kernel/v3_direct_core.rs`).
- Precondition: `plan_execution` has selected a concrete provider candidate inside the Direct attempt loop.
- Input: failure in `run_request_projection`, `run_provider_transport`, `provider_wire_protocol_for_selected_candidate`, `bind_v3_selected_business_auth_kind`, or `provider_transport_handoff_scope`.
- Output: typed `Error01 -> Error05` evaluation; switches to next eligible candidate when recoverable, or terminates cleanly on exhaustion.
- Transition: `(candidate_selected, request_build_error) -> (candidate_excluded, next_candidate_selected | exhausted_terminal, error_chain_recorded)`.
- Effects: updates `failed_candidates` and `provider_failure_events` via the shared Direct policy owner.
- Perception: retry/failover onto next candidate or `V3Error06ClientProjected` on exhaustion.
- Must have: uniform error-chain handling matching Relay `handle_provider_request_failure!`.
- Must not have: direct `return source_failure_output(...)` bypassing candidate reselection.

## Relations

### `v3.relation.observability_subordinate_to_business`

- From: `v3.observability.side_effect_record`
- To: `v3.direct.post_selection_request_attempt`
- Kind: advisory_only
- Direction: `observability -> business_lifecycle` (zero blocking back-edge)
- Cardinality: many-to-one
- Perception: business completion succeeds even when advisory side effects degrade.
- Must have: strict non-blocking isolation.
- Must not have: fatal error propagation from advisory side effects into business control flow.
