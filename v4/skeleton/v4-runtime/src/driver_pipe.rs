// @chip:circuit-pure
//! Pure request/attempt/response shaping, protocol-endpoint tables,
//! continuation body helpers, and error-fact builders for `driver`.

use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Value};
use v4_compat::{
    normalize_responses_function_tools, strip_foreign_encrypted_content, v4_compat_apply_circuit,
    CompatApplyInput, DEFAULT_COMPAT_APPLY_POLICY,
};
use v4_error::{ErrorSourceFacts, ErrorSourceKind};
use v4_ontology::sealed::{AttemptId, ProviderId};
use v4_protocol::{
    format_sse_frame, project_history_images_to_text, v4_protocol_project_request_circuit,
    RequestProjectInput, SseFrame, StreamTranslator, WireProtocol, DEFAULT_PROTOCOL_PROJECT_POLICY,
};
use v4_router::{CandidateSpec, RouteSelectInput};
use v4_transport::{ProviderWireRequest, SseLineTranslator, StreamUsageSummary};

use crate::access_log::unix_ts_ms;
use crate::candidate_plan::auth_scheme_for_protocol;
use crate::event_ring::RecentEvent;
use crate::sample_capture::OwnedFailedSample;

const ENDPOINT_PROTOCOL_TABLE: &[(WireProtocol, &str)] = &[
    (WireProtocol::OpenAiChat, "/v1/chat/completions"),
    (WireProtocol::OpenAiResponses, "/v1/responses"),
    (WireProtocol::AnthropicMessages, "/v1/messages"),
    (WireProtocol::GeminiChat, "/v1beta/models"),
];

pub(super) fn endpoint_for_protocol(proto: WireProtocol) -> &'static str {
    v4_ontology::l0::lut_or_default(ENDPOINT_PROTOCOL_TABLE, proto, "/v1/chat/completions")
}

pub(super) fn frames_to_bytes(frames: Vec<SseFrame>) -> Vec<Vec<u8>> {
    frames
        .into_iter()
        .map(|frame| format_sse_frame(&frame).into_bytes())
        .collect()
}

pub(super) struct ProtocolSseTranslator(pub StreamTranslator);

impl SseLineTranslator for ProtocolSseTranslator {
    fn is_responses_output(&self) -> bool {
        cmp::eq(self.0.client_protocol(), WireProtocol::OpenAiResponses)
    }

    fn translate_line(&mut self, line: &str) -> Vec<Vec<u8>> {
        frames_to_bytes(self.0.push_line(line))
    }

    fn finish(&mut self) -> Vec<Vec<u8>> {
        frames_to_bytes(self.0.finish())
    }
}

pub(super) fn resolve_want_stream(force_stream: Option<bool>, req_body: &Value) -> bool {
    force_stream.unwrap_or_else(|| {
        req_body
            .get("stream")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    })
}

pub(super) fn resolve_requested_model(
    model_hint: Option<String>,
    req_body: &Value,
) -> Option<String> {
    model_hint
        .or_else(|| {
            req_body
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .filter(|m| logic::not(m.is_empty()))
}

pub(super) fn extract_previous_response_id(req_body: &Value) -> Option<&str> {
    req_body
        .get("previous_response_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
}

pub(super) fn req_turn_items(entry_protocol: WireProtocol, body: &Value) -> Vec<Value> {
    let responses_items = body
        .get("input")
        .and_then(|input| {
            input.as_array().cloned().or_else(|| {
                input
                    .as_str()
                    .map(|s| vec![json!({ "role": "user", "content": s })])
            })
        })
        .unwrap_or_default();
    let chat_items = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    mux::mux2_owned(
        cmp::eq(entry_protocol, WireProtocol::OpenAiResponses),
        responses_items,
        chat_items,
    )
}

pub(super) fn merge_continuation_body(
    entry_protocol: WireProtocol,
    req_body: &Value,
    prior: Vec<Value>,
    bind_history: bool,
) -> (Value, Vec<Value>) {
    let current = req_turn_items(entry_protocol, req_body);
    let mut merged = prior;
    merged.extend(current.iter().cloned());
    let mut bound_body = req_body.clone();
    let field_key = mux::mux2(
        cmp::eq(entry_protocol, WireProtocol::OpenAiResponses),
        "input",
        "messages",
    );
    bound_body.as_object_mut().into_iter().for_each(|obj| {
        obj.insert(field_key.to_owned(), Value::Array(merged.clone()));
    });
    mux::mux2_owned(
        bind_history,
        (bound_body, merged),
        (req_body.clone(), current),
    )
}

pub(super) fn extract_assistant_reply_text(body: &Value) -> Option<&str> {
    body.get("output")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .filter(|it| cmp::eq(it.get("type").and_then(Value::as_str), Some("message")))
                .next()
        })
        .and_then(|msg| msg.get("content"))
        .and_then(Value::as_array)
        .and_then(|parts| parts.iter().find_map(|p| p.get("text").and_then(Value::as_str)))
        .or_else(|| {
            body.get("choices")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
        })
        .filter(|s| logic::not(s.is_empty()))
}

pub(super) fn append_assistant_reply(
    mut history: Vec<Value>,
    body: &Value,
) -> Option<(String, Vec<Value>)> {
    let resp_id = body
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| logic::not(s.trim().is_empty()))?
        .to_owned();
    history.extend(
        extract_assistant_reply_text(body)
            .map(|text| json!({ "role": "assistant", "content": text })),
    );
    Some((resp_id, history))
}

pub(super) struct OutboundRequestSpec<'a> {
    pub entry_protocol: WireProtocol,
    pub target_protocol: WireProtocol,
    pub base_url: &'a str,
    pub compat_profile: Option<&'a str>,
    pub timeout_ms: u64,
    pub sse_first_frame_timeout_ms: u64,
    pub headers: Vec<(String, String)>,
    pub model: &'a str,
    pub req_body: &'a Value,
    pub api_key: String,
    pub upstream_stream: bool,
}

pub(super) fn build_outbound_request_pure(
    spec: OutboundRequestSpec<'_>,
) -> Result<ProviderWireRequest, String> {
    let projected = v4_protocol_project_request_circuit()
        .run(
            &DEFAULT_PROTOCOL_PROJECT_POLICY,
            RequestProjectInput {
                entry_protocol: spec.entry_protocol,
                target_protocol: spec.target_protocol,
                body: spec.req_body.clone(),
                model: spec.model.to_owned(),
            },
        )
        .map_err(|err| format!("PROJECT_REQUEST_FAILED: {err}"))?;
    let compat_out = v4_compat_apply_circuit()
        .run(
            &DEFAULT_COMPAT_APPLY_POLICY,
            CompatApplyInput {
                profile: spec.compat_profile.map(str::to_owned),
                body: projected.body,
            },
        )
        .map_err(|err| format!("COMPAT_APPLY_FAILED: {err}"))?;
    let is_responses = cmp::eq(spec.target_protocol, WireProtocol::OpenAiResponses);
    let strip_agent = cmp::eq(
        spec.compat_profile,
        Some("responses:xingchiapi-agent-message"),
    );
    let sanitized = mux::gate_opt(is_responses, ()).into_iter().try_fold(
        compat_out.body,
        |body, _| {
            let norm = normalize_responses_function_tools(body);
            strip_foreign_encrypted_content(norm, strip_agent)
        },
    )?;
    let set_stream = cmp::ne(spec.target_protocol, WireProtocol::GeminiChat);
    let body = mux::gate_opt(set_stream, ()).into_iter().fold(sanitized, |mut b, _| {
        b.as_object_mut().into_iter().for_each(|obj| {
            obj.insert("stream".to_owned(), Value::Bool(spec.upstream_stream));
        });
        b
    });
    Ok(ProviderWireRequest {
        base_url: spec.base_url.to_owned(),
        path: projected.path,
        api_key: spec.api_key,
        body,
        timeout_ms: spec.timeout_ms,
        sse_first_frame_timeout_ms: spec.sse_first_frame_timeout_ms,
        headers: spec.headers,
        auth_scheme: auth_scheme_for_protocol(spec.target_protocol),
    })
}

pub(super) fn select_attempt_body(
    requires_vision: bool,
    effective_vision: bool,
    effective_req_body: &Value,
) -> Value {
    let strip_images = logic::and(requires_vision, logic::not(effective_vision));
    mux::mux2_owned(
        strip_images,
        project_history_images_to_text(effective_req_body),
        effective_req_body.clone(),
    )
}

pub(super) fn build_route_select_input(
    candidates: Vec<CandidateSpec>,
    excluded: Vec<ProviderId>,
    attempt_id: AttemptId,
    rotation_cursor: usize,
    effective_vision: bool,
    pinned: Option<&(ProviderId, String, String)>,
) -> RouteSelectInput {
    let base = RouteSelectInput::new(candidates, excluded, attempt_id)
        .with_rotation(rotation_cursor)
        .with_vision_required(effective_vision);
    pinned.into_iter().fold(base, |input, (pin_pid, _, pin_key)| {
        let key_opt = mux::gate_opt(logic::not(pin_key.is_empty()), pin_key.clone());
        input.with_affinity(pin_pid.clone(), key_opt)
    })
}

pub(super) fn is_relay_streaming_eligible(
    direct_stream: bool,
    entry_protocol: WireProtocol,
    target_protocol: WireProtocol,
    want_stream: bool,
    upstream_stream: bool,
    compat_profile: Option<&str>,
) -> bool {
    logic::and(
        logic::not(direct_stream),
        logic::and(
            cmp::ne(entry_protocol, target_protocol),
            logic::and(
                want_stream,
                logic::and(upstream_stream, compat_profile.is_none()),
            ),
        ),
    )
}

pub(super) fn is_incomplete_body(body: &Value) -> bool {
    let status = body.get("status").and_then(Value::as_str);
    logic::or(
        cmp::eq(status, Some("incomplete")),
        cmp::eq(status, Some("failed")),
    )
}

pub(super) fn transport_facts(
    has_remaining_candidate: bool,
    provider_id: ProviderId,
) -> ErrorSourceFacts {
    ErrorSourceFacts {
        kind: ErrorSourceKind::TransportError,
        status: None,
        has_remaining_candidate,
        provider_id: Some(provider_id),
    }
}

pub(super) fn empty_502_facts(
    has_remaining_candidate: bool,
    provider_id: ProviderId,
) -> ErrorSourceFacts {
    ErrorSourceFacts {
        kind: ErrorSourceKind::EmptyResponse502,
        status: Some(502),
        has_remaining_candidate,
        provider_id: Some(provider_id),
    }
}

pub(super) fn upstream_http_facts(
    status: u16,
    has_remaining_candidate: bool,
    provider_id: ProviderId,
) -> ErrorSourceFacts {
    ErrorSourceFacts {
        kind: ErrorSourceKind::UpstreamHttp,
        status: Some(status),
        has_remaining_candidate,
        provider_id: Some(provider_id),
    }
}

pub(super) struct LogRecordSpec<'a> {
    pub event: &'a str,
    pub req_seq: u64,
    pub server_id: &'a str,
    pub port: u16,
    pub entry_protocol: WireProtocol,
    pub route_pool: &'a str,
    pub project: Option<&'a str>,
    pub color_key: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub provider_id: &'a str,
    pub model: &'a str,
    pub key_alias: &'a str,
    pub stream: bool,
    pub status: u16,
    pub latency_ms: u64,
    pub usage: Option<&'a StreamUsageSummary>,
    pub error_hint: Option<&'a str>,
}

pub(super) fn build_recent_event(spec: &LogRecordSpec<'_>) -> RecentEvent {
    RecentEvent {
        ts: unix_ts_ms(),
        event: spec.event.to_owned(),
        req_seq: spec.req_seq,
        server_id: spec.server_id.to_owned(),
        port: spec.port,
        entry_protocol: spec.entry_protocol.as_str().to_owned(),
        route_pool: spec.route_pool.to_owned(),
        endpoint: endpoint_for_protocol(spec.entry_protocol).to_owned(),
        project: spec.project.map(str::to_owned),
        target_provider: spec.provider_id.to_owned(),
        target_model: spec.model.to_owned(),
        key_alias: spec.key_alias.to_owned(),
        stream: spec.stream,
        status: spec.status,
        latency_ms: spec.latency_ms,
        finish_reason: spec.usage.and_then(|u| u.finish_reason.clone()),
        usage_in: spec.usage.and_then(|u| u.input_tokens),
        usage_out: spec.usage.and_then(|u| u.output_tokens),
        usage_cached: spec.usage.and_then(|u| u.cached_tokens),
        usage_total: spec.usage.and_then(|u| u.total_tokens),
        error_hint: spec.error_hint.map(str::to_owned),
    }
}

pub(super) fn build_failed_sample(
    req_seq: u64,
    srv_port: u16,
    entry_protocol: WireProtocol,
    prov: &str,
    model: &str,
    status: u16,
    hint: &str,
    req: &Value,
    body: &str,
) -> OwnedFailedSample {
    OwnedFailedSample::from_parts(
        req_seq,
        srv_port,
        entry_protocol.as_str(),
        prov,
        model,
        status,
        hint,
        req,
        body,
    )
}
