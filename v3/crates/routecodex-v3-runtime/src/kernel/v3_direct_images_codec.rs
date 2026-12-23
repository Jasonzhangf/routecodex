use crate::direct_response_hooks::{V3DirectResponseCompatContext, V3DirectResponseCompatPlan};
use crate::kernel::direct_request_key_hooks::V3DirectRequestKeyHookCatalog;
use crate::kernel::v3_direct_protocol_codec::{
    build_direct_transport_handoff_scope, direct_internal_source_error,
    V3DirectResponseProjectionFuture,
};
use crate::nodes::V3Server03HttpRequestRaw;
use crate::operation_runner::provider_request::{
    V3DirectProviderRequest, V3DirectProviderRequestError,
};
use crate::shared_parts::{
    V3DirectSourceError, V3DirectSourceResult, V3ProviderAttemptBody, V3ProviderAttemptPayload,
    V3ProviderResponseProjection,
};
use crate::{V3DirectOutboundHooks, V3DirectProtocolCodec};
use provider_compat_core::namespace_identity::NamespaceToolAliases;
use routecodex_v3_error::V3InternalErrorCode;
use routecodex_v3_provider_responses::{
    build_openai_images_endpoint_url,
    build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency,
    V3Provider12ResponsesWirePayload, V3ProviderRawHttpBody, V3ProviderRequestHeader,
    V3ProviderResp14Raw, V3ProviderResponseBody, V3ResponsesStreamIntent,
};
use routecodex_v3_target::V3Target10ConcreteProviderSelected;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct V3Req04StandardizedImages {
    pub body: Value,
    pub raw_http_body: Option<V3ProviderRawHttpBody>,
    pub server_id: String,
    pub port: Option<u16>,
    pub pipeline_id: Option<String>,
    pub failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope,
    pub request_id: String,
    pub execution_id: String,
    pub endpoint: String,
    pub method: String,
    pub request_purpose: crate::nodes::V3RequestPurpose,
    pub tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3ImagesDirect11Policy {
    pub target: V3Target10ConcreteProviderSelected,
    pub request_id: String,
    pub endpoint: String,
    pub request_body: Value,
    pub raw_http_body: Option<V3ProviderRawHttpBody>,
}

pub struct V3ImagesDirectCodec;

impl V3DirectProtocolCodec for V3ImagesDirectCodec {
    type Standardized = V3Req04StandardizedImages;
    type Policy = V3ImagesDirect11Policy;
    type Control = ();
    type Projected = ();
    type Compatible = ();

    const ENTRY_PROTOCOL: &'static str = "openai_images";
    const HUB_ENTRY_PROTOCOL: crate::hub_v1::V3HubEntryProtocol =
        crate::hub_v1::V3HubEntryProtocol::OpenAiImages;
    const STANDARDIZED_STAGE: &'static str = "V3Req04StandardizedImages";
    const POLICY_STAGE: &'static str = "V3ImagesDirect11Policy";

    fn build_standardized(raw: V3Server03HttpRequestRaw) -> Result<Self::Standardized, String> {
        Ok(V3Req04StandardizedImages {
            body: raw.body,
            raw_http_body: raw.raw_http_body,
            server_id: raw.server_id,
            port: raw.port,
            pipeline_id: raw.pipeline_id,
            failure_session_scope: raw.failure_session_scope,
            request_id: raw.request_id,
            execution_id: raw.execution_id,
            endpoint: raw.path,
            method: raw.method,
            request_purpose: raw.request_purpose,
            tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext::disabled(),
        })
    }

    fn server_id(standardized: &Self::Standardized) -> &str {
        &standardized.server_id
    }

    fn endpoint(standardized: &Self::Standardized) -> &str {
        &standardized.endpoint
    }

    fn request_id(standardized: &Self::Standardized) -> &str {
        &standardized.request_id
    }

    fn body(standardized: &Self::Standardized) -> &Value {
        &standardized.body
    }

    fn body_mut(standardized: &mut Self::Standardized) -> &mut Value {
        &mut standardized.body
    }

    fn tool_thinking_turn_context(
        standardized: &Self::Standardized,
    ) -> &crate::hub_v1::V3ToolThinkingTurnContext {
        &standardized.tool_thinking_turn_context
    }

    fn policy_target(policy: &Self::Policy) -> &V3Target10ConcreteProviderSelected {
        &policy.target
    }

    fn policy_body(policy: &Self::Policy) -> &Value {
        &policy.request_body
    }

    fn run_route(
        selected: V3Target10ConcreteProviderSelected,
        standardized: &Self::Standardized,
    ) -> Self::Policy {
        V3ImagesDirect11Policy {
            target: selected,
            request_id: standardized.request_id.clone(),
            endpoint: standardized.endpoint.clone(),
            request_body: standardized.body.clone(),
            raw_http_body: standardized.raw_http_body.clone(),
        }
    }

    fn request_hooks() -> V3DirectOutboundHooks<Self::Policy, (), ()> {
        V3DirectOutboundHooks {
            project: |body, _, _, _| Ok((body, ())),
            compat: |body, (), _, _| Ok((body, ())),
            encode: |_, (), _| {
                Err(direct_internal_source_error(
                    "V3ImagesDirect11Policy",
                    "openai_images_requires_direct_request_builder",
                    "openai_images uses run_provider_request_with_control",
                    V3InternalErrorCode::V3Provider12ResponsesWirePayload,
                ))
            },
            transport: |_: V3Provider12ResponsesWirePayload, _| {
                Err(direct_internal_source_error(
                    "V3Transport13ResponsesHttpRequest",
                    "openai_images_requires_direct_request_builder",
                    "openai_images uses run_provider_request_with_control",
                    V3InternalErrorCode::V3Provider12ResponsesWirePayload,
                ))
            },
        }
    }

    fn run_provider_request_with_control(
        _control: &Self::Control,
        policy: &Self::Policy,
        _drop_context: &crate::projection_drop_log::V3ProjectionDropContext,
        _retain_request_cipher: bool,
        _trace: Option<&mut Vec<&'static str>>,
    ) -> Option<Result<V3DirectProviderRequest, V3DirectProviderRequestError>> {
        Some(build_images_direct_provider_request(policy))
    }

    fn provider_transport_handoff_scope(
        standardized: &Self::Standardized,
    ) -> Result<routecodex_v3_provider_responses::V3ProviderTransportHandoffScope, String> {
        build_direct_transport_handoff_scope(
            standardized.pipeline_id.clone(),
            &standardized.server_id,
            standardized.port,
            &standardized.failure_session_scope,
        )
    }

    fn run_response_projection(
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture {
        let plan = V3DirectResponseCompatPlan {
            provider_protocol: context.provider_protocol,
            canonical_model_id: context.canonical_model_id,
            blocks: Vec::new(),
            provider_compat_profile: None,
            custom_tool_function_binding: None,
        };
        Box::pin(async move { project_images_raw_verbatim(raw, plan) })
    }

    fn prepare_before_send(
        _control: &mut Self::Control,
        _manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        _server_id: &str,
        _standardized: &mut Self::Standardized,
        _request_id: &str,
        _now_epoch_ms: u64,
        _trace: &mut Vec<&'static str>,
    ) -> V3DirectSourceResult<bool> {
        Ok(false)
    }

    fn failure_session_scope(
        _control: &Self::Control,
        standardized: &Self::Standardized,
    ) -> routecodex_v3_error::V3ProviderFailureSessionScope {
        standardized.failure_session_scope.clone()
    }
}

fn images_internal_error(code: &'static str, message: impl Into<String>) -> V3DirectSourceError {
    direct_internal_source_error(
        "V3ImagesDirect11Policy",
        code,
        message,
        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
    )
}

fn build_images_direct_provider_request(
    policy: &V3ImagesDirect11Policy,
) -> Result<V3DirectProviderRequest, V3DirectProviderRequestError> {
    let candidate = &policy.target.candidate;
    let target = crate::hub_v1::build_v3_direct_provider_target(candidate).map_err(|reason| {
        V3DirectProviderRequestError::Transport(images_internal_error(
            "provider_auth_handle_missing",
            reason,
        ))
    })?;
    let url =
        build_openai_images_endpoint_url(&target.base_url, &policy.endpoint).ok_or_else(|| {
            V3DirectProviderRequestError::Transport(images_internal_error(
                "openai_images_unsupported_endpoint",
                format!("unsupported openai_images endpoint: {}", policy.endpoint),
            ))
        })?;
    let headers = target
        .headers
        .iter()
        .map(|(name, value)| V3ProviderRequestHeader::new(name, value))
        .collect();
    let json_body = if policy.raw_http_body.is_some() {
        policy.request_body.clone()
    } else {
        crate::selected_provider_model_binding::bind_v3_selected_provider_model(
            policy.request_body.clone(),
            candidate,
        )
        .map(crate::selected_provider_model_binding::V3SelectedProviderModelBinding::into_payload)
        .map_err(|reason| {
            V3DirectProviderRequestError::Projection(images_internal_error(
                "selected_provider_model_binding_failed",
                reason,
            ))
        })?
    };
    let mut transport =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            policy.request_id.clone(),
            target.provider_id,
            url,
            target.auth,
            V3ResponsesStreamIntent::Json,
            json_body,
            headers,
            Some(Duration::from_millis(target.request_timeout_ms)),
            target.concurrency_acquire_timeout_ms,
            target.sse_first_frame_timeout_ms,
        )
        .map_err(|error| {
            V3DirectProviderRequestError::Transport(images_internal_error(
                "openai_images_provider_transport_error",
                error.to_string(),
            ))
        })?
        .with_compatibility_profile(target.compatibility_profile);
    if let Some(raw_body) = policy.raw_http_body.as_ref() {
        let rewritten =
            rewrite_multipart_model_field(raw_body, &candidate.wire_model).map_err(|reason| {
                V3DirectProviderRequestError::Projection(images_internal_error(
                    "openai_images_multipart_model_rewrite_failed",
                    reason,
                ))
            })?;
        transport = transport.with_raw_body(rewritten);
    }
    Ok(V3DirectProviderRequest {
        transport,
        stream_intent: V3ResponsesStreamIntent::Json,
        upstream_requires_sse: false,
        custom_tool_function_binding: None,
        namespace_identities: NamespaceToolAliases::default(),
    })
}

fn project_images_raw_verbatim(
    raw: V3ProviderResp14Raw,
    compat_plan: V3DirectResponseCompatPlan,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    let status = raw.status();
    let header_map: BTreeMap<String, String> = raw
        .headers()
        .iter()
        .map(|header| {
            (
                header.name.clone(),
                String::from_utf8_lossy(&header.value).into_owned(),
            )
        })
        .collect();
    let attempt_body = match raw.into_body() {
        V3ProviderResponseBody::Json(bytes) => {
            let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
                images_internal_error(
                    "openai_images_invalid_json",
                    format!("openai_images provider returned invalid JSON: {error}"),
                )
            })?;
            V3ProviderAttemptBody::Json(value)
        }
        V3ProviderResponseBody::Sse(_) => {
            return Err(images_internal_error(
                "openai_images_unexpected_sse",
                "openai_images provider returned an unexpected SSE stream",
            ));
        }
    };
    Ok(V3ProviderResponseProjection {
        attempt_payload: V3ProviderAttemptPayload {
            status,
            headers: header_map,
            body: attempt_body,
        },
        stream_observation: None,
        compat_plan,
    })
}

/// Extract the multipart boundary token from a `Content-Type` header value.
pub fn extract_multipart_boundary(content_type: &str) -> Result<String, String> {
    let mut segments = content_type.split(';');
    let media_type = segments.next().unwrap_or_default().trim();
    if !media_type.eq_ignore_ascii_case("multipart/form-data") {
        return Err(format!("expected multipart/form-data, got {media_type:?}"));
    }
    for param in segments {
        let trimmed = param.trim();
        if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("boundary=") {
            let raw = trimmed[9..].trim();
            let boundary = raw
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .unwrap_or(raw);
            if boundary.is_empty() {
                return Err("multipart boundary is empty".to_string());
            }
            return Ok(boundary.to_string());
        }
    }
    Err("multipart Content-Type is missing boundary parameter".to_string())
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start > haystack.len() || needle.len() > haystack.len() - start {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| start + offset)
}

fn content_disposition_field_name(headers: &str) -> Option<(String, bool)> {
    for line in headers.lines() {
        let trimmed = line.trim();
        if trimmed.len() < 20 || !trimmed[..20].eq_ignore_ascii_case("content-disposition:") {
            continue;
        }
        let mut name = None;
        let mut has_filename = false;
        for segment in trimmed[20..].split(';') {
            let param = segment.trim();
            if param.len() >= 5 && param[..5].eq_ignore_ascii_case("name=") {
                let raw = param[5..].trim();
                let value = raw
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(raw);
                name = Some(value.to_string());
            } else if param.len() >= 9 && param[..9].eq_ignore_ascii_case("filename=") {
                has_filename = true;
            }
        }
        return name.map(|value| (value, has_filename));
    }
    None
}

fn locate_multipart_text_field_range(
    content_type: &str,
    bytes: &[u8],
    field_name: &str,
) -> Result<Option<(usize, usize)>, String> {
    let boundary = extract_multipart_boundary(content_type)?;
    let marker = format!("--{boundary}").into_bytes();
    let mut cursor = match find_bytes(bytes, &marker, 0) {
        Some(pos) => pos + marker.len(),
        None => return Err("multipart body does not contain opening boundary".to_string()),
    };
    loop {
        if bytes[cursor..].starts_with(b"--") {
            return Ok(None);
        }
        let part_start = if bytes[cursor..].starts_with(b"\r\n") {
            cursor + 2
        } else if bytes[cursor..].starts_with(b"\n") {
            cursor + 1
        } else {
            return Err("malformed multipart boundary terminator".to_string());
        };
        let next_delim_crlf =
            find_bytes(bytes, &format!("\r\n--{boundary}").into_bytes(), part_start);
        let next_delim_lf = find_bytes(bytes, &format!("\n--{boundary}").into_bytes(), part_start);
        let (part_end, next_cursor) = match (next_delim_crlf, next_delim_lf) {
            (Some(c), Some(l)) if c <= l => (c, c + 2 + marker.len()),
            (Some(_), Some(l)) => (l, l + 1 + marker.len()),
            (Some(c), None) => (c, c + 2 + marker.len()),
            (None, Some(l)) => (l, l + 1 + marker.len()),
            (None, None) => return Err("multipart body is missing closing boundary".to_string()),
        };
        let part = &bytes[part_start..part_end];
        let header_split = find_bytes(part, b"\r\n\r\n", 0)
            .map(|pos| (pos, pos + 4))
            .or_else(|| find_bytes(part, b"\n\n", 0).map(|pos| (pos, pos + 2)));
        if let Some((hdr_end, body_rel_start)) = header_split {
            let header_text = String::from_utf8_lossy(&part[..hdr_end]);
            if let Some((name, has_filename)) = content_disposition_field_name(&header_text) {
                if !has_filename && name == field_name {
                    return Ok(Some((part_start + body_rel_start, part_end)));
                }
            }
        }
        cursor = next_cursor;
    }
}

/// Read one non-file text field from a multipart/form-data body without decoding
/// binary parts as UTF-8.
pub fn extract_multipart_text_field(
    content_type: &str,
    bytes: &[u8],
    field_name: &str,
) -> Result<Option<String>, String> {
    let Some((start, end)) = locate_multipart_text_field_range(content_type, bytes, field_name)?
    else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes[start..end])
        .map_err(|error| format!("multipart field {field_name:?} is not UTF-8: {error}"))?;
    let trimmed = text.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
}

fn rewrite_multipart_model_field(
    raw_body: &V3ProviderRawHttpBody,
    wire_model: &str,
) -> Result<V3ProviderRawHttpBody, String> {
    let bytes = raw_body.bytes.as_ref();
    let Some((start, end)) =
        locate_multipart_text_field_range(&raw_body.content_type, bytes, "model")?
    else {
        return Ok(raw_body.clone());
    };
    if let Ok(existing) = std::str::from_utf8(&bytes[start..end]) {
        if existing.trim() == wire_model {
            return Ok(raw_body.clone());
        }
    }
    let mut updated = Vec::with_capacity(bytes.len() + wire_model.len());
    updated.extend_from_slice(&bytes[..start]);
    updated.extend_from_slice(wire_model.as_bytes());
    updated.extend_from_slice(&bytes[end..]);
    Ok(V3ProviderRawHttpBody {
        content_type: raw_body.content_type.clone(),
        bytes: updated.into(),
    })
}

#[allow(dead_code)]
fn _keep_unused_key_catalog_ref(_: &V3DirectRequestKeyHookCatalog) {}
