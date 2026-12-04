fn v3_direct_retired_continuation_error(
    body: &Value,
) -> Option<crate::shared_parts::V3DirectSourceError> {
    body.get("previous_response_id")
        .is_some_and(|value| !value.is_null())
        .then(|| {
            runtime_source(
                "V3HubReqInbound02Normalized",
                "Responses continuation is retired: previous_response_id is unsupported",
            )
        })
}

fn v3_direct_admit_pinned_target(
    selected: routecodex_v3_target::V3Target10ConcreteProviderSelected,
) -> Result<
    routecodex_v3_target::V3Target10ConcreteProviderSelected,
    Box<V3ResponsesDirectRuntimeOutput>,
> {
    // A pinned route is selected once by Router/Target. Sending the request is
    // not a second admission boundary.
    Ok(selected)
}

fn v3_direct_selected_available_for_send(
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    expanded: Option<&routecodex_v3_target::V3Target09CandidateSetExpanded>,
    session_availability: &impl V3ProviderAvailabilityReader,
    provider_health: &V3ProviderFailureRuntimeHealth,
    failed_candidates: &BTreeMap<String, u8>,
    now_epoch_ms: u64,
) -> bool {
    let selected_key = candidate_key(&selected.candidate);
    let selected_attempts = failed_candidates.get(&selected_key).copied().unwrap_or(0);
    // The send gate must use the same admission basis as Target10 selection,
    // otherwise a candidate admitted there is refused here and the failure
    // policy cools a provider that was never contacted.
    let admitted_candidate_count = expanded.map_or(1, |target| {
        routecodex_v3_target::V3TargetInterpreter::admitted_candidate_count(target, now_epoch_ms)
    });
    let selected_projection = session_availability.availability_for_interface(
        &selected.candidate.provider_id,
        &selected.candidate.interface_id,
        Some(&selected.candidate.auth_alias),
        Some(&selected.candidate.model_id),
        now_epoch_ms,
    );
    let selected_available_in_session = selected_projection.available
        || (selected_attempts < routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
            && routecodex_v3_target::V3TargetInterpreter::ignores_single_candidate_automatic_cooldown(
                admitted_candidate_count,
                &selected_projection.blocked_scopes,
            ));
    let session_alternative_available = expanded.is_some_and(|expanded| {
        expanded.candidates.iter().any(|candidate| {
            let key = candidate_key(candidate);
            key != selected_key
                && routecodex_v3_target::V3TargetInterpreter::candidate_admitted(
                    candidate,
                    now_epoch_ms,
                )
                && failed_candidates.get(&key).copied().unwrap_or(0)
                    < routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
                && session_availability
                    .availability_for_interface(
                        &candidate.provider_id,
                        &candidate.interface_id,
                        Some(&candidate.auth_alias),
                        Some(&candidate.model_id),
                        now_epoch_ms,
                    )
                    .available
        })
    });
    let global_projection = provider_health.availability_for_interface(
        &selected.candidate.provider_id,
        &selected.candidate.interface_id,
        Some(&selected.candidate.auth_alias),
        Some(&selected.candidate.model_id),
        now_epoch_ms,
    );
    let cooled_fallback_eligible = expanded.is_some_and(|_| admitted_candidate_count > 1)
        && !session_alternative_available
        && selected_attempts < routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
        && (global_projection.available
            || (routecodex_v3_target::V3TargetInterpreter::ignores_single_candidate_automatic_cooldown(
                1,
                &selected_projection.blocked_scopes,
            ) && routecodex_v3_target::V3TargetInterpreter::ignores_single_candidate_automatic_cooldown(
                1,
                &global_projection.blocked_scopes,
            )));
    selected_available_in_session || cooled_fallback_eligible
}

pub(crate) struct V3DirectProviderFailurePolicyResult {
    business_trial_failed: bool,
    decision: V3Error05ExecutionDecision,
    retry_selected: Option<Box<routecodex_v3_target::V3Target10ConcreteProviderSelected>>,
    event: Option<V3RuntimeProviderFailureObservation>,
    durability_diagnostic: Option<V3RuntimeProviderFailureObservation>,
    /// health-neutral 瞬态失败（SSE 流内/挂起）：重试与切换不经过任何
    /// provider action gate / recovery witness 等待，立即执行。
    retryable_transient: bool,
}

impl V3DirectProviderFailurePolicyResult {
    fn exhaust_if_residence_expired(
        &mut self,
        budget: &V3AttemptBudget,
    ) -> Result<(), DirectPolicyFailure> {
        if std::time::Instant::now() < budget.residence_deadline()
            || self.decision.action.is_terminal()
        {
            return Ok(());
        }
        let original_source = self
            .decision
            .exhaustion
            .local_action
            .classified
            .source
            .clone();
        let action_projection = serde_json::to_value(&self.decision.exhaustion.local_action)
            .map_err(|error| {
                direct_policy_failure(&original_source, "V3Error04TargetExhaustionDecision", error)
            })?;
        let (exhaustion_projection, exhaustion) =
            crate::operation_runner::run_v3_error_04_target_exhaustion_operator(
                action_projection,
                self.decision.exhaustion.local_action.clone(),
                0,
                false,
                false,
            )
            .map_err(|error| {
                direct_policy_failure(&original_source, "V3Error04TargetExhaustionDecision", error)
            })?;
        let (_, decision) =
            crate::operation_runner::execute_v3_operation_runner_error_err05_execution_decision(
                exhaustion_projection,
                exhaustion,
                None,
            )
            .map_err(|error| {
                direct_policy_failure(&original_source, "V3Error05ExecutionDecision", error)
            })?;
        self.decision = decision;
        if let Some(event) = self.event.as_mut() {
            event.action = "terminal_no_response".to_owned();
            event.next_provider_key = None;
        }
        Ok(())
    }
}

pub(crate) struct V3DirectProviderFailurePolicyContext<
    'ctx,
    R: V3ProviderAvailabilityReader + ?Sized,
> {
    manifest: Option<&'ctx V3Config05ManifestPublished>,
    failure_session_scope: &'ctx V3ProviderFailureSessionScope,
    provider_health: &'ctx V3ProviderFailureRuntimeHealth,
    recovery_control: Option<&'ctx crate::execution_control::V3RequestExecutionControl>,
    availability: &'ctx R,
    expanded: Option<&'ctx routecodex_v3_target::V3Target09CandidateSetExpanded>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectPolicyFailure {
    pub(crate) original_source: Box<V3Error01SourceRaised>,
    pub(crate) policy_failure: Box<V3Error01SourceRaised>,
}

pub(crate) struct V3DirectProviderFailurePolicyState<'state> {
    failed_candidates: &'state mut BTreeMap<String, u8>,
    trace: &'state mut Vec<&'static str>,
}

pub(crate) fn build_v3_direct_source_raised_external(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    external_error: routecodex_v3_error::V3ExternalErrorLink,
) -> Result<V3Error01SourceRaised, crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault>
{
    let code = code.into();
    let message = message.into();
    crate::operation_runner::run_v3_err01_source_raised_operator(
        source_kind.clone(),
        source_stage,
        &code,
        &message,
        crate::operation_runner::V3Err01SourceInput::External(external_error.clone()),
    )
    .map(|(_, source)| source)
    .map_err(|error| {
        let original = build_v3_error_01_source_raised_external(
            source_kind,
            source_stage,
            code,
            message,
            external_error,
        );
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault {
            policy_failure: Box::new(build_v3_error_01_source_raised(
                V3ErrorSourceKind::RuntimeFailure,
                "V3Error01SourceRaised",
                "v3_route_target_runtime_failure",
                error.to_string(),
            )),
            original_source: Some(Box::new(original)),
        }
    })
}

fn direct_policy_failure(
    original_source: &V3Error01SourceRaised,
    source_stage: &'static str,
    error: impl std::fmt::Display,
) -> DirectPolicyFailure {
    DirectPolicyFailure {
        original_source: Box::new(original_source.clone()),
        // A policy failure is the diagnostic leaf, not another Source01 run.
        policy_failure: Box::new(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            source_stage,
            "v3_route_target_runtime_failure",
            error.to_string(),
        )),
    }
}

#[cfg(test)]
fn run_v3_direct_policy_error_02_to_05_decision_from_projection(
    source_projection: serde_json::Value,
    original_source: &V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    recovery: Option<routecodex_v3_error::V3Error05RecoveryAdmissionWitness>,
) -> Result<V3Error05ExecutionDecision, DirectPolicyFailure> {
    crate::operation_runner::run_v3_error_02_to_05_decision_operators(
        source_projection,
        original_source.clone(),
        scope,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        recovery,
    )
    .map(|(_decision_projection, decision)| decision)
    .map_err(|error| direct_policy_failure(original_source, "V3Error05ExecutionDecision", error))
}

fn run_v3_direct_policy_error_02_to_05_decision(
    original_source: &V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    recovery: Option<routecodex_v3_error::V3Error05RecoveryAdmissionWitness>,
    target_recovery_pending: bool,
) -> Result<V3Error05ExecutionDecision, DirectPolicyFailure> {
    let source_projection = serde_json::to_value(original_source)
        .map_err(|error| direct_policy_failure(original_source, "V3Error02Classified", error))?;
    crate::operation_runner::run_v3_error_02_to_05_decision_operators_with_target_recovery(
        source_projection,
        original_source.clone(),
        scope,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        recovery,
        target_recovery_pending,
    )
    .map(|(_, decision)| decision)
    .map_err(|error| direct_policy_failure(original_source, "V3Error05ExecutionDecision", error))
}

fn record_v3_direct_provider_failure_record(
    provider_health: &V3ProviderFailureRuntimeHealth,
    manifest: Option<&V3Config05ManifestPublished>,
    failure_session_scope: &V3ProviderFailureSessionScope,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    source: &V3Error01SourceRaised,
    status: u16,
    now_epoch_ms: u64,
) -> crate::shared_parts::V3DirectSourceResult<V3ProviderFailureRecord> {
    provider_health
        .record_provider_failure_record_from_source_with_policy_for_interface(
            manifest,
            failure_session_scope,
            &selected.candidate.provider_id,
            &selected.candidate.interface_id,
            Some(&selected.candidate.provider_type),
            Some(&selected.candidate.auth_alias),
            Some(&selected.candidate.model_id),
            source,
            status,
            now_epoch_ms,
        )
        .map_err(|error| runtime_source("V3ProviderHealthStateMutated", error))
}

fn record_v3_direct_provider_success(
    receipt: &V3AttemptSuccessReceipt,
    provider_health: &V3ProviderFailureRuntimeHealth,
    request_control: &crate::execution_control::V3RequestExecutionControl,
    failure_session_scope: &V3ProviderFailureSessionScope,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    now_epoch_ms: u64,
) -> crate::shared_parts::V3DirectSourceResult<()> {
    provider_health
        .record_provider_success_with_business_recovery(
            request_control,
            receipt,
            failure_session_scope,
            &selected.candidate.provider_id,
            &selected.candidate.interface_id,
            Some(&selected.candidate.auth_alias),
            Some(&selected.candidate.model_id),
            now_epoch_ms,
        )
        .map_err(|error| runtime_source("V3ProviderHealthStateMutated", error))
}

#[cfg(test)]
mod external_http_witness_tests {
    use super::*;
    use crate::hub_v1::external_http_witness_from_provider_error;
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    use std::time::Duration;

    fn attempt_budget_with_residence_timeout_ms(residence_timeout_ms: u64) -> V3AttemptBudget {
        let source = format!(
            r#"
version = 3
[pipelines.hub_v1]
skeleton = "hub_v1"
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {{ residence_timeout_ms = {residence_timeout_ms} }}
[providers.test]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "test-model"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "TEST_KEY" }}] }}
[providers.test.models.test-model]
capabilities = ["text"]
[route_groups.default.pools.default]
targets = [{{ kind = "provider_model", provider = "test", model = "test-model", priority = 1 }}]
"#
        );
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(&source).expect("residence test authoring"),
        )
        .expect("residence test manifest");
        V3AttemptBudget::from_manifest(&manifest, "test").expect("residence test budget")
    }

    fn nonterminal_policy_result() -> V3DirectProviderFailurePolicyResult {
        let source = build_v3_error_01_source_raised(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "provider_http_502",
            "provider failure with another candidate",
        );
        let witness = routecodex_v3_error::V3Error05RecoveryAdmissionWitness::new(
            V3ProviderFailureSessionScope::new("server", "group", "session")
                .expect("failure session scope"),
            "provider-a:key-a:model-a",
            "provider_http_502",
            1,
        )
        .expect("recovery witness");
        let decision = run_v3_direct_policy_error_02_to_05_decision(
            &source,
            V3ErrorActionScope::ProviderKeyModel {
                provider_id: "provider-a".to_string(),
                auth_alias: "key-a".to_string(),
                model_id: "model-a".to_string(),
            },
            1,
            false,
            false,
            Some(witness),
            false,
        )
        .expect("nonterminal policy decision");
        assert!(matches!(
            decision.action,
            V3Error05ExecutionAction::Reselect
        ));
        V3DirectProviderFailurePolicyResult {
            business_trial_failed: false,
            decision,
            retry_selected: None,
            event: Some(V3RuntimeProviderFailureObservation {
                provider_key: "provider-a:key-a:model-a".to_string(),
                provider_id: "provider-a".to_string(),
                auth_alias: Some("key-a".to_string()),
                model_id: "model-a".to_string(),
                status: 502,
                action: "switch_provider".to_string(),
                next_provider_key: Some("provider-b:key-b:model-b".to_string()),
                wait_ms: Some(10),
                ..Default::default()
            }),
            durability_diagnostic: None,
            retryable_transient: false,
        }
    }

    #[test]
    fn direct_retains_exact_real_http_error_including_upstream_502() {
        let response = routecodex_v3_provider_responses::V3ProviderHttpFailure {
            request_id: "request".into(),
            provider_id: "provider".into(),
            status: 429,
            headers: vec![V3ProviderResponseHeader {
                name: "content-type".into(),
                value: b"text/html; charset=utf-8".to_vec(),
            }],
            body: b"<html>limit</html>".to_vec(),
            body_read_failure: None,
        };
        let error = V3ProviderError::HttpStatus {
            response: Box::new(response.clone()),
        };
        let witness = external_http_witness_from_provider_error(&error).unwrap();
        assert_eq!(witness.status(), 429);
        assert_eq!(witness.headers()[0].1, b"text/html; charset=utf-8");
        assert_eq!(witness.body(), response.body);
        // An upstream 502 is real evidence even though it never reaches a client.
        let upstream_502 = V3ProviderError::HttpStatus {
            response: Box::new(routecodex_v3_provider_responses::V3ProviderHttpFailure {
                status: 502,
                body: b"bad gateway".to_vec(),
                ..response
            }),
        };
        let witness = external_http_witness_from_provider_error(&upstream_502).unwrap();
        assert_eq!(witness.status(), 502);
        assert_eq!(witness.body(), b"bad gateway");
    }

    #[test]
    fn direct_policy_sdk_failure_preserves_source_and_terminal_witness() {
        let original_source = build_v3_error_01_source_raised_external(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_http_200",
            "provider returned HTTP 200",
            V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: Some(200),
                code: Some("HTTP_200".to_string()),
                provider_id: Some("provider-a".to_string()),
                upstream_request_id: None,
                message: Some("provider returned HTTP 200".to_string()),
            },
        );
        let failure = run_v3_direct_policy_error_02_to_05_decision_from_projection(
            json!(null),
            &original_source,
            V3ErrorActionScope::ProviderKeyModel {
                provider_id: "provider-a".to_string(),
                auth_alias: "key-a".to_string(),
                model_id: "model-a".to_string(),
            },
            1,
            false,
            false,
            None,
        )
        .expect_err("the SDK must reject a non-object Error02 projection");

        assert_eq!(failure.original_source.as_ref(), &original_source);
        assert_eq!(
            failure.policy_failure.source_kind,
            V3ErrorSourceKind::RuntimeFailure
        );
        assert_eq!(
            failure.policy_failure.source_stage,
            "V3Error05ExecutionDecision"
        );
        assert_eq!(
            failure.policy_failure.code,
            "v3_route_target_runtime_failure"
        );
        assert!(failure.policy_failure.internal_error.is_none());
        assert!(failure.policy_failure.external_error.is_none());

        let witness = V3ExternalHttpWitness::new(
            200,
            vec![("content-type".into(), b"application/json".to_vec())],
            br#"{"id":"provider-response"}"#.to_vec(),
        );
        let policy_failure = failure.policy_failure.clone();
        let output = policy_failure_output_with_observability(
            failure.clone(),
            Some(witness.clone()),
            Vec::new(),
            None,
        );
        assert_eq!(
            output.diagnostic_source.as_ref(),
            Some(failure.policy_failure.as_ref())
        );
        assert_eq!(output.diagnostic_cause.as_ref(), Some(&original_source));
        assert_eq!(
            output.terminal_disposition,
            Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
        );
        assert_eq!(output.error_chain, None);

        let no_response = policy_failure_output_with_observability(failure, None, Vec::new(), None);
        assert_eq!(
            no_response.terminal_disposition,
            Some(V3ProviderTerminalDisposition::NoResponse)
        );
        assert_eq!(
            no_response.diagnostic_source.as_ref(),
            Some(policy_failure.as_ref())
        );
        assert_eq!(
            no_response.diagnostic_cause.as_ref(),
            Some(&original_source)
        );
        assert_eq!(no_response.error_chain, None);
    }

    #[test]
    fn residence_expiry_converts_nonterminal_decision_to_terminal_no_response() {
        let mut policy_result = nonterminal_policy_result();
        let original_source = policy_result
            .decision
            .exhaustion
            .local_action
            .classified
            .source
            .clone();
        let budget = attempt_budget_with_residence_timeout_ms(1);
        std::thread::sleep(Duration::from_millis(10));

        policy_result
            .exhaust_if_residence_expired(&budget)
            .expect("residence expiry must execute SDK04 and SDK05");

        assert_eq!(
            policy_result.decision.action,
            V3Error05ExecutionAction::ProjectTerminal
        );
        assert_eq!(
            policy_result
                .decision
                .exhaustion
                .local_action
                .classified
                .source,
            original_source
        );
        let event = policy_result.event.expect("provider failure event");
        assert_eq!(event.action, "terminal_no_response");
        assert_eq!(event.next_provider_key, None);
    }

    #[test]
    fn unexpired_residence_keeps_nonterminal_decision_and_event() {
        let mut policy_result = nonterminal_policy_result();
        let original_decision = policy_result.decision.clone();
        let original_event = policy_result.event.clone();
        let budget = attempt_budget_with_residence_timeout_ms(60_000);

        policy_result
            .exhaust_if_residence_expired(&budget)
            .expect("unexpired residence must not enter the SDK");

        assert_eq!(policy_result.decision, original_decision);
        assert_eq!(policy_result.event, original_event);
    }
}

#[cfg(test)]
mod provider_model_availability_send_gate_tests {
    use super::*;
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};

    /// Provider `a` is always available; provider `b` declares a window that
    /// excludes 10:00 Asia/Shanghai. The pool therefore has two configured
    /// candidates but only one admitted at that instant.
    fn manifest_b_window_excludes_ten_am() -> V3Config05ManifestPublished {
        let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.a]
type = "responses"
base_url = "http://a.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "ka", env = "KEY_A" }] }
[providers.a.models.m]
capabilities = ["text"]
[providers.b]
type = "responses"
base_url = "http://b.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "kb", env = "KEY_B" }] }
[providers.b.models.m]
capabilities = ["text"]
availability = { timezone = "Asia/Shanghai", guard_minutes = 0, periods = [{ start = "00:00", end = "08:00" }] }
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "a", model = "m", key = "ka", priority = 2 },
  { kind = "provider_model", provider = "b", model = "m", key = "kb", priority = 1 },
]
"#;
        compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(source).expect("availability authoring"),
        )
        .expect("availability manifest")
    }

    fn expanded_candidates(
        manifest: &V3Config05ManifestPublished,
    ) -> routecodex_v3_target::V3Target09CandidateSetExpanded {
        let hit = crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
            manifest,
            "s",
            "responses",
            "/v1/responses",
            &json!({"model": "m", "input": "hi"}),
            0,
        )
        .expect("opaque hit");
        crate::provider_failure_runtime_policy::expand_v3_relay_target_candidates_from_opaque_hit(
            manifest, hit, 0,
        )
        .expect("expanded candidates")
    }

    /// Session availability that cools provider `a` with the automatic
    /// key-health scope and leaves everyone else available.
    struct CooledA;
    impl V3ProviderAvailabilityReader for CooledA {
        fn availability_for_interface(
            &self,
            provider_id: &str,
            interface_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            _now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            let cooled = provider_id == "a";
            V3ProviderAvailabilityProjection {
                provider_id: provider_id.to_string(),
                interface_id: interface_id.to_string(),
                auth_alias: auth_alias.map(ToOwned::to_owned),
                model_id: model_id.map(ToOwned::to_owned),
                available: !cooled,
                blocked_scopes: if cooled {
                    vec!["provider_key_health_cooldown".to_string()]
                } else {
                    Vec::new()
                },
            }
        }

        fn availability(
            &self,
            provider_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
        }
    }

    #[test]
    fn send_gate_exempts_cooled_candidate_when_only_window_active_one_remains() {
        let manifest = manifest_b_window_excludes_ten_am();
        let now_ms = 1_767_232_800_000; // 10:00 Asia/Shanghai
        let expanded = expanded_candidates(&manifest);
        assert!(
            expanded.candidates.len() > 1,
            "the pool must still configure more than one candidate"
        );
        assert_eq!(
            routecodex_v3_target::V3TargetInterpreter::admitted_candidate_count(&expanded, now_ms),
            1,
            "provider b is outside its declared window, so only a is admitted"
        );
        let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
            route: expanded.route.clone(),
            candidate: expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "a")
                .expect("provider a candidate")
                .clone(),
            candidate_count: 1,
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
            occurrence: expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "a")
                .unwrap()
                .occurrences[0]
                .clone(),
            active_selection: None,
            account_rotation: None,
        };
        let provider_health = crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(
            &manifest,
        );
        // Cool provider a in the real health store as well, so the gate has no
        // healthy fallback: only a shared admission basis can admit it.
        provider_health
            .store()
            .record_provider_cooldown_failure_for_interface(
                routecodex_v3_provider_responses::V3ProviderIdentityRef::new(
                    "a",
                    Some("ka"),
                    Some("m"),
                ),
                "default",
                "test cooldown",
                now_ms,
                600_000,
            )
            .expect("cooldown");
        // The send gate must agree with Target10: the only admitted candidate is
        // exempt from an automatic key-health cooldown, so the request is not
        // refused and a never-contacted provider is not cooled.
        assert!(
            v3_direct_selected_available_for_send(
                &selected,
                Some(&expanded),
                &CooledA,
                &provider_health,
                &BTreeMap::new(),
                now_ms,
            ),
            "the only admitted candidate must be sent even though it is cooled"
        );
    }

    #[test]
    fn send_gate_refuses_cooled_candidate_when_window_active_sibling_remains() {
        // Control: with provider b also admitted (both inside their windows),
        // the pool is not a singleton, so the cooled provider a must be refused
        // at the send gate and the healthy sibling must remain available.
        // Rebuild the same pool with provider b always available for this
        // control case.
        let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.a]
type = "responses"
base_url = "http://a.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "ka", env = "KEY_A" }] }
[providers.a.models.m]
capabilities = ["text"]
[providers.b]
type = "responses"
base_url = "http://b.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "kb", env = "KEY_B" }] }
[providers.b.models.m]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "a", model = "m", key = "ka", priority = 2 },
  { kind = "provider_model", provider = "b", model = "m", key = "kb", priority = 1 },
]
"#;
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(source).expect("always-available authoring"),
        )
        .expect("always-available manifest");
        let now_ms = 1_767_232_800_000;
        let expanded = expanded_candidates(&manifest);
        assert_eq!(
            routecodex_v3_target::V3TargetInterpreter::admitted_candidate_count(&expanded, now_ms),
            expanded.candidates.len(),
            "both providers are always available, so the pool is a true multi-candidate pool"
        );
        let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
            route: expanded.route.clone(),
            candidate: expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "a")
                .expect("provider a candidate")
                .clone(),
            candidate_count: expanded.candidates.len(),
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
            occurrence: expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "a")
                .unwrap()
                .occurrences[0]
                .clone(),
            active_selection: None,
            account_rotation: None,
        };
        let provider_health = crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(
            &manifest,
        );
        provider_health
            .store()
            .record_provider_cooldown_failure_for_interface(
                routecodex_v3_provider_responses::V3ProviderIdentityRef::new(
                    "a",
                    Some("ka"),
                    Some("m"),
                ),
                "default",
                "test cooldown",
                now_ms,
                600_000,
            )
            .expect("cooldown");
        // The session availability reader reports provider a cooled but b
        // healthy, so b is the session alternative; the cooled a must be refused.
        struct CooledAOnly;
        impl V3ProviderAvailabilityReader for CooledAOnly {
            fn availability_for_interface(
                &self,
                provider_id: &str,
                interface_id: &str,
                auth_alias: Option<&str>,
                model_id: Option<&str>,
                _now_ms: u64,
            ) -> V3ProviderAvailabilityProjection {
                let cooled = provider_id == "a";
                V3ProviderAvailabilityProjection {
                    provider_id: provider_id.to_string(),
                    interface_id: interface_id.to_string(),
                    auth_alias: auth_alias.map(ToOwned::to_owned),
                    model_id: model_id.map(ToOwned::to_owned),
                    available: !cooled,
                    blocked_scopes: if cooled {
                        vec!["provider_key_health_cooldown".to_string()]
                    } else {
                        Vec::new()
                    },
                }
            }

            fn availability(
                &self,
                provider_id: &str,
                auth_alias: Option<&str>,
                model_id: Option<&str>,
                now_ms: u64,
            ) -> V3ProviderAvailabilityProjection {
                self.availability_for_interface(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    now_ms,
                )
            }
        }
        assert!(
            !v3_direct_selected_available_for_send(
                &selected,
                Some(&expanded),
                &CooledAOnly,
                &provider_health,
                &BTreeMap::new(),
                now_ms,
            ),
            "a multi-candidate pool must not exempt a cooled provider from the send gate"
        );
    }

    #[test]
    fn send_gate_admits_cooled_fallback_when_all_multi_pool_candidates_are_cooled() {
        let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.a]
type = "responses"
base_url = "http://a.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "ka", env = "KEY_A" }] }
[providers.a.models.m]
capabilities = ["text"]
[providers.b]
type = "responses"
base_url = "http://b.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "kb", env = "KEY_B" }] }
[providers.b.models.m]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "a", model = "m", key = "ka", priority = 2 },
  { kind = "provider_model", provider = "b", model = "m", key = "kb", priority = 1 },
]
"#;
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(source).expect("always-available authoring"),
        )
        .expect("always-available manifest");
        let now_ms = 1_767_232_800_000;
        let expanded = expanded_candidates(&manifest);
        let candidate_a = expanded
            .candidates
            .iter()
            .find(|candidate| candidate.provider_id == "a")
            .expect("provider a candidate")
            .clone();
        let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
            route: expanded.route.clone(),
            candidate: candidate_a.clone(),
            candidate_count: expanded.candidates.len(),
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
            occurrence: candidate_a.occurrences[0].clone(),
            active_selection: None,
            account_rotation: None,
        };
        let provider_health = crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(
            &manifest,
        );
        provider_health
            .store()
            .record_provider_cooldown_failure_for_interface(
                routecodex_v3_provider_responses::V3ProviderIdentityRef::new(
                    "a",
                    Some("ka"),
                    Some("m"),
                ),
                "default",
                "test cooldown",
                now_ms,
                600_000,
            )
            .expect("cooldown a");
        provider_health
            .store()
            .record_provider_cooldown_failure_for_interface(
                routecodex_v3_provider_responses::V3ProviderIdentityRef::new(
                    "b",
                    Some("kb"),
                    Some("m"),
                ),
                "default",
                "test cooldown",
                now_ms,
                600_000,
            )
            .expect("cooldown b");

        struct AllCooled;
        impl V3ProviderAvailabilityReader for AllCooled {
            fn availability_for_interface(
                &self,
                provider_id: &str,
                interface_id: &str,
                auth_alias: Option<&str>,
                model_id: Option<&str>,
                _now_ms: u64,
            ) -> V3ProviderAvailabilityProjection {
                V3ProviderAvailabilityProjection {
                    provider_id: provider_id.to_string(),
                    interface_id: interface_id.to_string(),
                    auth_alias: auth_alias.map(ToOwned::to_owned),
                    model_id: model_id.map(ToOwned::to_owned),
                    available: false,
                    blocked_scopes: vec![
                        "provider_key_health_cooldown".to_string(),
                        "provider_cooldown_probe_pending".to_string(),
                    ],
                }
            }

            fn availability(
                &self,
                provider_id: &str,
                auth_alias: Option<&str>,
                model_id: Option<&str>,
                now_ms: u64,
            ) -> V3ProviderAvailabilityProjection {
                self.availability_for_interface(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    now_ms,
                )
            }
        }

        assert!(
            v3_direct_selected_available_for_send(
                &selected,
                Some(&expanded),
                &AllCooled,
                &provider_health,
                &BTreeMap::new(),
                now_ms,
            ),
            "when every candidate in a multi-candidate pool is only in automatic cooldown, untried cooled candidate must be admitted"
        );

        let mut failed = BTreeMap::new();
        failed.insert(
            candidate_key(&selected.candidate),
            routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
        );
        assert!(
            !v3_direct_selected_available_for_send(
                &selected,
                Some(&expanded),
                &AllCooled,
                &provider_health,
                &failed,
                now_ms,
            ),
            "already-failed candidate in this request must remain excluded"
        );
    }

    #[test]
    fn cooled_pool_selects_fastest_recovering_candidate_first() {
        let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.slow]
type = "responses"
base_url = "http://slow.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "k1", env = "KEY_SLOW" }] }
[providers.slow.models.m]
capabilities = ["text"]
[providers.fast]
type = "responses"
base_url = "http://fast.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "k2", env = "KEY_FAST" }] }
[providers.fast.models.m]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "slow", model = "m", key = "k1", priority = 10 },
  { kind = "provider_model", provider = "fast", model = "m", key = "k2", priority = 1 },
]
"#;
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).expect("authoring"))
                .expect("manifest");
        let expanded = expanded_candidates(&manifest);
        struct CooledOrderReader;
        impl routecodex_v3_provider_responses::V3ProviderSchedulingReader for CooledOrderReader {
            fn scheduling_projection(
                &self,
                provider_id: &str,
                auth_alias: &str,
                model_id: &str,
                priority: i32,
                base_weight: u32,
                _now_ms: u64,
            ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
                let mut p = routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    priority,
                    1_000,
                    base_weight,
                );
                p.available = false;
                p.blocked_scopes = vec!["provider_key_health_cooldown".to_string()];
                p
            }

            fn scheduling_cooldown_until_ms_for_interface(
                &self,
                key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
                _interface_id: &str,
            ) -> Option<u64> {
                match key_ref.provider_id {
                    "slow" => Some(10_000),
                    "fast" => Some(2_000),
                    _ => None,
                }
            }
        }
        let interpreter = routecodex_v3_target::V3TargetInterpreter::default();
        let selected = interpreter
            .select_available_with_health(expanded, &CooledOrderReader, 1_000, 0)
            .expect("select fastest recovering cooled candidate");
        assert_eq!(selected.candidate.provider_id, "fast");
    }
}

pub(crate) async fn run_v3_direct_provider_failure_policy_with_active_keys<
    R: V3ProviderAvailabilityReader,
>(
    context: &V3DirectProviderFailurePolicyContext<'_, R>,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    source: V3Error01SourceRaised,
    status: u16,
    state: &mut V3DirectProviderFailurePolicyState<'_>,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut V3ActiveKeyEpisode>,
    witness: Option<&V3ExternalHttpWitness>,
) -> Result<V3DirectProviderFailurePolicyResult, DirectPolicyFailure> {
    run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch(
        context,
        selected,
        source,
        status,
        state,
        active_keys,
        episode,
        witness,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch<
    R: V3ProviderAvailabilityReader,
>(
    context: &V3DirectProviderFailurePolicyContext<'_, R>,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    source: V3Error01SourceRaised,
    status: u16,
    state: &mut V3DirectProviderFailurePolicyState<'_>,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut V3ActiveKeyEpisode>,
    witness: Option<&V3ExternalHttpWitness>,
    dispatched: bool,
) -> Result<V3DirectProviderFailurePolicyResult, DirectPolicyFailure> {
    let source = if episode.is_some() {
        routecodex_v3_error::normalize_v3_active_key_failure_source(source, dispatched)
    } else {
        source
    };
    let original_source = source.clone();
    if dispatched {
        crate::provider_failure_runtime_policy::account_rotation::observe_upstream_stream_failure(
            selected,
            active_keys,
            context.recovery_control,
            &source,
            state.failed_candidates,
        );
    }
    let mut result = run_v3_direct_provider_failure_policy_inner(
        context,
        selected,
        source,
        status,
        state,
        active_keys,
        witness,
    )
    .await?;
    if let Some(control) = context.recovery_control {
        control.record_failure(
            selected,
            &result.decision.exhaustion.local_action.classified.source,
            witness,
            dispatched,
        );
    }
    let (Some(active_keys), Some(episode)) = (active_keys, episode) else {
        return Ok(result);
    };
    use routecodex_v3_error::{
        classify_v3_active_key_failure, plan_v3_active_key_recovery, V3ActiveKeyFailureClass,
        V3ActiveKeyRecoveryAction,
    };
    let class = classify_v3_active_key_failure(&original_source, dispatched);
    if class == V3ActiveKeyFailureClass::Neutral {
        episode.cancel();
        return Ok(result);
    }
    let feedback = active_keys
        .record_delivery_failure(episode)
        .map_err(|error| {
            direct_policy_failure(&original_source, "V3ActiveKeyDeliveryFailure", error)
        })?;
    result.durability_diagnostic =
        crate::provider_failure_runtime_policy::active_key_durability_diagnostic(
            selected,
            feedback.durability_error,
        );
    let failed_key = candidate_key(&selected.candidate);
    let prior_count = state.failed_candidates.remove(&failed_key);
    let now_epoch_ms = v3_direct_selection_now_ms(context.provider_health).map_err(|error| {
        direct_policy_failure(
            &original_source,
            "V3Target10ConcreteProviderSelected",
            error,
        )
    })?;
    let eligible = !result.business_trial_failed
        && !feedback.stale
        && !feedback.transitioned
        && !(selected.route.estimated_history_turns.is_some()
            && context.provider_health.provider_blocked_until_compact(
                context.failure_session_scope,
                &selected.candidate.provider_id,
            ))
        && active_keys.selection_current(&episode.selection)
        && V3TargetInterpreter::candidate_admitted(&selected.candidate, now_epoch_ms)
        && v3_direct_selected_available_for_send(
            selected,
            context.expanded,
            context.availability,
            context.provider_health,
            state.failed_candidates,
            now_epoch_ms,
        );
    let action = plan_v3_active_key_recovery(class, episode.can_retry(eligible));
    if action == V3ActiveKeyRecoveryAction::RetrySelectedActiveKey {
        result.decision.action = V3Error05ExecutionAction::Reselect;
        result.retry_selected = Some(Box::new(selected.clone()));
        return Ok(result);
    }
    active_keys.close_failure(episode).map_err(|error| {
        direct_policy_failure(&original_source, "V3ActiveKeyEpisodeClosed", error)
    })?;
    if let Some(count) = prior_count {
        state.failed_candidates.insert(failed_key, count);
    } else {
        crate::provider_failure_runtime_policy::record_candidate_attempt_failure(
            state.failed_candidates,
            failed_key,
        );
    }
    // Target must make the next active selection with its typed context.
    result.retry_selected = None;
    Ok(result)
}

fn direct_compaction_completed(
    body: &V3ClientBody,
    purpose: crate::nodes::V3RequestPurpose,
) -> bool {
    use crate::nodes::V3RequestPurpose::{AuxiliaryCompaction, NativeCompaction};
    let nonempty_string =
        |value: &serde_json::Value| value.as_str().is_some_and(|text| !text.trim().is_empty());
    let completed = |body: &serde_json::Value| {
        let outputs = body.get("output").and_then(serde_json::Value::as_array);
        if purpose == NativeCompaction {
            return outputs.is_some_and(|items| {
                items.iter().any(|item| {
                    item["type"] == "compaction" && nonempty_string(&item["encrypted_content"])
                })
            });
        }
        if purpose != AuxiliaryCompaction {
            return false;
        }
        if let Some(choices) = body.get("choices").and_then(serde_json::Value::as_array) {
            return choices.iter().any(|choice| {
                choice["finish_reason"] == "stop"
                    && choice["message"]["refusal"].is_null()
                    && choice["message"]["content"]
                        .as_str()
                        .is_some_and(crate::hub_v1::v3_text_has_visible_content)
            });
        }
        crate::hub_v1::v3_responses_compact_summary_completed(body)
    };
    match body {
        V3ClientBody::Json(body) => completed(body),
        V3ClientBody::CommittedSse(stream) if purpose == AuxiliaryCompaction => {
            let frames = stream.sealed_frames();
            let mut chat = crate::hub_v1::V3OpenAiChatSseReducerState::default();
            for event in frames.iter().flat_map(|frame| {
                direct_runtime_helpers_stream::parse_direct_sse_json_frames(frame)
            }) {
                if event["type"] == "response.completed" {
                    return completed(&event["response"]);
                }
                if event.get("choices").is_some() && chat.apply_chunk(&event).is_err() {
                    return false;
                }
            }
            chat.materialize_completion()
                .is_ok_and(|reply| completed(&reply))
        }
        _ => false,
    }
}

fn v3_direct_selection_now_ms(
    provider_health: &V3ProviderFailureRuntimeHealth,
) -> Result<u64, String> {
    crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms()
        .map(|now_ms| provider_health.observation_now_ms(now_ms))
}

#[cfg(test)]
pub(crate) async fn run_v3_direct_provider_failure_policy<R: V3ProviderAvailabilityReader>(
    context: &V3DirectProviderFailurePolicyContext<'_, R>,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    source: V3Error01SourceRaised,
    status: u16,
    state: &mut V3DirectProviderFailurePolicyState<'_>,
    witness: Option<&V3ExternalHttpWitness>,
) -> Result<V3DirectProviderFailurePolicyResult, DirectPolicyFailure> {
    run_v3_direct_provider_failure_policy_inner(
        context, selected, source, status, state, None, witness,
    )
    .await
}

async fn run_v3_direct_provider_failure_policy_inner<R: V3ProviderAvailabilityReader>(
    context: &V3DirectProviderFailurePolicyContext<'_, R>,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    source: V3Error01SourceRaised,
    status: u16,
    state: &mut V3DirectProviderFailurePolicyState<'_>,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    witness: Option<&V3ExternalHttpWitness>,
) -> Result<V3DirectProviderFailurePolicyResult, DirectPolicyFailure> {
    if matches!(source.source_kind, V3ErrorSourceKind::ClientDisconnect) {
        let decision = run_v3_direct_policy_error_02_to_05_decision(
            &source,
            V3ErrorActionScope::ProviderInstance {
                provider_id: selected.candidate.provider_id.clone(),
            },
            0,
            false,
            false,
            None,
            false,
        )?;
        return Ok(V3DirectProviderFailurePolicyResult {
            business_trial_failed: false,
            decision,
            retry_selected: None,
            event: None,
            durability_diagnostic: None,
            retryable_transient: false,
        });
    }
    let failure_now_ms = v3_direct_selection_now_ms(context.provider_health).map_err(|error| {
        direct_policy_failure(&source, "V3Target10ConcreteProviderSelected", error)
    })?;
    let observed_status = source
        .external_error
        .as_ref()
        .and_then(|error| error.status)
        .filter(|external_status| *external_status >= 400)
        .unwrap_or(status);
    let _rate_limited = observed_status == 429;
    let is_response_processing_failure =
        routecodex_v3_error::is_v3_recoverable_response_processing_source(&source);
    let frame_failure = is_response_processing_failure
        && source.internal_error.as_ref().is_some_and(|error| {
            error.internal_code
                == routecodex_v3_error::V3InternalErrorCode::V3DirectResp15ClientPayloadReady
                    .registry_entry()
                    .code
        });
    let provider_http_status = source
        .external_error
        .as_ref()
        .and_then(|error| error.provider_http_status());
    let ordinary_request = selected.route.estimated_history_turns.is_some();
    let session_turn_limit_rejected = ordinary_request
        && provider_http_status == Some(400)
        && witness.is_some_and(V3ExternalHttpWitness::is_session_turn_limit_rejection);
    if session_turn_limit_rejected {
        context.provider_health.record_session_turn_limit(
            context.failure_session_scope,
            &selected.candidate.provider_id,
        );
    }
    let cancel_recovery_trial = session_turn_limit_rejected || frame_failure;
    if cancel_recovery_trial {
        if let Some(control) = context.recovery_control {
            control
                .cancel_business_recovery_trial(
                    &selected.candidate.provider_id,
                    &selected.candidate.interface_id,
                    &selected.candidate.auth_alias,
                    &selected.candidate.model_id,
                )
                .map_err(|error| {
                    direct_policy_failure(&source, "V3ProviderHealthStateMutated", error)
                })?;
        }
    }
    let is_health_neutral_failure = session_turn_limit_rejected
        || is_response_processing_failure
        || (provider_http_status != Some(403)
            && crate::provider_failure_runtime_policy::is_health_neutral_request_compat_failure(
                source.source_stage,
                source
                    .external_error
                    .as_ref()
                    .and_then(|error| error.code.as_deref()),
            ));
    let failed_key = candidate_key(&selected.candidate);
    let Some(expanded) = context.expanded else {
        return Err(direct_policy_failure(
            &source,
            "V3Target09CandidateSetExpanded",
            "routed candidate set missing",
        ));
    };
    let expanded_candidates = Some(&expanded.candidates);
    crate::provider_failure_runtime_policy::record_candidate_attempt_failure(
        state.failed_candidates,
        failed_key.clone(),
    );
    if session_turn_limit_rejected {
        for candidate in expanded_candidates
            .into_iter()
            .flatten()
            .filter(|candidate| candidate.provider_id == selected.candidate.provider_id)
        {
            state.failed_candidates.insert(
                candidate_key(candidate),
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
        }
    }
    let mut failed_with_current = state.failed_candidates.clone();
    if ordinary_request {
        for candidate in expanded_candidates
            .into_iter()
            .flatten()
            .filter(|candidate| {
                context.provider_health.provider_blocked_until_compact(
                    context.failure_session_scope,
                    &candidate.provider_id,
                )
            })
        {
            failed_with_current.insert(
                candidate_key(candidate),
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
        }
    }
    let occurrence_observation = context
        .expanded
        .filter(|expanded| {
            !expanded.active_pools.is_empty()
                || !expanded.account_rotation_initial_aliases.is_empty()
        })
        .map(|expanded| {
            crate::provider_failure_runtime_policy::observe_v3_target_successors(
                expanded,
                context.availability,
                context.provider_health,
                &failed_with_current,
                context.failure_session_scope,
                active_keys,
                failure_now_ms,
            )
        });
    let unified_alternative = if occurrence_observation.is_none() {
        context.expanded.and_then(|expanded| {
            crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global(
                &routecodex_v3_target::V3TargetInterpreter::default(),
                expanded.clone(),
                context.failure_session_scope,
                context.availability,
                context.provider_health,
                &failed_with_current,
                failure_now_ms,
                0,
                None,
            )
            .ok()
        })
    } else {
        None
    };
    let (remaining, next_provider_key, retry_alternative) = if let Some(observed) =
        occurrence_observation
    {
        let identities = observed
            .iter()
            .flat_map(|entry| entry.identities.iter())
            .collect::<BTreeSet<_>>();
        let rem = identities.len();
        let next_key = identities.first().map(|identity| {
            crate::provider_failure_runtime_policy::v3_relay_provider_candidate_key_parts_for_interface(
                &identity.provider_id, &identity.interface_id, Some(&identity.auth_alias), Some(&identity.model_id),
            )
        });
        (rem, next_key, None)
    } else {
        let rem = usize::from(unified_alternative.is_some());
        let next_key = unified_alternative
            .as_ref()
            .map(|alternative| candidate_key(&alternative.candidate));
        (rem, next_key, unified_alternative)
    };
    let final_eligible = remaining == 0 && next_provider_key.is_none();
    let trial_failed = match context.recovery_control.filter(|_| !cancel_recovery_trial) {
        Some(control) => context
            .provider_health
            .settle_business_recovery_failure(
                control,
                &selected.candidate.provider_id,
                &selected.candidate.interface_id,
                &selected.candidate.auth_alias,
                &selected.candidate.model_id,
                failure_now_ms,
                !final_eligible,
            )
            .map_err(|error| {
                direct_policy_failure(&source, "V3ProviderHealthStateMutated", error)
            })?,
        None => false,
    };
    if is_health_neutral_failure
        && !trial_failed
        && !session_turn_limit_rejected
        && !final_eligible
        && matches!(provider_http_status, Some(400..=402 | 404..=599))
    {
        context
            .provider_health
            .store()
            .interrupt_http_403_streak(
                &selected.candidate.provider_id,
                &selected.candidate.interface_id,
                &selected.candidate.auth_alias,
                &selected.candidate.model_id,
            )
            .map_err(|error| {
                direct_policy_failure(&source, "V3ProviderHealthStateMutated", error)
            })?;
    }
    // Health changes are allowed only after the captured target proves that
    // another eligible, untried identity can take this request.
    let health_record = if is_health_neutral_failure || final_eligible || trial_failed {
        V3ProviderFailureRecord {
            scope_label: failed_key.clone(),
            provider_key: failed_key.clone(),
            state: if session_turn_limit_rejected {
                "session_turn_limit_exceeded"
            } else if is_response_processing_failure {
                "request_local_response_processing"
            } else if is_health_neutral_failure {
                "request_local_provider_compat"
            } else if trial_failed && !final_eligible {
                "recovery_trial_failed"
            } else {
                "last_candidate_terminal"
            }
            .to_string(),
            failure_count: 0,
            cooldown_until_ms: None,
            reason: (!source.message.trim().is_empty()).then(|| source.message.clone()),
        }
    } else {
        match record_v3_direct_provider_failure_record(
            context.provider_health,
            context.manifest,
            context.failure_session_scope,
            selected,
            &source,
            status,
            failure_now_ms,
        ) {
            Ok(record) => record,
            Err(Ok(policy_failure)) => {
                return Err(DirectPolicyFailure {
                    original_source: Box::new(source.clone()),
                    policy_failure: Box::new(policy_failure),
                })
            }
            Err(Err(fault)) => {
                return Err(DirectPolicyFailure {
                    original_source: fault
                        .original_source
                        .unwrap_or_else(|| Box::new(source.clone())),
                    policy_failure: fault.policy_failure,
                })
            }
        }
    };
    let provider_key_model_scope = V3ErrorActionScope::ProviderKeyModel {
        provider_id: selected.candidate.provider_id.clone(),
        auth_alias: selected.candidate.auth_alias.clone(),
        model_id: selected.candidate.model_id.clone(),
    };
    let decision = run_v3_direct_policy_error_02_to_05_decision(
        &source,
        provider_key_model_scope,
        remaining,
        false,
        false,
        None,
        false,
    )?;
    state
        .trace
        .extend(V3_ERROR_CHAIN_NODE_IDS.iter().take(5).copied());
    if matches!(
        decision.action,
        V3Error05ExecutionAction::Reselect | V3Error05ExecutionAction::ReevaluateTarget
    ) {
        state.trace.push("V3TargetLocalReselected");
        let event = Some(build_v3_direct_provider_failure_observation(
            selected,
            observed_status,
            &source,
            &health_record,
            "switch_provider",
            next_provider_key,
            Some(0),
        ));
        return Ok(V3DirectProviderFailurePolicyResult {
            business_trial_failed: trial_failed,
            decision,
            retry_selected: retry_alternative.map(Box::new),
            event,
            durability_diagnostic: None,
            // Candidate-scoped request/provider compatibility failures are
            // health-neutral and must reselect immediately without entering
            // the provider action gate.
            retryable_transient: is_health_neutral_failure,
        });
    }
    if matches!(
        decision.action,
        V3Error05ExecutionAction::WaitThenRetrySame { .. }
    ) {
        return Err(direct_policy_failure(
            &source,
            "V3Error05ExecutionDecision",
            "retry_same is not a production provider failure action",
        ));
    }
    if !matches!(decision.action, V3Error05ExecutionAction::ProjectTerminal) {
        return Err(direct_policy_failure(
            &source,
            "V3Error05ExecutionDecision",
            format!(
                "provider failure produced invalid Error05 action {:?}",
                decision.action
            ),
        ));
    }
    state.trace.push("V3Error06ClientProjected");
    let event = Some(build_v3_direct_provider_failure_observation(
        selected,
        observed_status,
        &source,
        &health_record,
        "terminal_default_floor_exhausted",
        None,
        Some(0),
    ));
    Ok(V3DirectProviderFailurePolicyResult {
        business_trial_failed: trial_failed,
        decision,
        retry_selected: None,
        event,
        durability_diagnostic: None,
        retryable_transient: false,
    })
}

fn build_v3_direct_provider_failure_observation(
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    status: u16,
    source: &V3Error01SourceRaised,
    health_record: &V3ProviderFailureRecord,
    action: &str,
    next_provider_key: Option<String>,
    wait_ms: Option<u64>,
) -> V3RuntimeProviderFailureObservation {
    let response_processing_failure =
        routecodex_v3_error::is_v3_recoverable_response_processing_source(source);
    let empty_response =
        source.source_kind == V3ErrorSourceKind::ProviderFailure && source.code == "provider_response_empty";
    let observed_status = if empty_response {
        502
    } else if response_processing_failure {
        match source.internal_error.as_ref().map(|error| error.lane) {
            Some(routecodex_v3_error::V3InternalErrorLane::Request) => 598,
            _ => 599,
        }
    } else {
        source
            .external_error
            .as_ref()
            .and_then(|external| external.status)
            .filter(|external_status| *external_status >= 400)
            .unwrap_or(status)
    };
    V3RuntimeProviderFailureObservation {
        provider_key: candidate_key(&selected.candidate),
        provider_id: selected.candidate.provider_id.clone(),
        auth_alias: Some(selected.candidate.auth_alias.clone()),
        model_id: selected.candidate.model_id.clone(),
        status: observed_status,
        error_type: Some(source.code.clone()),
        external_error_kind: source
            .external_error
            .as_ref()
            .map(|external| external_kind_label(&external.kind).to_string()),
        external_error_code: source
            .external_error
            .as_ref()
            .and_then(|external| external.code.clone()),
        external_error_status: source
            .external_error
            .as_ref()
            .and_then(|external| external.status)
            .or_else(|| {
                ((empty_response || response_processing_failure) && (200..300).contains(&status))
                    .then_some(status)
            }),
        internal_code: source
            .internal_error
            .as_ref()
            .map(|internal| internal.internal_code.to_string()),
        upstream_request_id: source
            .external_error
            .as_ref()
            .and_then(|external| external.upstream_request_id.clone()),
        message: source.message.clone(),
        failure_count: health_record.failure_count,
        health_state: health_record.state.clone(),
        cooldown_until_ms: health_record.cooldown_until_ms,
        action: action.to_string(),
        next_provider_key,
        wait_ms,
        diagnostic_source: Some(source.clone()),
        failed_attempt_evidence: None,
    }
}

pub(crate) fn publish_v3_direct_provider_failure_event(
    sink: Option<&V3RuntimeProviderFailureEventSink>,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    entry_protocol: &str,
    transport: &str,
    status: Option<u16>,
    provider_failure_events: &[V3RuntimeProviderFailureObservation],
    event: &V3RuntimeProviderFailureObservation,
    attempts: usize,
) {
    if let Some(sink) = sink {
        let mut observability = build_v3_direct_runtime_observability(
            selected,
            entry_protocol,
            transport,
            status,
            "failed",
            provider_failure_events.to_vec(),
        );
        observability.attempts = Some(attempts);
        sink(&observability, event);
    }
}

fn external_kind_label(kind: &V3ExternalErrorKind) -> &'static str {
    match kind {
        V3ExternalErrorKind::Provider | V3ExternalErrorKind::ProviderApplicationEvent => "provider",
        V3ExternalErrorKind::Upstream => "upstream",
        V3ExternalErrorKind::Client => "client",
        V3ExternalErrorKind::Transport => "transport",
    }
}

pub(crate) fn build_v3_direct_runtime_observability(
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    entry_protocol: &str,
    transport: &str,
    provider_status: Option<u16>,
    response_status: &str,
    provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
) -> V3RuntimeObservability {
    V3RuntimeObservability {
        entry_protocol: entry_protocol.to_string(),
        execution_mode: "direct".to_string(),
        transport: transport.to_string(),
        routing_group_id: Some(selected.route.routing_group_id.clone()),
        route_classification_reason: Some(selected.route.route_classification_reason.clone()),
        pool_id: Some(selected.route.pool_id.clone()),
        provider_id: Some(selected.candidate.provider_id.clone()),
        auth_alias: Some(selected.candidate.auth_alias.clone()),
        provider_key: Some(candidate_key(&selected.candidate)),
        provider_type: Some(selected.candidate.provider_type.clone()),
        model_id: Some(selected.candidate.model_id.clone()),
        wire_model: Some(selected.candidate.wire_model.clone()),
        provider_status,
        response_status: Some(response_status.to_string()),
        finish_reason: None,
        attempts: Some(selected.attempts),
        unavailable_candidates: selected.unavailable_candidates.clone(),
        provider_failure_events,
        target_path: selected.candidate.path.clone(),
        usage: None,
        timing: None,
    }
}

fn v3_direct_client_transport_label(payload: &V3Resp15ClientPayload) -> &str {
    match &payload.body {
        V3ClientBody::Json(_) => "json",
        V3ClientBody::Bytes(_) => "bytes",
        V3ClientBody::Sse(_) => "sse",
        V3ClientBody::CommittedSse(_) => "sse",
    }
}

pub(crate) enum V3DirectPolicyStepOutcome {
    Retry(Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>),
    Return(V3ResponsesDirectRuntimeOutput),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_v3_direct_policy_result(
    policy_result: V3DirectProviderFailurePolicyResult,
    selected: &routecodex_v3_target::V3Target10ConcreteProviderSelected,
    entry_protocol: &str,
    transport_label: &str,
    provider_failure_event_sink: Option<&V3RuntimeProviderFailureEventSink>,
    provider_failure_events: &mut Vec<V3RuntimeProviderFailureObservation>,
    attempts: usize,
    last_external_http: Option<V3ExternalHttpWitness>,
    trace: &[&'static str],
    provider_request_snapshot: Option<serde_json::Value>,
    provider_response_snapshot: Option<serde_json::Value>,
    non_provider_source: Result<
        V3Error01SourceRaised,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
    hook_registry: &V3HookRegistry,
) -> V3DirectPolicyStepOutcome {
    if let Some(diagnostic) = policy_result.durability_diagnostic.clone() {
        provider_failure_events.push(diagnostic);
    }
    if let Some(event) = policy_result.event.clone() {
        provider_failure_events.push(event.clone());
        publish_v3_direct_provider_failure_event(
            provider_failure_event_sink,
            selected,
            entry_protocol,
            transport_label,
            event.external_error_status,
            provider_failure_events,
            &event,
            attempts,
        );
    }
    match &policy_result.decision.action {
        V3Error05ExecutionAction::ReevaluateTarget => V3DirectPolicyStepOutcome::Retry(None),
        V3Error05ExecutionAction::Reselect | V3Error05ExecutionAction::WaitThenRetrySame { .. } => {
            V3DirectPolicyStepOutcome::Retry(policy_result.retry_selected.map(|selected| *selected))
        }
        V3Error05ExecutionAction::ProjectTerminal => {
            let mut observability = build_v3_direct_runtime_observability(
                selected,
                entry_protocol,
                transport_label,
                policy_result.event.as_ref().map(|event| event.status),
                "failed",
                provider_failure_events.clone(),
            );
            observability.attempts = Some(attempts);
            V3DirectPolicyStepOutcome::Return(
                direct_runtime_helpers_stream::provider_terminal_output(
                    policy_result.decision,
                    last_external_http,
                    trace.to_vec(),
                    Some(observability),
                    provider_request_snapshot,
                    provider_response_snapshot,
                ),
            )
        }
        V3Error05ExecutionAction::ClientDisconnected => V3DirectPolicyStepOutcome::Return(
            direct_runtime_helpers_stream::client_disconnect_terminal_output(
                policy_result.decision,
                trace.to_vec(),
                None,
            ),
        ),
        V3Error05ExecutionAction::RejectNonProviderError => {
            V3DirectPolicyStepOutcome::Return(direct_runtime_helpers_stream::source_failure_output(
                non_provider_source,
                last_external_http,
                trace.to_vec(),
                hook_registry,
            ))
        }
    }
}

include!("direct_runtime_helpers_stream.rs");
include!("direct_response_thinking_compat.rs");
