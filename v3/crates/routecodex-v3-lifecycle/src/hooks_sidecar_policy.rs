// @chip:circuit-pure
//! Pure zero-IO lifecycle hooks sidecar policy.
//!
//! The runtime selection is declared by the hooks install record and resolved
//! through a decision table. Process launch, lifecycle bookkeeping, and socket
//! cleanup stay in the `hooks_sidecar` shell.

use routecodex_v3_fsm::select;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HooksRuntimeMode {
    InternalHooksd,
    LegacySupervisor,
}

/// Mode used when the install record omits `hooks_runtime`.
pub(crate) const DEFAULT_HOOKS_RUNTIME_MODE: HooksRuntimeMode = HooksRuntimeMode::InternalHooksd;

// The legacy external supervisor is reachable only through an explicit
// install-record declaration; runtime selection must not be inferred from
// which binary happens to exist in the bin directory.
// @table:decisions object=HooksRuntimeMode module=lifecycle
const HOOKS_RUNTIME_MODES: &[(&str, HooksRuntimeMode)] = &[
    ("internal_hooksd", HooksRuntimeMode::InternalHooksd),
    ("legacy_supervisor", HooksRuntimeMode::LegacySupervisor),
];

/// Resolve an explicitly declared `hooks_runtime` value, or `None` when the
/// declaration is unsupported.
pub(crate) fn declared_hooks_runtime_mode(mode: &str) -> Option<HooksRuntimeMode> {
    select(HOOKS_RUNTIME_MODES, |(row_mode, _)| *row_mode == mode)
        .map(|(_, runtime_mode)| *runtime_mode)
}

// @table:decisions object=HooksRuntimeBackend module=lifecycle
const HOOKS_RUNTIME_BACKENDS: &[(HooksRuntimeMode, bool)] = &[
    (HooksRuntimeMode::InternalHooksd, true),
    (HooksRuntimeMode::LegacySupervisor, false),
];

/// Whether a declared runtime mode launches the internal hooksd binary
/// instead of the legacy external supervisor.
pub(crate) fn hooks_runtime_mode_uses_internal_hooksd(mode: HooksRuntimeMode) -> bool {
    select(HOOKS_RUNTIME_BACKENDS, |(row_mode, _)| *row_mode == mode)
        .is_some_and(|(_, internal_hooksd)| *internal_hooksd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_runtime_modes_resolve_from_table() {
        assert_eq!(
            declared_hooks_runtime_mode("internal_hooksd"),
            Some(HooksRuntimeMode::InternalHooksd)
        );
        assert_eq!(
            declared_hooks_runtime_mode("legacy_supervisor"),
            Some(HooksRuntimeMode::LegacySupervisor)
        );
        assert_eq!(declared_hooks_runtime_mode("external"), None);
        assert_eq!(DEFAULT_HOOKS_RUNTIME_MODE, HooksRuntimeMode::InternalHooksd);
    }
}
