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
use v4_config::CompiledInterface;
use v4_ontology::sealed::{AttemptId, ProviderId};
use v4_router::{
    v4_router_select_circuit, RouteSelectInput, RouteSelectOutcome, DEFAULT_ROUTER_SELECT_POLICY,
};
use v4_transport::{
    execute_attempt, ProviderAttemptOutcome, ProviderWireRequest, UpstreamAuthScheme,
};

use crate::access_log::{emit_access_log, next_req_seq, AccessLogEntry};
use crate::candidate_plan::{
    effective_residence_timeout_ms, expand_image_candidates, find_interface_override,
    plan_attempt_candidates, success_health_event,
};
use crate::driver::{resolve_provider_key, AppState};

const IMAGES_PATH: &str = "/v1/images/generations";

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
        let tiers = expand_image_candidates(&state.manifest, &state.server, &state.health_store);
        let (candidates, _) = plan_attempt_candidates(&tiers, &excluded, false, None);
        if candidates.is_empty() {
            break;
        }
        let Ok(attempt_id) = AttemptId::parse(&format!("img-{}", Uuid::new_v4().simple())) else {
            break;
        };
        let input = RouteSelectInput::new(candidates, excluded.clone(), attempt_id)
            .with_rotation(rotation);
        let Ok(RouteSelectOutcome::Selected(dispatch)) =
            v4_router_select_circuit().run(&DEFAULT_ROUTER_SELECT_POLICY, input)
        else {
            break;
        };
        let pid = dispatch.provider_id.clone();
        let Some(provider_cfg) = state.manifest.provider(&pid) else {
            excluded.push(pid);
            continue;
        };
        let iface = find_interface_override(&tiers, &pid, &dispatch.key_alias, &dispatch.model);
        let base_url = iface
            .and_then(|name| provider_cfg.interface(name))
            .map_or(provider_cfg.base_url(), CompiledInterface::base_url)
            .to_owned();
        let timeout_ms = if provider_cfg.timeout_ms() > 0 {
            provider_cfg.timeout_ms()
        } else {
            default_timeout
        };
        let api_key = match resolve_provider_key(provider_cfg, &dispatch.key_alias) {
            Ok(k) => k,
            Err(err) => {
                last_err = json!({ "error": { "message": err } });
                excluded.push(pid);
                continue;
            }
        };
        if let Some(obj) = req_body.as_object_mut() {
            let has_model = obj
                .get("model")
                .and_then(Value::as_str)
                .map(|m| !m.trim().is_empty())
                .unwrap_or(false);
            if !has_model && !dispatch.model.is_empty() {
                obj.insert("model".to_owned(), Value::String(dispatch.model.clone()));
            }
        }
        let wire_req = ProviderWireRequest {
            base_url,
            path: IMAGES_PATH.to_owned(),
            api_key,
            body: req_body.clone(),
            timeout_ms,
            sse_first_frame_timeout_ms: 0,
            headers: provider_cfg.headers().to_vec(),
            auth_scheme: UpstreamAuthScheme::Bearer,
        };
        match execute_attempt(dispatch.auth, wire_req).await {
            ProviderAttemptOutcome::BufferedSuccess { status, body, .. } => {
                let ev = success_health_event(state.health_store.state(&pid));
                let _ = state.health_store.apply_event(&pid, ev);
                emit_access_log(&AccessLogEntry {
                    event: "completed",
                    req_seq: Some(req_seq),
                    server_id: state.server.id().as_str(),
                    port: state.server.port(),
                    entry_protocol: "openai-images",
                    route_pool: Some("image"),
                    endpoint: Some(IMAGES_PATH),
                    project: None,
                    color_key: None,
                    session_id: None,
                    target_provider: pid.as_str(),
                    target_model: &dispatch.model,
                    key_alias: &dispatch.key_alias,
                    stream: false,
                    status,
                    latency_ms: started.elapsed().as_millis() as u64,
                    finish_reason: None,
                    usage_in: None,
                    usage_out: None,
                    usage_cached: None,
                    usage_total: None,
                    error_hint: None,
                });
                let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
                return (code, Json(body)).into_response();
            }
            ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
                let hint = crate::access_log::sanitize_error_hint(&body);
                last_status = status;
                last_err = serde_json::from_str::<Value>(&body)
                    .unwrap_or_else(|_| json!({ "error": { "message": body } }));
                emit_access_log(&AccessLogEntry {
                    event: "failed",
                    req_seq: Some(req_seq),
                    server_id: state.server.id().as_str(),
                    port: state.server.port(),
                    entry_protocol: "openai-images",
                    route_pool: Some("image"),
                    endpoint: Some(IMAGES_PATH),
                    project: None,
                    color_key: None,
                    session_id: None,
                    target_provider: pid.as_str(),
                    target_model: &dispatch.model,
                    key_alias: &dispatch.key_alias,
                    stream: false,
                    status,
                    latency_ms: started.elapsed().as_millis() as u64,
                    finish_reason: None,
                    usage_in: None,
                    usage_out: None,
                    usage_cached: None,
                    usage_total: None,
                    error_hint: Some(hint.as_str()),
                });
                excluded.push(pid);
            }
            ProviderAttemptOutcome::TransportError { message } => {
                last_status = 502;
                last_err = json!({ "error": { "message": message } });
                excluded.push(pid);
            }
            ProviderAttemptOutcome::StreamingSuccess { status, .. } => {
                last_status = status;
                last_err = json!({ "error": { "message": "UNEXPECTED_IMAGE_STREAM" } });
                excluded.push(pid);
            }
        }
    }

    let code = StatusCode::from_u16(last_status).unwrap_or(StatusCode::BAD_GATEWAY);
    (code, Json(last_err)).into_response()
}
