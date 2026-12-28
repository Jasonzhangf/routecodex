# Provider Health Single-State / Single-Table Flow

## When

Use for any change touching provider health, cooldown, recovery trial, failure disposition, provider-health config, admin cooldown/probe views, or provider failure projection. Read [single-state design](../../../../docs/design/v3-provider-health-single-state-design.md) and the provider-health clauses in [transparent proxy contract](../../../../docs/agent-routing/15-transparent-proxy-contract.md) before editing.

## Truth And Owner

- Resource truth: `v3.provider.health_state` in `docs/architecture/v3-resource-operation-map.yml`.
- Feature bindings: query `v3.provider_key_health_model_granularity` and `v3.provider_health_persistence_isolation` in the four V3 maps before editing.
- Unique state/table/persistence owner: `v3/crates/routecodex-v3-provider-responses/src/health/single_state.rs` and `V3ProviderHealthStore` in `health.rs`.
- Runtime consumes typed store/disposition results; Target reads scheduling/availability projections only; Admin and diagnostics read or issue declared manual operations only. Error keeps non-provider failure and terminal projection ownership.

## Change Rules

- Keep exactly one four-state machine (`Healthy / Cooling / Probing / Blocked`) and one exhaustive `V3_PROVIDER_FAILURE_DISPOSITION_TABLE`. Every `FailureKind` must have exactly one row; callers must not re-derive policy from raw status, adapter constants, or a second health score.
- Health identity is listener/provider/interface/auth_alias/model plus optional session. Parent rows are hard constraints; session rows may only narrow them. `Auth`/`QuotaBilling` block at parent scope; other rows use their declared `SelfKey` scope.
- Recovery is business-request-owned: `Cooling` expiry becomes `Probing`, the first eligible business request may acquire one trial, success returns `Healthy`, failure applies row backoff, cancellation only releases ownership. Do not add background half-open/probe loops or automatic recovery requests. Diagnostic/admin probes are observation-only.
- User authoring exposes only `provider.health.enabled`. Retired health tuning fields, `error.provider_error_action_policy`, `provider_error_default_path`, provider `semantic_error_policy`, internal `health_policy`, and legacy policy matching must stay deleted and fail-fast; do not add compatibility fallback or shadow state.
- Non-provider errors (client malformed, cancel, local response-processing, observation/persistence failures) never enter the disposition table and never mutate provider health. Preserve transparent-proxy status/SSE/final-candidate-health-neutral contracts.
- Physical cleanup belongs in the same single-switch change: remove old modules, types, config fields, tests, and map bindings; update architecture maps, Ontology, rendered caller-flow surfaces, and verification metadata rather than leaving parallel owners.

## Verify

Run the mapped gates for the changed surface, at minimum:

```bash
npm run test:v3-provider-health-contract
CARGO_NET_OFFLINE=true cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-config --test config_v3_contract
npm run verify:v3-architecture-ci
npm run verify:fallback-hardcode
npm run verify:agent-p0-payload-control-guard
npm run verify:agent-contract-drift
```

Runtime-path changes additionally follow [运行验收](50-rcc-config-ssot.md): build, install, one formal `rccv3 restart`, listener health checks, and same-entry replay. Pure documentation/Skill changes only check affected content, references, and governance gates.

## Anti-Patterns

- Adding a second score, EWMA, stage, correlation, session/auth-key/global cooldown, probe ladder, or rescue loop beside the single state store.
- Reconstructing health policy in Runtime, Target, Server, Admin, SSE, or business payload from HTTP status or debug text.
- Leaving old config fields accepted/ignored or keeping old matching/probe modules behind a compatibility branch.
- Letting diagnostic/admin probes or persistence failures mutate health or settle a business recovery trial.