//! Thin reqwest HTTP/SSE upstream buffering shell consuming linear `DispatchAuth`.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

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
    let _ = advance_attempt(state, ProviderAttemptEvent::Release);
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

fn merge_tool_call_delta(acc: &mut BTreeMap<usize, Map<String, Value>>, delta_calls: &[Value]) {
    for item in delta_calls {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let index = obj
            .get("index")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(acc.len());
        let entry = acc.entry(index).or_insert_with(Map::new);
        if let Some(id) = obj.get("id").and_then(Value::as_str) {
            if !id.is_empty() {
                entry.insert("id".to_owned(), json!(id));
            }
        }
        if let Some(kind) = obj.get("type").and_then(Value::as_str) {
            if !kind.is_empty() {
                entry.insert("type".to_owned(), json!(kind));
            }
        }
        if let Some(func_delta) = obj.get("function").and_then(Value::as_object) {
            let func_entry = entry
                .entry("function".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(func_obj) = func_entry.as_object_mut() {
                if let Some(name) = func_delta.get("name").and_then(Value::as_str) {
                    if !name.is_empty() {
                        func_obj.insert("name".to_owned(), json!(name));
                    }
                }
                if let Some(args_piece) = func_delta.get("arguments").and_then(Value::as_str) {
                    let prev = func_obj
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    func_obj.insert("arguments".to_owned(), json!(format!("{prev}{args_piece}")));
                }
            }
        }
    }
}

/// Fold buffered OpenAI Chat SSE `data:` frames into a single completion JSON object.
pub fn fold_sse_to_completion_json(raw_sse: &str) -> Result<Value, String> {
    let mut id: Option<String> = None;
    let mut created: Option<Value> = None;
    let mut model: Option<String> = None;
    let mut role = "assistant".to_owned();
    let mut content = String::new();
    let mut refusal = String::new();
    let mut finish_reason: Option<String> = None;
    let mut usage: Option<Value> = None;
    let mut tool_calls: BTreeMap<usize, Map<String, Value>> = BTreeMap::new();

    for line in raw_sse.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            break;
        }
        let chunk: Value = serde_json::from_str(payload)
            .map_err(|err| format!("SSE_CHUNK_JSON_INVALID: {err}"))?;
        if id.is_none() {
            id = chunk.get("id").and_then(Value::as_str).map(str::to_owned);
        }
        if created.is_none() {
            created = chunk.get("created").cloned();
        }
        if model.is_none() {
            model = chunk
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if let Some(u) = chunk.get("usage") {
            if !u.is_null() {
                usage = Some(u.clone());
            }
        }
        let Some(choice) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
        else {
            continue;
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            finish_reason = Some(reason.to_owned());
        }
        if let Some(delta) = choice.get("delta").and_then(Value::as_object) {
            if let Some(r) = delta.get("role").and_then(Value::as_str) {
                if !r.is_empty() {
                    role = r.to_owned();
                }
            }
            if let Some(piece) = delta.get("content").and_then(Value::as_str) {
                content.push_str(piece);
            }
            if let Some(refusal_piece) = delta.get("refusal").and_then(Value::as_str) {
                refusal.push_str(refusal_piece);
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                merge_tool_call_delta(&mut tool_calls, calls);
            }
        }
    }

    let mut message = Map::new();
    message.insert("role".to_owned(), json!(role));
    if !content.is_empty() {
        message.insert("content".to_owned(), json!(content));
    } else {
        message.insert("content".to_owned(), Value::Null);
    }
    if !refusal.is_empty() {
        message.insert("refusal".to_owned(), json!(refusal));
    }
    if !tool_calls.is_empty() {
        let calls: Vec<Value> = tool_calls.into_values().map(Value::Object).collect();
        message.insert("tool_calls".to_owned(), Value::Array(calls));
    }

    let mut root = json!({
        "id": id.unwrap_or_else(|| "chatcmpl-v4-folded".to_owned()),
        "object": "chat.completion",
        "created": created.unwrap_or_else(|| json!(0)),
        "model": model.unwrap_or_default(),
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason.unwrap_or_else(|| "stop".to_owned()),
        }]
    });
    if let (Some(u), Some(obj)) = (usage, root.as_object_mut()) {
        obj.insert("usage".to_owned(), u);
    }
    Ok(root)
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

/// Execute one upstream provider POST attempt while consuming linear `DispatchAuth`.
pub async fn execute_attempt(
    auth: DispatchAuth,
    req: ProviderWireRequest,
) -> ProviderAttemptOutcome {
    let (_provider_id, _attempt_id) = auth.consume();
    let state = SealedState::<ProviderAttemptState>::init();

    let state = match advance_attempt(state, ProviderAttemptEvent::BuildWire) {
        Ok(next) => next,
        Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
    };

    let timeout = Duration::from_millis(req.timeout_ms.max(100));
    let client = match reqwest::Client::builder().timeout(timeout).build() {
        Ok(c) => c,
        Err(err) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError {
                message: format!("HTTP_CLIENT_BUILD_ERROR: {err}"),
            };
        }
    };

    let url = build_target_url(&req.base_url, &req.path);
    let request = client
        .post(&url)
        .bearer_auth(&req.api_key)
        .header("content-type", "application/json")
        .json(&req.body);

    let state = match advance_attempt(state, ProviderAttemptEvent::Send) {
        Ok(next) => next,
        Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
    };

    let resp = match request.send().await {
        Ok(r) => r,
        Err(err) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError {
                message: format!("UPSTREAM_SEND_ERROR: {err}"),
            };
        }
    };

    let status = resp.status().as_u16();
    let is_sse = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false);

    let raw_text = match buffer_response_text(resp).await {
        Ok(t) => t,
        Err(message) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError { message };
        }
    };

    if !(200..300).contains(&status) {
        if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
            release_attempt(s_http);
        }
        return ProviderAttemptOutcome::UpstreamHttpError {
            status,
            body: raw_text,
        };
    }

    let parsed = if is_sse {
        fold_sse_to_completion_json(&raw_text)
    } else if raw_text.trim().is_empty() {
        Ok(json!({}))
    } else {
        serde_json::from_str::<Value>(&raw_text)
            .map_err(|err| format!("UPSTREAM_JSON_INVALID: {err}"))
    };

    match parsed {
        Ok(body) => {
            if let Ok(s_ok) = advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
                release_attempt(s_ok);
            }
            ProviderAttemptOutcome::BufferedSuccess {
                status,
                body,
                raw_text,
            }
        }
        Err(message) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            ProviderAttemptOutcome::TransportError { message }
        }
    }
}
