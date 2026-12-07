//! transport / SSE 超时预算。

use routecodex_v3_config::V3Config05ManifestPublished;

/// Provider transport setup and non-streaming response budget. A missing
/// provider declaration uses two minutes. The provider config separately
/// enforces the SSE first-frame cap.
pub(crate) fn v3_relay_transport_response_timeout_from_ms(
    request_timeout_ms: Option<u64>,
) -> std::time::Duration {
    std::time::Duration::from_millis(request_timeout_ms.filter(|&ms| ms > 0).unwrap_or(120_000))
}

pub(crate) fn v3_relay_transport_response_timeout(
    manifest: &V3Config05ManifestPublished,
    provider_id: &str,
) -> std::time::Duration {
    v3_relay_transport_response_timeout_from_ms(
        manifest
            .providers
            .get(provider_id)
            .map(|p| p.request_timeout_ms),
    )
}

/// Outer transport guard for `transport.send(...)`.
///
/// `request_timeout_ms` bounds response headers and non-streaming JSON bodies inside
/// `ProviderResponsesTransport`. When a `Json` request receives `Content-Type: text/event-stream`,
/// sniffing the first body chunk may use up to `sse_first_frame_timeout_ms` after headers so
/// genuine delayed SSE streams can hand off with their remaining first-frame budget intact.
pub(crate) fn v3_relay_transport_send_timeout(
    manifest: &V3Config05ManifestPublished,
    provider_id: &str,
    stream_intent: routecodex_v3_provider_responses::V3ResponsesStreamIntent,
) -> std::time::Duration {
    let request_timeout = v3_relay_transport_response_timeout(manifest, provider_id);
    if stream_intent != routecodex_v3_provider_responses::V3ResponsesStreamIntent::Json {
        return request_timeout;
    }
    let sse_first_frame =
        v3_provider_sse_idle_timeout(manifest, provider_id).unwrap_or(std::time::Duration::ZERO);
    request_timeout.saturating_add(sse_first_frame)
}

/// The published SSE timeout covers both first frame and inter-frame idle time.
pub(crate) fn v3_provider_sse_idle_timeout(
    manifest: &V3Config05ManifestPublished,
    provider_id: &str,
) -> Result<std::time::Duration, String> {
    manifest.providers.get(provider_id).and_then(|provider| provider.sse_first_frame_timeout_ms)
        .filter(|timeout_ms| *timeout_ms > 0).map(std::time::Duration::from_millis)
        .ok_or_else(|| {
            format!(
                "published provider SSE first-frame/inter-frame timeout is missing for provider {provider_id}"
            )
        })
}

#[cfg(test)]
mod response_header_timeout_contract_tests {
    use super::*;

    #[test]
    fn relay_transport_header_timeout_reads_provider_request_timeout() {
        assert_eq!(
            v3_relay_transport_response_timeout_from_ms(Some(900_000)),
            std::time::Duration::from_millis(900_000)
        );
    }

    #[test]
    fn relay_transport_header_timeout_defaults_and_zero_use_default_timeout() {
        assert_eq!(
            v3_relay_transport_response_timeout_from_ms(None),
            std::time::Duration::from_millis(120_000)
        );
        assert_eq!(
            v3_relay_transport_response_timeout_from_ms(Some(0)),
            std::time::Duration::from_millis(120_000)
        );
    }

    #[test]
    fn relay_transport_header_timeout_keeps_120_second_budget() {
        assert_eq!(
            v3_relay_transport_response_timeout_from_ms(Some(300_000)),
            std::time::Duration::from_millis(300_000),
            "the translation helper must not silently rewrite an already-compiled value"
        );
        assert_eq!(
            v3_relay_transport_response_timeout_from_ms(None),
            std::time::Duration::from_millis(120_000),
            "a missing provider entry keeps the remote first-byte budget"
        );
    }
}
