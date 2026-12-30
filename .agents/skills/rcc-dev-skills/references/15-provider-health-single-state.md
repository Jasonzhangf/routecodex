# Provider Request-Local Failure Failover Flow

## When

Use for any change touching provider failure handling, candidate exclusion/reselection, failover exhaustion, typed failure diagnostics, active-key/account rotation, or provider availability. Read the provider-failure clauses in [transparent proxy contract](../../../../docs/agent-routing/15-transparent-proxy-contract.md) before editing.

## Truth And Owner

- Request-local exclusion and candidate switching are owned by Runtime/Error over the expanded Target candidate set; a failed business attempt excludes the whole Provider ID (all keys, models, interfaces) for the current request only.
- Target expands candidates and reselects only inside the selected target; declared tiers, pools, default pool, `enabled`, priority and routing configuration are the only provider-scope eligibility.
- Provider failures stay in the typed Error chain and request-scoped observability records. The final or only eligible Provider failure keeps the real Provider HTTP error internal and terminates the request transport per `routecodex-client-provider-error-decoupling`.
- Active-key/account rotation queue state is listener-local and independent of request-local Provider exclusion.

## Change Rules

- There is no cross-request provider health subsystem. Do not reintroduce a health state store, four-state machine, failure-disposition table, cooldown, recovery trial, probing, persistence, probe ladder, score/EWMA, correlation signature, account-rotation health sync, admin cooldown/probe action, or `provider.health.enabled` config.
- User authoring exposes no provider health switch. Unknown/retired health fields (`provider.health.*`, `health_policy`, `provider_error_action_policy`, `provider_error_default_path`, semantic error policy) must stay rejected fail-fast; do not add compatibility fallback or shadow state.
- Failed-attempt diagnostics are request-scoped only. They never become a second eligibility source, never block later requests, and never mutate provider configuration.
- Non-provider errors (client malformed, cancel, local response-processing, observation/persistence failures) stay outside provider failure classification and never exclude a Provider.
- Physical cleanup belongs in the same single-switch change: remove old modules, types, config fields, tests, and map bindings; update architecture maps and rendered caller-flow surfaces rather than leaving parallel owners.

## Verify

Run the mapped gates for the changed surface, at minimum:

```bash
CARGO_NET_OFFLINE=true cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-config --test config_v3_contract
npm run verify:v3-architecture-ci
npm run verify:fallback-hardcode
npm run verify:agent-p0-payload-control-guard
npm run verify:agent-contract-drift
```

Runtime-path changes additionally follow [运行验收](50-rcc-config-ssot.md): build, install, one formal `rccv3 restart`, listener health checks, and same-entry replay. Pure documentation/Skill changes only check affected content, references, and governance gates.

## Anti-Patterns

- Adding a cross-request health score, EWMA, cooldown, recovery trial, probe ladder, or rescue loop.
- Reconstructing provider failure policy in Target, Server, Admin, SSE, or business payload from HTTP status or debug text.
- Persisting request-local failure exclusions across requests or listeners.
- Leaving old config fields accepted/ignored or keeping old health modules behind a compatibility branch.
