use crate::execution_control::V3RequestExecutionControl;
use routecodex_v3_provider_responses::transport_handoff::{
    V3ProviderTransportSendGuard, V3ProviderTransportSendGuardError,
    V3ProviderTransportSendGuardStage,
};
use routecodex_v3_provider_responses::{
    V3ProviderError, V3ProviderResp14Raw, V3Transport13ResponsesRequest,
};
use routecodex_v3_target::{
    V3ActiveKeySelectionState, V3Target10ConcreteProviderSelected,
    V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;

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
    failures: &mut BTreeMap<String, u8>,
) -> Result<bool, String> {
    if matches!(result, Err(V3ProviderError::NotSent { .. })) {
        let candidate = &selected.candidate;
        control
            .cancel_business_recovery_trial(
                &candidate.provider_id,
                &candidate.interface_id,
                &candidate.auth_alias,
                &candidate.model_id,
            )
            .map_err(|error| error.to_string())?;
        return Ok(false);
    }
    if rotation_started.is_some_and(|started| started.load(Ordering::Acquire)) {
        control.begin_actual_send();
    }
    if let (Some(selection), Some(keys), Some(started)) =
        (&selected.account_rotation, keys, rotation_started)
    {
        if started.load(Ordering::Acquire) {
            let error = match result {
                Ok(raw) => {
                    let control = control.clone();
                    raw.observe_sse_errors(move |error| {
                        if should_rotate(error) {
                            control.record_upstream_stream_rotation_failure();
                        }
                    });
                    return Ok(true);
                }
                Err(error) => error,
            };
            failures.insert(
                super::v3_relay_provider_candidate_key(&selected.candidate),
                V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
            if should_rotate(error) {
                keys.advance_provider_account_after_failure(selection);
            }
        }
    }
    Ok(true)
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
    failures: &mut BTreeMap<String, u8>,
) {
    let (Some(selection), Some(keys), Some(control)) = (&selected.account_rotation, keys, control)
    else {
        return;
    };
    if control.take_upstream_stream_rotation_failure()
        && source.source_kind == routecodex_v3_error::V3ErrorSourceKind::ProviderFailure
        && matches!(
            source.source_stage,
            "V3ProviderResp14Raw"
                | "V3ProviderRespInbound01Raw"
                | "V3ProviderReqOutbound09TransportRequest"
        )
        && source.code != "provider_response_empty"
    {
        failures.insert(
            super::v3_relay_provider_candidate_key(&selected.candidate),
            V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
        );
        keys.advance_provider_account_after_failure(selection);
    }
}
