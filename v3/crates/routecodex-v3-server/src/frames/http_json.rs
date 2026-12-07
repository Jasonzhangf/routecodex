use crate::*;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Response, StatusCode};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use super::sse_frames::{
    project_v3_responses_direct_stream_error_frame_if_requested, responses_direct_output_response,
};
#[cfg(test)]
use super::ws_frames::provider_terminal_sse_error_sidecar;

pub(crate) async fn debug_status(State(state): State<Arc<V3ListenerState>>) -> Response<Body> {
    match state.debug.status() {
        Ok(status) => {
            let mut status = serde_json::to_value(status)
                .expect("V3DebugStatusProjection must remain serializable");
            if let Some(object) = status.as_object_mut() {
                object.insert(
                    "codex_samples_enabled".to_string(),
                    Value::Bool(state.codex_sample_store.is_enabled()),
                );
                object.insert(
                    "direct_snapshots_enabled".to_string(),
                    Value::Bool(
                        state.codex_sample_store.is_enabled()
                            && state.manifest.debug.snapshot_direct,
                    ),
                );
            }
            json_response(200, json!({ "debug": status }))
        }
        Err(error) => {
            foundation_output_response(project_v3_debug_failure("V3DebugStatusProjected", error))
        }
    }
}

pub(crate) async fn debug_logs(State(state): State<Arc<V3ListenerState>>) -> Response<Body> {
    match state.debug.logs() {
        Ok(logs) => json_response(200, json!({ "logs": logs })),
        Err(error) => {
            foundation_output_response(project_v3_debug_failure("V3DebugLogsProjected", error))
        }
    }
}

pub(crate) async fn debug_snapshots(State(state): State<Arc<V3ListenerState>>) -> Response<Body> {
    match state.debug.snapshots() {
        Ok(snapshots) => json_response(200, json!({ "snapshots": snapshots })),
        Err(error) => {
            foundation_output_response(project_v3_debug_failure("V3DebugSnapshotsProjected", error))
        }
    }
}

pub(crate) async fn debug_dry_run(
    State(state): State<Arc<V3ListenerState>>,
    request: Request,
) -> Response<Body> {
    let payload = match read_json_payload(request).await {
        Ok(payload) => payload,
        Err(projected) => {
            return error_output_response_for_server(
                &state.server,
                "/_routecodex/debug/dry-run",
                "pre-request",
                *projected,
            );
        }
    };
    let fixture_id = match required_dry_run_string(&payload.value, "fixture_id") {
        Ok(value) => value,
        Err(error) => {
            return foundation_output_response(project_v3_debug_failure(
                "V3DryRunFixtureRegistered",
                error,
            ));
        }
    };
    let method = match required_dry_run_string(&payload.value, "method") {
        Ok(value) => value,
        Err(error) => {
            return foundation_output_response(project_v3_debug_failure(
                "V3DryRunFixtureRegistered",
                error,
            ));
        }
    };
    let path = match required_dry_run_string(&payload.value, "path") {
        Ok(value) => value,
        Err(error) => {
            return foundation_output_response(project_v3_debug_failure(
                "V3DryRunFixtureRegistered",
                error,
            ));
        }
    };
    let Some(request_payload) = payload.value.get("request_payload").cloned() else {
        return foundation_output_response(project_v3_debug_failure(
            "V3DryRunFixtureRegistered",
            V3DebugError::MalformedFixture("request_payload is required".to_string()),
        ));
    };
    let Some(response_payload) = payload.value.get("response_payload").cloned() else {
        return foundation_output_response(project_v3_debug_failure(
            "V3DryRunFixtureRegistered",
            V3DebugError::MalformedFixture("response_payload is required".to_string()),
        ));
    };
    let output = if path == "/v1/messages" {
        let dry_run_request_id = format!("dry-run-{fixture_id}");
        let failure_session_scope = match V3ProviderFailureSessionScope::new(
            &state.server.id,
            &state.server.routing_group,
            &dry_run_request_id,
        ) {
            Ok(scope) => scope,
            Err(error) => {
                return foundation_output_response(project_v3_debug_failure(
                    "V3DryRunFixtureRegistered",
                    V3DebugError::MalformedFixture(error.to_string()),
                ));
            }
        };
        execute_v3_anthropic_relay_response_dry_run_runtime(
            &state.manifest,
            fixture_id,
            V3AnthropicRelayRuntimeInput {
                server_id: state.server.id.clone(),
                failure_session_scope,
                request_id: dry_run_request_id,
                payload: request_payload,
            },
            response_payload,
        )
        .await
    } else {
        execute_v3_responses_direct_dry_run_runtime(
            V3DryRunFixture {
                fixture_id,
                server_id: state.server.id.clone(),
                method,
                path,
                request_payload,
                response_payload,
            },
            &state.manifest,
            &state.debug,
        )
        .await
    };
    foundation_output_response(output)
}

pub(crate) fn required_dry_run_string(
    payload: &serde_json::Value,
    field: &'static str,
) -> Result<String, V3DebugError> {
    payload
        .get(field)
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| V3DebugError::MalformedFixture(format!("{field} is required")))
}

pub(crate) fn foundation_output_response(output: V3FoundationRuntimeOutput) -> Response<Body> {
    let diagnostic_source = output.diagnostic_source.clone();
    let diagnostic_cause = output.diagnostic_cause.clone();
    let failure = !output.error_chain.is_empty()
        || output.diagnostic_source.is_some()
        || output.status >= 400;
    let frame = build_v3_server_16_http_frame_from_v3_foundation_output(output);
    let builder = Response::builder()
        .status(StatusCode::from_u16(frame.status).expect("typed V3 status"))
        .header("content-type", &frame.content_type);
    let body = match frame.body {
        V3Server16Body::Json(value) => {
            serde_json::to_vec(&value).expect("V3Server16 JSON projection")
        }
        V3Server16Body::Bytes(bytes) => bytes,
        V3Server16Body::Sse(stream) => {
            return builder
                .body(v3_live_client_sse_body(stream, None))
                .expect("typed response");
        }
        V3Server16Body::CommittedSse(stream) => {
            return builder
                .body(v3_client_sse_body(stream, None))
                .expect("typed response");
        }
    };
    let mut response = builder.body(Body::from(body)).expect("typed response");
    // Control APIs retain diagnostic errors. The model-entry owner consumes
    // this typed outcome before any response is committed to its transport.
    if failure {
        response.extensions_mut().insert(V3ModelClientNoResponse {
            streaming: false,
            diagnostic_source,
            diagnostic_cause,
        });
    }
    response
}

pub(crate) fn build_v3_server_16_http_frame_from_v3_resp_15(
    payload: V3Resp15ClientPayload,
    mut node_trace: Vec<&'static str>,
    error_chain: Option<Vec<&'static str>>,
) -> V3Server16HttpFrame {
    node_trace.push("V3Server16HttpFrame");
    let content_type = payload
        .headers
        .get("content-type")
        .expect("V3Resp15ClientPayload owns a validated content-type")
        .clone();
    let error_chain = error_chain.unwrap_or_default();
    let error_body = match &payload.body {
        V3ClientBody::Json(value) if !error_chain.is_empty() => Some(value.clone()),
        V3ClientBody::Json(_)
        | V3ClientBody::Bytes(_)
        | V3ClientBody::Sse(_)
        | V3ClientBody::CommittedSse(_) => None,
    };
    V3Server16HttpFrame {
        status: payload.status,
        content_type,
        body: match payload.body {
            V3ClientBody::Json(value) => V3Server16Body::Json(value),
            V3ClientBody::Bytes(bytes) => V3Server16Body::Bytes(bytes),
            V3ClientBody::Sse(stream) => V3Server16Body::Sse(stream),
            V3ClientBody::CommittedSse(stream) => V3Server16Body::CommittedSse(stream),
        },
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: if error_chain.is_empty() {
            "none"
        } else {
            "V3Error06ClientProjected"
        },
        error_chain,
        error_body,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace,
        observability: None,
        stream_observation: None,
    }
}

pub(crate) fn build_v3_server_16_http_frame_from_v3_error_06(
    projected: routecodex_v3_error::V3Error06ClientProjected,
) -> V3Server16HttpFrame {
    let body = projected.body;
    V3Server16HttpFrame {
        status: projected.status,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(body.clone()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: projected.chain[5],
        error_chain: projected.chain.to_vec(),
        error_body: Some(body),
        diagnostic_source: Some(projected.diagnostic_source),
        diagnostic_cause: None,
        node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    }
}

pub(crate) fn build_v3_server_16_http_frame_from_v3_foundation_output(
    output: V3FoundationRuntimeOutput,
) -> V3Server16HttpFrame {
    let error_body = if output.error_chain.is_empty() {
        None
    } else {
        Some(output.body.clone())
    };
    V3Server16HttpFrame {
        status: output.status,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(output.body),
        debug_node: output.debug_node,
        error_node: output.error_node,
        error_chain: output.error_chain,
        error_body,
        diagnostic_source: output.diagnostic_source,
        diagnostic_cause: output.diagnostic_cause,
        node_trace: output.node_trace,
        observability: None,
        stream_observation: None,
    }
}

pub(crate) fn build_v3_server_16_http_frame_from_error_sdk_result(
    default_stage: &'static str,
    projection: V3HttpInputErrorProjection,
) -> V3Server16HttpFrame {
    match projection {
        Ok(projected) => build_v3_server_16_http_frame_from_v3_error_06(projected),
        Err(fault) => {
            let stage = fault
                .original_source
                .as_ref()
                .map_or(default_stage, |source| source.source_stage);
            build_v3_server_16_http_frame_from_v3_foundation_output(
                foundation_output_from_error_sdk_result(stage, vec![stage], None, Err(fault)),
            )
        }
    }
}

pub(crate) fn build_v3_debug_runtime_from_manifest(
    manifest: &V3DebugManifest,
) -> Result<V3DebugRuntime, routecodex_v3_debug::V3DebugError> {
    V3DebugRuntime::new(V3DebugRuntimeConfig {
        log_console: manifest.log_console,
        log_file: manifest.log_file.clone(),
        snapshots_enabled: manifest.snapshots,
        snapshot_stages: manifest.snapshot_stages.clone(),
        dry_run_enabled: manifest.dry_run,
        raw_request_retention: manifest
            .retention
            .get("raw_requests")
            .copied()
            .unwrap_or(200) as usize,
        raw_response_retention: manifest
            .retention
            .get("raw_responses")
            .copied()
            .unwrap_or(200) as usize,
        event_retention: manifest.retention.get("events").copied().unwrap_or(512) as usize,
        redaction: V3RedactionPolicy,
    })
}

// Preserve the V2 HTTP contract: image-bearing Responses requests may contain
// large data URLs, while the boundary still needs a finite allocation cap.
// 256MB: Codex/OneStop 黑盒客户端会把全部历史图片 base64 随请求发送（累积可超
// 64MB）；routecodex 必须接收后经 req04 历史轮图片清洗（→[Image] 占位）再进 wire，
// 而不是在读取阶段 413（客户端黑盒无法修改，只能适配）。读取后 req04 立即剥离历史
// 图片，wire 侧体积回到正常量级，内存峰值仅存在于读取-清洗窗口。
pub(crate) const V3_MAX_REQUEST_BODY_BYTES: usize = 256 * 1024 * 1024;

pub(crate) type V3HttpInputErrorProjection = Result<
    routecodex_v3_error::V3Error06ClientProjected,
    routecodex_v3_runtime::V3RelayErrorOperatorFault,
>;

pub(crate) async fn read_json_payload(
    request: Request,
) -> Result<ParsedJsonPayload, Box<V3HttpInputErrorProjection>> {
    let content_length = request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let content_type = request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    let Some(content_type) = content_type else {
        return Err(Box::new(project_http_input_error(
            V3HttpBoundaryErrorKind::ContentTypeRequired,
            "content-type application/json is required",
        )));
    };
    if !content_type
        .split(';')
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(Box::new(project_http_input_error(
            V3HttpBoundaryErrorKind::ContentTypeUnsupported,
            format!("unsupported content-type {content_type}"),
        )));
    }
    let bytes = to_bytes(request.into_body(), V3_MAX_REQUEST_BODY_BYTES)
        .await
        .map_err(|error| {
            Box::new({
                project_http_input_error(
                    V3HttpBoundaryErrorKind::BodyTooLarge,
                    format!("request body exceeds {V3_MAX_REQUEST_BODY_BYTES} bytes: {error}"),
                )
            })
        })?;
    let value = serde_json::from_slice(&bytes).map_err(|error| Box::new({
        let content_length = content_length
            .map(|value| value.to_string())
            .unwrap_or_else(|| "unknown".to_string());
        project_http_input_error(
            V3HttpBoundaryErrorKind::MalformedJson,
            format!(
                "malformed JSON request body: {error}; body_bytes={} content_length={content_length}",
                bytes.len()
            ),
        )
    }))?;
    Ok(ParsedJsonPayload {
        value,
        raw: Arc::new(bytes),
    })
}

#[derive(Debug)]
pub(crate) struct ParsedJsonPayload {
    pub value: Value,
    pub raw: Arc<bytes::Bytes>,
}

impl ParsedJsonPayload {
    pub(crate) fn from_received_bytes(bytes: bytes::Bytes) -> Result<Self, serde_json::Error> {
        let value = serde_json::from_slice(&bytes)?;
        Ok(Self {
            value,
            raw: Arc::new(bytes),
        })
    }
}

pub(crate) async fn method_not_allowed(
    State(state): State<Arc<V3ListenerState>>,
    request: Request,
) -> Response<Body> {
    let connection = request
        .extensions()
        .get::<V3FrontConnectionIdentity>()
        .copied();
    let path = request.uri().path().to_string();
    let request_id = match allocate_v3_console_request_id(&state, &path, None) {
        Ok(request_id) => request_id,
        Err(response) => return commit_model_transport_outcome(&state, connection, *response),
    };
    let response = error_output_response_for_server(
        &state.server,
        &path,
        &request_id,
        project_http_input_error(
            V3HttpBoundaryErrorKind::MethodNotAllowed,
            "HTTP method is not allowed for this endpoint",
        ),
    );
    commit_model_transport_outcome(&state, connection, response)
}

pub(crate) async fn path_not_found(
    State(state): State<Arc<V3ListenerState>>,
    request: Request,
) -> Response<Body> {
    let connection = request
        .extensions()
        .get::<V3FrontConnectionIdentity>()
        .copied();
    let path = request.uri().path().to_string();
    let request_id = match allocate_v3_console_request_id(&state, &path, None) {
        Ok(request_id) => request_id,
        Err(response) => return commit_model_transport_outcome(&state, connection, *response),
    };
    let response = error_output_response_for_server(
        &state.server,
        &path,
        &request_id,
        project_http_input_error(
            V3HttpBoundaryErrorKind::PathNotFound,
            "HTTP path is not registered",
        ),
    );
    commit_model_transport_outcome(&state, connection, response)
}

pub(crate) fn project_http_input_error(
    kind: V3HttpBoundaryErrorKind,
    message: impl Into<String>,
) -> V3HttpInputErrorProjection {
    project_v3_http_boundary_error_via_sdk(kind, message)
}

fn resolve_http_input_error_projection(
    projection: V3HttpInputErrorProjection,
) -> Result<routecodex_v3_error::V3Error06ClientProjected, Box<Response<Body>>> {
    projection.map_err(|fault| {
        Box::new({
            let stage = fault
                .original_source
                .as_ref()
                .map_or("V3Server03HttpRequestRaw", |source| source.source_stage);
            foundation_output_response(foundation_output_from_error_sdk_result(
                stage,
                vec![stage],
                None,
                Err(fault),
            ))
        })
    })
}

pub(crate) fn error_output_response_for_server(
    server: &V3ServerManifest,
    endpoint: &str,
    request_id: &str,
    projection: V3HttpInputErrorProjection,
) -> Response<Body> {
    error_output_response_for_server_with_project_path(
        server, endpoint, request_id, projection, None,
    )
}

/// The single server error-response exit. Admin endpoints project through the
/// typed Error06 frame; every other endpoint projects through the SDK result
/// frame, so both paths share one console emit and one response builder.
pub(crate) fn error_output_response_for_server_with_project_path(
    server: &V3ServerManifest,
    endpoint: &str,
    request_id: &str,
    projection: V3HttpInputErrorProjection,
    project_path: Option<&str>,
) -> Response<Body> {
    if endpoint.starts_with("/_routecodex/") {
        let projected = match resolve_http_input_error_projection(projection) {
            Ok(projected) => projected,
            Err(response) => return *response,
        };
        let frame = build_v3_server_16_http_frame_from_v3_error_06(projected);
        emit_v3_frame_error_console_line(server, endpoint, request_id, &frame, project_path);
        return json_response(
            frame.status,
            frame.error_body.expect("typed diagnostic error"),
        );
    }
    let frame =
        build_v3_server_16_http_frame_from_error_sdk_result("V3Server03HttpRequestRaw", projection);
    emit_v3_frame_error_console_line(server, endpoint, request_id, &frame, project_path);
    responses_direct_output_response(
        frame,
        Some(Duration::from_millis(server.http_sse_keepalive_ms)),
    )
}

pub(crate) fn project_v3_responses_error_frame_for_request_if_sse(
    frame: V3Server16HttpFrame,
    request_headers: &HeaderMap,
    payload: Option<&Value>,
) -> V3Server16HttpFrame {
    let requested_stream = payload
        .and_then(|payload| payload.get("stream"))
        .and_then(Value::as_bool)
        == Some(true)
        || request_accepts_sse(request_headers);
    project_v3_responses_direct_stream_error_frame_if_requested(frame, requested_stream)
}

pub(crate) fn json_response(status: u16, body: serde_json::Value) -> Response<Body> {
    Response::builder()
        .status(StatusCode::from_u16(status).expect("fixed status"))
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&body).expect("JSON projection"),
        ))
        .expect("fixed response")
}

#[cfg(test)]
mod provider_terminal_sse_error_tests {
    use super::*;

    #[test]
    fn sidecar_preserves_anthropic_error_shape_without_inventing_message_fields() {
        let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
            503,
            vec![],
            br#"{"error":"upstream unavailable"}"#.to_vec(),
        );
        let sidecar = provider_terminal_sse_error_sidecar("anthropic", &witness)
            .expect("valid Anthropic JSON error must be representable");
        assert_eq!(
            sidecar.bytes,
            b"event: error\ndata: {\"error\":\"upstream unavailable\",\"type\":\"error\"}\n\n"
        );
    }

    #[test]
    fn responses_sidecar_preserves_qualified_utf8_as_the_actual_error_message() {
        let invalid_utf8 =
            routecodex_v3_error::V3ExternalHttpWitness::new(503, vec![], vec![b'{', 0xff, b'}']);
        assert!(
            provider_terminal_sse_error_sidecar("responses", &invalid_utf8).is_none(),
            "invalid UTF-8 must not be disguised in an SSE sidecar"
        );

        let raw_text = br#"{"error":"unterminated""#;
        let text_error =
            routecodex_v3_error::V3ExternalHttpWitness::new(503, vec![], raw_text.to_vec());
        let sidecar = provider_terminal_sse_error_sidecar("responses", &text_error).unwrap();
        let field = std::str::from_utf8(&sidecar.bytes)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap();
        let event: Value = serde_json::from_str(field).unwrap();
        assert_eq!(event["message"], std::str::from_utf8(raw_text).unwrap());
        assert!(event["code"].is_null());
    }
}
