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
    body: Vec<u8>,
) -> V3ExternalHttpWitness {
    V3ExternalHttpWitness::new(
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
    let body = response.json_body();
    let witness = external_http_witness_from_head(
        response.status(),
        response.headers(),
        body.map(<[u8]>::to_vec).unwrap_or_default(),
    );
    if response.status() >= 400 && body.is_none() {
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
            Vec::new(),
        )),
        _ => None,
    }
}
