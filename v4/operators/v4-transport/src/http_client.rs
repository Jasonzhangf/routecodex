//! Thin reqwest HTTP/SSE upstream buffering shell consuming linear `DispatchAuth`.
//!
//! Allowlisted in `.appsdk/shell-manifest.json`.

use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use v4_ontology::sealed::{DispatchAuth, SealedState};
use v4_ontology::states::{
    ProviderAttemptEvent, ProviderAttemptState, PROVIDER_ATTEMPT_TRANSITIONS,
};

/// Wire request issued to one upstream provider attempt.
#[derive(Debug, Clone)]
pub struct ProviderWireRequest {
    pub base_url: String,
    pub path: String,
    pub api_key: String,
    pub body: Value,
    pub timeout_ms: u64,
}

/// Outcome of one buffered upstream provider HTTP attempt.
#[derive(Debug, Clone)]
pub enum ProviderAttemptOutcome {
    BufferedSuccess {
        status: u16,
        body: Value,
        raw_text: String,
    },
    UpstreamHttpError {
        status: u16,
        body: String,
    },
    TransportError {
        message: String,
    },
}

fn advance_attempt(
    state: SealedState<ProviderAttemptState>,
    event: ProviderAttemptEvent,
) -> Result<SealedState<ProviderAttemptState>, String> {
    state
        .advance(PROVIDER_ATTEMPT_TRANSITIONS, event)
        .map(|(next, _action)| next)
        .map_err(str::to_owned)
}

fn release_attempt(state: SealedState<ProviderAttemptState>) {
    if let Err(err) = advance_attempt(state, ProviderAttemptEvent::Release) {
        eprintln!("provider attempt release transition rejected: {err}");
    }
}

fn build_target_url(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let raw_suffix = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let suffix = if base.ends_with("/v1") && raw_suffix.starts_with("/v1/") {
        &raw_suffix[3..]
    } else if base.ends_with("/v1beta") && raw_suffix.starts_with("/v1beta/") {
        &raw_suffix[7..]
    } else {
        &raw_suffix
    };
    format!("{base}{suffix}")
}

fn insert_non_empty(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(s) = value.filter(|s| !s.is_empty()) {
        map.insert(key.to_owned(), json!(s));
    }
}

fn merge_tool_call_function(entry: &mut Map<String, Value>, func_delta: &Map<String, Value>) {
    let func_entry = entry
        .entry("function".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(func_obj) = func_entry.as_object_mut() else {
        return;
    };
    insert_non_empty(func_obj, "name", func_delta.get("name").and_then(Value::as_str));
    if let Some(args_piece) = func_delta.get("arguments").and_then(Value::as_str) {
        let prev = func_obj.get("arguments").and_then(Value::as_str).unwrap_or("");
        let merged = format!("{prev}{args_piece}");
        func_obj.insert("arguments".to_owned(), json!(merged));
    }
}

fn merge_tool_call_delta(acc: &mut BTreeMap<usize, Map<String, Value>>, delta_calls: &[Value]) {
    for obj in delta_calls.iter().filter_map(Value::as_object) {
        let index = obj.get("index").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(acc.len());
        let entry = acc.entry(index).or_insert_with(Map::new);
        insert_non_empty(entry, "id", obj.get("id").and_then(Value::as_str));
        insert_non_empty(entry, "type", obj.get("type").and_then(Value::as_str));
        if let Some(func_delta) = obj.get("function").and_then(Value::as_object) {
            merge_tool_call_function(entry, func_delta);
        }
    }
}

struct SseFoldState {
    id: Option<String>,
    created: Option<Value>,
    model: Option<String>,
    role: String,
    content: String,
    refusal: String,
    finish_reason: Option<String>,
    usage: Option<Value>,
    tool_calls: BTreeMap<usize, Map<String, Value>>,
}

impl SseFoldState {
    fn new() -> Self {
        Self {
            id: None,
            created: None,
            model: None,
            role: "assistant".to_owned(),
            content: String::new(),
            refusal: String::new(),
            finish_reason: None,
            usage: None,
            tool_calls: BTreeMap::new(),
        }
    }

    fn apply_delta(&mut self, delta: &Map<String, Value>) {
        if let Some(r) = delta.get("role").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            self.role = r.to_owned();
        }
        if let Some(piece) = delta.get("content").and_then(Value::as_str) {
            self.content.push_str(piece);
        }
        if let Some(piece) = delta.get("refusal").and_then(Value::as_str) {
            self.refusal.push_str(piece);
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            merge_tool_call_delta(&mut self.tool_calls, calls);
        }
    }

    fn apply_chunk(&mut self, chunk: &Value) {
        self.id = self.id.take().or_else(|| chunk.get("id").and_then(Value::as_str).map(str::to_owned));
        self.created = self.created.take().or_else(|| chunk.get("created").cloned());
        self.model = self.model.take().or_else(|| chunk.get("model").and_then(Value::as_str).map(str::to_owned));
        if let Some(u) = chunk.get("usage").filter(|u| !u.is_null()) {
            self.usage = Some(u.clone());
        }
        let Some(choice) = chunk.get("choices").and_then(Value::as_array).and_then(|a| a.first()) else {
            return;
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(reason.to_owned());
        }
        if let Some(delta) = choice.get("delta").and_then(Value::as_object) {
            self.apply_delta(delta);
        }
    }

    fn into_json(self) -> Value {
        let mut message = Map::new();
        message.insert("role".to_owned(), json!(self.role));
        let content_val = if self.content.is_empty() { Value::Null } else { json!(self.content) };
        message.insert("content".to_owned(), content_val);
        if !self.refusal.is_empty() {
            message.insert("refusal".to_owned(), json!(self.refusal));
        }
        if !self.tool_calls.is_empty() {
            message.insert("tool_calls".to_owned(), Value::Array(self.tool_calls.into_values().map(Value::Object).collect()));
        }
        let mut root = json!({
            "id": self.id.unwrap_or_else(|| "chatcmpl-v4-folded".to_owned()),
            "object": "chat.completion",
            "created": self.created.unwrap_or_else(|| json!(0)),
            "model": self.model.unwrap_or_default(),
            "choices": [{
                "index": 0,
                "message": Value::Object(message),
                "finish_reason": self.finish_reason.unwrap_or_else(|| "stop".to_owned()),
            }]
        });
        if let (Some(u), Some(obj)) = (self.usage, root.as_object_mut()) {
            obj.insert("usage".to_owned(), u);
        }
        root
    }
}

/// Fold buffered OpenAI Chat SSE `data:` frames into a single completion JSON object.
pub fn fold_sse_to_completion_json(raw_sse: &str) -> Result<Value, String> {
    let mut state = SseFoldState::new();
    for payload in raw_sse.lines().filter_map(|l| l.trim().strip_prefix("data:")).map(str::trim).filter(|p| !p.is_empty()) {
        if payload == "[DONE]" {
            break;
        }
        let chunk: Value = serde_json::from_str(payload)
            .map_err(|err| format!("SSE_CHUNK_JSON_INVALID: {err}"))?;
        state.apply_chunk(&chunk);
    }
    Ok(state.into_json())
}

async fn buffer_response_text(resp: reqwest::Response) -> Result<String, String> {
    let mut bytes = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let piece = chunk.map_err(|err| format!("UPSTREAM_STREAM_READ_ERROR: {err}"))?;
        bytes.extend_from_slice(&piece);
    }
    String::from_utf8(bytes).map_err(|err| format!("UPSTREAM_UTF8_ERROR: {err}"))
}

fn fail_attempt(
    state: SealedState<ProviderAttemptState>,
    event: ProviderAttemptEvent,
    message: String,
) -> ProviderAttemptOutcome {
    if let Ok(next) = advance_attempt(state, event) {
        release_attempt(next);
    }
    ProviderAttemptOutcome::TransportError { message }
}

fn parse_buffered_body(is_sse: bool, raw_text: &str) -> Result<Value, String> {
    if is_sse {
        fold_sse_to_completion_json(raw_text)
    } else if raw_text.trim().is_empty() {
        Ok(json!({}))
    } else {
        serde_json::from_str::<Value>(raw_text).map_err(|err| format!("UPSTREAM_JSON_INVALID: {err}"))
    }
}

fn settle_attempt_response(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    is_sse: bool,
    raw_text: String,
) -> ProviderAttemptOutcome {
    if !(200..300).contains(&status) {
        if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
            release_attempt(s_http);
        }
        return ProviderAttemptOutcome::UpstreamHttpError { status, body: raw_text };
    }
    match parse_buffered_body(is_sse, &raw_text) {
        Ok(body) => {
            if let Ok(s_ok) = advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
                release_attempt(s_ok);
            }
            ProviderAttemptOutcome::BufferedSuccess { status, body, raw_text }
        }
        Err(message) => fail_attempt(state, ProviderAttemptEvent::ReceiveTransportError, message),
    }
}

/// Execute one upstream provider POST attempt while consuming linear `DispatchAuth`.
pub async fn execute_attempt(auth: DispatchAuth, req: ProviderWireRequest) -> ProviderAttemptOutcome {
    let (_provider_id, _attempt_id) = auth.consume();
    let state = match advance_attempt(SealedState::<ProviderAttemptState>::init(), ProviderAttemptEvent::BuildWire) {
        Ok(next) => next,
        Err(message) => return ProviderAttemptOutcome::TransportError { message },
    };
    let client = match reqwest::Client::builder().timeout(Duration::from_millis(req.timeout_ms.max(100))).build() {
        Ok(c) => c,
        Err(err) => return fail_attempt(state, ProviderAttemptEvent::ReceiveTransportError, format!("HTTP_CLIENT_BUILD_ERROR: {err}")),
    };
    let url = build_target_url(&req.base_url, &req.path);
    let request = client.post(&url).bearer_auth(&req.api_key).header("content-type", "application/json").json(&req.body);
    let state = match advance_attempt(state, ProviderAttemptEvent::Send) {
        Ok(next) => next,
        Err(message) => return ProviderAttemptOutcome::TransportError { message },
    };
    let resp = match request.send().await {
        Ok(r) => r,
        Err(err) => return fail_attempt(state, ProviderAttemptEvent::ReceiveTransportError, format!("UPSTREAM_SEND_ERROR: {err}")),
    };
    let status = resp.status().as_u16();
    let is_sse = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
    match buffer_response_text(resp).await {
        Ok(raw_text) => settle_attempt_response(state, status, is_sse, raw_text),
        Err(message) => fail_attempt(state, ProviderAttemptEvent::ReceiveTransportError, message),
    }
}
