//! db1f482 regression on the OpenAI Chat relay boundary: a truncated provider
//! HTTP 200 SSE body is a typed provider transport failure. The failure stays
//! request-local: it switches to an eligible successor when present, stores no
//! cross-request failure counter/cooldown, and leaves every provider identity
//! routable for later requests, including when the failed identity is the
//! request's last eligible candidate.

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderAvailabilityReader, V3ProviderError, V3ProviderResp14Raw,
    V3ProviderResponseHeader, V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_runtime::{
    execute_v3_openai_chat_relay_runtime_with_provider_health, V3OpenAiChatRelayClientBody,
    V3OpenAiChatRelayRuntimeInput, V3ResponsesRelayProviderHealthHandle,
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

const TRUNCATED_PARTIAL: &[u8] = b"data: {\"id\":\"chatcmpl_truncated\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"chat-wire-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n";
const HEALTHY_TERMINAL: &[u8] = b"data: {\"id\":\"chatcmpl_healthy\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"chat-wire-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"healthy\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn manifest(
    scope: &str,
    with_secondary: bool,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let secondary = if with_secondary {
        format!(
            r#"
[providers.{scope}_secondary]
type = "openai_chat"
base_url = "http://{scope}-secondary.invalid/v1"
default_model = "chat-wire-model"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "CONTROLLED_SECONDARY_KEY" }}] }}
[providers.{scope}_secondary.models.chat-wire-model]
wire_name = "chat-wire-model"
supports_streaming = true
capabilities = ["text", "tools", "web_search"]
"#
        )
    } else {
        String::new()
    };
    let secondary_target = if with_secondary {
        format!(
            r#", {{ kind = "provider_model", provider = "{scope}_secondary", model = "chat-wire-model", key = "key1", priority = 1 }}"#
        )
    } else {
        String::new()
    };
    let source = format!(
        r#"
version = 3
[servers.{scope}]
bind = "127.0.0.1"
port = 1
routing_group = "{scope}"
endpoints = ["openai_chat"]
[servers.{scope}.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {{}}
[providers.{scope}]
type = "openai_chat"
base_url = "http://{scope}.invalid/v1"
default_model = "chat-wire-model"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "CONTROLLED_KEY" }}] }}
[providers.{scope}.models.chat-wire-model]
wire_name = "chat-wire-model"
supports_streaming = true
capabilities = ["text", "tools", "web_search"]
{secondary}
[route_groups.{scope}.pools.chat_client]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "openai_chat", models = ["chat-client-alias"] }}
targets = [{{ kind = "provider_model", provider = "{scope}", model = "chat-wire-model", key = "key1", priority = 10 }}{secondary_target}]
[route_groups.{scope}.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "{scope}", model = "chat-wire-model", key = "key1", priority = 10 }}{secondary_target}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

struct TruncatedSseTransport {
    turn: AtomicUsize,
}

#[async_trait]
impl ResponsesTransport for TruncatedSseTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let _ = self.turn.fetch_add(1, Ordering::SeqCst);
        // HTTP 200 head, one partial business delta, then the body ends before
        // any protocol terminal: a typed provider transport truncation.
        let stream = futures_util::stream::iter([Ok::<Bytes, V3ProviderError>(
            Bytes::from_static(TRUNCATED_PARTIAL),
        )]);
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream),
        ))
    }
}

struct TruncatedThenHealthyTransport {
    truncated_provider: String,
    turn: AtomicUsize,
}

#[async_trait]
impl ResponsesTransport for TruncatedThenHealthyTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let _ = self.turn.fetch_add(1, Ordering::SeqCst);
        let truncated = request.provider_id() == self.truncated_provider;
        let body = if truncated {
            TRUNCATED_PARTIAL
        } else {
            HEALTHY_TERMINAL
        };
        let stream =
            futures_util::stream::iter([Ok::<Bytes, V3ProviderError>(Bytes::from_static(body))]);
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream),
        ))
    }
}

async fn run<T: ResponsesTransport + Sync>(
    scope: &str,
    with_secondary: bool,
    transport: &T,
) -> (
    routecodex_v3_runtime::V3OpenAiChatRelayRuntimeOutput,
    V3ResponsesRelayProviderHealthHandle,
) {
    let manifest = manifest(scope, with_secondary);
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let output = execute_v3_openai_chat_relay_runtime_with_provider_health(
        &manifest,
        V3OpenAiChatRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                scope,
            )
            .expect("test provider failure session scope"),
            request_id: format!("req-{scope}"),
            payload: json!({
                "model":"chat-client-alias",
                "messages":[{"role":"user","content":"truncated stream"}],
                "stream":true
            }),
        },
        transport,
        provider_health.runtime_health(),
    )
    .await
    .unwrap_or_else(|error| {
        panic!("truncated provider attempt must stay request-local: {error:?}")
    });
    (output, provider_health)
}

async fn drain(output: &mut routecodex_v3_runtime::V3OpenAiChatRelayRuntimeOutput) -> String {
    match &mut output.client_body {
        V3OpenAiChatRelayClientBody::Sse(stream) => stream
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .map(|frame| String::from_utf8(frame.to_vec()))
            .collect::<Result<String, _>>()
            .expect("client SSE frames must be valid UTF-8"),
        V3OpenAiChatRelayClientBody::Json(value) => value.to_string(),
    }
}

struct InterruptedThenHealthyTransport;

#[async_trait]
impl ResponsesTransport for InterruptedThenHealthyTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        use routecodex_v3_provider_responses::{
            build_v3_transport_13_responses_http_request_from_parts, ReqwestResponsesTransport,
            V3ProviderAuthHandle, V3ProviderAuthSecretHandle, V3ResponsesStreamIntent,
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        if request.provider_id().ends_with("_secondary") {
            return TruncatedThenHealthyTransport {
                truncated_provider: "chat_chunk_interruption".into(),
                turn: AtomicUsize::new(0),
            }
            .send(request)
            .await;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local = build_v3_transport_13_responses_http_request_from_parts(
            request.request_id(),
            request.provider_id(),
            format!(
                "http://{}/v1/chat/completions",
                listener.local_addr().unwrap()
            ),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("fixture".into()),
            },
            V3ResponsesStreamIntent::Sse,
            json!({"stream":true}),
        )?;
        let server = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.read_exact(&mut [0; 4]).await.unwrap();
            // One complete comment chunk, then EOF instead of the zero chunk.
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\ne\r\n: keep-alive\n\n\r\n").await.unwrap();
            socket.shutdown().await.unwrap();
        };
        let transport = ReqwestResponsesTransport::default();
        let (response, ()) = tokio::join!(transport.send(local), server);
        response
    }
}

#[tokio::test]
async fn interrupted_chunked_sse_counts_once_before_switch() {
    let scope = "chat_chunk_interruption";
    let transport = InterruptedThenHealthyTransport;
    let (mut output, _) = run(scope, true, &transport).await;
    let body = drain(&mut output).await;
    assert_eq!(output.status, 200);
    assert!(body.contains("healthy"), "{body}");
    let events = &output
        .observability
        .as_ref()
        .unwrap()
        .provider_failure_events;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].external_error_kind.as_deref(), Some("transport"));
    assert_eq!(
        events[0].external_error_code.as_deref(),
        Some("TRANSPORT_ERROR")
    );
    assert_eq!(events[0].failure_count, 0, "{events:?}");
    assert_eq!(events[0].health_state, "healthy", "{events:?}");
    assert_eq!(events[0].cooldown_until_ms, None);
}

#[tokio::test]
async fn openai_chat_truncated_200_keeps_last_candidate_health_neutral() {
    let scope = "openai_chat_truncated_last";
    let transport = TruncatedSseTransport {
        turn: AtomicUsize::new(0),
    };
    let (mut output, provider_health) = run(scope, false, &transport).await;
    let body = drain(&mut output).await;
    let attempts = output.provider_failure_attempts.clone();

    let now = u64::MAX;
    let exact =
        provider_health
            .store()
            .availability(scope, Some("key1"), Some("chat-wire-model"), now);
    assert!(
        exact.available,
        "a truncated HTTP 200 SSE body must stay health-neutral without an alternative: attempts={attempts:?} body={body}"
    );
    assert!(
        provider_health
            .store()
            .availability(scope, Some("key1"), Some("other-model"), now)
            .available,
        "another model under the same provider and key must stay routable"
    );
    assert!(
        provider_health
            .store()
            .availability(scope, Some("other-key"), Some("chat-wire-model"), now)
            .available,
        "another key under the same provider and model must stay routable"
    );
}

#[tokio::test]
async fn openai_chat_truncated_200_switches_without_cooling_other_identities() {
    let scope = "openai_chat_truncated_switch";
    let transport = TruncatedThenHealthyTransport {
        truncated_provider: scope.to_string(),
        turn: AtomicUsize::new(0),
    };
    let (mut output, provider_health) = run(scope, true, &transport).await;
    let body = drain(&mut output).await;

    assert_eq!(output.status, 200, "healthy secondary must project: {body}");
    assert!(
        output.node_trace.contains(&"V3TargetLocalReselected"),
        "truncated primary must reselect: {:?}",
        output.node_trace
    );

    let failure = output
        .observability
        .as_ref()
        .and_then(|observability| observability.provider_failure_events.first())
        .expect("the truncated primary attempt must publish its failure event");
    // Truncated HTTP 200 SSE transport failures stay health-neutral on the compat error path.
    // Its health effect stays bound to the exact failed identity; untried keys,
    // models, and providers stay routable.
    assert_eq!(
        failure.health_state, "request_local_provider_compat",
        "a truncated HTTP 200 SSE body must stay health-neutral"
    );
    assert_eq!(
        failure.failure_count, 0,
        "a truncated HTTP 200 SSE body must not increment failure streak"
    );
    assert_eq!(
        failure.cooldown_until_ms, None,
        "a truncated HTTP 200 SSE body must not immediately cool the failed primary"
    );
    let now = u64::MAX;
    assert!(
        provider_health
            .store()
            .availability(scope, Some("key1"), Some("chat-wire-model"), now)
            .available,
        "the exact failed identity must stay routable during pre-cool observation"
    );
    assert!(
        provider_health
            .store()
            .availability(scope, Some("key1"), Some("other-model"), now)
            .available,
        "another model under the same provider and key must stay routable"
    );
    assert!(
        provider_health
            .store()
            .availability(scope, Some("other-key"), Some("chat-wire-model"), now)
            .available,
        "another key under the same provider and model must stay routable"
    );
    assert!(
        provider_health
            .store()
            .availability(
                &format!("{scope}_secondary"),
                Some("key1"),
                Some("chat-wire-model"),
                now
            )
            .available,
        "the untried secondary provider must stay routable"
    );
}
