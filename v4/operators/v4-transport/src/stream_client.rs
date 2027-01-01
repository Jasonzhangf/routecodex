//! Incremental upstream SSE streaming shell with pre-commit deliverable detection.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use crate::http_client::{
    advance_attempt, buffer_response_text, is_sse_response, prepare_authorized_request,
    release_attempt, ProviderAttemptOutcome, ProviderWireRequest, StreamUsageSummary,
};
use crate::sse_fold::fold_sse_to_completion_json;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;
use v4_ontology::sealed::{DispatchAuth, SealedState};
use v4_ontology::states::{ProviderAttemptEvent, ProviderAttemptState};

const STREAM_CHANNEL_CAPACITY: usize = 32;

/// Optional incremental SSE line translator hook decoupling `v4-transport` from `v4-protocol`.
pub trait SseLineTranslator: Send {
    fn translate_line(&mut self, line: &str) -> Vec<Vec<u8>>;
    fn finish(&mut self) -> Vec<Vec<u8>>;
}

fn effective_first_frame_timeout_ms(req: &ProviderWireRequest) -> u64 {
    let total = req.timeout_ms.max(100);
    if req.sse_first_frame_timeout_ms > 0 {
        req.sse_first_frame_timeout_ms.min(total)
    } else {
        total
    }
}

#[derive(Debug, Default, Clone)]
struct StreamUsageAccumulator {
    finish_reason: Option<String>,
    input_tokens: Option<u64>,
    anthropic_input_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_creation_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cached_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

impl StreamUsageAccumulator {
    fn observe_value(&mut self, value: &Value) {
        let usage = value
            .get("response")
            .and_then(|r| r.get("usage"))
            .or_else(|| value.get("message").and_then(|m| m.get("usage")))
            .or_else(|| value.get("usage"));

        if let Some(u) = usage.filter(|v| v.is_object()) {
            let has_prompt = u.get("prompt_tokens").and_then(Value::as_u64);
            let has_cache_read = u.get("cache_read_input_tokens").and_then(Value::as_u64);
            let has_cache_create = u.get("cache_creation_input_tokens").and_then(Value::as_u64);
            let is_anthropic_shape = has_prompt.is_none()
                && (has_cache_read.is_some()
                    || has_cache_create.is_some()
                    || value.get("type").and_then(Value::as_str) == Some("message")
                    || value.get("type").and_then(Value::as_str) == Some("message_start")
                    || value.get("type").and_then(Value::as_str) == Some("message_delta")
                    || value.get("message").is_some());

            if let Some(p) = has_prompt {
                self.input_tokens = Some(p);
            } else if let Some(inp) = u.get("input_tokens").and_then(Value::as_u64) {
                if is_anthropic_shape {
                    self.anthropic_input_tokens = Some(inp);
                } else {
                    self.input_tokens = Some(inp);
                }
            }
            if let Some(cr) = has_cache_read {
                self.cache_read_tokens = Some(cr);
            }
            if let Some(cc) = has_cache_create {
                self.cache_creation_tokens = Some(cc);
            }
            if let Some(out) = u
                .get("completion_tokens")
                .or_else(|| u.get("output_tokens"))
                .and_then(Value::as_u64)
            {
                self.output_tokens = Some(out);
            }
            if let Some(cached) = u
                .get("prompt_tokens_details")
                .or_else(|| u.get("input_tokens_details"))
                .and_then(|d| d.get("cached_tokens"))
                .and_then(Value::as_u64)
            {
                self.cached_tokens = Some(cached);
            }
            if let Some(total) = u.get("total_tokens").and_then(Value::as_u64) {
                self.total_tokens = Some(total);
            }
        }

        if let Some(meta) = value.get("usageMetadata").filter(|v| v.is_object()) {
            if let Some(p) = meta.get("promptTokenCount").and_then(Value::as_u64) {
                self.input_tokens = Some(p);
            }
            if let Some(c) = meta.get("candidatesTokenCount").and_then(Value::as_u64) {
                self.output_tokens = Some(c);
            }
            if let Some(t) = meta.get("totalTokenCount").and_then(Value::as_u64) {
                self.total_tokens = Some(t);
            }
            if let Some(cached) = meta.get("cachedContentTokenCount").and_then(Value::as_u64) {
                self.cached_tokens = Some(cached);
            }
        }

        let finish = value
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("finish_reason"))
            .and_then(Value::as_str)
            .or_else(|| {
                value
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|c| c.get("finishReason"))
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                value
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
            })
            .or_else(|| value.get("stop_reason").and_then(Value::as_str))
            .or_else(|| {
                value
                    .get("response")
                    .and_then(|r| {
                        r.get("incomplete_details")
                            .and_then(|d| d.get("reason"))
                            .and_then(Value::as_str)
                            .or_else(|| r.get("status").and_then(Value::as_str))
                    })
                    .filter(|s| matches!(*s, "completed" | "incomplete" | "failed" | "max_output_tokens" | "content_filter"))
            })
            .or_else(|| {
                if value.get("object").and_then(Value::as_str) == Some("response") {
                    value
                        .get("incomplete_details")
                        .and_then(|d| d.get("reason"))
                        .and_then(Value::as_str)
                        .or_else(|| value.get("status").and_then(Value::as_str))
                        .filter(|s| !s.is_empty())
                } else {
                    None
                }
            });
        if let Some(reason) = finish.map(str::trim).filter(|s| !s.is_empty()) {
            self.finish_reason = Some(reason.to_owned());
        }
    }

    fn finish(&self) -> StreamUsageSummary {
        let uses_anthropic_split = self.input_tokens.is_none()
            && (self.anthropic_input_tokens.is_some()
                || self.cache_read_tokens.is_some()
                || self.cache_creation_tokens.is_some());
        let (input_tokens, cached_tokens) = if uses_anthropic_split {
            let eff_in = self.anthropic_input_tokens.map(|uncached| {
                uncached
                    .saturating_add(self.cache_read_tokens.unwrap_or(0))
                    .saturating_add(self.cache_creation_tokens.unwrap_or(0))
            });
            (eff_in, self.cache_read_tokens)
        } else {
            (self.input_tokens, self.cached_tokens)
        };
        let total_tokens = self.total_tokens.or_else(|| match (input_tokens, self.output_tokens) {
            (Some(i), Some(o)) => Some(i.saturating_add(o)),
            _ => None,
        });
        StreamUsageSummary {
            finish_reason: self.finish_reason.clone(),
            input_tokens,
            output_tokens: self.output_tokens,
            cached_tokens,
            total_tokens,
        }
    }
}

/// Extract usage and finish metadata from a buffered OpenAI Chat, Responses,
/// Anthropic Messages, or Gemini JSON response.
pub fn extract_usage_from_value(value: &Value) -> StreamUsageSummary {
    let mut acc = StreamUsageAccumulator::default();
    acc.observe_value(value);
    acc.finish()
}

fn has_non_empty_str(obj: &Value, key: &str) -> bool {
    obj.get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
}

fn message_has_deliverable_content(item: &Value) -> bool {
    item.get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts.iter().any(|p| {
                has_non_empty_str(p, "text") || has_non_empty_str(p, "refusal")
            })
        })
}

fn check_responses_item(item: &Value, require_payload: bool) -> bool {
    match item.get("type").and_then(Value::as_str).unwrap_or("") {
        "function_call" => !require_payload || has_non_empty_str(item, "arguments"),
        "custom_tool_call" => !require_payload || has_non_empty_str(item, "input"),
        "mcp_call" | "web_search_call" | "agent_message" => !require_payload,
        "message" => message_has_deliverable_content(item),
        _ => false,
    }
}

/// Return true if a Responses API output item represents deliverable assistant output.
pub fn is_deliverable_responses_item(item: &Value) -> bool {
    check_responses_item(item, false)
}

/// Return true if a Responses `output_item.added` item already carries deliverable payload
/// (prevents committing on empty shells that may immediately emit `response.failed`).
pub fn is_deliverable_responses_added_item(item: &Value) -> bool {
    check_responses_item(item, true)
}

/// Extract a terminal SSE failure message from `response.failed` / `error` events.
pub fn extract_terminal_sse_error(event_name: Option<&str>, chunk: &Value) -> Option<String> {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    let resp_failed = chunk
        .get("response")
        .and_then(|r| r.get("status"))
        .and_then(Value::as_str)
        == Some("failed");
    if ev != "response.failed" && ev != "error" && !resp_failed {
        return None;
    }
    let err_obj = chunk
        .get("response")
        .and_then(|r| r.get("error"))
        .or_else(|| chunk.get("error"));
    if let Some(obj) = err_obj.and_then(Value::as_object) {
        let code = obj.get("code").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
        let msg = obj.get("message").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
        return match (code, msg) {
            (Some(c), Some(m)) => Some(format!("code={c} message={m}")),
            (None, Some(m)) => Some(m.to_owned()),
            (Some(c), None) => Some(format!("code={c}")),
            (None, None) => Some("UPSTREAM_SSE_FAILED".to_owned()),
        };
    }
    if let Some(msg) = chunk.get("message").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        return Some(msg.to_owned());
    }
    Some("UPSTREAM_SSE_FAILED".to_owned())
}

fn is_deliverable_responses_event(ev: &str, chunk: &Value) -> bool {
    match ev {
        "response.output_text.delta"
        | "response.refusal.delta"
        | "response.function_call_arguments.delta"
        | "response.custom_tool_call_input.delta" => has_non_empty_str(chunk, "delta"),
        "response.output_text.done" => has_non_empty_str(chunk, "text"),
        "response.refusal.done" => has_non_empty_str(chunk, "refusal"),
        "response.function_call_arguments.done" => has_non_empty_str(chunk, "arguments"),
        "response.custom_tool_call_input.done" => has_non_empty_str(chunk, "input"),
        "response.output_item.added" => chunk
            .get("item")
            .is_some_and(is_deliverable_responses_added_item),
        "response.output_item.done" => chunk
            .get("item")
            .is_some_and(is_deliverable_responses_item),
        "response.completed" | "response.incomplete" => chunk
            .get("response")
            .and_then(|r| r.get("output"))
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(is_deliverable_responses_item)),
        _ => false,
    }
}

fn is_deliverable_anthropic_event(ev: &str, chunk: &Value) -> bool {
    match ev {
        "content_block_delta" => {
            let Some(delta) = chunk.get("delta") else {
                return false;
            };
            match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                "text_delta" => has_non_empty_str(delta, "text"),
                "input_json_delta" => has_non_empty_str(delta, "partial_json"),
                _ => false,
            }
        }
        "content_block_start" => {
            let Some(block) = chunk.get("content_block") else {
                return false;
            };
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => has_non_empty_str(block, "text"),
                "tool_use" => true,
                _ => false,
            }
        }
        _ => false,
    }
}

fn is_deliverable_gemini_chunk(chunk: &Value) -> bool {
    chunk
        .get("candidates")
        .and_then(Value::as_array)
        .is_some_and(|cands| {
            cands.iter().any(|cand| {
                cand.get("content")
                    .and_then(|c| c.get("parts"))
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts.iter().any(|part| {
                            let is_thought =
                                part.get("thought").and_then(Value::as_bool).unwrap_or(false);
                            if !is_thought && has_non_empty_str(part, "text") {
                                return true;
                            }
                            part.get("functionCall").is_some_and(Value::is_object)
                        })
                    })
            })
        })
}

fn is_deliverable_chat_chunk(chunk: &Value) -> bool {
    chunk
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|choice| {
                let Some(delta) = choice.get("delta") else {
                    return false;
                };
                if has_non_empty_str(delta, "content") || has_non_empty_str(delta, "refusal") {
                    return true;
                }
                if delta.get("tool_calls").and_then(Value::as_array).is_some_and(|calls| {
                    calls.iter().any(|call| {
                        has_non_empty_str(call, "id")
                            || call.get("function").is_some_and(|f| {
                                has_non_empty_str(f, "name") || has_non_empty_str(f, "arguments")
                            })
                    })
                }) {
                    return true;
                }
                delta.get("function_call").is_some_and(|f| {
                    has_non_empty_str(f, "name") || has_non_empty_str(f, "arguments")
                })
            })
        })
}

/// Return true if a parsed SSE JSON event carries deliverable assistant output
/// (excluding reasoning/thinking-only and metadata-only events).
pub fn is_deliverable_sse_chunk(event_name: Option<&str>, chunk: &Value) -> bool {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    if ev.starts_with("response.") {
        is_deliverable_responses_event(ev, chunk)
    } else if matches!(
        ev,
        "message_start"
            | "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta"
            | "message_stop"
    ) {
        is_deliverable_anthropic_event(ev, chunk)
    } else if chunk.get("candidates").is_some() {
        is_deliverable_gemini_chunk(chunk)
    } else {
        is_deliverable_chat_chunk(chunk)
    }
}

#[derive(Debug, Default)]
struct SsePreCommitScan {
    deliverable: bool,
    terminal_error: Option<String>,
}

fn observe_sse_line_scan(
    current_event: &mut Option<String>,
    usage_acc: Option<&mut StreamUsageAccumulator>,
    line: &str,
) -> SsePreCommitScan {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        *current_event = None;
        return SsePreCommitScan::default();
    }
    if let Some(ev) = trimmed.strip_prefix("event:") {
        let name = ev.trim();
        if !name.is_empty() {
            *current_event = Some(name.to_owned());
        }
        return SsePreCommitScan::default();
    }
    let Some(data) = trimmed.strip_prefix("data:") else {
        return SsePreCommitScan::default();
    };
    let payload = data.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return SsePreCommitScan::default();
    }
    let Ok(chunk) = serde_json::from_str::<Value>(payload) else {
        return SsePreCommitScan::default();
    };
    if let Some(acc) = usage_acc {
        acc.observe_value(&chunk);
    }
    let terminal_error = extract_terminal_sse_error(current_event.as_deref(), &chunk);
    let deliverable = is_deliverable_sse_chunk(current_event.as_deref(), &chunk);
    SsePreCommitScan {
        deliverable,
        terminal_error,
    }
}

/// Update SSE event tracking with one line and return true if it carries
/// deliverable non-`[DONE]` JSON payload.
pub fn detect_deliverable_sse_line(current_event: &mut Option<String>, line: &str) -> bool {
    observe_sse_line_scan(current_event, None, line).deliverable
}

fn scan_complete_sse_lines(
    pending: &mut Vec<u8>,
    current_event: &mut Option<String>,
    usage_acc: &mut StreamUsageAccumulator,
    mut translator: Option<&mut Box<dyn SseLineTranslator>>,
    translated_out: &mut Vec<Vec<u8>>,
) -> SsePreCommitScan {
    let mut out = SsePreCommitScan::default();
    while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
        let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
        if let Ok(text) = std::str::from_utf8(&line_bytes) {
            let line_scan = observe_sse_line_scan(current_event, Some(usage_acc), text);
            if let Some(tr) = translator.as_mut() {
                translated_out.extend(tr.translate_line(text));
            }
            if line_scan.deliverable {
                out.deliverable = true;
            }
            if out.terminal_error.is_none() && line_scan.terminal_error.is_some() {
                out.terminal_error = line_scan.terminal_error;
            }
        }
    }
    out
}

fn transport_fail(
    state: SealedState<ProviderAttemptState>,
    message: String,
) -> ProviderAttemptOutcome {
    if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
        release_attempt(s_err);
    }
    ProviderAttemptOutcome::TransportError { message }
}

/// Execute one upstream provider POST attempt with incremental SSE passthrough streaming.
pub async fn execute_streaming_attempt(
    auth: DispatchAuth,
    req: ProviderWireRequest,
) -> ProviderAttemptOutcome {
    execute_streaming_attempt_inner(auth, req, None).await
}

/// Execute one upstream provider POST attempt with incremental cross-protocol SSE translation.
pub async fn execute_streaming_attempt_with_translator(
    auth: DispatchAuth,
    req: ProviderWireRequest,
    translator: Box<dyn SseLineTranslator>,
) -> ProviderAttemptOutcome {
    execute_streaming_attempt_inner(auth, req, Some(translator)).await
}

async fn execute_streaming_attempt_inner(
    auth: DispatchAuth,
    req: ProviderWireRequest,
    mut translator: Option<Box<dyn SseLineTranslator>>,
) -> ProviderAttemptOutcome {
    let (_provider_id, _attempt_id) = auth.consume();
    let state = SealedState::<ProviderAttemptState>::init();

    let state = match advance_attempt(state, ProviderAttemptEvent::BuildWire) {
        Ok(next) => next,
        Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
    };

    let request = match prepare_authorized_request(&req) {
        Ok(r) => r,
        Err(msg) => return transport_fail(state, msg),
    };

    let state = match advance_attempt(state, ProviderAttemptEvent::Send) {
        Ok(next) => next,
        Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
    };

    let first_frame_deadline =
        tokio::time::Instant::now() + Duration::from_millis(effective_first_frame_timeout_ms(&req));

    let resp = match tokio::time::timeout_at(first_frame_deadline, request.send()).await {
        Ok(Ok(r)) => r,
        Ok(Err(err)) => return transport_fail(state, format!("UPSTREAM_SEND_ERROR: {err}")),
        Err(_) => {
            return transport_fail(
                state,
                "UPSTREAM_SSE_FIRST_FRAME_TIMEOUT: headers timed out".to_owned(),
            );
        }
    };

    let status = resp.status().as_u16();
    let is_sse = is_sse_response(&resp);

    if !(200..300).contains(&status) {
        let body = match buffer_response_text(resp).await {
            Ok(text) => text,
            Err(msg) => return transport_fail(state, msg),
        };
        if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
            release_attempt(s_http);
        }
        return ProviderAttemptOutcome::UpstreamHttpError { status, body };
    }

    if !is_sse {
        let raw_text = match buffer_response_text(resp).await {
            Ok(text) => text,
            Err(msg) => return transport_fail(state, msg),
        };
        let parsed = if raw_text.trim().is_empty() {
            Ok(json!({}))
        } else {
            serde_json::from_str::<Value>(&raw_text)
                .map_err(|err| format!("UPSTREAM_JSON_INVALID: {err}"))
        };
        return match parsed {
            Ok(body) => {
                if let Ok(s_ok) = advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
                    release_attempt(s_ok);
                }
                ProviderAttemptOutcome::BufferedSuccess {
                    status,
                    body,
                    raw_text,
                    folded_from_sse: false,
                }
            }
            Err(msg) => transport_fail(state, msg),
        };
    }

    let mut stream = resp.bytes_stream();
    let mut raw_chunks: Vec<Vec<u8>> = Vec::new();
    let mut translated_initial: Vec<Vec<u8>> = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut current_event: Option<String> = None;
    let mut usage_acc = StreamUsageAccumulator::default();

    loop {
        let next_opt = match tokio::time::timeout_at(first_frame_deadline, stream.next()).await {
            Ok(opt) => opt,
            Err(_) => {
                return transport_fail(
                    state,
                    "UPSTREAM_SSE_FIRST_FRAME_TIMEOUT: no deliverable frame".to_owned(),
                );
            }
        };
        let Some(next_item) = next_opt else {
            break;
        };
        let piece = match next_item {
            Ok(bytes) => bytes.to_vec(),
            Err(err) => {
                return transport_fail(state, format!("UPSTREAM_STREAM_READ_ERROR: {err}"));
            }
        };
        pending.extend_from_slice(&piece);
        raw_chunks.push(piece);
        let scan = scan_complete_sse_lines(
            &mut pending,
            &mut current_event,
            &mut usage_acc,
            translator.as_mut(),
            &mut translated_initial,
        );
        if let Some(err_msg) = scan.terminal_error {
            if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
                release_attempt(s_http);
            }
            return ProviderAttemptOutcome::UpstreamHttpError {
                status: 502,
                body: err_msg,
            };
        }
        if scan.deliverable {
            let state_ok = match advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
                Ok(next) => next,
                Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
            };
            let initial_chunks = if translator.is_some() {
                translated_initial
            } else {
                raw_chunks
            };
            let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_CAPACITY);
            let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let mut tr_box = translator;
                loop {
                    let next_item = tokio::select! {
                        biased;
                        _ = tx.closed() => break,
                        item = stream.next() => item,
                    };
                    let Some(chunk_res) = next_item else {
                        break;
                    };
                    match chunk_res {
                        Ok(bytes) => {
                            pending.extend_from_slice(&bytes);
                            let mut out_chunks = Vec::new();
                            let _ = scan_complete_sse_lines(
                                &mut pending,
                                &mut current_event,
                                &mut usage_acc,
                                tr_box.as_mut(),
                                &mut out_chunks,
                            );
                            if tr_box.is_some() {
                                let mut failed = false;
                                for out in out_chunks {
                                    if tx.send(Ok(out)).await.is_err() {
                                        failed = true;
                                        break;
                                    }
                                }
                                if failed {
                                    break;
                                }
                            } else if tx.send(Ok(bytes.to_vec())).await.is_err() {
                                break;
                            }
                        }
                        Err(err) => {
                            let _ = tx
                                .send(Err(std::io::Error::new(std::io::ErrorKind::Other, err)))
                                .await;
                            break;
                        }
                    }
                }
                if !tx.is_closed() && !pending.is_empty() {
                    if let Ok(tail) = std::str::from_utf8(&pending) {
                        let _ = observe_sse_line_scan(&mut current_event, Some(&mut usage_acc), tail);
                        if let Some(tr) = tr_box.as_deref_mut() {
                            for out in tr.translate_line(tail) {
                                let _ = tx.send(Ok(out)).await;
                            }
                        }
                    }
                }
                if !tx.is_closed() {
                    if let Some(tr) = tr_box.as_deref_mut() {
                        for out in tr.finish() {
                            let _ = tx.send(Ok(out)).await;
                        }
                    }
                }
                let _ = usage_tx.send(usage_acc.finish());
                release_attempt(state_ok);
            });
            return ProviderAttemptOutcome::StreamingSuccess {
                status,
                initial_chunks,
                rx,
                usage_rx,
            };
        }
    }

    if !pending.is_empty() {
        if let Ok(tail) = std::str::from_utf8(&pending) {
            let tail_scan = observe_sse_line_scan(&mut current_event, Some(&mut usage_acc), tail);
            if let Some(err_msg) = tail_scan.terminal_error {
                if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
                    release_attempt(s_http);
                }
                return ProviderAttemptOutcome::UpstreamHttpError {
                    status: 502,
                    body: err_msg,
                };
            }
        }
    }

    let mut all_bytes = Vec::new();
    for chunk in &raw_chunks {
        all_bytes.extend_from_slice(chunk);
    }
    let raw_text = match String::from_utf8(all_bytes) {
        Ok(text) => text,
        Err(err) => return transport_fail(state, format!("UPSTREAM_UTF8_ERROR: {err}")),
    };
    match fold_sse_to_completion_json(&raw_text) {
        Ok(body) => {
            if let Ok(s_ok) = advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
                release_attempt(s_ok);
            }
            ProviderAttemptOutcome::BufferedSuccess {
                status,
                body,
                raw_text,
                folded_from_sse: true,
            }
        }
        Err(msg) => transport_fail(state, msg),
    }
}
