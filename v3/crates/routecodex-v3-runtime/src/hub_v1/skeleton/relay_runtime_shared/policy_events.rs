//! provider 失败策略/健康交互与 policy 事件观测。

use super::provider_failure::{
    failure_error_type, provider_failure_message, V3RelayProviderFailure,
};
use crate::provider_failure_runtime_policy::{
    v3_relay_provider_candidate_key_parts, V3RelayProviderFailurePolicyContext,
    V3RelayProviderFailurePolicyEvent, V3RelayProviderFailurePolicyState,
};
use crate::V3RuntimeProviderFailureObservation;
use routecodex_v3_error::{V3Error05ExecutionAction, V3ExternalErrorKind};

pub(crate) async fn handle_provider_failure_with_response_code_and_active_keys(
    context: &V3RelayProviderFailurePolicyContext<'_>,
    selected: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    mut failure: V3RelayProviderFailure,
    state: &mut V3RelayProviderFailurePolicyState<'_>,
    retry_selected: &mut Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    provider_failure_events: &mut Vec<V3RuntimeProviderFailureObservation>,
    response_processing_code: Option<routecodex_v3_error::V3InternalErrorCode>,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
    dispatched: bool,
) -> Result<Option<V3RelayProviderFailure>, String> {
    if let Some(fault) = &failure.error_operator_fault {
        provider_failure_events.extend(
            crate::provider_failure_runtime_policy::settle_relay_fault_delivery(
                fault,
                &selected,
                active_keys,
                episode,
                dispatched,
            ),
        );
        failure.terminal_disposition = Some(
            crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                failure.terminal_disposition.take(),
                state.last_external_http.take(),
            ),
        );
        return Ok(Some(failure));
    }
    if failure.terminal_projection.is_some() && (active_keys.is_none() || episode.is_none()) {
        return Ok(Some(failure));
    }
    let terminal_source = failure
        .terminal_projection
        .as_ref()
        .map(|projection| projection.diagnostic_source.clone());
    let active_source = if active_keys.is_some() && episode.is_some() {
        terminal_source
            .clone()
            .or_else(|| failure.attempt_source.clone())
    } else if response_processing_code.is_some() {
        failure.attempt_source.clone()
    } else {
        None
    };
    let mut result = match crate::provider_failure_runtime_policy::run_v3_relay_provider_failure_policy_with_response_source_and_active_keys(
        context,
        selected.clone(),
        failure.source_stage,
        failure.status,
        failure_error_type(&failure),
        provider_failure_message(&failure),
        None,
        state,
        response_processing_code,
        active_source,
        failure.provider_status,
        failure.provider_body_read_failure.as_deref(),
        active_keys,
    )
    .await
    {
        Ok(result) => result,
        Err(Ok(error)) => return Err(error),
        Err(Err(fault)) => {
            provider_failure_events.extend(
                crate::provider_failure_runtime_policy::settle_relay_fault_delivery(
                    &fault, &selected, active_keys, episode, dispatched,
                ),
            );
            failure.error_operator_fault = Some(fault);
            failure.terminal_disposition = Some(crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                failure.terminal_disposition.take(), state.last_external_http.take(),
            ));
            return Ok(Some(failure));
        }
    };
    if let Some(control) = context.recovery_control {
        control.record_failure(
            &selected,
            &result.event.diagnostic_source,
            state.last_external_http.as_ref(),
            dispatched,
        );
    }
    result.event.provider_status = failure.provider_status;
    result.event.failed_attempt_evidence = failure.failed_attempt_evidence.clone();
    provider_failure_events
        .push(build_v3_runtime_provider_failure_observation_from_policy_event(&result.event));
    if let (Some(active_keys), Some(episode)) = (active_keys, episode) {
        use routecodex_v3_error::{classify_v3_active_key_failure, V3ActiveKeyFailureClass};
        let class = classify_v3_active_key_failure(
            terminal_source
                .as_ref()
                .unwrap_or(&result.event.diagnostic_source),
            dispatched,
        );
        if class == V3ActiveKeyFailureClass::Neutral {
            episode.cancel();
            if failure.terminal_projection.is_some() {
                return Ok(Some(failure));
            }
        } else {
            let feedback = active_keys
                .record_delivery_failure(episode)
                .map_err(|error| error.to_string())?;
            if let Some(diagnostic) =
                crate::provider_failure_runtime_policy::active_key_durability_diagnostic(
                    &selected,
                    feedback.durability_error.clone(),
                )
            {
                provider_failure_events.push(diagnostic);
            }
            active_keys
                .close_failure(episode)
                .map_err(|error| error.to_string())?;
            result.retry_selected = None;
        }
    }
    match result.decision.action {
        V3Error05ExecutionAction::ReevaluateTarget => {
            *retry_selected = None;
            Ok(None)
        }
        V3Error05ExecutionAction::Reselect => {
            *retry_selected = result.retry_selected.map(|selected| *selected);
            Ok(None)
        }
        V3Error05ExecutionAction::WaitThenRetrySame { .. } => {
            *retry_selected = result.retry_selected.map(|selected| *selected);
            Ok(None)
        }
        V3Error05ExecutionAction::ProjectTerminal => {
            failure.terminal_projection = result.terminal_projection;
            failure.terminal_disposition = result.terminal_disposition;
            Ok(Some(failure))
        }
        V3Error05ExecutionAction::ClientDisconnected
        | V3Error05ExecutionAction::RejectNonProviderError => {
            Err("provider failure entered a non-provider Error05 lane".to_string())
        }
    }
}

pub(crate) fn build_v3_runtime_provider_failure_observation_from_policy_event(
    event: &V3RelayProviderFailurePolicyEvent,
) -> V3RuntimeProviderFailureObservation {
    V3RuntimeProviderFailureObservation {
        provider_key: v3_relay_provider_candidate_key_parts(
            &event.candidate.provider_id,
            Some(&event.candidate.interface_id),
            Some(&event.candidate.auth_alias),
            Some(&event.candidate.model_id),
        ),
        provider_id: event.candidate.provider_id.clone(),
        auth_alias: Some(event.candidate.auth_alias.clone()),
        model_id: event.candidate.model_id.clone(),
        status: event.status,
        error_type: event.error_type.clone(),
        external_error_kind: event
            .diagnostic_source
            .external_error
            .as_ref()
            .map(|external| relay_external_kind_label(&external.kind).to_string()),
        external_error_code: event
            .diagnostic_source
            .external_error
            .as_ref()
            .and_then(|external| external.code.clone()),
        // The real upstream HTTP status; `None` for a response-less failure.
        external_error_status: event.provider_status,
        internal_code: event
            .diagnostic_source
            .internal_error
            .as_ref()
            .map(|internal| internal.internal_code.to_owned()),
        // V3RelayProviderFailurePolicyEvent does not carry the upstream request
        // id: record an honest unknown rather than a synthesised value.
        upstream_request_id: None,
        message: event.message.clone(),
        failure_count: event.health_record.failure_count,
        health_state: event.health_record.state.clone(),
        cooldown_until_ms: event.health_record.cooldown_until_ms,
        action: event.action.clone(),
        next_provider_key: event.next_provider_key.clone(),
        wait_ms: event.wait_ms,
        diagnostic_source: Some(event.diagnostic_source.clone()),
        failed_attempt_evidence: event.failed_attempt_evidence.clone(),
    }
}

fn relay_external_kind_label(kind: &V3ExternalErrorKind) -> &'static str {
    match kind {
        V3ExternalErrorKind::Provider | V3ExternalErrorKind::ProviderApplicationEvent => "provider",
        V3ExternalErrorKind::Upstream => "upstream",
        V3ExternalErrorKind::Client => "client",
        V3ExternalErrorKind::Transport => "transport",
    }
}
