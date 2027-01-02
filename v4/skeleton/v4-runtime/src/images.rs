//! Thin `POST /v1/images/generations` forwarding shell using `OpenAiImages` pool candidates.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::sync::Arc;
use std::time::Instant;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use pipeline_runtime::ontology::CompositeChip;
use serde_json::{json, Value};
use uuid::Uuid;
use v4_config::{CompiledInterface, CompiledProvider};
use v4_ontology::sealed::{AttemptId, ProviderId};
use v4_router::{
    v4_router_select_circuit, RouteSelectInput, RouteSelectOutcome, SelectedDispatch,
    DEFAULT_ROUTER_SELECT_POLICY,
};
use v4_transport::{
    execute_attempt, ProviderAttemptOutcome, ProviderWireRequest, UpstreamAuthScheme,
};

use crate::access_log::{emit_access_log, next_req_seq, sanitize_error_hint, AccessLogEntry};
use crate::candidate_plan::{
    effective_residence_timeout_ms, expand_image_candidates, find_interface_override,
    plan_attempt_candidates, success_health_event, ExpandedCandidate,
};
use crate::driver::{resolve_provider_key, AppState};

const IMAGES_PATH: &str = "/v1/images/generations";

fn select_image_candidate(
    state: &AppState,
    excluded: &[ProviderId],
    rotation: usize,
) -> Option<(Vec<Vec<ExpandedCandidate>>, SelectedDispatch)> {
    let tiers = expand_image_candidates(&state.manifest, &state.server, &state.health_store);
    let (candidates, _) = plan_attempt_candidates(&tiers, excluded, false, None);
    if candidates.is_empty() {
        return None;
    }
    let attempt_id = AttemptId::parse(&format!("img-{}", Uuid::new_v4().simple())).ok()?;
    let input = RouteSelectInput::new(candidates, excluded.to_vec(), attempt_id)
        .with_rotation(rotation);
    match v4_router_select_circuit().run(&DEFAULT_ROUTER_SELECT_POLICY, input) {
        Ok(RouteSelectOutcome::Selected(dispatch)) => Some((tiers, dispatch)),
        _ => None,
    }
}

fn ensure_default_image_model(req_body: &mut Value, model: &str) {
    let Some(obj) = req_body.as_object_mut() else {
        return;
    };
    let has_model = obj
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|m| !m.trim().is_empty());
    if !has_model && !model.is_empty() {
        obj.insert("model".to_owned(), Value::String(model.to_owned()));
    }
}

fn build_image_wire_req(
    tiers: &[Vec<ExpandedCandidate>],
    provider_cfg: &CompiledProvider,
    dispatch: &SelectedDispatch,
    req_body: &mut Value,
    default_timeout: u64,
) -> Result<ProviderWireRequest, Value> {
    let iface = find_interface_override(
        tiers,
        &dispatch.provider_id,
        &dispatch.key_alias,
        &dispatch.model,
    );
    let base_url = iface
        .and_then(|name| provider_cfg.interface(name))
        .map_or(provider_cfg.base_url(), CompiledInterface::base_url)
        .to_owned();
    let timeout_ms = if provider_cfg.timeout_ms() > 0 {
        provider_cfg.timeout_ms()
    } else {
        default_timeout
    };
    let api_key = resolve_provider_key(provider_cfg, &dispatch.key_alias)
        .map_err(|err| json!({ "error": { "message": err } }))?;
    ensure_default_image_model(req_body, &dispatch.model);
    Ok(ProviderWireRequest {
        base_url,
        path: IMAGES_PATH.to_owned(),
        api_key,
        body: req_body.clone(),
        timeout_ms,
        sse_first_frame_timeout_ms: 0,
        headers: provider_cfg.headers().to_vec(),
        auth_scheme: UpstreamAuthScheme::Bearer,
    })
}

struct ImageTarget {
    provider_id: ProviderId,
    model: String,
    key_alias: String,
}

fn emit_image_log(
    state: &AppState,
    req_seq: u64,
    started: Instant,
    event: &str,
    target: &ImageTarget,
    status: u16,
    error_hint: Option<&str>,
) {
    emit_access_log(&AccessLogEntry {
        event,
        req_seq: Some(req_seq),
        server_id: state.server.id().as_str(),
        port: state.server.port(),
        entry_protocol: "openai-images",
        route_pool: Some("image"),
        endpoint: Some(IMAGES_PATH),
        project: None,
        color_key: None,
        session_id: None,
        target_provider: target.provider_id.as_str(),
        target_model: &target.model,
        key_alias: &target.key_alias,
        stream: false,
        status,
        latency_ms: started.elapsed().as_millis() as u64,
        finish_reason: None,
        usage_in: None,
        usage_out: None,
        usage_cached: None,
        usage_total: None,
        error_hint,
    });
}

fn settle_image_outcome(
    state: &AppState,
    req_seq: u64,
    started: Instant,
    target: &ImageTarget,
    outcome: ProviderAttemptOutcome,
) -> Result<Response, (u16, Value)> {
    match outcome {
        ProviderAttemptOutcome::BufferedSuccess { status, body, .. } => {
            let ev = success_health_event(state.health_store.state(&target.provider_id));
            if let Err(err) = state.health_store.apply_event(&target.provider_id, ev) {
                tracing::debug!(provider = %target.provider_id.as_str(), %err, "image health transition ignored");
            }
            emit_image_log(state, req_seq, started, "completed", target, status, None);
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            Ok((code, Json(body)).into_response())
        }
        ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
            let hint = sanitize_error_hint(&body);
            let err_json = serde_json::from_str::<Value>(&body)
                .unwrap_or_else(|_| json!({ "error": { "message": body } }));
            emit_image_log(state, req_seq, started, "failed", target, status, Some(&hint));
            Err((status, err_json))
        }
        ProviderAttemptOutcome::TransportError { message } => {
            Err((502, json!({ "error": { "message": message } })))
        }
        ProviderAttemptOutcome::StreamingSuccess { status, .. } => {
            Err((status, json!({ "error": { "message": "UNEXPECTED_IMAGE_STREAM" } })))
        }
    }
}

/// Forward `POST /v1/images/generations` to the configured `OpenAiImages` pool.
pub async fn handle_images_generations(state: Arc<AppState>, mut req_body: Value) -> Response {
    let started = Instant::now();
    let req_seq = next_req_seq();
    let default_timeout = effective_residence_timeout_ms(&state.server);
    let rotation = state.health_store.next_rotation_index("image");
    let mut excluded: Vec<ProviderId> = Vec::new();
    let mut last_status: u16 = 502;
    let mut last_err = json!({ "error": { "message": "NO_IMAGE_PROVIDER_AVAILABLE" } });

    for _ in 0..8 {
        let Some((tiers, dispatch)) = select_image_candidate(&state, &excluded, rotation) else { break };
        let Some(provider_cfg) = state.manifest.provider(&dispatch.provider_id) else {
            excluded.push(dispatch.provider_id);
            continue;
        };
        let wire_req = match build_image_wire_req(&tiers, provider_cfg, &dispatch, &mut req_body, default_timeout) {
            Ok(req) => req,
            Err(err_json) => {
                last_err = err_json;
                excluded.push(dispatch.provider_id);
                continue;
            }
        };
        let target = ImageTarget { provider_id: dispatch.provider_id, model: dispatch.model, key_alias: dispatch.key_alias };
        let outcome = execute_attempt(dispatch.auth, wire_req).await;
        match settle_image_outcome(&state, req_seq, started, &target, outcome) {
            Ok(resp) => return resp,
            Err((status, err_json)) => {
                (last_status, last_err) = (status, err_json);
                excluded.push(target.provider_id);
            }
        }
    }

    let code = StatusCode::from_u16(last_status).unwrap_or(StatusCode::BAD_GATEWAY);
    (code, Json(last_err)).into_response()
}
