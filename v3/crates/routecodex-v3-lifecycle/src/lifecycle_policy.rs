// @chip:circuit-pure
//! Pure zero-IO lifecycle control-plane policy.
//!
//! Owns the owned lifecycle resources and the discrete control decisions. Rows
//! are consumed by `routecodex_v3_fsm::select` / `decide_one`; IO, locks, and
//! persistence stay in the lifecycle thin shell. The managed-runtime transition
//! table is owned by `routecodex_v3_config::lifecycle_fsm` (`LIFECYCLE_FSM`).

use routecodex_v3_config::lifecycle_fsm::V3ManagedRunState;
use routecodex_v3_fsm::l0_chips::{eval_slice_flag_pla, V3L0FlagPlaRow};
use routecodex_v3_fsm::select;

use super::ControlOperation;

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
#[allow(dead_code)] // declarative resource inventory is exercised by policy tests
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

// ---------------------------------------------------------------------------
// Auth handle mode selection (declarative tables, zero branches)
// ---------------------------------------------------------------------------

/// Existence vector of the auth handle fields declared by one manifest entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AuthHandlePresence {
    pub oauth: bool,
    pub env: bool,
    pub token_file: bool,
    pub secret_file: bool,
    pub secret_key: bool,
    pub api_key: bool,
}

impl AuthHandlePresence {
    pub(crate) fn legacy_facts(&self) -> [bool; 5] {
        [
            self.env,
            self.token_file,
            self.secret_file,
            self.secret_key,
            self.api_key,
        ]
    }

    pub(crate) fn has_legacy_handle(&self) -> bool {
        self.legacy_facts().iter().any(|present| *present)
    }
}

/// Auth mode selected for one handle entry. `OAuth` is the control-plane
/// declaration; the remaining variants are the four legacy shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthHandleMode {
    OAuth,
    Env,
    TokenFile,
    SecretFileKey,
    ApiKey,
}

/// Explicit rejection of an handle entry that matches no declared mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthHandleRejection {
    Empty,
    OAuthMixed,
    InvalidShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthHandleFamily {
    OAuth,
    OAuthMixed,
    LegacyShape,
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthHandleLegacyShape {
    Env,
    TokenFile,
    SecretFileKey,
    ApiKey,
}

// @table:decisions object=AuthHandleFamily module=lifecycle
// facts: [oauth_declared, any_legacy_handle]
const AUTH_HANDLE_FAMILY_ROWS: &[V3L0FlagPlaRow<AuthHandleFamily>] = &[
    (&[Some(true), Some(true)], AuthHandleFamily::OAuthMixed),
    (&[Some(true), Some(false)], AuthHandleFamily::OAuth),
    (&[Some(false), Some(true)], AuthHandleFamily::LegacyShape),
    (&[Some(false), Some(false)], AuthHandleFamily::Empty),
];

// @table:decisions object=AuthHandleLegacyShape module=lifecycle
// facts: [env, token_file, secret_file, secret_key, api_key]
const AUTH_HANDLE_LEGACY_SHAPE_ROWS: &[V3L0FlagPlaRow<AuthHandleLegacyShape>] = &[
    (
        &[
            Some(true),
            Some(false),
            Some(false),
            Some(false),
            Some(false),
        ],
        AuthHandleLegacyShape::Env,
    ),
    (
        &[
            Some(false),
            Some(true),
            Some(false),
            Some(false),
            Some(false),
        ],
        AuthHandleLegacyShape::TokenFile,
    ),
    (
        &[
            Some(false),
            Some(false),
            Some(true),
            Some(true),
            Some(false),
        ],
        AuthHandleLegacyShape::SecretFileKey,
    ),
    (
        &[
            Some(false),
            Some(false),
            Some(false),
            Some(false),
            Some(true),
        ],
        AuthHandleLegacyShape::ApiKey,
    ),
];

// @table:decisions object=AuthHandleMode module=lifecycle
// columns: [family, legacy_shape, mode]
const AUTH_HANDLE_MODE_ROWS: &[(
    AuthHandleFamily,
    Option<AuthHandleLegacyShape>,
    Result<AuthHandleMode, AuthHandleRejection>,
)] = &[
    (AuthHandleFamily::OAuth, None, Ok(AuthHandleMode::OAuth)),
    (
        AuthHandleFamily::OAuthMixed,
        None,
        Err(AuthHandleRejection::OAuthMixed),
    ),
    (
        AuthHandleFamily::Empty,
        None,
        Err(AuthHandleRejection::Empty),
    ),
    (
        AuthHandleFamily::LegacyShape,
        Some(AuthHandleLegacyShape::Env),
        Ok(AuthHandleMode::Env),
    ),
    (
        AuthHandleFamily::LegacyShape,
        Some(AuthHandleLegacyShape::TokenFile),
        Ok(AuthHandleMode::TokenFile),
    ),
    (
        AuthHandleFamily::LegacyShape,
        Some(AuthHandleLegacyShape::SecretFileKey),
        Ok(AuthHandleMode::SecretFileKey),
    ),
    (
        AuthHandleFamily::LegacyShape,
        Some(AuthHandleLegacyShape::ApiKey),
        Ok(AuthHandleMode::ApiKey),
    ),
];

/// Resolve an handle existence vector to its declared auth mode.
/// Every unmatched combination is an explicit `InvalidShape` rejection.
pub(crate) fn auth_handle_mode(
    presence: AuthHandlePresence,
) -> Result<AuthHandleMode, AuthHandleRejection> {
    let family = eval_slice_flag_pla(
        AUTH_HANDLE_FAMILY_ROWS,
        &[presence.oauth, presence.has_legacy_handle()],
        "auth handle family PLA incomplete or ambiguous",
    )
    .map_err(|_| AuthHandleRejection::InvalidShape)?;
    let shape = eval_slice_flag_pla(
        AUTH_HANDLE_LEGACY_SHAPE_ROWS,
        &presence.legacy_facts(),
        "auth handle legacy shape PLA incomplete or ambiguous",
    )
    .ok();
    // 非 legacy 的族把形状列留空（通配）：OAuth/OAuthMixed/Empty 不参与形状匹配。
    select(AUTH_HANDLE_MODE_ROWS, |(row_family, row_shape, _)| {
        *row_family == family && row_shape.is_none_or(|required| Some(required) == shape)
    })
    .map(|(_, _, mode)| *mode)
    .unwrap_or(Err(AuthHandleRejection::InvalidShape))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_handle_mode_follows_declared_presence_table() {
        let mode = |oauth, env, token_file, secret_file, secret_key, api_key| {
            auth_handle_mode(AuthHandlePresence {
                oauth,
                env,
                token_file,
                secret_file,
                secret_key,
                api_key,
            })
        };
        assert_eq!(
            mode(true, false, false, false, false, false),
            Ok(AuthHandleMode::OAuth)
        );
        assert_eq!(
            mode(false, true, false, false, false, false),
            Ok(AuthHandleMode::Env)
        );
        assert_eq!(
            mode(false, false, true, false, false, false),
            Ok(AuthHandleMode::TokenFile)
        );
        assert_eq!(
            mode(false, false, false, true, true, false),
            Ok(AuthHandleMode::SecretFileKey)
        );
        assert_eq!(
            mode(false, false, false, false, false, true),
            Ok(AuthHandleMode::ApiKey)
        );
        assert_eq!(
            mode(false, false, false, false, false, false),
            Err(AuthHandleRejection::Empty)
        );
        assert_eq!(
            mode(true, false, false, false, false, true),
            Err(AuthHandleRejection::OAuthMixed)
        );
        assert_eq!(
            mode(false, false, false, true, false, false),
            Err(AuthHandleRejection::InvalidShape)
        );
        assert_eq!(
            mode(false, true, false, false, false, true),
            Err(AuthHandleRejection::InvalidShape)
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
