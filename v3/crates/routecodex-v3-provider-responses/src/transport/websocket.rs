// WebSocket provider transport code, split from transport.rs to satisfy
// verify:v3-file-size. Semantics unchanged; the call sites in transport.rs
// were prefixed with `websocket::`.

use super::*;

// @table:decisions object=WebSocketTerminalResponseEvents module=provider-responses
const WEBSOCKET_TERMINAL_RESPONSE_EVENTS: &[(&str, bool)] =
    &[("response.completed", true), ("response.incomplete", true)];

fn websocket_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

pub(super) async fn acquire_connection_slot(
    sessions: &Arc<Mutex<BTreeMap<String, SharedResponsesWebSocket>>>,
    request: &mut V3Transport13ResponsesRequest,
    handoff: &crate::transport_handoff::V3ProviderTransportAttemptBroker,
    attempt_key: Option<&crate::transport_handoff::V3ProviderTransportAttemptKey>,
) -> Result<Option<OwnedMutexGuard<Option<ResponsesWebSocket>>>, V3ProviderError> {
    let V3Transport13ResponsesRequestKind::WebSocketV2 {
        request_id,
        provider_id,
        canonical_model_id,
        url,
        auth,
        cancellation,
        ..
    } = &request.kind
    else {
        return Ok(None);
    };
    let mark_failed = |error| {
        if let Some(attempt_key) = attempt_key {
            let _ = handoff.transition(
                attempt_key,
                crate::transport_handoff::V3ProviderTransportAttemptState::Failed,
            );
        }
        error
    };
    let session_key = websocket_session_key(provider_id, canonical_model_id, &auth.alias, url);
    let session = {
        let mut sessions = sessions.lock().await;
        sessions
            .entry(session_key)
            .or_insert_with(|| Arc::new(Mutex::new(None)))
            .clone()
    };
    ensure_not_cancelled(request_id, provider_id, cancellation.as_ref()).map_err(mark_failed)?;
    if let Ok(connection) = session.clone().try_lock_owned() {
        return Ok(Some(connection));
    }
    let request_id = request_id.clone();
    let provider_id = provider_id.clone();
    let cancellation = cancellation.clone();
    let lock = session.lock_owned();
    match cancellation.clone() {
        Some(cancellation) => {
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => Err(V3ProviderError::ClientDisconnect {
                    request_id: request_id.to_string(),
                    provider_id: provider_id.to_string(),
                }),
                connection = lock => Ok(Some(connection)),
            }
        }
        None => Ok(Some(lock.await)),
    }
    .map_err(mark_failed)
}

fn websocket_session_key(
    provider_id: &str,
    canonical_model_id: &str,
    auth_alias: &str,
    url: &str,
) -> String {
    format!("{provider_id}\u{1f}{canonical_model_id}\u{1f}{auth_alias}\u{1f}{url}")
}

#[derive(Default)]
pub(super) struct V3ResponsesWebSocketProtocolAggregate {
    output_items: BTreeMap<u64, Value>,
}

impl V3ResponsesWebSocketProtocolAggregate {
    pub(super) fn record(
        &mut self,
        event_type: &str,
        event: &Value,
        request_id: &str,
        provider_id: &str,
    ) -> Result<(), V3ProviderError> {
        match event_type {
            "response.output_item.added" | "response.output_item.done" => {
                let Some(item) = event.get("item") else {
                    return Err(websocket_protocol_error(
                        request_id,
                        provider_id,
                        format!("{event_type} is missing item"),
                    ));
                };
                let output_index =
                    websocket_output_index(event, event_type, request_id, provider_id)?;
                self.output_items.insert(output_index, item.clone());
            }
            "response.function_call_arguments.delta" => {
                let output_index =
                    websocket_output_index(event, event_type, request_id, provider_id)?;
                let delta = event.get("delta").and_then(Value::as_str).ok_or_else(|| {
                    websocket_protocol_error(
                        request_id,
                        provider_id,
                        "response.function_call_arguments.delta is missing delta",
                    )
                })?;
                let item = self.output_items.get_mut(&output_index).ok_or_else(|| {
                    websocket_protocol_error(
                        request_id,
                        provider_id,
                        "response.function_call_arguments.delta arrived before function_call output_item",
                    )
                })?;
                if item.get("type").and_then(Value::as_str) != Some("function_call") {
                    return Err(websocket_protocol_error(
                        request_id,
                        provider_id,
                        "response.function_call_arguments.delta targets a non-function_call output_item",
                    ));
                }
                let object = item.as_object_mut().ok_or_else(|| {
                    websocket_protocol_error(
                        request_id,
                        provider_id,
                        "function_call output_item is not an object",
                    )
                })?;
                let current = object
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                object.insert(
                    "arguments".to_string(),
                    Value::String(format!("{current}{delta}")),
                );
            }
            "response.function_call_arguments.done" => {
                let output_index =
                    websocket_output_index(event, event_type, request_id, provider_id)?;
                let arguments =
                    event
                        .get("arguments")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            websocket_protocol_error(
                                request_id,
                                provider_id,
                                "response.function_call_arguments.done is missing arguments",
                            )
                        })?;
                let item = self.output_items.get_mut(&output_index).ok_or_else(|| {
                    websocket_protocol_error(
                        request_id,
                        provider_id,
                        "response.function_call_arguments.done arrived before function_call output_item",
                    )
                })?;
                if item.get("type").and_then(Value::as_str) != Some("function_call") {
                    return Err(websocket_protocol_error(
                        request_id,
                        provider_id,
                        "response.function_call_arguments.done targets a non-function_call output_item",
                    ));
                }
                let object = item.as_object_mut().ok_or_else(|| {
                    websocket_protocol_error(
                        request_id,
                        provider_id,
                        "function_call output_item is not an object",
                    )
                })?;
                object.insert(
                    "arguments".to_string(),
                    Value::String(arguments.to_string()),
                );
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn apply_responses_websocket_protocol_events_to_terminal_response(
        &self,
        response: &Value,
        request_id: &str,
        provider_id: &str,
    ) -> Result<Value, V3ProviderError> {
        let _owner = V3_RESPONSES_WEBSOCKET_PROTOCOL_AGGREGATION_OWNER;
        let has_terminal_output = response
            .get("output")
            .and_then(Value::as_array)
            .is_some_and(|output| !output.is_empty());
        if has_terminal_output || self.output_items.is_empty() {
            return Ok(response.clone());
        }

        let source = response.as_object().ok_or_else(|| {
            websocket_protocol_error(
                request_id,
                provider_id,
                "response.completed response is not an object",
            )
        })?;
        let mut projected = Value::Object(source.clone());
        let object = projected.as_object_mut().ok_or_else(|| {
            websocket_protocol_error(
                request_id,
                provider_id,
                "response.completed response is not an object",
            )
        })?;
        object.insert(
            "output".to_string(),
            Value::Array(self.output_items.values().cloned().collect()),
        );
        Ok(projected)
    }
}

fn websocket_output_index(
    event: &Value,
    event_type: &str,
    request_id: &str,
    provider_id: &str,
) -> Result<u64, V3ProviderError> {
    event
        .get("output_index")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            websocket_protocol_error(
                request_id,
                provider_id,
                format!("{event_type} is missing output_index"),
            )
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebSocketSsePhase {
    Streaming,
    DonePending,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebSocketSseOp {
    QueueDone,
    EmitDone,
    FinishError,
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebSocketSseTablePhase {
    WsSseStreaming,
    WsSseDonePending,
    WsSseFinished,
}

#[derive(Debug, Clone, Copy)]
struct WebSocketSseTransition {
    from: WebSocketSseTablePhase,
    op: WebSocketSseOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: WebSocketSseTablePhase,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

// @table:transitions object=WebSocketSseStream module=provider-responses initial=WsSseStreaming terminal=WsSseFinished
const WEBSOCKET_SSE_TRANSITIONS: &[WebSocketSseTransition] = &[
    WebSocketSseTransition {
        from: WebSocketSseTablePhase::WsSseStreaming,
        op: WebSocketSseOp::QueueDone,
        guard: "streaming",
        to: WebSocketSseTablePhase::WsSseDonePending,
        emit: "websocket.sse.done_pending",
    },
    WebSocketSseTransition {
        from: WebSocketSseTablePhase::WsSseStreaming,
        op: WebSocketSseOp::FinishError,
        guard: "always",
        to: WebSocketSseTablePhase::WsSseFinished,
        emit: "websocket.sse.finished",
    },
    WebSocketSseTransition {
        from: WebSocketSseTablePhase::WsSseDonePending,
        op: WebSocketSseOp::EmitDone,
        guard: "done_pending",
        to: WebSocketSseTablePhase::WsSseFinished,
        emit: "websocket.sse.finished",
    },
    WebSocketSseTransition {
        from: WebSocketSseTablePhase::WsSseDonePending,
        op: WebSocketSseOp::FinishError,
        guard: "always",
        to: WebSocketSseTablePhase::WsSseFinished,
        emit: "websocket.sse.finished",
    },
];

fn websocket_sse_table_phase(phase: WebSocketSsePhase) -> WebSocketSseTablePhase {
    match phase {
        WebSocketSsePhase::Streaming => WebSocketSseTablePhase::WsSseStreaming,
        WebSocketSsePhase::DonePending => WebSocketSseTablePhase::WsSseDonePending,
        WebSocketSsePhase::Finished => WebSocketSseTablePhase::WsSseFinished,
    }
}

fn websocket_sse_phase_from_table(phase: WebSocketSseTablePhase) -> WebSocketSsePhase {
    match phase {
        WebSocketSseTablePhase::WsSseStreaming => WebSocketSsePhase::Streaming,
        WebSocketSseTablePhase::WsSseDonePending => WebSocketSsePhase::DonePending,
        WebSocketSseTablePhase::WsSseFinished => WebSocketSsePhase::Finished,
    }
}

fn websocket_sse_deny_reason(phase: WebSocketSsePhase, op: WebSocketSseOp) -> String {
    if phase == WebSocketSsePhase::Finished {
        return "websocket SSE stream already finished".to_string();
    }
    match op {
        WebSocketSseOp::QueueDone => "can only queue [DONE] from Streaming".to_string(),
        WebSocketSseOp::EmitDone => "can only emit [DONE] from DonePending".to_string(),
        WebSocketSseOp::FinishError => "websocket SSE stream already finished".to_string(),
    }
}

fn evaluate_websocket_sse_transition(
    phase: WebSocketSsePhase,
    op: WebSocketSseOp,
) -> Result<WebSocketSsePhase, String> {
    let table_phase = websocket_sse_table_phase(phase);
    routecodex_v3_config::table_fsm::decide_one(
        WEBSOCKET_SSE_TRANSITIONS,
        |row| row.from == table_phase && row.op == op,
        |row| *row,
    )
    .map(|row| websocket_sse_phase_from_table(row.to))
    .map_err(|_| websocket_sse_deny_reason(phase, op))
}

struct WebSocketSseState {
    connection: OwnedMutexGuard<Option<ResponsesWebSocket>>,
    request_id: String,
    provider_id: String,
    cancellation: Option<V3ProviderCancellation>,
    classify_io_errors: bool,
    phase: WebSocketSsePhase,
}

impl WebSocketSseState {
    fn advance(&mut self, op: WebSocketSseOp) {
        if let Ok(next) = evaluate_websocket_sse_transition(self.phase, op) {
            self.phase = next;
        }
    }

    fn finish_with_error(
        mut self,
        drop_conn: bool,
        error: V3ProviderError,
    ) -> Option<(Result<bytes::Bytes, V3ProviderError>, Self)> {
        if drop_conn {
            *self.connection = None;
        }
        self.advance(WebSocketSseOp::FinishError);
        Some((Err(error), self))
    }
}

impl Drop for WebSocketSseState {
    fn drop(&mut self) {
        if self.phase != WebSocketSsePhase::Finished {
            *self.connection = None;
        }
    }
}

pub(super) fn websocket_sse_stream(
    connection: OwnedMutexGuard<Option<ResponsesWebSocket>>,
    request_id: String,
    provider_id: String,
    cancellation: Option<V3ProviderCancellation>,
    classify_io_errors: bool,
) -> V3ProviderSseStream {
    let state = WebSocketSseState {
        connection,
        request_id,
        provider_id,
        cancellation,
        classify_io_errors,
        phase: WebSocketSsePhase::Streaming,
    };
    Box::pin(stream::unfold(state, |mut state| async move {
        loop {
            if state.phase == WebSocketSsePhase::DonePending {
                state.advance(WebSocketSseOp::EmitDone);
                return Some((Ok(provider_sse_frame(&[("data", "[DONE]")]).into()), state));
            }
            if state.phase == WebSocketSsePhase::Finished {
                return None;
            }

            let next = match state.connection.as_mut() {
                Some(socket) => {
                    next_websocket_message(
                        socket,
                        state.cancellation.clone(),
                        &state.request_id,
                        &state.provider_id,
                        state.classify_io_errors,
                    )
                    .await
                }
                None => Err(websocket_protocol_error(
                    &state.request_id,
                    &state.provider_id,
                    "WebSocket session is unavailable",
                )),
            };
            let message = match next {
                Ok(Some(message)) => message,
                Ok(None) => {
                    let err = websocket_protocol_error(
                        &state.request_id,
                        &state.provider_id,
                        "connection closed before terminal response event",
                    );
                    return state.finish_with_error(true, err);
                }
                Err(error) => return state.finish_with_error(true, error),
            };
            let bytes = match message {
                Message::Text(text) => text.as_bytes().to_vec(),
                Message::Binary(bytes) => bytes.to_vec(),
                Message::Ping(payload) => {
                    let result = match state.connection.as_mut() {
                        Some(socket) => socket.send(Message::Pong(payload)).await,
                        None => {
                            let err = websocket_protocol_error(
                                &state.request_id,
                                &state.provider_id,
                                "WebSocket session is unavailable",
                            );
                            return state.finish_with_error(false, err);
                        }
                    };
                    if let Err(error) = result {
                        let err = websocket_io_error(
                            &state.request_id,
                            &state.provider_id,
                            error,
                            state.classify_io_errors,
                        );
                        return state.finish_with_error(true, err);
                    }
                    continue;
                }
                Message::Pong(_) | Message::Frame(_) => continue,
                Message::Close(_) => {
                    let err = websocket_protocol_error(
                        &state.request_id,
                        &state.provider_id,
                        "connection closed before terminal response event",
                    );
                    return state.finish_with_error(true, err);
                }
            };
            let server_event: Value = match serde_json::from_slice(&bytes) {
                Ok(event) => event,
                Err(error) => {
                    let err =
                        websocket_protocol_error(&state.request_id, &state.provider_id, error);
                    return state.finish_with_error(true, err);
                }
            };
            let event_type = match server_event.get("type").and_then(Value::as_str) {
                Some(event_type) => event_type,
                None => {
                    let err = websocket_protocol_error(
                        &state.request_id,
                        &state.provider_id,
                        "server event is missing type",
                    );
                    return state.finish_with_error(true, err);
                }
            };
            if let Some(error) = websocket_server_event_error(
                event_type,
                &server_event,
                &state.request_id,
                &state.provider_id,
            ) {
                return state.finish_with_error(true, error);
            }
            let frame = match websocket_event_to_sse(
                event_type,
                &server_event,
                &state.request_id,
                &state.provider_id,
            ) {
                Ok(frame) => frame,
                Err(error) => return state.finish_with_error(true, error),
            };
            if websocket_table_contains(WEBSOCKET_TERMINAL_RESPONSE_EVENTS, event_type) {
                state.advance(WebSocketSseOp::QueueDone);
            }
            return Some((Ok(frame.into()), state));
        }
    }))
}

async fn next_websocket_message(
    socket: &mut ResponsesWebSocket,
    cancellation: Option<V3ProviderCancellation>,
    request_id: &str,
    provider_id: &str,
    classify_io_errors: bool,
) -> Result<Option<Message>, V3ProviderError> {
    let next = match cancellation {
        Some(cancellation) => {
            tokio::select! {
                _ = cancellation.cancelled() => {
                    let _ = socket.close(None).await;
                    return Err(V3ProviderError::ClientDisconnect {
                        request_id: request_id.to_string(),
                        provider_id: provider_id.to_string(),
                    });
                }
                next = socket.next() => next,
            }
        }
        None => socket.next().await,
    };
    next.transpose()
        .map_err(|error| websocket_io_error(request_id, provider_id, error, classify_io_errors))
}

pub(super) fn websocket_upgrade_error(
    request_id: &str,
    provider_id: &str,
    error: tokio_tungstenite::tungstenite::Error,
    classify_io_errors: bool,
) -> V3ProviderError {
    use tokio_tungstenite::tungstenite::{
        http::header::{CONTENT_LENGTH, TRANSFER_ENCODING},
        Error,
    };
    let Error::Http(response) = error else {
        return websocket_io_error(request_id, provider_id, error, classify_io_errors);
    };
    if !classify_io_errors {
        return websocket_transport_error(request_id, provider_id, Error::Http(response));
    }
    let (parts, body) = response.into_parts();
    let body = body.unwrap_or_default();
    // Tungstenite returns only the bytes left over from reading the upgrade
    // head. Without complete framing we cannot classify or project the body.
    let length = parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.trim().parse::<usize>().ok());
    let complete = !parts.headers.contains_key(TRANSFER_ENCODING)
        && parts.headers.get_all(CONTENT_LENGTH).iter().count() == 1
        && length == Some(body.len());
    V3ProviderError::HttpStatus {
        response: Box::new(V3ProviderHttpFailure {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            status: parts.status.as_u16(),
            headers: collect_response_headers(&parts.headers),
            body,
            body_read_failure: (!complete)
                .then(|| "WebSocket upgrade rejection body framing was incomplete".to_string()),
        }),
    }
}

pub(super) fn websocket_io_error(
    request_id: &str,
    provider_id: &str,
    error: tokio_tungstenite::tungstenite::Error,
    classify_io_errors: bool,
) -> V3ProviderError {
    use tokio_tungstenite::tungstenite::{error::ProtocolError, Error};
    if !classify_io_errors
        || matches!(
            error,
            Error::Io(_)
                | Error::Tls(_)
                | Error::ConnectionClosed
                | Error::AlreadyClosed
                | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake)
        )
    {
        websocket_transport_error(request_id, provider_id, error)
    } else {
        websocket_protocol_error(request_id, provider_id, error)
    }
}

pub(super) fn websocket_server_event_error(
    event_type: &str,
    server_event: &Value,
    request_id: &str,
    provider_id: &str,
) -> Option<V3ProviderError> {
    if event_type == "error" {
        let error = server_event.get("error").unwrap_or(server_event);
        return Some(V3ProviderError::WebSocketProviderEvent {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            status: websocket_error_status(server_event),
            code: websocket_error_code(error),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("provider WebSocket error")
                .to_string(),
        });
    }
    if event_type == "response.failed" {
        let response_error = server_event.pointer("/response/error");
        return Some(V3ProviderError::WebSocketProviderEvent {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            status: None,
            code: response_error
                .and_then(websocket_error_code)
                .or_else(|| Some(event_type.to_string())),
            message: server_event
                .pointer("/response/error/message")
                .or_else(|| server_event.pointer("/response/incomplete_details/reason"))
                .and_then(Value::as_str)
                .unwrap_or("provider response did not complete")
                .to_string(),
        });
    }
    None
}

fn websocket_error_status(server_event: &Value) -> Option<u16> {
    server_event
        .get("status")
        .or_else(|| server_event.get("status_code"))
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok())
}

fn websocket_error_code(error: &Value) -> Option<String> {
    error
        .get("code")
        .or_else(|| error.get("type"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn websocket_event_to_sse(
    event_type: &str,
    event: &Value,
    request_id: &str,
    provider_id: &str,
) -> Result<Vec<u8>, V3ProviderError> {
    let data = serde_json::to_string(event)
        .map_err(|error| websocket_protocol_error(request_id, provider_id, error))?;
    // `event` 字段原样保留（含空事件名，编码器仍写出 `event:` 行），
    // 收敛编码 owner 不得改变任何 provider 帧字节。
    Ok(provider_sse_frame(&[
        ("event", event_type),
        ("data", &data),
    ]))
}

/// provider 入站帧的字段级编码：字段名与值在此选定，`name: value` 与帧分隔
/// 由 routecodex-v3-sse 的字段编码器产出，本适配器不拼写 SSE 语法。
fn provider_sse_frame(fields: &[(&str, &str)]) -> Vec<u8> {
    let fields = fields
        .iter()
        .map(|(name, value)| SseField::NamedSeparated {
            name: (*name).to_owned(),
            value: (*value).to_owned(),
        })
        .collect();
    let frame = build_sse_transport_in_02_from_fields(fields)
        .and_then(build_sse_transport_in_03_from_sse_transport_in_02)
        .expect("field-built frames carry no raw provenance and are already validated");
    build_sse_transport_out_04_from_sse_transport_in_03(&frame).into_bytes()
}

pub(super) fn websocket_transport_error(
    request_id: &str,
    provider_id: &str,
    error: impl fmt::Display,
) -> V3ProviderError {
    V3ProviderError::WebSocketTransport {
        request_id: request_id.to_string(),
        provider_id: provider_id.to_string(),
        reason: error.to_string(),
    }
}

pub(super) fn websocket_protocol_error(
    request_id: &str,
    provider_id: &str,
    error: impl fmt::Display,
) -> V3ProviderError {
    V3ProviderError::WebSocketProtocol {
        request_id: request_id.to_string(),
        provider_id: provider_id.to_string(),
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn websocket_incomplete_terminal_is_not_treated_as_provider_error() {
        let event = json!({
            "type": "response.incomplete",
            "response": {
                "id": "resp_ws_inc",
                "status": "incomplete",
                "incomplete_details": {"reason": "content_filter"}
            }
        });
        assert!(
            websocket_server_event_error("response.incomplete", &event, "req-1", "prov-1")
                .is_none(),
            "response.incomplete must be forwarded as a legal terminal rather than rejected as WebSocketProviderEvent"
        );
    }
}
