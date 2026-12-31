use super::account_rotation_chip::{
    decide_dispatch_action, decide_stream_failure_action, DispatchOutcomeKind,
    ObserveDispatchAction, ObserveDispatchRule, UpstreamStreamFailureAction,
    UpstreamStreamFailureRule, OBSERVE_DISPATCH_RULES, STREAM_ROTATION_OBSERVED_STAGES,
    UPSTREAM_STREAM_FAILURE_RULES,
};
use crate::execution_control::V3RequestExecutionControl;
use routecodex_v3_config::table_fsm::DecisionError;
use routecodex_v3_provider_responses::transport_handoff::{
    V3ProviderTransportSendGuard, V3ProviderTransportSendGuardError,
    V3ProviderTransportSendGuardStage,
};
use routecodex_v3_provider_responses::{
    V3ProviderError, V3ProviderKeyRef, V3ProviderResp14Raw, V3Transport13ResponsesRequest,
};
use routecodex_v3_target::{
    V3ActiveKeySelectionState, V3Target09CandidateSetExpanded, V3Target10ConcreteProviderSelected,
    V3TargetSchedulingReader,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;

// @table:decisions object=AccountRotationBackfillSkipScope module=failure-policy
const ACCOUNT_ROTATION_BACKFILL_SKIP_SCOPES: &[(&str, bool)] = &[
    ("provider_blocked_until_restart", false),
    ("provider_manual_block", false),
    ("provider_health_cooling", true),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountRotationBackfillAction {
    KeepOrder,
    EvictUnavailable,
}

#[derive(Debug, Clone, Copy)]
struct AccountRotationBackfillRule {
    has_unavailable_in_window: Option<bool>,
    has_available_standby: Option<bool>,
    action: AccountRotationBackfillAction,
}

// @table:decisions object=AccountRotationBackfill module=failure-policy
const ACCOUNT_ROTATION_BACKFILL_RULES: &[AccountRotationBackfillRule] = &[
    AccountRotationBackfillRule {
        has_unavailable_in_window: Some(false),
        has_available_standby: None,
        action: AccountRotationBackfillAction::KeepOrder,
    },
    AccountRotationBackfillRule {
        has_unavailable_in_window: Some(true),
        has_available_standby: Some(false),
        action: AccountRotationBackfillAction::KeepOrder,
    },
    AccountRotationBackfillRule {
        has_unavailable_in_window: Some(true),
        has_available_standby: Some(true),
        action: AccountRotationBackfillAction::EvictUnavailable,
    },
];

// @table:decisions object=AccountRotationDeadAccountHttpStatus module=failure-policy
const ACCOUNT_ROTATION_DEAD_ACCOUNT_HTTP_STATUSES: &[u16] = &[401, 403];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountRotationMultiSlotEvictAction {
    Noop,
    EvictToTail,
}

#[derive(Debug, Clone, Copy)]
struct AccountRotationMultiSlotEvictRule {
    is_multi_slot: bool,
    is_dead_account_http_status: bool,
    action: AccountRotationMultiSlotEvictAction,
}

// @table:decisions object=AccountRotationMultiSlotEvict module=failure-policy
const ACCOUNT_ROTATION_MULTI_SLOT_EVICT_RULES: &[AccountRotationMultiSlotEvictRule] = &[
    AccountRotationMultiSlotEvictRule {
        is_multi_slot: false,
        is_dead_account_http_status: false,
        action: AccountRotationMultiSlotEvictAction::Noop,
    },
    AccountRotationMultiSlotEvictRule {
        is_multi_slot: false,
        is_dead_account_http_status: true,
        action: AccountRotationMultiSlotEvictAction::Noop,
    },
    AccountRotationMultiSlotEvictRule {
        is_multi_slot: true,
        is_dead_account_http_status: false,
        action: AccountRotationMultiSlotEvictAction::Noop,
    },
    AccountRotationMultiSlotEvictRule {
        is_multi_slot: true,
        is_dead_account_http_status: true,
        action: AccountRotationMultiSlotEvictAction::EvictToTail,
    },
];

fn decide_multi_slot_evict(
    is_multi_slot: bool,
    is_dead_account_http_status: bool,
) -> AccountRotationMultiSlotEvictAction {
    routecodex_v3_config::table_fsm::decide_one(
        ACCOUNT_ROTATION_MULTI_SLOT_EVICT_RULES,
        |row| {
            row.is_multi_slot == is_multi_slot
                && row.is_dead_account_http_status == is_dead_account_http_status
        },
        |row| row.action,
    )
    .expect("AccountRotationMultiSlotEvict table must cover all boolean combinations")
}

fn decide_backfill_action(
    rules: &[AccountRotationBackfillRule],
    has_unavailable_in_window: bool,
    has_available_standby: bool,
) -> Result<AccountRotationBackfillAction, DecisionError> {
    routecodex_v3_config::table_fsm::decide_one(
        rules,
        |row| {
            row.has_unavailable_in_window
                .is_none_or(|required| required == has_unavailable_in_window)
                && row
                    .has_available_standby
                    .is_none_or(|required| required == has_available_standby)
        },
        |row| row.action,
    )
}

pub(crate) fn reconcile_unavailable_rotation_windows<R: V3TargetSchedulingReader>(
    expanded: &V3Target09CandidateSetExpanded,
    scheduling: &R,
    active_keys: Option<&V3ActiveKeySelectionState>,
    now_ms: u64,
) {
    let Some(keys) = active_keys else {
        return;
    };
    if expanded.account_rotation_initial_aliases.is_empty() {
        return;
    }
    for provider_id in expanded.account_rotation_initial_aliases.keys() {
        let distinct_aliases: BTreeSet<&str> = expanded
            .candidates
            .iter()
            .filter(|c| c.provider_id == *provider_id)
            .map(|c| c.auth_alias.as_str())
            .collect();
        for _ in 0..distinct_aliases.len() {
            let preview =
                keys.preview_provider_accounts(std::iter::once(provider_id), Instant::now());
            let Some(selection) = preview.get(provider_id) else {
                break;
            };
            let multi_slot = selection.active_size() > 1;
            let mut alias_states: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
            for c in expanded
                .candidates
                .iter()
                .filter(|c| c.provider_id == *provider_id)
            {
                let proj = scheduling.scheduling_projection_for_interface(
                    V3ProviderKeyRef::new(&c.provider_id, &c.auth_alias, &c.model_id),
                    &c.interface_id,
                    c.priority,
                    c.weight,
                    now_ms,
                );
                let skip = proj.blocked_scopes.iter().any(|scope| {
                    routecodex_v3_config::table_fsm::select(
                        ACCOUNT_ROTATION_BACKFILL_SKIP_SCOPES,
                        |&(tag, req_multi)| tag == scope.as_str() && (!req_multi || multi_slot),
                    )
                    .is_some()
                });
                let entry = alias_states
                    .entry(c.auth_alias.as_str())
                    .or_insert((false, true));
                entry.0 = true;
                entry.1 &= skip;
            }
            let unavailable: BTreeSet<&str> = alias_states
                .into_iter()
                .filter_map(|(alias, (seen, all_skipped))| (seen && all_skipped).then_some(alias))
                .collect();
            let active_set: BTreeSet<&str> = selection
                .active_aliases()
                .iter()
                .map(String::as_str)
                .collect();
            let dead_in_window = selection
                .active_aliases()
                .iter()
                .map(String::as_str)
                .find(|alias| unavailable.contains(alias));
            let has_available_standby = distinct_aliases
                .iter()
                .any(|alias| !active_set.contains(alias) && !unavailable.contains(alias));
            let action = decide_backfill_action(
                ACCOUNT_ROTATION_BACKFILL_RULES,
                dead_in_window.is_some(),
                has_available_standby,
            )
            .expect("account rotation backfill table must resolve uniquely");
            if action != AccountRotationBackfillAction::EvictUnavailable {
                break;
            }
            let Some(dead_alias) = dead_in_window else {
                break;
            };
            if !keys.evict_provider_account_to_tail(provider_id, dead_alias) {
                break;
            }
        }
    }
}

pub(crate) fn dispatch_started(rotation_started: Option<&AtomicBool>) -> bool {
    rotation_started.is_none_or(|started| started.load(Ordering::Acquire))
}

pub(crate) fn bind_dispatch(
    request: V3Transport13ResponsesRequest,
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&Arc<V3ActiveKeySelectionState>>,
    control: &V3RequestExecutionControl,
) -> (V3Transport13ResponsesRequest, Option<Arc<AtomicBool>>) {
    let (Some(keys), Some(selection)) = (keys, &selected.account_rotation) else {
        control.begin_actual_send();
        return (request, None);
    };
    let keys = Arc::clone(keys);
    let selection = selection.clone();
    let started = Arc::new(AtomicBool::new(false));
    let sent = Arc::clone(&started);
    let guard =
        V3ProviderTransportSendGuard::new(move |_stage: V3ProviderTransportSendGuardStage| {
            if !keys.begin_provider_account_dispatch(&selection, Instant::now()) {
                return Err(V3ProviderTransportSendGuardError {
                    reason: "provider account selection changed".into(),
                });
            }
            sent.store(true, Ordering::Release);
            Ok(())
        });
    (request.with_send_guard(guard), Some(started))
}

pub(crate) fn observe_dispatch_result(
    result: &mut Result<V3ProviderResp14Raw, V3ProviderError>,
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&V3ActiveKeySelectionState>,
    control: &V3RequestExecutionControl,
    rotation_started: Option<&AtomicBool>,
) -> Result<bool, String> {
    observe_dispatch_result_with_rules(
        OBSERVE_DISPATCH_RULES,
        result,
        selected,
        keys,
        control,
        rotation_started,
    )
}

fn observe_dispatch_result_with_rules(
    rules: &[ObserveDispatchRule],
    result: &mut Result<V3ProviderResp14Raw, V3ProviderError>,
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&V3ActiveKeySelectionState>,
    control: &V3RequestExecutionControl,
    rotation_started: Option<&AtomicBool>,
) -> Result<bool, String> {
    let not_sent = matches!(result, Err(V3ProviderError::NotSent { .. }));
    let started = rotation_started.is_some_and(|flag| flag.load(Ordering::Acquire));
    let has_rotation_context =
        selected.account_rotation.is_some() && keys.is_some() && rotation_started.is_some();
    let outcome = match result {
        Ok(_) => DispatchOutcomeKind::Ok,
        Err(error) if should_rotate(error) => DispatchOutcomeKind::ErrRotate,
        Err(_) => DispatchOutcomeKind::ErrNoRotate,
    };
    let action = decide_dispatch_action(rules, not_sent, started, has_rotation_context, outcome)
        .map_err(|error| format!("account rotation observe dispatch policy: {error:?}"))?;

    match action {
        ObserveDispatchAction::CancelRecoveryTrialAndSkip => Ok(false),
        ObserveDispatchAction::ContinueWithoutRotation { begin_actual_send } => {
            if begin_actual_send {
                control.begin_actual_send();
            }
            Ok(true)
        }
        ObserveDispatchAction::AttachSseObserver => {
            control.begin_actual_send();
            if let Ok(raw) = result {
                let control = control.clone();
                raw.observe_sse_errors(move |error| {
                    if should_rotate(error) {
                        control.record_upstream_stream_rotation_failure();
                    }
                });
            }
            Ok(true)
        }
        ObserveDispatchAction::RecordFailureAndRotate => {
            control.begin_actual_send();
            control.record_dispatched_provider_failure(&selected.candidate.provider_id);
            if let (Some(selection), Some(keys)) = (&selected.account_rotation, keys) {
                keys.advance_provider_account_after_failure(selection);
                let http_status = result.as_ref().err().and_then(provider_error_http_status);
                let is_dead_account_http_status = http_status.is_some_and(|status| {
                    routecodex_v3_config::table_fsm::select(
                        ACCOUNT_ROTATION_DEAD_ACCOUNT_HTTP_STATUSES,
                        |&code| code == status,
                    )
                    .is_some()
                });
                if decide_multi_slot_evict(selection.active_size() > 1, is_dead_account_http_status)
                    == AccountRotationMultiSlotEvictAction::EvictToTail
                    && keys.evict_provider_account_to_tail(
                        selection.provider_id(),
                        &selected.candidate.auth_alias,
                    )
                {
                    eprintln!(
                        "[account-rotation] provider={} evicted auth_alias={} to tail after HTTP {}",
                        selection.provider_id(),
                        selected.candidate.auth_alias,
                        http_status.unwrap_or(0)
                    );
                }
            }
            Ok(true)
        }
        ObserveDispatchAction::RecordFailureOnly => {
            control.begin_actual_send();
            control.record_dispatched_provider_failure(&selected.candidate.provider_id);
            Ok(true)
        }
    }
}

pub(super) fn provider_error_http_status(error: &V3ProviderError) -> Option<u16> {
    crate::provider_http_witness::external_http_witness_from_provider_error(error)
        .map(|witness| witness.status())
}

fn should_rotate(error: &V3ProviderError) -> bool {
    let http = crate::provider_http_witness::external_http_witness_from_provider_error(error);
    let application_code = match error {
        V3ProviderError::WebSocketProviderEvent { code, .. } => code.as_deref(),
        _ => None,
    };
    let network = matches!(
        error,
        V3ProviderError::Transport { .. }
            | V3ProviderError::SseBodyRead { .. }
            | V3ProviderError::WebSocketTransport { .. }
    );
    routecodex_v3_error::is_v3_account_rotation_failure(http.as_ref(), application_code, network)
}

pub(crate) fn observe_upstream_stream_failure(
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&V3ActiveKeySelectionState>,
    control: Option<&V3RequestExecutionControl>,
    source: &routecodex_v3_error::V3Error01SourceRaised,
) {
    observe_upstream_stream_failure_with_rules(
        UPSTREAM_STREAM_FAILURE_RULES,
        selected,
        keys,
        control,
        source,
    )
    .expect("account rotation stream failure policy must resolve uniquely");
}

fn observe_upstream_stream_failure_with_rules(
    rules: &[UpstreamStreamFailureRule],
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&V3ActiveKeySelectionState>,
    control: Option<&V3RequestExecutionControl>,
    source: &routecodex_v3_error::V3Error01SourceRaised,
) -> Result<(), DecisionError> {
    let has_context = selected.account_rotation.is_some() && keys.is_some() && control.is_some();
    let stream_rotation_flag = has_context
        && control
            .expect("has_context guarantees control")
            .take_upstream_stream_rotation_failure();
    let is_provider_failure =
        source.source_kind == routecodex_v3_error::V3ErrorSourceKind::ProviderFailure;
    let is_observed_stage = routecodex_v3_config::table_fsm::contains_key(
        STREAM_ROTATION_OBSERVED_STAGES,
        source.source_stage,
    );
    let is_empty_response = source.code == "provider_response_empty";
    let action = decide_stream_failure_action(
        rules,
        [
            has_context,
            stream_rotation_flag,
            is_provider_failure,
            is_observed_stage,
            is_empty_response,
        ],
    )?;
    if action == UpstreamStreamFailureAction::RecordFailureAndAdvanceAccount {
        if let (Some(selection), Some(keys), Some(control)) =
            (&selected.account_rotation, keys, control)
        {
            control.record_dispatched_provider_failure(&selected.candidate.provider_id);
            keys.advance_provider_account_after_failure(selection);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    use routecodex_v3_error::{
        build_v3_error_01_source_raised, V3ErrorSourceKind, V3ProviderFailureSessionScope,
    };
    use routecodex_v3_provider_responses::{V3ProviderHttpFailure, V3ProviderResp14Raw};
    use routecodex_v3_target::{V3TargetInterpreter, V3TargetOccurrence};

    fn rotation_selected() -> (
        routecodex_v3_config::V3Config05ManifestPublished,
        V3Target10ConcreteProviderSelected,
        V3ActiveKeySelectionState,
    ) {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.main]
bind = "127.0.0.1"
port = 4444
routing_group = "main"
endpoints = ["responses"]
[servers.main.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.rot]
type = "responses"
base_url = "https://example.invalid/v1"
default_model = "m1"
account_rotation = { members = ["ak1", "ak2"] }
auth = { type = "api_key", entries = [
  { alias = "ak1", api_key = "k1" },
  { alias = "ak2", api_key = "k2" }
] }
[providers.rot.models.m1]
wire_name = "m1"
[route_groups.main.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "rot", model = "m1", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap();
        let keys = V3ActiveKeySelectionState::default();
        keys.configure_provider_accounts(&manifest.providers);
        let hit = crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
            &manifest,
            "main",
            "responses",
            "/v1/responses",
            &serde_json::json!({"model": "m1", "input": "hello"}),
            0,
        )
        .unwrap();
        let interp = V3TargetInterpreter::default();
        let expanded = interp
            .expand_candidates(&manifest, interp.classify_kind(hit), 0)
            .unwrap();
        let candidate = expanded
            .candidates
            .iter()
            .find(|c| c.auth_alias == "ak1")
            .unwrap()
            .clone();
        let preview =
            keys.preview_provider_accounts([candidate.provider_id.clone()].iter(), Instant::now());
        let selected = V3Target10ConcreteProviderSelected {
            occurrence: V3TargetOccurrence {
                pool_id: "default".into(),
                tier_index: 0,
                plan_index: 0,
            },
            route: expanded.route,
            candidate,
            candidate_count: 2,
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
            active_selection: None,
            account_rotation: preview.get("rot").cloned(),
            selected_via_auto_cooldown_revival: false,
        };
        let _ = V3ProviderFailureSessionScope::new("main", "main", "rot-test").unwrap();
        (manifest, selected, keys)
    }

    #[test]
    fn account_rotation_runtime_tables_mutate_behavior_and_reject_conflicts_without_writes() {
        let (manifest, selected, keys) = rotation_selected();
        let rot_ids = [String::from("rot")];
        let control = V3RequestExecutionControl::from_manifest(&manifest, "main").unwrap();
        let started = AtomicBool::new(true);
        let mut err_result: Result<V3ProviderResp14Raw, V3ProviderError> =
            Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: "req-1".into(),
                    provider_id: "rot".into(),
                    status: 401,
                    headers: Vec::new(),
                    body: b"unauthorized".to_vec(),
                    body_read_failure: None,
                }),
            });

        // Conflict fails cleanly without mutating control or keys.
        let mut conflict_dispatch = OBSERVE_DISPATCH_RULES.to_vec();
        let dup_dispatch = *conflict_dispatch
            .iter()
            .find(|r| r.fact == "started_rotation_err_rotate")
            .unwrap();
        conflict_dispatch.push(dup_dispatch);
        let err = observe_dispatch_result_with_rules(
            &conflict_dispatch,
            &mut err_result,
            &selected,
            Some(&keys),
            &control,
            Some(&started),
        )
        .unwrap_err();
        assert!(err.contains("Ambiguous"), "{err}");
        assert!(!control.is_provider_excluded("rot"));
        assert_eq!(
            keys.preview_provider_accounts(rot_ids.iter(), Instant::now())["rot"].alias(),
            "ak1"
        );

        // Mutating ErrRotate row to RecordFailureOnly prevents advancing account rotation.
        let mut mutated_dispatch = OBSERVE_DISPATCH_RULES.to_vec();
        mutated_dispatch
            .iter_mut()
            .find(|r| r.fact == "started_rotation_err_rotate")
            .unwrap()
            .action = ObserveDispatchAction::RecordFailureOnly;
        assert!(observe_dispatch_result_with_rules(
            &mutated_dispatch,
            &mut err_result,
            &selected,
            Some(&keys),
            &control,
            Some(&started),
        )
        .unwrap());
        assert!(control.is_provider_excluded("rot"));
        assert_eq!(
            keys.preview_provider_accounts(rot_ids.iter(), Instant::now())["rot"].alias(),
            "ak1"
        );

        // Stream failure table: conflict fails cleanly without advancing or recording exclusion.
        let control2 = V3RequestExecutionControl::from_manifest(&manifest, "main").unwrap();
        control2.record_upstream_stream_rotation_failure();
        let source = build_v3_error_01_source_raised(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "provider_response_sse_stream",
            "stream failed",
        );
        let mut conflict_stream = UPSTREAM_STREAM_FAILURE_RULES.to_vec();
        conflict_stream.push(conflict_stream[5]);
        assert_eq!(
            observe_upstream_stream_failure_with_rules(
                &conflict_stream,
                &selected,
                Some(&keys),
                Some(&control2),
                &source,
            ),
            Err(DecisionError::Ambiguous)
        );
        assert!(!control2.is_provider_excluded("rot"));
        assert_eq!(
            keys.preview_provider_accounts(rot_ids.iter(), Instant::now())["rot"].alias(),
            "ak1"
        );

        // Mutating stream failure row to Ignore skips recording failure and rotating account.
        control2.record_upstream_stream_rotation_failure();
        let mut mutated_stream = UPSTREAM_STREAM_FAILURE_RULES.to_vec();
        mutated_stream
            .iter_mut()
            .find(|r| r.fact == "rotatable_upstream_stream_failure")
            .unwrap()
            .action = UpstreamStreamFailureAction::Ignore;
        observe_upstream_stream_failure_with_rules(
            &mutated_stream,
            &selected,
            Some(&keys),
            Some(&control2),
            &source,
        )
        .unwrap();
        assert!(!control2.is_provider_excluded("rot"));
        assert_eq!(
            keys.preview_provider_accounts(rot_ids.iter(), Instant::now())["rot"].alias(),
            "ak1"
        );
    }

    #[test]
    #[ignore = "provider health cross-request cooldown was removed"]
    fn blocked_auth_failure_labels_blocked_and_evicts_sliding_window_account_to_tail() {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.main]
bind = "127.0.0.1"
port = 4444
routing_group = "main"
endpoints = ["responses"]
[servers.main.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.rot]
type = "responses"
base_url = "https://example.invalid/v1"
default_model = "m1"
account_rotation = { members = ["k1", "k2", "k3"], active_size = 2 }
auth = { type = "api_key", entries = [
  { alias = "k1", api_key = "s1" },
  { alias = "k2", api_key = "s2" },
  { alias = "k3", api_key = "s3" }
] }
[providers.rot.models.m1]
wire_name = "m1"
[route_groups.main.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "rot", model = "m1", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap();
        let keys = V3ActiveKeySelectionState::default();
        keys.configure_provider_accounts(&manifest.providers);
        let health =
            crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth::from_manifest_for_tests(&manifest);
        let scope = V3ProviderFailureSessionScope::new("main", "main", "blocked-evict").unwrap();
        let hit = crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
            &manifest,
            "main",
            "responses",
            "/v1/responses",
            &serde_json::json!({"model": "m1", "input": "hello"}),
            0,
        )
        .unwrap();
        let interp = V3TargetInterpreter::default();
        let expanded = interp
            .expand_candidates(&manifest, interp.classify_kind(hit), 0)
            .unwrap();
        for (alias, status) in [("k1", 401u16), ("k2", 403u16)] {
            let preview =
                keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now());
            let candidate = expanded
                .candidates
                .iter()
                .find(|c| c.auth_alias == alias)
                .unwrap()
                .clone();
            let selected = V3Target10ConcreteProviderSelected {
                occurrence: V3TargetOccurrence {
                    pool_id: "default".into(),
                    tier_index: 0,
                    plan_index: 0,
                },
                route: expanded.route.clone(),
                candidate,
                candidate_count: 3,
                unavailable_candidates: Vec::new(),
                attempts: 1,
                default_floor_protected: false,
                active_selection: None,
                account_rotation: preview["rot"].for_alias(alias),
                selected_via_auto_cooldown_revival: false,
            };
            let source = routecodex_v3_error::build_v3_error_01_source_raised_external(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderReqOutbound09TransportRequest",
                format!("provider_http_{status}"),
                format!("provider returned HTTP {status}"),
                routecodex_v3_error::V3ExternalErrorLink {
                    kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
                    status: Some(status),
                    code: Some(format!("HTTP_{status}")),
                    message: Some(format!("HTTP {status}")),
                    provider_id: Some("rot".into()),
                    upstream_request_id: None,
                },
            );
            let availability = health.session_bound_availability(&scope);
            let mut trace = Vec::new();
            let settled = crate::provider_failure_runtime_policy::settle_v3_provider_failure_outer(
                crate::provider_failure_runtime_policy::V3SharedOuterFailureSettlementInput {
                    manifest: Some(&manifest),
                    captured_target_09: Some(&expanded),
                    allow_route_reexpansion: false,
                    failure_session_scope: &scope,
                    provider_health: &health,
                    availability: &availability,
                    recovery_control: None,
                    selected: &selected,
                    active_keys: Some(&keys),
                    deterministic_sample: 0,
                    source_stage: "V3ProviderReqOutbound09TransportRequest",
                    error_type: Some(&format!("provider_http_{status}")),
                    message: &format!("provider returned HTTP {status}"),
                    attempt_source: source,
                    normalize_active_key_dispatched: None,
                    observe_stream_rotation_failure: false,
                    is_real_http_failure: true,
                    provider_http_status: Some(status),
                    witness: None,
                    body_read_failure: None,
                    transport_timed_out: false,
                    require_terminal_or_reselect: false,
                    record_error_chain_trace: false,
                    failure_now_ms: 1_000,
                    trace: &mut trace,
                },
            )
            .unwrap_or_else(|_| panic!("outer failure settlement failed"));
            assert_eq!(settled.health_record.state, "blocked");
        }
        let after = keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now());
        assert_eq!(after["rot"].active_aliases(), &["k3", "k1"]);
    }

    #[test]
    fn multi_slot_http_401_and_403_evict_alias_to_tail_and_persist() {
        let dir = std::env::temp_dir().join(format!(
            "routecodex-v3-401-403-evict-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("account-rotation-0.0.0.0_4444.json");
        let (manifest, expanded, _, _, _) = expand_rotation_manifest(2, &["k1", "k2", "k3"]);
        let keys = Arc::new(V3ActiveKeySelectionState::from_file(&state_path).unwrap());
        keys.configure_provider_accounts(&manifest.providers);
        let control = V3RequestExecutionControl::for_isolated_tests();
        let make_selected = |alias: &str| {
            let preview =
                keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now());
            let candidate = expanded
                .candidates
                .iter()
                .find(|c| c.auth_alias == alias)
                .unwrap()
                .clone();
            V3Target10ConcreteProviderSelected {
                occurrence: V3TargetOccurrence {
                    pool_id: "default".into(),
                    tier_index: 0,
                    plan_index: 0,
                },
                route: expanded.route.clone(),
                candidate,
                candidate_count: 3,
                unavailable_candidates: Vec::new(),
                attempts: 1,
                default_floor_protected: false,
                active_selection: None,
                account_rotation: preview["rot"].for_alias(alias),
                selected_via_auto_cooldown_revival: false,
            }
        };
        let make_err =
            |req_id: &str, status: u16| -> Result<V3ProviderResp14Raw, V3ProviderError> {
                Err(V3ProviderError::HttpStatus {
                    response: Box::new(V3ProviderHttpFailure {
                        request_id: req_id.into(),
                        provider_id: "rot".into(),
                        status,
                        headers: Vec::new(),
                        body: Vec::new(),
                        body_read_failure: None,
                    }),
                })
            };
        let started = AtomicBool::new(true);

        // HTTP 503 must NOT evict in a multi-slot pool.
        observe_dispatch_result(
            &mut make_err("req-503", 503),
            &make_selected("k1"),
            Some(keys.as_ref()),
            &control,
            Some(&started),
        )
        .unwrap();
        assert_eq!(
            keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now())["rot"]
                .active_aliases(),
            &["k1", "k2"]
        );

        // HTTP 401 evicts k1 to tail and persists.
        observe_dispatch_result(
            &mut make_err("req-401", 401),
            &make_selected("k1"),
            Some(keys.as_ref()),
            &control,
            Some(&started),
        )
        .unwrap();
        assert_eq!(
            keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now())["rot"]
                .active_aliases(),
            &["k2", "k3"]
        );
        let raw_after_401: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(
            raw_after_401["account_rotations"]["rot"],
            serde_json::json!(["k2", "k3", "k1"])
        );

        // HTTP 403 evicts k2 to tail and persists.
        observe_dispatch_result(
            &mut make_err("req-403", 403),
            &make_selected("k2"),
            Some(keys.as_ref()),
            &control,
            Some(&started),
        )
        .unwrap();
        assert_eq!(
            keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now())["rot"]
                .active_aliases(),
            &["k3", "k1"]
        );

        let reloaded = V3ActiveKeySelectionState::from_file(&state_path).unwrap();
        reloaded.configure_provider_accounts(&manifest.providers);
        assert_eq!(
            reloaded.preview_provider_accounts([String::from("rot")].iter(), Instant::now())["rot"]
                .active_aliases(),
            &["k3", "k1"]
        );
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(
            raw["account_rotations"]["rot"],
            serde_json::json!(["k3", "k1", "k2"])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn expand_rotation_manifest(
        active_size: usize,
        members: &[&str],
    ) -> (
        routecodex_v3_config::V3Config05ManifestPublished,
        V3Target09CandidateSetExpanded,
        V3ActiveKeySelectionState,
        crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth,
        V3ProviderFailureSessionScope,
    ) {
        let entries = members
            .iter()
            .map(|a| format!(r#"{{ alias = "{a}", api_key = "s-{a}" }}"#))
            .collect::<Vec<_>>()
            .join(", ");
        let member_list = members
            .iter()
            .map(|a| format!(r#""{a}""#))
            .collect::<Vec<_>>()
            .join(", ");
        let source = format!(
            r#"
version = 3
[servers.main]
bind = "127.0.0.1"
port = 4444
routing_group = "main"
endpoints = ["responses"]
[servers.main.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.rot]
type = "responses"
base_url = "https://example.invalid/v1"
default_model = "m1"
account_rotation = {{ members = [{member_list}], active_size = {active_size} }}
auth = {{ type = "api_key", entries = [{entries}] }}
[providers.rot.models.m1]
wire_name = "m1"
[route_groups.main.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "rot", model = "m1", priority = 1 }}]
"#
        );
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
        let keys = V3ActiveKeySelectionState::default();
        keys.configure_provider_accounts(&manifest.providers);
        let health =
            crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth::from_manifest_for_tests(&manifest);
        let scope = V3ProviderFailureSessionScope::new("main", "main", "reconcile-test").unwrap();
        let hit = crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
            &manifest,
            "main",
            "responses",
            "/v1/responses",
            &serde_json::json!({"model": "m1", "input": "hello"}),
            0,
        )
        .unwrap();
        let interp = V3TargetInterpreter::default();
        let expanded = interp
            .expand_candidates(&manifest, interp.classify_kind(hit), 0)
            .unwrap();
        (manifest, expanded, keys, health, scope)
    }

    fn record_http_status(
        _health: &crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth,
        _alias: &str,
        _status: u16,
        _now_ms: u64,
    ) {
    }

    #[test]
    #[ignore = "provider health cross-request cooldown was removed"]
    fn reconcile_rotation_windows_backfills_blocked_and_multi_slot_cooling_but_respects_single_slot_cooling(
    ) {
        // Table conflict returns Ambiguous without mutating state.
        let mut conflict = ACCOUNT_ROTATION_BACKFILL_RULES.to_vec();
        conflict.push(conflict[2]);
        assert_eq!(
            decide_backfill_action(&conflict, true, true),
            Err(DecisionError::Ambiguous)
        );

        let interp = V3TargetInterpreter::default();

        // Multi-slot: 4 pre-blocked members in front of [g1, g2] are evicted until g1/g2 enter.
        let (_, expanded, keys, health, scope) =
            expand_rotation_manifest(2, &["d1", "d2", "d3", "d4", "g1", "g2"]);
        for alias in ["d1", "d2", "d3", "d4"] {
            record_http_status(&health, alias, 401, 1_000);
        }
        let avail = health.session_bound_availability(&scope);
        let active_ctx = routecodex_v3_target::V3ActiveKeySelectionContext {
            state: &keys,
            listener_id: "main",
            excluded: &BTreeSet::new(),
            session_id: None,
        };
        let selected =
            crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global_and_skips(
                &interp,
                expanded,
                &scope,
                &avail,
                &health,
                None,
                None,
                1_000,
                0,
                Some(&active_ctx),
            )
            .unwrap();
        assert!(matches!(
            selected.candidate.auth_alias.as_str(),
            "g1" | "g2"
        ));

        // Multi-slot: cooling (429) active window backfills healthy standby.
        let (_, expanded, keys, health, scope) = expand_rotation_manifest(2, &["c1", "c2", "g1"]);
        record_http_status(&health, "c1", 429, 1_000);
        record_http_status(&health, "c2", 429, 1_000);
        let avail = health.session_bound_availability(&scope);
        let active_ctx = routecodex_v3_target::V3ActiveKeySelectionContext {
            state: &keys,
            listener_id: "main",
            excluded: &BTreeSet::new(),
            session_id: None,
        };
        let selected =
            crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global_and_skips(
                &interp,
                expanded,
                &scope,
                &avail,
                &health,
                None,
                None,
                1_000,
                0,
                Some(&active_ctx),
            )
            .unwrap();
        assert_eq!(selected.candidate.auth_alias, "g1");

        // Single-slot: 429 cooling stays on c1; 401 blocked backfills g1.
        let (_, expanded, keys, health, scope) = expand_rotation_manifest(1, &["c1", "g1"]);
        record_http_status(&health, "c1", 429, 1_000);
        let avail = health.session_bound_availability(&scope);
        let active_ctx = routecodex_v3_target::V3ActiveKeySelectionContext {
            state: &keys,
            listener_id: "main",
            excluded: &BTreeSet::new(),
            session_id: None,
        };
        let cooled_selected =
            crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global_and_skips(
                &interp,
                expanded.clone(),
                &scope,
                &avail,
                &health,
                None,
                None,
                1_000,
                0,
                Some(&active_ctx),
            )
            .unwrap();
        assert_eq!(cooled_selected.candidate.auth_alias, "c1");
        assert_eq!(
            keys.preview_provider_accounts([String::from("rot")].iter(), Instant::now())["rot"]
                .active_aliases(),
            &["c1"]
        );

        record_http_status(&health, "c1", 401, 1_000);
        let avail = health.session_bound_availability(&scope);
        let blocked_selected =
            crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global_and_skips(
                &interp,
                expanded,
                &scope,
                &avail,
                &health,
                None,
                None,
                1_000,
                0,
                Some(&active_ctx),
            )
            .unwrap();
        assert_eq!(blocked_selected.candidate.auth_alias, "g1");

        // All blocked: terminates cleanly without looping.
        let (_, expanded, keys, health, scope) = expand_rotation_manifest(2, &["d1", "d2", "d3"]);
        for alias in ["d1", "d2", "d3"] {
            record_http_status(&health, alias, 401, 1_000);
        }
        let avail = health.session_bound_availability(&scope);
        let active_ctx = routecodex_v3_target::V3ActiveKeySelectionContext {
            state: &keys,
            listener_id: "main",
            excluded: &BTreeSet::new(),
            session_id: None,
        };
        let exhausted =
            crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global_and_skips(
                &interp,
                expanded,
                &scope,
                &avail,
                &health,
                None,
                None,
                1_000,
                0,
                Some(&active_ctx),
            );
        assert!(exhausted.is_err());
    }
}
