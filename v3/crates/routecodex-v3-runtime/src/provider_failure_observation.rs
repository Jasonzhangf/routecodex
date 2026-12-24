use routecodex_v3_error::V3Error01SourceRaised;
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RuntimeProviderFailedAttemptEvidence {
    /// The actual admitted provider transport ordinal for this request. This is
    /// not a candidate index or a reconstructed sequence number.
    pub attempt: usize,
    pub provider_request: Option<Value>,
    /// The real response head and retained bytes, or an explicit `no_response`.
    pub provider_response: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3RuntimeProviderFailureObservation {
    pub provider_key: String,
    pub provider_id: String,
    pub auth_alias: Option<String>,
    pub model_id: String,
    pub status: u16,
    pub error_type: Option<String>,
    pub external_error_kind: Option<String>,
    pub external_error_code: Option<String>,
    pub external_error_status: Option<u16>,
    pub internal_code: Option<String>,
    /// Upstream provider request id captured from the provider response headers.
    /// `None` means this lane did not expose one (an honest unknown), never a
    /// synthesised id.
    pub upstream_request_id: Option<String>,
    pub message: String,
    pub failure_count: u32,
    pub health_state: String,
    pub cooldown_until_ms: Option<u64>,
    pub action: String,
    pub next_provider_key: Option<String>,
    pub wait_ms: Option<u64>,
    /// The original typed Error01 source of the provider attempt. It stays on
    /// the runtime side-channel only: the private provider-failed-attempt
    /// artifact serializes it explicitly, and the existing log/admin
    /// projections keep their field set unchanged.
    pub diagnostic_source: Option<V3Error01SourceRaised>,
    /// Failure-only attempt-local wire evidence. It is serialized exclusively by
    /// the private failed-attempt artifact and never drives policy or health.
    pub failed_attempt_evidence: Option<Arc<V3RuntimeProviderFailedAttemptEvidence>>,
}
