use crate::raw_response::V3ProviderResponseHeader;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderInternalTransportLane {
    Request,
    Response,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderHttpFailure {
    pub request_id: String,
    pub provider_id: String,
    pub status: u16,
    pub headers: Vec<V3ProviderResponseHeader>,
    pub body: Vec<u8>,
    pub body_read_failure: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderBodyReadFailureOrigin {
    /// The upstream stream failed while the response body was being read.
    UpstreamReadError,
    /// A configured budget elapsed before the body or the SSE first frame arrived.
    TimerElapsed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderBodyReadFailure {
    pub reason: String,
    pub origin: V3ProviderBodyReadFailureOrigin,
}

impl V3ProviderBodyReadFailure {
    pub fn new(reason: impl Into<String>, origin: V3ProviderBodyReadFailureOrigin) -> Self {
        Self {
            reason: reason.into(),
            origin,
        }
    }

    pub fn is_upstream_interruption(&self) -> bool {
        self.origin == V3ProviderBodyReadFailureOrigin::UpstreamReadError
    }
}

#[derive(Debug, thiserror::Error)]
pub enum V3ProviderError {
    #[error("provider {provider_id} concurrency is full for request {request_id}")]
    ConcurrencyBusy {
        request_id: String,
        provider_id: String,
    },
    #[error("Responses wire body for request {request_id} must be a JSON object")]
    InvalidWireBody { request_id: String },
    #[error(
        "provider wire model binding mismatch for request {request_id}: expected {expected_model}, got {actual_model:?}"
    )]
    ProviderModelBindingMismatch {
        request_id: String,
        provider_id: String,
        expected_model: String,
        actual_model: Option<String>,
    },
    #[error("Responses stream flag for request {request_id} must be boolean")]
    InvalidStreamIntent { request_id: String },
    #[error("namespace tool flattening failed for request {request_id}: {detail}")]
    NamespaceToolFlattenFailed { request_id: String, detail: String },
    #[error("Responses function tool shape failed for request {request_id}: {detail}")]
    FunctionToolShapeFailed { request_id: String, detail: String },
    #[error("invalid data:{media_type} payload for request {request_id}: {reason}")]
    InvalidDataImage {
        request_id: String,
        media_type: String,
        reason: String,
    },
    #[error("provider {provider_id} has an invalid Responses base URL for request {request_id}: {reason}")]
    InvalidBaseUrl {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error(
        "provider {provider_id} auth handle {auth_alias} has no secret for request {request_id}"
    )]
    MissingAuthSecret {
        request_id: String,
        provider_id: String,
        auth_alias: String,
    },
    #[error("provider {provider_id} auth handle {auth_alias} could not be read for request {request_id}: {reason}")]
    AuthSecretRead {
        request_id: String,
        provider_id: String,
        auth_alias: String,
        reason: String,
    },
    #[error("provider {provider_id} OAuth credential failed for auth handle {auth_alias} on request {request_id}: {reason}")]
    OAuthCredential {
        request_id: String,
        provider_id: String,
        auth_alias: String,
        reason: routecodex_v3_oauth::V3OAuthError,
    },
    #[error("provider {provider_id} transport failed for request {request_id}: {reason}")]
    Transport {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error("provider {provider_id} transport failed for request {request_id}: {reason}")]
    SseBodyRead {
        request_id: String,
        provider_id: String,
        reason: String,
        origin: V3ProviderBodyReadFailureOrigin,
    },
    #[error("provider request {request_id} for {provider_id} was not sent: {reason}")]
    NotSent {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error(
        "internal provider transport failure for request {request_id} and provider {provider_id}: {reason}"
    )]
    InternalTransport {
        request_id: String,
        provider_id: String,
        lane: V3ProviderInternalTransportLane,
        reason: String,
    },
    #[error(
        "provider {provider_id} WebSocket transport failed for request {request_id}: {reason}"
    )]
    WebSocketTransport {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error("provider {provider_id} WebSocket protocol failed for request {request_id}: {reason}")]
    WebSocketProtocol {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error("provider {provider_id} WebSocket event failed for request {request_id} with status {status:?} code {code:?}: {message}")]
    WebSocketProviderEvent {
        request_id: String,
        provider_id: String,
        status: Option<u16>,
        code: Option<String>,
        message: String,
    },
    #[error("provider returned HTTP {status}", status = .response.status)]
    HttpStatus {
        response: Box<V3ProviderHttpFailure>,
    },
    #[error("provider {provider_id} returned content-type {content_type:?} for {expected} request {request_id}")]
    UnexpectedContentType {
        request_id: String,
        provider_id: String,
        expected: &'static str,
        content_type: Option<String>,
        /// The head that really arrived. A content-type mismatch is decided
        /// after the response head is read, so the head is real evidence.
        status: u16,
        headers: Vec<V3ProviderResponseHeader>,
    },
    #[error("provider {provider_id} returned HTTP {status} for request {request_id} but its response body could not be read: {reason}")]
    ResponseBodyUnreadable {
        request_id: String,
        provider_id: String,
        status: u16,
        headers: Vec<V3ProviderResponseHeader>,
        reason: String,
        /// Which mechanism produced this body-read failure. A timer-driven wait
        /// (SSE first-frame budget or request budget) is a provider timeout, while
        /// an upstream read error is a real response interruption. Both share one
        /// variant, so provider health policy cannot tell them apart without this
        /// signal.
        origin: V3ProviderBodyReadFailureOrigin,
    },
    #[error("provider {provider_id} response body failed for request {request_id}: {reason}")]
    ResponseBody {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error("provider {provider_id} returned malformed SSE for request {request_id}: {reason}")]
    MalformedSse {
        request_id: String,
        provider_id: String,
        reason: String,
    },
    #[error("client disconnected during provider request {request_id} for {provider_id}")]
    ClientDisconnect {
        request_id: String,
        provider_id: String,
    },
}
