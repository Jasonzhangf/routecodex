use crate::provider_auth::{
    discovery_models_url, extract_discovered_models, resolve_provider_auth, resolve_secret,
    V3DiscoveredModel, V3ResolvedProviderAuth,
};
use crate::raw_response::{V3ProviderResp14Raw, V3ProviderResponseBody, V3ProviderSseStream};
use crate::shared::{
    collect_response_headers, content_type, format_v3_provider_transport_error, remaining_timeout,
    send_http_await, validated_sse_stream,
};
use crate::transport_handoff::{
    start_provider_send, V3ProviderTransportAttemptControl, V3ProviderTransportAttemptState,
    V3ProviderTransportSendGuard, V3ProviderTransportSendGuardStage,
};
use crate::wire::{
    V3Provider12ResponsesWirePayload, V3ProviderAuthHandle, V3ResponsesStreamIntent,
};
use crate::{
    V3ProviderBodyReadFailure, V3ProviderBodyReadFailureOrigin, V3ProviderError,
    V3ProviderHttpFailure, V3ProviderInternalTransportLane, V3ProviderResponseHeader,
};
use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{stream, SinkExt, Stream, StreamExt};
use routecodex_v3_config::{table_fsm, V3ResponsesTransportKind};
use routecodex_v3_sse::{
    build_sse_transport_in_02_from_fields, build_sse_transport_in_03_from_sse_transport_in_02,
    build_sse_transport_out_04_from_sse_transport_in_03, SseField,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

// @table:protocols direction=req_out protocol=responses module=provider-responses
pub const V3_RESPONSES_CLIENT_IDENTITY_HEADER_NAMES: &[(&str, &str)] = &[
    ("user-agent", "user-agent"),
    ("originator", "originator"),
    ("x-client-request-id", "x-client-request-id"),
    ("session-id", "session-id"),
    ("thread-id", "thread-id"),
    ("x-codex-window-id", "x-codex-window-id"),
    ("x-codex-parent-thread-id", "x-codex-parent-thread-id"),
    ("x-openai-subagent", "x-openai-subagent"),
];
use tokio::net::TcpStream;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        http::{header::AUTHORIZATION, HeaderValue},
        Message,
    },
    MaybeTlsStream, WebSocketStream,
};
type ResponsesWebSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type SharedResponsesWebSocket = Arc<Mutex<Option<ResponsesWebSocket>>>;
mod cancellation;
mod probe;
mod request_metadata;
pub use request_metadata::V3ProviderRequestHeader;
use request_metadata::{normalize_provider_header_name, V3ProviderHttpAuthCarrier};
mod websocket;
pub use cancellation::V3ProviderCancellation;
use websocket::{
    websocket_protocol_error, websocket_server_event_error, websocket_transport_error,
};
const OPENAI_BETA_HEADER: &str = "openai-beta";
const RESPONSES_WEBSOCKETS_V2_BETA_HEADER_VALUE: &str = "responses_websockets=2026-02-06";
const CLAUDE_CODE_USER_AGENT: &str = "claude-cli/2.1.220 (external, sdk-cli)";
const CLAUDE_CODE_ANTHROPIC_BETA: &str = "claude-code-20250219,interleaved-thinking-2025-05-14,thinking-token-count-2026-05-13,context-management-2025-06-27,prompt-caching-scope-2026-01-05,mid-conversation-system-2026-04-07,effort-2025-11-24,fallback-credit-2026-06-01";
// @table:protocols direction=req_out protocol=anthropic module=provider-responses
const ANTHROPIC_PROVIDER_HEADER_NAMES: &[(&str, &str)] = &[
    ("user-agent", "user-agent"),
    ("anthropic-version", "anthropic-version"),
    ("anthropic-beta", "anthropic-beta"),
    (
        "anthropic-dangerous-direct-browser-access",
        "anthropic-dangerous-direct-browser-access",
    ),
    ("x-app", "x-app"),
    ("x-stainless-lang", "x-stainless-lang"),
    ("x-stainless-package-version", "x-stainless-package-version"),
    ("x-stainless-runtime", "x-stainless-runtime"),
    ("x-stainless-retry-count", "x-stainless-retry-count"),
    ("x-stainless-timeout", "x-stainless-timeout"),
];
const V3_PROVIDER_HTTP_READ_TIMEOUT_SECS: u64 = 900;
const V3_PROVIDER_HTTP_POOL_IDLE_TIMEOUT_SECS: u64 = 15;
const V3_PROVIDER_HTTP_TCP_KEEPALIVE_SECS: u64 = 15;
const V3_PROVIDER_HTTP_TCP_KEEPALIVE_INTERVAL_SECS: u64 = 10;
const V3_PROVIDER_HTTP_TCP_KEEPALIVE_RETRIES: u32 = 3;
const V3_PROVIDER_REDIRECT_LIMIT: usize = 10;
const V3_RESPONSES_WEBSOCKET_PROTOCOL_AGGREGATION_OWNER: &str =
    "V3ProviderResponsesWebSocketSession -> V3ProviderResp14Raw";
/// Reason for every request-budget body read in this transport.
const BUDGET_EXHAUSTED: &str = "provider request budget exhausted while reading response body";

/// Crate-internal: which mechanism stopped a response-body read. The public
/// record stays [`V3ProviderBodyReadFailure`] with its `reason` + `origin`.
enum BodyReadFailure {
    /// A configured budget elapsed; the reason names that budget.
    Timer(String),
    /// The upstream transport stream itself failed.
    Upstream(String),
}

impl BodyReadFailure {
    fn timer() -> Self {
        Self::Timer(BUDGET_EXHAUSTED.to_string())
    }

    fn upstream(reason: String) -> Self {
        Self::Upstream(reason)
    }

    /// The one place this internal enum becomes the public reason + origin record.
    fn record(self) -> V3ProviderBodyReadFailure {
        let (reason, origin) = match self {
            Self::Timer(reason) => (reason, V3ProviderBodyReadFailureOrigin::TimerElapsed),
            Self::Upstream(reason) => (reason, V3ProviderBodyReadFailureOrigin::UpstreamReadError),
        };
        V3ProviderBodyReadFailure::new(reason, origin)
    }
}

fn sse_prefix_over_limit(sse_prefix_limit: usize) -> String {
    format!("provider SSE prefix exceeded buffer limit ({sse_prefix_limit} bytes)")
}
#[derive(Debug)]
pub(crate) enum V3Transport13ResponsesRequestKind {
    Http {
        request_id: String,
        provider_id: String,
        url: reqwest::Url,
        auth: V3ProviderAuthHandle,
        stream_intent: V3ResponsesStreamIntent,
        body: Value,
        provider_headers: Vec<V3ProviderRequestHeader>,
        timeout: Option<Duration>,
        sse_first_frame_timeout_ms: Option<u64>,
        initial_concurrency_budget: u32,
        concurrency_acquire_timeout_ms: u64,
        cancellation: Option<V3ProviderCancellation>,
        compatibility_profile: Option<String>,
    },
    WebSocketV2 {
        request_id: String,
        provider_id: String,
        canonical_model_id: String,
        url: String,
        auth: V3ProviderAuthHandle,
        stream_intent: V3ResponsesStreamIntent,
        event: Value,
        cancellation: Option<V3ProviderCancellation>,
        compatibility_profile: Option<String>,
    },
}
pub fn build_v3_anthropic_provider_request_header(
    name: impl Into<String>,
    value: impl Into<String>,
) -> Option<V3ProviderRequestHeader> {
    let name = normalize_provider_header_name(name.into());
    is_v3_anthropic_provider_request_header_name(&name).then(|| V3ProviderRequestHeader {
        name,
        value: value.into(),
    })
}

pub fn is_v3_anthropic_provider_request_header_name(name: impl AsRef<str>) -> bool {
    let name = normalize_provider_header_name(name.as_ref().to_string());
    table_fsm::select(ANTHROPIC_PROVIDER_HEADER_NAMES, |(allowed, _)| {
        *allowed == name
    })
    .is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderRawHttpBody {
    pub content_type: String,
    pub bytes: Bytes,
}

// @table:decisions object=OpenAiImagesEndpoint module=provider-responses
const OPENAI_IMAGES_ENDPOINT_PATHS: &[(&str, &str)] = &[
    ("/v1/images/generations", "images/generations"),
    ("/v1/images/edits", "images/edits"),
];

pub fn build_openai_images_endpoint_url(base_url: &str, entry_endpoint: &str) -> Option<String> {
    let suffix = table_fsm::lookup_value(OPENAI_IMAGES_ENDPOINT_PATHS, entry_endpoint.trim())?;
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        Some(format!("{trimmed}/{suffix}"))
    } else {
        Some(format!("{trimmed}/v1/{suffix}"))
    }
}

pub struct V3Transport13ResponsesRequest {
    _sealed: (),
    pub(crate) kind: V3Transport13ResponsesRequestKind,
    handoff_scope: Option<crate::transport_handoff::V3ProviderTransportHandoffScope>,
    transport_attempt_control: Option<V3ProviderTransportAttemptControl>,
    send_guard: Option<V3ProviderTransportSendGuard>,
    in_flight_guard: Option<crate::in_flight_tracker::V3InFlightGuard>,
    auth_carrier: V3ProviderHttpAuthCarrier,
    client_identity_headers_forwarded: bool,
    resolved_auth: Option<V3ResolvedProviderAuth>,
    raw_body: Option<V3ProviderRawHttpBody>,
}

pub type V3Transport13ResponsesHttpRequest = V3Transport13ResponsesRequest;

impl std::fmt::Debug for V3Transport13ResponsesRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("V3Transport13ResponsesRequest")
            .finish_non_exhaustive()
    }
}

impl V3Transport13ResponsesRequest {
    /// Attach a pre-acquired in-flight slot guard from serialized target selection.
    pub fn attach_in_flight_guard(&mut self, guard: crate::in_flight_tracker::V3InFlightGuard) {
        self.in_flight_guard = Some(guard);
    }

    /// Resolve dispatch credentials without exposing their bearer to Runtime.
    pub async fn resolve_auth(
        &self,
        request_budget: Option<Duration>,
    ) -> Result<V3ResolvedProviderAuth, V3ProviderError> {
        let (auth, cancellation) = self.auth_context();
        resolve_provider_auth(
            self.request_id(),
            self.provider_id(),
            auth,
            request_budget,
            cancellation,
            None,
        )
        .await
    }

    /// Prepare authorization for one candidate-local replay after a real HTTP
    /// 401. The caller owns the once-per-episode and business-commit guards.
    /// API-key responses and every other status retain ordinary Error policy.
    pub async fn refresh_oauth_after_unauthorized(
        &self,
        status: u16,
        rejected: &V3ResolvedProviderAuth,
        request_budget: Option<Duration>,
    ) -> Result<Option<V3ResolvedProviderAuth>, V3ProviderError> {
        self.refresh_oauth_with_client(
            status,
            rejected,
            request_budget,
            &crate::shared::ReqwestOAuthRefreshClient { request_budget },
        )
        .await
    }

    async fn refresh_oauth_with_client<C: routecodex_v3_oauth::V3OAuthRefreshClient>(
        &self,
        status: u16,
        rejected: &V3ResolvedProviderAuth,
        request_budget: Option<Duration>,
        client: &C,
    ) -> Result<Option<V3ResolvedProviderAuth>, V3ProviderError> {
        let (auth, cancellation) = self.auth_context();
        if status != 401
            || !rejected.is_oauth
            || !matches!(auth.secret, crate::V3ProviderAuthSecretHandle::OAuth(_))
        {
            return Ok(None);
        }
        let Some(generation) = rejected.oauth_generation.as_ref() else {
            return Ok(None);
        };
        crate::provider_auth::resolve_provider_auth_with_client(
            self.request_id(),
            self.provider_id(),
            auth,
            request_budget,
            cancellation,
            Some(generation),
            client,
        )
        .await
        .map(Some)
    }

    /// Keep the provider-bound body intact and let Provider rebuild headers.
    pub fn with_resolved_auth(mut self, auth: V3ResolvedProviderAuth) -> Self {
        self.resolved_auth = Some(auth);
        self
    }

    /// Forward an exact raw HTTP body (for example multipart/form-data) instead
    /// of serializing `body` as JSON.
    pub fn with_raw_body(mut self, raw_body: V3ProviderRawHttpBody) -> Self {
        self.raw_body = Some(raw_body);
        self
    }

    pub fn attach_shared_json_body(&mut self, bytes: Bytes) {
        self.raw_body.get_or_insert_with(|| V3ProviderRawHttpBody {
            content_type: "application/json".into(),
            bytes,
        });
    }

    pub fn shared_json_body(&self) -> Option<Bytes> {
        let raw_body = self.raw_body.as_ref()?;
        (raw_body.content_type == "application/json").then(|| raw_body.bytes.clone())
    }

    fn auth_context(&self) -> (&V3ProviderAuthHandle, Option<V3ProviderCancellation>) {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http {
                auth, cancellation, ..
            }
            | V3Transport13ResponsesRequestKind::WebSocketV2 {
                auth, cancellation, ..
            } => (auth, cancellation.clone()),
        }
    }

    pub fn with_handoff_scope(
        mut self,
        scope: crate::transport_handoff::V3ProviderTransportHandoffScope,
    ) -> Result<Self, String> {
        if scope.pipeline_id.trim().is_empty()
            || scope.server_id.trim().is_empty()
            || scope.session_scope.trim().is_empty()
            || scope.runtime_generation == 0
        {
            return Err("provider transport handoff scope is incomplete".to_string());
        }
        self.handoff_scope = Some(scope);
        Ok(self)
    }

    fn with_transport_attempt_control(
        mut self,
        control: V3ProviderTransportAttemptControl,
    ) -> Self {
        self.transport_attempt_control = Some(control);
        self
    }

    /// Bind the Runtime-owned generation guard to this request. The guard is
    /// control-plane state and is never projected onto provider wire.
    pub fn with_send_guard(mut self, guard: V3ProviderTransportSendGuard) -> Self {
        self.send_guard = Some(guard);
        self
    }

    pub fn transport_kind(&self) -> crate::transport_handoff::V3ProviderTransportKind {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { .. } => {
                crate::transport_handoff::V3ProviderTransportKind::Http
            }
            V3Transport13ResponsesRequestKind::WebSocketV2 { .. } => {
                crate::transport_handoff::V3ProviderTransportKind::WebSocketV2
            }
        }
    }

    pub fn sse_first_frame_timeout_ms(&self) -> Option<u64> {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http {
                sse_first_frame_timeout_ms,
                ..
            } => *sse_first_frame_timeout_ms,
            V3Transport13ResponsesRequestKind::WebSocketV2 { .. } => None,
        }
    }

    pub fn provider_key(&self) -> String {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { auth, .. }
            | V3Transport13ResponsesRequestKind::WebSocketV2 { auth, .. } => {
                format!("{}:{}", self.provider_id(), auth.alias)
            }
        }
    }
}

impl V3Transport13ResponsesRequest {
    pub fn with_client_identity_headers(mut self, headers: &[(String, String)]) -> Self {
        let mut forwarded = false;
        if let V3Transport13ResponsesRequestKind::Http {
            provider_headers, ..
        } = &mut self.kind
        {
            for (name, value) in headers {
                if table_fsm::select(V3_RESPONSES_CLIENT_IDENTITY_HEADER_NAMES, |(allowed, _)| {
                    allowed.eq_ignore_ascii_case(name)
                })
                .is_some()
                    && !provider_headers
                        .iter()
                        .any(|header| header.name().eq_ignore_ascii_case(name))
                {
                    provider_headers.push(V3ProviderRequestHeader::new(name, value));
                    forwarded = true;
                }
            }
        }
        self.client_identity_headers_forwarded |= forwarded;
        self
    }

    pub fn request_id(&self) -> &str {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { request_id, .. }
            | V3Transport13ResponsesRequestKind::WebSocketV2 { request_id, .. } => request_id,
        }
    }

    pub fn provider_id(&self) -> &str {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { provider_id, .. }
            | V3Transport13ResponsesRequestKind::WebSocketV2 { provider_id, .. } => provider_id,
        }
    }

    pub fn url(&self) -> &str {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { url, .. } => url.as_str(),
            V3Transport13ResponsesRequestKind::WebSocketV2 { url, .. } => url,
        }
    }

    pub fn body(&self) -> &Value {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { body, .. } => body,
            V3Transport13ResponsesRequestKind::WebSocketV2 { event, .. } => event,
        }
    }

    pub fn body_mut(&mut self) -> &mut Value {
        match &mut self.kind {
            V3Transport13ResponsesRequestKind::Http { body, .. } => body,
            V3Transport13ResponsesRequestKind::WebSocketV2 { event, .. } => event,
        }
    }

    pub fn stream_intent(&self) -> V3ResponsesStreamIntent {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { stream_intent, .. }
            | V3Transport13ResponsesRequestKind::WebSocketV2 { stream_intent, .. } => {
                *stream_intent
            }
        }
    }

    pub fn provider_headers(&self) -> &[V3ProviderRequestHeader] {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http {
                provider_headers, ..
            } => provider_headers,
            V3Transport13ResponsesRequestKind::WebSocketV2 { .. } => &[],
        }
    }

    pub fn compatibility_profile(&self) -> Option<&str> {
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http {
                compatibility_profile,
                ..
            }
            | V3Transport13ResponsesRequestKind::WebSocketV2 {
                compatibility_profile,
                ..
            } => compatibility_profile.as_deref(),
        }
    }

    pub fn provider_request_projection(&self) -> Value {
        let stream_intent = match self.stream_intent() {
            V3ResponsesStreamIntent::Json => "json",
            V3ResponsesStreamIntent::Sse => "sse",
        };
        match &self.kind {
            V3Transport13ResponsesRequestKind::Http { .. } => json!({
                "method": "POST",
                "providerId": self.provider_id(),
                "url": self.url(),
                "headers": provider_request_headers_for_url(
                    self.url(),
                    self.stream_intent(),
                    self.provider_headers(),
                    self.compatibility_profile(),
                ),
                "body": self.body(),
                "streamIntent": stream_intent
            }),
            V3Transport13ResponsesRequestKind::WebSocketV2 { .. } => json!({
                "method": "WEBSOCKET",
                "providerId": self.provider_id(),
                "url": self.url(),
                "headers": {"openai-beta": RESPONSES_WEBSOCKETS_V2_BETA_HEADER_VALUE},
                "body": self.body(),
                "streamIntent": stream_intent
            }),
        }
    }

    pub fn with_compatibility_profile(mut self, value: Option<String>) -> Self {
        match &mut self.kind {
            V3Transport13ResponsesRequestKind::Http {
                compatibility_profile,
                ..
            }
            | V3Transport13ResponsesRequestKind::WebSocketV2 {
                compatibility_profile,
                ..
            } => {
                *compatibility_profile = value;
            }
        }
        self
    }

    pub fn with_cancellation(mut self, value: V3ProviderCancellation) -> Self {
        match &mut self.kind {
            V3Transport13ResponsesRequestKind::Http { cancellation, .. }
            | V3Transport13ResponsesRequestKind::WebSocketV2 { cancellation, .. } => {
                *cancellation = Some(value);
            }
        }
        self
    }
}

fn provider_request_headers(
    stream_intent: V3ResponsesStreamIntent,
    provider_headers: &[V3ProviderRequestHeader],
) -> Value {
    let mut headers = serde_json::Map::new();
    headers.insert(
        "accept".to_string(),
        Value::String(
            if stream_intent == V3ResponsesStreamIntent::Sse {
                "text/event-stream"
            } else {
                "application/json"
            }
            .to_string(),
        ),
    );
    headers.insert(
        "content-type".to_string(),
        Value::String("application/json".to_string()),
    );
    for header in provider_headers {
        headers.insert(
            header.name().to_string(),
            Value::String(header.value().to_string()),
        );
    }
    Value::Object(headers)
}

fn is_claude_cli_compat_profile(profile: Option<&str>) -> bool {
    profile.is_some_and(|value| {
        let value = value.trim();
        value.eq_ignore_ascii_case("anthropic:claude-cli")
            || value.eq_ignore_ascii_case("anthropic:claude-code")
    })
}

fn provider_request_headers_for_url(
    url: &str,
    stream_intent: V3ResponsesStreamIntent,
    provider_headers: &[V3ProviderRequestHeader],
    compatibility_profile: Option<&str>,
) -> Value {
    let mut headers = match provider_request_headers(stream_intent, &[]) {
        Value::Object(headers) => headers,
        _ => unreachable!("provider_request_headers always returns an object"),
    };
    if url
        .split_once('?')
        .map_or(url, |(path, _)| path)
        .trim_end_matches('/')
        .ends_with("/v1/messages")
    {
        headers.insert(
            "anthropic-version".to_string(),
            Value::String("2023-06-01".to_string()),
        );
        if is_claude_cli_compat_profile(compatibility_profile) {
            for header in default_anthropic_messages_compat_headers() {
                headers.insert(
                    header.name.to_string(),
                    Value::String(header.value.to_string()),
                );
            }
        }
    }
    let provider_headers = match provider_request_headers(stream_intent, provider_headers) {
        Value::Object(headers) => headers,
        _ => unreachable!("provider_request_headers always returns an object"),
    };
    headers.extend(
        provider_headers
            .into_iter()
            .map(|(name, _)| (name, Value::String("[REDACTED]".to_string()))),
    );
    Value::Object(headers)
}

fn is_anthropic_messages_url(url: &reqwest::Url) -> bool {
    url.path().trim_end_matches('/').ends_with("/v1/messages")
}

fn apply_anthropic_messages_compat_headers(
    mut builder: reqwest::RequestBuilder,
    secret: &str,
    provider_headers: &[V3ProviderRequestHeader],
    claude_cli_profile: bool,
) -> reqwest::RequestBuilder {
    let has_header = |name: &str| {
        provider_headers
            .iter()
            .any(|header| header.name().eq_ignore_ascii_case(name))
    };
    if !has_header("x-api-key") {
        builder = builder.header("x-api-key", secret);
    }
    if !has_header("anthropic-version") {
        builder = builder.header("anthropic-version", "2023-06-01");
    }
    if claude_cli_profile {
        for header in default_anthropic_messages_compat_headers() {
            if !has_header(&header.name) {
                builder = builder.header(header.name, header.value);
            }
        }
    }
    for header in provider_headers {
        builder = builder.header(header.name(), header.value());
    }
    builder
}

fn default_anthropic_messages_compat_headers() -> Vec<V3ProviderRequestHeader> {
    vec![
        V3ProviderRequestHeader::new("anthropic-beta", CLAUDE_CODE_ANTHROPIC_BETA),
        V3ProviderRequestHeader::new("anthropic-dangerous-direct-browser-access", "true"),
        V3ProviderRequestHeader::new("x-app", "cli"),
        V3ProviderRequestHeader::new("user-agent", CLAUDE_CODE_USER_AGENT),
        V3ProviderRequestHeader::new("x-stainless-lang", "js"),
        V3ProviderRequestHeader::new("x-stainless-package-version", "0.94.0"),
        V3ProviderRequestHeader::new("x-stainless-runtime", "node"),
        V3ProviderRequestHeader::new("x-stainless-retry-count", "0"),
        V3ProviderRequestHeader::new("x-stainless-timeout", "300"),
    ]
}

pub(crate) fn v3_transport_13_request(
    kind: V3Transport13ResponsesRequestKind,
) -> V3Transport13ResponsesRequest {
    V3Transport13ResponsesRequest {
        _sealed: (),
        kind,
        handoff_scope: None,
        transport_attempt_control: None,
        send_guard: None,
        in_flight_guard: None,
        auth_carrier: V3ProviderHttpAuthCarrier::ExistingBearer,
        client_identity_headers_forwarded: false,
        resolved_auth: None,
        raw_body: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
    request_id: impl Into<String>,
    provider_id: impl Into<String>,
    url_text: impl AsRef<str>,
    auth: V3ProviderAuthHandle,
    stream_intent: V3ResponsesStreamIntent,
    body: Value,
    provider_headers: Vec<V3ProviderRequestHeader>,
    timeout: Option<Duration>,
    concurrency_acquire_timeout_ms: u64,
    sse_first_frame_timeout_ms: Option<u64>,
) -> Result<V3Transport13ResponsesHttpRequest, V3ProviderError> {
    let request_id = request_id.into();
    let provider_id = provider_id.into();
    let url = reqwest::Url::parse(url_text.as_ref()).map_err(|error| {
        V3ProviderError::InvalidBaseUrl {
            request_id: request_id.clone(),
            provider_id: provider_id.clone(),
            reason: error.to_string(),
        }
    })?;
    Ok(v3_transport_13_request(
        V3Transport13ResponsesRequestKind::Http {
            request_id,
            provider_id,
            url,
            auth,
            stream_intent,
            body,
            provider_headers,
            timeout,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms,
            sse_first_frame_timeout_ms,
            cancellation: None,
            compatibility_profile: None,
        },
    ))
}

pub fn build_v3_transport_13_responses_request_from_v3_provider_12(
    wire: V3Provider12ResponsesWirePayload,
) -> Result<V3Transport13ResponsesRequest, V3ProviderError> {
    let (request_id, target, stream_intent, endpoint, body) = wire.into_parts();
    build_v3_transport_13_responses_request_from_wire_parts(
        request_id,
        target,
        stream_intent,
        endpoint,
        body,
    )
}

/// The wire node has already selected the target and encoded the body. Keep
/// that typed transport context separate while consuming the data edge body.
pub fn build_v3_transport_13_responses_request_from_wire_parts(
    request_id: String,
    target: crate::V3ResponsesProviderTarget,
    stream_intent: V3ResponsesStreamIntent,
    endpoint: crate::V3ResponsesRequestEndpoint,
    body: Value,
) -> Result<V3Transport13ResponsesRequest, V3ProviderError> {
    let provider_id = target.provider_id;
    let request_timeout_ms = target.request_timeout_ms;
    let sse_first_frame_timeout_ms = target.sse_first_frame_timeout_ms;
    let initial_concurrency_budget = target.initial_concurrency_budget;
    let concurrency_acquire_timeout_ms = target.concurrency_acquire_timeout_ms;
    let compatibility_profile = target.compatibility_profile.clone();
    match target.responses_transport {
        V3ResponsesTransportKind::Http => {
            let mut body = body;
            let suffix = match endpoint {
                crate::V3ResponsesRequestEndpoint::Responses => "responses",
                crate::V3ResponsesRequestEndpoint::Compact => "responses/compact",
            };
            let mut url_text = format!("{}/{suffix}", target.base_url.trim_end_matches('/'));
            if let Some(response_id) = extract_http_submit_tool_outputs_response_id(&mut body) {
                url_text = build_http_submit_tool_outputs_url(
                    &request_id,
                    &provider_id,
                    &url_text,
                    &response_id,
                )?;
            }
            let mut request =
                build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
                request_id,
                provider_id,
                url_text,
                target.auth,
                stream_intent,
                body,
                target.headers
                    .iter()
                    .map(|(name, value)| V3ProviderRequestHeader::new(name, value))
                    .collect(),
                Some(Duration::from_millis(request_timeout_ms)),
                concurrency_acquire_timeout_ms,
                sse_first_frame_timeout_ms,
            )?;
            if let V3Transport13ResponsesRequestKind::Http {
                initial_concurrency_budget: budget,
                concurrency_acquire_timeout_ms: timeout_ms,
                compatibility_profile: request_compatibility_profile,
                ..
            } = &mut request.kind
            {
                *budget = initial_concurrency_budget;
                *timeout_ms = concurrency_acquire_timeout_ms;
                *request_compatibility_profile = compatibility_profile;
            }
            Ok(request)
        }
        V3ResponsesTransportKind::WebsocketV2 => {
            if endpoint == crate::V3ResponsesRequestEndpoint::Compact {
                return Err(V3ProviderError::WebSocketTransport {
                    request_id,
                    provider_id,
                    reason: "responses compact requires HTTP transport".to_string(),
                });
            }
            let url =
                target
                    .websocket_v2_url
                    .ok_or_else(|| V3ProviderError::WebSocketTransport {
                        request_id: request_id.clone(),
                        provider_id: provider_id.clone(),
                        reason: "websocket_v2 target has no endpoint".to_string(),
                    })?;
            let mut body = body;
            let event = body
                .as_object_mut()
                .ok_or_else(|| V3ProviderError::InvalidWireBody {
                    request_id: request_id.clone(),
                })?;
            event.remove("stream");
            event.remove("background");
            event.insert(
                "type".to_string(),
                Value::String("response.create".to_string()),
            );
            Ok(v3_transport_13_request(
                V3Transport13ResponsesRequestKind::WebSocketV2 {
                    request_id,
                    provider_id,
                    canonical_model_id: target.canonical_model_id,
                    url,
                    auth: target.auth,
                    stream_intent,
                    event: body,
                    cancellation: None,
                    compatibility_profile,
                },
            ))
        }
    }
}

fn extract_http_submit_tool_outputs_response_id(body: &mut Value) -> Option<String> {
    let object = body.as_object_mut()?;
    let raw_id = object
        .get("response_id")
        .and_then(Value::as_str)
        .or_else(|| object.get("responseId").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    let has_tool_outputs = object
        .get("tool_outputs")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    if !has_tool_outputs {
        return None;
    }
    let response_id = raw_id.to_string();
    object.remove("response_id");
    object.remove("responseId");
    Some(response_id)
}

fn build_http_submit_tool_outputs_url(
    request_id: &str,
    provider_id: &str,
    responses_url: &str,
    response_id: &str,
) -> Result<String, V3ProviderError> {
    let mut url =
        reqwest::Url::parse(responses_url).map_err(|error| V3ProviderError::InvalidBaseUrl {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: error.to_string(),
        })?;
    url.path_segments_mut()
        .map_err(|()| V3ProviderError::InvalidBaseUrl {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "responses URL cannot be a base for submit_tool_outputs".to_string(),
        })?
        .push(response_id)
        .push("submit_tool_outputs");
    Ok(url.to_string())
}

pub fn build_v3_transport_13_responses_http_request_from_parts(
    request_id: impl Into<String>,
    provider_id: impl Into<String>,
    url_text: impl AsRef<str>,
    auth: V3ProviderAuthHandle,
    stream_intent: V3ResponsesStreamIntent,
    body: Value,
) -> Result<V3Transport13ResponsesHttpRequest, V3ProviderError> {
    build_v3_transport_13_responses_http_request_from_parts_with_timeout(
        request_id,
        provider_id,
        url_text,
        auth,
        stream_intent,
        body,
        Vec::new(),
        None,
    )
}

pub fn build_v3_transport_13_responses_http_request_with_provider_headers_from_parts(
    request_id: impl Into<String>,
    provider_id: impl Into<String>,
    url_text: impl AsRef<str>,
    auth: V3ProviderAuthHandle,
    stream_intent: V3ResponsesStreamIntent,
    body: Value,
    provider_headers: Vec<V3ProviderRequestHeader>,
) -> Result<V3Transport13ResponsesHttpRequest, V3ProviderError> {
    build_v3_transport_13_responses_http_request_from_parts_with_timeout(
        request_id,
        provider_id,
        url_text,
        auth,
        stream_intent,
        body,
        provider_headers,
        None,
    )
}

/// HTTP request budget for authentication, response headers and non-streaming bodies.
/// An SSE body uses the first-frame and rolling idle timeouts.
#[allow(clippy::too_many_arguments)]
pub fn build_v3_transport_13_responses_http_request_from_parts_with_timeout(
    request_id: impl Into<String>,
    provider_id: impl Into<String>,
    url_text: impl AsRef<str>,
    auth: V3ProviderAuthHandle,
    stream_intent: V3ResponsesStreamIntent,
    body: Value,
    provider_headers: Vec<V3ProviderRequestHeader>,
    timeout: Option<Duration>,
) -> Result<V3Transport13ResponsesHttpRequest, V3ProviderError> {
    build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
        request_id,
        provider_id,
        url_text,
        auth,
        stream_intent,
        body,
        provider_headers,
        timeout,
        60_000,
        None,
    )
}

pub fn build_v3_transport_13_responses_http_request_from_v3_provider_12(
    wire: V3Provider12ResponsesWirePayload,
) -> Result<V3Transport13ResponsesRequest, V3ProviderError> {
    build_v3_transport_13_responses_request_from_v3_provider_12(wire)
}

#[async_trait]
pub trait ResponsesTransport: Send + Sync {
    fn handoff_handle(&self) -> Option<Arc<dyn ResponsesTransport>> {
        None
    }

    /// Offline fixture transports consume prepared requests without dispatch-time auth or recovery.
    fn is_offline(&self) -> bool {
        false
    }

    #[must_use = "transport send futures must be awaited"]
    async fn send(
        &self,
        request: V3Transport13ResponsesRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError>;

    /// Start one broker-owned attempt before Runtime enters its outer timeout.
    /// Transports without transport-handoff state return None.
    fn begin_transport_attempt(
        &self,
        _request: &V3Transport13ResponsesRequest,
    ) -> Result<Option<V3ProviderTransportAttemptControl>, V3ProviderError> {
        Ok(None)
    }

    /// Attach an already-started attempt control without changing the original
    /// send result type. ProviderResponsesTransport::send validates ownership
    /// and consumes the control for phase observation.
    #[must_use = "transport send futures must be awaited"]
    async fn send_observed(
        &self,
        request: V3Transport13ResponsesRequest,
        attempt_control: Option<V3ProviderTransportAttemptControl>,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let request = match attempt_control {
            Some(attempt_control) => request.with_transport_attempt_control(attempt_control),
            None => request,
        };
        self.send(request).await
    }
}

#[derive(Clone)]
pub struct ProviderResponsesTransport {
    client: reqwest::Client,
    same_origin_client: reqwest::Client,
    websocket_sessions: Arc<Mutex<BTreeMap<String, SharedResponsesWebSocket>>>,
    handoff: crate::transport_handoff::V3ProviderTransportAttemptBroker,
}

impl fmt::Debug for ProviderResponsesTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderResponsesTransport")
            .finish_non_exhaustive()
    }
}

impl Default for ProviderResponsesTransport {
    fn default() -> Self {
        Self::with_http_read_timeout(Duration::from_secs(V3_PROVIDER_HTTP_READ_TIMEOUT_SECS))
    }
}

impl ProviderResponsesTransport {
    fn with_http_read_timeout(timeout: Duration) -> Self {
        Self {
            client: build_v3_provider_http_client(timeout, reqwest::redirect::Policy::default()),
            same_origin_client: build_v3_provider_http_client(
                timeout,
                reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() > V3_PROVIDER_REDIRECT_LIMIT {
                        return attempt.error(std::io::Error::other("too many redirects"));
                    }
                    if attempt
                        .previous()
                        .first()
                        .is_some_and(|initial| initial.origin() == attempt.url().origin())
                    {
                        attempt.follow()
                    } else {
                        attempt.error(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "provider redirect left the selected origin while carrying client identity headers",
                        ))
                    }
                }),
            ),
            websocket_sessions: Arc::new(Mutex::new(BTreeMap::new())),
            handoff: crate::transport_handoff::V3ProviderTransportAttemptBroker::default(),
        }
    }

    #[cfg(test)]
    fn with_http_read_timeout_for_test(timeout: Duration) -> Self {
        Self::with_http_read_timeout(timeout)
    }

    pub fn transport_handoff_broker(
        &self,
    ) -> crate::transport_handoff::V3ProviderTransportAttemptBroker {
        self.handoff.clone()
    }

    fn begin_attempt_for_request(
        &self,
        request: &V3Transport13ResponsesRequest,
    ) -> Result<Option<V3ProviderTransportAttemptControl>, V3ProviderError> {
        let Some(scope) = request.handoff_scope.clone() else {
            return Ok(None);
        };
        let key = self
            .handoff
            .begin_next(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                request.transport_kind(),
                scope,
            )
            .map_err(|reason| V3ProviderError::InternalTransport {
                request_id: request.request_id().to_string(),
                provider_id: request.provider_id().to_string(),
                lane: V3ProviderInternalTransportLane::Request,
                reason,
            })?;
        Ok(Some(V3ProviderTransportAttemptControl::new(
            self.handoff.clone(),
            key,
        )))
    }
}

fn build_v3_provider_http_client(
    timeout: Duration,
    redirect: reqwest::redirect::Policy,
) -> reqwest::Client {
    reqwest::Client::builder()
        .read_timeout(timeout)
        .pool_idle_timeout(Duration::from_secs(V3_PROVIDER_HTTP_POOL_IDLE_TIMEOUT_SECS))
        .tcp_keepalive(Duration::from_secs(V3_PROVIDER_HTTP_TCP_KEEPALIVE_SECS))
        .tcp_keepalive_interval(Duration::from_secs(
            V3_PROVIDER_HTTP_TCP_KEEPALIVE_INTERVAL_SECS,
        ))
        .tcp_keepalive_retries(V3_PROVIDER_HTTP_TCP_KEEPALIVE_RETRIES)
        .redirect(redirect)
        .build()
        .expect("valid V3 provider HTTP client configuration")
}

#[async_trait]
impl ResponsesTransport for Arc<dyn ResponsesTransport> {
    fn handoff_handle(&self) -> Option<Arc<dyn ResponsesTransport>> {
        self.as_ref().handoff_handle()
    }

    fn begin_transport_attempt(
        &self,
        request: &V3Transport13ResponsesRequest,
    ) -> Result<Option<V3ProviderTransportAttemptControl>, V3ProviderError> {
        self.as_ref().begin_transport_attempt(request)
    }

    async fn send(
        &self,
        request: V3Transport13ResponsesRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.as_ref().send(request).await
    }
}

pub type ReqwestResponsesTransport = ProviderResponsesTransport;

#[async_trait]
impl ResponsesTransport for ProviderResponsesTransport {
    fn handoff_handle(&self) -> Option<Arc<dyn ResponsesTransport>> {
        Some(Arc::new(self.clone()))
    }

    fn begin_transport_attempt(
        &self,
        request: &V3Transport13ResponsesRequest,
    ) -> Result<Option<V3ProviderTransportAttemptControl>, V3ProviderError> {
        self.begin_attempt_for_request(request)
    }

    async fn send(
        &self,
        mut request: V3Transport13ResponsesRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let request_id = request.request_id().to_string();
        let provider_id = request.provider_id().to_string();
        let send_guard = request.send_guard.take();
        let attempt_control = match request.transport_attempt_control.take() {
            Some(attempt_control) => {
                if !attempt_control.is_bound_to(
                    &self.handoff,
                    &request_id,
                    &provider_id,
                    request.transport_kind(),
                ) || !attempt_control.claim_for_send()
                {
                    return Err(V3ProviderError::InternalTransport {
                        request_id: request_id.clone(),
                        provider_id: provider_id.clone(),
                        lane: V3ProviderInternalTransportLane::Request,
                        reason:
                            "provider transport attempt control is not bound or already claimed"
                                .to_string(),
                    });
                }
                Some(attempt_control)
            }
            None => {
                let attempt_control = self.begin_attempt_for_request(&request)?;
                if let Some(attempt_control) = &attempt_control {
                    if !attempt_control.claim_for_send() {
                        return Err(V3ProviderError::InternalTransport {
                            request_id: request_id.clone(),
                            provider_id: provider_id.clone(),
                            lane: V3ProviderInternalTransportLane::Request,
                            reason: "provider transport attempt was already claimed".to_string(),
                        });
                    }
                }
                attempt_control
            }
        };
        let attempt_key = attempt_control
            .as_ref()
            .map(|attempt_control| attempt_control.key().clone());
        let websocket_connection = websocket::acquire_connection_slot(
            &self.websocket_sessions,
            &mut request,
            &self.handoff,
            attempt_key.as_ref(),
        )
        .await?;
        let in_flight = request.in_flight_guard.take().unwrap_or_else(|| {
            crate::in_flight_tracker::V3InFlightTracker::process_shared()
                .enter(&request.provider_key())
        });
        let auth_carrier = request.auth_carrier;
        let client = if request.client_identity_headers_forwarded {
            &self.same_origin_client
        } else {
            &self.client
        };
        let result = match request.kind {
            V3Transport13ResponsesRequestKind::Http {
                request_id,
                provider_id,
                url,
                auth,
                stream_intent,
                body,
                provider_headers,
                timeout,
                sse_first_frame_timeout_ms,
                initial_concurrency_budget: _,
                concurrency_acquire_timeout_ms: _,
                cancellation,
                compatibility_profile,
            } => {
                Box::pin(self.send_http(
                    client,
                    request_id,
                    provider_id,
                    url,
                    auth,
                    request.resolved_auth,
                    auth_carrier,
                    stream_intent,
                    body,
                    request.raw_body,
                    provider_headers,
                    timeout,
                    sse_first_frame_timeout_ms,
                    attempt_control.as_ref(),
                    send_guard.as_ref(),
                    cancellation,
                    compatibility_profile,
                ))
                .await
            }
            V3Transport13ResponsesRequestKind::WebSocketV2 {
                request_id,
                provider_id,
                canonical_model_id,
                url,
                auth,
                stream_intent,
                event,
                cancellation,
                compatibility_profile,
            } => {
                Box::pin(self.send_websocket_v2(
                    request_id,
                    provider_id,
                    canonical_model_id,
                    url,
                    auth,
                    request.resolved_auth,
                    stream_intent,
                    event,
                    websocket_connection.expect("WebSocket request must own its session slot"),
                    attempt_control.as_ref(),
                    send_guard.as_ref(),
                    cancellation,
                    compatibility_profile,
                ))
                .await
            }
        };
        match result {
            Ok(raw) => {
                if raw.body_kind() == crate::raw_response::V3ProviderResponseBodyKind::Sse {
                    if let Some(attempt_key) = &attempt_key {
                        self.handoff
                            .transition(attempt_key, V3ProviderTransportAttemptState::Streaming)
                            .map_err(|reason| V3ProviderError::InternalTransport {
                                request_id: raw.request_id().to_string(),
                                provider_id: raw.provider_id().to_string(),
                                lane: V3ProviderInternalTransportLane::Response,
                                reason,
                            })?;
                    }
                    return Ok(hold_sse_handoff(
                        raw,
                        self.handoff.clone(),
                        attempt_control,
                        in_flight,
                    ));
                } else {
                    if let Some(attempt_key) = &attempt_key {
                        self.handoff
                            .transition(attempt_key, V3ProviderTransportAttemptState::Terminal)
                            .map_err(|reason| V3ProviderError::InternalTransport {
                                request_id: raw.request_id().to_string(),
                                provider_id: raw.provider_id().to_string(),
                                lane: V3ProviderInternalTransportLane::Response,
                                reason,
                            })?;
                    }
                }
                Ok(raw)
            }
            Err(error) => {
                if let Some(attempt_key) = &attempt_key {
                    self.handoff
                        .transition(attempt_key, V3ProviderTransportAttemptState::Failed)
                        .map_err(|reason| V3ProviderError::InternalTransport {
                            request_id: request_id.clone(),
                            provider_id: provider_id.clone(),
                            lane: V3ProviderInternalTransportLane::Response,
                            reason,
                        })?;
                }
                Err(error)
            }
        }
    }
}

fn hold_sse_handoff(
    raw: V3ProviderResp14Raw,
    handoff: crate::transport_handoff::V3ProviderTransportAttemptBroker,
    attempt_control: Option<V3ProviderTransportAttemptControl>,
    in_flight: crate::in_flight_tracker::V3InFlightGuard,
) -> V3ProviderResp14Raw {
    let compatibility_profile = raw.compatibility_profile().map(ToOwned::to_owned);
    let sse_first_frame_timeout_ms = raw.sse_first_frame_timeout_ms();
    let sse_first_frame_elapsed_ms = raw.sse_first_frame_elapsed_ms();
    let (request_id, provider_id, status, headers, body) = (
        raw.request_id,
        raw.provider_id,
        raw.status,
        raw.headers,
        raw.body,
    );
    let V3ProviderResponseBody::Sse(stream) = body else {
        unreachable!("provider handoff must only wrap an SSE response");
    };
    let stream = Box::pin(stream::unfold(
        (stream, 0_u64, false, (in_flight, attempt_control)),
        move |(mut stream, provider_sequence, terminal, guards)| {
            let handoff = handoff.clone();
            async move {
                let attempt_key = guards
                    .1
                    .as_ref()
                    .map(V3ProviderTransportAttemptControl::key);
                if terminal {
                    return None;
                }
                match stream.next().await {
                    Some(Ok(bytes)) => {
                        let observed = match attempt_key {
                            Some(attempt_key) => {
                                handoff.observe_provider_frame(attempt_key, provider_sequence)
                            }
                            None => Ok(true),
                        };
                        match observed {
                            Ok(true) => Some((
                                Ok(bytes),
                                (stream, provider_sequence.saturating_add(1), false, guards),
                            )),
                            Ok(false) | Err(_) => {
                                if let Some(attempt_key) = attempt_key {
                                    let _ = handoff.transition(
                                        attempt_key,
                                        V3ProviderTransportAttemptState::Failed,
                                    );
                                }
                                Some((
                                    Err(V3ProviderError::InternalTransport {
                                        request_id: attempt_key
                                            .map(|key| key.request_id.clone())
                                            .unwrap_or_default(),
                                        provider_id: attempt_key
                                            .map(|key| key.provider_id.clone())
                                            .unwrap_or_default(),
                                        lane: V3ProviderInternalTransportLane::Response,
                                        reason: format!(
                                            "provider transport frame sequence mismatch at {}",
                                            provider_sequence
                                        ),
                                    }),
                                    (stream, provider_sequence, true, guards),
                                ))
                            }
                        }
                    }
                    Some(Err(error)) => {
                        if let Some(attempt_key) = attempt_key {
                            let _ = handoff
                                .transition(attempt_key, V3ProviderTransportAttemptState::Failed);
                        }
                        Some((Err(error), (stream, provider_sequence, true, guards)))
                    }
                    None => {
                        if let Some(attempt_key) = attempt_key {
                            let _ = handoff
                                .transition(attempt_key, V3ProviderTransportAttemptState::Terminal);
                        }
                        None
                    }
                }
            }
        },
    ));
    V3ProviderResp14Raw::from_sse(request_id, provider_id, status, headers, stream)
        .with_compatibility_profile(compatibility_profile)
        .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms)
        .with_sse_first_frame_elapsed_ms(sse_first_frame_elapsed_ms)
}

impl ProviderResponsesTransport {
    #[allow(clippy::too_many_arguments)]
    async fn send_http_headers(
        &self,
        client: &reqwest::Client,
        request_id: &str,
        provider_id: &str,
        url: reqwest::Url,
        auth: V3ProviderAuthHandle,
        resolved_auth: Option<V3ResolvedProviderAuth>,
        auth_carrier: V3ProviderHttpAuthCarrier,
        stream_intent: V3ResponsesStreamIntent,
        body: Value,
        raw_body: Option<V3ProviderRawHttpBody>,
        provider_headers: Vec<V3ProviderRequestHeader>,
        deadline: Option<Instant>,
        sse_first_frame_timeout_ms: Option<u64>,
        attempt_control: Option<&V3ProviderTransportAttemptControl>,
        send_guard: Option<&V3ProviderTransportSendGuard>,
        cancellation: Option<V3ProviderCancellation>,
        compatibility_profile: Option<&str>,
    ) -> Result<reqwest::Response, V3ProviderError> {
        ensure_not_cancelled(request_id, provider_id, cancellation.as_ref())?;
        let timeout = deadline
            .map(|deadline| remaining_timeout(deadline, request_id, provider_id))
            .transpose()?;
        let resolved_auth = match resolved_auth {
            Some(resolved) => resolved,
            None => {
                resolve_provider_auth(
                    request_id,
                    provider_id,
                    &auth,
                    timeout,
                    cancellation.clone(),
                    None,
                )
                .await?
            }
        };
        let secret = resolved_auth.secret();
        let accept = match stream_intent {
            V3ResponsesStreamIntent::Json => "application/json",
            V3ResponsesStreamIntent::Sse => "text/event-stream",
        };
        let anthropic_messages = is_anthropic_messages_url(&url);
        let mut request = client.post(url).header(reqwest::header::ACCEPT, accept);
        request = match auth_carrier {
            V3ProviderHttpAuthCarrier::ExistingBearer => request.bearer_auth(secret),
            V3ProviderHttpAuthCarrier::GeminiApiKey => request.header("x-goog-api-key", secret),
        };
        let remaining = deadline
            .map(|deadline| remaining_timeout(deadline, request_id, provider_id))
            .transpose()?;
        // The response content type decides the body deadline. Even a JSON
        // request can receive SSE, so the header timeout must end at the head.
        let setup_timeout = remaining.map(|remaining| {
            (
                remaining,
                "provider request budget exhausted before response headers",
            )
        });
        let header_timeout = if stream_intent == V3ResponsesStreamIntent::Sse {
            let first_frame =
                Duration::from_millis(sse_first_frame_timeout_ms.unwrap_or_else(
                    routecodex_v3_config::default_provider_sse_first_frame_timeout_ms,
                ));
            if remaining.is_some_and(|remaining| remaining < first_frame) {
                setup_timeout
            } else {
                Some((
                    first_frame,
                    routecodex_v3_error::V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX,
                ))
            }
        } else {
            setup_timeout
        };
        if anthropic_messages {
            request = apply_anthropic_messages_compat_headers(
                request,
                secret,
                &provider_headers,
                is_claude_cli_compat_profile(compatibility_profile),
            );
        } else {
            for header in &provider_headers {
                request = request.header(header.name(), header.value());
            }
        }
        let request = match raw_body {
            Some(raw_body) => request
                .header(reqwest::header::CONTENT_TYPE, raw_body.content_type)
                .body(raw_body.bytes),
            None => request.json(&body),
        };
        let request = request.build().map_err(|error| {
            let reason = crate::shared::format_v3_provider_transport_error(&error);
            if send_guard.is_some() {
                V3ProviderError::InternalTransport {
                    request_id: request_id.to_string(),
                    provider_id: provider_id.to_string(),
                    lane: V3ProviderInternalTransportLane::Request,
                    reason,
                }
            } else {
                V3ProviderError::Transport {
                    request_id: request_id.to_string(),
                    provider_id: provider_id.to_string(),
                    reason,
                }
            }
        })?;
        send_http_await(
            request_id.to_string(),
            provider_id.to_string(),
            client.execute(request),
            cancellation.clone(),
            header_timeout,
            attempt_control,
            send_guard,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_http(
        &self,
        client: &reqwest::Client,
        request_id: String,
        provider_id: String,
        url: reqwest::Url,
        auth: V3ProviderAuthHandle,
        resolved_auth: Option<V3ResolvedProviderAuth>,
        auth_carrier: V3ProviderHttpAuthCarrier,
        stream_intent: V3ResponsesStreamIntent,
        body: Value,
        raw_body: Option<V3ProviderRawHttpBody>,
        provider_headers: Vec<V3ProviderRequestHeader>,
        timeout: Option<Duration>,
        sse_first_frame_timeout_ms: Option<u64>,
        attempt_control: Option<&V3ProviderTransportAttemptControl>,
        send_guard: Option<&V3ProviderTransportSendGuard>,
        cancellation: Option<V3ProviderCancellation>,
        compatibility_profile: Option<String>,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let response = self
            .send_http_headers(
                client,
                &request_id,
                &provider_id,
                url,
                auth,
                resolved_auth,
                auth_carrier,
                stream_intent,
                body,
                raw_body,
                provider_headers,
                deadline,
                sse_first_frame_timeout_ms,
                attempt_control,
                send_guard,
                cancellation.clone(),
                compatibility_profile.as_deref(),
            )
            .await?;
        let status = response.status().as_u16();
        let headers = collect_response_headers(response.headers());
        let response_content_type = content_type(response.headers());
        if status >= 400 {
            // `read_response_body_bytes` already carries the received status and
            // any read failure reason into its own typed error.
            let body = read_response_body_bytes(
                response,
                &request_id,
                &provider_id,
                cancellation.clone(),
                deadline,
            )
            .await?;
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id,
                    provider_id,
                    status,
                    headers,
                    body,
                    body_read_failure: None,
                }),
            });
        }

        if response_content_type
            .as_deref()
            .is_some_and(|value| value.starts_with("application/json"))
        {
            let body = read_response_body_bytes(
                response,
                &request_id,
                &provider_id,
                cancellation,
                deadline,
            )
            .await?;
            return Ok(V3ProviderResp14Raw::from_json(
                request_id,
                provider_id,
                status,
                headers,
                body,
            )
            .with_compatibility_profile(compatibility_profile)
            .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms));
        }

        if response_content_type
            .as_deref()
            .is_some_and(|value| value.starts_with("text/event-stream"))
        {
            if stream_intent == V3ResponsesStreamIntent::Json {
                return Box::pin(read_json_disguised_as_sse_or_stream(
                    response,
                    request_id,
                    provider_id,
                    status,
                    headers,
                    cancellation,
                    deadline,
                    compatibility_profile,
                    sse_first_frame_timeout_ms,
                ))
                .await;
            }
            let stream = validated_sse_stream(
                response.bytes_stream(),
                status,
                request_id.clone(),
                provider_id.clone(),
                cancellation,
            );
            return Ok(V3ProviderResp14Raw::from_sse(
                request_id,
                provider_id,
                status,
                headers,
                stream,
            )
            .with_compatibility_profile(compatibility_profile)
            .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms));
        }

        sniff_2xx_unknown_content_type_response(
            response,
            request_id,
            provider_id,
            status,
            headers,
            response_content_type,
            stream_intent,
            cancellation,
            deadline,
            compatibility_profile,
            sse_first_frame_timeout_ms,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_websocket_v2(
        &self,
        request_id: String,
        provider_id: String,
        _canonical_model_id: String,
        url: String,
        auth: V3ProviderAuthHandle,
        resolved_auth: Option<V3ResolvedProviderAuth>,
        stream_intent: V3ResponsesStreamIntent,
        event: Value,
        mut connection: OwnedMutexGuard<Option<ResponsesWebSocket>>,
        attempt_control: Option<&V3ProviderTransportAttemptControl>,
        send_guard: Option<&V3ProviderTransportSendGuard>,
        cancellation: Option<V3ProviderCancellation>,
        compatibility_profile: Option<String>,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        ensure_not_cancelled(&request_id, &provider_id, cancellation.as_ref())?;
        let resolved_auth = match resolved_auth {
            Some(resolved) => resolved,
            None => {
                resolve_provider_auth(
                    &request_id,
                    &provider_id,
                    &auth,
                    None,
                    cancellation.clone(),
                    None,
                )
                .await?
            }
        };
        let secret = resolved_auth.secret();
        if connection.is_none() {
            let mut handshake = url
                .clone()
                .into_client_request()
                .map_err(|error| websocket_transport_error(&request_id, &provider_id, error))?;
            let authorization = HeaderValue::from_str(&format!("Bearer {secret}"))
                .map_err(|error| websocket_transport_error(&request_id, &provider_id, error))?;
            handshake.headers_mut().insert(AUTHORIZATION, authorization);
            handshake.headers_mut().insert(
                OPENAI_BETA_HEADER,
                HeaderValue::from_static(RESPONSES_WEBSOCKETS_V2_BETA_HEADER_VALUE),
            );
            // Keep handshake state off the nested Server/Relay poll stack.
            let connect = Box::pin(async {
                if send_guard.is_some() {
                    start_provider_send(
                        &request_id,
                        &provider_id,
                        V3ProviderTransportSendGuardStage::WebSocketHandshake,
                        None,
                        send_guard,
                    )?;
                }
                connect_async(handshake).await.map_err(|error| {
                    websocket::websocket_upgrade_error(
                        &request_id,
                        &provider_id,
                        error,
                        send_guard.is_some(),
                    )
                })
            });
            let connected = match cancellation.clone() {
                Some(cancellation) => {
                    tokio::select! {
                        _ = cancellation.cancelled() => {
                            return Err(V3ProviderError::ClientDisconnect {
                                request_id: request_id.clone(), provider_id: provider_id.clone(),
                            });
                        }
                        connected = connect => connected,
                    }
                }
                None => connect.await,
            }?;
            *connection = Some(connected.0);
        }

        let socket = connection
            .as_mut()
            .expect("WebSocket connection initialized");
        let encoded = serde_json::to_string(&event)
            .map_err(|error| websocket_protocol_error(&request_id, &provider_id, error))?;
        let send = async {
            start_provider_send(
                &request_id,
                &provider_id,
                V3ProviderTransportSendGuardStage::WebSocketBusinessFrame,
                attempt_control,
                send_guard,
            )?;
            socket.send(Message::Text(encoded)).await.map_err(|error| {
                websocket::websocket_io_error(
                    &request_id,
                    &provider_id,
                    error,
                    send_guard.is_some(),
                )
            })
        };
        let sent = match cancellation.clone() {
            Some(cancellation) => {
                tokio::select! {
                    _ = cancellation.cancelled() => {
                        let _ = socket.close(None).await;
                        *connection = None;
                        return Err(V3ProviderError::ClientDisconnect {
                            request_id: request_id.clone(), provider_id: provider_id.clone(),
                        });
                    }
                    result = send => result,
                }
            }
            None => send.await,
        };
        if let Err(error) = sent {
            if send_guard.is_some() && !matches!(error, V3ProviderError::NotSent { .. }) {
                *connection = None;
            }
            return Err(error);
        }

        if stream_intent == V3ResponsesStreamIntent::Sse {
            return Ok(V3ProviderResp14Raw::from_sse(
                request_id.clone(),
                provider_id.clone(),
                200,
                vec![content_type_header("text/event-stream")],
                websocket::websocket_sse_stream(
                    connection,
                    request_id,
                    provider_id,
                    cancellation,
                    send_guard.is_some(),
                ),
            )
            .with_compatibility_profile(compatibility_profile));
        }

        let mut json_events = websocket::V3ResponsesWebSocketProtocolAggregate::default();
        loop {
            let next = match cancellation.clone() {
                Some(cancellation) => {
                    tokio::select! {
                        _ = cancellation.cancelled() => {
                            let _ = socket.close(None).await;
                            *connection = None;
                            return Err(V3ProviderError::ClientDisconnect { request_id, provider_id });
                        }
                        next = socket.next() => next,
                    }
                }
                None => socket.next().await,
            };
            let Some(message) = next else {
                *connection = None;
                return Err(websocket_protocol_error(
                    &request_id,
                    &provider_id,
                    "connection closed before terminal response event",
                ));
            };
            let message = match message {
                Ok(message) => message,
                Err(error) => {
                    *connection = None;
                    return Err(websocket::websocket_io_error(
                        &request_id,
                        &provider_id,
                        error,
                        send_guard.is_some(),
                    ));
                }
            };
            let bytes = match message {
                Message::Text(text) => text.as_bytes().to_vec(),
                Message::Binary(bytes) => bytes.to_vec(),
                Message::Ping(payload) => {
                    if let Err(error) = socket.send(Message::Pong(payload)).await {
                        *connection = None;
                        return Err(websocket::websocket_io_error(
                            &request_id,
                            &provider_id,
                            error,
                            send_guard.is_some(),
                        ));
                    }
                    continue;
                }
                Message::Pong(_) | Message::Frame(_) => continue,
                Message::Close(_) => {
                    *connection = None;
                    return Err(websocket_protocol_error(
                        &request_id,
                        &provider_id,
                        "connection closed before terminal response event",
                    ));
                }
            };
            let server_event: Value = match serde_json::from_slice(&bytes) {
                Ok(event) => event,
                Err(error) => {
                    *connection = None;
                    return Err(websocket_protocol_error(&request_id, &provider_id, error));
                }
            };
            let event_type = match server_event.get("type").and_then(Value::as_str) {
                Some(event_type) => event_type,
                None => {
                    *connection = None;
                    return Err(websocket_protocol_error(
                        &request_id,
                        &provider_id,
                        "server event is missing type",
                    ));
                }
            };

            if let Some(error) =
                websocket_server_event_error(event_type, &server_event, &request_id, &provider_id)
            {
                *connection = None;
                return Err(error);
            }

            if let Err(error) =
                json_events.record(event_type, &server_event, &request_id, &provider_id)
            {
                *connection = None;
                return Err(error);
            }
            if !matches!(event_type, "response.completed" | "response.incomplete") {
                continue;
            }

            let response = match server_event.get("response") {
                Some(response) => response,
                None => {
                    *connection = None;
                    return Err(websocket_protocol_error(
                        &request_id,
                        &provider_id,
                        format!("{event_type} is missing response"),
                    ));
                }
            };
            let response = json_events
                .apply_responses_websocket_protocol_events_to_terminal_response(
                    response,
                    &request_id,
                    &provider_id,
                )?;
            let body = match serde_json::to_vec(&response) {
                Ok(body) => body,
                Err(error) => {
                    *connection = None;
                    return Err(websocket_protocol_error(&request_id, &provider_id, error));
                }
            };
            return Ok(V3ProviderResp14Raw::from_json(
                request_id,
                provider_id,
                200,
                vec![content_type_header("application/json")],
                body,
            )
            .with_compatibility_profile(compatibility_profile));
        }
    }
}

fn content_type_header(value: &str) -> V3ProviderResponseHeader {
    V3ProviderResponseHeader {
        name: "content-type".to_string(),
        value: value.as_bytes().to_vec(),
    }
}
fn ensure_not_cancelled(
    request_id: &str,
    provider_id: &str,
    cancellation: Option<&V3ProviderCancellation>,
) -> Result<(), V3ProviderError> {
    if cancellation.is_some_and(V3ProviderCancellation::is_cancelled) {
        return Err(V3ProviderError::ClientDisconnect {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
        });
    }
    Ok(())
}
async fn read_response_body_bytes(
    response: reqwest::Response,
    request_id: &str,
    provider_id: &str,
    cancellation: Option<V3ProviderCancellation>,
    deadline: Option<Instant>,
) -> Result<Vec<u8>, V3ProviderError> {
    let status = response.status().as_u16();
    // The head survives a failed body read for every status, not only for error
    // statuses: the upstream really answered, and the head is that evidence.
    let headers = collect_response_headers(response.headers());
    let mut byte_stream = Box::pin(response.bytes_stream());
    let mut body = Vec::new();
    while let Some(chunk) = next_stream_chunk_with_budget(
        &mut byte_stream,
        request_id,
        provider_id,
        status,
        &headers,
        cancellation.as_ref(),
        deadline,
    )
    .await?
    {
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// One owner for the body-read failure shape: the crate-internal [`BodyReadFailure`]
/// becomes the public reason + origin record, then exactly one [`V3ProviderError`].
fn response_body_read_error(
    request_id: &str,
    provider_id: &str,
    status: u16,
    headers: Vec<V3ProviderResponseHeader>,
    failure: BodyReadFailure,
) -> V3ProviderError {
    let recorded = failure.record();
    if status >= 400 {
        V3ProviderError::HttpStatus {
            response: Box::new(V3ProviderHttpFailure {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                status,
                headers,
                body: Vec::new(),
                body_read_failure: Some(recorded.reason),
            }),
        }
    } else {
        V3ProviderError::ResponseBodyUnreadable {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            status,
            headers,
            reason: recorded.reason,
            origin: recorded.origin,
        }
    }
}

fn sse_first_frame_timeout_error(
    status: u16,
    request_id: &str,
    provider_id: &str,
    headers: &[V3ProviderResponseHeader],
    sse_first_frame_budget: Duration,
) -> V3ProviderError {
    response_body_read_error(
        request_id,
        provider_id,
        status,
        headers.to_vec(),
        BodyReadFailure::Timer(format!(
            "provider SSE stream did not produce a first frame within timeout ({}ms)",
            sse_first_frame_budget.as_millis()
        )),
    )
}

fn sse_first_frame_timeout_error_if_elapsed(
    elapsed: Duration,
    sse_first_frame_budget: Duration,
    status: u16,
    request_id: &str,
    provider_id: &str,
    headers: &[V3ProviderResponseHeader],
) -> Result<(), V3ProviderError> {
    if elapsed > sse_first_frame_budget {
        return Err(sse_first_frame_timeout_error(
            status,
            request_id,
            provider_id,
            headers,
            sse_first_frame_budget,
        ));
    }
    Ok(())
}

async fn next_stream_chunk_with_budget<S>(
    byte_stream: &mut Pin<Box<S>>,
    request_id: &str,
    provider_id: &str,
    status: u16,
    headers: &[V3ProviderResponseHeader],
    cancellation: Option<&V3ProviderCancellation>,
    deadline: Option<Instant>,
) -> Result<Option<Bytes>, V3ProviderError>
where
    S: Stream<Item = Result<Bytes, reqwest::Error>> + Send,
{
    let read = async {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(BodyReadFailure::timer());
        }
        let next = match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline.into(), byte_stream.next())
                .await
                .map_err(|_| BodyReadFailure::timer())?,
            None => byte_stream.next().await,
        };
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(BodyReadFailure::timer());
        }
        match next {
            Some(Ok(chunk)) => Ok(Some(chunk)),
            Some(Err(error)) => Err(BodyReadFailure::upstream(
                format_v3_provider_transport_error(&error),
            )),
            None => Ok(None),
        }
    };
    let chunk_result = match cancellation {
        Some(cancellation) => tokio::select! {
            _ = cancellation.cancelled() => {
                return Err(V3ProviderError::ClientDisconnect {
                    request_id: request_id.to_string(),
                    provider_id: provider_id.to_string(),
                });
            }
            result = read => result,
        },
        None => read.await,
    };
    chunk_result.map_err(|failure| {
        response_body_read_error(request_id, provider_id, status, headers.to_vec(), failure)
    })
}

/// Non-streaming JSON requests may receive a complete JSON document labeled
/// `Content-Type: text/event-stream` from compat gateways (e.g. xingchiapi).
/// Peek until the first non-whitespace byte: JSON objects/arrays (`{`/`[`)
/// resolve as a JSON body instead of feeding into the SSE decoder and falsely
/// failing as `provider_response_sse_empty`.
#[allow(clippy::too_many_arguments)]
async fn read_json_disguised_as_sse_or_stream(
    response: reqwest::Response,
    request_id: String,
    provider_id: String,
    status: u16,
    headers: Vec<V3ProviderResponseHeader>,
    cancellation: Option<V3ProviderCancellation>,
    deadline: Option<Instant>,
    compatibility_profile: Option<String>,
    sse_first_frame_timeout_ms: Option<u64>,
) -> Result<V3ProviderResp14Raw, V3ProviderError> {
    let sniff_started = Instant::now();
    let sse_first_frame_budget = Duration::from_millis(
        sse_first_frame_timeout_ms
            .unwrap_or_else(routecodex_v3_config::default_provider_sse_first_frame_timeout_ms),
    );
    let sse_first_frame_deadline = sniff_started + sse_first_frame_budget;
    // Always bound the initial SSE/disguised-JSON prefix peek by `sse_first_frame_deadline`
    // so an upstream sending `200 text/event-stream` and stalling with zero bytes never
    // exceeds the declared `sse_first_frame_timeout_ms` budget (remote max 120s).
    // Once `{`/`[` arrives within `sse_first_frame_deadline`, the remainder of the JSON
    // document continues under `deadline` (`request_timeout_ms`).
    let sse_prefix_limit = routecodex_v3_sse::SseTransportLimits::default().max_buffer_bytes;
    let sniff_deadline = Some(sse_first_frame_deadline);
    let mut byte_stream = Box::pin(response.bytes_stream());
    let mut prefetched = Vec::<Bytes>::new();
    let mut prefetched_prefix_bytes = 0usize;
    let mut first_non_ws: Option<u8> = None;

    loop {
        let chunk = match next_stream_chunk_with_budget(
            &mut byte_stream,
            &request_id,
            &provider_id,
            status,
            &headers,
            cancellation.as_ref(),
            sniff_deadline,
        )
        .await
        {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            // This loop runs under the SSE first-frame budget, so a timer expiry
            // here is that budget, not an upstream read interruption.
            Err(V3ProviderError::ResponseBodyUnreadable {
                origin: V3ProviderBodyReadFailureOrigin::TimerElapsed,
                ..
            }) => {
                return Err(sse_first_frame_timeout_error(
                    status,
                    &request_id,
                    &provider_id,
                    &headers,
                    sse_first_frame_budget,
                ));
            }
            Err(err) => return Err(err),
        };
        if !chunk.is_empty() {
            if let Some(pos) = chunk.iter().position(|byte| !byte.is_ascii_whitespace()) {
                if prefetched_prefix_bytes.saturating_add(pos) > sse_prefix_limit {
                    return Err(response_body_read_error(
                        &request_id,
                        &provider_id,
                        status,
                        headers,
                        BodyReadFailure::upstream(sse_prefix_over_limit(sse_prefix_limit)),
                    ));
                }
                first_non_ws = Some(chunk[pos]);
                prefetched.push(chunk);
                break;
            }
            prefetched_prefix_bytes = prefetched_prefix_bytes.saturating_add(chunk.len());
            if prefetched_prefix_bytes > sse_prefix_limit {
                return Err(response_body_read_error(
                    &request_id,
                    &provider_id,
                    status,
                    headers,
                    BodyReadFailure::upstream(sse_prefix_over_limit(sse_prefix_limit)),
                ));
            }
        }
        prefetched.push(chunk);
    }

    let elapsed = sniff_started.elapsed();
    sse_first_frame_timeout_error_if_elapsed(
        elapsed,
        sse_first_frame_budget,
        status,
        &request_id,
        &provider_id,
        &headers,
    )?;

    if matches!(first_non_ws, Some(b'{') | Some(b'[')) {
        if let Some(deadline) = deadline {
            if Instant::now() >= deadline {
                return Err(response_body_read_error(
                    &request_id,
                    &provider_id,
                    status,
                    headers,
                    BodyReadFailure::timer(),
                ));
            }
        }
        let mut body = Vec::new();
        for chunk in prefetched {
            body.extend_from_slice(&chunk);
        }
        while let Some(chunk) = next_stream_chunk_with_budget(
            &mut byte_stream,
            &request_id,
            &provider_id,
            status,
            &headers,
            cancellation.as_ref(),
            deadline,
        )
        .await?
        {
            body.extend_from_slice(&chunk);
        }
        return Ok(
            V3ProviderResp14Raw::from_json(request_id, provider_id, status, headers, body)
                .with_compatibility_profile(compatibility_profile)
                .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms),
        );
    }

    let elapsed_ms = elapsed.as_millis().min(u64::MAX as u128) as u64;
    let replayed = stream::iter(prefetched.into_iter().map(Ok)).chain(byte_stream);
    let stream = validated_sse_stream(
        replayed,
        status,
        request_id.clone(),
        provider_id.clone(),
        cancellation,
    );
    Ok(
        V3ProviderResp14Raw::from_sse(request_id, provider_id, status, headers, stream)
            .with_compatibility_profile(compatibility_profile)
            .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms)
            .with_sse_first_frame_elapsed_ms(elapsed_ms),
    )
}

#[allow(clippy::too_many_arguments)]
async fn sniff_2xx_unknown_content_type_response(
    response: reqwest::Response,
    request_id: String,
    provider_id: String,
    status: u16,
    headers: Vec<V3ProviderResponseHeader>,
    response_content_type: Option<String>,
    stream_intent: V3ResponsesStreamIntent,
    cancellation: Option<V3ProviderCancellation>,
    deadline: Option<Instant>,
    compatibility_profile: Option<String>,
    sse_first_frame_timeout_ms: Option<u64>,
) -> Result<V3ProviderResp14Raw, V3ProviderError> {
    let sniff_started = Instant::now();
    let sse_first_frame_budget = Duration::from_millis(
        sse_first_frame_timeout_ms
            .unwrap_or_else(routecodex_v3_config::default_provider_sse_first_frame_timeout_ms),
    );
    let sse_prefix_limit = routecodex_v3_sse::SseTransportLimits::default().max_buffer_bytes;
    let sniff_deadline = match deadline {
        Some(req_deadline) => Some(req_deadline.min(sniff_started + sse_first_frame_budget)),
        None => Some(sniff_started + sse_first_frame_budget),
    };
    let mut byte_stream = Box::pin(response.bytes_stream());
    let mut prefetched = Vec::<Bytes>::new();
    let mut prefetched_bytes = 0usize;
    let mut trimmed_prefix = Vec::<u8>::new();

    while let Some(chunk) = next_stream_chunk_with_budget(
        &mut byte_stream,
        &request_id,
        &provider_id,
        status,
        &headers,
        cancellation.as_ref(),
        sniff_deadline,
    )
    .await?
    {
        if !chunk.is_empty() {
            prefetched_bytes = prefetched_bytes.saturating_add(chunk.len());
            if trimmed_prefix.is_empty() {
                if let Some(pos) = chunk.iter().position(|byte| !byte.is_ascii_whitespace()) {
                    trimmed_prefix.extend_from_slice(&chunk[pos..]);
                }
            } else {
                trimmed_prefix.extend_from_slice(&chunk);
            }
            prefetched.push(chunk);
            if trimmed_prefix.len() >= 6 || prefetched_bytes > sse_prefix_limit {
                break;
            }
        }
    }

    let is_json = matches!(trimmed_prefix.first(), Some(b'{') | Some(b'['));
    if is_json {
        let mut body = Vec::new();
        for chunk in prefetched {
            body.extend_from_slice(&chunk);
        }
        while let Some(chunk) = next_stream_chunk_with_budget(
            &mut byte_stream,
            &request_id,
            &provider_id,
            status,
            &headers,
            cancellation.as_ref(),
            deadline,
        )
        .await?
        {
            body.extend_from_slice(&chunk);
        }
        return Ok(
            V3ProviderResp14Raw::from_json(request_id, provider_id, status, headers, body)
                .with_compatibility_profile(compatibility_profile)
                .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms),
        );
    }

    let is_sse = trimmed_prefix.starts_with(b"data:")
        || trimmed_prefix.starts_with(b"event:")
        || trimmed_prefix.starts_with(b"id:")
        || trimmed_prefix.starts_with(b"retry:")
        || trimmed_prefix.starts_with(b":");
    if is_sse {
        let elapsed_ms = sniff_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let replayed = stream::iter(prefetched.into_iter().map(Ok)).chain(byte_stream);
        let stream = validated_sse_stream(
            replayed,
            status,
            request_id.clone(),
            provider_id.clone(),
            cancellation,
        );
        return Ok(
            V3ProviderResp14Raw::from_sse(request_id, provider_id, status, headers, stream)
                .with_compatibility_profile(compatibility_profile)
                .with_sse_first_frame_timeout_ms(sse_first_frame_timeout_ms)
                .with_sse_first_frame_elapsed_ms(elapsed_ms),
        );
    }

    Err(V3ProviderError::UnexpectedContentType {
        request_id,
        provider_id,
        expected: match stream_intent {
            V3ResponsesStreamIntent::Json => "JSON",
            V3ResponsesStreamIntent::Sse => "SSE",
        },
        content_type: response_content_type,
        status,
        headers,
    })
}
/// 上游模型发现（WebUI onboarding）使用的合成 request id；只出现在错误变体里。
pub(crate) const DISCOVERY_REQUEST_ID: &str = "admin-discover";
const DISCOVERY_TIMEOUT_SECS: u64 = 15;

fn shared_discovery_http_client() -> &'static reqwest::Client {
    static DISCOVERY_CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    DISCOVERY_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .pool_idle_timeout(Duration::from_secs(V3_PROVIDER_HTTP_POOL_IDLE_TIMEOUT_SECS))
            .tcp_keepalive(Duration::from_secs(V3_PROVIDER_HTTP_TCP_KEEPALIVE_SECS))
            .tcp_keepalive_interval(Duration::from_secs(
                V3_PROVIDER_HTTP_TCP_KEEPALIVE_INTERVAL_SECS,
            ))
            .tcp_keepalive_retries(V3_PROVIDER_HTTP_TCP_KEEPALIVE_RETRIES)
            .build()
            .expect("valid V3 model discovery HTTP client configuration")
    })
}

pub async fn discover_v3_provider_model_entries(
    provider_id: &str,
    provider_type: &str,
    base_url: &str,
    auth: &V3ProviderAuthHandle,
) -> Result<Vec<V3DiscoveredModel>, V3ProviderError> {
    let url = discovery_models_url(provider_id, provider_type, base_url)?;
    let discovery_deadline = Instant::now() + Duration::from_secs(DISCOVERY_TIMEOUT_SECS);
    let discovery_budget = Some(Duration::from_secs(DISCOVERY_TIMEOUT_SECS));
    let secret = resolve_secret(
        DISCOVERY_REQUEST_ID,
        provider_id,
        auth,
        discovery_budget,
        None,
    )
    .await?;
    let remaining = remaining_timeout(discovery_deadline, DISCOVERY_REQUEST_ID, provider_id)?;
    let mut request = shared_discovery_http_client()
        .get(&url)
        .timeout(remaining)
        .header(reqwest::header::ACCEPT, "application/json");
    request = match provider_type {
        "anthropic" => request
            .header("x-api-key", secret.as_str())
            .header("anthropic-version", "2023-06-01"),
        "gemini" => request.header("x-goog-api-key", secret.as_str()),
        _ => request.bearer_auth(secret.as_str()),
    };
    let response = request
        .send()
        .await
        .map_err(|error| V3ProviderError::Transport {
            request_id: DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: format!("model discovery GET {url} failed: {error}"),
        })?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        // provider 错误 body 可能回显凭据，因此只暴露 status，不暴露 body。
        return Err(V3ProviderError::Transport {
            request_id: DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: format!("model discovery GET {url} returned HTTP {status}"),
        });
    }
    let body = response
        .bytes()
        .await
        .map_err(|error| V3ProviderError::ResponseBody {
            request_id: DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: format!("model discovery GET {url} body read failed: {error}"),
        })?;
    let decoded: serde_json::Value =
        serde_json::from_slice(&body).map_err(|error| V3ProviderError::ResponseBody {
            request_id: DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: format!("model discovery GET {url} body is not JSON: {error}"),
        })?;
    let models = extract_discovered_models(provider_id, provider_type, &url, &decoded)?;
    if models.is_empty() {
        return Err(V3ProviderError::ResponseBody {
            request_id: DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: format!("model discovery GET {url} returned an empty model list"),
        });
    }
    Ok(models)
}

/// 兼容视图：只保留模型名（onboarding wizard 与 provider health test 依赖的既有形状）。
pub async fn discover_v3_provider_models(
    provider_id: &str,
    provider_type: &str,
    base_url: &str,
    auth: &V3ProviderAuthHandle,
) -> Result<Vec<String>, V3ProviderError> {
    Ok(
        discover_v3_provider_model_entries(provider_id, provider_type, base_url, auth)
            .await?
            .into_iter()
            .map(|entry| entry.name)
            .collect(),
    )
}
