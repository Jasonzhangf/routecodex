use bytes::Bytes;
use routecodex_v3_error::V3ExternalHttpWitness;
use routecodex_v3_provider_responses::{
    V3ProviderError, V3ProviderHttpFailure, V3ProviderResp14Raw, V3ProviderResponseHeader,
};

/// The canonical provider-terminal witness builder: the upstream HTTP response
/// is recorded losslessly whenever one was received, whatever its status.
pub fn external_http_witness(response: &V3ProviderHttpFailure) -> V3ExternalHttpWitness {
    let witness = V3ExternalHttpWitness::new(
        response.status,
        response
            .headers
            .iter()
            .map(|header| (header.name.clone(), header.value.clone()))
            .collect(),
        response.body.clone(),
    );
    match response.body_read_failure.as_deref() {
        Some(reason) => witness.with_body_read_failure(reason),
        None => witness,
    }
}

/// The witness for a head that really arrived, whatever the status.
///
/// An SSE body is not materialized here, so the empty body is the truthful
/// statement that no readable bytes were captured at this instant.
pub(crate) fn external_http_witness_from_head(
    status: u16,
    headers: &[V3ProviderResponseHeader],
    body: Bytes,
) -> V3ExternalHttpWitness {
    V3ExternalHttpWitness::from_shared_bytes(
        status,
        headers
            .iter()
            .map(|header| (header.name.clone(), header.value.clone()))
            .collect(),
        body,
    )
}

/// The witness for a raw provider response the moment its head arrives,
/// whatever its status or body kind.
///
/// Evidence capture only. It does not change client projection, provider
/// rotation, or health.
pub fn external_http_witness_head(response: &V3ProviderResp14Raw) -> V3ExternalHttpWitness {
    let body = response.json_body_shared();
    let body_missing = body.is_none();
    let witness = external_http_witness_from_head(
        response.status(),
        response.headers(),
        body.unwrap_or_else(Bytes::new),
    );
    if response.status() >= 400 && body_missing {
        witness.with_body_read_failure("Provider HTTP error body was not materialized")
    } else {
        witness
    }
}

/// Build the witness from a provider error that carries a real response head.
pub(crate) fn external_http_witness_from_provider_error(
    error: &V3ProviderError,
) -> Option<V3ExternalHttpWitness> {
    match error {
        V3ProviderError::HttpStatus { response } => Some(external_http_witness(response)),
        V3ProviderError::UnexpectedContentType {
            status, headers, ..
        }
        | V3ProviderError::ResponseBodyUnreadable {
            status, headers, ..
        } => Some(external_http_witness_from_head(
            *status,
            headers,
            Bytes::new(),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn witness_head_shares_json_body_allocation() {
        let body = Bytes::from_static(br#"{"error":"limited"}"#);
        let ptr = body.as_ptr();
        let raw = V3ProviderResp14Raw::from_json_bytes(
            "req".to_string(),
            "provider".to_string(),
            429,
            vec![],
            body,
        );
        let witness = external_http_witness_head(&raw);
        assert_eq!(witness.body().as_ptr(), ptr);
        assert_eq!(witness.body(), br#"{"error":"limited"}"#);
    }
}
