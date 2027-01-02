//! Thin `POST /v1/images/generations` forwarding shell using `OpenAiImages` pool candidates.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::sync::Arc;
use std::time::Instant;

use pipeline_runtime::ontology::CompositeChip;
use serde_json::Value;
use uuid::Uuid;
use v4_config::{CompiledInterface, CompiledProvider};
use v4_error::{classify_upstream_error, UpstreamErrorDisposition};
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
    plan_attempt_candidates, provider_has_healthy_sibling_key, success_health_event,
    ExpandedCandidate,
};
use crate::driver::{apply_failure_cooldown, resolve_provider_key, AppState, DriverOutcome};

const IMAGES_PATH: &str = "/v1/images/generations";

fn select_image_candidate(
    state: &AppState,
    excluded: &[ProviderId],
    rotation: usize,
) -> Option<(Vec<Vec<ExpandedCandidate>>, SelectedDispatch)> {
    let tiers = expand_image_candidates(&state.manifest, &state.server, &state.health_store);
    let (candidates, _) = plan_attempt_candidates(&tiers, excluded, false, None);
    if candidates.is_empty() { return None; }
    let attempt_id = AttemptId::parse(&format!("img-{}", Uuid::new_v4().simple())).ok()?;
    let input = RouteSelectInput::new(candidates, excluded.to_vec(), attempt_id).with_rotation(rotation);
    match v4_router_select_circuit().run(&DEFAULT_ROUTER_SELECT_POLICY, input) {
        Ok(RouteSelectOutcome::Selected(dispatch)) => Some((tiers, dispatch)),
        _ => None,
    }
}

fn ensure_default_image_model(req_body: &mut Value, model: &str) {
    let Some(obj) = req_body.as_object_mut() else { return };
    let has_model = obj.get("model").and_then(Value::as_str).is_some_and(|m| !m.trim().is_empty());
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
) -> Result<ProviderWireRequest, String> {
    let iface = find_interface_override(tiers, &dispatch.provider_id, &dispatch.key_alias, &dispatch.model);
    let base_url = iface.and_then(|n| provider_cfg.interface(n)).map_or(provider_cfg.base_url(), CompiledInterface::base_url).to_owned();
    let timeout_ms = if provider_cfg.timeout_ms() > 0 { provider_cfg.timeout_ms() } else { default_timeout };
    let api_key = resolve_provider_key(provider_cfg, &dispatch.key_alias)?;
    ensure_default_image_model(req_body, &dispatch.model);
    Ok(ProviderWireRequest {
        base_url, path: IMAGES_PATH.to_owned(), api_key, body: req_body.clone(),
        timeout_ms, sse_first_frame_timeout_ms: 0, headers: provider_cfg.headers().to_vec(),
        auth_scheme: UpstreamAuthScheme::Bearer,
    })
}

struct ImageTarget { provider_id: ProviderId, model: String, key_alias: String }

fn emit_image_log(
    state: &AppState, req_seq: u64, started: Instant, event: &str,
    target: &ImageTarget, status: u16, error_hint: Option<&str>,
) {
    emit_access_log(&AccessLogEntry {
        event, req_seq: Some(req_seq), server_id: state.server.id().as_str(),
        port: state.server.port(), entry_protocol: "openai-images", route_pool: Some("image"),
        endpoint: Some(IMAGES_PATH), project: None, color_key: None, session_id: None,
        target_provider: target.provider_id.as_str(), target_model: &target.model,
        key_alias: &target.key_alias, stream: false, status,
        latency_ms: started.elapsed().as_millis() as u64, finish_reason: None,
        usage_in: None, usage_out: None, usage_cached: None, usage_total: None, error_hint,
    });
}

fn settle_image_http_error(
    state: &AppState,
    prov_cfg: &CompiledProvider,
    target: &ImageTarget,
    disp: UpstreamErrorDisposition,
    sibling_retries: &mut u32,
    excluded: &mut Vec<ProviderId>,
) {
    if disp.key_cooldown_ms > 0 {
        state.health_store.mark_key_cooldown(&target.provider_id, &target.key_alias, disp.key_cooldown_ms);
    }
    let max_siblings = prov_cfg.auth_entries().len().saturating_sub(1) as u32;
    let has_sib = provider_has_healthy_sibling_key(prov_cfg, &target.provider_id, &target.key_alias, &state.health_store);
    if disp.prefer_sibling_key && has_sib && *sibling_retries < max_siblings {
        *sibling_retries += 1;
        return;
    }
    *sibling_retries = 0;
    if disp.provider_cooldown_floor_ms > 0 {
        apply_failure_cooldown(&state.health_store, &target.provider_id, disp.provider_cooldown_floor_ms);
    }
    if !excluded.contains(&target.provider_id) { excluded.push(target.provider_id.clone()); }
}

fn settle_image_outcome(
    state: &AppState, req_seq: u64, started: Instant, prov_cfg: &CompiledProvider,
    target: &ImageTarget, outcome: ProviderAttemptOutcome,
    sibling_retries: &mut u32, excluded: &mut Vec<ProviderId>,
) -> Option<DriverOutcome> {
    match outcome {
        ProviderAttemptOutcome::BufferedSuccess { status, body, .. } => {
            let ev = success_health_event(state.health_store.state(&target.provider_id));
            if let Err(err) = state.health_store.apply_event(&target.provider_id, ev) {
                tracing::debug!(provider = %target.provider_id.as_str(), %err, "image health transition ignored");
            }
            emit_image_log(state, req_seq, started, "completed", target, status, None);
            return Some(DriverOutcome::Json { status, body });
        }
        ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
            let hint = sanitize_error_hint(&body);
            emit_image_log(state, req_seq, started, "failed", target, status, Some(&hint));
            let disp = classify_upstream_error(Some(status), &body);
            settle_image_http_error(state, prov_cfg, target, disp, sibling_retries, excluded);
        }
        ProviderAttemptOutcome::TransportError { message } => {
            let hint = sanitize_error_hint(&message);
            emit_image_log(state, req_seq, started, "failed", target, 502, Some(&hint));
            *sibling_retries = 0;
            apply_failure_cooldown(&state.health_store, &target.provider_id, 0);
            if !excluded.contains(&target.provider_id) { excluded.push(target.provider_id.clone()); }
        }
        ProviderAttemptOutcome::StreamingSuccess { status, .. } => {
            emit_image_log(state, req_seq, started, "failed", target, status, Some("UNEXPECTED_IMAGE_STREAM"));
            *sibling_retries = 0;
            if !excluded.contains(&target.provider_id) { excluded.push(target.provider_id.clone()); }
        }
    }
    None
}

/// Forward `POST /v1/images/generations` to the configured `OpenAiImages` pool.
pub async fn handle_images_generations(state: Arc<AppState>, mut req_body: Value) -> DriverOutcome {
    let (started, req_seq) = (Instant::now(), next_req_seq());
    let default_timeout = effective_residence_timeout_ms(&state.server);
    let rotation = state.health_store.next_rotation_index("image");
    let (mut excluded, mut sibling_retries): (Vec<ProviderId>, u32) = (Vec::new(), 0);
    loop {
        let Some((tiers, dispatch)) = select_image_candidate(&state, &excluded, rotation) else { break };
        let Some(provider_cfg) = state.manifest.provider(&dispatch.provider_id) else {
            sibling_retries = 0;
            excluded.push(dispatch.provider_id);
            continue;
        };
        let wire_req = match build_image_wire_req(&tiers, provider_cfg, &dispatch, &mut req_body, default_timeout) {
            Ok(req) => req,
            Err(err) => {
                tracing::debug!(provider = %dispatch.provider_id.as_str(), %err, "image wire build failed");
                sibling_retries = 0;
                excluded.push(dispatch.provider_id);
                continue;
            }
        };
        let target = ImageTarget { provider_id: dispatch.provider_id, model: dispatch.model, key_alias: dispatch.key_alias };
        let outcome = execute_attempt(dispatch.auth, wire_req).await;
        if let Some(done) = settle_image_outcome(&state, req_seq, started, provider_cfg, &target, outcome, &mut sibling_retries, &mut excluded) {
            return done;
        }
    }
    DriverOutcome::TransportAbort { reason: "ERR_UPSTREAM_EXHAUSTED: no image provider available".to_owned() }
}
