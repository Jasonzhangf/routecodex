use super::*;

impl ProviderResponsesTransport {
    /// A health probe succeeds at HTTP 2xx headers; business parsing stays in send_http.
    pub async fn send_probe(
        &self,
        request: V3Transport13ResponsesRequest,
    ) -> Result<(), V3ProviderError> {
        if request.transport_kind() != crate::transport_handoff::V3ProviderTransportKind::Http {
            return Err(V3ProviderError::InternalTransport {
                request_id: request.request_id().into(),
                provider_id: request.provider_id().into(),
                lane: V3ProviderInternalTransportLane::Request,
                reason: "HTTP health probe requires HTTP transport".into(),
            });
        }
        let _in_flight = crate::in_flight_tracker::V3InFlightTracker::process_shared()
            .enter(&request.provider_key());
        let V3Transport13ResponsesRequestKind::Http {
            request_id,
            provider_id,
            url,
            auth,
            stream_intent,
            body,
            provider_headers,
            timeout,
            sse_first_frame_timeout_ms,
            cancellation,
            compatibility_profile,
            ..
        } = request.kind
        else {
            unreachable!("HTTP checked before send_probe")
        };
        let auth_carrier = request.auth_carrier;
        let deadline = timeout.map(|timeout| std::time::Instant::now() + timeout);
        let response = self
            .send_http_headers(
                &self.client,
                &request_id,
                &provider_id,
                url,
                auth,
                None,
                auth_carrier,
                stream_intent,
                body,
                None,
                provider_headers,
                deadline,
                sse_first_frame_timeout_ms,
                None,
                None,
                cancellation.clone(),
                compatibility_profile.as_deref(),
            )
            .await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            drop(response);
            return Ok(());
        }
        let headers = collect_response_headers(response.headers());
        let body =
            read_response_body_bytes(response, &request_id, &provider_id, cancellation, deadline)
                .await?;
        Err(V3ProviderError::HttpStatus {
            response: Box::new(V3ProviderHttpFailure {
                request_id,
                provider_id,
                status,
                headers,
                body,
                body_read_failure: None,
            }),
        })
    }
}
