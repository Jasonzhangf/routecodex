//! server -> routing group、selected candidate -> provider target、provider 池与业务认证载体绑定。

use crate::hub_v1::V3HubProviderWireProtocol;
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::V3ErrorSourceKind;
use routecodex_v3_provider_responses::{
    v3_provider_auth_handle_from_manifest_entry, V3ResponsesProviderTarget,
    V3Transport13ResponsesHttpRequest,
};

/// server -> routing group 解析（共享版；错误以 String 表达）。
pub fn server_routing_group<'a>(
    manifest: &'a V3Config05ManifestPublished,
    server_id: &str,
) -> Result<&'a str, String> {
    manifest
        .servers
        .get(server_id)
        .map(|server| server.routing_group.as_str())
        .ok_or_else(|| format!("server {server_id} missing"))
}

/// Build the only public-facing source for an exhausted provider pool.
///
/// Candidate details stay in the typed Error01/Error02 side-channel. Error06
/// stages no client candidate for a provider terminal: the client boundary is
/// the `client_transport_break` disposition owned by Error05 and Server/SSE.
pub(crate) fn provider_pool_exhausted_source(
    source_stage: &'static str,
    attempted_candidates: &[String],
) -> crate::shared_parts::V3DirectSourceError {
    crate::shared_parts::direct_plain_error(
        V3ErrorSourceKind::TargetPoolExhausted,
        source_stage,
        "selected_target_exhausted",
        format!("selected target exhausted after {attempted_candidates:?}"),
    )
}

/// selected candidate -> provider target 解析（共享版）。
///
/// `expected_provider_type`：gemini runtime 传 `Some("gemini")` 以保留其 provider_type
/// 校验；其他协议传 `None`（与原实现一致）。
pub fn provider_target(
    manifest: &V3Config05ManifestPublished,
    selected: &routecodex_v3_target::V3TargetCandidate,
    expected_provider_type: Option<&str>,
) -> Result<V3ResponsesProviderTarget, String> {
    if let Some(expected) = expected_provider_type {
        if selected.provider_type != expected.to_ascii_lowercase() {
            return Err(format!(
                "no compatible {expected} provider target: selected provider {} has protocol {}",
                selected.provider_id, selected.provider_type
            ));
        }
    }
    let provider = manifest
        .providers
        .get(&selected.provider_id)
        .ok_or_else(|| "selected provider missing".to_string())?;
    let auth = provider
        .auth
        .entries
        .iter()
        .find(|entry| entry.alias == selected.auth_alias)
        .ok_or_else(|| "selected auth handle missing".to_string())?;
    let auth = v3_provider_auth_handle_from_manifest_entry(selected.auth_alias.clone(), auth)?;
    let mut target = super::super::provider_compat_shared::build_v3_selected_provider_target(
        selected,
        auth,
        provider.headers.clone(),
    );
    target.request_timeout_ms = provider.request_timeout_ms;
    target.sse_first_frame_timeout_ms = provider.sse_first_frame_timeout_ms;
    Ok(target)
}

/// 从已选 provider 的编译 auth 类型选择业务 wire 认证载体。仅 typed Gemini
/// 协议存在非 Bearer 载体；其余显式枚举的协议保持请求不变。
pub(crate) fn bind_v3_selected_business_auth_kind(
    manifest: &V3Config05ManifestPublished,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
    request: V3Transport13ResponsesHttpRequest,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    match provider_protocol {
        V3HubProviderWireProtocol::Gemini => {
            let provider = manifest
                .providers
                .get(&selected.provider_id)
                .ok_or_else(|| "selected provider missing".to_string())?;
            Ok(request.with_gemini_auth_kind(&provider.auth.auth_type))
        }
        V3HubProviderWireProtocol::Responses
        | V3HubProviderWireProtocol::Anthropic
        | V3HubProviderWireProtocol::OpenAiChat => Ok(request),
    }
}
