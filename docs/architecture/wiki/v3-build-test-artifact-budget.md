# V3 Build Test Artifact Budget

## Contract

The RouteCodex-owned V3 Cargo test target has a 2 GiB steady-state allocation budget. The build-tooling owner removes test-owned outputs after every canonical V3 Cargo test and retains reusable dependency artifacts while they fit inside that budget. An explicit `CARGO_TARGET_DIR` is namespaced under `routecodex-v3-test`, so cleanup cannot remove unrelated workspace artifacts. When the idle retained cache stays above 2 GiB, the wrapper fails closed with exit 86 and preserves the shared Cargo test profile instead of clearing it; an active external builder defers cache maintenance while preserving the completed test result.

The canonical lock records both PID and process-start identity. Acquisition derives the current wrapper identity without process enumeration and removes the lock directory if owner initialization fails. Inspection normalizes `ps` output under the `C` locale before comparing identities. A matching live process keeps ownership; a dead process or a reused PID makes the lock stale and reclaimable. If a restricted environment denies inspection of another live process's start identity, exclusivity is retained only for a bounded lease.

```mermaid
flowchart LR
  A[V3BuildTest01CommandAccepted] --> B[V3BuildTest02ArtifactsProduced]
  B --> C[V3BuildTest03OwnedArtifactsReleased]
  C --> D[V3BuildTest04BudgetVerified]
```

## Ownership

- Command and cleanup owner: `v3/scripts/run-v3-cargo-test.mjs`.
- Direct Cargo test runner: `v3/scripts/cargo-test-artifact-runner.mjs`.
- Profile owner: `v3/Cargo.toml`.
- Module registry: `docs/architecture/v3-build-tool-module-registry.yml`.

## Allowed Cleanup

- Test executables emitted by the current Cargo invocation.
- Matching test dep-info and `rcgu.o` intermediates whose filenames match executables reported by this invocation.

The shared Cargo test profile is never cleared automatically, even when the retained
cache exceeds 2 GiB and no other V3 builder is active. Reclaiming it is an explicit
operator action.

Active-builder detection binds the untruncated `ps ucomm` executable identity (`cargo`
or `rustc`) separately from its argument string. It first inventories PID and executable
identity, then streams the full command only for candidate Cargo or rustc PIDs, so
unrelated long argv never enters the wrapper buffer. This prevents macOS `comm` path
truncation from hiding a real builder, while a parent shell or npm command that merely
names a later Cargo command cannot block the current wrapper's own terminal cleanup.

## Forbidden Cleanup

- Reusable dependency `rlib`, `rmeta`, proc-macro, fingerprint, or build-script artifacts while the cache is within budget.
- Timestamp-new object files, runtime source, payload, control-plane resources, installed releases, live samples, another invocation's artifacts, or any artifact outside the RouteCodex-owned target namespace.

## Failure

After owned cleanup, allocation above 2 GiB is a build failure that exits 86 and
reports the reclaim command. The shared test profile stays intact. An active V3 builder
defers cache maintenance instead, so the completed test result is preserved. A failed
builder scan fails cleanup explicitly and never proceeds to profile eviction. There is
no silent success, runtime fallback, or payload-side compensation.
