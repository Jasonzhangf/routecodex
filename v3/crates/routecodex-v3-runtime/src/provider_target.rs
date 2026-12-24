use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_provider_responses::{
    v3_provider_auth_handle_from_manifest_entry,
    v3_provider_auth_secret_handle_from_declaration_fields, V3ProviderAuthHandle,
    V3ResponsesProviderTarget,
};
use routecodex_v3_target::V3TargetCandidate;

pub(crate) fn build_v3_direct_provider_target(
    selected: &V3TargetCandidate,
) -> Result<V3ResponsesProviderTarget, String> {
    let auth = V3ProviderAuthHandle {
        alias: selected.auth_alias.clone(),
        secret: v3_provider_auth_secret_handle_from_declaration_fields(
            selected.oauth_declaration.as_ref(),
            selected.env_name.as_deref(),
            selected.token_file.as_deref(),
            selected.secret_file.as_deref(),
            selected.secret_key.as_deref(),
            selected.api_key.as_deref(),
            &selected.auth_alias,
        )?,
    };
    Ok(build_v3_selected_provider_target(
        selected,
        auth,
        selected.headers.clone(),
    ))
}

fn build_v3_selected_provider_target(
    selected: &V3TargetCandidate,
    auth: V3ProviderAuthHandle,
    headers: std::collections::BTreeMap<String, String>,
) -> V3ResponsesProviderTarget {
    V3ResponsesProviderTarget {
        provider_id: selected.provider_id.clone(),
        interface_id: selected.interface_id.clone(),
        provider_type: selected.provider_type.clone(),
        base_url: selected.base_url.clone(),
        canonical_model_id: selected.model_id.clone(),
        wire_model: selected.wire_model.clone(),
        compatibility_profile: selected.compatibility_profile.clone(),
        headers,
        auth,
        responses_transport: selected.responses_transport,
        websocket_v2_url: selected.websocket_v2_url.clone(),
        provider_request_cleanup: selected.provider_request_cleanup.clone(),
        request_timeout_ms: selected.request_timeout_ms,
        sse_first_frame_timeout_ms: selected.sse_first_frame_timeout_ms,
        initial_concurrency_budget: selected.initial_concurrency_budget,
        concurrency_acquire_timeout_ms: selected.concurrency_acquire_timeout_ms,
    }
}

pub(crate) fn provider_target(
    manifest: &V3Config05ManifestPublished,
    selected: &V3TargetCandidate,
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
    let mut target = build_v3_selected_provider_target(
        selected,
        auth,
        provider.headers.clone(),
    );
    target.request_timeout_ms = provider.request_timeout_ms;
    target.sse_first_frame_timeout_ms = provider.sse_first_frame_timeout_ms;
    Ok(target)
}