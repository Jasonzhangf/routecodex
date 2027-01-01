//! Thin Axum WebSocket shell driving `WsSession` FSM across multi-turn Responses requests.
//!
//! Registered in `.appsdk/shell-manifest.json`.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use serde_json::{json, Value};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{WsSessionEvent, WsSessionState, WS_SESSION_TRANSITIONS};
use v4_protocol::{format_sse_frame, WireProtocol};

use crate::driver::{handle_proxy_request, AppState, DriverOutcome};

fn step_ws(
    state: SealedState<WsSessionState>,
    event: WsSessionEvent,
) -> Result<SealedState<WsSessionState>, &'static str> {
    // `SealedState::advance` delegates strictly to `fsm::transition_reduce`.
    state
        .advance(WS_SESSION_TRANSITIONS, event)
        .map(|(next, _)| next)
}

fn warn_err<T, E: std::fmt::Display>(res: Result<T, E>, ctx: &str) {
    if let Err(err) = res {
        tracing::debug!(%err, "{ctx}");
    }
}

fn close_session(state: SealedState<WsSessionState>) {
    if let Ok(closing) = step_ws(state, WsSessionEvent::BeginClose) {
        if let Err(err) = step_ws(closing, WsSessionEvent::CloseComplete) {
            tracing::warn!(%err, "ws close transition rejected");
        }
    }
}

/// Axum upgrade handler for `GET /v1/responses`.
pub async fn get_responses_ws(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> Response {
    ws.on_upgrade(move |socket| handle_ws_session(socket, state))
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
        DriverOutcome::Sse(frames) => {
            for frame in &frames {
                socket
                    .send(Message::Text(format_sse_frame(frame)))
                    .await
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        }
        DriverOutcome::TransportAbort { reason } => Err(reason),
    }
}

enum WsTurnFlow {
    Continue(SealedState<WsSessionState>),
    Close,
}

async fn handle_ws_text_frame(
    socket: &mut WebSocket,
    state: &Arc<AppState>,
    session: SealedState<WsSessionState>,
    text: &str,
) -> WsTurnFlow {
    let Ok(req_body) = serde_json::from_str::<Value>(text) else {
        let err_payload = json!({
            "type": "error",
            "error": { "code": "INVALID_JSON", "message": "expected JSON object frame" }
        });
        return if socket.send(Message::Text(err_payload.to_string())).await.is_err() {
            WsTurnFlow::Close
        } else {
            WsTurnFlow::Continue(session)
        };
    };
    let session = match step_ws(session, WsSessionEvent::BeginTurn) {
        Ok(in_flight) => in_flight,
        Err(err) => {
            tracing::warn!(%err, "ws begin turn transition rejected");
            return WsTurnFlow::Close;
        }
    };
    if let Err(reason) = dispatch_ws_turn(socket, state.clone(), req_body).await {
        tracing::warn!(%reason, "ws turn aborted; closing session");
        close_session(session);
        if let Err(err) = socket.send(Message::Close(Some(CloseFrame { code: 1011, reason: "upstream_aborted".into() }))).await {
            tracing::debug!(%err, "ws close frame send failed");
        }
        return WsTurnFlow::Close;
    }
    match step_ws(session, WsSessionEvent::EndTurn) {
        Ok(open) => WsTurnFlow::Continue(open),
        Err(err) => {
            tracing::warn!(%err, "ws end turn transition rejected");
            WsTurnFlow::Close
        }
    }
}

async fn handle_ws_session(mut socket: WebSocket, state: Arc<AppState>) {
    let mut session = match step_ws(SealedState::<WsSessionState>::init(), WsSessionEvent::HandshakeOk) {
        Ok(open) => open,
        Err(err) => {
            tracing::warn!(%err, "ws handshake transition rejected");
            return;
        }
    };
    while let Some(Ok(msg)) = socket.recv().await {
        match msg {
            Message::Text(text) => match handle_ws_text_frame(&mut socket, &state, session, &text).await {
                WsTurnFlow::Continue(next) => session = next,
                WsTurnFlow::Close => return,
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
    warn_err(socket.close().await, "ws socket close failed");
}
