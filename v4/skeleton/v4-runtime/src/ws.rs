//! Thin Axum WebSocket shell driving `WsSession` FSM across multi-turn Responses requests.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{WsSessionEvent, WsSessionState, WS_SESSION_TRANSITIONS};
use v4_protocol::{format_sse_frame, SseFrame, WireProtocol};

use crate::driver::{handle_proxy_request, AppState, DriverOutcome};

fn step_ws(
    state: SealedState<WsSessionState>,
    event: WsSessionEvent,
) -> Result<SealedState<WsSessionState>, &'static str> {
    state
        .advance(WS_SESSION_TRANSITIONS, event)
        .map(|(next, _)| next)
}

fn close_session(state: SealedState<WsSessionState>) {
    if let Ok(closing) = step_ws(state, WsSessionEvent::BeginClose) {
        if let Err(err) = step_ws(closing, WsSessionEvent::CloseComplete) {
            tracing::debug!(%err, "ws close completion transition ignored");
        }
    }
}

async fn send_ws_close_frame(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    if let Err(err) = socket.send(Message::Close(Some(frame))).await {
        tracing::debug!(%err, "ws close frame send failed");
    }
}

async fn finalize_ws_socket(socket: WebSocket) {
    if let Err(err) = socket.close().await {
        tracing::debug!(%err, "ws socket close failed");
    }
}

/// Axum upgrade handler for `GET /v1/responses`.
pub async fn get_responses_ws(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> Response {
    ws.on_upgrade(move |socket| handle_ws_session(socket, state))
}

async fn send_ws_sse_frames(socket: &mut WebSocket, frames: &[SseFrame]) -> Result<(), String> {
    for frame in frames {
        socket
            .send(Message::Text(format_sse_frame(frame)))
            .await
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

async fn send_ws_stream(
    socket: &mut WebSocket,
    initial_chunks: Vec<Vec<u8>>,
    mut rx: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
) -> Result<(), String> {
    for chunk in initial_chunks {
        let text = String::from_utf8_lossy(&chunk).into_owned();
        socket
            .send(Message::Text(text))
            .await
            .map_err(|err| err.to_string())?;
    }
    while let Some(item) = rx.recv().await {
        let chunk = item.map_err(|err| err.to_string())?;
        let text = String::from_utf8_lossy(&chunk).into_owned();
        socket
            .send(Message::Text(text))
            .await
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

async fn dispatch_ws_turn(
    socket: &mut WebSocket,
    state: Arc<AppState>,
    req_body: Value,
) -> Result<(), String> {
    let model_hint = req_body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let outcome = handle_proxy_request(
        state,
        WireProtocol::OpenAiResponses,
        model_hint,
        req_body,
        Some(false),
    )
    .await;
    match outcome {
        DriverOutcome::Json { body, .. } => socket
            .send(Message::Text(body.to_string()))
            .await
            .map_err(|err| err.to_string()),
        DriverOutcome::Sse(frames) => send_ws_sse_frames(socket, &frames).await,
        DriverOutcome::StreamingSse {
            initial_chunks, rx, ..
        } => send_ws_stream(socket, initial_chunks, rx).await,
        DriverOutcome::TransportAbort { reason } => Err(reason),
    }
}

enum WsTextStep {
    Continue(SealedState<WsSessionState>),
    Break(SealedState<WsSessionState>),
    Closed,
}

async fn handle_ws_text_frame(
    socket: &mut WebSocket,
    state: &Arc<AppState>,
    session: SealedState<WsSessionState>,
    text: &str,
) -> WsTextStep {
    let Ok(req_body) = serde_json::from_str::<Value>(text) else {
        let err_payload = json!({
            "type": "error",
            "error": { "code": "INVALID_JSON", "message": "expected JSON object frame" }
        });
        return match socket.send(Message::Text(err_payload.to_string())).await {
            Ok(()) => WsTextStep::Continue(session),
            Err(_) => WsTextStep::Break(session),
        };
    };
    let in_flight = match step_ws(session, WsSessionEvent::BeginTurn) {
        Ok(next) => next,
        Err(err) => {
            tracing::warn!(%err, "ws begin turn transition rejected");
            return WsTextStep::Closed;
        }
    };
    if let Err(reason) = dispatch_ws_turn(socket, state.clone(), req_body).await {
        tracing::warn!(%reason, "ws turn aborted; closing session");
        close_session(in_flight);
        send_ws_close_frame(socket, 1011, "upstream_aborted").await;
        return WsTextStep::Closed;
    }
    match step_ws(in_flight, WsSessionEvent::EndTurn) {
        Ok(open) => WsTextStep::Continue(open),
        Err(err) => {
            tracing::warn!(%err, "ws end turn transition rejected");
            WsTextStep::Closed
        }
    }
}

async fn handle_ws_session(mut socket: WebSocket, state: Arc<AppState>) {
    let mut session = match step_ws(
        SealedState::<WsSessionState>::init(),
        WsSessionEvent::HandshakeOk,
    ) {
        Ok(open) => open,
        Err(err) => {
            tracing::warn!(%err, "ws handshake transition rejected");
            return;
        }
    };

    while let Some(Ok(msg)) = socket.recv().await {
        match msg {
            Message::Text(text) => match handle_ws_text_frame(&mut socket, &state, session, &text).await {
                WsTextStep::Continue(next) => session = next,
                WsTextStep::Break(cur) => {
                    session = cur;
                    break;
                }
                WsTextStep::Closed => return,
            },
            Message::Ping(payload) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    close_session(session);
    finalize_ws_socket(socket).await;
}
