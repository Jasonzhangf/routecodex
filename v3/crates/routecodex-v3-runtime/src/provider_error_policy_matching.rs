use routecodex_v3_config::V3ProviderErrorActionPolicyManifest;

/// Shared scalar matcher for provider-error action policies.
///
/// Payload-specific predicates remain at their owning response-diagnostics
/// boundary; runtime failure policy uses the same matcher for source errors.
pub(crate) fn provider_error_policy_matches_failure(
    policy: &V3ProviderErrorActionPolicyManifest,
    routing_group: &str,
    provider_id: &str,
    provider_type: Option<&str>,
    model: Option<&str>,
    status: u16,
    provider_code: Option<&str>,
) -> bool {
    policy
        .scope
        .routing_group
        .as_deref()
        .is_none_or(|expected| expected == routing_group)
        && policy
            .scope
            .provider_id
            .as_deref()
            .is_none_or(|expected| expected == provider_id)
        && policy
            .scope
            .provider_type
            .as_deref()
            .is_none_or(|expected| Some(expected) == provider_type)
        && policy
            .scope
            .model_id
            .as_deref()
            .is_none_or(|expected| Some(expected) == model)
        && policy
            .matcher
            .http_status
            .is_none_or(|expected| expected == status)
        && policy
            .matcher
            .provider_code
            .as_deref()
            .is_none_or(|expected| Some(expected) == provider_code)
}

pub(crate) fn provider_error_policy_matches_source_failure(
    policy: &V3ProviderErrorActionPolicyManifest,
    routing_group: &str,
    provider_id: &str,
    provider_type: Option<&str>,
    model: Option<&str>,
    status: u16,
    provider_code: Option<&str>,
) -> bool {
    policy.matcher.provider_type_code.is_none()
        && policy.matcher.terminal_status.is_none()
        && policy.matcher.finish_reason.is_none()
        && policy.matcher.usage_total_tokens.is_none()
        && policy.matcher.input_tokens.is_none()
        && policy.matcher.output_tokens.is_none()
        && policy.matcher.choices_count.is_none()
        && policy.matcher.has_valid_model_output.is_none()
        && provider_error_policy_matches_failure(
            policy,
            routing_group,
            provider_id,
            provider_type,
            model,
            status,
            provider_code,
        )
}

/// One HTTP error-body adapter. Style changes the legacy diagnostic fallback
/// only; actual HTTP bytes and status remain in the external witness.
pub(crate) fn decode_provider_http_error(
    status: u16,
    body: &[u8],
    code_style: bool,
) -> serde_json::Value {
    match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(error) => {
            let empty = body.is_empty();
            let message = if empty {
                format!("provider returned HTTP {status}")
            } else {
                format!("provider returned HTTP {status} with malformed JSON error body: {error}")
            };
            let mut detail = serde_json::Map::new();
            detail.insert("message".into(), message.into());
            let (key, code) = if code_style {
                (
                    "code",
                    if empty {
                        "provider_http_status"
                    } else {
                        "provider_error_body_malformed"
                    },
                )
            } else {
                ("type", "provider_error")
            };
            detail.insert(key.into(), code.into());
            serde_json::json!({"error": detail})
        }
    }
}

pub(crate) fn provider_error_policy_matches_source_message(
    policy: &V3ProviderErrorActionPolicyManifest,
    routing_group: &str,
    provider_id: &str,
    provider_type: Option<&str>,
    model: Option<&str>,
    status: u16,
    code: Option<&str>,
    message: &str,
) -> bool {
    provider_error_policy_matches_source_failure(
        policy,
        routing_group,
        provider_id,
        provider_type,
        model,
        status,
        code,
    ) && (policy.matcher.content_contains_any.is_empty()
        || policy
            .matcher
            .content_contains_any
            .iter()
            .any(|value| message.contains(value))
        || code == Some(policy.action.reason_code.as_str()))
}
