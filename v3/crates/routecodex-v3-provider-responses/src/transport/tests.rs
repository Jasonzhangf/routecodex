use super::*;

fn p5_ws3_oauth_auth(dir: &tempfile::TempDir, endpoint: String) -> V3ProviderAuthHandle {
    use routecodex_v3_oauth::{V3OAuthDeclaration, V3OAuthSource, V3OAuthStore};
    let path = dir.path().join("auth.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "tokens": {"access_token":"ws3-original", "refresh_token":"ws3-refresh",
                "expires_at":4_000_000_000_i64}
        }))
        .unwrap(),
    )
    .unwrap();
    V3ProviderAuthHandle {
        alias: "oauth".into(),
        secret: V3ProviderAuthSecretHandle::OAuth(V3OAuthDeclaration {
            oauth_source: V3OAuthSource::CodexAuthJson {
                path: path.display().to_string(),
            },
            refresh_endpoint: endpoint,
            client_id: "ws3-client".into(),
            refresh_before_seconds: 300,
            oauth_store: V3OAuthStore::Memory,
        }),
    }
}

fn p5_ws3_request(auth: V3ProviderAuthHandle, url: &str) -> V3Transport13ResponsesRequest {
    build_v3_transport_13_responses_http_request_from_parts(
        "ws3-request",
        "ws3-provider",
        url,
        auth,
        V3ResponsesStreamIntent::Json,
        json!({"model":"ws3", "input":[{"role":"user","content":"preserve me"}]}),
    )
    .unwrap()
}

#[derive(Default)]
struct P5Ws3RefreshClient(std::sync::atomic::AtomicUsize);

impl routecodex_v3_oauth::V3OAuthRefreshClient for P5Ws3RefreshClient {
    async fn refresh(
        &self,
        _endpoint: &str,
        body: &Value,
    ) -> Result<(u16, Vec<u8>), routecodex_v3_oauth::V3OAuthError> {
        assert_eq!(body["refresh_token"], "ws3-refresh");
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok((
            200,
            br#"{"access_token":"ws3-rotated","refresh_token":"ws3-next"}"#.to_vec(),
        ))
    }
}

#[tokio::test]
async fn p5_ws3_oauth_generation_propagates_and_401_delegates_refresh_for_replay() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let auth = p5_ws3_oauth_auth(&dir, "https://token.example/refresh".into());
    let request = p5_ws3_request(auth, "http://127.0.0.1:1/responses");
    let original = request
        .resolve_auth(Some(Duration::from_secs(5)))
        .await
        .unwrap();
    assert!(original.is_oauth);
    assert!(original.oauth_generation.is_some());
    assert_eq!(original.secret(), "ws3-original");
    assert!(!format!("{original:?}").contains("ws3-original"));
    let client = P5Ws3RefreshClient::default();
    assert!(request
        .refresh_oauth_with_client(403, &original, None, &client)
        .await
        .unwrap()
        .is_none());
    assert_eq!(client.0.load(Ordering::SeqCst), 0);
    let refreshed = request
        .refresh_oauth_with_client(401, &original, Some(Duration::from_secs(5)), &client)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(original.oauth_generation, refreshed.oauth_generation);
    assert_eq!(refreshed.secret(), "ws3-rotated");
    let late = request
        .refresh_oauth_with_client(401, &original, None, &client)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(late.oauth_generation, refreshed.oauth_generation);
    assert_eq!(client.0.load(Ordering::SeqCst), 1);
    let body = request.body().clone();
    let request = request.with_resolved_auth(refreshed);
    assert_eq!(request.body(), &body);
    // Build real reqwest authorization from the exact credential transport uses.
    let wire = reqwest::Client::new()
        .post(request.url())
        .bearer_auth(request.resolved_auth.as_ref().unwrap().secret())
        .json(request.body())
        .build()
        .unwrap();
    assert_eq!(
        wire.headers()[reqwest::header::AUTHORIZATION],
        "Bearer ws3-rotated"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(wire.body().unwrap().as_bytes().unwrap()).unwrap(),
        body
    );
}

#[tokio::test]
async fn p5_ws3_api_key_401_and_403_are_not_oauth_recovery() {
    let request = p5_ws3_request(
        V3ProviderAuthHandle {
            alias: "key".into(),
            secret: V3ProviderAuthSecretHandle::ApiKey("ws3-api-key".into()),
        },
        "http://127.0.0.1:1/responses",
    );
    let resolved = request.resolve_auth(None).await.unwrap();
    assert!(!resolved.is_oauth);
    assert!(resolved.oauth_generation.is_none());
    for status in [401, 403] {
        assert!(request
            .refresh_oauth_after_unauthorized(status, &resolved, None)
            .await
            .unwrap()
            .is_none());
    }
}

struct P5Ws3PendingRefreshClient;

impl routecodex_v3_oauth::V3OAuthRefreshClient for P5Ws3PendingRefreshClient {
    async fn refresh(
        &self,
        _endpoint: &str,
        _body: &Value,
    ) -> Result<(u16, Vec<u8>), routecodex_v3_oauth::V3OAuthError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn p5_ws3_refresh_preserves_budget_cancellation_and_typed_failure() {
    let dir = tempfile::tempdir().unwrap();
    let request = p5_ws3_request(
        p5_ws3_oauth_auth(&dir, "https://token.example/refresh".into()),
        "http://127.0.0.1:1/responses",
    );
    let original = request.resolve_auth(None).await.unwrap();
    let error = request
        .refresh_oauth_with_client(
            401,
            &original,
            Some(Duration::from_millis(10)),
            &P5Ws3PendingRefreshClient,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        V3ProviderError::OAuthCredential {
            reason: routecodex_v3_oauth::V3OAuthError::RefreshTransport,
            ..
        }
    ));
    let cancellation = V3ProviderCancellation::new();
    cancellation.cancel();
    let request = request.with_cancellation(cancellation);
    let error = request
        .refresh_oauth_with_client(401, &original, None, &P5Ws3PendingRefreshClient)
        .await
        .unwrap_err();
    assert!(matches!(error, V3ProviderError::ClientDisconnect { .. }));
}

#[test]
fn provider_default_http_read_timeout_matches_fifteen_minute_local_budget() {
    assert_eq!(
        super::V3_PROVIDER_HTTP_READ_TIMEOUT_SECS,
        900,
        "the provider client read timeout must not truncate a configured 15-minute local cold start"
    );
}
use crate::wire::{
    build_v3_provider_12_responses_compact_wire_payload,
    build_v3_provider_12_responses_wire_payload, V3ProviderAuthHandle, V3ProviderAuthSecretHandle,
    V3ResponsesProviderTarget,
};
use routecodex_v3_config::V3ResponsesTransportKind;
use serde_json::json;

fn responses_http_target() -> V3ResponsesProviderTarget {
    V3ResponsesProviderTarget {
        provider_id: "orangeai".into(),
        provider_type: "responses".into(),
        interface_id: "default".into(),
        base_url: "https://api2.orangeai.cc/v1".into(),
        canonical_model_id: "glm-5.2".into(),
        wire_model: "glm-5.2".into(),
        compatibility_profile: None,
        headers: Default::default(),
        auth: V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::Environment("ORANGEAI_KEY".into()),
        },
        responses_transport: V3ResponsesTransportKind::Http,
        websocket_v2_url: None,
        provider_request_cleanup: Default::default(),
        request_timeout_ms: 300_000,
        sse_first_frame_timeout_ms: None,
        initial_concurrency_budget: 8,
        concurrency_acquire_timeout_ms: 60_000,
    }
}

#[tokio::test]
async fn rejected_send_guard_never_connects_to_the_provider() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut target = responses_http_target();
    target.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    target.auth.secret = V3ProviderAuthSecretHandle::ApiKey("controlled-key".into());
    let request = build_v3_transport_13_responses_request_from_wire_parts(
        "guard-test".into(),
        target,
        V3ResponsesStreamIntent::Json,
        crate::V3ResponsesRequestEndpoint::Responses,
        json!({"model":"glm-5.2","input":"test"}),
    )
    .unwrap()
    .with_send_guard(V3ProviderTransportSendGuard::new(|stage| {
        assert_eq!(stage, V3ProviderTransportSendGuardStage::HttpRequest);
        Err(
            crate::transport_handoff::V3ProviderTransportSendGuardError {
                reason: "test selection no longer current".into(),
            },
        )
    }));
    let transport = ProviderResponsesTransport::default();
    let result = tokio::time::timeout(Duration::from_secs(2), transport.send(request))
        .await
        .expect("rejected guard must return immediately");
    assert!(matches!(result, Err(V3ProviderError::NotSent { .. })));
    assert!(
        tokio::time::timeout(Duration::from_millis(80), listener.accept())
            .await
            .is_err()
    );
}

#[test]
fn wire_parts_transport_uses_the_supplied_body_and_typed_endpoint() {
    let mut target = responses_http_target();
    target.base_url = "http://127.0.0.1:1/v1".into();
    target
        .headers
        .insert("x-test-owner".into(), "transport".into());
    let body = json!({"model":"glm-5.2","input":"from-sdk","opaque":[null,{"keep":true}]});
    let request = build_v3_transport_13_responses_request_from_wire_parts(
        "req-sdk-transport".into(),
        target,
        V3ResponsesStreamIntent::Json,
        crate::V3ResponsesRequestEndpoint::Compact,
        body.clone(),
    )
    .unwrap();
    assert_eq!(request.body(), &body);
    assert_eq!(request.url(), "http://127.0.0.1:1/v1/responses/compact");
    assert!(request
        .provider_headers()
        .iter()
        .any(|header| header.name() == "x-test-owner" && header.value() == "transport"));
}

#[test]
fn compact_wire_uses_the_native_http_endpoint() {
    let wire = build_v3_provider_12_responses_compact_wire_payload(
        "req-compact",
        responses_http_target(),
        json!({"model":"glm-5.2","input":[{"role":"user","content":"history"}]}),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap();
    assert_eq!(
        request.url(),
        "https://api2.orangeai.cc/v1/responses/compact"
    );
}

#[test]
fn compact_wire_rejects_websocket_transport() {
    let mut target = responses_http_target();
    target.responses_transport = V3ResponsesTransportKind::WebsocketV2;
    target.websocket_v2_url = Some("wss://provider.invalid/v1/responses".to_string());
    let wire = build_v3_provider_12_responses_compact_wire_payload(
        "req-compact-websocket",
        target,
        json!({"model":"glm-5.2","input":[{"role":"user","content":"history"}]}),
    )
    .unwrap();
    let error = build_v3_transport_13_responses_request_from_v3_provider_12(wire)
        .expect_err("native compact must not use Responses WebSocket transport");
    assert!(error
        .to_string()
        .contains("responses compact requires HTTP transport"));
}

fn additional_tool_fixture() -> Value {
    json!({
        "type":"function",
        "name":"request_user_input",
        "description":"Request structured input from the user when the tool contract requires it.",
        "parameters":{
            "type":"object",
            "properties":{
                "questions":{"type":"array"}
            },
            "required":["questions"]
        }
    })
}

#[test]
fn configured_provider_headers_projection_redacts_values() {
    let request = build_v3_transport_13_responses_http_request_with_provider_headers_from_parts(
        "req-provider-projection-verbatim",
        "provider-projection",
        "https://provider.example/v1/responses",
        V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::ApiKey("secret-value".into()),
        },
        V3ResponsesStreamIntent::Sse,
        json!({"model":"deepseek-v4-flash","input":"original"}),
        vec![V3ProviderRequestHeader::new("x-api-key", "secret-value")],
    )
    .unwrap();
    let projection = request.provider_request_projection();
    assert_eq!(projection["headers"]["x-api-key"], "[REDACTED]");
    assert!(!projection.to_string().contains("secret-value"));
    assert_eq!(projection["body"]["input"], "original");
}

#[test]
fn configured_provider_headers_debug_redacts_value() {
    let header = V3ProviderRequestHeader::new("x-opencode-session", "session-secret");
    let debug = format!("{header:?}");

    assert!(debug.contains("x-opencode-session"));
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("session-secret"));
}

#[tokio::test]
async fn configured_provider_headers_reach_wire_with_single_bearer_and_unchanged_body() {
    assert_configured_auth_wire(None).await;
}

#[tokio::test]
async fn gemini_auth_kind_selects_api_key_or_existing_bearer_on_wire() {
    assert_configured_auth_wire(Some(routecodex_v3_config::V3ProviderAuthType::ApiKey)).await;
    assert_configured_auth_wire(Some(routecodex_v3_config::V3ProviderAuthType::OAuth)).await;
}

async fn assert_configured_auth_wire(auth_kind: Option<routecodex_v3_config::V3ProviderAuthType>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        let body_start = loop {
            let read = stream.read(&mut chunk).await.unwrap();
            assert_ne!(read, 0, "client closed before the request was complete");
            request.extend_from_slice(&chunk[..read]);
            if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let head = String::from_utf8_lossy(&request[..body_start]).to_ascii_lowercase();
        let content_length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .expect("request content-length")
            .trim()
            .parse::<usize>()
            .unwrap();
        while request.len() - body_start < content_length {
            let read = stream.read(&mut chunk).await.unwrap();
            assert_ne!(
                read, 0,
                "client closed before the request body was complete"
            );
            request.extend_from_slice(&chunk[..read]);
        }
        let body = request[body_start..body_start + content_length].to_vec();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 35\r\nconnection: close\r\n\r\n{\"id\":\"chatcmpl-test\",\"choices\":[]}",
            )
            .await
            .unwrap();
        (
            String::from_utf8_lossy(&request[..body_start]).to_ascii_lowercase(),
            body,
        )
    });

    let body = json!({
        "model": "step-5-preview-free",
        "stream": true,
        "reasoning_effort": "low",
        "tools": [
            {"type":"function","function":{"name":"bash","parameters":{"type":"object"}}},
            {"type":"function","function":{"name":"read","parameters":{"type":"object"}}}
        ]
    });
    let request = build_v3_transport_13_responses_http_request_from_parts_with_timeout(
        "req-opencode-zen-configured-headers-wire",
        "opencode-zen-free",
        format!("http://{addr}/v1/chat/completions"),
        V3ProviderAuthHandle {
            alias: "key3".into(),
            secret: V3ProviderAuthSecretHandle::ApiKey("test-account-secret".into()),
        },
        V3ResponsesStreamIntent::Sse,
        body.clone(),
        vec![
            V3ProviderRequestHeader::new("x-opencode-client", "cli"),
            V3ProviderRequestHeader::new("x-opencode-session", "ses_test"),
            V3ProviderRequestHeader::new("x-opencode-request", "msg_test"),
        ],
        Some(Duration::from_secs(5)),
    )
    .unwrap();
    let request = match auth_kind.as_ref() {
        Some(kind) => request.with_gemini_auth_kind(kind),
        None => request,
    };
    let projection = request.provider_request_projection();
    assert_eq!(projection["headers"]["x-opencode-client"], "[REDACTED]");
    assert_eq!(projection["headers"]["x-opencode-session"], "[REDACTED]");
    assert_eq!(projection["body"], body);
    assert_eq!(projection["streamIntent"], "sse");
    assert!(!projection.to_string().contains("ses_test"));

    ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect("loopback provider response succeeds");
    let (headers, wire_body) = upstream.await.unwrap();
    assert!(headers.contains("x-opencode-client: cli\r\n"), "{headers}");
    assert!(
        headers.contains("x-opencode-session: ses_test\r\n"),
        "{headers}"
    );
    assert!(
        headers.contains("x-opencode-request: msg_test\r\n"),
        "{headers}"
    );
    if matches!(
        auth_kind,
        Some(routecodex_v3_config::V3ProviderAuthType::ApiKey)
    ) {
        assert_eq!(headers.matches("authorization:").count(), 0, "{headers}");
        assert_eq!(headers.matches("x-goog-api-key:").count(), 1, "{headers}");
        assert!(
            headers.contains("x-goog-api-key: test-account-secret\r\n"),
            "{headers}"
        );
    } else {
        assert_eq!(headers.matches("authorization:").count(), 1, "{headers}");
        assert_eq!(headers.matches("x-goog-api-key:").count(), 0, "{headers}");
        assert!(
            headers.contains("authorization: bearer test-account-secret\r\n"),
            "{headers}"
        );
    }
    assert_eq!(serde_json::from_slice::<Value>(&wire_body).unwrap(), body);
}

#[test]
fn provider_header_allowlists_preserve_case_and_first_identity_value() {
    for (name, allowed) in [("Anthropic-Version", true), ("Unlisted", false)] {
        assert_eq!(is_v3_anthropic_provider_request_header_name(name), allowed);
    }
    let wire = build_v3_provider_12_responses_wire_payload(
        "identity-header-policy",
        responses_http_target(),
        json!({"model":"glm-5.2","input":"hello"}),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_http_request_from_v3_provider_12(wire)
        .unwrap()
        .with_client_identity_headers(&[
            ("Unlisted".into(), "omit".into()),
            ("Thread-ID".into(), "first".into()),
            ("thread-id".into(), "later".into()),
        ]);
    assert_eq!(
        request.provider_headers(),
        &[V3ProviderRequestHeader::new("thread-id", "first")]
    );
}

#[test]
fn responses_http_request_builds_provider_headers_from_target() {
    let mut target = responses_http_target();
    target.headers.insert(
        "x-openai-actor-authorization".to_string(),
        "local-image-extension".to_string(),
    );
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-resp-provider-headers-from-target",
        target,
        json!({"model":"glm-5.2","input":"hello"}),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap();
    let headers = request
        .provider_headers()
        .iter()
        .map(|header| (header.name().to_string(), header.value().to_string()))
        .collect::<Vec<_>>();
    assert_eq!(
        headers,
        vec![(
            "x-openai-actor-authorization".to_string(),
            "local-image-extension".to_string()
        )]
    );
}

#[test]
fn responses_http_provider_request_preserves_additional_tools_surface() {
    let original_exec = json!({
        "type":"custom",
        "name":"exec",
        "description":"run javascript",
        "format":{"type":"grammar","syntax":"lark","definition":"start: SOURCE"}
    });
    let original_wait = json!({
        "type":"function",
        "name":"wait",
        "description":"wait for exec",
        "parameters":{"type":"object","properties":{"cell_id":{"type":"string"}}}
    });
    let additional_tool = additional_tool_fixture();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-responses-additional-tools",
        responses_http_target(),
        json!({
            "model":"glm-5.2",
            "instructions":"preserve the additional tool declaration",
            "input":[
                {
                    "type":"additional_tools",
                    "role":"developer",
                    "tools":[original_exec.clone(), original_wait.clone(), additional_tool.clone()]
                },
                {"role":"user","content":"continue"}
            ],
            "stream":true
        }),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap();
    assert_eq!(request.provider_id(), "orangeai");
    assert!(
        request.body().get("tools").is_none(),
        "request path $.tools must be absent because the original request did not contain $.tools: {}",
        request.body()
    );
    assert_eq!(request.body()["input"][0]["type"], "additional_tools");
    assert_eq!(request.body()["input"][0]["tools"][0], original_exec);
    assert_eq!(request.body()["input"][0]["tools"][1], original_wait);
    assert_eq!(request.body()["input"][0]["tools"][2], additional_tool);
    assert_eq!(
        request.body()["input"][0]["tools"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(request.body()["input"][1]["content"], "continue");
    assert!(request.body()["instructions"]
        .as_str()
        .unwrap()
        .contains("additional tool"));
}

#[tokio::test]
async fn anthropic_messages_http_transport_sends_claude_code_compat_headers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let captured_for_server = std::sync::Arc::clone(&captured);
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let n = stream.read(&mut buffer).await.unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..n]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        *captured_for_server.lock().unwrap() = String::from_utf8_lossy(&request).into_owned();
        let body = r#"{"id":"msg_test","type":"message","role":"assistant","content":[],"stop_reason":"end_turn"}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let auth_env = "RCCV3_TEST_ANTHROPIC_HEADER_KEY";
    std::env::set_var(auth_env, "sk-test-headers");
    let request = build_v3_transport_13_responses_http_request_from_parts(
        "req-anthropic-compat-headers",
        "anthropic-test",
        format!("http://{addr}/anthropic/v1/messages"),
        V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::Environment(auth_env.into()),
        },
        V3ResponsesStreamIntent::Json,
        json!({"model":"claude-fable-5","messages":[],"stream":false}),
    )
    .unwrap()
    .with_compatibility_profile(Some("anthropic:claude-cli".into()));
    let transport = ProviderResponsesTransport::default();
    transport.send(request).await.unwrap();
    std::env::remove_var(auth_env);
    server.await.unwrap();

    let raw_headers = captured.lock().unwrap().to_ascii_lowercase();
    assert!(raw_headers.contains("authorization: bearer sk-test-headers"));
    assert!(raw_headers.contains("x-api-key: sk-test-headers"));
    assert!(raw_headers.contains("anthropic-version: 2023-06-01"));
    assert!(raw_headers.contains("anthropic-beta: "));
    assert!(raw_headers.contains("claude-code-20250219"));
    assert!(raw_headers.contains("anthropic-dangerous-direct-browser-access: true"));
    assert!(raw_headers.contains("x-app: cli"));
    assert!(raw_headers.contains("user-agent: claude-cli/2.1.220 (external, sdk-cli)"));
    assert!(raw_headers.contains("x-stainless-lang: js"));
    assert!(raw_headers.contains("x-stainless-package-version: 0.94.0"));
    assert!(raw_headers.contains("x-stainless-runtime: node"));
    assert!(raw_headers.contains("x-stainless-retry-count: 0"));
    assert!(raw_headers.contains("x-stainless-timeout: 300"));
}

#[tokio::test]
async fn anthropic_messages_without_claude_cli_profile_skips_claude_cli_headers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(std::sync::Mutex::new(String::new()));
    let captured_server = Arc::clone(&captured);
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.unwrap();
        *captured_server.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
        let body = r#"{"id":"msg_1","type":"message","role":"assistant","content":[]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let auth_env = "RCCV3_TEST_PLAIN_ANTHROPIC_HEADERS_KEY";
    std::env::set_var(auth_env, "sk-test-plain-anthropic");
    let request = build_v3_transport_13_responses_http_request_from_parts(
        "req-plain-anthropic-headers",
        "anthropic-plain",
        format!("http://{addr}/anthropic/v1/messages"),
        V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::Environment(auth_env.into()),
        },
        V3ResponsesStreamIntent::Json,
        json!({"model":"claude-fable-5","messages":[],"stream":false}),
    )
    .unwrap();
    let transport = ProviderResponsesTransport::default();
    transport.send(request).await.unwrap();
    std::env::remove_var(auth_env);
    server.await.unwrap();

    let raw_headers = captured.lock().unwrap().to_ascii_lowercase();
    assert!(raw_headers.contains("x-api-key: sk-test-plain-anthropic"));
    assert!(raw_headers.contains("anthropic-version: 2023-06-01"));
    assert!(!raw_headers.contains("claude-cli/"));
    assert!(!raw_headers.contains("x-app: cli"));
    assert!(!raw_headers.contains("x-stainless-"));
}

#[tokio::test]
async fn responses_http_transport_times_out_on_stalled_read_instead_of_waiting_forever() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
    });

    let auth_env = "RCCV3_TEST_HTTP_TIMEOUT_KEY";
    std::env::set_var(auth_env, "sk-test-timeout");
    let request = build_v3_transport_13_responses_http_request_from_parts(
        "req-timeout",
        "timeout-provider",
        format!("http://{addr}/v1/responses"),
        V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::Environment(auth_env.into()),
        },
        V3ResponsesStreamIntent::Json,
        json!({"model":"timeout-model","input":"hello","stream":false}),
    )
    .unwrap();
    let transport =
        ProviderResponsesTransport::with_http_read_timeout_for_test(Duration::from_millis(50));
    let started = std::time::Instant::now();
    let error = transport
        .send(request)
        .await
        .expect_err("provider send must timeout");
    std::env::remove_var(auth_env);
    server.abort();

    assert!(started.elapsed() < Duration::from_secs(2));
    match error {
        V3ProviderError::Transport { .. } => {}
        other => panic!("expected transport timeout, got {other:?}"),
    }
}

#[tokio::test]
async fn responses_http_transport_uses_sse_first_frame_timeout_for_header_wait() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let n = stream.read(&mut buffer).await.unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..n]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        let body = "data: {\"type\":\"response.output_text.done\"}\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-sse-header-wait",
            "kdns-test",
            format!("http://{addr}/v1/chat/completions"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-sse-header-wait".into()),
            },
            V3ResponsesStreamIntent::Sse,
            json!({"model":"deepseek-v4.1-flash","stream":true}),
            Vec::new(),
            Some(Duration::from_secs(5)),
            60_000,
            Some(50),
        )
        .unwrap();

    let started = tokio::time::Instant::now();
    let error = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("SSE header wait must honor configured first-frame timeout");
    server.abort();

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "SSE header wait should fail quickly"
    );
    match error {
        V3ProviderError::Transport { reason, .. } => {
            assert!(
                reason.contains("SSE first-frame"),
                "expected SSE first-frame timeout reason, got {reason}"
            );
        }
        other => panic!("expected transport timeout, got {other:?}"),
    }
}

async fn spawn_http_error_response(
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let response_headers = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    let body = body.to_vec();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let response =
            format!("HTTP/1.1 {status} Error\r\n{response_headers}connection: close\r\n\r\n");
        stream.write_all(response.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
    });
    addr
}

fn http_transport_request(
    request_id: &str,
    url: String,
    cancellation: Option<V3ProviderCancellation>,
) -> V3Transport13ResponsesRequest {
    let request = build_v3_transport_13_responses_http_request_from_parts(
        request_id,
        "http-status-provider",
        url,
        V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-http-status".into()),
        },
        V3ResponsesStreamIntent::Json,
        json!({"model":"status-model","input":"hello","stream":false}),
    )
    .unwrap();
    match cancellation {
        Some(cancellation) => request.with_cancellation(cancellation),
        None => request,
    }
}

#[tokio::test]
async fn streaming_intent_keeps_nonstreaming_body_budget_and_received_status() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    for (status, line) in [(200, "200 OK"), (429, "429 Too Many Requests")] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(connection.read(&mut request).await.unwrap() > 0);
            let head = format!(
                "HTTP/1.1 {line}\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n"
            );
            connection.write_all(head.as_bytes()).await.unwrap();
            std::future::pending::<()>().await;
        });
        let request = build_v3_transport_13_responses_http_request_from_parts_with_timeout(
            "req-sse-nonstreaming-body-timeout",
            "sse-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-sse-json-body".into()),
            },
            V3ResponsesStreamIntent::Sse,
            json!({"model":"wire-model","input":"hello","stream":true}),
            vec![],
            Some(Duration::from_millis(300)),
        )
        .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(3),
            ProviderResponsesTransport::default().send(request),
        )
        .await
        .expect("the configured request deadline must bound a non-streaming body")
        .expect_err("the provider did not send the body");
        server.abort();

        match error {
            V3ProviderError::ResponseBodyUnreadable {
                status: 200,
                reason,
                ..
            } if status == 200 => {
                assert!(reason.contains("budget exhausted"), "{reason}");
            }
            V3ProviderError::HttpStatus { response } if status == 429 => {
                assert_eq!(response.status, status);
                assert!(response.body_read_failure.is_some());
            }
            other => panic!("expected timed out HTTP {status} body, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn transport_http_status_preserves_body_when_read_succeeds() {
    let body = br#"{"error":{"message":"upstream rejected request"}}"#;
    let content_length = body.len().to_string();
    let addr = spawn_http_error_response(
        429,
        &[
            ("content-type", "application/json"),
            ("content-length", &content_length),
        ],
        body,
    )
    .await;
    let request = http_transport_request(
        "req-http-status-readable-body",
        format!("http://{addr}/v1/responses"),
        None,
    );
    let error = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("HTTP error response must fail");
    match error {
        V3ProviderError::HttpStatus { response } => {
            assert_eq!(response.status, 429);
            assert_eq!(response.body, body);
        }
        other => panic!("expected HTTP status error, got {other:?}"),
    }
}

#[tokio::test]
async fn transport_http_status_preserves_real_code_on_body_decode_failure() {
    let addr = spawn_http_error_response(
        502,
        &[
            ("content-type", "application/json"),
            ("content-length", "64"),
        ],
        b"short",
    )
    .await;
    let request = http_transport_request(
        "req-http-status-corrupt-body",
        format!("http://{addr}/v1/responses"),
        None,
    );
    let error = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("HTTP error response must fail");
    match error {
        V3ProviderError::HttpStatus { response } => {
            assert_eq!(response.status, 502);
            assert!(response.body.is_empty());
        }
        other => panic!("expected HTTP status error, got {other:?}"),
    }
}

#[tokio::test]
async fn transport_success_body_read_failure_is_a_network_failure() {
    let addr = spawn_http_error_response(
        200,
        &[
            ("content-type", "application/json"),
            ("content-length", "64"),
        ],
        b"short",
    )
    .await;
    let request = http_transport_request(
        "req-success-corrupt-body",
        format!("http://{addr}/v1/responses"),
        None,
    );
    let error = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("truncated success body must fail");
    // No usable upstream response body arrived, so this stays a network
    // transport failure and must not project as a response-stage 599. The head
    // did arrive, so it survives on the error instead of being erased.
    match error {
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => {
            assert_eq!(status, 200);
            assert!(
                headers.iter().any(|header| {
                    header.name == "content-type" && header.value.as_slice() == b"application/json"
                }),
                "the received head must survive a failed body read: {headers:?}"
            );
            assert!(
                reason.contains("error decoding response body"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("expected an unreadable-body error, got {other:?}"),
    }
}

#[tokio::test]
async fn transport_sse_stream_read_failure_is_a_network_failure() {
    use futures_util::StreamExt;

    let addr = spawn_http_error_response(
        200,
        &[
            ("content-type", "text/event-stream"),
            ("content-length", "64"),
        ],
        b"data: {\"a\":1}\n\n",
    )
    .await;
    let request = build_v3_transport_13_responses_http_request_from_parts(
        "req-sse-corrupt-stream",
        "sse-provider",
        format!("http://{addr}/v1/responses"),
        V3ProviderAuthHandle {
            alias: "key1".into(),
            secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-sse".into()),
        },
        V3ResponsesStreamIntent::Sse,
        json!({"model":"status-model","input":"hello","stream":true}),
    )
    .unwrap();
    let raw = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect("SSE response must be accepted");
    let crate::V3ProviderResponseBody::Sse(mut stream) = raw.into_body() else {
        panic!("expected an SSE body");
    };
    let mut failure = None;
    while let Some(item) = stream.next().await {
        if let Err(error) = item {
            failure = Some(error);
            break;
        }
    }
    // A truncated SSE stream is a network read failure, not a response-body
    // failure, and must not project as a response-stage 599.
    match failure.expect("truncated SSE stream must fail") {
        V3ProviderError::Transport { reason, .. } => {
            assert!(
                reason.contains("error decoding response body"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("expected transport error, got {other:?}"),
    }
}

#[tokio::test]
async fn transport_http_status_body_read_cancellation_remains_client_disconnect() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 502 Error\r\ncontent-type: application/json\r\ncontent-length: 64\r\nconnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    let cancellation = V3ProviderCancellation::new();
    let request = http_transport_request(
        "req-http-status-client-disconnect",
        format!("http://{addr}/v1/responses"),
        Some(cancellation.clone()),
    );
    let send =
        tokio::spawn(async move { ProviderResponsesTransport::default().send(request).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    cancellation.cancel();
    let error = send
        .await
        .unwrap()
        .expect_err("cancelled HTTP error body read must fail");
    server.abort();

    match error {
        V3ProviderError::ClientDisconnect { .. } => {}
        other => panic!("expected client disconnect, got {other:?}"),
    }
}

#[test]
fn responses_http_submit_tool_outputs_uses_native_response_endpoint() {
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-responses-submit-tool-outputs",
        responses_http_target(),
        json!({
            "model":"glm-5.2",
            "response_id":"resp_submit_http_v2_parity",
            "tool_outputs":[{"call_id":"call_submit_http","output":"ok"}],
            "stream":true
        }),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap();
    assert_eq!(
        request.url(),
        "https://api2.orangeai.cc/v1/responses/resp_submit_http_v2_parity/submit_tool_outputs"
    );
    assert_eq!(request.stream_intent(), V3ResponsesStreamIntent::Sse);
    assert_eq!(
        request.body()["tool_outputs"],
        json!([{"call_id":"call_submit_http","output":"ok"}])
    );
    assert_eq!(request.body()["stream"], true);
    assert!(request.body().get("response_id").is_none());
    assert!(request.body().get("responseId").is_none());
}

async fn spawn_http_success_response(body: &[u8]) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = body.to_vec();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
    });
    addr
}

#[tokio::test]
async fn transport_response_carries_target_compatibility_profile() {
    // 契约：wire target 声明的 compatibility_profile 必须随 transport 流到
    // V3ProviderResp14Raw，响应侧能力回射按 profile 门控而不是 provider_id。
    std::env::set_var("ORANGEAI_KEY", "sk-test-profile-carry");
    let body =
        br#"{"id":"resp_1","output":[{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":"{\"input\":\"ls\"}"}]}"#;
    let addr = spawn_http_success_response(body).await;
    let target = V3ResponsesProviderTarget {
        base_url: format!("http://{addr}/v1"),
        canonical_model_id: "glm-5.2".into(),
        wire_model: "glm-5.2".into(),
        compatibility_profile: Some("responses:deepseek-console-go".into()),
        ..responses_http_target()
    };
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-profile-carry",
        target,
        json!({"model":"glm-5.2","input":"hello","stream":false}),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap();
    let raw = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect("successful provider response");
    std::env::remove_var("ORANGEAI_KEY");

    assert_eq!(
        raw.compatibility_profile(),
        Some("responses:deepseek-console-go")
    );
}

// ---------------------------------------------------------------------------
// upstream model discovery (WebUI onboarding)
// ---------------------------------------------------------------------------

const DISCOVERY_SECRET: &str = "sk-discover-secret-value";

fn discovery_auth() -> V3ProviderAuthHandle {
    V3ProviderAuthHandle {
        alias: "key1".into(),
        secret: V3ProviderAuthSecretHandle::ApiKey(DISCOVERY_SECRET.into()),
    }
}

/// 单连接 mock：捕获请求行与请求头，返回固定响应。
async fn spawn_discovery_server(
    status: u16,
    body: &'static str,
) -> (String, std::sync::Arc<std::sync::Mutex<String>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let captured_for_server = std::sync::Arc::clone(&captured);
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let n = stream.read(&mut buffer).await.unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..n]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        *captured_for_server.lock().unwrap() = String::from_utf8_lossy(&request).into_owned();
        let reason = if status == 200 { "OK" } else { "Unauthorized" };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn discover_models_uses_provider_specific_path_and_auth_header() {
    let cases = [
        (
            "openai_chat",
            "/models",
            "authorization: bearer sk-discover-secret-value",
            r#"{"data":[{"id":"gpt-a"},{"id":"gpt-b"}]}"#,
        ),
        (
            "responses",
            "/models",
            "authorization: bearer sk-discover-secret-value",
            r#"{"data":[{"id":"gpt-a"},{"id":"gpt-b"}]}"#,
        ),
        (
            "anthropic",
            "/v1/models",
            "x-api-key: sk-discover-secret-value",
            r#"{"data":[{"id":"claude-a"}]}"#,
        ),
        (
            "gemini",
            "/v1beta/models",
            "x-goog-api-key: sk-discover-secret-value",
            r#"{"models":[{"name":"models/gemini-a"}]}"#,
        ),
    ];
    for (provider_type, expected_path, expected_header, body) in cases {
        let (base_url, captured) = spawn_discovery_server(200, body).await;
        let models = discover_v3_provider_models(
            "discover-provider",
            provider_type,
            &base_url,
            &discovery_auth(),
        )
        .await
        .unwrap_or_else(|error| panic!("{provider_type} discovery must succeed, got {error}"));
        assert!(
            !models.is_empty(),
            "{provider_type} must return model names"
        );
        let raw = captured.lock().unwrap().to_ascii_lowercase();
        assert!(
            raw.starts_with(&format!("get {expected_path} http/1.1")),
            "{provider_type} must GET {expected_path}, got {:?}",
            raw.lines().next().unwrap_or_default()
        );
        assert!(
            raw.contains(expected_header),
            "{provider_type} must send {expected_header}"
        );
    }
}

#[tokio::test]
async fn discover_models_preserves_capability_aliases_and_limit_precedence() {
    let (base_url, _) = spawn_discovery_server(
        200,
        r#"{"data":[{"id":"m","capabilities":["NEW_TOKEN","ImageInput","  "],
            "supported_parameters":["unknown","tool_choice","reasoning_effort"],
            "architecture":{"input_modalities":[" ","vendor_modality","input_text"]},
            "max_tokens":0,"maxOutputTokens":42,
            "context_length":"invalid","max_context_tokens":123,"inputTokenLimit":456}]}"#,
    )
    .await;
    let models = discover_v3_provider_model_entries("p", "responses", &base_url, &discovery_auth())
        .await
        .unwrap();
    assert_eq!(
        models[0].capabilities,
        [
            "multimodal",
            "new_token",
            "reasoning",
            "text",
            "tools",
            "vision"
        ]
    );
    assert_eq!(models[0].max_tokens, None);
    assert_eq!(models[0].max_context_tokens, Some(123));
}

#[tokio::test]
async fn discover_models_strips_gemini_prefix_and_dedupes() {
    let (base_url, _) = spawn_discovery_server(
        200,
        r#"{"models":[{"name":"models/gemini-a"},{"name":"gemini-a"},{"name":"models/gemini-b"}]}"#,
    )
    .await;
    let models =
        discover_v3_provider_models("discover-provider", "gemini", &base_url, &discovery_auth())
            .await
            .unwrap();
    assert_eq!(models, vec!["gemini-a".to_string(), "gemini-b".to_string()]);
}

#[tokio::test]
async fn discover_models_failure_is_typed_and_never_leaks_the_secret() {
    let (base_url, _) = spawn_discovery_server(401, r#"{"error":{"message":"bad key"}}"#).await;
    let error = discover_v3_provider_models(
        "discover-provider",
        "openai_chat",
        &base_url,
        &discovery_auth(),
    )
    .await
    .expect_err("HTTP 401 must not be reported as success");
    let rendered = error.to_string();
    assert!(
        rendered.contains("401"),
        "failure must carry the real status, got {rendered}"
    );
    assert!(
        !rendered.contains(DISCOVERY_SECRET),
        "failure must not echo the resolved secret, got {rendered}"
    );
}

#[tokio::test]
async fn discover_models_rejects_unrecognized_shape_instead_of_guessing() {
    let (base_url, _) = spawn_discovery_server(200, r#"{"unexpected":[]}"#).await;
    let error = discover_v3_provider_models(
        "discover-provider",
        "openai_chat",
        &base_url,
        &discovery_auth(),
    )
    .await
    .expect_err("unrecognized body shape must not yield a guessed list");
    assert!(error.to_string().contains("unrecognized"), "got {error}");
}

#[tokio::test]
async fn discover_models_rejects_unknown_provider_type_without_network_call() {
    let error = discover_v3_provider_models(
        "discover-provider",
        "carrier_pigeon",
        "http://127.0.0.1:1",
        &discovery_auth(),
    )
    .await
    .expect_err("unknown provider type must fail explicitly");
    assert!(error.to_string().contains("carrier_pigeon"), "got {error}");
}

#[tokio::test]
async fn json_intent_decodes_json_body_when_provider_labels_content_type_as_sse() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    for (payload, expect_json) in [
        (
            r#"{"id":"resp_mislabeled","object":"response","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}"#,
            true,
        ),
        (
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_sse\",\"status\":\"completed\",\"output\":[]}}\n\n",
            false,
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body_text = payload.to_string();
        let server = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut req_buf = [0_u8; 4096];
            assert!(conn.read(&mut req_buf).await.unwrap() > 0);
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body_text.len()
            );
            conn.write_all(head.as_bytes()).await.unwrap();
            conn.write_all(body_text.as_bytes()).await.unwrap();
        });
        let request = build_v3_transport_13_responses_http_request_from_parts_with_timeout(
            "req-mislabeled-ct",
            "xingchiapi-test",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key10".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-mislabeled".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-6.1-sol","input":"Reply with only: ok","stream":false}),
            vec![],
            Some(Duration::from_secs(5)),
        )
        .unwrap();
        let raw = ProviderResponsesTransport::default()
            .send(request)
            .await
            .expect("response should succeed");
        server.abort();
        match raw.into_body() {
            crate::V3ProviderResponseBody::Json(bytes) => {
                assert!(expect_json, "expected SSE body, got JSON");
                let parsed: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(parsed["id"], "resp_mislabeled");
            }
            crate::V3ProviderResponseBody::Sse(_) => {
                assert!(!expect_json, "expected JSON body, got SSE");
            }
        }
    }
}

#[tokio::test]
async fn json_intent_preserves_sse_first_frame_elapsed_budget_over_short_request_deadline() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // 1. Delayed genuine SSE past request_timeout_ms (80ms) succeeds within sse_first_frame_timeout_ms (500ms)
    // and records elapsed peek wait for the downstream Runtime first-frame guard.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(140)).await;
        let sse = "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_delayed_sse\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let chunk = format!("{:x}\r\n{}\r\n0\r\n\r\n", sse.len(), sse);
        conn.write_all(chunk.as_bytes()).await.unwrap();
    });
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-delayed-sse-vs-json-budget",
            "delayed-sse-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-delayed-sse".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(80)),
            5_000,
            Some(500),
        )
        .unwrap();
    let raw = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect(
            "genuine SSE within sse_first_frame_timeout_ms must survive short request deadline",
        );
    server.abort();
    assert!(
        raw.sse_first_frame_elapsed_ms() >= 120,
        "expected sniff elapsed >= 120ms, got {}",
        raw.sse_first_frame_elapsed_ms()
    );
    assert_eq!(raw.body_kind(), crate::V3ProviderResponseBodyKind::Sse);

    // 2. Mislabeled JSON arriving after request_timeout_ms (80ms) is still rejected by request deadline.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nx-request-id: up-case2-req-deadline-200\r\ntransfer-encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(140)).await;
        let json_body = r#"{"id":"resp_late_json"}"#;
        let chunk = format!("{:x}\r\n{}\r\n0\r\n\r\n", json_body.len(), json_body);
        let _ = conn.write_all(chunk.as_bytes()).await;
    });
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-late-json-vs-budget",
            "delayed-json-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-late-json".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(80)),
            5_000,
            Some(500),
        )
        .unwrap();
    let err = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("mislabeled JSON delayed past request deadline must time out");
    server.abort();
    match err {
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => {
            assert_eq!(status, 200);
            assert!(
                headers.iter().any(|header| {
                    header.name.eq_ignore_ascii_case("x-request-id")
                        && header.value == b"up-case2-req-deadline-200"
                }),
                "expected retained Case 2 x-request-id: {headers:?}"
            );
            assert!(
                reason.contains("budget exhausted"),
                "expected request budget timeout error, got {reason}"
            );
        }
        other => panic!("expected ResponseBodyUnreadable with HTTP 200 head, got {other:?}"),
    }

    // 3. Disguised JSON under text/event-stream whose leading `{` arrives within
    // sse_first_frame_timeout_ms (80ms) continues reading the remaining JSON body up to
    // request_timeout_ms (500ms) and succeeds as Json.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let part1 = "{";
        let chunk1 = format!("{:x}\r\n{}\r\n", part1.len(), part1);
        let _ = conn.write_all(chunk1.as_bytes()).await;
        tokio::time::sleep(Duration::from_millis(140)).await;
        let part2 = r#""id":"resp_slow_disguised_json_ok"}"#;
        let chunk2 = format!("{:x}\r\n{}\r\n0\r\n\r\n", part2.len(), part2);
        let _ = conn.write_all(chunk2.as_bytes()).await;
    });
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-slow-disguised-json-ok",
            "slow-disguised-json-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-slow-disguised-json".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(500)),
            5_000,
            Some(80),
        )
        .unwrap();
    let raw = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect(
        "mislabeled JSON whose opener arrives within sse_first_frame_timeout_ms must obey request_timeout_ms",
    );
    server.abort();
    assert_eq!(raw.body_kind(), crate::V3ProviderResponseBodyKind::Json);
    let parsed: Value = serde_json::from_slice(&raw.into_body_bytes().await.unwrap()).unwrap();
    assert_eq!(parsed["id"], "resp_slow_disguised_json_ok");

    // 4. Genuine SSE / silent headers with request_timeout_ms=5000 and sse_first_frame_timeout_ms=80
    // must fail near 80ms instead of waiting up to request_timeout_ms.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let sse = "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_late_sse\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let chunk = format!("{:x}\r\n{}\r\n0\r\n\r\n", sse.len(), sse);
        let _ = conn.write_all(chunk.as_bytes()).await;
    });
    let started = std::time::Instant::now();
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-late-sse-long-req",
            "late-sse-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-late-sse-long-req".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(5_000)),
            5_000,
            Some(80),
        )
        .unwrap();
    let err = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err(
            "silent text/event-stream past sse_first_frame_timeout_ms must fail immediately",
        );
    let elapsed = started.elapsed();
    server.abort();
    assert!(
        elapsed < Duration::from_millis(500),
        "silent text/event-stream waited {elapsed:?} instead of failing near sse_first_frame_timeout_ms=80ms"
    );
    assert!(
        err.to_string().contains("first frame"),
        "expected SSE first-frame timeout error, got {err}"
    );

    // 5. Whitespace-only flood exceeding SseTransportLimits::max_buffer_bytes under text/event-stream
    // must be rejected cleanly instead of buffering unbounded prefix chunks.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        let _ = conn.write_all(head.as_bytes()).await;
        let blank_chunk = " ".repeat(256 * 1024);
        let framed = format!("{:x}\r\n{}\r\n", blank_chunk.len(), blank_chunk);
        for _ in 0..10 {
            if conn.write_all(framed.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-ws-flood-sse",
            "ws-flood-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-ws-flood".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(5_000)),
            5_000,
            Some(1_000),
        )
        .unwrap();
    let err = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("whitespace-only SSE prefix flood must be rejected at buffer limit");
    server.abort();
    assert!(
        err.to_string().contains("SSE prefix exceeded buffer limit"),
        "expected SSE prefix limit error, got {err}"
    );

    // 6. Post-read elapsed-budget exit preserves the received HTTP head, headers,
    // and upstream request ID via `response_body_read_error` (body_read_failure=Some)
    // so it remains ineligible for final HTTP projection while retaining provenance.
    let err = super::sse_first_frame_timeout_error_if_elapsed(
        Duration::from_millis(81),
        Duration::from_millis(80),
        200,
        "req-deadline-boundary-200",
        "deadline-boundary-provider",
        &[
            V3ProviderResponseHeader {
                name: "content-type".into(),
                value: b"text/event-stream".to_vec(),
            },
            V3ProviderResponseHeader {
                name: "x-request-id".into(),
                value: b"up-deadline-boundary-200".to_vec(),
            },
        ],
    )
    .expect_err("elapsed past sse_first_frame_budget must fail cleanly");
    match err {
        V3ProviderError::ResponseBodyUnreadable {
            request_id,
            provider_id,
            status,
            headers,
            reason,
            origin,
        } => {
            assert_eq!(status, 200);
            assert_eq!(request_id, "req-deadline-boundary-200");
            assert_eq!(provider_id, "deadline-boundary-provider");
            assert_eq!(
                origin,
                crate::V3ProviderBodyReadFailureOrigin::TimerElapsed,
                "the SSE first-frame budget is a timer, not an upstream interruption"
            );
            assert!(
                headers.iter().any(|header| {
                    header.name.eq_ignore_ascii_case("x-request-id")
                        && header.value == b"up-deadline-boundary-200"
                }),
                "expected retained upstream x-request-id header: {headers:?}"
            );
            assert!(
                reason.contains("did not produce a first frame"),
                "expected first-frame reason: {reason}"
            );
        }
        other => panic!("expected ResponseBodyUnreadable preserving HTTP 200 head, got {other:?}"),
    }

    // 7. End-to-end transport: mislabeled text/event-stream delivering JSON past
    // sse_first_frame_timeout_ms (even while request_timeout_ms is still open) fails
    // with ResponseBodyUnreadable retaining status 200 and upstream x-request-id.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nx-request-id: up-late-json-prefix-200\r\ntransfer-encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        let json_body = r#"{"id":"resp_late_json_rejected"}"#;
        let chunk = format!("{:x}\r\n{}\r\n0\r\n\r\n", json_body.len(), json_body);
        let _ = conn.write_all(chunk.as_bytes()).await;
    });
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-late-json-prefix-200",
            "late-json-prefix-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-late-json".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(5_000)),
            5_000,
            Some(25),
        )
        .unwrap();
    let err = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("delayed JSON past sse_first_frame_timeout_ms must fail");
    server.abort();
    match err {
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => {
            assert_eq!(status, 200);
            assert!(
                headers.iter().any(|header| {
                    header.name.eq_ignore_ascii_case("x-request-id")
                        && header.value == b"up-late-json-prefix-200"
                }),
                "expected retained upstream x-request-id: {headers:?}"
            );
            assert!(
                reason.contains("did not produce a first frame"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("expected ResponseBodyUnreadable with HTTP 200 head, got {other:?}"),
    }

    // 8. End-to-end transport: mislabeled JSON whose `{` arrives within
    // sse_first_frame_timeout_ms but whose request_timeout_ms expires mid-body
    // fails with ResponseBodyUnreadable retaining status 200 and x-request-id.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0_u8; 4096];
        assert!(conn.read(&mut req_buf).await.unwrap() > 0);
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nx-request-id: up-json-body-deadline-200\r\ntransfer-encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.unwrap();
        conn.write_all(b"1\r\n{\r\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(90)).await;
        let _ = conn.write_all(b"1\r\n}\r\n0\r\n\r\n").await;
    });
    let request =
        build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
            "req-json-body-deadline-200",
            "json-body-deadline-provider",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("sk-test-json-deadline".into()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"gpt-test","input":"hi","stream":false}),
            vec![],
            Some(Duration::from_millis(35)),
            35,
            Some(500),
        )
        .unwrap();
    let err = ProviderResponsesTransport::default()
        .send(request)
        .await
        .expect_err("truncated JSON past request_timeout_ms must fail cleanly");
    server.abort();
    match err {
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => {
            assert_eq!(status, 200);
            assert!(
                headers.iter().any(|header| {
                    header.name.eq_ignore_ascii_case("x-request-id")
                        && header.value == b"up-json-body-deadline-200"
                }),
                "expected retained upstream x-request-id: {headers:?}"
            );
            assert!(
                reason.contains("budget exhausted"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("expected ResponseBodyUnreadable with HTTP 200 head, got {other:?}"),
    }

    // 9. Deterministic ready-when-polled after sniff deadline expiry: JSON prefix yields
    // Poll::Ready synchronously on poll after waiting past sse_first_frame_budget=0ms,
    // proving the pre-branch deadline check catches late ready JSON with head provenance.
    struct LateReadyBodyStream {
        chunks: Vec<(&'static [u8], u64)>,
        index: usize,
    }
    impl futures_util::Stream for LateReadyBodyStream {
        type Item = Result<bytes::Bytes, std::io::Error>;
        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            if let Some(&(data, delay_ms)) = self.chunks.get(self.index) {
                if delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
                self.index += 1;
                std::task::Poll::Ready(Some(Ok(bytes::Bytes::from_static(data))))
            } else {
                std::task::Poll::Ready(None)
            }
        }
    }
    let response_case9: reqwest::Response = axum::http::Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .header("x-request-id", "up-ready-json-past-sniff-200")
        .body(reqwest::Body::wrap_stream(LateReadyBodyStream {
            chunks: vec![(br#"{"id":"ready_past_sniff"}"#, 2)],
            index: 0,
        }))
        .unwrap()
        .into();
    let err = super::read_json_disguised_as_sse_or_stream(
        response_case9,
        "req-ready-past-sniff".into(),
        "ready-past-sniff-provider".into(),
        200,
        vec![
            V3ProviderResponseHeader {
                name: "content-type".into(),
                value: b"text/event-stream".to_vec(),
            },
            V3ProviderResponseHeader {
                name: "x-request-id".into(),
                value: b"up-ready-json-past-sniff-200".to_vec(),
            },
        ],
        None,
        Some(std::time::Instant::now() + Duration::from_secs(5)),
        None,
        Some(0),
    )
    .await
    .expect_err("ready JSON prefix after sniff budget expiry must fail cleanly");
    match err {
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => {
            assert_eq!(status, 200);
            assert!(headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case("x-request-id")
                    && h.value == b"up-ready-json-past-sniff-200"
            }));
            assert!(
                reason.contains("did not produce a first frame"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("expected ResponseBodyUnreadable on late ready JSON prefix, got {other:?}"),
    }

    // 10. Deterministic ready-when-polled after request_deadline expiry inside JSON body loop:
    // opener `{` is ready inside sniff budget, then final chunk becomes Poll::Ready after
    // deadline expiry and must fail via ResponseBodyUnreadable rather than succeeding.
    let response_case10: reqwest::Response = axum::http::Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .header("x-request-id", "up-ready-json-past-req-200")
        .body(reqwest::Body::wrap_stream(LateReadyBodyStream {
            chunks: vec![(b"{", 0), (br#""id":"ready_past_req"}"#, 15)],
            index: 0,
        }))
        .unwrap()
        .into();
    let err = super::read_json_disguised_as_sse_or_stream(
        response_case10,
        "req-ready-past-req".into(),
        "ready-past-req-provider".into(),
        200,
        vec![
            V3ProviderResponseHeader {
                name: "content-type".into(),
                value: b"text/event-stream".to_vec(),
            },
            V3ProviderResponseHeader {
                name: "x-request-id".into(),
                value: b"up-ready-json-past-req-200".to_vec(),
            },
        ],
        None,
        Some(std::time::Instant::now() + Duration::from_millis(5)),
        None,
        Some(500),
    )
    .await
    .expect_err("ready JSON chunk completing after request_deadline must fail");
    match err {
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => {
            assert_eq!(status, 200);
            assert!(headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case("x-request-id")
                    && h.value == b"up-ready-json-past-req-200"
            }));
            assert!(
                reason.contains("budget exhausted"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("expected ResponseBodyUnreadable on late ready JSON body, got {other:?}"),
    }

    // 11. Single direct call to `next_stream_chunk_with_budget` where `poll_next`
    // enters BEFORE deadline and crosses the deadline while returning Poll::Ready
    // (both a data chunk and an EOF None). Proves the post-read deadline guard rejects
    // late Ready completions with ResponseBodyUnreadable preserving HTTP 200 head & x-request-id.
    struct CrossingDeadlineSinglePollStream {
        polls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        item: Option<&'static [u8]>,
        sleep_ms: u64,
    }
    impl futures_util::Stream for CrossingDeadlineSinglePollStream {
        type Item = Result<bytes::Bytes, reqwest::Error>;
        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            self.polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(self.sleep_ms));
            std::task::Poll::Ready(self.item.take().map(|b| Ok(bytes::Bytes::from_static(b))))
        }
    }
    for (req_id, up_req_id, payload) in [
        (
            "req-single-poll-chunk",
            "up-single-poll-chunk-200",
            Some(b"{" as &[u8]),
        ),
        ("req-single-poll-eof", "up-single-poll-eof-200", None),
    ] {
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut pinned = Box::pin(CrossingDeadlineSinglePollStream {
            polls: polls.clone(),
            item: payload,
            sleep_ms: 15,
        });
        let err = super::next_stream_chunk_with_budget(
            &mut pinned,
            req_id,
            "single-poll-provider",
            200,
            &[
                V3ProviderResponseHeader {
                    name: "content-type".into(),
                    value: b"text/event-stream".to_vec(),
                },
                V3ProviderResponseHeader {
                    name: "x-request-id".into(),
                    value: up_req_id.as_bytes().to_vec(),
                },
            ],
            None,
            Some(std::time::Instant::now() + Duration::from_millis(5)),
        )
        .await
        .expect_err("single poll crossing deadline must fail via post-read guard");
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 1);
        match err {
            V3ProviderError::ResponseBodyUnreadable {
                status,
                headers,
                reason,
                ..
            } => {
                assert_eq!(status, 200);
                assert!(headers.iter().any(|h| {
                    h.name.eq_ignore_ascii_case("x-request-id") && h.value == up_req_id.as_bytes()
                }));
                assert!(reason.contains("budget exhausted"), "{reason}");
            }
            other => panic!(
                "expected ResponseBodyUnreadable on single-poll deadline cross, got {other:?}"
            ),
        }
    }
}

#[tokio::test]
async fn http_2xx_unknown_content_type_sniffs_json_and_sse_prefixes() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    for (raw_resp, expect_sse) in [
        (
            b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\nconnection: close\r\n\r\n  {\"id\":\"resp_sniff_1\",\"choices\":[]}"
                .as_slice(),
            false,
        ),
        (
            b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\ndata: {\"type\":\"response.completed\"}\n\n"
                .as_slice(),
            true,
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let resp_bytes = raw_resp.to_vec();
        let upstream = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 2048];
            let _ = stream.read(&mut buf).await.unwrap();
            stream.write_all(&resp_bytes).await.unwrap();
        });
        let request = build_v3_transport_13_responses_http_request_from_parts_with_timeout(
            "req-sniff-2xx",
            "prov-sniff",
            format!("http://{addr}/v1/responses"),
            V3ProviderAuthHandle {
                alias: "key1".into(),
                secret: V3ProviderAuthSecretHandle::ApiKey("secret".into()),
            },
            if expect_sse {
                V3ResponsesStreamIntent::Sse
            } else {
                V3ResponsesStreamIntent::Json
            },
            json!({"model": "test", "input": "hi"}),
            Vec::new(),
            Some(Duration::from_secs(5)),
        )
        .unwrap();
        let raw = ProviderResponsesTransport::default()
            .send(request)
            .await
            .expect("2xx JSON/SSE with non-standard content-type must sniff and succeed");
        upstream.await.unwrap();
        assert_eq!(
            matches!(raw.into_body(), crate::V3ProviderResponseBody::Sse(_)),
            expect_sse
        );
    }
}
