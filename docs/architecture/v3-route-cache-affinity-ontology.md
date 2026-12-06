# V3 Route Cache Affinity Ontology

Status: approved by user (2026-12-05) for Stage 1 live rollout and PR #728; binds sticky-cache-first routing and smooth request failover across `codex`, `dsh`, `claude code`, and `humanagent`.
Owner crates: `routecodex-v3-server`, `routecodex-v3-target`, `routecodex-v3-runtime`.
Verification gate: `node v3/scripts/run-v3-cargo-test.mjs -p routecodex-v3-server --test route_cache_affinity_public -- --nocapture`.

## Objects

### `v3.server.client_affinity_key`

- Definition: normalized control-plane session/conversation key extracted from client request headers, turn metadata, or body without mutating business payloads.
- Identity: `(listener_id, routing_group_id, normalized_session_key)`.
- Owner: `routecodex-v3-server` (`src/scope_metadata.rs`, `src/lib.rs`).
- Attributes: extraction precedence covering `codex`, `dsh`, `claude code`, and `humanagent`:
  1. `session_id` + `conversation_id`/`thread_id` (deduplicated when equal; combined as `session::conversation` when distinct to isolate concurrent conversations).
  2. Body `prompt_cache_key` (Responses/Codex/DSH/HumanAgent).
  3. Claude Code `metadata.user_id` (`_session_<id>` suffix or JSON `session_id`).
  4. Absent -> `request-local-{request_id}` (no cross-request stickiness).
- Perception: `resolve_client_affinity_session_id` unit tests and live request routing records.
- Must have: strict control-plane custody; zero mutation of business payload.
- Must not have: fabricated session identity for anonymous requests or leakage into provider wire payload.

### `v3.target.route_affinity_binding`

- Definition: listener-local sticky preference mapping a client affinity key to one complete concrete upstream identity.
- Identity:
  - Pool binding: `(listener_id, routing_group_id, pool_id, session_id) -> (provider_id, interface_id, auth_alias, model_id)`.
  - Cross-pool session binding: `(listener_id, routing_group_id, session_id) -> (provider_id, interface_id, auth_alias, model_id)`.
- Owner: `routecodex-v3-target` (`src/affinity.rs`, hosted inside `V3ActiveKeySelectionState`).
- Attributes: `mode` (`SessionCrossPool` default), `ttl_ms` (default 1,800,000 ms / 30 min), `max_entries` (default 4096), `last_success_ms`, `used_tick`.
- Perception: Target selection stability across repeated turns and cross-pool transitions (`thinking -> coding -> tools -> default`).
- Must have: complete four-tuple identity `(provider_id, interface_id, auth_alias, model_id)` and real-time TTL expiration.
- Must not have: persistence coupling to `active_keys` hold files or cross-listener sharing.

## Behaviors

### `v3.target.route_affinity_selection`

- Owner: `routecodex-v3-target` (`src/lib.rs`, `src/affinity.rs`).
- Precondition: Target has already filtered out unavailable, cooled, out-of-window, and excluded candidates and isolated the single highest available bucket (`tier`) for a non-`active_keys` pool.
- Input: `(listener_id, routing_group_id, pool_id, session_id, tier, now_ms)`.
- Output: one concrete candidate index inside `tier`:
  1. Non-expired pool binding present in `tier` (`PoolHit`).
  2. Non-expired session cross-pool binding present in `tier` when `mode == SessionCrossPool` (`CrossPoolHit`).
  3. Order-invariant Weighted Rendezvous Hashing (`choose_hrw_weighted`) over `(session_id, complete_identity, effective_weight_milli)` (`HrwAssigned`).
- Transition: `(highest_eligible_tier, affinity_key) -> (stable_candidate_selected)`.
- Effects: updates `used_tick` on hit; evicts expired entries on read.
- Perception: multi-turn public HTTP test (`route_cache_affinity_public`) proving 6/6 turns hit the exact same `provider:key:model` and smooth HTTP 200 failover when the bound candidate returns HTTP 500.
- Must have: smooth immediate failover to healthy siblings on upstream failure (request smoothness first).
- Must not have: cross-tier promotion, bypass of provider health cooldown, bypass of availability windows, or override of `active_keys` hold rules.

### `v3.runtime.route_affinity_commit`

- Owner: `routecodex-v3-runtime` (`src/provider_failure_runtime_policy.rs`, Direct and Relay accepted-success boundaries).
- Precondition: an upstream attempt has completed full response governance (`accepted_business_success`) for a client session (`is_client_session() == true`).
- Input: `(active_keys_state, failure_session_scope, selected_target, now_ms)`.
- Output: atomic update of pool binding and session last-success binding.
- Transition: `(accepted_business_success) -> (pool_binding_updated, session_last_success_updated)`.
- Effects: records new binding or refreshes `last_success_ms`; enforces LRU capacity bound.
- Perception: after failover onto a backup candidate succeeds, subsequent turns stick to the newly bound healthy candidate.
- Must have: commit strictly after accepted business success.
- Must not have: binding mutation on failed attempts, HTTP 4xx/5xx, empty responses, or client cancellation.

## Relations

### `v3.relation.affinity_subordinate_to_health_and_tier`

- From: `v3.target.route_affinity_binding`
- To: `v3.target.eligible_priority_bucket` (tier priority, provider health cooldown, availability window, `active_keys` hold)
- Kind: subordinate_constraint
- Direction: `eligibility_and_health -> route_affinity` (affinity selects only inside the already-eligible highest bucket)
- Cardinality: many-to-one
- Perception: injecting HTTP 500 or cooldown on the bound candidate immediately fails over to a healthy sibling without stalling.
- Must have: strict subordination to tier priority and health availability.
- Must not have: sticky pin blocking failover or promoting a lower tier.

### `v3.relation.affinity_control_plane_isolated`

- From: `v3.server.client_affinity_key`
- To: `v3.business.request_response_payload`
- Kind: strict_isolation
- Direction: control-plane only (zero payload tunneling)
- Cardinality: one-to-one per request
- Perception: provider wire payload and client response payload contain no RouteCodex affinity metadata.
- Must have: typed control-plane transport (`V3ProviderFailureSessionScope` + `V3ActiveKeySelectionContext`).
- Must not have: writing affinity state into request/response JSON payloads.
