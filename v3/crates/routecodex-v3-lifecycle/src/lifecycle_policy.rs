// @chip:circuit-pure
//! Pure zero-IO lifecycle control-plane policy.
//!
//! Owns the declared transitions for the managed runtime instance and the
//! restart-transfer / active-key-startup handoff, the owned lifecycle resources,
//! and the discrete control decisions. Rows are consumed by
//! `routecodex_v3_fsm::select` / `decide_one`; IO, locks, and persistence stay
//! in the lifecycle thin shell.

#![allow(dead_code)] // declarative transition/resource tables are exercised by policy tests

use routecodex_v3_config::lifecycle_fsm::V3ManagedRunState;
use routecodex_v3_fsm::l0_chips::{eval_slice_flag_pla, V3L0FlagPlaRow};
use routecodex_v3_fsm::select;

use super::ControlOperation;

// ---------------------------------------------------------------------------
// Managed runtime instance state machine (`V3ManagedRunState`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeTransition {
    from: V3ManagedRunState,
    op: &'static str,
    guard: &'static str,
    to: V3ManagedRunState,
    emit: &'static str,
}

// @table:transitions object=ManagedRuntimeInstance module=lifecycle initial=Starting terminal=Stopped,Failed
const MANAGED_RUNTIME_TRANSITIONS: &[RuntimeTransition] = &[
    RuntimeTransition {
        from: V3ManagedRunState::Starting,
        op: "adopt_startup",
        guard: "startup records and identity verified",
        to: V3ManagedRunState::Running,
        emit: "runtime.became_running",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Running,
        op: "restart_accepted",
        guard: "identity verified and restart plan bound",
        to: V3ManagedRunState::Starting,
        emit: "runtime.restart_planned",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Running,
        op: "stop_signal",
        guard: "managed runtime handle retained",
        to: V3ManagedRunState::Stopping,
        emit: "runtime.stopping",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Starting,
        op: "stop_signal",
        guard: "managed runtime handle retained",
        to: V3ManagedRunState::Stopping,
        emit: "runtime.stopping",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Stopping,
        op: "shutdown_complete",
        guard: "server shutdown and hooks sidecar cleanup settled",
        to: V3ManagedRunState::Stopped,
        emit: "runtime.stopped",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Running,
        op: "release_final_listener",
        guard: "listener release reports the final listener complete",
        to: V3ManagedRunState::Stopping,
        emit: "runtime.released_final_listener",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Running,
        op: "release_nonfinal_listener",
        guard: "other business listeners remain retained",
        to: V3ManagedRunState::Running,
        emit: "runtime.released_listener_ports",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Starting,
        op: "runtime_failure",
        guard: "non-recoverable control or transport failure persisted",
        to: V3ManagedRunState::Failed,
        emit: "runtime.failed",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Running,
        op: "runtime_failure",
        guard: "non-recoverable control or transport failure persisted",
        to: V3ManagedRunState::Failed,
        emit: "runtime.failed",
    },
    RuntimeTransition {
        from: V3ManagedRunState::Stopping,
        op: "runtime_failure",
        guard: "failure persisted after the shutdown attempt",
        to: V3ManagedRunState::Failed,
        emit: "runtime.failed",
    },
];

/// Look up the declared target state for a managed runtime transition.
pub(crate) fn runtime_transition_target(
    from: V3ManagedRunState,
    op: &str,
) -> Option<V3ManagedRunState> {
    select(MANAGED_RUNTIME_TRANSITIONS, |row| {
        row.from == from && row.op == op
    })
    .map(|row| row.to)
}

// ---------------------------------------------------------------------------
// Restart-transfer / active-key-startup handoff state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartTransferHandoffState {
    /// Transfer record exists but no prepared handoffs (pre-adoption interval).
    PreAdoption,
    /// Staged declaration and front/provider handoff written for the exec child.
    Staged,
    /// Adoption published the replacement instance and settled the successor.
    Adopted,
    /// Handoff rejected before exec; original owner retained.
    Rejected,
    /// Exited predecessor recovery reconciled and disposed the handoff.
    Reconciled,
    /// Verified transfer leaf retired after adoption or abandonment.
    Retired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HandoffTransition {
    from: RestartTransferHandoffState,
    op: &'static str,
    guard: &'static str,
    to: RestartTransferHandoffState,
    emit: &'static str,
}

// @table:transitions object=RestartTransferHandoff module=lifecycle initial=PreAdoption terminal=Rejected,Retired,Reconciled
const RESTART_TRANSFER_HANDOFF_TRANSITIONS: &[HandoffTransition] = &[
    HandoffTransition {
        from: RestartTransferHandoffState::PreAdoption,
        op: "bind_accepted_owner",
        guard: "transfer matches the accepted owner-bound plan",
        to: RestartTransferHandoffState::Staged,
        emit: "handoff.owner_bound",
    },
    HandoffTransition {
        from: RestartTransferHandoffState::Staged,
        op: "exec_adoption",
        guard: "staged declaration and transition records verified",
        to: RestartTransferHandoffState::Adopted,
        emit: "handoff.adopted",
    },
    HandoffTransition {
        from: RestartTransferHandoffState::Staged,
        op: "rejected_before_exec",
        guard: "peer disconnect, unexpected input, or existing handoff",
        to: RestartTransferHandoffState::Rejected,
        emit: "handoff.rejected",
    },
    HandoffTransition {
        from: RestartTransferHandoffState::PreAdoption,
        op: "verified_abandonment",
        guard: "owner dead and unchanged with no prepared handoffs",
        to: RestartTransferHandoffState::Retired,
        emit: "handoff.retired",
    },
    HandoffTransition {
        from: RestartTransferHandoffState::PreAdoption,
        op: "exited_owner_recovery",
        guard: "interrupted legacy transfer or exact exited handoff reconciled",
        to: RestartTransferHandoffState::Reconciled,
        emit: "handoff.reconciled",
    },
    HandoffTransition {
        from: RestartTransferHandoffState::Adopted,
        op: "transfer_closed",
        guard: "verified transfer leaf removed after previous-owner cleanup",
        to: RestartTransferHandoffState::Retired,
        emit: "handoff.transfer_closed",
    },
];

/// Look up the declared handoff target for a restart-transfer transition.
pub(crate) fn handoff_transition_target(
    from: RestartTransferHandoffState,
    op: &str,
) -> Option<RestartTransferHandoffState> {
    select(RESTART_TRANSFER_HANDOFF_TRANSITIONS, |row| {
        row.from == from && row.op == op
    })
    .map(|row| row.to)
}

// ---------------------------------------------------------------------------
// Owned lifecycle resources
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LifecycleResourceRule {
    resource: &'static str,
    owner: &'static str,
    concurrency_rule: &'static str,
    acquire_at: &'static str,
    release_at: &'static str,
    recovery: &'static str,
}

// @table:resources module=lifecycle
const LIFECYCLE_RESOURCES: &[LifecycleResourceRule] = &[
    LifecycleResourceRule {
        resource: "control_socket",
        owner: "managed runtime control loop (Server listener)",
        concurrency_rule: "one Unix listener per instance identity; control frames serialized by run_managed_control_loop",
        acquire_at: "startup bind before accepting control frames",
        release_at: "shutdown/adoption closeout: close_failed_startup_control_files, remove_managed_control, cleanup_previous_exec_restart_owner",
        recovery: "unowned or stale socket reaped by reap_unowned_managed_control_socket; identity mismatch refuses takeover",
    },
    LifecycleResourceRule {
        resource: "control_plane_instance_dir",
        owner: "managed runtime instance",
        concurrency_rule: "private 0o700 directory per instance; ensure_private_dir",
        acquire_at: "exec target preparation or adoption ensure_private_dir",
        release_at: "instance retirement after the transfer settles",
        recovery: "orphan config absence observed by the watchdog; records verified before cleanup",
    },
    LifecycleResourceRule {
        resource: "pid_cache",
        owner: "active managed generation",
        concurrency_rule: "one PID cache per instance; owner-bound start_nonce and process-start token",
        acquire_at: "startup, exec adoption, successor normalization",
        release_at: "settled terminal cleanup: remove_settled_pid_cache; previous owner cleanup",
        recovery: "cache_authorizes_control_origin gates retained custody; retained_control link traces the predecessor",
    },
    LifecycleResourceRule {
        resource: "staged_restart_declaration",
        owner: "restart plan / exec attempt",
        concurrency_rule: "single staged declaration per target; must match the replacement image",
        acquire_at: "restart handoff staging writes the staged declaration atomically",
        release_at: "adoption renames it to instance.json; failed-startup remove_exact_staged_declaration",
        recovery: "staged-vs-target identity check before rename or removal; mismatched record retained",
    },
    LifecycleResourceRule {
        resource: "previous_release_restart_transfer",
        owner: "PreviousReleaseRestartGuard (owner-bound transfer)",
        concurrency_rule: "one transfer record per target dir; guard verifies the record unchanged before removal",
        acquire_at: "prepare_previous_release_restart_transfer or bind the accepted owner",
        release_at: "adoption closeout (close_verified_restart_transfer), guard drop/reject, verified retirement",
        recovery: "changed transfer is retained rather than deleted; live or changed owner refuses retirement",
    },
    LifecycleResourceRule {
        resource: "recover_control_operation_lock",
        owner: "exited-owner recovery reconciliation",
        concurrency_rule: "one recover-control lock per predecessor dir; RAII OperationLock",
        acquire_at: "legacy/interrupted transfer reconciliation before touching predecessor evidence",
        release_at: "reconciliation completion (OperationLock drop)",
        recovery: "stale records independently verified before retirement; locked predecessor must match the retained generation",
    },
    LifecycleResourceRule {
        resource: "front_control_handoff",
        owner: "active-key control custody",
        concurrency_rule: "one front handoff per instance; retained controls persist pending descriptors",
        acquire_at: "staged exec handoff or retained custody persist_retained_front_control_handoff",
        release_at: "successful disposition, failed-startup retire, recovery cleanup of the handoff leaf",
        recovery: "retained handoff keeps pending controls actionable; validate_managed_startup on read",
    },
    LifecycleResourceRule {
        resource: "provider_transport_handoff",
        owner: "provider transport checkpoint set",
        concurrency_rule: "one provider handoff per transition; exclusive_handoff_location forbids presence at both ends",
        acquire_at: "restart handoff staging",
        release_at: "adoption rename to the successor; recovery provider removal",
        recovery: "exclusive location guard rejects both-locations presence; unverified predecessor checkpoint refuses adoption",
    },
];

// ---------------------------------------------------------------------------
// Discrete control decisions
// ---------------------------------------------------------------------------

// @table:decisions object=ControlClientDisconnectKind module=lifecycle
const CONTROL_CLIENT_DISCONNECT_KINDS: &[(std::io::ErrorKind, bool)] = &[
    (std::io::ErrorKind::BrokenPipe, true),
    (std::io::ErrorKind::UnexpectedEof, true),
    (std::io::ErrorKind::ConnectionReset, true),
];

/// Whether a control-stream IO error ends the client connection without
/// escalating into a managed-runtime failure.
pub(crate) fn control_client_disconnect_kind(kind: std::io::ErrorKind) -> bool {
    select(CONTROL_CLIENT_DISCONNECT_KINDS, |(row_kind, _)| {
        *row_kind == kind
    })
    .is_some_and(|(_, disconnect)| *disconnect)
}

// @table:decisions object=ControlOperationResponseState module=lifecycle
const CONTROL_OPERATION_RESPONSE_STATE: &[(ControlOperation, V3ManagedRunState)] = &[
    (ControlOperation::Stop, V3ManagedRunState::Stopping),
    (ControlOperation::Restart, V3ManagedRunState::Starting),
    (ControlOperation::Status, V3ManagedRunState::Running),
    (ControlOperation::ReleasePorts, V3ManagedRunState::Running),
];

/// Declared response state for a verified control operation.
pub(crate) fn control_operation_response_state(op: ControlOperation) -> V3ManagedRunState {
    select(CONTROL_OPERATION_RESPONSE_STATE, |(row_op, _)| {
        *row_op == op
    })
    .map(|(_, state)| *state)
    .unwrap_or(V3ManagedRunState::Running)
}

// @table:decisions object=ReleasePortsListenerSettlement module=lifecycle
const RELEASE_PORTS_LISTENER_SETTLEMENT: &[(bool, V3ManagedRunState)] = &[
    (true, V3ManagedRunState::Stopping),
    (false, V3ManagedRunState::Running),
];

/// Settlement state after releasing listener ports.
pub(crate) fn release_listener_settlement_state(final_listener: bool) -> V3ManagedRunState {
    select(RELEASE_PORTS_LISTENER_SETTLEMENT, |(row_final, _)| {
        *row_final == final_listener
    })
    .map(|(_, state)| *state)
    .unwrap_or(V3ManagedRunState::Running)
}

// @table:decisions object=BusinessListenerScope module=lifecycle
const BUSINESS_LISTENER_SCOPE: &[(&str, bool)] = &[("admin_webui", false)];

/// Whether a listener declaration belongs to a business listener set.
pub(crate) fn is_business_listener_scope(server_id: &str) -> bool {
    select(BUSINESS_LISTENER_SCOPE, |(row_id, _)| *row_id == server_id)
        .is_none_or(|(_, business)| *business)
}

// @table:decisions object=PreviousOwnerEligibility module=lifecycle
// facts: [same_instance_id, config_path_match, listeners_overlap, listeners_exact]
const PREVIOUS_OWNER_ELIGIBILITY_ROWS: &[V3L0FlagPlaRow<bool>] = &[
    (&[Some(true), None, None, None], false),
    (&[Some(false), None, None, Some(true)], true),
    (&[Some(false), Some(true), Some(true), Some(false)], true),
    (&[Some(false), Some(true), Some(false), Some(false)], false),
    (&[Some(false), Some(false), Some(true), Some(false)], false),
    (&[Some(false), Some(false), Some(false), Some(false)], false),
];

/// Whether a published predecessor is eligible to serve as the restart owner.
pub(crate) fn previous_owner_eligible(
    same_id: bool,
    config_match: bool,
    overlap: bool,
    exact: bool,
) -> bool {
    eval_slice_flag_pla(
        PREVIOUS_OWNER_ELIGIBILITY_ROWS,
        &[same_id, config_match, overlap, exact],
        "previous owner eligibility PLA incomplete or ambiguous",
    )
    .unwrap_or(false)
}

// @table:decisions object=ExitedHandoffReconciliation module=lifecycle
// facts: [listeners_available, interrupted_legacy_transfer, exact_exited_handoff]
const EXITED_HANDOFF_RECONCILIATION_ROWS: &[V3L0FlagPlaRow<bool>] = &[
    (&[Some(false), None, None], false),
    (&[Some(true), Some(true), None], true),
    (&[Some(true), Some(false), Some(true)], true),
    (&[Some(true), Some(false), Some(false)], false),
];

/// Whether an exited handoff still needs predecessor reconciliation.
pub(crate) fn exited_handoff_requires_reconciliation(
    listeners_available: bool,
    interrupted_legacy: bool,
    exact_exited: bool,
) -> bool {
    eval_slice_flag_pla(
        EXITED_HANDOFF_RECONCILIATION_ROWS,
        &[listeners_available, interrupted_legacy, exact_exited],
        "exited handoff reconciliation PLA incomplete or ambiguous",
    )
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_transitions_walk_declared_legal_edges() {
        for row in MANAGED_RUNTIME_TRANSITIONS {
            assert_eq!(
                runtime_transition_target(row.from, row.op),
                Some(row.to),
                "declared edge {row:?} must resolve"
            );
        }
        let terminals = [V3ManagedRunState::Stopped, V3ManagedRunState::Failed];
        for terminal in terminals {
            assert!(
                MANAGED_RUNTIME_TRANSITIONS
                    .iter()
                    .all(|row| row.from != terminal),
                "terminal {terminal:?} has no outgoing transition"
            );
        }
        assert!(
            runtime_transition_target(V3ManagedRunState::Stopped, "restart_accepted").is_none()
        );
    }

    #[test]
    fn handoff_transitions_walk_declared_legal_edges() {
        for row in RESTART_TRANSFER_HANDOFF_TRANSITIONS {
            assert_eq!(
                handoff_transition_target(row.from, row.op),
                Some(row.to),
                "declared handoff edge {row:?} must resolve"
            );
        }
        let terminals = [
            RestartTransferHandoffState::Rejected,
            RestartTransferHandoffState::Retired,
            RestartTransferHandoffState::Reconciled,
        ];
        for terminal in terminals {
            assert!(
                RESTART_TRANSFER_HANDOFF_TRANSITIONS
                    .iter()
                    .all(|row| row.from != terminal),
                "terminal handoff {terminal:?} has no outgoing transition"
            );
        }
        assert!(
            handoff_transition_target(RestartTransferHandoffState::Retired, "exec_adoption")
                .is_none()
        );
    }

    #[test]
    fn resources_declare_owner_acquire_release_and_recovery() {
        assert!(!LIFECYCLE_RESOURCES.is_empty());
        for row in LIFECYCLE_RESOURCES {
            assert!(!row.resource.is_empty());
            assert!(!row.owner.is_empty());
            assert!(!row.concurrency_rule.is_empty());
            assert!(!row.acquire_at.is_empty());
            assert!(!row.release_at.is_empty());
            assert!(!row.recovery.is_empty());
        }
    }

    #[test]
    fn previous_owner_eligibility_follows_declared_truth_table() {
        assert!(!previous_owner_eligible(true, true, true, true));
        assert!(previous_owner_eligible(false, false, false, true));
        assert!(previous_owner_eligible(false, true, true, false));
        assert!(!previous_owner_eligible(false, true, false, false));
        assert!(!previous_owner_eligible(false, false, true, false));
        assert!(!previous_owner_eligible(false, false, false, false));
    }

    #[test]
    fn exited_handoff_reconciliation_follows_declared_truth_table() {
        assert!(!exited_handoff_requires_reconciliation(false, true, true));
        assert!(exited_handoff_requires_reconciliation(true, true, false));
        assert!(exited_handoff_requires_reconciliation(true, false, true));
        assert!(!exited_handoff_requires_reconciliation(true, false, false));
    }

    #[test]
    fn control_decisions_match_declared_kinds_and_states() {
        assert!(control_client_disconnect_kind(
            std::io::ErrorKind::BrokenPipe
        ));
        assert!(control_client_disconnect_kind(
            std::io::ErrorKind::UnexpectedEof
        ));
        assert!(control_client_disconnect_kind(
            std::io::ErrorKind::ConnectionReset
        ));
        assert!(!control_client_disconnect_kind(
            std::io::ErrorKind::Interrupted
        ));
        assert_eq!(
            control_operation_response_state(ControlOperation::Stop),
            V3ManagedRunState::Stopping
        );
        assert_eq!(
            control_operation_response_state(ControlOperation::Restart),
            V3ManagedRunState::Starting
        );
        assert_eq!(
            release_listener_settlement_state(true),
            V3ManagedRunState::Stopping
        );
        assert_eq!(
            release_listener_settlement_state(false),
            V3ManagedRunState::Running
        );
        assert!(!is_business_listener_scope("admin_webui"));
        assert!(is_business_listener_scope("api"));
    }
}
