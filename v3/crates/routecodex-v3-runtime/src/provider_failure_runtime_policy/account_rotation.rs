use crate::execution_control::V3RequestExecutionControl;
use routecodex_v3_config::table_fsm::{decide_one, DecisionError};
use routecodex_v3_provider_responses::transport_handoff::{
    V3ProviderTransportSendGuard, V3ProviderTransportSendGuardError,
    V3ProviderTransportSendGuardStage,
};
use routecodex_v3_provider_responses::{
    V3ProviderError, V3ProviderResp14Raw, V3Transport13ResponsesRequest,
};
use routecodex_v3_target::{V3ActiveKeySelectionState, V3Target10ConcreteProviderSelected};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DispatchOutcomeKind {
    Ok,
    ErrRotate,
    ErrNoRotate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObserveDispatchAction {
    CancelRecoveryTrialAndSkip,
    ContinueWithoutRotation { begin_actual_send: bool },
    AttachSseObserver,
    RecordFailureAndRotate,
    RecordFailureOnly,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct ObserveDispatchRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    not_sent: Option<bool>,
    started: Option<bool>,
    has_rotation_context: Option<bool>,
    outcome: Option<DispatchOutcomeKind>,
    action: ObserveDispatchAction,
}

// @table:decisions object=StreamRotationObservedStages module=failure-policy
const STREAM_ROTATION_OBSERVED_STAGES: &[(&str, bool)] = &[
    ("V3ProviderResp14Raw", true),
    ("V3ProviderRespInbound01Raw", true),
    ("V3ProviderReqOutbound09TransportRequest", true),
];

fn account_rotation_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

// @table:decisions object=AccountRotationDispatch module=failure-policy
const OBSERVE_DISPATCH_RULES: &[ObserveDispatchRule] = &[
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "not_sent",
        op: "CancelRecoveryTrialAndSkip",
        not_sent: Some(true),
        started: None,
        has_rotation_context: None,
        outcome: None,
        action: ObserveDispatchAction::CancelRecoveryTrialAndSkip,
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "sent_not_started",
        op: "ContinueWithoutRotation",
        not_sent: Some(false),
        started: Some(false),
        has_rotation_context: None,
        outcome: None,
        action: ObserveDispatchAction::ContinueWithoutRotation {
            begin_actual_send: false,
        },
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_without_rotation_context",
        op: "BeginSendAndContinue",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(false),
        outcome: None,
        action: ObserveDispatchAction::ContinueWithoutRotation {
            begin_actual_send: true,
        },
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_rotation_ok",
        op: "AttachSseObserver",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(true),
        outcome: Some(DispatchOutcomeKind::Ok),
        action: ObserveDispatchAction::AttachSseObserver,
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_rotation_err_rotate",
        op: "RecordFailureAndRotate",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(true),
        outcome: Some(DispatchOutcomeKind::ErrRotate),
        action: ObserveDispatchAction::RecordFailureAndRotate,
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_rotation_err_no_rotate",
        op: "RecordFailureOnly",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(true),
        outcome: Some(DispatchOutcomeKind::ErrNoRotate),
        action: ObserveDispatchAction::RecordFailureOnly,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpstreamStreamFailureAction {
    RecordFailureAndAdvanceAccount,
    Ignore,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct UpstreamStreamFailureRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    has_context: Option<bool>,
    stream_rotation_flag: Option<bool>,
    is_provider_failure: Option<bool>,
    is_observed_stage: Option<bool>,
    is_empty_response: Option<bool>,
    action: UpstreamStreamFailureAction,
}

// @table:decisions object=AccountRotationStreamFailure module=failure-policy
const UPSTREAM_STREAM_FAILURE_RULES: &[UpstreamStreamFailureRule] = &[
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "missing_rotation_context",
        op: "Ignore",
        has_context: Some(false),
        stream_rotation_flag: None,
        is_provider_failure: None,
        is_observed_stage: None,
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "no_stream_rotation_flag",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(false),
        is_provider_failure: None,
        is_observed_stage: None,
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "non_provider_failure_source",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(false),
        is_observed_stage: None,
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "unobserved_stage",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(true),
        is_observed_stage: Some(false),
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "provider_response_empty",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(true),
        is_observed_stage: Some(true),
        is_empty_response: Some(true),
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "rotatable_upstream_stream_failure",
        op: "RecordFailureAndAdvanceAccount",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(true),
        is_observed_stage: Some(true),
        is_empty_response: Some(false),
        action: UpstreamStreamFailureAction::RecordFailureAndAdvanceAccount,
    },
];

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
        Err(error) => {
            if should_rotate(error) {
                DispatchOutcomeKind::ErrRotate
            } else {
                DispatchOutcomeKind::ErrNoRotate
            }
        }
    };
    let action = decide_one(
        rules,
        |row| {
            row.not_sent.is_none_or(|required| required == not_sent)
                && row.started.is_none_or(|required| required == started)
                && row
                    .has_rotation_context
                    .is_none_or(|required| required == has_rotation_context)
                && row.outcome.is_none_or(|required| required == outcome)
        },
        |row| row.action,
    )
    .map_err(|error| format!("account rotation observe dispatch policy: {error:?}"))?;

    match action {
        ObserveDispatchAction::CancelRecoveryTrialAndSkip => {
            let candidate = &selected.candidate;
            control
                .cancel_business_recovery_trial(
                    &candidate.provider_id,
                    &candidate.interface_id,
                    &candidate.auth_alias,
                    &candidate.model_id,
                )
                .map_err(|error| error.to_string())?;
            Ok(false)
        }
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

fn should_rotate(error: &V3ProviderError) -> bool {
    let http = crate::hub_v1::external_http_witness_from_provider_error(error);
    let application_code = match error {
        V3ProviderError::WebSocketProviderEvent { code, .. } => code.as_deref(),
        _ => None,
    };
    let network = matches!(
        error,
        V3ProviderError::Transport { .. } | V3ProviderError::WebSocketTransport { .. }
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
    let stream_rotation_flag = if has_context {
        control
            .expect("has_context guarantees control")
            .take_upstream_stream_rotation_failure()
    } else {
        false
    };
    let is_provider_failure =
        source.source_kind == routecodex_v3_error::V3ErrorSourceKind::ProviderFailure;
    let is_observed_stage =
        account_rotation_table_contains(STREAM_ROTATION_OBSERVED_STAGES, source.source_stage);
    let is_empty_response = source.code == "provider_response_empty";
    let action = decide_one(
        rules,
        |row| {
            row.has_context
                .is_none_or(|required| required == has_context)
                && row
                    .stream_rotation_flag
                    .is_none_or(|required| required == stream_rotation_flag)
                && row
                    .is_provider_failure
                    .is_none_or(|required| required == is_provider_failure)
                && row
                    .is_observed_stage
                    .is_none_or(|required| required == is_observed_stage)
                && row
                    .is_empty_response
                    .is_none_or(|required| required == is_empty_response)
        },
        |row| row.action,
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
}
