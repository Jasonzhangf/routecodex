use crate::*;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use futures_util::{FutureExt, StreamExt};
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(crate) fn responses_direct_output_response(
    frame: V3Server16HttpFrame,
    keepalive_interval: Option<Duration>,
) -> Response<Body> {
    responses_direct_output_response_with_console(frame, None, keepalive_interval)
}

pub(crate) fn project_v3_responses_direct_stream_error_frame_if_requested(
    frame: V3Server16HttpFrame,
    requested_stream: bool,
) -> V3Server16HttpFrame {
    project_v3_protocol_stream_error_frame_if_requested(
        frame,
        requested_stream,
        V3SseClientProtocol::Responses,
    )
}

pub(crate) fn project_v3_protocol_stream_error_frame_if_requested(
    mut frame: V3Server16HttpFrame,
    requested_stream: bool,
    _protocol: V3SseClientProtocol,
) -> V3Server16HttpFrame {
    let is_error_frame = !frame.error_chain.is_empty() || frame.diagnostic_source.is_some();
    if !requested_stream || !is_error_frame || frame.content_type != "application/json" {
        return frame;
    }
    let body = match frame.body {
        V3Server16Body::Json(value) => value,
        other => {
            frame.body = other;
            return frame;
        }
    };
    if frame.error_body.is_none() {
        frame.error_body = Some(body);
    }
    // Preserve diagnostics in the typed error frame, never prepare an error
    // event for the client. The model entry consumes the transport outcome.
    frame.content_type = "text/event-stream".to_string();
    frame.body = V3Server16Body::Bytes(Vec::new());
    frame
}

pub(crate) fn v3_error_body_code_message(body: &Value) -> (String, String) {
    let error = body.get("error").unwrap_or(body);
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("runtime_error")
        .to_string();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("V3 Responses runtime error")
        .to_string();
    (code, message)
}

pub(super) fn v3_sse_runtime_error_source_chunk_for_protocol(
    source_stage: &'static str,
    code: &'static str,
    message: impl Into<String>,
    status: u16,
    _protocol: V3SseClientProtocol,
) -> io::Error {
    let result = routecodex_v3_runtime::foundation::project_v3_server_boundary_error_via_sdk(
        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
        source_stage,
        code,
        message,
        Some(status),
        None,
    );
    // The typed error stays internal; Hyper must abort, not encode an error event.
    v3_post_commit_sse_sdk_result_io_error(result)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum V3PostCommitSseTransportError {
    Projected(routecodex_v3_error::V3Error06ClientProjected),
    OperatorFault(routecodex_v3_runtime::V3RelayErrorOperatorFault),
}

impl std::fmt::Display for V3PostCommitSseTransportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Projected(projected) => formatter.write_str(&projected.error_detail),
            Self::OperatorFault(fault) => {
                let policy = &fault.policy_failure;
                match fault.original_source.as_ref() {
                    Some(cause) => write!(
                        formatter,
                        "v3 post-commit sse error sdk fault policy_kind={:?} policy_stage={} policy_code={} policy_message={} cause_kind={:?} cause_stage={} cause_code={} cause_message={}",
                        policy.source_kind,
                        policy.source_stage,
                        policy.code,
                        policy.message,
                        cause.source_kind,
                        cause.source_stage,
                        cause.code,
                        cause.message
                    ),
                    None => write!(
                        formatter,
                        "v3 post-commit sse error sdk fault policy_kind={:?} policy_stage={} policy_code={} policy_message={}",
                        policy.source_kind, policy.source_stage, policy.code, policy.message
                    ),
                }
            }
        }
    }
}

impl std::error::Error for V3PostCommitSseTransportError {}

pub(crate) fn find_v3_post_commit_sse_transport_error<'a>(
    mut error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a V3PostCommitSseTransportError> {
    loop {
        if let Some(found) = error.downcast_ref::<V3PostCommitSseTransportError>() {
            return Some(found);
        }
        if let Some(inner) = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
        {
            error = inner;
            continue;
        }
        error = error.source()?;
    }
}

pub(super) fn v3_post_commit_sse_sdk_result_io_error(
    result: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        routecodex_v3_runtime::V3RelayErrorOperatorFault,
    >,
) -> io::Error {
    v3_post_commit_sse_sdk_result_io_error_with_sdk_fallback(result, true)
}

pub(super) fn v3_post_commit_sse_sdk_result_io_error_with_sdk_fallback(
    result: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        routecodex_v3_runtime::V3RelayErrorOperatorFault,
    >,
    emit_sdk_fallback: bool,
) -> io::Error {
    match result {
        Ok(projected) => io::Error::other(V3PostCommitSseTransportError::Projected(projected)),
        Err(fault) => {
            let rendered = V3PostCommitSseTransportError::OperatorFault(fault);
            if emit_sdk_fallback {
                eprintln!("[v3-sse-internal-error] {rendered}");
            }
            io::Error::other(rendered)
        }
    }
}

pub(crate) fn responses_direct_output_response_with_console(
    frame: V3Server16HttpFrame,
    stream_console_finalizer: Option<V3DirectSseConsoleFinalizer>,
    keepalive_interval: Option<Duration>,
) -> Response<Body> {
    responses_direct_output_response_with_console_for_protocol(
        frame,
        stream_console_finalizer,
        keepalive_interval,
        V3SseClientProtocol::Responses,
    )
}

pub(crate) fn responses_direct_output_response_with_console_for_protocol(
    frame: V3Server16HttpFrame,
    stream_console_finalizer: Option<V3DirectSseConsoleFinalizer>,
    keepalive_interval: Option<Duration>,
    protocol: V3SseClientProtocol,
) -> Response<Body> {
    if !frame.error_chain.is_empty() || frame.diagnostic_source.is_some() || frame.status >= 400 {
        let mut response = Response::new(Body::empty());
        response.extensions_mut().insert(V3ModelClientNoResponse {
            streaming: frame.content_type == "text/event-stream",
            protocol: Some(protocol),
            diagnostic_source: frame.diagnostic_source,
            diagnostic_cause: frame.diagnostic_cause,
        });
        return response;
    }
    let builder = Response::builder()
        .status(StatusCode::from_u16(frame.status).expect("typed V3 status"))
        .header("content-type", &frame.content_type);
    let body = match frame.body {
        V3Server16Body::Json(value) => {
            serde_json::to_vec(&value).expect("V3Server16 JSON projection")
        }
        V3Server16Body::Bytes(bytes) => bytes,
        V3Server16Body::Sse(stream) => {
            let keepalive = frame
                .error_chain
                .is_empty()
                .then_some(keepalive_interval)
                .flatten();
            return builder
                .body(v3_live_client_sse_body_for_protocol(
                    stream,
                    stream_console_finalizer,
                    keepalive,
                    protocol,
                ))
                .expect("typed response");
        }
        V3Server16Body::CommittedSse(stream) => {
            let stream =
                wrap_v3_direct_committed_sse_console_stream(stream, stream_console_finalizer);
            let keepalive = frame
                .error_chain
                .is_empty()
                .then_some(keepalive_interval)
                .flatten();
            return builder
                .body(v3_client_sse_body(stream, keepalive))
                .expect("typed response");
        }
    };
    builder.body(Body::from(body)).expect("typed response")
}

pub(crate) fn wrap_v3_direct_committed_sse_console_stream(
    stream: V3CommittedClientSseStream,
    finalizer: Option<V3DirectSseConsoleFinalizer>,
) -> V3CommittedClientSseStream {
    match finalizer {
        Some(finalizer) => stream.observe(
            |_| {},
            move |terminal| match terminal {
                V3CommittedSseTerminal::Completed => finalizer.complete(),
                V3CommittedSseTerminal::Dropped => finalizer.client_disconnected(),
            },
        ),
        None => stream,
    }
}

pub(crate) fn wrap_v3_direct_live_sse_console_stream(
    stream: V3ClientSseStream,
    finalizer: Option<V3DirectSseConsoleFinalizer>,
) -> V3IoSseStream {
    Box::pin(V3DirectLiveSseConsoleStream {
        stream,
        finalizer,
        terminated_after_error: false,
    })
}

struct V3DirectLiveSseConsoleStream {
    stream: V3ClientSseStream,
    finalizer: Option<V3DirectSseConsoleFinalizer>,
    terminated_after_error: bool,
}

impl futures_util::Stream for V3DirectLiveSseConsoleStream {
    type Item = Result<bytes::Bytes, io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        if self.terminated_after_error {
            return std::task::Poll::Ready(None);
        }
        match self.stream.as_mut().poll_next(cx) {
            std::task::Poll::Ready(Some(Ok(chunk))) => {
                std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(chunk))))
            }
            std::task::Poll::Ready(Some(Err(source))) => {
                self.terminated_after_error = true;
                let result =
                    routecodex_v3_runtime::foundation::project_v3_post_commit_sse_source_via_sdk(
                        source, 599,
                    );
                let has_finalizer = if let Some(finalizer) = self.finalizer.take() {
                    finalizer.emit_direct_sse_failure_console_line(result.clone());
                    true
                } else {
                    false
                };
                std::task::Poll::Ready(Some(Err(
                    v3_post_commit_sse_sdk_result_io_error_with_sdk_fallback(
                        result,
                        !has_finalizer,
                    ),
                )))
            }
            std::task::Poll::Ready(None) => {
                if let Some(finalizer) = self.finalizer.take() {
                    finalizer.complete();
                }
                std::task::Poll::Ready(None)
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

impl Drop for V3DirectLiveSseConsoleStream {
    fn drop(&mut self) {
        if let Some(finalizer) = self.finalizer.take() {
            finalizer.client_disconnected();
        }
    }
}

pub(crate) type V3IoSseStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, io::Error>> + Send>>;

#[derive(Clone, Copy, Debug)]
pub(crate) enum V3SseClientProtocol {
    Responses,
    OpenAiChat,
    Anthropic,
    Gemini,
}

impl V3SseClientProtocol {
    pub(crate) fn from_entry_protocol(entry_protocol: &str) -> Option<Self> {
        match entry_protocol {
            "responses" => Some(Self::Responses),
            "openai_chat" => Some(Self::OpenAiChat),
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }
}

pub(crate) fn v3_client_sse_body(
    stream: V3CommittedClientSseStream,
    keepalive_interval: Option<Duration>,
) -> Body {
    let stream: V3IoSseStream = Box::pin(stream::unfold(
        (stream, false),
        |(mut stream, done)| async move {
            if done {
                return None;
            }
            stream
                .next()
                .await
                .map(|chunk| (Ok::<bytes::Bytes, io::Error>(chunk), (stream, false)))
        },
    ));
    v3_io_sse_body(Box::pin(stream), keepalive_interval)
}

pub(crate) fn v3_live_client_sse_body(
    stream: V3ClientSseStream,
    keepalive_interval: Option<Duration>,
) -> Body {
    v3_live_client_sse_body_for_protocol(
        stream,
        None,
        keepalive_interval,
        V3SseClientProtocol::OpenAiChat,
    )
}

pub(crate) fn v3_live_client_sse_body_for_protocol(
    stream: V3ClientSseStream,
    finalizer: Option<V3DirectSseConsoleFinalizer>,
    keepalive_interval: Option<Duration>,
    protocol: V3SseClientProtocol,
) -> Body {
    let stream = wrap_v3_direct_live_sse_console_stream(stream, finalizer);
    v3_io_sse_body_for_protocol(stream, keepalive_interval, protocol)
}

fn open_v3_sse_dump_file(
    sse_dump_enabled: bool,
    port: u16,
    endpoint: &str,
    request_id: &str,
    file_name: &str,
    header_prefix: &str,
) -> Option<Arc<std::sync::Mutex<std::fs::File>>> {
    if !sse_dump_enabled {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let dump_dir = PathBuf::from(home.as_os_str())
        .join(".rcc")
        .join("sse-dumps")
        .join(endpoint.trim_start_matches('/'))
        .join("ports")
        .join(port.to_string())
        .join(request_id);
    if let Err(error) = std::fs::create_dir_all(&dump_dir) {
        eprintln!("[v3-sse-dump] create_dir_all failed: {error}");
        return None;
    }
    let mut file = match std::fs::File::create(dump_dir.join(file_name)) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("[v3-sse-dump] create failed: {error}");
            return None;
        }
    };
    if let Err(error) = file.write_all(
        format!("{header_prefix} endpoint={endpoint} port={port} request_id={request_id}\n")
            .as_bytes(),
    ) {
        eprintln!("[v3-sse-dump] header write failed: {error}");
        return None;
    }
    Some(Arc::new(std::sync::Mutex::new(file)))
}

pub(crate) fn wrap_v3_committed_sse_dump_stream(
    stream: V3CommittedClientSseStream,
    sse_dump_enabled: bool,
    port: u16,
    endpoint: &str,
    request_id: &str,
) -> V3CommittedClientSseStream {
    let Some(file) = open_v3_sse_dump_file(
        sse_dump_enabled,
        port,
        endpoint,
        request_id,
        "sse-client.bin",
        "# sse dump start",
    ) else {
        return stream;
    };
    let frame_file = Arc::clone(&file);
    stream.observe(
        move |chunk| {
            if let Ok(mut file) = frame_file.lock() {
                let _ = file.write_all(chunk);
            }
        },
        move |terminal| {
            if let Ok(mut file) = file.lock() {
                let marker = match terminal {
                    V3CommittedSseTerminal::Completed => b"\n# sse stream eof\n".as_slice(),
                    V3CommittedSseTerminal::Dropped => {
                        b"\n# sse stream dropped by client\n".as_slice()
                    }
                };
                let _ = file.write_all(marker);
            }
        },
    )
}

pub(crate) fn wrap_v3_live_sse_dump_stream(
    stream: V3ClientSseStream,
    sse_dump_enabled: bool,
    port: u16,
    endpoint: &str,
    request_id: &str,
) -> V3ClientSseStream {
    let Some(file) = open_v3_sse_dump_file(
        sse_dump_enabled,
        port,
        endpoint,
        request_id,
        "sse-client-live.bin",
        "# live sse dump start",
    ) else {
        return stream;
    };
    Box::pin(stream::unfold(
        (stream, file),
        |(mut stream, file)| async move {
            match stream.next().await {
                Some(Ok(chunk)) => {
                    if let Ok(mut file) = file.lock() {
                        let _ = file.write_all(&chunk);
                    }
                    Some((Ok(chunk), (stream, file)))
                }
                Some(Err(error)) => {
                    if let Ok(mut file) = file.lock() {
                        let _ = file.write_all(
                            format!("\n# live sse stream error: {error:?}\n").as_bytes(),
                        );
                    }
                    Some((Err(error), (stream, file)))
                }
                None => {
                    if let Ok(mut file) = file.lock() {
                        let _ = file.write_all(b"\n# live sse stream eof\n");
                    }
                    None
                }
            }
        },
    ))
}

pub(crate) fn v3_io_sse_body(stream: V3IoSseStream, keepalive_interval: Option<Duration>) -> Body {
    v3_io_sse_body_for_protocol(stream, keepalive_interval, V3SseClientProtocol::OpenAiChat)
}

fn v3_io_sse_body_for_protocol(
    stream: V3IoSseStream,
    keepalive_interval: Option<Duration>,
    protocol: V3SseClientProtocol,
) -> Body {
    // A body-stream error must never become a bare EOF. Runtime/provider
    // failures are already handled before client commit; anything that still
    // reaches this transport owner is an internal response-stage failure and
    // is made explicit as 599 before the SSE body closes.
    let stream: V3IoSseStream = Box::pin(stream::unfold(
        (stream, false),
        move |(mut stream, done)| async move {
            if done {
                return None;
            }
            match stream.next().await {
                Some(Ok(chunk)) => Some((Ok::<bytes::Bytes, io::Error>(chunk), (stream, false))),
                Some(Err(error)) => Some((
                    Err(
                        if find_v3_post_commit_sse_transport_error(&error).is_some() {
                            error
                        } else {
                            v3_sse_runtime_error_source_chunk_for_protocol(
                                "V3ServerRespOutbound05ClientFrame",
                                "internal_response_stream_error",
                                format!("internal response stream failed: {error}"),
                                599,
                                protocol,
                            )
                        },
                    ),
                    (stream, true),
                )),
                None => None,
            }
        },
    ));
    let Some(keepalive_interval) = keepalive_interval else {
        return Body::from_stream(stream::unfold(
            (stream, false),
            move |(mut stream, done)| async move {
                if done {
                    return None;
                }
                match std::panic::AssertUnwindSafe(stream.next())
                    .catch_unwind()
                    .await
                {
                    Ok(Some(Ok(bytes))) => {
                        Some((Ok::<bytes::Bytes, io::Error>(bytes), (stream, false)))
                    }
                    Ok(Some(Err(error))) => {
                        let frame = if find_v3_post_commit_sse_transport_error(&error).is_some() {
                            error
                        } else {
                            v3_sse_runtime_error_source_chunk_for_protocol(
                                "V3ServerRespOutbound05ClientFrame",
                                "front_sse_io_stream_failed",
                                error.to_string(),
                                599,
                                protocol,
                            )
                        };
                        Some((Err(frame), (Box::pin(stream::empty()), true)))
                    }
                    Ok(None) => None,
                    Err(payload) => {
                        let message = payload
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                            .unwrap_or("Front SSE IO stream panicked");
                        let frame = v3_sse_runtime_error_source_chunk_for_protocol(
                            "V3ServerRespOutbound05ClientFrame",
                            "front_sse_io_stream_panicked",
                            message,
                            599,
                            protocol,
                        );
                        Some((Err(frame), (Box::pin(stream::empty()), true)))
                    }
                }
            },
        ));
    };
    let keepalive_chunk =
        build_v3_sse_transport_out_04_keepalive_comment(" keepalive").into_shared_bytes();
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + keepalive_interval,
        keepalive_interval,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    Body::from_stream(stream::unfold(
        (stream, interval, true, keepalive_chunk),
        move |(mut stream, mut interval, initial, keepalive_chunk)| async move {
            if initial {
                return Some((
                    Ok::<bytes::Bytes, io::Error>(keepalive_chunk.clone()),
                    (stream, interval, false, keepalive_chunk),
                ));
            }
            let next = tokio::select! {
                biased;
                item = stream.next() => item.map(|item| {
                    (item, (stream, interval, false, keepalive_chunk.clone()))
                }),
                _ = interval.tick() => Some((
                    Ok::<bytes::Bytes, io::Error>(keepalive_chunk.clone()),
                    (stream, interval, false, keepalive_chunk.clone()),
                )),
            };
            match next {
                Some((Ok(bytes), state)) => Some((Ok(bytes), state)),
                Some((Err(error), (_stream, interval, _, keepalive_chunk))) => {
                    let frame = if find_v3_post_commit_sse_transport_error(&error).is_some() {
                        error
                    } else {
                        v3_sse_runtime_error_source_chunk_for_protocol(
                            "V3ServerRespOutbound05ClientFrame",
                            "front_sse_io_stream_failed",
                            error.to_string(),
                            599,
                            protocol,
                        )
                    };
                    Some((
                        Err(frame),
                        (Box::pin(stream::empty()), interval, false, keepalive_chunk),
                    ))
                }
                None => None,
            }
        },
    ))
}
