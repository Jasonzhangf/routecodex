#![allow(clippy::clone_on_copy)]

#[path = "support/a8f8b54_agent_message.rs"]
mod a8f8b54_agent_message;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use futures_util::{future::join_all, FutureExt, SinkExt, StreamExt};
use routecodex_v3_config::{
    compile_v3_config_05_manifest, parse_v3_config_02_authoring, V3EntryProtocolExecutionMode,
};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::{ffi::OsString, fs, net::TcpListener, path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot, Mutex, Semaphore},
    time::{sleep, timeout, Duration},
};
use tokio_tungstenite::{
    accept_hdr_async, connect_async,
    tungstenite::{
        client::IntoClientRequest,
        handshake::server::{Request, Response as WsResponse},
        http::HeaderValue,
        Message,
    },
};

/// Serialized public-entry tests share process-global test hooks.
///
/// Some tests pin the refill limit to zero to count upstream attempts. The
/// guard establishes that fixture baseline on acquire and release. Tests
/// exercising the compiled refill policy explicitly clear the override.
struct TestLock {
    inner: Mutex<()>,
}

impl TestLock {
    const fn new() -> Self {
        Self {
            inner: Mutex::const_new(()),
        }
    }

    async fn lock(&self) -> TestLockGuard<'_> {
        let inner = self.inner.lock().await;
        let home = TestHomeGuard::new("multi-listener");
        routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
        TestLockGuard {
            _home: home,
            _inner: inner,
        }
    }
}

struct TestLockGuard<'lock> {
    _home: TestHomeGuard,
    _inner: tokio::sync::MutexGuard<'lock, ()>,
}

impl Drop for TestLockGuard<'_> {
    fn drop(&mut self) {
        routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    }
}

static TEST_LOCK: TestLock = TestLock::new();

#[tokio::test]
async fn responses_relay_preserves_native_search_history_and_a_paired_function_result() {
    let _guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "native-search-history-fixture");
    let completion = serde_json::to_vec(&json!({
        "id":"resp_history",
        "object":"response",
        "status":"completed",
        "model":"wire-test",
        "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"history accepted"}]}]
    })).unwrap();
    let (provider, mut requests, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "application/json",
        completion,
    )
    .await;
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        &provider,
        "responses",
        None,
    );
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let search = json!({
        "type":"web_search_call",
        "id":"web_search_ws_native",
        "status":"completed",
        "action":{"type":"search","query":"latest news"},
        "result_items":[{"url":"https://example.test","title":"One"}],
        "provider_extension":{"kept":true}
    });
    let native_result = json!({
        "type":"function_call_output",
        "call_id":"ws_native",
        "output":{"type":"web_search_tool_result","results":[{"url":"https://example.test"}]}
    });
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", server.listeners[0].addr))
        .json(&json!({
            "model":"client-test",
            "stream":false,
            "input":[
                {"role":"user","content":"Review the available evidence"},
                search,
                {"type":"function_call","name":"local_lookup","call_id":"call_local","arguments":"{}"},
                native_result,
                {"type":"function_call_output","call_id":"call_local","output":"local result"}
            ],
            "tools":[{"type":"function","name":"local_lookup","parameters":{"type":"object"}}]
        }))
        .timeout(Duration::from_secs(10))
        .send()
        .await;
    let response = match response {
        Ok(response) => {
            let status = response.status();
            response.text().await.map(|body| (status, body))
        }
        Err(error) => Err(error),
    };
    server.shutdown().await;
    let _ = shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");

    let (status, body) = response.expect("the proxy must return a complete response");
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("history accepted"));
    let wire = requests
        .try_recv()
        .expect("the first attempt must reach the provider")
        .body;
    let items = wire["input"].as_array().unwrap();
    assert_eq!(items.len(), 5, "{wire}");
    assert_eq!(items[1], search);
    assert_eq!(items[2]["type"], "function_call");
    assert_eq!(items[2]["call_id"], "call_local");
    assert_eq!(items[3], native_result);
    assert_eq!(items[4]["type"], "function_call_output");
    assert_eq!(items[4]["call_id"], "call_local");
    assert_eq!(items[4]["output"], "local result");
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn responses_search_prompt_bypasses_legacy_hosted_search_pool() {
    let _guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("hosted-projection");
    let _env = TargetOriginEnvGuard::new(Some("hosted-search-retirement-fixture"), None);
    let completion = serde_json::to_vec(&json!({
        "id":"ordinary_response", "object":"chat.completion", "model":"test",
        "choices":[{"index":0,"message":{"role":"assistant","content":"ordinary request accepted"},"finish_reason":"stop"}]
    })).unwrap();
    let (ordinary_tx, mut ordinary_requests) = mpsc::unbounded_channel();
    let ordinary_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ordinary_addr = ordinary_listener.local_addr().unwrap();
    let ordinary_url = format!("http://{ordinary_addr}/v1");
    let (ordinary_shutdown, ordinary_stop) = oneshot::channel();
    let ordinary_task = tokio::spawn(async move {
        let app = Router::new().route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
            let tx = ordinary_tx.clone();
            async move {
                tx.send(ProviderCapture::from_http(&HeaderMap::new(), body.clone())).unwrap();
                let tools = json!([{"type":"function","function":{"name":"local_lookup","parameters":{"type":"object","properties":{"limit":{"type":"integer"}},"required":["limit"]}}}]);
                if body["tools"] != tools || body.get("tool_choice").is_some() || body.get("web_search_options").is_some() {
                    return (StatusCode::BAD_REQUEST, Json(json!({"error":"incompatible Chat tool wire"})));
                }
                let messages = body["messages"].as_array().unwrap();
                let followup = messages.iter().any(|m| m["tool_call_id"] == "call_live");
                if followup {
                    let call = messages.iter().find_map(|m| m["tool_calls"].as_array().and_then(|calls| calls.iter().find(|c| c["id"] == "call_live")));
                    if call != Some(&json!({"id":"call_live","type":"function","function":{"name":"local_lookup","arguments":"{\"limit\":3}"}}))
                        || !messages.iter().any(|m| m["role"] == "tool" && m["tool_call_id"] == "call_live" && m["content"] == "42") {
                        return (StatusCode::BAD_REQUEST, Json(json!({"error":"unpaired ordinary followup"})));
                    }
                }
                let (message, finish) = if followup {
                    (json!({"role":"assistant","content":"ordinary request accepted: 42"}), "stop")
                } else {
                    (json!({"role":"assistant","content":null,"tool_calls":[{"id":"call_live","type":"function","function":{"name":"local_lookup","arguments":"{\"limit\":3}"}}]}), "tool_calls")
                };
                (StatusCode::OK, Json(json!({"id":"ordinary_response","object":"chat.completion","model":"test","choices":[{"index":0,"message":message,"finish_reason":finish}]})))
            }
        }));
        axum::serve(ordinary_listener, app)
            .with_graceful_shutdown(async {
                let _ = ordinary_stop.await;
            })
            .await
            .unwrap();
    });
    let (legacy_url, mut legacy_requests, legacy_shutdown) =
        start_controlled_terminal_upstream_with_body(
            StatusCode::OK,
            "application/json",
            completion,
        )
        .await;
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        &ordinary_url,
        "openai_chat",
        Some(&legacy_url),
    );
    let legacy_provider = manifest.providers.get_mut("fallback").unwrap();
    legacy_provider.provider_type = "openai_chat".into();
    legacy_provider
        .interfaces
        .get_mut("default")
        .unwrap()
        .provider_type = "openai_chat".into();
    legacy_provider
        .models
        .get_mut("test")
        .unwrap()
        .capabilities
        .push("web_search".into());
    let group = manifest.route_groups.get_mut("default").unwrap();
    group.pools.remove("client_test");
    let default = group.pools.get_mut("default").unwrap();
    let mut legacy = default.clone();
    default
        .targets
        .retain(|target| target.provider.as_deref() == Some("test"));
    legacy.id = "web_search".into();
    legacy
        .targets
        .retain(|target| target.provider.as_deref() == Some("fallback"));
    legacy.match_rule = Some(routecodex_v3_config::V3RoutePoolMatchManifest {
        precedence: 10,
        entry_protocol: None,
        models: Vec::new(),
        required_capabilities: vec!["web_search".into()],
        min_input_tokens: None,
        max_input_tokens: None,
    });
    group.pools.insert(legacy.id.clone(), legacy);
    let drop_log = home_guard.path.join("projection-drops.jsonl");
    manifest.debug.projection_drop_log_file = Some(drop_log.display().to_string());
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let addresses = server.listeners.iter().map(|l| l.addr).collect::<Vec<_>>();
    let outcome = std::panic::AssertUnwindSafe(async {
        let prompt = "Search the web for today's headlines";
        let tools = json!([
            {"type":"web_search_preview_2025_03_11"},
            {"type":"function","name":"local_lookup","parameters":{"type":"object","properties":{"limit":{"type":"integer"}},"required":["limit"]}}
        ]);
        let input = json!([
            {"type":"web_search_call","id":"web_search_ws_previous","status":"completed","action":{"type":"search","query":"previous news"}},
            {"type":"function_call","name":"local_lookup","call_id":"call_local","arguments":"{}"},
            {"type":"function_call_output","call_id":"ws_previous","output":{"type":"web_search_tool_result","results":[]}},
            {"type":"function_call_output","call_id":"call_local","output":"local result"},
            {"role":"user","content":prompt}
        ]);
        let client = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
        let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
        let first = client.post(&endpoint).json(&json!({"model":"auto","input":input,"tools":tools,"tool_choice":{"type":"web_search_preview_2025_03_11"},"stream":false})).send().await.unwrap();
        let status = first.status();
        let text = first.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "first provider attempt rejected: {text}");
        let body: Value = serde_json::from_str(&text).unwrap();
        let call = body["output"].as_array().unwrap().iter().find(|i| i["type"] == "function_call").expect("ordinary call must reach client").clone();
        assert_eq!(call["name"], "local_lookup");
        assert_eq!(call["call_id"], "call_live");
        let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args, json!({"limit":3}));
        let result = (args["limit"].as_u64().unwrap() * 14).to_string();
        let wire = ordinary_requests.try_recv().expect("first attempt must reach ordinary provider").body;
        assert_eq!(wire["model"], "wire-test");
        let messages = wire["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3, "{wire}");
        assert_eq!(messages[0]["tool_calls"][0]["id"], "call_local");
        assert_eq!(messages[1]["tool_call_id"], "call_local");
        assert_eq!(messages[1]["content"], "local result");
        assert_eq!(messages[2]["content"], prompt);
        assert!(ordinary_requests.try_recv().is_err());
        assert!(legacy_requests.try_recv().is_err());
        let mut replay = input.as_array().unwrap().clone();
        replay.push(call);
        replay.push(json!({"type":"function_call_output","call_id":"call_live","output":result}));
        let second = client.post(&endpoint).json(&json!({"model":"auto","input":replay,"tools":tools,"tool_choice":{"type":"web_search_preview_2025_03_11"},"stream":false})).send().await.unwrap();
        let status = second.status();
        let text = second.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "paired followup rejected: {text}");
        assert!(text.contains("ordinary request accepted: 42"), "{text}");
        ordinary_requests.try_recv().expect("paired followup must reach same provider");
        assert!(ordinary_requests.try_recv().is_err(), "one attempt per public request");
        assert!(legacy_requests.try_recv().is_err(), "legacy search pool must stay unused");
        let drops = fs::read_to_string(&drop_log).expect("scoped projection diagnostics");
        let records = drops.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).collect::<Vec<_>>();
        for (path, value) in [("$.tools[0]", json!({"type":"web_search_preview_2025_03_11"})), ("$.tool_choice", json!({"type":"web_search_preview_2025_03_11"}))] {
            assert!(records.iter().any(|record| record["target_protocol"] == "openai_chat" && record["json_path"] == path && record["canonical_value"] == value && record["request_id"].as_str().is_some_and(|id| !id.is_empty())), "missing scoped omission {path}: {records:?}");
        }

    }).catch_unwind().await;
    server.shutdown().await;
    let _ = ordinary_shutdown.send(());
    let _ = legacy_shutdown.send(());
    timeout(Duration::from_secs(5), ordinary_task)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(5), async {
        while legacy_requests.recv().await.is_some() {}
    })
    .await
    .unwrap();
    for address in addresses.into_iter().chain([ordinary_addr]) {
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .expect("owned listener released");
        drop(listener);
    }
    if let Err(failure) = outcome {
        std::panic::resume_unwind(failure);
    }
}

#[tokio::test]
async fn responses_latest_tool_batch_selects_tools_instead_of_stale_search() {
    let _guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "latest-tool-batch-fixture");
    let completion = serde_json::to_vec(&json!({
        "id":"batch_response","object":"chat.completion","model":"tool-wire",
        "choices":[{"index":0,"message":{"role":"assistant","content":"latest batch accepted"},
                    "finish_reason":"stop"}]
    }))
    .unwrap();
    let (tools_url, mut tool_captures, tools_shutdown) =
        start_controlled_terminal_upstream_with_body(
            StatusCode::OK,
            "application/json",
            completion.clone(),
        )
        .await;
    let (search_url, mut search_captures, search_shutdown) =
        start_controlled_terminal_upstream_with_body(
            StatusCode::OK,
            "application/json",
            completion,
        )
        .await;
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        &tools_url,
        "openai_chat",
        Some(&search_url),
    );
    let fallback = manifest.providers.get_mut("fallback").unwrap();
    fallback.provider_type = "openai_chat".into();
    fallback
        .interfaces
        .get_mut("default")
        .unwrap()
        .provider_type = "openai_chat".into();
    let group = manifest.route_groups.get_mut("default").unwrap();
    group.pools.remove("client_test");
    let template = group.pools["default"].clone();
    for (pool_id, provider) in [("tools", "test"), ("search", "fallback")] {
        let mut pool = template.clone();
        pool.id = pool_id.into();
        pool.targets
            .retain(|target| target.provider.as_deref() == Some(provider));
        pool.match_rule = Some(routecodex_v3_config::V3RoutePoolMatchManifest {
            precedence: 10,
            entry_protocol: None,
            models: Vec::new(),
            required_capabilities: Vec::new(),
            min_input_tokens: None,
            max_input_tokens: None,
        });
        group.pools.insert(pool_id.into(), pool);
    }
    manifest.debug.snapshots = false;
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
    let response = client
        .post(&endpoint)
        .json(&json!({"model":"test","stream":false,"input":[
            {"role":"user","content":"check this"},
            {"type":"function_call","name":"list_files","call_id":"call_old","arguments":"{}"},
            {"type":"function_call_output","call_id":"call_old","output":"directory listing"},
            {"type":"function_call","name":"tool_fresh","call_id":"call_fresh","arguments":"{}"},
            {"type":"function_call_output","call_id":"call_fresh","output":"new tool result"}
        ]}))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let output = response.text().await.unwrap();
    let parallel = client
        .post(&endpoint)
        .json(&json!({"model":"test","stream":false,"input":[
            {"role":"user","content":"check this"},
            {"type":"function_call","name":"list_files","call_id":"call_search","arguments":"{}"},
            {"type":"function_call_output","name":"standalone","output":"independent"},
            {"type":"function_call","name":"tool_fresh","call_id":"call_fresh","arguments":"{}"},
            {"type":"function_call_output","call_id":"call_search","output":"parallel directory listing"},
            {"type":"function_call_output","call_id":"call_fresh","output":"parallel result"}
        ]}))
        .timeout(Duration::from_secs(10))
        .send().await.unwrap();
    let parallel_status = parallel.status();
    let parallel_output = parallel.text().await.unwrap();
    server.shutdown().await;
    let _ = tools_shutdown.send(());
    let _ = search_shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
    assert_eq!(status, StatusCode::OK, "{output}");
    assert!(output.contains("latest batch accepted"));
    assert_eq!(parallel_status, StatusCode::OK, "{parallel_output}");
    assert!(parallel_output.contains("latest batch accepted"));
    let parallel_wire = search_captures.try_recv().unwrap().body.to_string();
    assert!(parallel_wire.contains("parallel directory listing"));
    assert!(parallel_wire.contains("parallel result"));
    assert!(
        search_captures.try_recv().is_err(),
        "only the parallel search case may select search"
    );
    let wire = tool_captures.try_recv().unwrap().body.to_string();
    assert!(wire.contains("call_old") && wire.contains("directory listing"));
    assert!(wire.contains("call_fresh") && wire.contains("new tool result"));
    assert!(
        tool_captures.try_recv().is_err(),
        "the tools provider must succeed on its first attempt"
    );
}

#[path = "support/image_input_blackbox.rs"]
mod image_input_blackbox;

#[tokio::test]
async fn estimated_turn_filter_respects_chat_compact_purpose_and_gemini_default_role() {
    let _guard = TEST_LOCK.lock().await;
    let _home = TestHomeGuard::new("estimated-turn-cross-protocol");
    std::env::set_var("V3_SNAPALL_MATRIX_KEY", "estimated-turn-fixture");
    let (upstream, mut captures, shutdown) = start_controlled_snapall_upstream().await;
    let mut manifest = snapall_all_protocols_manifest(free_port(), free_port(), &upstream);
    for server in manifest.servers.values_mut() {
        server.direct_model_backup_to_default = false;
    }
    set_snapall_entry_protocol_modes(&mut manifest, V3EntryProtocolExecutionMode::Direct);
    for (provider, model) in [("chat_ok", "chat-wire"), ("gemini_ok", "gemini-wire")] {
        manifest
            .providers
            .get_mut(provider)
            .unwrap()
            .models
            .get_mut(model)
            .unwrap()
            .exclude_at_estimated_turns = std::num::NonZeroU64::new(99);
    }
    // The pinned `provider.model` identity is the unit under test: with the #856
    // default backup tier still enabled the `default` pool's `responses_ok`
    // target silently re-admits a request whose pinned identity was filtered.
    for server in manifest.servers.values_mut() {
        server.direct_model_backup_to_default = false;
    }
    let (limited_url, mut limited, limited_shutdown) =
        start_controlled_terminal_upstream_with_body(
            StatusCode::BAD_REQUEST,
            "application/json",
            br#"{"error":{"code":"session_turn_limit_exceeded","message":"105 model turns"}}"#
                .to_vec(),
        )
        .await;
    let mut limited_provider = manifest.providers["chat_ok"].clone();
    limited_provider.id = "chat_limited".into();
    limited_provider.base_url = limited_url.clone();
    limited_provider
        .interfaces
        .get_mut("default")
        .unwrap()
        .base_url = limited_url;
    manifest
        .providers
        .insert(limited_provider.id.clone(), limited_provider);
    let group = manifest.route_groups.get_mut("default").unwrap();
    let mut compact = group.pools["default"].clone();
    compact.id = "compact".into();
    compact.route_object = Some("compact".into());
    compact.targets[0].provider = Some("chat_ok".into());
    compact.targets[0].model = Some("chat-wire".into());
    group.compact_route_object = compact.route_object.clone();
    group.pools.insert(compact.id.clone(), compact);
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let chat_history: Vec<_> = (0..100).map(|index| {
        json!({"role": if index % 2 == 0 { "assistant" } else { "user" }, "content": format!("chat {index}")})
    }).collect();
    let chat_body = json!({"model":"chat_ok.chat-wire","messages":chat_history,"stream":false});
    let chat_url = format!("{base}/v1/chat/completions");
    assert!(client
        .post(&chat_url)
        .json(&chat_body)
        .send()
        .await
        .is_err());
    assert!(captures.try_recv().is_err());
    let compact = client
        .post(&chat_url)
        .header("x-routecodex-request-purpose", "compaction")
        .json(&chat_body)
        .send()
        .await
        .unwrap();
    assert_eq!(compact.status(), StatusCode::OK);
    assert!(compact
        .text()
        .await
        .unwrap()
        .contains("controlled chat JSON"));
    let capture = captures
        .try_recv()
        .expect("Chat compact must reach its provider");
    assert_eq!(
        capture.body["messages"].as_array().unwrap().len(),
        chat_history.len()
    );
    let limited_request = json!({
        "model":"chat_limited.chat-wire",
        "messages":[{"role":"user","content":"ordinary limited chat request"}],"stream":false
    });
    let ordinary = || {
        client
            .post(&chat_url)
            .header("x-session-id", "aux-compact-fixture")
            .json(&limited_request)
    };
    let response = ordinary().send().await.expect("final HTTP 400 projection");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "session_turn_limit_exceeded");
    // The provider's explicit session-turn-limit error forbids another send
    // until a successful compaction clears the session restriction.
    assert!(limited.try_recv().is_ok());
    assert!(limited.try_recv().is_err());
    for (current, expected_dispatch) in [
        ("turn-limit-content-filter", false),
        ("turn-limit-good-summary", true),
    ] {
        let response = client.post(&chat_url)
            .header("x-session-id", "aux-compact-fixture")
            .header("x-routecodex-request-purpose", "compaction")
            .json(&json!({"model":"chat_ok.chat-wire","messages":[{"role":"user","content":current}],"stream":false}))
            .send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = response.json::<Value>().await.unwrap();
        let expected_reason = if expected_dispatch {
            "stop"
        } else {
            "content_filter"
        };
        assert_eq!(response["choices"][0]["finish_reason"], expected_reason);
        assert!(captures.try_recv().is_ok());
        let ordinary_response = ordinary().send().await;
        if expected_dispatch {
            let response = ordinary_response.expect("final HTTP 400 projection");
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body: Value = response.json().await.unwrap();
            assert_eq!(body["error"]["code"], "session_turn_limit_exceeded");
            assert!(limited.try_recv().is_ok());
            assert!(limited.try_recv().is_err());
        } else {
            assert!(ordinary_response.is_err());
            assert!(limited.try_recv().is_err());
        }
    }

    let gemini_url = format!("{base}/v1beta/models/gemini_ok.gemini-wire:generateContent");
    for explicit_user_role in [false, true] {
        for count in [98, 99] {
            let mut contents: Vec<_> = (0..count)
                .map(|index| {
                    let mut message = json!({"parts":[{"text":format!("gemini {index}")}]});
                    if index % 2 == 0 {
                        if explicit_user_role {
                            message["role"] = json!("user");
                        }
                    } else {
                        message["role"] = json!("model");
                    }
                    message
                })
                .collect();
            contents.push(json!({"role":"user","parts":[{"text":"current user turn"}]}));
            let response = client
                .post(&gemini_url)
                .json(&json!({"contents":contents}))
                .send()
                .await;
            if count == 98 {
                assert_eq!(response.unwrap().status(), StatusCode::OK);
                assert!(captures.try_recv().is_ok());
            } else {
                assert!(response.is_err(), "roleless input bypassed the turn limit");
                assert!(captures.try_recv().is_err());
            }
        }
    }
    server.shutdown().await;
    let _ = shutdown.send(());
    let _ = limited_shutdown.send(());
}

#[tokio::test]
async fn responses_nonmatching_turn_limit_witnesses_do_not_block_the_provider() {
    let _guard = TEST_LOCK.lock().await;
    let _home = TestHomeGuard::new("nonmatching-turn-limit");
    std::env::set_var("V3_P6_TEST_KEY", "nonmatching-turn-limit-fixture");
    for relay in [false, true] {
        for (status, body) in [
            (
                StatusCode::BAD_REQUEST,
                r#"{"error":{"code":"another_code","message":"session_turn_limit_exceeded"}}"#,
            ),
            (
                StatusCode::BAD_REQUEST,
                r#"{"error":{"code":"session_turn_limit_exceeded""#,
            ),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                r#"{"error":{"code":"session_turn_limit_exceeded"}}"#,
            ),
            (
                StatusCode::OK,
                r#"{"id":"resp_content","status":"completed","output_text":"session_turn_limit_exceeded","output":[{"type":"output_text","text":"session_turn_limit_exceeded"}]}"#,
            ),
        ] {
            let (primary_url, mut primary, primary_shutdown) =
                start_controlled_terminal_upstream_with_body(
                    status,
                    "application/json",
                    body.as_bytes().to_vec(),
                )
                .await;
            let (fallback_url, mut fallback, fallback_shutdown) =
                start_controlled_responses_relay_upstream().await;
            let mut manifest = responses_provider_protocol_manifest_with_primary_options(
                free_port(),
                free_port(),
                &primary_url,
                "responses",
                Some(&fallback_url),
                "",
                relay,
            );
            let provider = manifest.providers.get_mut("test").unwrap();
            provider.health.as_mut().unwrap().enabled = true;
            if let Some(responses) = &mut provider.responses {
                responses.streaming = routecodex_v3_config::V3StreamingPolicy::Client;
                provider.interfaces.get_mut("default").unwrap().responses = Some(responses.clone());
            }
            let server = spawn_v3_server_aggregate(manifest).await.unwrap();
            let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap();
            for _ in 0..2 {
                let result = client
                    .post(&endpoint)
                    .header("x-session-id", "nonmatching-witness")
                    .json(&json!({"model":"client-test","input":"ordinary","stream":false}))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(result.status(), StatusCode::OK);
                assert!(primary.try_recv().is_ok(), "relay={relay} status={status}");
                assert_eq!(fallback.try_recv().is_ok(), status != StatusCode::OK);
            }
            server.shutdown().await;
            let _ = primary_shutdown.send(());
            let _ = fallback_shutdown.send(());
        }
    }
}

#[tokio::test]
async fn responses_session_turn_limit_skips_every_key_until_compact() {
    let _guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("session-turn-limit");
    std::env::set_var("V3_P6_TEST_KEY", "session-turn-limit-fixture");
    for relay in [false, true] {
        let (primary_url, mut primary, primary_shutdown) =
            start_controlled_terminal_upstream_with_body(
                StatusCode::BAD_REQUEST,
                "application/json",
                br#"{"error":{"code":"session_turn_limit_exceeded","message":"105 model turns"}}"#
                    .to_vec(),
            )
            .await;
        let (fallback_url, mut fallback, fallback_shutdown) =
            start_controlled_responses_relay_upstream().await;
        let (compact_url, mut compact_upstream, compact_shutdown) =
            start_controlled_terminal_upstream_with_body_when(
                StatusCode::OK,
                "application/json",
                br#"{"id":"cmp_fixture","object":"response.compaction","output":[{"type":"compaction","encrypted_content":"opaque-fixture-summary"}]}"#.to_vec(),
                |body| body.to_string().contains("compact-success"),
            ).await;
        let mut manifest = responses_provider_protocol_manifest_with_primary_options(
            free_port(),
            free_port(),
            &primary_url,
            "responses",
            Some(&fallback_url),
            "exclude_at_estimated_turns = 99",
            relay,
        );
        for server in manifest.servers.values_mut() {
            server.direct_model_backup_to_default = false;
        }
        let auth = &mut manifest.providers.get_mut("test").unwrap().auth;
        let mut sibling = auth.entries[0].clone();
        sibling.alias = "sibling".into();
        auth.entries.push(sibling);
        manifest
            .providers
            .get_mut("test")
            .unwrap()
            .health
            .as_mut()
            .unwrap()
            .enabled = true;
        // The explicit `test.test` pin is the unit under test: the #856 default
        // backup tier would silently re-admit the `default` pool's sibling key
        // and fallback provider after the pinned identity is exhausted.
        for server in manifest.servers.values_mut() {
            server.direct_model_backup_to_default = false;
        }
        let mut compact_provider = manifest.providers["fallback"].clone();
        compact_provider.id = "compact_fixture".into();
        compact_provider.base_url = compact_url.clone();
        compact_provider
            .interfaces
            .get_mut("default")
            .unwrap()
            .base_url = compact_url;
        compact_provider.responses = manifest.providers["test"].responses.clone();
        if let Some(responses) = &mut compact_provider.responses {
            responses.streaming = routecodex_v3_config::V3StreamingPolicy::Client;
        }
        compact_provider
            .interfaces
            .get_mut("default")
            .unwrap()
            .responses = compact_provider.responses.clone();
        manifest
            .providers
            .insert(compact_provider.id.clone(), compact_provider);
        let group = manifest.route_groups.get_mut("default").unwrap();
        for pool in group.pools.values_mut() {
            let mut sibling = pool.targets[0].clone();
            sibling.key = Some("sibling".into());
            pool.targets.insert(1, sibling);
        }
        let mut compact_pool = group.pools["client_test"].clone();
        compact_pool.id = "compact".into();
        compact_pool.route_object = Some("fixture-compact".into());
        let mut compact_target = compact_pool.targets.pop().unwrap();
        compact_target.provider = Some("compact_fixture".into());
        compact_pool.targets = vec![compact_target];
        group.compact_route_object = compact_pool.route_object.clone();
        group.pools.insert(compact_pool.id.clone(), compact_pool);
        let server = spawn_v3_server_aggregate(manifest).await.unwrap();
        let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let final_pin =
            || {
                client.post(&endpoint)
            .header("x-session-id", "final-turn-limit")
            .json(&json!({"model":"test.test","input":"ordinary pinned request","stream":false}))
            };
        let response = final_pin()
            .send()
            .await
            .expect("final pinned turn-limit HTTP witness");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "session_turn_limit_exceeded"
        );
        assert!(primary.try_recv().is_ok());
        assert!(
            primary.try_recv().is_err(),
            "final provider retried a sibling key"
        );
        assert!(
            final_pin().send().await.is_err(),
            "pre-dispatch exhaustion reused an old witness"
        );
        assert!(primary.try_recv().is_err());
        assert!(fallback.try_recv().is_err());
        for (session, expected_primary) in [
            ("blocked-turn-limit", true),
            ("blocked-turn-limit", false),
            ("independent-turn-limit", true),
        ] {
            let body = client
                .post(&endpoint)
                .header("x-session-id", session)
                .json(&json!({"model":"client-test","input":"short request","stream":false}))
                .send()
                .await
                .unwrap();
            assert_eq!(
                body.status(),
                StatusCode::OK,
                "relay={relay} session={session}"
            );
            assert_eq!(body.json::<Value>().await.unwrap()["status"], "completed");
            assert!(fallback.try_recv().is_ok());
            assert_eq!(
                primary.try_recv().is_ok(),
                expected_primary,
                "relay={relay} session={session}"
            );
            assert!(
                primary.try_recv().is_err(),
                "sibling key was tried for {session}"
            );
        }
        let pin = client
            .post(&endpoint)
            .header("x-session-id", "blocked-turn-limit")
            .json(&json!({"model":"test.test","input":"short request","stream":false}))
            .send()
            .await;
        assert!(
            pin.is_err(),
            "a blocked explicit pin must never send: {pin:?}"
        );
        assert!(primary.try_recv().is_err());
        assert!(fallback.try_recv().is_err());
        for (marker, expected_status, expected_primary) in [
            ("compact-failure", StatusCode::BAD_REQUEST, false),
            ("compact-success", StatusCode::OK, true),
        ] {
            let compact = client
                .post(format!("{endpoint}/compact"))
                .header("x-session-id", "blocked-turn-limit")
                .json(&json!({"model":"client-test","input":marker,"stream":false}))
                .send()
                .await;
            if expected_primary {
                let compact = compact.expect("compact success must complete");
                assert_eq!(
                    compact.status(),
                    expected_status,
                    "relay={relay} purpose={marker}"
                );
                let compact_body = compact.json::<Value>().await.unwrap();
                assert_eq!(
                    compact_body["output"][0]["encrypted_content"], "opaque-fixture-summary",
                    "relay={relay} compact body={compact_body}"
                );
            } else {
                assert_eq!(compact.unwrap().status(), StatusCode::BAD_REQUEST);
            }
            let compact_capture = compact_upstream
                .try_recv()
                .expect("compact did not reach its declared upstream");
            assert_eq!(
                compact_capture.request_path.as_deref(),
                Some("/v1/responses/compact")
            );
            let ordinary = client
                .post(&endpoint)
                .header("x-session-id", "blocked-turn-limit")
                .json(&json!({"model":"client-test","input":"after compact","stream":false}))
                .send()
                .await
                .unwrap();
            assert_eq!(ordinary.status(), StatusCode::OK);
            assert!(fallback.try_recv().is_ok());
            assert_eq!(
                primary.try_recv().is_ok(),
                expected_primary,
                "relay={relay} purpose={marker}"
            );
            assert!(primary.try_recv().is_err());
        }
        for stream in [false, true] {
            let session_id = format!("auxiliary-responses-conversation-{stream}");
            let auxiliary_pin = || {
                client.post(&endpoint)
                .header("x-session-id", &session_id)
                .json(&json!({"model":"test.test","input":"limited auxiliary session","stream":false}))
            };
            assert_eq!(
                auxiliary_pin().send().await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
            assert!(primary.try_recv().is_ok());
            for marker in [
                "turn-limit-refusal-summary",
                "turn-limit-invisible-summary",
                "turn-limit-good-responses-summary",
            ] {
                let compact = client
                    .post(&endpoint)
                    .header("x-session-id", &session_id)
                    .header("x-routecodex-request-purpose", "compaction")
                    .json(&json!({"model":"client-test","input":marker,"stream":stream,
                        "tools":[{"type":"function","name":"lookup_weather","parameters":{"type":"object"}}]
                    }))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(compact.status(), StatusCode::OK);
                let compact_body = if stream {
                    compact
                        .text()
                        .await
                        .unwrap()
                        .lines()
                        .filter_map(|line| line.strip_prefix("data: "))
                        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
                        .find(|event| event["type"] == "response.completed")
                        .expect("compaction SSE must deliver its terminal response")["response"]
                        .clone()
                } else {
                    compact.json().await.unwrap()
                };
                assert_eq!(compact_body["status"], "completed");
                let output = compact_body["output"].as_array().unwrap();
                let parts: Vec<_> = output
                    .iter()
                    .flat_map(|item| item["content"].as_array().into_iter().flatten())
                    .collect();
                match marker {
                    "turn-limit-refusal-summary" => {
                        assert!(
                            parts.iter().any(|part| part["type"] == "refusal"
                                && part["refusal"] == "No usable summary"),
                            "{compact_body}"
                        );
                        assert!(
                            parts
                                .iter()
                                .any(|part| part["type"] == "output_text"
                                    && part["text"] == "Some text"),
                            "{compact_body}"
                        );
                    }
                    "turn-limit-invisible-summary" => {
                        assert!(
                            output.iter().any(|item| item["type"] == "function_call"
                                && item["call_id"] == "invisible_summary_call"),
                            "{compact_body}"
                        );
                    }
                    _ => assert!(
                        parts.iter().any(|part| part["type"] == "output_text"
                            && part["text"] == "Completed compact summary"),
                        "{compact_body}"
                    ),
                }
                let dispatched = compact_upstream.try_recv().unwrap();
                assert_eq!(dispatched.request_path.as_deref(), Some("/v1/responses"));
                assert_eq!(dispatched.body["stream"], stream);
                let next = auxiliary_pin().send().await;
                if marker == "turn-limit-good-responses-summary" {
                    assert_eq!(next.unwrap().status(), StatusCode::BAD_REQUEST);
                    assert!(primary.try_recv().is_ok());
                } else {
                    assert!(
                        next.is_err(),
                        "invalid compact result cleared the block: relay={relay} stream={stream} purpose={marker}"
                    );
                    assert!(primary.try_recv().is_err());
                }
            }
        }
        // There are two keys. These independent failures exceed the normal
        // cooldown threshold for both keys if exact turn-limit failures are
        // recorded as ordinary provider failures.
        for i in 0..24 {
            let pinned = client.post(&endpoint)
                .header("x-session-id", format!("health-final-{i}"))
                .json(&json!({"model":"test.test","input":"final error health control","stream":false}))
                .send().await;
            assert_eq!(pinned.unwrap().status(), StatusCode::BAD_REQUEST);
            assert!(primary.try_recv().is_ok());
            assert!(primary.try_recv().is_err());
            let recovered = client.post(&endpoint)
                .header("x-session-id", format!("health-successor-{i}"))
                .json(&json!({"model":"client-test","input":"successor health control","stream":false}))
                .send().await.unwrap();
            assert_eq!(recovered.status(), StatusCode::OK);
            assert!(
                primary.try_recv().is_ok(),
                "an exact rejection affected provider health"
            );
            assert!(primary.try_recv().is_err());
            assert!(fallback.try_recv().is_ok());
        }
        server.shutdown().await;
        let _ = primary_shutdown.send(());
        let _ = fallback_shutdown.send(());
        let _ = compact_shutdown.send(());
    }
}

#[tokio::test]
async fn responses_active_key_turn_limit_preserves_failure_and_compact_boundaries() {
    use std::sync::atomic::{AtomicU64, Ordering};
    #[derive(Debug)]
    struct Clock(AtomicU64);
    impl routecodex_v3_runtime::V3ProviderHealthObservationClock for Clock {
        fn now_epoch_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    let _guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("active-session-turn-limit");
    std::env::set_var("V3_P6_TEST_KEY", "active-turn-primary");
    std::env::set_var("V3_TURN_SIBLING_KEY", "active-turn-sibling");
    std::env::set_var("V3_TURN_INACTIVE_KEY", "active-turn-inactive");
    for relay in [false, true] {
        let (primary_url, mut primary, primary_shutdown) =
            start_controlled_terminal_upstream_with_body(
                StatusCode::BAD_REQUEST,
                "application/json",
                br#"{"error":{"code":"session_turn_limit_exceeded"}}"#.to_vec(),
            )
            .await;
        let (fallback_url, mut fallback, fallback_shutdown) =
            start_controlled_responses_relay_upstream().await;
        let (compact_url, mut compact_upstream, compact_shutdown) =
            start_controlled_terminal_upstream_with_body_when(
                StatusCode::OK, "application/json",
                br#"{"id":"cmp_active","object":"response.compaction","output":[{"type":"compaction","encrypted_content":"active-summary"}]}"#.to_vec(),
                |body| body.to_string().contains("compact-success"),
            ).await;
        let mut manifest = responses_provider_protocol_manifest_with_primary_options(
            free_port(),
            free_port(),
            &primary_url,
            "responses",
            Some(&fallback_url),
            "exclude_at_estimated_turns = 99",
            relay,
        );
        enable_turn_limit_active_keys(&mut manifest);
        let health = manifest
            .providers
            .get_mut("test")
            .unwrap()
            .health
            .as_mut()
            .unwrap();
        health.enabled = true;
        let health = health.clone();
        manifest.providers.get_mut("fallback").unwrap().health = Some(health);
        let mut compact_provider = manifest.providers["fallback"].clone();
        compact_provider.id = "compact_fixture".into();
        compact_provider.base_url = compact_url.clone();
        compact_provider
            .interfaces
            .get_mut("default")
            .unwrap()
            .base_url = compact_url;
        manifest
            .providers
            .insert(compact_provider.id.clone(), compact_provider);
        let group = manifest.route_groups.get_mut("default").unwrap();
        let mut compact_pool = group.pools["client_test"].clone();
        compact_pool.id = "compact".into();
        compact_pool.route_object = Some("active-compact".into());
        let mut compact_target = compact_pool.targets.last().unwrap().clone();
        compact_target.provider = Some("compact_fixture".into());
        compact_pool.targets = vec![compact_target];
        compact_pool.active_keys.as_mut().unwrap().members =
            vec![routecodex_v3_config::V3ActiveKeyMember {
                provider: "compact_fixture".into(),
                alias: "key".into(),
            }];
        group.compact_route_object = compact_pool.route_object.clone();
        group.pools.insert(compact_pool.id.clone(), compact_pool);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let clock = Arc::new(Clock(AtomicU64::new(now)));
        let server = routecodex_v3_server::spawn_v3_server_aggregate_with_health_observation_clock(
            manifest,
            clock.clone(),
        )
        .await
        .unwrap();
        let base = format!("http://{}", server.listeners[0].addr);
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        for provider in ["test", "fallback"] {
            client
                .post(format!("{base}/_routecodex/health/cooldown-pool/add"))
                .json(
                    &json!({"provider_id":provider,"interface_id":"default","auth_alias":"key",
                    "model_id":"test","kind":"probe","duration_ms":3600000}),
                )
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
        }
        let health_status = || client.get(format!("{base}/_routecodex/health/cooldown-pool"));
        let health: Value = health_status().send().await.unwrap().json().await.unwrap();
        let due = health["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["until_ms"].as_u64().unwrap())
            .max()
            .unwrap();
        clock.0.store(due, Ordering::SeqCst);
        let health: Value = health_status().send().await.unwrap().json().await.unwrap();
        let primary_health = health["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["provider_id"] == "test")
            .unwrap()
            .clone();
        let ordinary = |session: String| {
            client.post(format!("{base}/v1/responses"))
            .header("x-session-id", session)
            .json(&json!({"model":"client-test","input":"ordinary active request","stream":false}))
        };
        let compact = |marker: &str| {
            client
                .post(format!("{base}/v1/responses/compact"))
                .header("x-session-id", "active-limit-0")
                .json(&json!({"model":"client-test","input":marker,"stream":false}))
        };
        // Four distinct actual failures, interleaved with filtered requests.
        // A duplicate charge or same-key retry would hold A before the fourth.
        for index in 0..4 {
            let response = ordinary(format!("active-limit-{index}"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "relay={relay}");
            response.bytes().await.unwrap();
            let sent = primary.try_recv().expect("one real primary failure");
            assert_eq!(
                sent.authorization.as_deref(),
                Some("Bearer active-turn-primary")
            );
            assert!(
                primary.try_recv().is_err(),
                "same key, sibling or inactive key retried"
            );
            assert!(fallback.try_recv().is_ok());
            let health: Value = health_status().send().await.unwrap().json().await.unwrap();
            let entries = health["entries"].as_array().unwrap();
            let retained = entries
                .iter()
                .find(|entry| entry["provider_id"] == "test")
                .unwrap();
            for field in [
                "until_ms",
                "failure_count",
                "probe_failure_count",
                "next_probe_at_ms",
                "state",
                "kind",
                "reason",
            ] {
                assert_eq!(
                    retained[field], primary_health[field],
                    "exact400 changed health {field}: {health}"
                );
            }
            assert!(
                !entries
                    .iter()
                    .any(|entry| entry["provider_id"] == "fallback"),
                "successor must complete its own business trial: {health}"
            );
            for _ in 0..4 {
                let response = ordinary("active-limit-0".into()).send().await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                response.bytes().await.unwrap();
                assert!(
                    primary.try_recv().is_err(),
                    "restricted Provider dispatched"
                );
                assert!(fallback.try_recv().is_ok());
            }
            let status: Value = client
                .get(format!("{base}/_routecodex/selection/active-keys"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            let pool = status["pools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|pool| pool["pool_id"] == "default")
                .unwrap();
            assert_eq!(
                pool["held"].as_array().unwrap().len(),
                usize::from(index == 3),
                "{status}"
            );
            if index == 3 {
                assert_eq!(pool["held"][0]["auth_alias"], "key");
            }
        }
        // Prime three independent failures, then let success reset the streak.
        for _ in 0..3 {
            let response = compact("compact-failure").send().await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert!(compact_upstream.try_recv().is_ok());
            assert!(compact_upstream.try_recv().is_err());
        }
        let completed: Value = compact("compact-success")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            completed["output"][0]["encrypted_content"],
            "active-summary"
        );
        let sent = compact_upstream.try_recv().unwrap();
        assert_eq!(sent.request_path.as_deref(), Some("/v1/responses/compact"));
        let response = ordinary("active-limit-0".into()).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.bytes().await.unwrap();
        let sent = primary
            .try_recv()
            .expect("compact restored Provider eligibility");
        assert_eq!(
            sent.authorization.as_deref(),
            Some("Bearer active-turn-sibling"),
            "compact released the held key"
        );
        assert!(primary.try_recv().is_err());
        assert!(fallback.try_recv().is_ok());
        let released: Value = client
            .post(format!("{base}/_routecodex/selection/active-keys/release"))
            .json(
                &json!({"routing_group_id":"default","pool_id":"default","provider_id":"test",
                "interface_id":"default","model_id":"test","auth_alias":"key"}),
            )
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(released["released"], true);
        let response = ordinary("active-limit-0".into()).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.bytes().await.unwrap();
        assert!(
            primary.try_recv().is_err(),
            "release cleared the conversation restriction"
        );
        assert!(fallback.try_recv().is_ok());
        let response = compact("compact-failure").send().await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(compact_upstream.try_recv().is_ok());
        assert!(compact_upstream.try_recv().is_err());
        let status: Value = client
            .get(format!("{base}/_routecodex/selection/active-keys"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let compact_pool = status["pools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|pool| pool["pool_id"] == "compact")
            .unwrap();
        assert_eq!(
            compact_pool["held"],
            json!([]),
            "compact success did not reset active failure feedback"
        );
        server.shutdown().await;
        let _ = primary_shutdown.send(());
        let _ = fallback_shutdown.send(());
        let _ = compact_shutdown.send(());
    }
}

fn enable_turn_limit_active_keys(manifest: &mut routecodex_v3_config::V3Config05ManifestPublished) {
    use routecodex_v3_config::{
        V3ActiveKeyFailureAction, V3ActiveKeyMember, V3ActiveKeyPolicy, V3SelectionStrategy,
    };
    let auth = &mut manifest.providers.get_mut("test").unwrap().auth;
    for (alias, env) in [
        ("sibling", "V3_TURN_SIBLING_KEY"),
        ("inactive", "V3_TURN_INACTIVE_KEY"),
    ] {
        let mut entry = auth.entries[0].clone();
        entry.alias = alias.into();
        entry.env = Some(env.into());
        auth.entries.push(entry);
    }
    for pool in manifest
        .route_groups
        .get_mut("default")
        .unwrap()
        .pools
        .values_mut()
    {
        let primary = pool.targets[0].clone();
        for alias in ["sibling", "inactive"] {
            let mut target = primary.clone();
            target.key = Some(alias.into());
            pool.targets.insert(1, target);
        }
        pool.selection.strategy = V3SelectionStrategy::ActiveQueue;
        pool.active_keys = Some(V3ActiveKeyPolicy {
            members: [("test", "key"), ("test", "sibling"), ("fallback", "key")]
                .into_iter()
                .map(|(provider, alias)| V3ActiveKeyMember {
                    provider: provider.into(),
                    alias: alias.into(),
                })
                .collect(),
            retries: 3,
            on_failure: V3ActiveKeyFailureAction::Hold,
        });
    }
}

#[tokio::test]
async fn responses_estimated_turn_filter_applies_per_request() {
    let _guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("estimated-turn-filter");
    std::env::set_var("V3_P6_TEST_KEY", "estimated-turn-filter-fixture");
    std::env::set_var("V3_TURN_SIBLING_KEY", "estimated-turn-sibling");
    std::env::set_var("V3_TURN_INACTIVE_KEY", "estimated-turn-inactive");
    for relay in [false, true] {
        for active in [false, true] {
            assert_estimated_turn_filter_through_responses(relay, active).await;
        }
        assert_estimated_turn_filter_on_real_tool_followup(relay).await;
    }
}

async fn assert_estimated_turn_filter_on_real_tool_followup(relay: bool) {
    let (primary_url, mut primary, primary_shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    let (fallback_url, mut fallback, fallback_shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    let mut manifest = responses_provider_protocol_manifest_with_primary_options(
        free_port(),
        free_port(),
        &primary_url,
        "responses",
        Some(&fallback_url),
        "exclude_at_estimated_turns = 99",
        relay,
    );
    if relay {
        let primary_responses = manifest.providers.get_mut("test").unwrap();
        primary_responses.responses.as_mut().unwrap().streaming =
            routecodex_v3_config::V3StreamingPolicy::Client;
        primary_responses
            .interfaces
            .get_mut("default")
            .unwrap()
            .responses = primary_responses.responses.clone();
    }
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let mut history: Vec<_> = (0..97).map(|i| {
        json!({"role": if i % 2 == 0 { "user" } else { "assistant" }, "content": format!("history {i}")})
    }).collect();
    history.push(json!({"role":"user","content":"Get the weather for Paris."}));
    let tools = json!([{"type":"function","name":"lookup_weather","parameters":{
        "type":"object","properties":{"city":{"type":"string"}},"required":["city"]
    }}]);
    let first = client
        .post(&endpoint)
        .header("x-session-id", "turn-limit-tool-followup")
        .json(&json!({"model":"client-test","input":history,"tools":tools,"stream":false}))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first: Value = first.json().await.unwrap();
    let call = first["output"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call")
        .unwrap();
    assert_eq!(call["name"], "lookup_weather");
    let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args, json!({"city":"Paris"}));
    assert!(primary.try_recv().is_ok());
    assert!(fallback.try_recv().is_err());

    let call_id = call["call_id"].as_str().unwrap();
    let result = execute_turn_limit_fixture_tool(call["name"].as_str().unwrap(), &args);
    history.push(call.clone());
    history.push(json!({"type":"function_call_output","call_id":call_id,"output":result}));
    let followup = client
        .post(&endpoint)
        .header("x-session-id", "turn-limit-tool-followup")
        .json(&json!({"model":"client-test","input":history,"tools":tools,"stream":false}))
        .send()
        .await
        .unwrap();
    assert_eq!(followup.status(), StatusCode::OK);
    let followup: Value = followup.json().await.unwrap();
    assert_eq!(followup["output_text"], "RCCV3_BODY_METADATA_TURN2_OK");
    assert!(
        primary.try_recv().is_err(),
        "estimated limit must exclude the first provider"
    );
    let wire = fallback
        .try_recv()
        .expect("follow-up must reach the eligible provider");
    let input = wire.body["input"].as_array().unwrap();
    let forwarded = input
        .iter()
        .find(|item| item["type"] == "function_call" && item["call_id"] == call_id)
        .unwrap();
    assert_eq!(forwarded["name"], call["name"]);
    assert_eq!(forwarded["arguments"], call["arguments"]);
    let forwarded_result = input
        .iter()
        .find(|item| item["type"] == "function_call_output" && item["call_id"] == call_id)
        .unwrap();
    assert_eq!(forwarded_result["output"], result);
    server.shutdown().await;
    let _ = primary_shutdown.send(());
    let _ = fallback_shutdown.send(());
}

fn execute_turn_limit_fixture_tool(name: &str, args: &Value) -> String {
    let readings = [("Paris", 18), ("London", 15)];
    match (name, args["city"].as_str()) {
        ("lookup_weather", Some(city)) => {
            let (_, degrees) = readings
                .iter()
                .find(|(known_city, _)| *known_city == city)
                .expect("fixture weather lookup must receive a known city");
            format!("{city}: {degrees} C")
        }
        _ => panic!("unexpected fixture tool call {name}"),
    }
}

async fn assert_estimated_turn_filter_through_responses(relay: bool, active: bool) {
    let (primary_url, mut primary, primary_shutdown) =
        start_controlled_responses_relay_upstream().await;
    let (fallback_url, mut fallback, fallback_shutdown) =
        start_controlled_responses_relay_upstream().await;
    let mut manifest = responses_provider_protocol_manifest_with_primary_options(
        free_port(),
        free_port(),
        &primary_url,
        "responses",
        Some(&fallback_url),
        "exclude_at_estimated_turns = 99",
        relay,
    );
    for server in manifest.servers.values_mut() {
        server.direct_model_backup_to_default = false;
    }
    manifest.debug.snapshots = false;
    // An explicit `provider.model` pin must stay the only candidate: the
    // pinned identity is the unit under test, so the #856 default backup tier
    // would silently rescue the pin through the unrelated `default` pool.
    for server in manifest.servers.values_mut() {
        server.direct_model_backup_to_default = false;
    }
    if active {
        enable_turn_limit_active_keys(&mut manifest);
    }
    let group = manifest.route_groups.get_mut("default").unwrap();
    let mut compact_pool = group.pools["client_test"].clone();
    compact_pool.id = "compact".into();
    compact_pool.route_object = Some("estimated-turn-compact".into());
    compact_pool.targets.truncate(1);
    if let Some(policy) = &mut compact_pool.active_keys {
        policy
            .members
            .retain(|member| member.provider == "test" && member.alias == "key");
    }
    group.compact_route_object = compact_pool.route_object.clone();
    group.pools.insert(compact_pool.id.clone(), compact_pool);
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    let history = |count| {
        let mut input: Vec<_> = (0..count)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                json!({"role":role,"content":format!("fixture history {index}")})
            })
            .collect();
        input.push(json!({"role":"user","content":"fixture current user input"}));
        input
    };
    for count in [98, 99, 99, 99, 99, 98] {
        let input = history(count);
        let response = client
            .post(&endpoint)
            .header("x-session-id", "estimated-turn-fixture")
            .json(&json!({"model":"client-test","input":input,"stream":false}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "relay={relay}, estimated turns {count}"
        );
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["status"], "completed");
        let (expected, excluded) = if count == 99 {
            (&mut fallback, &mut primary)
        } else {
            (&mut primary, &mut fallback)
        };
        let capture = tokio::time::timeout(std::time::Duration::from_secs(2), expected.recv())
            .await
            .expect("expected provider was not called")
            .unwrap();
        let wire = capture.body.to_string();
        if active && count == 98 {
            assert_eq!(
                capture.authorization.as_deref(),
                Some("Bearer estimated-turn-filter-fixture"),
                "pre-send filtering changed active-key failure state"
            );
        }
        assert!(wire.contains("fixture history 0"));
        assert!(wire.contains(&format!("fixture history {}", count - 1)));
        assert!(wire.contains("fixture current user input"));
        assert!(
            excluded.try_recv().is_err(),
            "excluded provider received traffic"
        );
    }
    let pinned = client
        .post(&endpoint)
        .json(&json!({"model":"test.test","input":history(99),"stream":false}))
        .send()
        .await;
    assert!(
        pinned.is_err(),
        "a filtered explicit pin must not fabricate a provider response: {pinned:?}"
    );
    assert!(primary.try_recv().is_err());
    assert!(fallback.try_recv().is_err());
    // Dry-run has no live active selection state. The active compact consumer
    // above uses the real native compact endpoint and accepted result.
    if !active {
        let compact: Value = client
        .post(format!(
            "http://{}/_routecodex/diagnostics/virtual-router/dry-run",
            server.listeners[0].addr
        ))
        .json(&json!({
            "request":{"model":"client-test","input":history(99),"stream":false},
            "metadata":{"requestId":"estimated-turn-compact","entryEndpoint":"/v1/responses/compact"}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(
            compact["diagnostics"]["decision"]["selectedProviderKey"], "test:default:key:test",
            "the long history must retain access to the compact model: {compact}"
        );
        assert!(
            primary.try_recv().is_err(),
            "dry-run contacted the provider"
        );
    }
    if relay {
        let mut request = format!("ws://{}/v1/responses", server.listeners[0].addr)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "openai-beta",
            HeaderValue::from_static("responses_websockets=2026-02-06"),
        );
        let (mut socket, _) = connect_async(request).await.unwrap();
        let mut history = history(97);
        let current = history.pop().unwrap();
        history.extend([
            json!({"type":"function_call","name":"lookup","call_id":"call_turn",
                "arguments":"{\"query\":\"fixture\"}"}),
            json!({"type":"function_call_output","call_id":"call_turn","output":"fixture result"}),
            current,
        ]);
        socket
            .send(Message::Text(
                json!({
                    "type":"response.create","model":"client-test","input":history,"stream":false
                })
                .to_string(),
            ))
            .await
            .unwrap();
        let completion = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let message = socket.next().await.unwrap().unwrap();
                let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                if event["type"] == "response.completed" {
                    break event;
                }
                assert_ne!(event["type"], "error", "{event}");
            }
        })
        .await
        .unwrap();
        assert_eq!(completion["response"]["status"], "completed");
        let capture = primary
            .try_recv()
            .expect("original 98-turn WebSocket request was filtered");
        let input = capture.body["input"].as_array().unwrap();
        assert!(input
            .iter()
            .any(|item| item["type"] == "function_call" && item["call_id"] == "call_turn"));
        assert!(input
            .iter()
            .any(|item| item["type"] == "function_call_output"
                && item["call_id"] == "call_turn"
                && item["output"] == "fixture result"));
        assert!(fallback.try_recv().is_err());
        let _ = socket.close(None).await;
    }
    server.shutdown().await;
    let _ = primary_shutdown.send(());
    let _ = fallback_shutdown.send(());
}

#[tokio::test]
async fn responses_same_session_routes_only_current_shell_operation() {
    let guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "current-shell-route-fixture");
    let completion = serde_json::to_vec(&json!({
        "id":"shell_response","object":"chat.completion","model":"wire-test",
        "choices":[{"index":0,"message":{"role":"assistant","content":"current operation accepted"},
                    "finish_reason":"stop"}]
    }))
    .unwrap();
    let (thinking_url, mut thinking, thinking_shutdown) =
        start_controlled_terminal_upstream_with_body(
            StatusCode::OK,
            "application/json",
            completion.clone(),
        )
        .await;
    let (coding_url, mut coding, coding_shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "application/json",
        completion.clone(),
    )
    .await;
    let (tools_url, mut tools, tools_shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "application/json",
        completion.clone(),
    )
    .await;
    let (default_url, mut default_hits, default_shutdown) =
        start_controlled_terminal_upstream_with_body(
            StatusCode::OK,
            "application/json",
            completion,
        )
        .await;
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        &thinking_url,
        "openai_chat",
        Some(&coding_url),
    );
    let fallback = manifest.providers.get_mut("fallback").unwrap();
    fallback.provider_type = "openai_chat".into();
    fallback
        .interfaces
        .get_mut("default")
        .unwrap()
        .provider_type = "openai_chat".into();
    let mut tools_provider = fallback.clone();
    tools_provider.id = "tools-test".into();
    tools_provider.base_url = tools_url.clone();
    tools_provider
        .interfaces
        .get_mut("default")
        .unwrap()
        .base_url = tools_url;
    let mut default_provider = tools_provider.clone();
    default_provider.id = "default-test".into();
    default_provider.base_url = default_url.clone();
    default_provider
        .interfaces
        .get_mut("default")
        .unwrap()
        .base_url = default_url;
    manifest
        .providers
        .insert(default_provider.id.clone(), default_provider);
    manifest
        .providers
        .insert(tools_provider.id.clone(), tools_provider);
    let group = manifest.route_groups.get_mut("default").unwrap();
    group.pools.remove("client_test");
    for (pool_id, provider) in [
        ("thinking", "test"),
        ("coding", "fallback"),
        ("tools", "fallback"),
    ] {
        let mut pool = group.pools["default"].clone();
        pool.id = pool_id.into();
        pool.targets
            .retain(|target| target.provider.as_deref() == Some(provider));
        if pool_id == "tools" {
            pool.targets[0].provider = Some("tools-test".into());
        }
        pool.match_rule = Some(routecodex_v3_config::V3RoutePoolMatchManifest {
            precedence: 10,
            entry_protocol: None,
            models: Vec::new(),
            required_capabilities: Vec::new(),
            min_input_tokens: None,
            max_input_tokens: None,
        });
        group.pools.insert(pool_id.into(), pool);
    }
    let default = group.pools.get_mut("default").unwrap();
    default.targets.truncate(1);
    default.targets[0].provider = Some("default-test".into());
    manifest.debug.snapshots = false;
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", server.listeners[0].addr);
    let call = |id: &str, cmd: &str| {
        json!({"type":"function_call","name":"exec_command","call_id":id,
               "arguments":json!({"cmd":cmd}).to_string()})
    };
    let result = |id: &str, output: &str| json!({"type":"function_call_output","call_id":id,"output":output});
    let fixture = &guard._home.path;
    fs::create_dir(fixture.join("fixture")).unwrap();
    let run = |command: &str| {
        let output = std::process::Command::new("sh")
            .args(["-c", command])
            .current_dir(fixture)
            .output()
            .unwrap();
        assert!(output.status.success(), "{command}: {:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap()
    };
    let mut input = vec![json!({"role":"user","content":"check the fixture file"})];
    let mut outcomes = Vec::new();
    let write_command = "cat <<'EOF' > fixture/apply_patch\nfixture contents\nEOF";
    let complex = "python3 - <<'PY'\nprint('read_text(')\nPY";
    let analysis_command = "grep fixture fixture/apply_patch | wc -l";
    for expected in [
        "fresh user",
        "write",
        "read",
        "complex",
        "review",
        "analysis",
    ] {
        match expected {
            "write" => {
                run(write_command);
                input.push(call("call_write", write_command));
                input.push(result("call_write", "fixture created"));
            }
            "read" => {
                let command = "cat fixture/apply_patch";
                input.push(call("call_read", command));
                input.push(result("call_read", &run(command)));
            }
            "complex" => {
                input.push(call("call_complex", complex));
                input.push(result("call_complex", &run(complex)));
            }
            "review" => {
                input.push(
                    json!({"type":"function_call", "name":"review_code", "call_id":"call_review",
                    "arguments":json!({"path":"fixture/apply_patch"}).to_string()}),
                );
                let contents = fs::read_to_string(fixture.join("fixture/apply_patch")).unwrap();
                input.push(result("call_review", &contents));
            }
            "analysis" => {
                input.push(call("call_analysis", analysis_command));
                input.push(result("call_analysis", run(analysis_command).trim()));
            }
            _ => {}
        }
        let response = client
            .post(&endpoint)
            .header("x-session-id", "current-shell-route")
            .json(&json!({"model":"test","stream":false,"input":input}))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .unwrap();
        outcomes.push((expected, response.status(), response.text().await.unwrap()));
    }
    server.shutdown().await;
    let _ = thinking_shutdown.send(());
    let _ = coding_shutdown.send(());
    let _ = tools_shutdown.send(());
    let _ = default_shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");

    for (stage, status, body) in outcomes {
        assert_eq!(status, StatusCode::OK, "{stage}: {body}");
        assert!(
            body.contains("current operation accepted"),
            "{stage}: {body}"
        );
    }
    let user_request = thinking.try_recv().unwrap().body.to_string();
    assert!(user_request.contains("check the fixture file"));
    let assert_call_and_result =
        |body: &Value, id: &str, name: &str, expected_args: Value, output: &str| {
            let messages = body["messages"].as_array().unwrap();
            let (call_index, call) = messages
                .iter()
                .enumerate()
                .filter_map(|(index, message)| {
                    message["tool_calls"].as_array().map(|calls| (index, calls))
                })
                .find_map(|(index, calls)| {
                    calls
                        .iter()
                        .find(|call| call["id"] == id)
                        .map(|call| (index, call))
                })
                .unwrap();
            assert_eq!(call["function"]["name"], name);
            let arguments: Value =
                serde_json::from_str(call["function"]["arguments"].as_str().unwrap()).unwrap();
            assert_eq!(arguments, expected_args);
            let result = messages[call_index + 1..]
                .iter()
                .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
                .unwrap();
            assert_eq!(result["content"], output);
        };
    let write_request = coding.try_recv().unwrap().body;
    let read_request = thinking.try_recv().unwrap().body;
    for body in [&write_request, &read_request] {
        assert_call_and_result(
            body,
            "call_write",
            "exec_command",
            json!({"cmd":write_command}),
            "fixture created",
        );
    }
    assert_call_and_result(
        &read_request,
        "call_read",
        "exec_command",
        json!({"cmd":"cat fixture/apply_patch"}),
        "fixture contents\n",
    );
    let tools_request = tools.try_recv().unwrap().body;
    assert_call_and_result(
        &tools_request,
        "call_complex",
        "exec_command",
        json!({"cmd":complex}),
        "read_text(\n",
    );
    let review_request = thinking.try_recv().unwrap().body;
    assert_call_and_result(
        &review_request,
        "call_review",
        "review_code",
        json!({"path":"fixture/apply_patch"}),
        "fixture contents\n",
    );
    let analysis_request = thinking.try_recv().unwrap().body;
    assert_call_and_result(
        &analysis_request,
        "call_analysis",
        "exec_command",
        json!({"cmd":analysis_command}),
        "1",
    );
    assert!(
        tools.try_recv().is_err(),
        "only the ambiguous script must reach tools"
    );
    assert!(
        default_hits.try_recv().is_err(),
        "classified requests must not fall through to default"
    );
    assert!(
        coding.try_recv().is_err(),
        "read continuation must not contact coding"
    );
    assert!(
        thinking.try_recv().is_err(),
        "each request must complete on its first upstream"
    );
}

#[path = "support/pool_empty_recovery_blackbox.rs"]
mod pool_empty_recovery_blackbox;
#[path = "support/sustained_429_window_blackbox.rs"]
mod sustained_429_window_blackbox;

#[path = "multi_listener_server/issue127_disabled_health.rs"]
mod issue127_disabled_health;

#[path = "multi_listener_server/issue231_stale_probe.rs"]
mod issue231_stale_probe;

#[path = "multi_listener_server/issue245_permission_search.rs"]
mod issue245_permission_search;

#[path = "multi_listener_server/issue3ccb5fa_dsml.rs"]
mod issue3ccb5fa_dsml;

#[path = "multi_listener_server/issue_d94731e_thinking.rs"]
mod issue_d94731e_thinking;

#[path = "multi_listener_server/issue4effed6_relay_markers.rs"]
mod issue4effed6_relay_markers;
#[path = "multi_listener_server/issue4effed6_relay_serialized.rs"]
mod issue4effed6_relay_serialized;
#[path = "multi_listener_server/issueff1e031_chat_markup.rs"]
mod issueff1e031_chat_markup;

async fn read_raw_content_length_response(socket: &mut TcpStream) -> Vec<u8> {
    let mut wire = Vec::new();
    while !wire.ends_with(b"\r\n\r\n") {
        wire.push(socket.read_u8().await.unwrap());
    }
    let head = String::from_utf8(wire.clone()).unwrap();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .expect("bounded test response has Content-Length");
    let head_length = wire.len();
    wire.resize(head_length + length, 0);
    socket.read_exact(&mut wire[head_length..]).await.unwrap();
    wire
}

#[allow(dead_code)] // Raw HTTP fixtures may use this decoder instead of reqwest.
fn decode_chunked_http_body(body: &[u8]) -> Vec<u8> {
    let mut cursor = 0;
    let mut decoded = Vec::new();
    loop {
        let line_end = body[cursor..]
            .windows(2)
            .position(|window| window == b"\r\n")
            .map(|offset| cursor + offset)
            .expect("chunked body must contain a size line");
        let size_line =
            std::str::from_utf8(&body[cursor..line_end]).expect("chunk size must be valid ASCII");
        let size = usize::from_str_radix(size_line.split(';').next().unwrap().trim(), 16)
            .expect("chunk size must be hexadecimal");
        cursor = line_end + 2;
        if size == 0 {
            break;
        }
        let end = cursor + size;
        decoded.extend_from_slice(
            body.get(cursor..end)
                .expect("chunked body must contain the declared bytes"),
        );
        assert_eq!(
            body.get(end..end + 2),
            Some(b"\r\n".as_slice()),
            "each chunk must end with CRLF"
        );
        cursor = end + 2;
    }
    decoded
}

// Stable public gate: test:v3-server-debug-error-blackbox (workspace CI).
#[tokio::test]
async fn client_transport_observation_public_blackbox() {
    if std::env::var_os("V3_CLIENT_OBSERVATION_CONSOLE_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "client_transport_observation_public_blackbox",
                "--nocapture",
            ])
            .env("V3_CLIENT_OBSERVATION_CONSOLE_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "public consumer failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        for bytes in [&output.stdout, &output.stderr] {
            assert!(
                !String::from_utf8_lossy(bytes).contains("\"event\":\"client_transport\""),
                "high-frequency transport diagnostics reached the human console"
            );
        }
        return;
    }
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("client-transport-observation");
    let log = std::env::temp_dir().join(format!("v3-client-wire-{}.jsonl", free_port()));
    let mut manifest = p6_manifest(free_port(), free_port(), "http://127.0.0.1:9/v1");
    manifest.debug.log_file = Some(log.to_string_lossy().into_owned());
    manifest.debug.log_console = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let addr = handle.listeners[0].addr;
    let mut socket = TcpStream::connect(addr).await.unwrap();
    for _ in 0..2 {
        socket
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let wire = read_raw_content_length_response(&mut socket).await;
        assert!(wire.starts_with(b"HTTP/1.1 200 OK\r\n"));
    }
    socket
        .write_all(
            b"POST /v1/responses HTTP/1.1\r\nHost: localhost\r\nContent-Length: invalid\r\n\r\n",
        )
        .await
        .unwrap();
    let mut terminal = Vec::new();
    timeout(Duration::from_secs(5), socket.read_to_end(&mut terminal))
        .await
        .unwrap()
        .unwrap();
    assert!(
        terminal.is_empty(),
        "framing error cannot become client error bytes"
    );
    let response = reqwest::get(format!("http://{addr}/health")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.bytes().await.unwrap();
    let control = reqwest::Client::new()
        .post(format!("http://{addr}/_routecodex/debug/dry-run"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let control_status = control.status().as_u16();
    assert!(control_status >= 400);
    control.bytes().await.unwrap();
    handle.shutdown().await;
    let records = fs::read_to_string(&log).unwrap();
    let events = records
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|record| record["event"] == "client_transport")
        .collect::<Vec<_>>();
    fs::remove_file(&log).unwrap();
    assert!(
        !events.is_empty(),
        "actual client boundary has no diagnostic receipts"
    );
    let written = events
        .iter()
        .filter(|e| e["stage"] == "socket_write" && e["prepared_status"] == 200)
        .collect::<Vec<_>>();
    assert!(
        written.len() >= 3,
        "each real successful response needs a socket receipt: {events:?}"
    );
    let first_connection = &written[0]["connection_id"];
    let sequences = written
        .iter()
        .filter(|e| &e["connection_id"] == first_connection)
        .map(|e| e["request_sequence"].as_u64().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        sequences.len(),
        2,
        "keep-alive writes must retain their own request sequence"
    );
    assert!(events
        .iter()
        .any(|e| e["stage"] == "http_connection_end" && !e["error"].is_null()));
    assert!(events.iter().any(|e| e["stage"] == "socket_write"
        && e["prepared_status"] == control_status
        && e["endpoint"] == "/_routecodex/debug/dry-run"));
    assert!(!events.iter().any(|e| e["stage"] == "socket_write"
        && e["endpoint"] == "/v1/responses"
        && e["prepared_status"].as_u64().is_some_and(|s| s >= 400)));
}

// Stable public gate: test:v3-server-debug-error-blackbox (workspace CI).
#[tokio::test]
async fn malformed_http_framing_never_sends_client_error_blackbox() {
    let _test_guard = TEST_LOCK.lock().await;
    let handle = spawn_v3_server_aggregate(p6_manifest(
        free_port(),
        free_port(),
        "http://127.0.0.1:9/v1",
    ))
    .await
    .unwrap();
    let addr = handle.listeners[0].addr;
    let mut results = Vec::new();
    for endpoint in [
        "/v1/chat/completions",
        "/v1/responses",
        "/v1/responses/compact",
        "/v1/messages",
        "/v1beta/models/wire-test/generateContent",
    ] {
        for malformed in [
            "Content-Length: invalid\r\n".to_owned(),
            "Content-Length: 1\r\nContent-Length: 2\r\n".to_owned(),
            "bad header: value\r\n".to_owned(),
            "x: v\r\n".repeat(101),
        ] {
            for reused in ["fresh", "reused", "pipelined"] {
                let mut socket = TcpStream::connect(addr).await.unwrap();
                if reused == "reused" {
                    socket
                        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
                        .await
                        .unwrap();
                    let success = timeout(
                        Duration::from_secs(5),
                        read_raw_content_length_response(&mut socket),
                    )
                    .await
                    .expect("keep-alive success must finish");
                    assert!(success.starts_with(b"HTTP/1.1 200"));
                }
                socket
                    .write_all(
                        format!(
                            "{}POST {endpoint} HTTP/1.1\r\nHost: localhost\r\n{malformed}\r\n",
                            if reused == "pipelined" {
                                "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n"
                            } else {
                                ""
                            }
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                if reused == "pipelined" {
                    let success = timeout(
                        Duration::from_secs(5),
                        read_raw_content_length_response(&mut socket),
                    )
                    .await
                    .expect("the preceding pipelined success must finish");
                    assert!(success.starts_with(b"HTTP/1.1 200"));
                }
                let mut wire = Vec::new();
                let terminal = timeout(Duration::from_secs(5), socket.read_to_end(&mut wire)).await;
                let ended = matches!(terminal, Ok(Ok(_)))
                    || matches!(terminal, Ok(Err(ref error)) if error.kind() == std::io::ErrorKind::ConnectionReset);
                results.push((endpoint, malformed.clone(), reused, ended, wire));
            }
        }
    }
    handle.shutdown().await;
    for (endpoint, malformed, reused, ended, wire) in &results {
        eprintln!(
            "framing-public {endpoint} connection={reused} header_bytes={} response_bytes={} terminal={ended}",
            malformed.len(),
            wire.len()
        );
    }
    for (endpoint, malformed, reused, ended, wire) in results {
        assert!(ended, "{endpoint} reused={reused} must close, not hang");
        assert!(
            wire.is_empty(),
            "{endpoint} reused={reused} header_bytes={} leaked framing error: {}",
            malformed.len(),
            String::from_utf8_lossy(&wire)
        );
    }
}

// Public dependency consumer: the local patch preserves Hyper's default policy.
#[tokio::test]
async fn hyper_default_error_policy_preserves_upstream_behavior_blackbox() {
    for explicitly_enabled in [false, true] {
        for (header, status) in [
            ("Content-Length: invalid\r\n".to_owned(), "400"),
            ("x: v\r\n".repeat(101), "431"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let task = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let service =
                    hyper::service::service_fn(|_: hyper::Request<hyper::body::Incoming>| async {
                        panic!("a parse failure must not enter the application");
                        #[allow(unreachable_code)]
                        Ok::<_, std::convert::Infallible>(Response::new(Body::empty()))
                    });
                let mut builder = hyper::server::conn::http1::Builder::new();
                if explicitly_enabled {
                    builder.automatic_error_responses(true);
                }
                let result = builder
                    .serve_connection(hyper_util::rt::TokioIo::new(socket), service)
                    .await;
                assert!(result.is_err(), "the original parse error stays internal");
            });
            let mut socket = TcpStream::connect(addr).await.unwrap();
            socket
                .write_all(
                    format!("POST /upstream HTTP/1.1\r\nHost: localhost\r\n{header}\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
            let mut wire = Vec::new();
            timeout(Duration::from_secs(5), socket.read_to_end(&mut wire))
                .await
                .unwrap()
                .unwrap();
            assert!(wire.starts_with(format!("HTTP/1.1 {status}").as_bytes()));
            task.await.unwrap();
        }
    }
}

async fn front_transport_test_listener(
    router: Router,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (socket, peer) = listener.accept().await.unwrap();
        let broker = routecodex_v3_server::V3FrontTransportBroker::new(1);
        let identity = broker.allocate_connection_identity();
        routecodex_v3_server::serve_v3_front_http_connection(
            socket, peer, identity, broker, router,
        )
        .await
        .unwrap();
    });
    (addr, task)
}

// Public Front consumer: protects transparent payloads, control errors, and interim heads.
#[tokio::test]
async fn front_http_framing_preserves_authorized_responses_blackbox() {
    let router = Router::new()
        .route(
            "/control",
            axum::routing::get(|| async { (StatusCode::IM_A_TEAPOT, "control-error") }),
        )
        .route(
            "/opaque",
            axum::routing::get(|| async {
                Body::from_stream(futures_util::stream::unfold(0, |index| async move {
                    if index == 64 {
                        return None;
                    }
                    sleep(Duration::from_millis(2)).await;
                    let bytes = format!("HTTP/1.1 500 body-data-{index}:{}", "x".repeat(32768));
                    Some((Ok::<_, std::io::Error>(bytes), index + 1))
                }))
            }),
        );
    let (addr, task) = front_transport_test_listener(router).await;
    let client = reqwest::Client::new();
    let control = client
        .get(format!("http://{addr}/control"))
        .send()
        .await
        .unwrap();
    assert_eq!(control.status(), StatusCode::IM_A_TEAPOT);
    assert_eq!(control.text().await.unwrap(), "control-error");
    let opaque = client
        .get(format!("http://{addr}/opaque"))
        .send()
        .await
        .unwrap();
    assert_eq!(opaque.status(), StatusCode::OK);
    let body = opaque.text().await.unwrap();
    let expected = (0..64)
        .map(|index| format!("HTTP/1.1 500 body-data-{index}:{}", "x".repeat(32768)))
        .collect::<String>();
    assert_eq!(body, expected);
    drop(client);
    timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();

    let echo = Router::new().route("/echo", post(|body: axum::body::Bytes| async move { body }));
    let (addr, task) = front_transport_test_listener(echo).await;
    let mut socket = TcpStream::connect(addr).await.unwrap();
    socket
        .write_all(b"POST /echo HTTP/1.1\r\nHost: localhost\r\nExpect: 100-continue\r\nContent-Length: 4\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut interim = Vec::new();
    timeout(Duration::from_secs(5), async {
        while !interim.ends_with(b"\r\n\r\n") {
            interim.push(socket.read_u8().await.unwrap());
        }
    })
    .await
    .unwrap();
    assert_eq!(interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    socket.write_all(b"echo").await.unwrap();
    let response = timeout(
        Duration::from_secs(5),
        read_raw_content_length_response(&mut socket),
    )
    .await
    .unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(response.ends_with(b"echo"));
    drop(socket);
    timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

async fn assert_websocket_closes_without_data(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
) {
    let terminal = timeout(Duration::from_secs(30), socket.next())
        .await
        .expect("failed request must close its WebSocket");
    assert!(
        matches!(terminal, None | Some(Err(_)) | Some(Ok(Message::Close(_)))),
        "no error or success payload may be sent for a failed request: {terminal:?}"
    );
}

async fn assert_websocket_provider_error(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    status: u16,
    message: &str,
) {
    let frame = timeout(Duration::from_secs(30), socket.next())
        .await
        .expect("final provider error must arrive")
        .expect("WebSocket error frame")
        .unwrap();
    let Message::Text(text) = frame else {
        panic!("expected error text frame: {frame:?}")
    };
    let event: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(event["type"], "error");
    assert_eq!(event["status"], status);
    assert_eq!(event["error"]["message"], message);
}

async fn assert_incomplete_sse_or_no_response(response: Result<reqwest::Response, reqwest::Error>) {
    if let Ok(mut response) = response {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let mut wire = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => wire.extend_from_slice(&chunk),
                Err(_) => break,
                Ok(None) => panic!("failed request must not complete its SSE transfer"),
            }
        }
        let text = String::from_utf8_lossy(&wire);
        assert!(
            !text.contains("error")
                && !text.contains("provider")
                && !text.contains("transport break")
                && !text.contains("response.failed")
                && !text.contains("[DONE]")
                && !text.contains("response.completed"),
            "{text}"
        );
    }
}

struct TestHomeGuard {
    previous: Option<OsString>,
    path: PathBuf,
}

impl TestHomeGuard {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "routecodex-v3-server-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", &path);
        Self { previous, path }
    }

    fn codex_samples_root(&self, port: u16) -> PathBuf {
        self.codex_samples_root_for("openai-responses", port)
    }

    fn codex_samples_root_for(&self, endpoint: &str, port: u16) -> PathBuf {
        self.path
            .join(".rcc")
            .join("codex-samples")
            .join(endpoint)
            .join("ports")
            .join(port.to_string())
    }
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        if let Some(previous) = &self.previous {
            std::env::set_var("HOME", previous);
        } else {
            std::env::remove_var("HOME");
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn assert_single_responses_sample_pair(
    samples_root: &std::path::Path,
    request_marker: &str,
    response_marker: &str,
) {
    let entries = fs::read_dir(samples_root)
        .unwrap_or_else(|error| panic!("sample root must exist at {samples_root:?}: {error}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        entries.len(),
        1,
        "one dry-run request should create one canonical sample directory under {samples_root:?}"
    );
    let sample_dir = entries[0].path();
    let request = fs::read_to_string(sample_dir.join("request.json")).unwrap();
    let response = fs::read_to_string(sample_dir.join("response.json")).unwrap();
    assert!(
        request.contains(request_marker),
        "request sample must preserve entry payload marker, got {request}"
    );
    assert!(
        response.contains(response_marker),
        "response sample must preserve exit payload marker, got {response}"
    );
    assert!(
        !request.contains("secret-key") && !response.contains("secret-key"),
        "canonical samples must use debug redaction policy for secrets"
    );
}

fn read_single_responses_sample_response(samples_root: &std::path::Path) -> Value {
    let entries = fs::read_dir(samples_root)
        .unwrap_or_else(|error| panic!("sample root must exist at {samples_root:?}: {error}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        entries.len(),
        1,
        "one live request should create one canonical sample directory under {samples_root:?}"
    );
    let response = fs::read_to_string(entries[0].path().join("response.json")).unwrap();
    serde_json::from_str(&response).unwrap()
}

fn assert_responses_sse_delivered_business_text(body: &str, expected: &str) {
    assert!(
        body.contains("event: response.completed"),
        "client SSE must reach the protocol terminal: {body}"
    );
    assert!(
        body.contains(expected),
        "client SSE must carry the provider business text {expected:?}: {body}"
    );
}

fn assert_responses_sample_sse_delivered_business_text(sample: &Value, expected: &str) {
    let raw = sample
        .get("rawSse")
        .and_then(Value::as_str)
        .expect("persisted SSE sample must expose rawSse");
    assert!(
        raw.contains(expected),
        "persisted SSE sample must carry provider business text {expected:?}"
    );
}

/// Wait for the provider-terminal evidence of the failed request to reach disk.
///
/// The boundary records the evidence before it breaks the client transport, but
/// the sample store persists it through its own worker, so the artifact can land
/// slightly after the client observes the abort. Parseable JSON, not file
/// existence, is the completion signal: a reader can otherwise observe a
/// partially written file.
async fn wait_for_v3_provider_terminal_evidence(samples_root: &std::path::Path) -> Value {
    for _ in 0..200 {
        if let Ok(entries) = fs::read_dir(samples_root) {
            for entry in entries.flatten() {
                let path = entry.path().join("provider-terminal.json");
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(evidence) = serde_json::from_str::<Value>(&raw) {
                        return evidence;
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("provider terminal evidence must appear under {samples_root:?}");
}

async fn wait_for_v3_request_id_by_sample_marker(
    samples_root: &std::path::Path,
    request_marker: &str,
) -> String {
    for _ in 0..200 {
        if let Ok(entries) = fs::read_dir(samples_root) {
            for entry in entries.flatten() {
                let request_path = entry.path().join("request.json");
                if fs::read_to_string(&request_path)
                    .is_ok_and(|request| request.contains(request_marker))
                {
                    return entry.file_name().to_string_lossy().into_owned();
                }
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
    panic!("request sample for marker {request_marker:?} must appear under {samples_root:?}");
}

async fn wait_for_v3_failed_request_row(
    home: &std::path::Path,
    port: u16,
    request_id: &str,
) -> Value {
    let path = home
        .join(".rcc")
        .join("logs")
        .join(format!("server-v3-{port}.request-records.jsonl"));
    for _ in 0..200 {
        let mut matching = Vec::new();
        if let Ok(content) = fs::read_to_string(&path) {
            for line in content.lines().filter(|line| !line.trim().is_empty()) {
                let Ok(envelope) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let row = &envelope["row"];
                if row["event_type"] == "request.failed" && row["meta"]["request_id"] == request_id
                {
                    matching.push(row.clone());
                }
            }
        }
        if let [row] = matching.as_slice() {
            return row.clone();
        }
        sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "exactly one failed terminal row for {request_id} must appear at {}",
        path.display(),
    );
}

fn read_responses_sample_response_by_request_marker(
    samples_root: &std::path::Path,
    request_marker: &str,
) -> Value {
    let entries = fs::read_dir(samples_root)
        .unwrap_or_else(|error| panic!("sample root must exist at {samples_root:?}: {error}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for entry in entries {
        let request_path = entry.path().join("request.json");
        let request = fs::read_to_string(&request_path).unwrap_or_default();
        if request.contains(request_marker) {
            let response = fs::read_to_string(entry.path().join("response.json")).unwrap();
            return serde_json::from_str(&response).unwrap();
        }
    }
    panic!("no Codex sample request contains marker {request_marker}");
}

fn read_snapall_sample_dir(samples_root: &std::path::Path, request_marker: &str) -> PathBuf {
    let entries = fs::read_dir(samples_root)
        .unwrap_or_else(|error| panic!("sample root must exist at {samples_root:?}: {error}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for entry in entries {
        let request = fs::read_to_string(entry.path().join("request.json")).unwrap_or_default();
        if request.contains(request_marker) {
            return entry.path();
        }
    }
    panic!("no Codex sample request contains marker {request_marker}");
}

fn assert_snapall_four_stage_artifacts(label: &str, sample_dir: &std::path::Path) {
    let mut persisted = fs::read_dir(sample_dir)
        .unwrap_or_else(|error| panic!("sample directory {sample_dir:?} must exist: {error}"))
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    persisted.sort();
    for artifact in [
        "request.json",
        "provider-request.json",
        "provider-response.json",
        "response.json",
    ] {
        let path = sample_dir.join(artifact);
        assert!(
            path.is_file(),
            "snapall {label} must persist {artifact} under {sample_dir:?}; persisted={persisted:?}"
        );
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap())
            .unwrap_or_else(|error| panic!("{path:?} must be complete JSON: {error}"));
    }
}

fn read_snapall_json(sample_dir: &std::path::Path, file_name: &str) -> Value {
    serde_json::from_slice(&fs::read(sample_dir.join(file_name)).unwrap()).unwrap()
}

#[allow(clippy::too_many_arguments)]
async fn assert_snapall_protocol_json_and_sse(
    handle: &routecodex_v3_server::V3ServerAggregateHandle,
    home_guard: &TestHomeGuard,
    client: &reqwest::Client,
    endpoint_name: &str,
    json_url: &str,
    sse_url: &str,
    json_payload: Value,
    sse_payload: Value,
    json_marker: &str,
    sse_marker: &str,
    provider_json_marker: &str,
    provider_sse_marker: &str,
) {
    eprintln!("snapall matrix protocol start endpoint={endpoint_name}");
    let json_response = client
        .post(json_url)
        .json(&json_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(json_response.status(), StatusCode::OK);
    let client_json: Value = json_response.json().await.unwrap();
    eprintln!("snapall matrix protocol json complete endpoint={endpoint_name}");

    let sse_response = client
        .post(sse_url)
        .json(&sse_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_response.status(), StatusCode::OK);
    let client_sse = sse_response.text().await.unwrap();
    eprintln!("snapall matrix protocol sse complete endpoint={endpoint_name}");

    handle
        .wait_for_codex_sample_persistence()
        .await
        .expect("accepted snapall samples must finish before disk inspection");
    let samples_root =
        home_guard.codex_samples_root_for(endpoint_name, handle.listeners[0].addr.port());
    let json_dir = read_snapall_sample_dir(&samples_root, json_marker);
    let sse_dir = read_snapall_sample_dir(&samples_root, sse_marker);
    assert_snapall_four_stage_artifacts("JSON request", &json_dir);
    assert_snapall_four_stage_artifacts("SSE request", &sse_dir);

    let json_request = read_snapall_json(&json_dir, "request.json");
    assert!(
        json_request.to_string().contains(json_marker),
        "request.json must preserve the complete JSON client request"
    );
    let json_provider_request = read_snapall_json(&json_dir, "provider-request.json");
    assert!(
        json_provider_request.to_string().contains(json_marker),
        "provider-request.json must preserve the provider-bound JSON request"
    );
    let json_provider_response = read_snapall_json(&json_dir, "provider-response.json");
    assert!(
        json_provider_response
            .to_string()
            .contains(provider_json_marker),
        "provider-response.json must preserve the genuine provider JSON body: {json_provider_response}"
    );
    assert!(
        !json_provider_response
            .to_string()
            .contains("\"bodyKind\":\"sse\""),
        "a JSON provider response must not be recorded as SSE: {json_provider_response}"
    );
    let json_response_sample = read_snapall_json(&json_dir, "response.json");
    if json_response_sample.get("bodyKind").is_some() {
        assert_eq!(json_response_sample["bodyKind"], "json");
        assert_eq!(json_response_sample["rawBody"], client_json);
    } else {
        assert_eq!(
            json_response_sample, client_json,
            "persisted JSON response must equal the exact JSON body received by the client"
        );
    }

    let sse_request = read_snapall_json(&sse_dir, "request.json");
    assert!(
        sse_request.to_string().contains(sse_marker),
        "request.json must preserve the complete SSE client request"
    );
    let sse_provider_request = read_snapall_json(&sse_dir, "provider-request.json");
    assert!(
        sse_provider_request.to_string().contains(sse_marker),
        "provider-request.json must preserve the provider-bound SSE request"
    );
    let sse_provider_response = read_snapall_json(&sse_dir, "provider-response.json");
    assert!(
        sse_provider_response
            .to_string()
            .contains("\"bodyKind\":\"sse\""),
        "an SSE provider response must stay genuine SSE: {sse_provider_response}"
    );
    assert!(
        sse_provider_response
            .to_string()
            .contains(provider_sse_marker),
        "provider-response.json must preserve the genuine provider SSE wire: {sse_provider_response}"
    );
    let sse_response_sample = read_snapall_json(&sse_dir, "response.json");
    assert_eq!(sse_response_sample["bodyKind"], "sse");
    assert_eq!(
        sse_response_sample["rawSse"].as_str(),
        Some(client_sse.as_str()),
        "persisted rawSse must equal the exact wire received by the client"
    );
}

const HUB_V1_TEST_DECLARATION: &str = r#"
[pipelines.hub_v1]
skeleton = "hub_v1"
entry_protocols = ["responses", "anthropic", "gemini", "openai_chat", "openai_images"]
hook_set_id = "hub_v1.default"
entry_protocol_bindings = [
  { entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" },
  { entry_protocol = "anthropic", endpoint_patterns = ["/v1/messages"], execution_mode = "relay", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Anthropic Messages endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_anthropic_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs" },
  { entry_protocol = "openai_chat", endpoint_patterns = ["/v1/chat/completions"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Chat endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_openai_chat_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" },
  { entry_protocol = "gemini", endpoint_patterns = ["/v1beta/models/:model/generateContent"], execution_mode = "relay", protocol_profile_owner = "v3.gemini_relay_runtime_integration", implemented = true, forbidden_reentry_behavior = "Gemini endpoint must not fall through to pending or direct runtime.", runtime_owner_symbol = "execute_v3_gemini_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs" },
  { entry_protocol = "openai_images", endpoint_patterns = ["/v1/images/generations", "/v1/images/edits"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Images endpoint must enter its Direct runtime owner and must not enter Chat Process, Relay, or pending runtime.", runtime_owner_symbol = "execute_v3_openai_images_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" },
]
resources = { metadata_center = { kind = "control", scope = "request" }, error_chain = { kind = "error", scope = "request" }, debug_artifact = { kind = "debug", scope = "debug" }, snapshot_buffer = { kind = "snapshot", scope = "debug" }, provider_health = { kind = "provider_health", scope = "provider" } }
hooks = [
  { hook_id = "hub_v1.V3HubReqInbound01ClientRaw.entry.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "entry", requirement = "required", priority = 0, order = 0, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound01ClientRaw.exit.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "exit", requirement = "required", priority = 0, order = 1, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound02Normalized.entry.not_implemented", node = "V3HubReqInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 2, allowed_resources = ["metadata_center"], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound02Normalized.exit.not_implemented", node = "V3HubReqInbound02Normalized", phase = "exit", requirement = "optional", enabled = false, priority = 0, order = 3, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqChatProcess04Governed.entry.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "entry", requirement = "required", priority = 0, order = 4, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqChatProcess04Governed.exit.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "exit", requirement = "required", priority = 0, order = 5, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqExecution05Planned.entry.not_implemented", node = "V3HubReqExecution05Planned", phase = "entry", requirement = "required", priority = 0, order = 6, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqExecution05Planned.exit.not_implemented", node = "V3HubReqExecution05Planned", phase = "exit", requirement = "required", priority = 0, order = 7, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqTarget06Resolved.entry.not_implemented", node = "V3HubReqTarget06Resolved", phase = "entry", requirement = "required", priority = 0, order = 8, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqTarget06Resolved.exit.not_implemented", node = "V3HubReqTarget06Resolved", phase = "exit", requirement = "required", priority = 0, order = 9, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.entry.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "entry", requirement = "required", priority = 0, order = 10, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.exit.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "exit", requirement = "required", priority = 0, order = 11, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.entry.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 12, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.exit.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 13, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.entry.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "entry", requirement = "required", priority = 0, order = 14, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.exit.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "exit", requirement = "required", priority = 0, order = 15, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.entry.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "entry", requirement = "required", priority = 0, order = 16, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.exit.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "exit", requirement = "required", priority = 0, order = 17, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderRespInbound01Raw.entry.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "entry", requirement = "required", priority = 0, order = 18, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderRespInbound01Raw.exit.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "exit", requirement = "required", priority = 0, order = 19, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.entry.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 20, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.exit.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 21, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespInbound02Normalized.entry.not_implemented", node = "V3HubRespInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 22, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespInbound02Normalized.exit.not_implemented", node = "V3HubRespInbound02Normalized", phase = "exit", requirement = "required", priority = 0, order = 23, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespChatProcess03Governed.entry.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "entry", requirement = "required", priority = 0, order = 24, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespChatProcess03Governed.exit.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "exit", requirement = "required", priority = 0, order = 25, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.entry.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "entry", requirement = "required", priority = 0, order = 26, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.exit.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "exit", requirement = "required", priority = 0, order = 27, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.entry.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "entry", requirement = "required", priority = 0, order = 28, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "exit", requirement = "required", priority = 0, order = 29, allowed_resources = [], forbidden_resources = [] },
]
"#;

const HUB_V1_TEST_SERVER_EXECUTION: &str = r#"
[servers.a.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[servers.b.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
"#;

fn manifest(port_a: u16, port_b: u16) -> routecodex_v3_config::V3Config05ManifestPublished {
    manifest_with_debug(port_a, port_b, true, true)
}

fn manifest_with_debug(
    port_a: u16,
    port_b: u16,
    snapshots: bool,
    dry_run: bool,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
{hub_v1_server_execution}
[providers.test]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_TEST_KEY" }}] }}
[providers.test.models.test]
[debug]
log_console = false
snapshots = {snapshots}
dry_run = {dry_run}
retention = {{ raw_requests = 4, raw_responses = 4, events = 128 }}
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn p6_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    p6_manifest_with_context_window(port_a, port_b, provider_base_url, 128_000)
}

fn target_origin_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
    provider_enabled: bool,
    debug_log: &std::path::Path,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let debug_log = serde_json::to_string(&debug_log.to_string_lossy()).unwrap();
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.test]
enabled = {provider_enabled}
type = "responses"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_P6_TEST_KEY" }}] }}
health = {{ enabled = true, failure_threshold = 1, cooldown_ms = 5000 }}
responses = {{ process = "chat", streaming = "always" }}
[providers.test.models.test]
wire_name = "wire-test"
aliases = ["client-test"]
capabilities = ["text", "tools", "vision"]
supports_streaming = true
supports_thinking = true
thinking = "optional"
max_tokens = 4096
max_context_tokens = 128000
[debug]
log_console = false
log_file = {debug_log}
snapshots = false
dry_run = false
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

/// `max_context_tokens` bounds every candidate in the p6 route pools, so a
/// window too small for the request forces a selection-time pool exhaustion
/// with no provider attempt at all.
fn p6_manifest_with_context_window(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
    max_context_tokens: u32,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.test]
type = "responses"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_P6_TEST_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
responses = {{ process = "chat", streaming = "always" }}
[providers.test.models.test]
wire_name = "wire-test"
aliases = ["client-test"]
capabilities = ["text", "tools", "vision"]
supports_streaming = true
supports_thinking = true
thinking = "optional"
max_tokens = 4096
max_context_tokens = {max_context_tokens}
[providers.test.models."gpt-5.6-sol"]
wire_name = "gpt-5.6-sol"
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
supports_thinking = true
thinking = "ultra"
max_tokens = 64000
max_context_tokens = 200000
[providers.test.models."gpt-6.1-terra"]
wire_name = "gpt-6.1-terra"
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
supports_thinking = true
thinking = "ultra"
max_tokens = 64000
max_context_tokens = 200000
[providers.test.models."gpt-6-astra"]
wire_name = "gpt-6-astra"
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
supports_thinking = true
thinking = "ultra"
max_tokens = 64000
max_context_tokens = 200000
[providers.test.models.offroute]
wire_name = "offroute-wire"
aliases = ["offroute-test"]
capabilities = ["text", "tools", "web_search"]
supports_streaming = true
supports_thinking = false
max_tokens = 2048
max_context_tokens = 64000
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

/// `p6_manifest` with a declared `expose_models` entry list. `client-test` and
/// `offroute-test` are both reachable routed visible ids (one pool match each);
/// `gpt-5.5` and `auto` match no provider model and are therefore client entry
/// names rather than routed or direct ids.
fn p6_manifest_with_expose_models(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
expose_models = ["gpt-5.5", "auto", "client-test", "gpt-6.1-terra"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.test]
type = "responses"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_P6_TEST_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
responses = {{ process = "chat", streaming = "always" }}
[providers.test.models.test]
wire_name = "wire-test"
aliases = ["client-test"]
capabilities = ["text", "tools", "vision"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[providers.test.models.offroute]
wire_name = "offroute-wire"
aliases = ["offroute-test"]
capabilities = ["text", "tools"]
supports_streaming = true
max_tokens = 2048
max_context_tokens = 64000
[providers.test.models."gpt-6.1-terra"]
wire_name = "gpt-6.1-terra"
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
max_tokens = 64000
max_context_tokens = 200000
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
[route_groups.default.pools.offroute]
selection = {{ strategy = "priority" }}
match = {{ precedence = 20, models = ["offroute-test"] }}
targets = [{{ kind = "provider_model", provider = "test", model = "offroute", key = "key", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn responses_relay_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_relay_provider_protocol_manifest(port_a, port_b, provider_base_url, "responses", None)
}

fn responses_relay_provider_protocol_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
    provider_type: &str,
    fallback_base_url: Option<&str>,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_provider_protocol_manifest_with_primary_options(
        port_a,
        port_b,
        provider_base_url,
        provider_type,
        fallback_base_url,
        "",
        true,
    )
}

fn responses_provider_protocol_manifest_with_primary_options(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
    provider_type: &str,
    fallback_base_url: Option<&str>,
    primary_model_options: &str,
    relay: bool,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let direct_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" }"#;
    let relay_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "relay", protocol_profile_owner = "v3.hub_relay_runtime_closeout", implemented = true, forbidden_reentry_behavior = "Responses endpoint must enter Hub Relay runtime and must not fall through to Direct/P6 or pending runtime.", runtime_owner_symbol = "execute_v3_responses_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_runtime.rs" }"#;
    let (hub_v1_declaration, responses_options) = if relay {
        (
            HUB_V1_TEST_DECLARATION.replace(direct_binding, relay_binding),
            r#"responses = { process = "chat", streaming = "always" }"#,
        )
    } else {
        (HUB_V1_TEST_DECLARATION.to_owned(), "")
    };
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let fallback_provider = fallback_base_url.map_or(String::new(), |base_url| {
        format!(
            "[providers.fallback]\ntype = \"responses\"\nbase_url = \"{base_url}\"\ndefault_model = \"test\"\nauth = {{ type = \"api_key\", entries = [{{ alias = \"key\", env = \"V3_P6_TEST_KEY\" }}] }}\n[providers.fallback.models.test]\nwire_name = \"wire-test\"\ncapabilities = [\"text\", \"tools\"]\nsupports_streaming = true\nmax_tokens = 4096\nmax_context_tokens = 128000\n"
        )
    });
    let targets = if fallback_base_url.is_some() {
        "{ kind = \"provider_model\", provider = \"test\", model = \"test\", key = \"key\", priority = 2 }, { kind = \"provider_model\", provider = \"fallback\", model = \"test\", key = \"key\", priority = 1 }"
    } else {
        "{ kind = \"provider_model\", provider = \"test\", model = \"test\", key = \"key\", priority = 1 }"
    };
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.test]
type = "{provider_type}"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_P6_TEST_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
{responses_options}
[providers.test.models.test]
wire_name = "wire-test"
aliases = ["client-test"]
capabilities = ["text", "tools"]
supports_streaming = true
supports_thinking = true
thinking = "optional"
max_tokens = 4096
max_context_tokens = 128000
{primary_model_options}
{fallback_provider}
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{targets}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{targets}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn responses_direct_binding_provider_protocol_manifest(
    port_a: u16,
    port_b: u16,
    provider_type: &str,
    provider_base_url: &str,
    allowed_modes: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.a.execution]
allowed_modes = [{allowed_modes}]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
[servers.b.execution]
allowed_modes = [{allowed_modes}]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.mixed]
type = "{provider_type}"
base_url = "{provider_base_url}"
default_model = "wire-protocol"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_PROTOCOL_DECISION_KEY" }}] }}
[providers.mixed.models.wire-protocol]
wire_name = "wire-protocol"
aliases = ["client-test"]
capabilities = ["text", "tools"]
supports_streaming = true
supports_thinking = false
max_tokens = 4096
max_context_tokens = 128000
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "provider_model", provider = "mixed", model = "wire-protocol", key = "key", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "mixed", model = "wire-protocol", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn responses_direct_binding_openai_chat_provider_manifest(
    port_a: u16,
    port_b: u16,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_direct_binding_provider_protocol_manifest(
        port_a,
        port_b,
        "openai_chat",
        "http://127.0.0.1:9/v1",
        r#""direct", "relay""#,
    )
}

fn responses_direct_binding_anthropic_provider_manifest(
    port_a: u16,
    port_b: u16,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_direct_binding_provider_protocol_manifest(
        port_a,
        port_b,
        "anthropic",
        "http://127.0.0.1:9",
        r#""direct", "relay""#,
    )
}

fn responses_direct_binding_openai_chat_provider_direct_only_manifest(
    port_a: u16,
    port_b: u16,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_direct_binding_provider_protocol_manifest(
        port_a,
        port_b,
        "openai_chat",
        "http://127.0.0.1:9/v1",
        r#""direct""#,
    )
}

fn snapall_openai_chat_direct_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["openai_chat"]
{hub_v1_server_execution}
[providers.chat]
type = "openai_chat"
base_url = "{provider_base_url}"
default_model = "chat-test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_TEST_KEY" }}] }}
[providers.chat.models.chat-test]
wire_name = "chat-test"
aliases = ["client-test"]
capabilities = ["text"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[debug]
log_console = false
snapshots = true
dry_run = false
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "provider_model", provider = "chat", model = "chat-test", key = "key", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "chat", model = "chat-test", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn set_snapall_entry_protocol_modes(
    manifest: &mut routecodex_v3_config::V3Config05ManifestPublished,
    mode: V3EntryProtocolExecutionMode,
) {
    let hub = manifest
        .hub_v1
        .as_mut()
        .expect("snapall matrix requires the Hub V1 pipeline");
    for binding in &mut hub.entry_protocol_bindings {
        binding.execution_mode = mode;
    }
}

fn enable_snapall_full_sampling(manifest: &mut routecodex_v3_config::V3Config05ManifestPublished) {
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
}

fn snapall_all_protocols_manifest(
    port_a: u16,
    port_b: u16,
    upstream_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
{hub_v1_server_execution}
[providers.responses_ok]
type = "responses"
base_url = "{upstream_base_url}/ok/v1"
default_model = "responses-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.responses_ok.models.responses-wire]
wire_name = "responses-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.chat_ok]
type = "openai_chat"
base_url = "{upstream_base_url}/ok/v1"
default_model = "chat-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.chat_ok.models.chat-wire]
wire_name = "chat-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.anthropic_ok]
type = "anthropic"
base_url = "{upstream_base_url}/ok"
default_model = "anthropic-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.anthropic_ok.models.anthropic-wire]
wire_name = "anthropic-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.gemini_ok]
type = "gemini"
base_url = "{upstream_base_url}/ok/v1beta"
default_model = "gemini-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.gemini_ok.models.gemini-wire]
wire_name = "gemini-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[debug]
log_console = false
snapshots = true
dry_run = false
retention = {{ raw_requests = 64, raw_responses = 64, events = 128 }}
[route_groups.default.pools.responses]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "responses", models = ["responses-wire"] }}
targets = [{{ kind = "provider_model", provider = "responses_ok", model = "responses-wire", key = "key", priority = 1 }}]
[route_groups.default.pools.chat]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "openai_chat", models = ["chat-wire"] }}
targets = [{{ kind = "provider_model", provider = "chat_ok", model = "chat-wire", key = "key", priority = 1 }}]
[route_groups.default.pools.anthropic]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "anthropic", models = ["anthropic-wire"] }}
targets = [{{ kind = "provider_model", provider = "anthropic_ok", model = "anthropic-wire", key = "key", priority = 1 }}]
[route_groups.default.pools.gemini]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "gemini" }}
targets = [{{ kind = "provider_model", provider = "gemini_ok", model = "gemini-wire", key = "key", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "responses_ok", model = "responses-wire", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn snapall_handoff_manifest(
    port_a: u16,
    port_b: u16,
    upstream_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
{hub_v1_server_execution}
[providers.chat_alpha]
type = "openai_chat"
base_url = "{upstream_base_url}/fail/v1"
default_model = "chat-alpha-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.chat_alpha.models.chat-alpha-wire]
wire_name = "chat-alpha-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.responses_ok]
type = "responses"
base_url = "{upstream_base_url}/ok/v1"
default_model = "responses-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.responses_ok.models.responses-wire]
wire_name = "responses-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.anthropic_alpha]
type = "anthropic"
base_url = "{upstream_base_url}/fail"
default_model = "anthropic-alpha-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.anthropic_alpha.models.anthropic-alpha-wire]
wire_name = "anthropic-alpha-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.chat_ok]
type = "openai_chat"
base_url = "{upstream_base_url}/ok/v1"
default_model = "chat-ok-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.chat_ok.models.chat-ok-wire]
wire_name = "chat-ok-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[providers.gemini_alpha]
type = "gemini"
base_url = "{upstream_base_url}/fail/v1beta"
default_model = "gemini-alpha-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_SNAPALL_MATRIX_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.gemini_alpha.models.gemini-alpha-wire]
wire_name = "gemini-alpha-wire"
capabilities = ["text", "tools"]
supports_streaming = true
[debug]
log_console = false
snapshots = true
dry_run = false
retention = {{ raw_requests = 64, raw_responses = 64, events = 128 }}
[route_groups.default.pools.chat_handoff]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "openai_chat", required_capabilities = ["thinking"] }}
targets = [
  {{ kind = "provider_model", provider = "chat_alpha", model = "chat-alpha-wire", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "responses_ok", model = "responses-wire", key = "key", priority = 1 }}
]
[route_groups.default.pools.anthropic_handoff]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "anthropic", required_capabilities = ["thinking"] }}
targets = [
  {{ kind = "provider_model", provider = "anthropic_alpha", model = "anthropic-alpha-wire", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "chat_ok", model = "chat-ok-wire", key = "key", priority = 1 }}
]
[route_groups.default.pools.gemini_handoff]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "gemini", required_capabilities = ["thinking"] }}
targets = [
  {{ kind = "provider_model", provider = "gemini_alpha", model = "gemini-alpha-wire", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "chat_ok", model = "chat-ok-wire", key = "key", priority = 1 }}
]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "responses_ok", model = "responses-wire", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn responses_relay_nested_protocol_handoff_manifest(
    port_a: u16,
    port_b: u16,
    failed_base_url: &str,
    success_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let direct_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" }"#;
    let relay_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "relay", protocol_profile_owner = "v3.hub_relay_runtime_closeout", implemented = true, forbidden_reentry_behavior = "Responses endpoint must enter Hub Relay runtime and must not fall through to Direct/P6 or pending runtime.", runtime_owner_symbol = "execute_v3_responses_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_runtime.rs" }"#;
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION.replace(direct_binding, relay_binding);
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.relay_first]
type = "openai_chat"
base_url = "{failed_base_url}"
default_model = "relay-first"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_NESTED_HANDOFF_RELAY_FIRST_KEY" }}] }}
[providers.relay_first.models.relay-first]
wire_name = "wire-relay-first"
[providers.direct_second]
type = "responses"
base_url = "{failed_base_url}"
default_model = "direct-second"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_NESTED_HANDOFF_DIRECT_SECOND_KEY" }}] }}
[providers.direct_second.models.direct-second]
wire_name = "wire-direct-second"
[providers.relay_third]
type = "openai_chat"
base_url = "{failed_base_url}"
default_model = "relay-third"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_NESTED_HANDOFF_RELAY_THIRD_KEY" }}] }}
[providers.relay_third.models.relay-third]
wire_name = "wire-relay-third"
[providers.direct_final]
type = "responses"
base_url = "{success_base_url}"
default_model = "direct-final"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_NESTED_HANDOFF_DIRECT_FINAL_KEY" }}] }}
[providers.direct_final.models.direct-final]
wire_name = "wire-direct-final"
[forwarders.mixed]
model = "client-test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "relay_first", model = "relay-first", key = "key", priority = 4 }},
  {{ kind = "provider_model", provider = "direct_second", model = "direct-second", key = "key", priority = 3 }},
  {{ kind = "provider_model", provider = "relay_third", model = "relay-third", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "direct_final", model = "direct-final", key = "key", priority = 1 }}
]
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 128 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "forwarder", id = "mixed", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "mixed", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn p6_remote_continuation_manifest(
    port_a: u16,
    port_b: u16,
    websocket_v2_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let auth_alias = format!("key-{port_a}");
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.test]
type = "responses"
base_url = "http://controlled.invalid/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "{auth_alias}", env = "V3_P6_TEST_KEY" }}] }}
responses = {{ process = "chat", streaming = "always", transport = "websocket_v2", websocket_v2_url = "{websocket_v2_url}" }}
[providers.test.models.test]
wire_name = "wire-test"
aliases = ["client-test"]
capabilities = ["text", "tools", "tool_outputs"]
supports_streaming = true
supports_thinking = true
thinking = "optional"
max_tokens = 4096
max_context_tokens = 128000
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "{auth_alias}", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "{auth_alias}", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn p6_reselection_manifest(
    port_a: u16,
    port_b: u16,
    first_base_url: &str,
    second_base_url: &str,
    first_env: &str,
    second_env: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.first]
type = "responses"
base_url = "{first_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "{first_env}" }}] }}
[providers.first.models.test]
wire_name = "wire-first"
[providers.second]
type = "responses"
base_url = "{second_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "{second_env}" }}] }}
[providers.second.models.test]
wire_name = "wire-second"
[forwarders.responses]
model = "test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "first", model = "test", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "second", model = "test", key = "key", priority = 1 }}
]
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 128 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "forwarder", id = "responses", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "responses", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn anthropic_failure_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["anthropic"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["anthropic"]
{hub_v1_server_execution}
[providers.anthropic]
type = "anthropic"
base_url = "{provider_base_url}"
default_model = "anthropic-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_P6_ANTHROPIC_KEY" }}] }}
[providers.anthropic.models.anthropic-wire]
wire_name = "anthropic-wire"
aliases = ["anthropic-client"]
capabilities = ["text", "tools"]
supports_streaming = true
supports_thinking = false
max_tokens = 4096
max_context_tokens = 128000
[route_groups.default.pools.anthropic_client]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "anthropic", models = ["anthropic-client"] }}
targets = [{{ kind = "provider_model", provider = "anthropic", model = "anthropic-wire", key = "key", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "anthropic", model = "anthropic-wire", key = "key", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

#[derive(Debug)]
struct ProviderCapture {
    request_path: Option<String>,
    authorization: Option<String>,
    accept: Option<String>,
    session_id: Option<String>,
    thread_id: Option<String>,
    x_session_id: Option<String>,
    x_conversation_id: Option<String>,
    x_codex_turn_metadata: Option<String>,
    body: Value,
}

impl ProviderCapture {
    fn from_http(headers: &HeaderMap, body: Value) -> Self {
        Self {
            request_path: None,
            authorization: header_text(headers, "authorization"),
            accept: header_text(headers, "accept"),
            session_id: header_text(headers, "session-id"),
            thread_id: header_text(headers, "thread-id"),
            x_session_id: header_text(headers, "x-session-id"),
            x_conversation_id: header_text(headers, "x-conversation-id"),
            x_codex_turn_metadata: header_text(headers, "x-codex-turn-metadata"),
            body,
        }
    }

    fn from_websocket_handshake(request: &Request) -> Self {
        Self {
            request_path: None,
            authorization: request
                .headers()
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned),
            accept: None,
            session_id: None,
            thread_id: None,
            x_session_id: None,
            x_conversation_id: None,
            x_codex_turn_metadata: None,
            body: json!({"handshake": true}),
        }
    }

    fn from_body(body: Value) -> Self {
        Self {
            request_path: None,
            authorization: None,
            accept: None,
            session_id: None,
            thread_id: None,
            x_session_id: None,
            x_conversation_id: None,
            x_codex_turn_metadata: None,
            body,
        }
    }
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
}

async fn assert_no_remote_continuation_provider_send(
    captures: &mut mpsc::UnboundedReceiver<ProviderCapture>,
) {
    while let Ok(Some(extra)) = timeout(Duration::from_millis(100), captures.recv()).await {
        assert_ne!(
            extra
                .body
                .get("previous_response_id")
                .and_then(Value::as_str),
            Some("resp_server_remote_1"),
            "client payload headers must not authorize a second continuation provider send: {}",
            extra.body
        );
    }
}

#[derive(Clone)]
struct ProviderState {
    captures: mpsc::UnboundedSender<ProviderCapture>,
}

#[derive(Clone)]
struct HeldProviderState {
    captures: mpsc::UnboundedSender<ProviderCapture>,
    release: Arc<Semaphore>,
    fail_probes: bool,
}

async fn controlled_held_responses_upstream(
    State(state): State<Arc<HeldProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();
    if state.fail_probes
        && body
            .get("input")
            .is_some_and(|input| input.to_string().contains("ping; reply pong"))
    {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"error":"controlled probe failure"}"#))
            .unwrap();
    }
    let release = Arc::clone(&state.release);
    let body = futures_util::stream::once(async {
        Ok::<_, std::io::Error>(
            b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_held\",\"status\":\"in_progress\"}}\n\n"
                .to_vec(),
        )
    })
    .chain(futures_util::stream::once(async move {
        let _permit = release.acquire_owned().await.unwrap();
        Ok::<_, std::io::Error>(
            b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_held\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"held response released\"}]}]}}\n\ndata: [DONE]\n\n"
                .to_vec(),
        )
    }));
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(body))
        .unwrap()
}

async fn controlled_responses_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();

    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_sse\",\"status\":\"in_progress\"}}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_sse\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"controlled SSE response\"}]}]}}\n\ndata: [DONE]\n\n",
            ))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"resp_json","status":"completed","output_text":"ok"}"#,
            ))
            .unwrap()
    }
}

async fn target_origin_provider_ingress(
    State(ingress): State<Arc<std::sync::atomic::AtomicUsize>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response<Body> {
    ingress.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    next.run(request).await
}

async fn controlled_responses_relay_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();

    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(
                r#"event: response.created
data: {"type":"response.created","response":{"id":"resp_sse","status":"in_progress"}}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_sse","status":"completed","output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"relay sse reasoning summary"}]},{"type":"output_text","text":"relay sse final text"}],"output_text":"relay sse final text"}}

data: [DONE]

"#,
            ))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"resp_json","status":"completed","output_text":"ok","output":[{"type":"output_text","text":"ok"}]}"#,
            ))
            .unwrap()
    }
}

async fn controlled_responses_relay_tool_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();

    let has_tool_output = body
        .get("input")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                matches!(
                    item.get("type").and_then(Value::as_str),
                    Some("function_call_output" | "custom_tool_call_output")
                )
            })
        });
    let wants_apply_patch = body
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "apply_patch"));
    let response = if has_tool_output {
        json!({
            "id":"resp_body_metadata_completed",
            "status":"completed",
            "output_text":"RCCV3_BODY_METADATA_TURN2_OK",
            "output":[{"type":"output_text","text":"RCCV3_BODY_METADATA_TURN2_OK"}]
        })
    } else if wants_apply_patch {
        json!({
            "id":"resp_apply_patch_requires_action",
            "status":"requires_action",
            "output":[{
                "type":"function_call",
                "call_id":"call_apply_patch_parity",
                "name":"apply_patch",
                "arguments":"{\"patch\":\"*** Begin Patch\\n*** Update File: example.txt\\n@@\\n-old\\n+new\\n*** End Patch\"}"
            }]
        })
    } else {
        json!({
            "id":"resp_body_metadata_requires_action",
            "status":"requires_action",
            "output":[{
                "type":"function_call",
                "call_id":"call_body_metadata",
                "name":"lookup_weather",
                "arguments":"{\"city\":\"Paris\"}"
            }]
        })
    };
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&response).unwrap()))
        .unwrap()
}

async fn start_controlled_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_responses_upstream))
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

async fn start_target_origin_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    Arc<std::sync::atomic::AtomicUsize>,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
    std::net::SocketAddr,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let ingress = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_responses_upstream))
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&ingress),
            target_origin_provider_ingress,
        ));
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (
        format!("http://{address}/v1"),
        captures_rx,
        ingress,
        shutdown_tx,
        task,
        address,
    )
}

#[derive(Clone)]
struct OAuthTokenState {
    calls: Arc<std::sync::atomic::AtomicUsize>,
    access_token: String,
}

async fn oauth_token_endpoint(
    State(state): State<OAuthTokenState>,
    axum::Json(_body): axum::Json<Value>,
) -> Response<Body> {
    state
        .calls
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "access_token": state.access_token,
                "refresh_token": "rotated-refresh",
            }))
            .unwrap(),
        ))
        .unwrap()
}

async fn start_oauth_token_endpoint(
    access_token: String,
) -> (
    String,
    Arc<std::sync::atomic::AtomicUsize>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/refresh", post(oauth_token_endpoint))
        .with_state(OAuthTokenState {
            calls: Arc::clone(&calls),
            access_token,
        });
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}"), calls, shutdown_tx)
}

#[derive(Clone)]
struct OAuthRejectionState {
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

async fn oauth_rejection_endpoint(
    State(state): State<OAuthRejectionState>,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .calls
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let echoed = format!(
        "{{\"error\":\"oauth-reject-sentinel\",\"refresh_token\":{}}}",
        serde_json::to_string(
            body.get("refresh_token")
                .and_then(Value::as_str)
                .unwrap_or("missing-refresh-token")
        )
        .unwrap()
    );
    Response::builder()
        .status(StatusCode::UNAUTHORIZED)
        .header("content-type", "application/json")
        .body(Body::from(echoed))
        .unwrap()
}

async fn start_oauth_rejection_endpoint() -> (
    String,
    Arc<std::sync::atomic::AtomicUsize>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/refresh", post(oauth_rejection_endpoint))
        .with_state(OAuthRejectionState {
            calls: Arc::clone(&calls),
        });
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}"), calls, shutdown_tx)
}

fn oauth_manifest(
    port_a: u16,
    port_b: u16,
    provider_base_url: &str,
    source_path: &str,
    refresh_endpoint: &str,
    store_path: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{hub_v1_server_execution}
[providers.test]
type = "responses"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "oauth", entries = [{{ alias = "oauth", oauth_source = {{ kind = "codex_auth_json", path = "{source_path}" }}, refresh_endpoint = "{refresh_endpoint}", client_id = "test-client", oauth_store = {{ kind = "file", path = "{store_path}" }} }}] }}
[providers.test.models.test]
[debug]
log_console = false
snapshots = false
dry_run = false
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "oauth", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

// Stable public gate: OAuth refresh runs through the RCC HTTP entry and the
// refreshed bearer reaches the provider; the Codex source stays read-only.
#[tokio::test]
async fn oauth_refresh_bearer_reaches_provider_through_rcc_http_blackbox() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, upstream_shutdown) = start_controlled_upstream().await;
    let refreshed = "refreshed-access-token".to_string();
    let (token_base, token_calls, token_shutdown) =
        start_oauth_token_endpoint(refreshed.clone()).await;
    let dir = std::env::temp_dir().join(format!("rcc-oauth-http-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("auth.json");
    fs::write(
        &source_path,
        serde_json::to_vec(&json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": "stale-access",
                "refresh_token": "refresh-one",
                "expires_at": 0
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let source_before = fs::read(&source_path).unwrap();
    let store_path = dir.join("oauth-store.json");

    let handle = spawn_v3_server_aggregate(oauth_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
        &source_path.display().to_string(),
        &format!("{token_base}/refresh"),
        &store_path.display().to_string(),
    ))
    .await
    .unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model": "test", "input": "hello"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body_text = response.text().await.unwrap();
    let body: Value = serde_json::from_str(&body_text).unwrap();
    assert_eq!(body["id"], "resp_json");
    assert_eq!(body["output_text"], "ok");
    assert!(!body_text.contains(&refreshed));
    assert!(!body_text.contains("refresh-one"));
    assert!(!body_text.contains("test-client"));

    let capture = captures
        .recv()
        .await
        .expect("the provider must receive the request");
    assert_eq!(
        capture.authorization.as_deref(),
        Some(format!("Bearer {refreshed}").as_str())
    );
    assert_eq!(token_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        fs::read(&source_path).unwrap(),
        source_before,
        "the Codex auth.json source must never be written"
    );

    handle.shutdown().await;
    upstream_shutdown.send(()).unwrap();
    token_shutdown.send(()).unwrap();
}

#[tokio::test]
async fn oauth_refresh_rejection_never_reaches_client_or_model_endpoint() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, upstream_shutdown) = start_controlled_upstream().await;
    let (token_base, token_calls, token_shutdown) = start_oauth_rejection_endpoint().await;
    let dir = std::env::temp_dir().join(format!("rcc-oauth-reject-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("auth.json");
    fs::write(
        &source_path,
        serde_json::to_vec(&json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": "stale-access",
                "refresh_token": "refresh-one",
                "expires_at": 0
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let source_before = fs::read(&source_path).unwrap();
    let store_path = dir.join("oauth-store.json");

    let handle = spawn_v3_server_aggregate(oauth_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
        &source_path.display().to_string(),
        &format!("{token_base}/refresh"),
        &store_path.display().to_string(),
    ))
    .await
    .unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model": "test", "input": "hello"}))
        .send()
        .await;
    let error = response.expect_err(
        "a refresh rejection must terminate the request at the transport boundary, not \
         project a provider/proxy error payload",
    );
    assert!(
        !error.is_status(),
        "the client must not receive a projected provider/proxy HTTP status: {error}"
    );
    assert_eq!(token_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        captures.try_recv().is_err(),
        "the OAuth model endpoint must not be called after refresh rejection"
    );
    assert_eq!(
        fs::read(&source_path).unwrap(),
        source_before,
        "the Codex auth.json source must never be written"
    );

    handle.shutdown().await;
    upstream_shutdown.send(()).unwrap();
    token_shutdown.send(()).unwrap();
}

async fn start_controlled_held_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    Arc<Semaphore>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let release = Arc::new(Semaphore::new(0));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_held_responses_upstream))
        .with_state(Arc::new(HeldProviderState {
            captures: captures_tx,
            release: Arc::clone(&release),
            fail_probes: false,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (
        format!("http://{address}/v1"),
        captures_rx,
        release,
        shutdown_tx,
    )
}

async fn start_controlled_responses_relay_tool_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route(
            "/v1/responses",
            post(controlled_responses_relay_tool_upstream),
        )
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

async fn start_controlled_responses_relay_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_responses_relay_upstream))
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

#[derive(Clone)]
struct ControlledTerminalState {
    captures: mpsc::UnboundedSender<ProviderCapture>,
    status: StatusCode,
    content_type: &'static str,
    response_body: Vec<u8>,
    accepts: fn(&Value) -> bool,
}

async fn controlled_terminal_upstream(
    State(state): State<Arc<ControlledTerminalState>>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    let compact_reply = if uri.path() == "/v1/responses" {
        let text = body.to_string();
        if text.contains("turn-limit-refusal-summary") {
            Some(
                r#"{"id":"resp_compact_refusal","status":"completed","output":[{"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Some text"},{"type":"refusal","refusal":"No usable summary"}]}]}"#,
            )
        } else if text.contains("turn-limit-invisible-summary") {
            Some(
                r#"{"id":"resp_invisible_summary","status":"completed","output_text":"\u200b","output":[{"type":"output_text","text":"\u200b"},{"type":"function_call","call_id":"invisible_summary_call","name":"lookup_weather","arguments":"{}"}]}"#,
            )
        } else if text.contains("turn-limit-good-responses-summary") {
            Some(
                r#"{"id":"resp_compact_summary","status":"completed","output":[{"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Completed compact summary"}]}]}"#,
            )
        } else {
            None
        }
    } else {
        None
    };
    let compact_stream = body["stream"].as_bool() == Some(true);
    let accepted = (state.accepts)(&body);
    let mut capture = ProviderCapture::from_http(&headers, body);
    capture.request_path = Some(uri.path().to_owned());
    state.captures.send(capture).unwrap();
    if let Some(reply) = compact_reply {
        let (content_type, body) = if compact_stream {
            (
                "text/event-stream",
                format!(
                    "event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{reply}}}\n\ndata: [DONE]\n\n"
                ),
            )
        } else {
            ("application/json", reply.to_owned())
        };
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", content_type)
            .body(Body::from(body))
            .unwrap();
    }
    if !accepted {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"error":{"code":"1210","message":"fixture accepts text only"}}"#,
            ))
            .unwrap();
    }
    Response::builder()
        .status(state.status)
        .header("content-type", state.content_type)
        .header("retry-after", "17")
        .body(Body::from(state.response_body.clone()))
        .unwrap()
}

async fn start_controlled_terminal_upstream(
    status: StatusCode,
) -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    start_controlled_terminal_upstream_with_body(
        status,
        "application/json",
        br#"{"error":{"type":"rate_limit_error","message":"slow down","param":"upstream"}}"#
            .to_vec(),
    )
    .await
}

async fn start_controlled_terminal_upstream_with_body(
    status: StatusCode,
    content_type: &'static str,
    response_body: Vec<u8>,
) -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    start_controlled_terminal_upstream_with_body_when(status, content_type, response_body, |_| true)
        .await
}

async fn start_controlled_terminal_upstream_with_body_when(
    status: StatusCode,
    content_type: &'static str,
    response_body: Vec<u8>,
    accepts: fn(&Value) -> bool,
) -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_terminal_upstream))
        .route("/v1/responses/compact", post(controlled_terminal_upstream))
        .route(
            "/v1beta/models/*operation",
            post(controlled_terminal_upstream),
        )
        .route("/v1/messages", post(controlled_terminal_upstream))
        .route("/v1/chat/completions", post(controlled_terminal_upstream))
        .with_state(Arc::new(ControlledTerminalState {
            captures: captures_tx,
            status,
            content_type,
            response_body,
            accepts,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

async fn controlled_anthropic_wire_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body))
        .unwrap();

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"id":"resp_anthropic_json","status":"completed","output":[{"type":"output_text","text":"anthropic controlled"}]}"#,
        ))
        .unwrap()
}

async fn start_controlled_anthropic_wire_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_anthropic_wire_upstream))
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

async fn controlled_openai_chat_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();

    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(
                "data: {\"id\":\"chatcmpl_sse\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"chat-test\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"controlled chat SSE\"},\"finish_reason\":null}]}\n\ndata: {\"id\":\"chatcmpl_sse\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"chat-test\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            ))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"chatcmpl_json","object":"chat.completion","created":1,"model":"chat-test","choices":[{"index":0,"message":{"role":"assistant","content":"controlled chat JSON"},"finish_reason":"stop"}]}"#,
            ))
            .unwrap()
    }
}

async fn start_controlled_openai_chat_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(controlled_openai_chat_upstream),
        )
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

fn controlled_snapall_json_response(provider: &str, text: &str) -> Response<Body> {
    let value = match provider {
        "responses" => json!({
            "id": "resp_json",
            "object": "response",
            "status": "completed",
            "output_text": text,
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": text}]
            }]
        }),
        "chat" => json!({
            "id": "chatcmpl_json",
            "object": "chat.completion",
            "created": 1,
            "model": "chat-wire",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": text},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}
        }),
        "anthropic" => json!({
            "id": "msg_snapall_json",
            "type": "message",
            "role": "assistant",
            "model": "anthropic-wire",
            "content": [{"type": "text", "text": text}],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {"input_tokens": 3, "output_tokens": 2}
        }),
        "gemini" => json!({
            "candidates": [{
                "index": 0,
                "content": {"role": "model", "parts": [{"text": text}]},
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": 3,
                "candidatesTokenCount": 2,
                "totalTokenCount": 5
            }
        }),
        _ => unreachable!("controlled snapall provider"),
    };
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&value).unwrap()))
        .unwrap()
}

fn controlled_snapall_sse_response(provider: &str, text: &str) -> Response<Body> {
    let body = match provider {
        "responses" => format!(
            "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_sse\",\"status\":\"in_progress\"}}}}\n\nevent: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_sse\",\"status\":\"completed\",\"output\":[{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}],\"output_text\":\"{text}\"}}}}\n\ndata: [DONE]\n\n"
        ),
        "chat" => format!(
            "data: {{\"id\":\"chatcmpl_sse\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"chat-wire\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"{text}\"}},\"finish_reason\":null}}]}}\n\ndata: {{\"id\":\"chatcmpl_sse\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"chat-wire\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
        ),
        "anthropic" => format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_snapall_sse\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"anthropic-wire\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{{\"input_tokens\":3,\"output_tokens\":0}}}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{text}\"}}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\",\"stop_sequence\":null}},\"usage\":{{\"output_tokens\":2}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        ),
        "gemini" => format!(
            "data: {{\"candidates\":[{{\"index\":0,\"content\":{{\"role\":\"model\",\"parts\":[{{\"text\":\"{text}\"}}]}},\"finishReason\":null}}]}}\n\ndata: {{\"candidates\":[{{\"index\":0,\"content\":{{\"role\":\"model\",\"parts\":[{{\"text\":\"\"}}]}},\"finishReason\":\"STOP\"}}],\"usageMetadata\":{{\"promptTokenCount\":3,\"candidatesTokenCount\":2,\"totalTokenCount\":5}}}}\n\n"
        ),
        _ => unreachable!("controlled snapall provider"),
    };
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(body))
        .unwrap()
}

async fn controlled_snapall_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    uri: Uri,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    if uri.path().ends_with("/chat/completions")
        && body.pointer("/messages/0/content").and_then(Value::as_str)
            == Some("turn-limit-content-filter")
    {
        state
            .captures
            .send(ProviderCapture::from_http(&headers, body))
            .unwrap();
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"id":"chatcmpl_filtered","object":"chat.completion","model":"chat-wire","choices":[{"index":0,"message":{"role":"assistant","content":null},"finish_reason":"content_filter"}]}"#))
            .unwrap();
    }
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();
    let path = uri.path();
    if path.starts_with("/fail/") {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"error":{"type":"api_error","message":"controlled snapall alpha failure"}}"#,
            ))
            .unwrap();
    }
    let provider = if path.ends_with("/v1/responses") {
        "responses"
    } else if path.ends_with("/v1/chat/completions") {
        "chat"
    } else if path.ends_with("/v1/messages") {
        "anthropic"
    } else if path.contains(":generateContent") || path.contains(":streamGenerateContent") {
        "gemini"
    } else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let stream = body.get("stream").and_then(Value::as_bool) == Some(true)
        || uri.query() == Some("alt=sse")
        || path.ends_with(":streamGenerateContent");
    let text = match (provider, stream) {
        ("responses", false) => "controlled responses JSON",
        ("responses", true) => "controlled responses SSE",
        ("chat", false) => "controlled chat JSON",
        ("chat", true) => "controlled chat SSE",
        ("anthropic", false) => "controlled anthropic JSON",
        ("anthropic", true) => "controlled anthropic SSE",
        ("gemini", false) => "controlled gemini JSON",
        ("gemini", true) => "controlled gemini SSE",
        _ => unreachable!("controlled snapall provider"),
    };
    if stream {
        controlled_snapall_sse_response(provider, text)
    } else {
        controlled_snapall_json_response(provider, text)
    }
}

async fn start_controlled_snapall_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .fallback(controlled_snapall_upstream)
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}"), captures_rx, shutdown_tx)
}

#[allow(clippy::result_large_err)]
async fn start_controlled_continuation_websocket() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                _ = &mut shutdown_rx => return,
            };
            let captures = captures_tx.clone();
            let mut socket =
                accept_hdr_async(stream, move |request: &Request, response: WsResponse| {
                    captures
                        .send(ProviderCapture::from_websocket_handshake(request))
                        .unwrap();
                    Ok(response)
                })
                .await
                .unwrap();
            while let Some(message) = socket.next().await {
                let Ok(message) = message else {
                    break;
                };
                let bytes = match message {
                    Message::Text(text) => text.as_bytes().to_vec(),
                    Message::Binary(bytes) => bytes.to_vec(),
                    Message::Close(_) => break,
                    Message::Ping(bytes) => {
                        socket.send(Message::Pong(bytes)).await.unwrap();
                        continue;
                    }
                    Message::Pong(_) | Message::Frame(_) => continue,
                };
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                captures_tx
                    .send(ProviderCapture::from_body(body.clone()))
                    .unwrap();
                let response = if body.get("previous_response_id").and_then(Value::as_str)
                    == Some("resp_server_remote_1")
                {
                    json!({"type":"response.completed","response":{"id":"resp_server_remote_2","status":"completed","output":[{"type":"output_text","text":"server done"}]}})
                } else {
                    json!({"type":"response.completed","response":{"id":"resp_server_remote_1","status":"completed","output":[{"type":"function_call","call_id":"call_server_1","name":"lookup","arguments":"{}"}]}})
                };
                socket
                    .send(Message::Text(serde_json::to_string(&response).unwrap()))
                    .await
                    .unwrap();
            }
        }
    });
    (
        format!("ws://{address}/v1/responses"),
        captures_rx,
        shutdown_tx,
    )
}

#[allow(clippy::result_large_err)]
async fn start_incremental_controlled_continuation_websocket() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Receiver<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (closed_tx, closed_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let captures = captures_tx.clone();
        let mut socket =
            accept_hdr_async(stream, move |request: &Request, response: WsResponse| {
                captures
                    .send(ProviderCapture::from_websocket_handshake(request))
                    .unwrap();
                Ok(response)
            })
            .await
            .unwrap();
        let Some(Ok(message)) = socket.next().await else {
            let _ = closed_tx.send(());
            return;
        };
        let bytes = match message {
            Message::Text(text) => text.as_bytes().to_vec(),
            Message::Binary(bytes) => bytes.to_vec(),
            Message::Close(_) => {
                let _ = closed_tx.send(());
                return;
            }
            Message::Ping(bytes) => {
                socket.send(Message::Pong(bytes)).await.unwrap();
                let Some(Ok(next)) = socket.next().await else {
                    let _ = closed_tx.send(());
                    return;
                };
                match next {
                    Message::Text(text) => text.as_bytes().to_vec(),
                    Message::Binary(bytes) => bytes.to_vec(),
                    _ => {
                        let _ = closed_tx.send(());
                        return;
                    }
                }
            }
            Message::Pong(_) | Message::Frame(_) => {
                let _ = closed_tx.send(());
                return;
            }
        };
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        captures_tx.send(ProviderCapture::from_body(body)).unwrap();
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.output_text.delta",
                    "delta":"first"
                }))
                .unwrap(),
            ))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.completed",
                    "response":{
                        "id":"resp_incremental_after_disconnect",
                        "status":"completed",
                        "output":[{"type":"output_text","text":"first"}]
                    }
                }))
                .unwrap(),
            ))
            .await;
        let _ = socket.next().await;
        let _ = closed_tx.send(());
    });
    (
        format!("ws://{address}/v1/responses"),
        captures_rx,
        closed_rx,
    )
}

async fn controlled_failure_upstream() -> Response<Body> {
    Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"error":"controlled_unavailable"}"#))
        .unwrap()
}

async fn start_controlled_failure_upstream_all_protocols() -> (String, oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_failure_upstream))
        .route("/v1/chat/completions", post(controlled_failure_upstream))
        .route("/v1/messages", post(controlled_failure_upstream));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), shutdown_tx)
}

/// Upstream that answers every protocol with a real HTTP response carrying a
/// caller-chosen status, headers, and body.
///
/// The final exhausted Provider response is eligible for projection. Callers
/// use this upstream to test the actual client protocol and provider evidence.
async fn start_controlled_status_upstream(
    status: StatusCode,
    content_type: &'static str,
    response_body: &'static [u8],
) -> (String, oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route(
            "/v1/responses",
            post(move || async move {
                Response::builder()
                    .status(status)
                    .header("content-type", content_type)
                    .header("x-control-upstream", "status-upstream")
                    .body(Body::from(response_body))
                    .unwrap()
            }),
        )
        .route(
            "/v1/messages",
            post(move || async move {
                Response::builder()
                    .status(status)
                    .header("content-type", content_type)
                    .body(Body::from(response_body))
                    .unwrap()
            }),
        );
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), shutdown_tx)
}

/// A final candidate's immediate real upstream 502 keeps the fast HTTP boundary.
#[tokio::test]
async fn p6_real_upstream_502_is_recorded_as_provider_private_evidence() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("p6-upstream-502-evidence");
    let (failure_base_url, failure_shutdown) = start_controlled_status_upstream(
        StatusCode::BAD_GATEWAY,
        "application/json",
        br#"{"error":"controlled_bad_gateway"}"#,
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-upstream-502");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &failure_base_url))
            .await
            .unwrap();
    let port = handle.listeners[0].addr.port();

    let reply = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .expect("complete final HTTP 502 must be projected");
    let sse_committed = reply.status() == StatusCode::OK;
    if sse_committed {
        assert_eq!(reply.headers()["content-type"], "text/event-stream");
    } else {
        assert_eq!(reply.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(reply.headers()["content-type"], "application/json");
    }
    let wire = reply.text().await.expect("projected error must finish");
    if sse_committed {
        assert_eq!(wire.matches("event: error\n").count(), 1, "{wire}");
    }
    assert!(wire.contains("controlled_bad_gateway"), "{wire}");
    assert!(!wire.contains("response.completed"), "{wire}");

    let evidence =
        wait_for_v3_provider_terminal_evidence(&home_guard.codex_samples_root(port)).await;
    assert_eq!(
        evidence["kind"], "external_http",
        "a real upstream response head was received, so the evidence must not claim no response: {evidence}"
    );
    assert_eq!(evidence["status"], 502);
    assert_eq!(
        evidence["body"],
        json!(br#"{"error":"controlled_bad_gateway"}"#.as_slice())
    );
    // The headers the upstream really sent are recorded verbatim, byte for byte.
    // Only the controlled headers are asserted; the hop-by-hop `content-length`
    // and `date` this upstream also emits are recorded too but are not stable.
    let headers = evidence["headers"]
        .as_array()
        .unwrap_or_else(|| panic!("evidence headers must be an array: {evidence}"));
    let recorded = |name: &str| -> Value {
        headers
            .iter()
            .find(|entry| entry[0] == json!(name))
            .unwrap_or_else(|| panic!("upstream header {name} must be recorded: {evidence}"))[1]
            .clone()
    };
    assert_eq!(
        recorded("content-type"),
        json!("application/json".as_bytes())
    );
    assert_eq!(
        recorded("x-control-upstream"),
        json!("status-upstream".as_bytes())
    );

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    failure_shutdown.send(()).unwrap();
}

/// A received response head is evidence even when the body never decodes.
///
/// This is the third face of bug `705d624`. The upstream really answered 200
/// with `text/event-stream` and headers, but the stream's payload is malformed,
/// so the relay lane fails while consuming it and never reaches a complete
/// underlying response. Recording the witness only from a readable body would
/// then report `no_response` — claiming upstream said nothing when it plainly
/// did. The head must be recorded as `external_http`, and the client must still
/// see only an aborted SSE transfer.
#[tokio::test]
async fn provider_stream_head_is_recorded_as_evidence_when_the_payload_never_decodes() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("provider-stream-head-evidence");
    // `data:` that is not valid JSON: the SSE head and framing are real, the
    // payload cannot be decoded.
    let malformed_sse =
        b"event: response.created\ndata: {\"type\":\"response.created\"\n\n".to_vec();
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        malformed_sse,
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-stream-head-evidence");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let port = handle.listeners[0].addr.port();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .expect("a streaming client must receive the SSE response head");
    assert!(
        captures.recv().await.is_some(),
        "the provider must be reached"
    );
    // Client contract: only the SSE head plus an aborted transfer. No upstream
    // status, headers, or body is projected, and no proxy 502 is fabricated.
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let body = response.text().await;
    assert!(
        body.is_err(),
        "a malformed provider stream must abort the transfer, not project a response: {body:?}"
    );

    let evidence =
        wait_for_v3_provider_terminal_evidence(&home_guard.codex_samples_root(port)).await;
    assert_eq!(
        evidence["kind"], "external_http",
        "the upstream response head really arrived, so the evidence must not claim \
         no response: {evidence}"
    );
    assert_eq!(evidence["status"], 200);
    // The head is recorded verbatim; the payload was never readable, so no body
    // bytes are invented for it.
    let headers = evidence["headers"]
        .as_array()
        .unwrap_or_else(|| panic!("evidence headers must be an array: {evidence}"));
    let recorded = headers
        .iter()
        .find(|entry| entry[0] == json!("content-type"))
        .unwrap_or_else(|| panic!("the received head must be recorded: {evidence}"));
    assert_eq!(recorded[1], json!("text/event-stream".as_bytes()));
    assert_eq!(
        evidence["body"],
        json!(Vec::<u8>::new()),
        "an unreadable stream body must not be materialized into the evidence: {evidence}"
    );

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

/// A raw TCP upstream that answers with a real response head and then closes
/// before sending the `content-length` it promised.
///
/// Axum always sends a body consistent with its own framing, so this is the
/// only way to reach the transport path that fails *after* the head was already
/// parsed. That head is real evidence and must not be lost.
async fn start_truncated_body_upstream(
    status: StatusCode,
    declared_length: usize,
    sent_body: Vec<u8>,
) -> (String, oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => accepted,
            };
            let Ok((mut socket, _)) = accepted else {
                break;
            };
            let body = sent_body.clone();
            tokio::spawn(async move {
                let mut request = [0u8; 8192];
                let _ = socket.read(&mut request).await;
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {declared_length}\r\nconnection: close\r\n\r\n"
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.flush().await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (format!("http://{address}/v1"), shutdown_tx)
}

/// A content-type mismatch is decided only *after* the provider response head
/// has been read, so that head is real evidence: it must be recorded instead of
/// being reported as `no_response`.
#[tokio::test]
async fn provider_content_type_mismatch_records_the_received_head_as_evidence() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("provider-content-type-mismatch-evidence");
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        b"event: response.created\ndata: {}\n\n".to_vec(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-content-type-mismatch");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let port = handle.listeners[0].addr.port();

    // A non-streaming client asks for JSON while the provider answers with an
    // SSE content type. The mismatch is only knowable once the head is read.
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","input":"hello"}))
        .send()
        .await;
    assert!(
        captures.recv().await.is_some(),
        "the provider must be reached"
    );
    // Client contract: no provider status, headers, or body is projected, and no
    // proxy 502 is fabricated. The client sees a header-less close.
    let error = response.expect_err(
        "a non-streaming client must see a header-less close, never a projected \
         provider status or a fabricated 502",
    );
    assert!(
        !error.is_status(),
        "the client must never receive a projected HTTP status: {error}"
    );

    let evidence =
        wait_for_v3_provider_terminal_evidence(&home_guard.codex_samples_root(port)).await;
    assert_eq!(
        evidence["kind"], "external_http",
        "the upstream head really arrived before the content-type mismatch, so the \
         evidence must not claim no response: {evidence}"
    );
    assert_eq!(evidence["status"], 200);
    let headers = evidence["headers"]
        .as_array()
        .unwrap_or_else(|| panic!("evidence headers must be an array: {evidence}"));
    let recorded = headers
        .iter()
        .find(|entry| entry[0] == json!("content-type"))
        .unwrap_or_else(|| panic!("the received head must be recorded: {evidence}"));
    assert_eq!(recorded[1], json!("text/event-stream".as_bytes()));

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

/// A 2xx head whose body read fails is still a received head. It must be
/// recorded as evidence rather than being collapsed into `no_response`.
#[tokio::test]
async fn provider_truncated_body_records_the_received_head_as_evidence() {
    assert_truncated_provider_body_status(StatusCode::OK).await;
}

#[tokio::test]
async fn final_truncated_provider_error_breaks_transport_and_preserves_received_head() {
    assert_truncated_provider_body_status(StatusCode::SERVICE_UNAVAILABLE).await;
}

async fn assert_truncated_provider_body_status(status: StatusCode) {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("provider-truncated-body-evidence");
    let request_marker = "provider-truncated-body-request-marker";
    let (provider_base_url, shutdown) =
        start_truncated_body_upstream(status, 500, b"{\"incomplete\"".to_vec()).await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-truncated-body");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let port = handle.listeners[0].addr.port();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","input":request_marker}))
        .send()
        .await;
    // Client contract: a header-less close, never a fabricated 502.
    let error = response.expect_err(
        "a non-streaming client must see a header-less close, never a projected \
         provider status or a fabricated 502",
    );
    assert!(
        !error.is_status(),
        "the client must never receive a projected HTTP status: {error}"
    );

    let evidence =
        wait_for_v3_provider_terminal_evidence(&home_guard.codex_samples_root(port)).await;
    assert_eq!(
        evidence["kind"], "external_http",
        "the upstream answered with a real head before its body read failed, so \
         the evidence must not claim no response: {evidence}"
    );
    assert_eq!(evidence["status"], status.as_u16());
    let headers = evidence["headers"]
        .as_array()
        .unwrap_or_else(|| panic!("evidence headers must be an array: {evidence}"));
    let recorded = headers
        .iter()
        .find(|entry| entry[0] == json!("content-type"))
        .unwrap_or_else(|| panic!("the received head must be recorded: {evidence}"));
    assert_eq!(recorded[1], json!("application/json".as_bytes()));
    let sample_root = home_guard.codex_samples_root(port);
    let request_id = wait_for_v3_request_id_by_sample_marker(&sample_root, request_marker).await;
    let terminal_row = wait_for_v3_failed_request_row(&home_guard.path, port, &request_id).await;
    assert_eq!(
        terminal_row["meta"]["request_id"], request_id,
        "the terminal row must belong to the request under test: {terminal_row}"
    );
    assert_eq!(
        terminal_row["meta"]["provider_status"],
        status.as_u16(),
        "the public terminal row must preserve the received provider HTTP head: {terminal_row}"
    );
    if status == StatusCode::OK {
        assert_eq!(
            terminal_row["meta"]["error_category"], "network_error",
            "the public terminal row must preserve the internal response-processing category: {terminal_row}"
        );
    } else {
        assert!(evidence["body_read_failure"].is_string(), "{evidence}");
    }

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

/// The WebSocket entry is a client boundary too: a provider terminal there must
/// record the same provider-private evidence.
///
/// The WebSocket lane returns the real final 429 through its error envelope.
#[tokio::test]
async fn responses_websocket_provider_429_is_recorded_as_provider_private_evidence() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("ws-provider-429-evidence");
    let upstream_body = json!({
        "error": {"type":"rate_limit_error","message":"slow down","param":"upstream"}
    });
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::TOO_MANY_REQUESTS,
        "application/json",
        serde_json::to_vec(&upstream_body).unwrap(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-ws-429-evidence");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let port = handle.listeners[0].addr.port();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(
            json!({"type":"response.create","model":"client-test","input":"ws 429 evidence"})
                .to_string(),
        ))
        .await
        .unwrap();
    assert_websocket_provider_error(&mut socket, 429, "slow down").await;
    assert_eq!(captures.try_recv().unwrap().body["model"], "wire-test");
    assert!(captures.try_recv().is_err());

    let evidence =
        wait_for_v3_provider_terminal_evidence(&home_guard.codex_samples_root(port)).await;
    assert_eq!(evidence["kind"], "external_http");
    assert_eq!(evidence["status"], 429);
    assert_eq!(
        evidence["body"],
        json!(serde_json::to_vec(&upstream_body).unwrap())
    );
    // The real upstream header is recorded verbatim, not projected to the client.
    let headers = evidence["headers"]
        .as_array()
        .unwrap_or_else(|| panic!("evidence headers must be an array: {evidence}"));
    let recorded = |name: &str| -> Value {
        headers
            .iter()
            .find(|entry| entry[0] == json!(name))
            .unwrap_or_else(|| panic!("upstream header {name} must be recorded: {evidence}"))[1]
            .clone()
    };
    assert_eq!(
        recorded("content-type"),
        json!("application/json".as_bytes())
    );
    assert_eq!(recorded("retry-after"), json!("17".as_bytes()));

    let _ = socket.close(None).await;
    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    let _ = shutdown.send(());
}

async fn controlled_capturing_failure_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body))
        .unwrap();
    let mut response = controlled_failure_upstream().await;
    let headers = response.headers_mut();
    headers.append("connection", "keep-alive, X-Provider-Hop".parse().unwrap());
    headers.append("connection", "X-Second-Provider-Hop".parse().unwrap());
    headers.insert("x-provider-hop", "upstream-only".parse().unwrap());
    headers.insert(
        "x-second-provider-hop",
        "also-upstream-only".parse().unwrap(),
    );
    headers.insert("retry-after", "17".parse().unwrap());
    response
}

async fn start_controlled_failure_upstream() -> (String, oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new().route("/v1/responses", post(controlled_failure_upstream));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), shutdown_tx)
}

async fn start_controlled_capturing_failure_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_capturing_failure_upstream))
        .with_state(Arc::new(ProviderState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;
use test_ports::free_port;

#[tokio::test]
async fn starts_all_listeners_and_routes_gemini_runtime_input_errors_through_error_chain() {
    let _test_guard = TEST_LOCK.lock().await;
    let handle = spawn_v3_server_aggregate(manifest(free_port(), free_port()))
        .await
        .unwrap();
    assert_eq!(handle.listeners.len(), 2);
    let client = reqwest::Client::new();
    for listener in &handle.listeners {
        let health: serde_json::Value = client
            .get(format!("http://{}/health", listener.addr))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["server_id"], listener.server_id);
        assert_eq!(health["manifest_version"], 3);
        assert_ne!(health["build_version"], env!("CARGO_PKG_VERSION"));
        assert!(health["build_version"]
            .as_str()
            .is_some_and(|value| value.starts_with("0.90.")));
        let invalid_gemini = client
            .post(format!(
                "http://{}/v1beta/models/test/generateContent",
                listener.addr
            ))
            .json(&json!({}))
            .send()
            .await;
        assert!(
            invalid_gemini.is_err(),
            "invalid Gemini input must not receive an error response"
        );
    }
    handle.shutdown().await;
}

#[tokio::test]
async fn entry_protocol_binding_dispatches_relay_without_body_leakage() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_wire_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-entry-binding");
    let mut manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    for server in manifest.servers.values_mut() {
        server.endpoints = vec![
            "responses".to_string(),
            "anthropic".to_string(),
            "gemini".to_string(),
            "openai_chat".to_string(),
        ];
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::new();

    let anthropic = client
        .post(format!("{base}/v1/messages"))
        .json(&json!({
            "model":"client-test",
            "max_tokens":64,
            "messages":[{"role":"user","content":"hello"}],
            "stream":false
        }))
        .send()
        .await
        .unwrap();
    let anthropic_status = anthropic.status();
    let anthropic_body_text = anthropic.text().await.unwrap();
    assert_eq!(
        anthropic_status,
        StatusCode::OK,
        "Anthropic Relay response body: {anthropic_body_text}"
    );
    let anthropic_body: Value = serde_json::from_str(&anthropic_body_text).unwrap();
    assert_eq!(anthropic_body["content"][0]["text"], "anthropic controlled");
    let capture = captures.recv().await.unwrap();
    assert_eq!(
        capture.authorization.as_deref(),
        Some("Bearer secret-entry-binding")
    );
    assert_eq!(capture.body["model"], "wire-test");
    assert_eq!(capture.body["stream"], false);
    assert!(capture.body.get("metadata_center").is_none());

    let mut disabled_manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    for server in disabled_manifest.servers.values_mut() {
        server.endpoints = vec!["responses".to_string()];
    }
    let disabled_handle = spawn_v3_server_aggregate(disabled_manifest).await.unwrap();
    let disabled_base = format!("http://{}", disabled_handle.listeners[0].addr);
    let disabled = client
        .post(format!(
            "{disabled_base}/v1beta/models/test/generateContent"
        ))
        .json(&json!({}))
        .send()
        .await;
    assert!(
        disabled.is_err(),
        "disabled model entry must not receive an error response"
    );

    let unknown = client
        .post(format!("{disabled_base}/v1/unknown"))
        .send()
        .await;
    assert!(
        unknown.is_err(),
        "unknown model path must close without error response"
    );

    disabled_handle.shutdown().await;
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn openai_chat_http_entry_completes_responses_tool_round_trip() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-chat-tool-round-trip");
    let port_a = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_b = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut manifest = responses_relay_manifest(
        port_a.local_addr().unwrap().port(),
        port_b.local_addr().unwrap().port(),
        &provider_base_url,
    );
    drop((port_a, port_b));
    for server in manifest.servers.values_mut() {
        server.endpoints.push("openai_chat".to_string());
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::new();
    let tools = json!([{"type":"function","function":{"name":"lookup_weather","parameters":{"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}}}]);

    let first = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({
            "model":"client-test",
            "messages":[{"role":"user","content":"Weather in Paris?"}],
            "tools":tools,
            "stream":false
        }))
        .send()
        .await
        .unwrap();
    let first_status = first.status();
    let first_text = first.text().await.unwrap();
    assert_eq!(first_status, StatusCode::OK, "{first_text}");
    let first_body: Value = serde_json::from_str(&first_text).unwrap();
    assert_eq!(first_body["choices"][0]["finish_reason"], "tool_calls");
    let call = &first_body["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["id"], "call_body_metadata");
    assert_eq!(call["function"]["name"], "lookup_weather");
    assert_eq!(call["function"]["arguments"], "{\"city\":\"Paris\"}");
    let first_capture = captures.recv().await.unwrap();
    assert_eq!(first_capture.body["model"], "wire-test");

    let second = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({
            "model":"client-test",
            "messages":[
                {"role":"user","content":"Weather in Paris?"},
                {"role":"assistant","content":null,"tool_calls":[call]},
                {"role":"tool","tool_call_id":"call_body_metadata","content":"sunny"}
            ],
            "tools":tools,
            "stream":false
        }))
        .send()
        .await
        .unwrap();
    let second_status = second.status();
    let second_text = second.text().await.unwrap();
    assert_eq!(second_status, StatusCode::OK, "{second_text}");
    let second_body: Value = serde_json::from_str(&second_text).unwrap();
    assert_eq!(
        second_body["choices"][0]["message"]["content"],
        "RCCV3_BODY_METADATA_TURN2_OK"
    );
    let second_capture = captures.recv().await.unwrap();
    assert!(second_capture.body["input"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| {
            item["type"] == "function_call_output"
                && item["call_id"] == "call_body_metadata"
                && item["output"] == "sunny"
        })));

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn p6_models_endpoint_projects_manifest_catalog_with_alias_capabilities() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) = start_controlled_upstream().await;
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let client = reqwest::Client::new();
    let response: Value = client
        .get(format!("http://{}/v1/models", handle.listeners[0].addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["object"], "list");
    let model = response["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "client-test")
        .expect("alias must be projected as client visible model id");
    assert_eq!(model["canonical_model_id"], "test");
    assert_eq!(model["wire_model"], "wire-test");
    assert_eq!(model["provider_id"], "test");
    assert_eq!(model["capabilities"], json!(["text", "tools", "vision"]));
    assert_eq!(model["supports_streaming"], true);
    assert_eq!(model["supports_thinking"], true);
    assert_eq!(model["thinking"], "optional");
    assert_eq!(model["max_tokens"], 4096);
    assert_eq!(model["max_context_tokens"], 128000);
    assert_eq!(model["support_verbosity"], true);
    assert_eq!(model["supports_reasoning_summaries"], true);
    assert_eq!(model["supports_parallel_tool_calls"], true);
    assert_eq!(model["supports_search_tool"], false);
    assert_eq!(model["input_modalities"], json!(["text", "image"]));
    assert_eq!(model["supports_image_detail_original"], true);
    assert_eq!(model["experimental_supported_tools"], json!([]));
    assert_eq!(model["context_window"], 128000);
    assert_eq!(model["max_context_window"], 128000);
    assert!(
        response["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|model| model["id"] != "gpt-5.5"),
        "gpt-5.5 must not be invented for a route group that does not expose a gpt-5.5 target"
    );
    assert!(
        response["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|model| model["id"] != "offroute-test"),
        "models endpoint must stay scoped to the current listener route group like V2, not every enabled manifest provider model"
    );
    assert!(
        response["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|model| model["id"] != "test.offroute"),
        "unrouted provider model must not appear in direct catalog"
    );
    let direct = response["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "test.test")
        .expect("routed models must also appear under their provider.model direct id");
    assert_eq!(direct["direct_route"], true);
    assert_eq!(direct["provider_id"], "test");
    assert_eq!(direct["canonical_model_id"], "test");
    for id in [
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-5.7",
        "gpt-6.1-terra",
        "gpt-6-astra",
        "test.gpt-6.1-terra",
        "test.gpt-6-astra",
    ] {
        assert!(
            response["data"]
                .as_array()
                .unwrap()
                .iter()
                .all(|model| model["id"] != id),
            "{id} must not be exposed before the gpt-5.6 client surface is enabled"
        );
    }
    assert!(
        !serde_json::to_string(&response)
            .unwrap()
            .contains("V3_P6_TEST_KEY"),
        "model catalog must not expose auth handles"
    );
    handle.shutdown().await;
    let _ = shutdown.send(());
}

#[tokio::test]
async fn p6_models_endpoint_expose_models_publishes_entry_names_and_keeps_direct_surface() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) = start_controlled_upstream().await;
    let handle = spawn_v3_server_aggregate(p6_manifest_with_expose_models(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let response: Value = client
        .get(format!("http://{}/v1/models", handle.listeners[0].addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["object"], "list");
    let data = response["data"].as_array().unwrap();
    let find = |id: &str| data.iter().find(|model| model["id"] == id);

    // `expose_models` 中不对应任何 provider model 的名字是客户端入口名：它们与
    // `auto` 走同一条正常 VR 路由，只发布目录条目，不是直连条目。
    for entry_id in ["gpt-5.5", "auto"] {
        let entry = find(entry_id).unwrap_or_else(|| panic!("{entry_id} must be listed"));
        assert_eq!(
            entry["direct_route"], false,
            "{entry_id} must not be a direct route"
        );
        assert_eq!(
            entry["owned_by"], "routecodex",
            "{entry_id} is a client entry name"
        );
    }
    assert_eq!(
        find("gpt-5.5").unwrap()["context_window"],
        272000,
        "the default entry keeps the gpt-5.5 Codex capability surface"
    );
    assert_eq!(find("auto").unwrap()["context_window"], 128000);

    // 白名单仍裁剪"路由组可达条目"。
    assert!(
        find("client-test").is_some(),
        "a whitelisted routed visible id must stay listed"
    );
    for suppressed in ["offroute-test", "offroute"] {
        assert!(
            find(suppressed).is_none(),
            "{suppressed} is a routed visible id outside expose_models and must stay suppressed"
        );
    }
    // 隐藏的未来模型即使进入 expose_models 白名单也不得作为入口名暴露：
    // gpt-6.1-terra 对应 provider 模型但不属于任何 route pool，默认会被当作
    // 客户端入口名发布；hidden_models 版本下限必须把它裁掉。
    assert!(
        find("gpt-6.1-terra").is_none(),
        "hidden gpt-6.1-terra must not be published as an expose_models entry even when whitelisted"
    );

    // 直连面（provider.model）不受 `expose_models` 裁剪。
    for direct_id in ["test.test", "test.offroute"] {
        let direct = find(direct_id)
            .unwrap_or_else(|| panic!("{direct_id} must be listed as a direct route"));
        assert_eq!(direct["direct_route"], true, "{direct_id}");
    }
    handle.shutdown().await;
    let _ = shutdown.send(());
}

#[tokio::test]
async fn p6_models_endpoint_lists_gpt55_without_gpt56_catalog() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) = start_controlled_upstream().await;
    let mut manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    manifest
        .providers
        .get_mut("test")
        .unwrap()
        .models
        .get_mut("test")
        .unwrap()
        .capabilities
        .push("web_search".to_string());
    let mut gpt55_model = manifest.providers["test"].models["test"].clone();
    gpt55_model.id = "gpt-5.5".to_string();
    gpt55_model.wire_name = "gpt-5.5".to_string();
    gpt55_model.aliases = Vec::new();
    gpt55_model.capabilities = vec![
        "text".to_string(),
        "reasoning".to_string(),
        "tools".to_string(),
        "web_search".to_string(),
        "multimodal".to_string(),
    ];
    manifest
        .providers
        .get_mut("test")
        .unwrap()
        .models
        .insert("gpt-5.5".to_string(), gpt55_model);
    manifest
        .route_groups
        .get_mut("default")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets
        .push(routecodex_v3_config::V3RoutePoolTargetManifest {
            kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("test".to_string()),
            model: Some("gpt-5.5".to_string()),
            key: Some("key".to_string()),
            interface: None,
            priority: Some(2),
            weight: None,
        });
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let response: Value = client
        .get(format!("http://{}/v1/models", handle.listeners[0].addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    let data = response["data"].as_array().unwrap();
    for id in ["gpt-5.5", "client-test", "test.test", "test.gpt-5.5"] {
        let row = data
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(row["supports_search_tool"], false, "{row}");
        if let Some(capabilities) = row["capabilities"].as_array() {
            assert!(
                !capabilities.contains(&json!("web_search")),
                "retired capability: {row}"
            );
            let expected = if id == "test.gpt-5.5" {
                json!(["text", "reasoning", "tools", "multimodal"])
            } else {
                json!(["text", "tools", "vision"])
            };
            assert_eq!(
                row["capabilities"], expected,
                "ordinary capabilities: {row}"
            );
        } else {
            assert_eq!(id, "gpt-5.5", "configured rows retain capabilities");
        }
    }
    let gpt55 = data
        .iter()
        .find(|model| model["id"] == "gpt-5.5")
        .expect("gpt-5.5 must be listed when the current route group exposes a gpt-5.5 target");
    assert_eq!(gpt55["supports_reasoning_summaries"], true);
    assert_eq!(gpt55["support_verbosity"], true);
    assert_eq!(gpt55["supports_parallel_tool_calls"], true);
    assert_eq!(gpt55["context_window"], 272000);
    assert_eq!(gpt55["max_context_window"], 272000);
    assert_eq!(gpt55["supports_search_tool"], false);
    assert_eq!(gpt55["experimental_supported_tools"], json!([]));
    assert!(
        gpt55.get("use_responses_lite").is_none(),
        "gpt-5.5 must not enable Responses Lite; Codex uses this as a request/tool-surface selector"
    );
    assert!(
        gpt55.get("tool_mode").is_none(),
        "gpt-5.5 must not force code_mode_only; Codex hides first-class tools behind exec/wait when this is set"
    );
    assert_eq!(gpt55["input_modalities"], json!(["text", "image"]));
    for id in [
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-5.7",
        "gpt-6.1-terra",
        "gpt-6-astra",
    ] {
        assert!(
            data.iter().all(|model| model["id"] != id),
            "{id} must not be listed before the gpt-5.6 client surface is enabled"
        );
    }
    let client_test = data
        .iter()
        .find(|model| model["id"] == "client-test")
        .expect("configured alias must remain listed");
    assert_eq!(client_test["minimal_client_version"], "0.98.0");
    assert_eq!(response["models"], response["data"]);
}

#[tokio::test]
async fn p6_models_endpoint_single_provider_model_pair_advanced_stateful_capabilities() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) = start_controlled_upstream().await;
    let mut manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    // provider A（test）承载 model1/model2（单 provider 路由目标）与 shared（双 provider）；
    // provider B（other）承载 other-model（单 provider）与 shared（双 provider）。
    let mut model1 = manifest.providers["test"].models["test"].clone();
    model1.id = "model1".to_string();
    model1.wire_name = "model1".to_string();
    model1.aliases = Vec::new();
    model1.capabilities = vec![
        "text".to_string(),
        "reasoning".to_string(),
        "tools".to_string(),
        "web_search".to_string(),
    ];
    let mut model2 = model1.clone();
    model2.id = "model2".to_string();
    model2.wire_name = "model2".to_string();
    let mut shared = model1.clone();
    shared.id = "shared".to_string();
    shared.wire_name = "shared".to_string();
    manifest
        .providers
        .get_mut("test")
        .unwrap()
        .models
        .insert("model1".to_string(), model1);
    manifest
        .providers
        .get_mut("test")
        .unwrap()
        .models
        .insert("model2".to_string(), model2);
    manifest
        .providers
        .get_mut("test")
        .unwrap()
        .models
        .insert("shared".to_string(), shared);
    manifest.providers.insert(
        "other".to_string(),
        routecodex_v3_config::V3ProviderManifest {
            account_rotation: None,
            id: "other".to_string(),
            default_model: "other-model".to_string(),
            models: std::collections::BTreeMap::from([
                (
                    "other-model".to_string(),
                    routecodex_v3_config::V3ProviderModelManifest {
                        id: "other-model".to_string(),
                        wire_name: "other-model".to_string(),
                        aliases: Vec::new(),
                        capabilities: vec![
                            "text".to_string(),
                            "reasoning".to_string(),
                            "tools".to_string(),
                            "web_search".to_string(),
                        ],
                        supports_streaming: true,
                        supports_thinking: true,
                        thinking: None,
                        max_tokens: Some(8192),
                        max_context_tokens: Some(262144),
                        context_token_estimate_scale_bps: 10_000,
                        exclude_at_estimated_turns: None,
                        web_search_execution_mode: manifest.providers["test"].models["test"]
                            .web_search_execution_mode
                            .clone(),
                        features: std::collections::BTreeMap::new(),
                        availability: None,
                    },
                ),
                (
                    "shared".to_string(),
                    routecodex_v3_config::V3ProviderModelManifest {
                        id: "shared".to_string(),
                        wire_name: "shared".to_string(),
                        aliases: Vec::new(),
                        capabilities: vec![
                            "text".to_string(),
                            "reasoning".to_string(),
                            "tools".to_string(),
                            "web_search".to_string(),
                        ],
                        supports_streaming: true,
                        supports_thinking: true,
                        thinking: None,
                        max_tokens: Some(8192),
                        max_context_tokens: Some(262144),
                        context_token_estimate_scale_bps: 10_000,
                        exclude_at_estimated_turns: None,
                        web_search_execution_mode: manifest.providers["test"].models["test"]
                            .web_search_execution_mode
                            .clone(),
                        features: std::collections::BTreeMap::new(),
                        availability: None,
                    },
                ),
            ]),
            responses: manifest.providers["test"].responses.clone(),
            concurrency: manifest.providers["test"].concurrency.clone(),
            health: manifest.providers["test"].health.clone(),
            provider_request_cleanup: manifest.providers["test"].provider_request_cleanup.clone(),
            compatibility_profile: manifest.providers["test"].compatibility_profile.clone(),
            features: std::collections::BTreeMap::new(),
            request_timeout_ms: manifest.providers["test"].request_timeout_ms,
            ..manifest.providers["test"].clone()
        },
    );
    let pools = manifest
        .route_groups
        .get_mut("default")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    pools.targets = vec![
        routecodex_v3_config::V3RoutePoolTargetManifest {
            kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("test".to_string()),
            model: Some("model1".to_string()),
            key: Some("key".to_string()),
            interface: None,
            priority: Some(1),
            weight: None,
        },
        routecodex_v3_config::V3RoutePoolTargetManifest {
            kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("test".to_string()),
            model: Some("model2".to_string()),
            key: Some("key".to_string()),
            interface: None,
            priority: Some(2),
            weight: None,
        },
        routecodex_v3_config::V3RoutePoolTargetManifest {
            kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("test".to_string()),
            model: Some("shared".to_string()),
            key: Some("key".to_string()),
            interface: None,
            priority: Some(3),
            weight: None,
        },
        routecodex_v3_config::V3RoutePoolTargetManifest {
            kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("other".to_string()),
            model: Some("shared".to_string()),
            key: Some("key".to_string()),
            interface: None,
            priority: Some(4),
            weight: None,
        },
    ];
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let response: Value = client
        .get(format!("http://{}/v1/models", handle.listeners[0].addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let data = response["data"].as_array().unwrap();
    // model1/model2 由单一 provider 承载：高级有状态能力打开。
    for id in ["model1", "model2"] {
        let model = data
            .iter()
            .find(|model| model["id"] == id)
            .unwrap_or_else(|| panic!("{id} must be listed"));
        assert_eq!(model["support_verbosity"], true, "{id} single provider");
        assert_eq!(
            model["supports_reasoning_summaries"], true,
            "{id} single provider"
        );
        assert_eq!(model["default_verbosity"], "low", "{id} single provider");
        assert_eq!(
            model["reasoning_summary_format"], "experimental",
            "{id} single provider"
        );
    }
    // shared 被两个 provider 承载：多路由目标，只保留无状态请求能力。
    let shared_entry = data
        .iter()
        .find(|model| model["id"] == "shared")
        .expect("shared must be listed");
    assert_eq!(
        shared_entry["support_verbosity"], false,
        "shared multi-provider"
    );
    assert_eq!(
        shared_entry["supports_reasoning_summaries"], false,
        "shared multi-provider"
    );
    assert_eq!(
        shared_entry["default_verbosity"], "none",
        "shared multi-provider"
    );
    assert_eq!(
        shared_entry["reasoning_summary_format"], "none",
        "shared multi-provider"
    );
    // direct 条目（provider.model）恒为单 provider 直连：高级能力始终打开。
    for direct_id in ["test.model1", "test.model2", "test.shared", "other.shared"] {
        let direct = data
            .iter()
            .find(|model| model["id"] == direct_id)
            .unwrap_or_else(|| panic!("{direct_id} must be listed as direct route"));
        assert_eq!(direct["direct_route"], true, "{direct_id}");
        assert_eq!(direct["support_verbosity"], true, "{direct_id} direct");
        assert_eq!(
            direct["supports_reasoning_summaries"], true,
            "{direct_id} direct"
        );
    }
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn issue4a0b3aa_responses_relay_forwards_orphan_and_projects_actual_final_400() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("issue4a0b3aa-orphan");
    let provider_error = json!({"error": {
        "message":"issue4a0b3aa_actual_provider_400",
        "type":"invalid_request_error",
        "code":"issue4a0b3aa_orphan_rejected"
    }});
    let (provider_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::BAD_REQUEST,
        "application/json",
        serde_json::to_vec(&provider_error).unwrap(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "issue4a0b3aa-fixture");
    let manifest = responses_relay_manifest(free_port(), free_port(), &provider_url);
    assert_eq!(manifest.providers.len(), 1);
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let port = handle.listeners[0].addr.port();
    let input = json!([{
        "type":"function_call_output",
        "call_id":"call_4a0b3aa_orphan",
        "output":"tool failure remains data\r\nexact output"
    }]);
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test", "input":input, "stream":false}))
        .send()
        .await;
    let capture = timeout(Duration::from_secs(2), captures.recv()).await;
    eprintln!("issue4a0b3aa client={response:?}; first_provider={capture:?}");
    // Shut down test-owned listeners even when the baseline forwarding assertion fails.
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
    let capture = capture
        .expect("Req04 must forward the orphan to the first Provider")
        .expect("Provider capture must remain available");
    assert_eq!(capture.request_path.as_deref(), Some("/v1/responses"));
    assert_eq!(
        capture.body["input"], input,
        "first Provider item must stay exact"
    );
    assert!(capture.body["input"][0].get("id").is_none());
    assert!(
        captures.try_recv().is_err(),
        "the Provider must receive exactly one attempt"
    );
    let response = response.expect("actual final Provider HTTP 400 projection");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.json::<Value>().await.unwrap(), provider_error);
    let samples = home_guard.codex_samples_root(port);
    let terminal = wait_for_v3_provider_terminal_evidence(&samples).await;
    assert_eq!(terminal["kind"], "external_http", "{terminal}");
    assert_eq!(terminal["status"], 400, "{terminal}");
    assert_eq!(
        terminal["body"],
        json!(serde_json::to_vec(&provider_error).unwrap())
    );
    let failures = wait_for_concurrency_failure_source(&samples).await;
    let attempts = failures["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 1, "{failures}");
    assert_eq!(attempts[0]["provider_id"], "test", "{failures}");
    assert_eq!(
        attempts[0]["provider_key"], "test:default:key:test",
        "{failures}"
    );
    assert_eq!(attempts[0]["provider_status"], 400, "{failures}");
    assert_eq!(
        attempts[0]["diagnostic_source"]["code"], "provider_http_400",
        "{failures}"
    );
    eprintln!(
        "issue4a0b3aa exact_input={input}; client_error={provider_error}; typed_error={failures}"
    );
}

#[tokio::test]
async fn responses_relay_client_metadata_does_not_restore_missing_parent_call() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-body-metadata");
    let manifest = responses_relay_manifest(free_port(), free_port(), &provider_base_url);
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client_metadata = json!({
        "session_id":"rccv3-body-session-test",
        "thread_id":"rccv3-body-thread-test",
        "turn_id":"turn-body-1"
    });

    let first = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":"use lookup_weather",
            "tools":[{"type":"function","name":"lookup_weather"}],
            "client_metadata": client_metadata
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 200);
    let first_body: Value = first.json().await.unwrap();
    assert_eq!(first_body["status"], "requires_action");

    let second = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":[{
                "type":"function_call_output",
                "call_id":"call_body_metadata",
                "output":"weather=clear RCCV3_BODY_METADATA_TURN2_OK"
            }],
            "tools":[{"type":"function","name":"lookup_weather"}],
            "client_metadata": {
                "session_id":"rccv3-body-session-test",
                "thread_id":"rccv3-body-thread-test",
                "turn_id":"turn-body-2"
            }
        }))
        .send()
        .await;
    assert_eq!(second.unwrap().status(), StatusCode::OK);

    let first_capture = timeout(Duration::from_secs(2), captures.recv())
        .await
        .expect("first request must reach provider")
        .unwrap();
    assert_eq!(first_capture.body["model"], "wire-test");
    assert!(first_capture.body.get("client_metadata").is_none());
    assert!(first_capture.body.get("metadata").is_none());
    let second_capture = captures.recv().await.unwrap();
    assert_eq!(second_capture.body["input"].as_array().unwrap().len(), 1);
    assert_eq!(
        second_capture.body["input"][0]["call_id"],
        "call_body_metadata"
    );
    assert!(second_capture.body.get("client_metadata").is_none());
    assert!(second_capture.body.get("metadata").is_none());

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_different_client_metadata_does_not_restore_missing_parent_call() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-body-mismatch");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let first = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":"use lookup_weather",
            "tools":[{"type":"function","name":"lookup_weather"}],
            "client_metadata": {
                "session_id":"rccv3-body-session-a",
                "thread_id":"rccv3-body-thread-a"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 200);
    let first_body: Value = first.json().await.unwrap();
    assert_eq!(first_body["status"], "requires_action");

    let second = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":[{
                "type":"function_call_output",
                "call_id":"call_body_metadata",
                "output":"wrong scope"
            }],
            "client_metadata": {
                "session_id":"rccv3-body-session-b",
                "thread_id":"rccv3-body-thread-b"
            }
        }))
        .send()
        .await;
    assert_eq!(second.unwrap().status(), StatusCode::OK);
    let _first_capture = captures.recv().await.unwrap();
    let second_capture = captures.recv().await.unwrap();
    assert_eq!(second_capture.body["input"].as_array().unwrap().len(), 1);
    assert_eq!(second_capture.body["input"][0]["output"], "wrong scope");
    assert!(second_capture.body.get("client_metadata").is_none());

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_orphan_tool_output_without_client_scope_reaches_provider() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-missing-scope");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":"use lookup_weather",
            "tools":[{"type":"function","name":"lookup_weather"}],
            "client_metadata": {
                "session_id":"rccv3-body-session-present",
                "thread_id":"rccv3-body-thread-present"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["status"], "requires_action");
    let _first_capture = captures.recv().await.unwrap();

    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":[{
                "type":"function_call_output",
                "call_id":"call_body_metadata",
                "output":"missing scope"
            }]
        }))
        .send()
        .await;
    assert_eq!(response.unwrap().status(), StatusCode::OK);
    let second_capture = captures.recv().await.unwrap();
    assert_eq!(second_capture.body["input"].as_array().unwrap().len(), 1);
    assert_eq!(second_capture.body["input"][0]["output"], "missing scope");

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_full_history_tool_pair_without_client_scope_reaches_provider() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-full-history");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":[
                {"role":"user","content":"use lookup_weather"},
                {
                    "type":"function_call",
                    "call_id":"call_full_history",
                    "name":"lookup_weather",
                    "arguments":"{\"city\":\"Paris\"}"
                },
                {
                    "type":"function_call_output",
                    "call_id":"call_full_history",
                    "output":"weather=clear"
                }
            ],
            "stream":false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["status"], "completed");

    let capture = captures.recv().await.unwrap();
    assert_eq!(capture.body["input"][1]["call_id"], "call_full_history");
    assert_eq!(capture.body["input"][2]["call_id"], "call_full_history");
    assert!(
        capture.body.get("client_metadata").is_none(),
        "{:?}",
        capture.body
    );
    assert_eq!(capture.session_id, None);
    assert_eq!(capture.thread_id, None);
    assert_eq!(capture.x_session_id, None);
    assert_eq!(capture.x_conversation_id, None);
    assert_eq!(capture.x_codex_turn_metadata, None);

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_apply_patch_feedback_preserves_client_output_two_turns() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_tool_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-apply-patch-parity");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let tools = json!([{"type":"custom","name":"apply_patch","format":{"type":"text"}}]);

    for output in [
        "apply_patch verification failed: Failed to find expected lines in /tmp/rcc-apply-patch-probe/multi.txt:\r\nalpha\r\nbeta",
        "Success. Updated /tmp/rcc-apply-patch-probe/multi.txt\r\n",
    ] {
        let first = client
            .post(&endpoint)
            .json(&json!({
                "model":"client-test", "input":"edit example.txt", "tools":tools, "stream":false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let first_body: Value = first.json().await.unwrap();
        let call = &first_body["output"][0];
        assert_eq!(call["type"], "custom_tool_call");
        assert_eq!(call["name"], "apply_patch");
        assert_eq!(call["call_id"], "call_apply_patch_parity");
        assert!(call["input"].as_str().unwrap().contains("*** Begin Patch"));
        let first_capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            first_capture.body["tools"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| { item["name"] == "apply_patch" })),
            "provider tool declaration changed: {:?}",
            first_capture.body
        );

        let second = client.post(&endpoint).json(&json!({
            "model":"client-test", "input":[
                {"role":"user","content":"edit example.txt"},
                call,
                {"type":"custom_tool_call_output","call_id":"call_apply_patch_parity","output":output}
            ], "tools":tools, "stream":false
        })).send().await.unwrap();
        assert_eq!(second.status(), StatusCode::OK);
        let second_body: Value = second.json().await.unwrap();
        assert_eq!(second_body["status"], "completed");
        let second_capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            second_capture.body["input"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| {
                    item["call_id"] == "call_apply_patch_parity" && item["output"] == output
                })),
            "provider-bound output changed: {:?}",
            second_capture.body
        );
    }

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

const DSML_ANTHROPIC_SSE: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_dsml\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"wire-test\",\"content\":[],\"usage\":{\"input_tokens\":1}}}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"<thinking>internal plan</thinking>Visible answer.\\n\\\"</｜DSML｜parameter>\\\"\\n\\\"</｜DSML｜invoke>\\\"\\n\\\"</｜DSML｜tool_calls>\\\"\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":8}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n"
);

fn anthropic_sse_text_fixture(text: &str, native_tool: bool) -> Vec<u8> {
    let mut events = vec![
        json!({"type":"message_start","message":{"id":"msg_control_fixture","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        json!({"type":"content_block_stop","index":0}),
    ];
    if native_tool {
        events.extend([
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"call_native_dsml","name":"exec_command","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":\"pwd\"}"}}),
            json!({"type":"content_block_stop","index":1}),
        ]);
    }
    events.extend([
        json!({"type":"message_delta","delta":{"stop_reason":if native_tool {"tool_use"} else {"end_turn"}},"usage":{"output_tokens":8}}),
        json!({"type":"message_stop"}),
    ]);
    let mut bytes = Vec::new();
    for event in events {
        bytes.extend_from_slice(
            format!(
                "event: {}\ndata: {}\n\n",
                event["type"].as_str().unwrap(),
                event
            )
            .as_bytes(),
        );
    }
    bytes
}

fn anthropic_sse_cache_usage_fixture(
    input_tokens: u64,
    cache_read: u64,
    cache_creation: u64,
    output_tokens: u64,
    text: &str,
) -> Vec<u8> {
    let events = vec![
        json!({"type":"message_start","message":{"id":"msg_usage_fixture","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":input_tokens,"cache_read_input_tokens":cache_read,"cache_creation_input_tokens":cache_creation}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":output_tokens}}),
        json!({"type":"message_stop"}),
    ];
    let mut bytes = Vec::new();
    for event in events {
        bytes.extend_from_slice(
            format!(
                "event: {}\ndata: {}\n\n",
                event["type"].as_str().unwrap(),
                event
            )
            .as_bytes(),
        );
    }
    bytes
}

fn client_sse_terminal_usage(body: &str) -> Value {
    let mut usage = None;
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let candidate = event
            .get("response")
            .and_then(|response| response.get("usage"))
            .or_else(|| event.get("usage"));
        if let Some(value) = candidate {
            if value.is_object() {
                usage = Some(value.clone());
            }
        }
    }
    usage.expect("client terminal event must carry usage")
}

#[tokio::test]
async fn responses_client_anthropic_cache_usage_projects_openai_details_shape() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "usage-controlled-key");
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        anthropic_sse_cache_usage_fixture(3748, 217088, 0, 707, "cached answer"),
    )
    .await;
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(captures.recv().await.is_some());
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    let usage = client_sse_terminal_usage(&body);
    assert_eq!(usage["input_tokens"], json!(220836), "{body}");
    assert_eq!(
        usage["input_tokens_details"]["cached_tokens"],
        json!(217088),
        "{body}"
    );
    assert_eq!(usage["total_tokens"], json!(221543), "{body}");
    assert_eq!(usage["output_tokens"], json!(707), "{body}");
    assert!(
        !body.contains("cache_read_input_tokens"),
        "anthropic-private cache field leaked to responses client: {body}"
    );
    assert!(
        !body.contains("cache_creation_input_tokens"),
        "anthropic-private cache field leaked to responses client: {body}"
    );
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[derive(Clone)]
struct ControlledAnthropicReasoningState {
    captures: mpsc::UnboundedSender<ProviderCapture>,
    request_count: Arc<std::sync::atomic::AtomicUsize>,
    strict_reasoning_lookup_followup: bool,
}

fn anthropic_sse_bytes(events: Vec<Value>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for event in events {
        bytes.extend_from_slice(
            format!(
                "event: {}\ndata: {}\n\n",
                event["type"].as_str().unwrap(),
                event
            )
            .as_bytes(),
        );
    }
    bytes
}

// Controlled provider fixtures (NOT a live provider sample). Turn 1 returns a
// `thinking` block carrying an Anthropic prompt-cache breakpoint
// (`cache_control`) plus a native `tool_use`. Turn 2 returns a final text
// answer. The transparent-proxy contract requires the reasoning extension and
// the paired tool history to survive the round trip.
fn anthropic_sse_reasoning_tool_call_fixture() -> Vec<u8> {
    anthropic_sse_bytes(vec![
        json!({"type":"message_start","message":{"id":"msg_p0_turn1","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":11}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"Let me check the lookup."}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":"","cache_control":{"type":"ephemeral"}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"plan the lookup"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_p0_reasoning","name":"mcp__codex_apps__codex_security_cloud__lookup","input":{}}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"p0 reasoning\",\"limit\":3}"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":6}}),
        json!({"type":"message_stop"}),
    ])
}

fn anthropic_sse_redacted_reasoning_tool_call_fixture() -> Vec<u8> {
    anthropic_sse_bytes(vec![
        json!({"type":"message_start","message":{"id":"msg_p0_redacted_turn1","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":11}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","cache_control":{"type":"ephemeral"},"x-p0-marker":"plaintext","x-p0-opaque":{"a":1}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plan the lookup"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"native-redacted-data","cache_control":{"type":"ephemeral"},"x-p0-marker":"redacted","x-p0-opaque":{"b":2}}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_p0_redacted","name":"mcp__codex_apps__codex_security_cloud__lookup","input":{}}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"p0 reasoning\",\"limit\":3}"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":6}}),
        json!({"type":"message_stop"}),
    ])
}

fn anthropic_sse_mixed_reasoning_tool_call_fixture() -> Vec<u8> {
    anthropic_sse_bytes(vec![
        json!({"type":"message_start","message":{"id":"msg_p0_mixed_turn1","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":11}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plain reasoning"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"plain-signature"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"redacted-encrypted","cache_control":{"type":"ephemeral"}}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_p0_mixed","name":"mcp__codex_apps__codex_security_cloud__lookup","input":{}}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"p0 reasoning\",\"limit\":3}"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":6}}),
        json!({"type":"message_stop"}),
    ])
}

fn anthropic_sse_final_fixture() -> Vec<u8> {
    anthropic_sse_bytes(vec![
        json!({"type":"message_start","message":{"id":"msg_p0_turn2","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":13}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"final reasoning","cache_control":{"type":"ephemeral"}}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"lookup complete: 42"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}),
        json!({"type":"message_stop"}),
    ])
}

const REASONING_LOOKUP_CONTROL: &str = "null-empty-ciphertext-reasoning-control";
const REASONING_LOOKUP_ASSISTANT_TEXT: &str = "Let me check the lookup.";
const REASONING_LOOKUP_TOOL: &str = "mcp__codex_apps__codex_security_cloud__lookup";
const REASONING_LOOKUP_CALL_ID: &str = "toolu_p0_reasoning";

fn execute_reasoning_lookup_tool(call: &Value) -> String {
    assert_eq!(call["name"], REASONING_LOOKUP_TOOL);
    let input: Value = serde_json::from_str(call["arguments"].as_str().expect("arguments"))
        .expect("decoded tool arguments");
    assert_eq!(input, json!({"query":"p0 reasoning","limit":3}));
    let limit = input["limit"].as_u64().expect("limit");
    (limit * 14).to_string()
}

fn reasoning_lookup_tool_declaration() -> Value {
    json!({
        "name":REASONING_LOOKUP_TOOL,
        "input_schema":{
            "type":"object",
            "properties":{
                "query":{"type":"string"},
                "limit":{"type":"integer"}
            },
            "required":["query"]
        }
    })
}

fn reasoning_lookup_expected_tools() -> Vec<Value> {
    vec![reasoning_lookup_tool_declaration()]
}

fn validate_reasoning_lookup_tool_declaration(body: &Value) -> Result<(), String> {
    let tools = body["tools"]
        .as_array()
        .ok_or_else(|| format!("missing provider tool declarations: {body}"))?;
    let expected_tools = reasoning_lookup_expected_tools();
    if tools != expected_tools.as_slice() {
        return Err(format!(
            "reasoning lookup tool declarations changed (expected exact lookup declaration): {body}"
        ));
    }
    Ok(())
}

fn validate_reasoning_lookup_opening_message(body: &Value) -> Result<(), String> {
    let messages = body["messages"]
        .as_array()
        .ok_or_else(|| format!("missing provider messages: {body}"))?;
    let opening_message = messages
        .first()
        .ok_or_else(|| format!("missing opening user message: {body}"))?;
    let opening_content = opening_message["content"]
        .as_array()
        .ok_or_else(|| format!("missing opening message content: {body}"))?;
    if opening_message["role"] != "user"
        || opening_content.len() != 1
        || opening_content[0] != json!({"type":"text","text":REASONING_LOOKUP_CONTROL})
    {
        return Err(format!(
            "opening message must contain exactly one reasoning lookup control text block: {body}"
        ));
    }
    Ok(())
}

fn validate_reasoning_lookup_followup(body: &Value) -> Result<(), String> {
    validate_reasoning_lookup_opening_message(body)?;
    validate_reasoning_lookup_tool_declaration(body)?;
    validate_reasoning_lookup_pair(body)
}

fn validate_reasoning_lookup_pair(body: &Value) -> Result<(), String> {
    let messages = body["messages"]
        .as_array()
        .ok_or_else(|| format!("missing paired provider messages: {body}"))?;
    let mut tool_use_at = None;
    let mut tool_result_at = None;
    let mut thinking_blocks = Vec::new();
    for (message_index, message) in messages.iter().enumerate() {
        let role = message["role"].as_str().unwrap_or_default();
        for (block_index, block) in message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            match block["type"].as_str() {
                Some("tool_use") if tool_use_at.is_none() => {
                    tool_use_at = Some((message_index, block_index, role, block));
                }
                Some("tool_use") => {
                    return Err(format!("unexpected duplicate tool_use: {body}"));
                }
                Some("tool_result") if tool_result_at.is_none() => {
                    tool_result_at = Some((message_index, block_index, role, block));
                }
                Some("tool_result") => {
                    return Err(format!("unexpected duplicate tool_result: {body}"));
                }
                Some("thinking") => {
                    if block["thinking"]
                        .as_str()
                        .is_none_or(|text| text.trim().is_empty())
                    {
                        return Err(format!("thinking block missing text: {body}"));
                    }
                    if block.get("signature").is_some_and(|sig| !sig.is_string()) {
                        return Err(format!(
                            "thinking block signature must be a string when present: {body}"
                        ));
                    }
                    thinking_blocks.push((message_index, block_index, block));
                }
                Some("redacted_thinking")
                    if block["data"].as_str().is_none_or(|data| data.is_empty()) =>
                {
                    return Err(format!(
                        "redacted_thinking block must carry non-empty data: {body}"
                    ));
                }
                _ => {}
            }
        }
    }
    let (tool_use_message, tool_use_block, tool_use_role, tool_use) =
        tool_use_at.ok_or_else(|| format!("missing paired tool_use: {body}"))?;
    if tool_use_role != "assistant" {
        return Err(format!("tool_use must be in an assistant message: {body}"));
    }
    if tool_use["id"] != REASONING_LOOKUP_CALL_ID
        || tool_use["name"] != REASONING_LOOKUP_TOOL
        || tool_use["input"] != json!({"query":"p0 reasoning","limit":3})
    {
        return Err(format!("tool_use identity or input changed: {body}"));
    }
    if thinking_blocks.len() > 1 {
        return Err(format!(
            "reasoning replay must contain at most one thinking block: {body}"
        ));
    }
    if thinking_blocks
        .iter()
        .any(|(message_index, block_index, _)| {
            *message_index != tool_use_message || *block_index >= tool_use_block
        })
    {
        return Err(format!(
            "thinking must precede tool_use in the same assistant message: {body}"
        ));
    }
    let assistant_content = messages[tool_use_message]["content"]
        .as_array()
        .ok_or_else(|| format!("missing assistant content: {body}"))?;
    let assistant_text_positions = assistant_content
        .iter()
        .enumerate()
        .filter(|(_, block)| {
            block["type"] == "text" && block["text"] == REASONING_LOOKUP_ASSISTANT_TEXT
        })
        .map(|(block_index, _)| block_index)
        .collect::<Vec<_>>();
    if assistant_text_positions.len() != 1 {
        return Err(format!(
            "assistant text must appear exactly once in the tool-use message: {body}"
        ));
    }
    if assistant_text_positions[0] >= tool_use_block {
        return Err(format!(
            "assistant text must precede the paired tool_use: {body}"
        ));
    }

    let (tool_result_message, tool_result_block, tool_result_role, tool_result) =
        tool_result_at.ok_or_else(|| format!("missing paired tool_result: {body}"))?;
    if tool_result_role != "user" {
        return Err(format!("tool_result must be in a user message: {body}"));
    }
    if tool_result_message != tool_use_message + 1 {
        return Err(format!(
            "tool_result must immediately follow its tool_use: {body}"
        ));
    }
    if tool_result_block != 0 {
        return Err(format!(
            "tool_result must start its user message content: {body}"
        ));
    }
    if tool_result["tool_use_id"] != REASONING_LOOKUP_CALL_ID
        || tool_result["content"] != "42"
        || tool_result
            .get("is_error")
            .is_some_and(|value| value != &Value::Bool(false))
    {
        return Err(format!(
            "tool_result identity, content, or success status changed: {body}"
        ));
    }
    Ok(())
}

#[test]
fn validate_reasoning_lookup_followup_rejects_invalid_tool_order_and_roles() {
    let tool_use = json!({"type":"tool_use","id":REASONING_LOOKUP_CALL_ID,"name":REASONING_LOOKUP_TOOL,"input":{"query":"p0 reasoning","limit":3}});
    let tool_result =
        json!({"type":"tool_result","tool_use_id":REASONING_LOOKUP_CALL_ID,"content":"42"});
    let valid = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"assistant","content":[{"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},tool_use.clone()]},
        {"role":"user","content":[tool_result.clone()]}
    ],"tools":reasoning_lookup_expected_tools()});
    assert!(validate_reasoning_lookup_followup(&valid).is_ok());

    let reversed = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"user","content":[tool_result.clone()]},
        {"role":"assistant","content":[{"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},tool_use.clone()]}
    ],"tools":reasoning_lookup_expected_tools()});
    assert!(validate_reasoning_lookup_followup(&reversed)
        .unwrap_err()
        .contains("must immediately follow"));

    let wrong_roles = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"user","content":[tool_use.clone()]},
        {"role":"assistant","content":[tool_result.clone()]}
    ],"tools":reasoning_lookup_expected_tools()});
    assert!(validate_reasoning_lookup_followup(&wrong_roles)
        .unwrap_err()
        .contains("assistant message"));

    let intervening_message = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"assistant","content":[{"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},tool_use.clone()]},
        {"role":"user","content":[{"type":"text","text":"intervening"}]},
        {"role":"user","content":[tool_result.clone()]}
    ],"tools":reasoning_lookup_expected_tools()});
    assert!(validate_reasoning_lookup_followup(&intervening_message)
        .unwrap_err()
        .contains("must immediately follow"));

    let text_before_result = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"assistant","content":[{"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},tool_use.clone()]},
        {"role":"user","content":[{"type":"text","text":"before result"},tool_result.clone()]}
    ],"tools":reasoning_lookup_expected_tools()});
    assert!(validate_reasoning_lookup_followup(&text_before_result)
        .unwrap_err()
        .contains("must start its user message content"));

    let missing_declaration = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"assistant","content":[tool_use.clone()]},
        {"role":"user","content":[tool_result.clone()]}
    ]});
    assert!(validate_reasoning_lookup_followup(&missing_declaration)
        .unwrap_err()
        .contains("tool declarations"));

    let malformed_hosted_envelope = json!({"messages":[
        {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
        {"role":"assistant","content":[{"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},tool_use]},
        {"role":"user","content":[tool_result]}
    ],"tools":[
        {"type":"web_search_20250305","name":"web_search","input_schema":{}},
        reasoning_lookup_tool_declaration()
    ]});
    assert!(
        validate_reasoning_lookup_followup(&malformed_hosted_envelope)
            .unwrap_err()
            .contains("expected exact lookup declaration")
    );
}

#[tokio::test]
async fn controlled_reasoning_lookup_fixture_rejects_invalid_followup() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup().await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let first = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(
            &json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[
                {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]}
            ]}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);

    let invalid = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"messages":[
            {"role":"assistant","content":[{
                "type":"tool_use",
                "id":REASONING_LOOKUP_CALL_ID,
                "name":REASONING_LOOKUP_TOOL,
                "input":{"query":"p0 reasoning","limit":3}
            }]},
            {"role":"user","content":[
                {"type":"text","text":"misplaced result"},
                {"type":"tool_result","tool_use_id":REASONING_LOOKUP_CALL_ID,"content":"42"}
            ]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let missing_declaration = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
            {"role":"assistant","content":[{
                "type":"tool_use",
                "id":REASONING_LOOKUP_CALL_ID,
                "name":REASONING_LOOKUP_TOOL,
                "input":{"query":"p0 reasoning","limit":3}
            }]},
            {"role":"user","content":[{
                "type":"tool_result",
                "tool_use_id":REASONING_LOOKUP_CALL_ID,
                "content":"42"
            }]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_declaration.status(), StatusCode::BAD_REQUEST);

    let misplaced_thinking = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
            {"role":"assistant","content":[{
                "type":"tool_use",
                "id":REASONING_LOOKUP_CALL_ID,
                "name":REASONING_LOOKUP_TOOL,
                "input":{"query":"p0 reasoning","limit":3}
            }]},
            {"role":"user","content":[
                {"type":"tool_result","tool_use_id":REASONING_LOOKUP_CALL_ID,"content":"42"},
                {"type":"thinking","thinking":"plan the bounded lookup","cache_control":{"type":"ephemeral"}}
            ]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(misplaced_thinking.status(), StatusCode::BAD_REQUEST);

    let extra_thinking = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
            {"role":"assistant","content":[
                {"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},
                {"type":"thinking","thinking":"plan the bounded lookup","cache_control":{"type":"ephemeral"}},
                {"type":"thinking","thinking":""},
                {"type":"tool_use","id":REASONING_LOOKUP_CALL_ID,"name":REASONING_LOOKUP_TOOL,"input":{"query":"p0 reasoning","limit":3}}
            ]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":REASONING_LOOKUP_CALL_ID,"content":"42"}]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(extra_thinking.status(), StatusCode::BAD_REQUEST);

    let missing_assistant_text = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
            {"role":"assistant","content":[
                {"type":"thinking","thinking":"plan the bounded lookup","cache_control":{"type":"ephemeral"}},
                {"type":"tool_use","id":REASONING_LOOKUP_CALL_ID,"name":REASONING_LOOKUP_TOOL,"input":{"query":"p0 reasoning","limit":3}}
            ]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":REASONING_LOOKUP_CALL_ID,"content":"42"}]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_assistant_text.status(), StatusCode::BAD_REQUEST);

    let failed_tool_result = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]},
            {"role":"assistant","content":[
                {"type":"text","text":REASONING_LOOKUP_ASSISTANT_TEXT},
                {"type":"tool_use","id":REASONING_LOOKUP_CALL_ID,"name":REASONING_LOOKUP_TOOL,"input":{"query":"p0 reasoning","limit":3}}
            ]},
            {"role":"user","content":[{
                "type":"tool_result",
                "tool_use_id":REASONING_LOOKUP_CALL_ID,
                "content":"42",
                "is_error":true
            }]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(failed_tool_result.status(), StatusCode::BAD_REQUEST);
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn controlled_reasoning_lookup_fixture_rejects_invalid_opening_declaration() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup().await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let invalid = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":[{
            "name":REASONING_LOOKUP_TOOL,
            "input_schema":{
                "type":"object",
                "properties":{
                    "query":{"type":"string"},
                    "limit":{"type":"string"}
                },
                "required":["query"]
            }
        }],"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let invalid_body = invalid.text().await.unwrap();
    assert!(
        invalid_body.contains("expected exact lookup declaration"),
        "expected declaration rejection at request_index=0: {invalid_body}"
    );
    shutdown.send(()).unwrap();

    let (fresh_url, _fresh_captures, fresh_shutdown) =
        start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup().await;
    let malformed_hosted = client
        .post(format!("{fresh_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":[
            {"type":"web_search_20250305","name":"web_search","input_schema":{}},
            reasoning_lookup_tool_declaration()
        ],"messages":[
            {"role":"user","content":[{"type":"text","text":REASONING_LOOKUP_CONTROL}]}
        ]}))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed_hosted.status(), StatusCode::BAD_REQUEST);
    let malformed_hosted_body = malformed_hosted.text().await.unwrap();
    assert!(
        malformed_hosted_body.contains("expected exact lookup declaration"),
        "expected rejection of an extra undeclared tool at request_index=0: {malformed_hosted_body}"
    );
    fresh_shutdown.send(()).unwrap();
}

#[tokio::test]
async fn controlled_reasoning_lookup_fixture_rejects_missing_opening_message() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup().await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let invalid = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(&json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn controlled_reasoning_lookup_fixture_rejects_invalid_opening_block_type() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, _captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup().await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let invalid = client
        .post(format!("{provider_base_url}/messages"))
        .header("x-api-key", "reasoning-controlled-key")
        .json(
            &json!({"stream":true,"tools":reasoning_lookup_expected_tools(),"messages":[
                {"role":"user","content":[{"type":"image","text":REASONING_LOOKUP_CONTROL}]}
            ]}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let invalid_body = invalid.text().await.unwrap();
    assert!(
        invalid_body.contains("opening message must contain exactly one"),
        "expected opening block shape rejection at request_index=0: {invalid_body}"
    );
    shutdown.send(()).unwrap();
}

// Controlled provider fixture: a reasoning block that omits its native
// `thinking` payload. This is a real malformed business response, not a
// provider HTTP error, so the proxy must keep it in the internal typed Error
// chain and must not project an error payload to the model client.
fn anthropic_sse_malformed_reasoning_fixture() -> Vec<u8> {
    anthropic_sse_bytes(vec![
        json!({"type":"message_start","message":{"id":"msg_p0_bad","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":9}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","text":"alias without native payload"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
        json!({"type":"message_stop"}),
    ])
}

fn anthropic_sse_empty_signed_reasoning_fixture() -> Vec<u8> {
    anthropic_sse_bytes(vec![
        json!({"type":"message_start","message":{"id":"msg_empty_signed","type":"message","role":"assistant","model":"wire-test","content":[],"usage":{"input_tokens":9}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-empty-thinking"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"Visible answer"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}}),
        json!({"type":"message_stop"}),
    ])
}

fn anthropic_json_empty_signed_reasoning_fixture() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "id":"msg_empty_signed",
        "type":"message",
        "role":"assistant",
        "model":"wire-test",
        "content":[
            {"type":"thinking","thinking":"","signature":"sig-empty-thinking"},
            {"type":"text","text":"Visible answer"}
        ],
        "stop_reason":"end_turn",
        "stop_sequence":null,
        "usage":{"input_tokens":9,"output_tokens":4}
    }))
    .unwrap()
}

async fn controlled_anthropic_reasoning_upstream(
    State(state): State<Arc<ControlledAnthropicReasoningState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    let request_index = state
        .request_count
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let provider_stream = body["stream"].as_bool().unwrap_or(false);
    assert_eq!(
        header_text(&headers, "x-api-key").as_deref(),
        Some("reasoning-controlled-key")
    );
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();
    let control = |needle: &str| {
        body["messages"].as_array().is_some_and(|messages| {
            messages.iter().any(|message| {
                message["content"]
                    .as_array()
                    .is_some_and(|content| content.iter().any(|block| block["text"] == needle))
            })
        })
    };
    if control("Anthropic Chat tool identity") {
        return Json(json!({
            "id":"msg_anthropic_chat_tool","type":"message","role":"assistant","model":"wire-test",
            "content":[{"type":"tool_use","id":REASONING_LOOKUP_CALL_ID,
                "name":REASONING_LOOKUP_TOOL,"input":{"query":"p0 reasoning","limit":3}}],
            "stop_reason":"tool_use","stop_sequence":null,
            "usage":{"input_tokens":5,"output_tokens":4}
        }))
        .into_response();
    }
    let followup = body["messages"].as_array().is_some_and(|messages| {
        messages.iter().any(|message| {
            message["content"]
                .as_array()
                .is_some_and(|content| content.iter().any(|block| block["type"] == "tool_result"))
        })
    });
    let redacted_reasoning_association = control("redacted-reasoning-association");
    let mixed_reasoning_order = control("mixed-reasoning-order");
    let empty_signed_reasoning = control("empty-signed-reasoning-control");
    let null_empty_ciphertext_reasoning = control(REASONING_LOOKUP_CONTROL);
    let bytes = if state.strict_reasoning_lookup_followup {
        if request_index == 0 {
            if let Err(error) = validate_reasoning_lookup_opening_message(&body) {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from(error))
                    .unwrap();
            }
            if let Err(error) = validate_reasoning_lookup_tool_declaration(&body) {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from(error))
                    .unwrap();
            }
            anthropic_sse_reasoning_tool_call_fixture()
        } else {
            if let Err(error) = validate_reasoning_lookup_followup(&body) {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from(error))
                    .unwrap();
            }
            anthropic_sse_final_fixture()
        }
    } else if null_empty_ciphertext_reasoning {
        anthropic_sse_reasoning_tool_call_fixture()
    } else if empty_signed_reasoning && provider_stream {
        anthropic_sse_empty_signed_reasoning_fixture()
    } else if empty_signed_reasoning {
        anthropic_json_empty_signed_reasoning_fixture()
    } else if control("malformed-reasoning-control") {
        anthropic_sse_malformed_reasoning_fixture()
    } else if followup {
        anthropic_sse_final_fixture()
    } else if mixed_reasoning_order {
        anthropic_sse_mixed_reasoning_tool_call_fixture()
    } else if redacted_reasoning_association {
        anthropic_sse_redacted_reasoning_tool_call_fixture()
    } else {
        anthropic_sse_reasoning_tool_call_fixture()
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(
            "content-type",
            if empty_signed_reasoning && !provider_stream {
                "application/json"
            } else {
                "text/event-stream"
            },
        )
        .body(Body::from(bytes))
        .unwrap()
}

async fn start_controlled_anthropic_reasoning_upstream_with_mode(
    strict_reasoning_lookup_followup: bool,
) -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route(
            "/v1/messages",
            post(controlled_anthropic_reasoning_upstream),
        )
        .with_state(Arc::new(ControlledAnthropicReasoningState {
            captures: captures_tx,
            request_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            strict_reasoning_lookup_followup,
        }));
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (
        format!("http://{address}/v1"),
        captures_rx,
        shutdown_tx,
        task,
    )
}

async fn start_controlled_anthropic_reasoning_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let (url, captures, shutdown, _) =
        start_controlled_anthropic_reasoning_upstream_with_mode(false).await;
    (url, captures, shutdown)
}

async fn start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let (url, captures, shutdown, _) =
        start_controlled_anthropic_reasoning_upstream_with_mode(true).await;
    (url, captures, shutdown)
}

fn reasoning_client_completed_response(body: &str) -> Value {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .find(|event| event["type"] == "response.completed")
        .unwrap_or_else(|| panic!("missing successful Responses terminal: {body}"))["response"]
        .clone()
}

#[tokio::test]
async fn responses_client_anthropic_reasoning_cache_control_survives_two_turn_tool_roundtrip() {
    let _test_guard = TEST_LOCK.lock().await;
    let prior_key = std::env::var_os("V3_P6_TEST_KEY");
    let prior_cooldown_path = std::env::var_os("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE");
    let env = TargetOriginEnvGuard::new(Some("reasoning-controlled-key"), None);
    let (provider_base_url, mut captures, shutdown, mut upstream) =
        start_controlled_anthropic_reasoning_upstream_with_mode(false).await;
    let mut handle = None;
    let outcome = std::panic::AssertUnwindSafe(async {
        let mut manifest = responses_relay_provider_protocol_manifest(
            free_port(),
            free_port(),
            provider_base_url.trim_end_matches("/v1"),
            "anthropic",
            None,
        );
        for server in manifest.servers.values_mut() {
            server.endpoints.push("openai_chat".to_string());
        }
        handle = Some(spawn_v3_server_aggregate(manifest).await.unwrap());
        let base = format!("http://{}", handle.as_ref().unwrap().listeners[0].addr);
        assert_anthropic_roundtrip_at_public_entries(&base, &mut captures).await;
    })
    .catch_unwind()
    .await;
    let addresses = if let Some(handle) = handle {
        let addresses = handle
            .listeners
            .iter()
            .map(|listener| listener.addr)
            .collect::<Vec<_>>();
        handle.shutdown().await;
        addresses
    } else {
        Vec::new()
    };
    let _ = shutdown.send(());
    match timeout(Duration::from_secs(5), &mut upstream).await {
        Ok(joined) => joined.unwrap(),
        Err(error) => {
            upstream.abort();
            let _ = upstream.await;
            panic!("Anthropic upstream shutdown timed out: {error}");
        }
    }
    drop(env);
    assert_eq!(std::env::var_os("V3_P6_TEST_KEY"), prior_key);
    assert_eq!(
        std::env::var_os("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE"),
        prior_cooldown_path
    );
    timeout(Duration::from_secs(5), async {
        for address in addresses {
            loop {
                if tokio::net::TcpListener::bind(address).await.is_ok() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }
    })
    .await
    .expect("owned RouteCodex listeners must release their addresses");
    if let Err(failure) = outcome {
        eprintln!("fixture cleanup after failure: Server addresses released, Provider task joined, environment restored");
        std::panic::resume_unwind(failure);
    }
}

async fn assert_anthropic_roundtrip_at_public_entries(
    base: &str,
    captures: &mut mpsc::UnboundedReceiver<ProviderCapture>,
) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let declared_tool = "mcp__codex_apps__codex_security_cloud__lookup";
    let tools = json!([{"type":"function","name":declared_tool,"parameters":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}}]);

    // Turn 1: the provider answers with reasoning (carrying `cache_control`)
    // and a native tool call.
    let first = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model":"client-test","input":REASONING_LOOKUP_CONTROL,"stream":true,"tools":tools}))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = reasoning_client_completed_response(&first.text().await.unwrap());
    let output = first_body["output"].as_array().expect("output array");
    let reasoning = output
        .iter()
        .find(|item| item["type"] == "reasoning")
        .unwrap_or_else(|| panic!("missing reasoning item: {first_body}"));
    assert_eq!(
        reasoning["summary"][0]["text"], "plan the lookup",
        "{first_body}"
    );
    assert_eq!(
        reasoning["routecodex_chat_extension"]["anthropic_reasoning"]["cache_control"],
        json!({"type":"ephemeral"}),
        "a representable provider reasoning extension must survive projection: {first_body}"
    );
    let assistant_text = output
        .iter()
        .find(|item| item["type"] == "message")
        .unwrap_or_else(|| panic!("missing assistant message item: {first_body}"));
    assert_eq!(
        assistant_text["content"][0]["text"], "Let me check the lookup.",
        "provider text must project ahead of the reasoning item: {first_body}"
    );
    let call = output
        .iter()
        .find(|item| item["type"] == "function_call")
        .unwrap_or_else(|| panic!("missing function_call item: {first_body}"));
    assert_eq!(call["name"], declared_tool, "{first_body}");
    assert!(
        call.get("namespace").is_none(),
        "a flat declared tool name must remain flat without a namespace declaration: {first_body}"
    );
    let call_id = call["call_id"].as_str().expect("call_id").to_string();
    assert_eq!(call_id, "toolu_p0_reasoning");
    let arguments: Value =
        serde_json::from_str(call["arguments"].as_str().expect("arguments")).unwrap();
    assert_eq!(
        arguments,
        json!({"query":"p0 reasoning","limit":3}),
        "{first_body}"
    );

    let first_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_capture.body["model"], "wire-test");
    assert_eq!(first_capture.body["stream"], true);
    assert!(
        first_capture.body["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == declared_tool)),
        "declared tool name must reach the provider wire: {}",
        first_capture.body
    );

    // Execute the controlled lookup using the parameters returned to the client.
    let limit = arguments["limit"].as_u64().unwrap();
    let tool_output = ["lookup", "result", "42"]
        .into_iter()
        .take(limit as usize)
        .next_back()
        .unwrap();
    assert_eq!(tool_output, "42");

    // Turn 2: paired follow-up carrying the executed output.
    let second = client
        .post(format!("{base}/v1/responses"))
        .json(
            &json!({"model":"client-test","stream":true,"tools":tools,"input":[
                {"role":"user","content":"look up p0 reasoning"},
                assistant_text.clone(),
                reasoning.clone(),
                call.clone(),
                {"type":"function_call_output","call_id":call_id,"output":tool_output}
            ]}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    let second_body = reasoning_client_completed_response(&second.text().await.unwrap());
    assert_eq!(second_body["status"], "completed", "{second_body}");
    let final_text = second_body["output"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|item| {
            item["content"]
                .as_array()
                .and_then(|content| content.iter().find_map(|part| part["text"].as_str()))
        })
        .unwrap_or_else(|| panic!("missing final text: {second_body}"));
    assert_eq!(final_text, "lookup complete: 42", "{second_body}");

    let second_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    let history_call = second_capture.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|message| {
            message["content"]
                .as_array()
                .and_then(|content| content.iter().find(|block| block["type"] == "tool_use"))
        })
        .expect("the provider must receive the paired tool call history");
    assert_eq!(history_call["name"], declared_tool);
    assert_eq!(history_call["id"], call_id);
    assert_eq!(history_call["input"], arguments);
    let history_reasoning = second_capture.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|message| {
            message["content"].as_array().and_then(|content| {
                content.iter().find(|block| {
                    block["type"] == "thinking" && block["thinking"] == "plan the lookup"
                })
            })
        })
        .unwrap_or_else(|| {
            panic!(
                "missing replayed thinking block on provider wire: {}",
                second_capture.body
            )
        });
    assert_eq!(
        history_reasoning["cache_control"],
        json!({"type":"ephemeral"}),
        "reasoning extensions must survive the client replay round trip: {}",
        second_capture.body
    );
    validate_reasoning_lookup_pair(&second_capture.body).unwrap();

    let chat = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({
            "model":"client-test","stream":false,
            "messages":[{"role":"user","content":"Anthropic Chat tool identity"}],
            "tools":[{"type":"function","function":{
                "name":declared_tool,
                "parameters":tools[0]["parameters"]
            }}]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let call = &chat["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["id"], REASONING_LOOKUP_CALL_ID, "{chat}");
    assert_eq!(call["function"]["name"], declared_tool);
    assert_eq!(
        serde_json::from_str::<Value>(call["function"]["arguments"].as_str().unwrap()).unwrap(),
        arguments
    );
    assert!(
        call.get("call_id").is_none() && call.get("tool_call_id").is_none(),
        "{call}"
    );
    let chat_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chat_capture.body["model"], "wire-test");
    assert!(
        captures.try_recv().is_err(),
        "three public requests must send once each"
    );
}

#[tokio::test]
async fn responses_client_anthropic_null_or_empty_encrypted_content_preserves_representable_reasoning_extensions(
) {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "reasoning-controlled-key");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream_with_reasoning_lookup_followup().await;
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    manifest
        .providers
        .get_mut("test")
        .unwrap()
        .models
        .get_mut("test")
        .unwrap()
        .capabilities
        .push("web_search".to_string());
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let declared_tool = "mcp__codex_apps__codex_security_cloud__lookup";
    let tools = json!([
        {"type":"web_search_preview_2025_03_11"},
        {"type":"function","name":declared_tool,"parameters":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}}
    ]);

    let first = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model":"client-test","input":REASONING_LOOKUP_CONTROL,"stream":true,"tools":tools,"tool_choice":{"type":"web_search_preview_2025_03_11"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = reasoning_client_completed_response(&first.text().await.unwrap());
    let output = first_body["output"].as_array().expect("output array");
    let emitted_types: Vec<&str> = output
        .iter()
        .filter_map(|item| item["type"].as_str())
        .collect();
    assert_eq!(
        emitted_types,
        vec!["message", "reasoning", "function_call"],
        "Turn-1 Responses output must keep text -> reasoning -> tool_call order: {first_body}"
    );
    let turn1_reasoning = output
        .iter()
        .find(|item| item["type"] == "reasoning")
        .expect("turn 1 reasoning item")
        .clone();
    assert!(
        turn1_reasoning.get("encrypted_content").is_none(),
        "provider-emitted unsigned thinking omits encrypted_content on Responses output: {turn1_reasoning}"
    );
    let assistant_text = output
        .iter()
        .find(|item| item["type"] == "message")
        .expect("assistant message")
        .clone();
    let call = output
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("function_call")
        .clone();
    assert_eq!(call["name"], declared_tool, "{first_body}");
    let call_id = call["call_id"].as_str().expect("call_id").to_string();
    assert_eq!(call_id, REASONING_LOOKUP_CALL_ID);
    let tool_output = execute_reasoning_lookup_tool(&call);
    assert_eq!(tool_output, "42");
    let first_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        first_capture.body["tools"],
        json!(reasoning_lookup_expected_tools()),
        "the declared lookup tool must reach the first attempt without a synthesized server tool: {}",
        first_capture.body
    );
    assert!(first_capture.body.get("tool_choice").is_none());

    // Replay the exact Turn-1 provider-emitted items in their returned order.
    let mut emitted_replay_input = vec![json!({"role":"user","content":REASONING_LOOKUP_CONTROL})];
    emitted_replay_input.extend(output.iter().cloned());
    emitted_replay_input
        .push(json!({"type":"function_call_output","call_id":call_id,"output":tool_output}));
    let emitted_replay = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model":"client-test","stream":true,"tools":tools,"input":emitted_replay_input}))
        .send()
        .await
        .unwrap();
    assert_eq!(emitted_replay.status(), StatusCode::OK);
    let emitted_replay_body =
        reasoning_client_completed_response(&emitted_replay.text().await.unwrap());
    assert_eq!(emitted_replay_body["status"], "completed");
    let emitted_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        emitted_capture.body["tools"],
        json!(reasoning_lookup_expected_tools()),
        "emitted-turn1-replay: the exact lookup declaration must survive: {}",
        emitted_capture.body
    );
    let emitted_assistant_content = emitted_capture.body["messages"][1]["content"]
        .as_array()
        .expect("emitted-turn1-replay: assistant message content");
    let emitted_thinking = emitted_assistant_content
        .iter()
        .find(|block| block["type"] == "thinking" && block["thinking"] == "plan the lookup")
        .expect("emitted-turn1-replay: provider-emitted reasoning must survive on wire");
    assert_eq!(
        emitted_thinking["cache_control"],
        json!({"type":"ephemeral"})
    );
    assert!(emitted_thinking.get("signature").is_none());
    assert!(captures.try_recv().is_err());

    let mut reasoning_variants = vec![
        (
            "plain-key-null".to_string(),
            json!({"type":"reasoning","summary":[],"encrypted_content":null}),
            false,
        ),
        (
            "plain-key-absent".to_string(),
            json!({"type":"reasoning","summary":[]}),
            false,
        ),
    ];
    for (summary_label, summary) in [
        (
            "plaintext",
            json!([{"type":"summary_text","text":"plan the bounded lookup"}]),
        ),
        ("empty", json!([])),
    ] {
        for (cipher_label, encrypted_content) in [
            ("key-null", Some(Value::Null)),
            ("key-empty", Some(Value::String(String::new()))),
            ("key-absent", None),
        ] {
            let label = format!("{summary_label}-{cipher_label}");
            let mut reasoning = json!({
                "type":"reasoning",
                "summary":summary,
                "routecodex_chat_extension":{
                    "anthropic_reasoning":{
                        "type":"redacted_thinking",
                        "signature":"",
                        "data":"stale-extension-data",
                        "cache_control":{"type":"ephemeral"}
                    }
                }
            });
            if let Some(value) = encrypted_content {
                reasoning["encrypted_content"] = value;
            }
            reasoning_variants.push((label, reasoning, summary_label == "plaintext"));
        }
    }

    for (label, reasoning, expects_thinking) in reasoning_variants {
        let second = client
            .post(format!("{base}/v1/responses"))
            .json(
                &json!({"model":"client-test","stream":true,"tools":tools,"input":[
                    {"role":"user","content":REASONING_LOOKUP_CONTROL},
                    reasoning,
                    assistant_text.clone(),
                    call.clone(),
                    {"type":"function_call_output","call_id":call_id,"output":tool_output}
                ]}),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::OK, "{label}");
        let second_body = reasoning_client_completed_response(&second.text().await.unwrap());
        assert_eq!(second_body["status"], "completed", "{label}: {second_body}");
        let final_text = second_body["output"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|item| {
                item["content"]
                    .as_array()
                    .and_then(|content| content.iter().find_map(|part| part["text"].as_str()))
            })
            .unwrap_or_else(|| panic!("{label}: missing final text: {second_body}"));
        assert_eq!(final_text, "lookup complete: 42", "{label}: {second_body}");

        let capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            capture.body["tools"],
            json!(reasoning_lookup_expected_tools()),
            "{label}: the exact lookup declaration must survive followup: {}",
            capture.body
        );
        let history = capture.body["messages"]
            .as_array()
            .unwrap_or_else(|| panic!("{label}: missing provider messages: {}", capture.body));
        let blocks = history
            .iter()
            .flat_map(|message| message["content"].as_array().into_iter().flatten());
        let blocks = blocks.collect::<Vec<_>>();
        assert!(
                !blocks
                    .iter()
                    .any(|block| block["type"] == "redacted_thinking"),
                "{label}: data-less ciphertext must not become a redacted_thinking block on provider wire: {}",
                capture.body
            );
        let replayed_reasoning = blocks.iter().find(|block| {
            block["type"] == "thinking" && block["thinking"] == "plan the bounded lookup"
        });
        if expects_thinking {
            assert_eq!(
                blocks
                    .iter()
                    .filter(|block| block["type"] == "thinking")
                    .count(),
                1,
                "{label}: exactly one representable thinking block must survive: {}",
                capture.body
            );
            let replayed_reasoning = replayed_reasoning.unwrap_or_else(|| {
                panic!(
                    "{label}: representable reasoning must survive without ciphertext: {}",
                    capture.body
                )
            });
            assert_eq!(
                replayed_reasoning["cache_control"],
                json!({"type":"ephemeral"}),
                "{label}: cache_control must survive alongside plaintext reasoning: {}",
                capture.body
            );
            assert!(
                replayed_reasoning.get("signature").is_none(),
                "{label}: empty or null ciphertext must not emit an empty signature field: {}",
                capture.body
            );
            assert!(
                replayed_reasoning.get("data").is_none(),
                "{label}: extension replay must not inject data onto a thinking block: {}",
                capture.body
            );
        } else {
            assert!(
                !blocks.iter().any(|block| block["type"] == "thinking"),
                "{label}: data-less reasoning must not fabricate a thinking block: {}",
                capture.body
            );
        }
        let tool_use = blocks
            .iter()
            .find(|block| block["type"] == "tool_use")
            .unwrap_or_else(|| {
                panic!(
                    "{label}: paired tool call must reach provider wire: {}",
                    capture.body
                )
            });
        assert_eq!(tool_use["name"], declared_tool, "{label}: {}", capture.body);
        assert_eq!(tool_use["id"], call_id, "{label}: {}", capture.body);
        assert_eq!(
            tool_use["input"],
            json!({"query":"p0 reasoning","limit":3}),
            "{label}: {}",
            capture.body
        );
        let tool_result = blocks
            .iter()
            .find(|block| block["type"] == "tool_result")
            .unwrap_or_else(|| {
                panic!(
                    "{label}: paired tool result must reach provider wire: {}",
                    capture.body
                )
            });
        assert_eq!(
            tool_result["tool_use_id"], call_id,
            "{label}: {}",
            capture.body
        );
        assert_eq!(tool_result["content"], "42", "{label}: {}", capture.body);
        assert!(
            tool_result
                .get("is_error")
                .is_none_or(|value| value == &Value::Bool(false)),
            "{label}: successful tool result must not be projected as an error: {}",
            capture.body
        );
        assert!(
            captures.try_recv().is_err(),
            "{label}: the selected provider must accept the first attempt without fallback"
        );
    }

    // Client-supplied Responses `thinking` with explicit empty `encrypted_content: ""`
    // (separate from Responses output policy in `wire.rs` which retains only non-empty
    // cipher strings; native `/v1/messages` empty signature round-trip is covered by
    // `anthropic_empty_signature_tool_followup_reaches_first_provider_attempt`)
    // must keep its explicit empty `signature` key on the first Anthropic attempt.
    let native_empty_sig_second = client
        .post(format!("{base}/v1/responses"))
        .json(
            &json!({"model":"client-test","stream":true,"tools":tools,"input":[
                {"role":"user","content":REASONING_LOOKUP_CONTROL},
                {
                    "type":"reasoning",
                    "summary":[{"type":"summary_text","text":"plan the bounded lookup"}],
                    "encrypted_content":"",
                    "routecodex_chat_extension":{
                        "anthropic_reasoning":{
                            "type":"thinking",
                            "cache_control":{"type":"ephemeral"}
                        }
                    }
                },
                assistant_text,
                call,
                {"type":"function_call_output","call_id":call_id,"output":tool_output}
            ]}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(native_empty_sig_second.status(), StatusCode::OK);
    let native_empty_sig_body =
        reasoning_client_completed_response(&native_empty_sig_second.text().await.unwrap());
    assert_eq!(native_empty_sig_body["status"], "completed");
    let native_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        native_capture.body["tools"],
        json!(reasoning_lookup_expected_tools()),
        "native-thinking-key-empty: the exact lookup declaration must survive: {}",
        native_capture.body
    );
    let native_thinking_block = native_capture.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().into_iter().flatten())
        .find(|block| block["type"] == "thinking" && block["thinking"] == "plan the bounded lookup")
        .expect("native thinking block must survive on provider wire");
    assert_eq!(
        native_thinking_block
            .get("signature")
            .and_then(Value::as_str),
        Some(""),
        "native thinking with encrypted_content=\"\" must preserve explicit empty signature: {}",
        native_capture.body
    );
    assert!(captures.try_recv().is_err());

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_client_anthropic_redacted_reasoning_association_survives_two_turn_tool_roundtrip(
) {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "reasoning-controlled-key");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream().await;
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let declared_tool = "mcp__codex_apps__codex_security_cloud__lookup";
    let tools = json!([{"type":"function","name":declared_tool,"parameters":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}}]);

    let first = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model":"client-test","input":"redacted-reasoning-association","stream":true,"tools":tools}))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = reasoning_client_completed_response(&first.text().await.unwrap());
    let output = first_body["output"].as_array().expect("output array");
    let plaintext_reasoning = output
        .iter()
        .find(|item| {
            item["type"] == "reasoning"
                && item["routecodex_chat_extension"]["anthropic_reasoning"]["x-p0-marker"]
                    == "plaintext"
        })
        .unwrap_or_else(|| panic!("missing plaintext reasoning item: {first_body}"))
        .clone();
    let redacted_reasoning = output
        .iter()
        .find(|item| {
            item["type"] == "reasoning"
                && item["routecodex_chat_extension"]["anthropic_reasoning"]["type"]
                    == "redacted_thinking"
        })
        .unwrap_or_else(|| panic!("missing redacted reasoning item: {first_body}"))
        .clone();
    assert_eq!(
        redacted_reasoning["encrypted_content"],
        "native-redacted-data"
    );
    assert_eq!(
        redacted_reasoning["routecodex_chat_extension"]["anthropic_reasoning"]["cache_control"],
        json!({"type":"ephemeral"}),
        "{first_body}"
    );
    assert_eq!(
        redacted_reasoning["routecodex_chat_extension"]["anthropic_reasoning"]["x-p0-opaque"],
        json!({"b":2}),
        "{first_body}"
    );
    let call = output
        .iter()
        .find(|item| item["type"] == "function_call")
        .unwrap_or_else(|| panic!("missing function_call item: {first_body}"))
        .clone();
    let call_id = call["call_id"].as_str().expect("call_id").to_string();
    assert_eq!(call_id, "toolu_p0_redacted");

    let first_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        first_capture.body["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == declared_tool)),
        "declared tool name must reach the provider wire: {}",
        first_capture.body
    );

    let execution = std::process::Command::new("node")
        .args([
            "-e",
            "const c=JSON.parse(process.argv[1]);const p=JSON.parse(c.arguments);if(p.query!=='p0 reasoning'||p.limit!==3)throw Error('unexpected params');process.stdout.write(String(7*6));",
            &call.to_string(),
        ])
        .output()
        .unwrap();
    assert!(execution.status.success());
    let tool_output = String::from_utf8(execution.stdout).unwrap();
    assert_eq!(tool_output, "42");

    let second = client
        .post(format!("{base}/v1/responses"))
        .json(
            &json!({"model":"client-test","stream":true,"tools":tools,"input":[
                {"role":"user","content":"redacted-reasoning-association"},
                plaintext_reasoning,
                redacted_reasoning,
                call,
                {"type":"function_call_output","call_id":call_id,"output":tool_output}
            ]}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    let second_body = reasoning_client_completed_response(&second.text().await.unwrap());
    assert_eq!(second_body["status"], "completed", "{second_body}");

    let second_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    let assistant_content = second_capture.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|message| {
            message["content"].as_array().filter(|content| {
                content
                    .iter()
                    .any(|block| block["type"] == "tool_use" && block["id"] == call_id)
            })
        })
        .expect("the provider must receive the paired tool call history");
    let replayed_plaintext = assistant_content
        .iter()
        .find(|block| block["type"] == "thinking" && block["x-p0-marker"] == "plaintext")
        .unwrap_or_else(|| {
            panic!(
                "plaintext reasoning block lost its association: {}",
                second_capture.body
            )
        });
    assert_eq!(replayed_plaintext["thinking"], "plan the lookup");
    assert_eq!(
        replayed_plaintext["cache_control"],
        json!({"type":"ephemeral"})
    );
    assert_eq!(replayed_plaintext["x-p0-opaque"], json!({"a":1}));
    let replayed_redacted = assistant_content
        .iter()
        .find(|block| block["type"] == "redacted_thinking" && block["x-p0-marker"] == "redacted")
        .unwrap_or_else(|| {
            panic!(
                "redacted reasoning block lost its association: {}",
                second_capture.body
            )
        });
    assert_eq!(replayed_redacted["data"], "native-redacted-data");
    assert_eq!(
        replayed_redacted["cache_control"],
        json!({"type":"ephemeral"})
    );
    assert_eq!(replayed_redacted["x-p0-opaque"], json!({"b":2}));
    let tool_result = second_capture.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|message| {
            message["content"]
                .as_array()
                .and_then(|content| content.iter().find(|block| block["type"] == "tool_result"))
        })
        .unwrap_or_else(|| {
            panic!(
                "missing tool_result on provider wire: {}",
                second_capture.body
            )
        });
    assert_eq!(tool_result["tool_use_id"], call_id);
    assert!(
        tool_result["content"].to_string().contains("42"),
        "client tool output must reach the paired provider tool_result: {}",
        second_capture.body
    );

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_client_anthropic_mixed_reasoning_blocks_keep_both_orders_and_paired_tool_result()
{
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "reasoning-controlled-key");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream().await;
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let declared_tool = "mcp__codex_apps__codex_security_cloud__lookup";
    let tools = json!([{"type":"function","name":declared_tool,"parameters":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}}]);

    for order in ["plain-first", "extended-first"] {
        let first = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model":"client-test",
                "input":"mixed-reasoning-order",
                "stream":true,
                "tools":tools
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let first_body = reasoning_client_completed_response(&first.text().await.unwrap());
        let output = first_body["output"].as_array().expect("output array");
        let plain = output
            .iter()
            .find(|item| {
                item["type"] == "reasoning" && item["summary"][0]["text"] == "plain reasoning"
            })
            .unwrap_or_else(|| panic!("missing extension-free reasoning item: {first_body}"))
            .clone();
        assert!(
            plain.get("routecodex_chat_extension").is_none(),
            "the plain reasoning fixture must not carry a provider extension: {first_body}"
        );
        assert_eq!(plain["encrypted_content"], "plain-signature");
        let redacted = output
            .iter()
            .find(|item| {
                item["type"] == "reasoning"
                    && item["routecodex_chat_extension"]["anthropic_reasoning"]["type"]
                        == "redacted_thinking"
            })
            .unwrap_or_else(|| panic!("missing extension-bearing reasoning item: {first_body}"))
            .clone();
        assert_eq!(redacted["encrypted_content"], "redacted-encrypted");
        assert_eq!(
            redacted["routecodex_chat_extension"]["anthropic_reasoning"]["cache_control"],
            json!({"type":"ephemeral"}),
            "{first_body}"
        );
        let call = output
            .iter()
            .find(|item| item["type"] == "function_call")
            .unwrap_or_else(|| panic!("missing function_call item: {first_body}"))
            .clone();
        let call_id = call["call_id"].as_str().expect("call_id").to_string();
        assert_eq!(call_id, "toolu_p0_mixed");

        let first_capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_capture.body["model"], "wire-test");

        let execution = std::process::Command::new("node")
            .args([
                "-e",
                "const c=JSON.parse(process.argv[1]);const p=JSON.parse(c.arguments);if(p.query!=='p0 reasoning'||p.limit!==3)throw Error('unexpected params');process.stdout.write(String(7*6));",
                &call.to_string(),
            ])
            .output()
            .unwrap();
        assert!(execution.status.success());
        let tool_output = String::from_utf8(execution.stdout).unwrap();
        assert_eq!(tool_output, "42");

        let ordered_reasoning = if order == "plain-first" {
            json!([plain, redacted])
        } else {
            json!([redacted, plain])
        };
        let second = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model":"client-test",
                "stream":true,
                "tools":tools,
                "input":[
                    {"role":"user","content":"mixed-reasoning-order"},
                    {
                        "type":"message",
                        "role":"assistant",
                        "content":[{"type":"output_text","text":"I will look up the value."}],
                        "reasoning_content":"message-carried reasoning"
                    },
                    ordered_reasoning[0].clone(),
                    ordered_reasoning[1].clone(),
                    call,
                    {"type":"function_call_output","call_id":call_id,"output":tool_output}
                ]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::OK);
        let second_body = reasoning_client_completed_response(&second.text().await.unwrap());
        assert_eq!(second_body["status"], "completed", "{second_body}");

        let second_capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        let assistant_content = second_capture.body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|message| {
                message["content"].as_array().filter(|content| {
                    content
                        .iter()
                        .any(|block| block["type"] == "tool_use" && block["id"] == call_id)
                })
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing paired tool-call history for {order}: {}",
                    second_capture.body
                )
            });
        let expected_reasoning = if order == "plain-first" {
            vec![
                json!({
                    "type":"thinking",
                    "thinking":"message-carried reasoning"
                }),
                json!({
                    "type":"thinking",
                    "thinking":"plain reasoning",
                    "signature":"plain-signature"
                }),
                json!({
                    "type":"redacted_thinking",
                    "data":"redacted-encrypted",
                    "cache_control":{"type":"ephemeral"}
                }),
            ]
        } else {
            vec![
                json!({
                    "type":"thinking",
                    "thinking":"message-carried reasoning"
                }),
                json!({
                    "type":"redacted_thinking",
                    "data":"redacted-encrypted",
                    "cache_control":{"type":"ephemeral"}
                }),
                json!({
                    "type":"thinking",
                    "thinking":"plain reasoning",
                    "signature":"plain-signature"
                }),
            ]
        };
        let reasoning_content = assistant_content
            .iter()
            .filter(|block| {
                matches!(
                    block["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            reasoning_content,
            expected_reasoning.as_slice(),
            "{order} provider wire: {}",
            second_capture.body
        );
        let expected_content_types = if order == "plain-first" {
            vec![
                "thinking",
                "thinking",
                "redacted_thinking",
                "text",
                "tool_use",
            ]
        } else {
            vec![
                "thinking",
                "redacted_thinking",
                "thinking",
                "text",
                "tool_use",
            ]
        };
        assert_eq!(
            assistant_content
                .iter()
                .filter_map(|block| block["type"].as_str())
                .collect::<Vec<_>>(),
            expected_content_types,
            "{order} provider wire: {}",
            second_capture.body
        );
        let tool_use = assistant_content
            .iter()
            .find(|block| block["type"] == "tool_use" && block["id"] == call_id)
            .unwrap_or_else(|| {
                panic!(
                    "missing paired tool_use for {order}: {}",
                    second_capture.body
                )
            });
        assert_eq!(
            tool_use,
            &json!({
                "type":"tool_use",
                "id":call_id,
                "name":declared_tool,
                "input":{"query":"p0 reasoning","limit":3}
            }),
            "{order} provider wire: {}",
            second_capture.body
        );
        let tool_result = second_capture.body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|message| {
                message["content"]
                    .as_array()
                    .and_then(|content| content.iter().find(|block| block["type"] == "tool_result"))
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing paired tool_result for {order}: {}",
                    second_capture.body
                )
            });
        assert_eq!(tool_result["tool_use_id"], call_id);
        assert!(
            tool_result["content"].to_string().contains("42"),
            "{order} provider wire: {}",
            second_capture.body
        );
    }

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_client_anthropic_empty_signed_thinking_completes_json_and_sse_without_reselection(
) {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "reasoning-controlled-key");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream().await;
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    for stream in [false, true] {
        let response = client
            .post(&endpoint)
            .json(&json!({
                "model":"client-test",
                "input":"empty-signed-reasoning-control",
                "stream":stream
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.text().await.unwrap();
        let completed = if stream {
            reasoning_client_completed_response(&body)
        } else {
            serde_json::from_str::<Value>(&body).unwrap_or_else(|error| {
                panic!("JSON client response must be complete JSON: {error}; {body}")
            })
        };
        assert_eq!(completed["status"], "completed", "{completed}");
        let output = completed["output"].as_array().expect("output array");
        let reasoning = output
            .iter()
            .find(|item| item["type"] == "reasoning")
            .unwrap_or_else(|| panic!("missing reasoning item: {completed}"));
        assert_eq!(reasoning["summary"], json!([]), "{completed}");
        assert_eq!(reasoning["encrypted_content"], "sig-empty-thinking");
        assert_eq!(
            reasoning["routecodex_chat_extension"]["anthropic_reasoning"]["thinking"],
            ""
        );
        assert_eq!(
            reasoning["routecodex_chat_extension"]["anthropic_reasoning"]["signature"],
            "sig-empty-thinking"
        );
        assert_eq!(completed["usage"]["input_tokens"], 9, "{completed}");
        assert_eq!(completed["usage"]["output_tokens"], 4, "{completed}");
        let text = output
            .iter()
            .find(|item| item["type"] == "message")
            .and_then(|item| item["content"][0]["text"].as_str())
            .unwrap_or_else(|| panic!("missing visible text: {completed}"));
        assert_eq!(text, "Visible answer");

        let capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(capture.body["model"], "wire-test");
        assert_eq!(capture.body["stream"], stream);
    }

    assert!(
        captures.try_recv().is_err(),
        "each public request must use its first selected provider exactly once"
    );
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_client_anthropic_malformed_reasoning_breaks_transport_without_error_payload() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "reasoning-controlled-key");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_reasoning_upstream().await;
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    let payload =
        json!({"model":"client-test","input":"malformed-reasoning-control","stream":true});
    // The real HTTP provider transport must reach the codec. A mere client
    // disconnect also occurs for missing auth or a content-type mismatch.
    let typed = routecodex_v3_runtime::execute_v3_responses_relay_runtime_with_default_transport(
        &manifest,
        routecodex_v3_runtime::V3ResponsesRelayRuntimeInput {
            server_id: "a".to_owned(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "reasoning-control",
                "default",
                "typed-codec-control",
            )
            .unwrap(),
            request_id: "reasoning-malformed-typed-control".to_owned(),
            payload: payload.clone(),
        },
    )
    .await
    .unwrap();
    assert!(typed.error_chain.is_some());
    let failure = &typed
        .observability
        .as_ref()
        .unwrap()
        .provider_failure_events[0];
    assert_eq!(
        failure.error_type.as_deref(),
        Some("provider_response_event_codec_failure"),
        "{failure:?}"
    );
    assert!(
        failure
            .message
            .contains("Anthropic codec malformed thinking"),
        "{failure:?}"
    );
    eprintln!("reasoning malformed real-HTTP typed failure: {failure:?}");
    let typed_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(typed_capture.body["model"], "wire-test");
    assert_eq!(typed_capture.body["stream"], true);

    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let addr = handle.listeners[0].addr;
    let body = serde_json::to_vec(&payload).unwrap();
    let mut socket = TcpStream::connect(addr).await.unwrap();
    socket.write_all(format!("POST /v1/responses HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
    socket.write_all(&body).await.unwrap();
    let mut wire = Vec::new();
    let received = timeout(Duration::from_secs(10), socket.read_to_end(&mut wire)).await;
    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        capture.body, typed_capture.body,
        "the public entry must exercise the same malformed provider request"
    );
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
    assert!(
        received.is_ok(),
        "malformed reasoning must terminate its transport"
    );
    let text = String::from_utf8_lossy(&wire);
    assert!(
        !text.contains("\"error\"")
            && !text.contains("data: ")
            && !text.contains("event: ")
            && !text.contains("event: error")
            && !text.contains("response.failed")
            && !text.contains("response.completed")
            && !text.contains("[DONE]")
            && !wire.ends_with(b"0\r\n\r\n"),
        "codec failure must not leak errors or fabricate completion: {text}"
    );
    if !wire.is_empty() {
        assert!(
            text.starts_with("HTTP/1.1 200") && text.contains("text/event-stream"),
            "only transport acceptance is permitted: {text}"
        );
    }
}

#[tokio::test]
async fn anthropic_client_anthropic_cache_usage_keeps_native_wire_shape() {
    let _test_guard = TEST_LOCK.lock().await;
    // This case asserts the exact single-round cache usage on the native wire,
    // so the Chat Process continuation is pinned off; a real refill sums every
    // round's usage into the delivered response.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_P6_TEST_KEY", "usage-controlled-key");
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        anthropic_sse_cache_usage_fixture(3748, 217088, 0, 707, "cached answer"),
    )
    .await;
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    for server in manifest.servers.values_mut() {
        server.endpoints = vec![
            "responses".to_string(),
            "anthropic".to_string(),
            "gemini".to_string(),
            "openai_chat".to_string(),
        ];
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("accept", "text/event-stream")
        .json(&json!({
            "model":"client-test",
            "max_tokens":64,
            "messages":[{"role":"user","content":"hello"}],
            "stream":true
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(captures.recv().await.is_some());
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"input_tokens\":3748"), "{body}");
    assert!(body.contains("\"output_tokens\":707"), "{body}");
    assert!(
        body.contains("\"cache_read_input_tokens\":217088"),
        "{body}"
    );
    assert!(
        !body.contains("total_tokens"),
        "responses-only field leaked to anthropic client: {body}"
    );
    assert!(
        !body.contains("input_tokens_details"),
        "responses-only field leaked to anthropic client: {body}"
    );
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn chat_client_anthropic_cache_usage_projects_prompt_details_shape() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "usage-controlled-key");
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        anthropic_sse_cache_usage_fixture(3748, 217088, 0, 707, "cached answer"),
    )
    .await;
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    for server in manifest.servers.values_mut() {
        server.endpoints = vec![
            "responses".to_string(),
            "anthropic".to_string(),
            "gemini".to_string(),
            "openai_chat".to_string(),
        ];
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/chat/completions"))
        .header("accept", "text/event-stream")
        .json(&json!({
            "model":"client-test",
            "messages":[{"role":"user","content":"hello"}],
            "stream":true,
            "stream_options":{"include_usage":true}
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(captures.recv().await.is_some());
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    let usage = client_sse_terminal_usage(&body);
    assert_eq!(usage["prompt_tokens"], json!(220836), "{body}");
    assert_eq!(
        usage["prompt_tokens_details"]["cached_tokens"],
        json!(217088),
        "{body}"
    );
    assert_eq!(usage["completion_tokens"], json!(707), "{body}");
    assert_eq!(usage["total_tokens"], json!(221543), "{body}");
    assert!(
        !body.contains("cache_read_input_tokens"),
        "anthropic-private cache field leaked to chat client: {body}"
    );
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_anthropic_dsml_complete_text_is_faithfully_returned() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        DSML_ANTHROPIC_SSE.as_bytes().to_vec(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "dsml-controlled-key");
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    manifest.debug.log_console = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let send_result = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await;
    let capture = timeout(Duration::from_secs(15), captures.recv())
        .await
        .expect("Anthropic mock must receive provider request")
        .unwrap();
    // Harvest thinking while preserving explicitly quoted marker examples.
    let response = send_result.expect("complete Anthropic text must reach the client");
    let status = response.status();
    assert_eq!(
        response.headers()["content-type"],
        "text/event-stream",
        "successful Anthropic text must retain the client SSE boundary",
    );
    let body = response
        .text()
        .await
        .expect("complete Anthropic text must finish the client transfer normally");
    let events: Vec<Value> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| *data != "[DONE]")
        .map(|data| serde_json::from_str(data).expect("client SSE data must be JSON"))
        .collect();
    let text: String = events
        .iter()
        .filter(|event| event["type"] == "response.output_item.done")
        .filter_map(|event| event["item"]["content"].as_array())
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect();
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
    assert_eq!(capture.body["model"], "wire-test");
    assert!(
        captures.try_recv().is_err(),
        "no additional provider attempt"
    );
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        text,
        "Visible answer.\n\"</｜DSML｜parameter>\"\n\"</｜DSML｜invoke>\"\n\"</｜DSML｜tool_calls>\"",
        "known leading thinking content must leave visible prose: {body}"
    );
    let terminal = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .expect("complete Anthropic text must project a completed business response");
    assert_eq!(terminal["response"]["status"], "completed", "{body}");
    assert!(
        terminal["response"]["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |item| item["type"] == "reasoning" && item["summary"][0]["text"] == "internal plan"
            ),
        "{body}"
    );
}

#[tokio::test]
async fn responses_relay_anthropic_dsml_complete_text_does_not_attempt_fallback() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        DSML_ANTHROPIC_SSE.as_bytes().to_vec(),
    )
    .await;
    let (fallback_base_url, mut fallback_captures, fallback_shutdown) =
        start_controlled_responses_relay_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "dsml-controlled-key");
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        Some(&fallback_base_url),
    );
    manifest.debug.log_console = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response
        .text()
        .await
        .expect("complete Anthropic text must finish the client transfer normally");
    let capture = timeout(Duration::from_secs(15), captures.recv())
        .await
        .expect("Anthropic mock must receive provider request")
        .expect("first Anthropic attempt must reach provider");
    let events: Vec<Value> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| *data != "[DONE]")
        .map(|data| serde_json::from_str(data).expect("client SSE data must be JSON"))
        .collect();
    let text: String = events
        .iter()
        .filter(|event| event["type"] == "response.output_item.done")
        .filter_map(|event| event["item"]["content"].as_array())
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect();
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    fallback_shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
    assert_eq!(capture.body["model"], "wire-test");
    assert!(
        captures.try_recv().is_err(),
        "no additional provider attempt"
    );
    assert!(
        fallback_captures.try_recv().is_err(),
        "successful Anthropic business text must not trigger a fallback attempt"
    );
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        text,
        "Visible answer.\n\"</｜DSML｜parameter>\"\n\"</｜DSML｜invoke>\"\n\"</｜DSML｜tool_calls>\"",
        "known leading thinking content must leave visible prose: {body}"
    );
    let terminal = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .expect("complete Anthropic text must project a completed business response");
    assert_eq!(terminal["response"]["status"], "completed", "{body}");
    assert!(
        terminal["response"]["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |item| item["type"] == "reasoning" && item["summary"][0]["text"] == "internal plan"
            ),
        "{body}"
    );
}

#[tokio::test]
async fn responses_relay_anthropic_control_text_preserves_native_call_and_ordinary_prose() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "dsml-controlled-key");
    let cases = [
        (
            "<thinking>internal plan\n\"</｜DSML｜parameter>\"\n\"</｜DSML｜invoke>\"\n\"</｜DSML｜tool_calls>\"",
            true,
            "internal plan\n\"</｜DSML｜parameter>\"\n\"</｜DSML｜invoke>\"\n\"</｜DSML｜tool_calls>\"",
            "",
        ),
        (
            "<thinking>private</thinking>Visible answer",
            false,
            "Visible answer",
            "private",
        ),
        (
            "<thinking>private<\u{2f}thinking>Visible answer\n\"<\u{2f}｜DSML｜parameter>\"\n\"<\u{2f}｜DSML｜invoke>\"\n\"<\u{2f}｜DSML｜tool_calls>\"",
            false,
            "Visible answer\n\"</｜DSML｜parameter>\"\n\"</｜DSML｜invoke>\"\n\"</｜DSML｜tool_calls>\"",
            "private",
        ),
        (
            "Quoted \"<thinking>literal</thinking>\" text",
            false,
            "Quoted \"<thinking>literal</thinking>\" text",
            "",
        ),
        (
            "```\n<thinking>literal</thinking>\n```",
            false,
            "```\n<thinking>literal</thinking>\n```",
            "",
        ),
        (
            "Prefix <thinking>literal</thinking>",
            false,
            "Prefix ",
            "literal",
        ),
        (
            "Answer. <thinking>literal unfinished example",
            false,
            "Answer. literal unfinished example",
            "",
        ),
    ];
    for (text, native_tool, expected_text, expected_reasoning) in cases {
        let (provider_base_url, mut captures, shutdown) =
            start_controlled_terminal_upstream_with_body(
                StatusCode::OK,
                "text/event-stream",
                anthropic_sse_text_fixture(text, native_tool),
            )
            .await;
        let manifest = responses_relay_provider_protocol_manifest(
            free_port(),
            free_port(),
            provider_base_url.trim_end_matches("/v1"),
            "anthropic",
            None,
        );
        let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
        let response = reqwest::Client::new()
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .header("accept", "text/event-stream")
            .json(&json!({"model":"client-test","input":"hello","stream":true}))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        assert!(captures.recv().await.is_some());
        handle.shutdown().await;
        shutdown.send(()).unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        let payloads: Vec<Value> = body
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter(|data| *data != "[DONE]")
            .map(|data| serde_json::from_str(data).unwrap())
            .collect();
        let items: Vec<&Value> = payloads
            .iter()
            .filter(|event| event["type"] == "response.output_item.done")
            .map(|event| &event["item"])
            .collect();
        let actual_text: String = items
            .iter()
            .filter_map(|item| item["content"].as_array())
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect();
        assert_eq!(
            actual_text, expected_text,
            "visible prose must obey the declared marker policy: {body}"
        );
        let reasoning: String = items
            .iter()
            .filter(|item| item["type"] == "reasoning")
            .filter_map(|item| item["summary"].as_array())
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect();
        assert_eq!(
            reasoning, expected_reasoning,
            "thinking body must be retained: {body}"
        );
        assert!(captures.try_recv().is_err(), "no provider reselection");
        if native_tool {
            let call = items
                .iter()
                .find(|item| {
                    item["type"] == "function_call" && item["call_id"] == "call_native_dsml"
                })
                .unwrap();
            assert_eq!(call["name"], "exec_command");
            assert_eq!(
                serde_json::from_str::<Value>(call["arguments"].as_str().unwrap()).unwrap(),
                json!({"cmd":"pwd"})
            );
        }
    }
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_suspect_anthropic_text_is_preserved_without_reselection() {
    let _test_guard = TEST_LOCK.lock().await;
    let literal = "\"<thinking>unfinished ｜DSML｜invoke\"";
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        anthropic_sse_text_fixture(literal, false),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "dsml-controlled-key");
    let manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_base_url.trim_end_matches("/v1"),
        "anthropic",
        None,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(captures.recv().await.is_some());
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("unfinished ｜DSML｜invoke"), "{body}");
}

#[tokio::test]
async fn responses_relay_genuine_responses_source_preserves_literal_control_text() {
    let _test_guard = TEST_LOCK.lock().await;
    let literal = "\"<thinking>quoted literal ｜DSML｜invoke\"";
    let upstream_body = json!({
        "id":"resp_literal",
        "status":"completed",
        "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":literal}]}],
    })
    .to_string();
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "application/json",
        upstream_body.into_bytes(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "dsml-controlled-key");
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
        "responses",
        None,
    );
    manifest.debug.log_console = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(timeout(Duration::from_secs(15), captures.recv())
        .await
        .unwrap()
        .is_some());
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
    assert_eq!(status, StatusCode::OK, "{body}");
    let response = issue4effed6_relay_markers::completed(&body, true);
    assert!(
        response["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "message"
                && item["content"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|part| part["text"] == literal))),
        "Responses literal was rewritten: {body}"
    );
}

#[tokio::test]
async fn responses_relay_live_sse_sample_saves_materialized_json_without_losing_summary() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("relay-live-sse-materialized-response");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-sse-sample");
    let mut manifest = responses_relay_manifest(free_port(), free_port(), &provider_base_url);
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();

    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({
            "model":"client-test",
            "input":"relay live sse materialized sample",
            "stream":true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert!(body.contains("event: response.completed"));
    assert!(body.contains("relay sse reasoning summary"));
    assert_responses_sse_delivered_business_text(&body, "relay sse final text");
    let _capture = captures.recv().await.unwrap();
    handle
        .wait_for_codex_sample_persistence()
        .await
        .expect("accepted Relay samples must finish before the E2E inspects disk");

    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let sample = read_single_responses_sample_response(&samples_root);

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");

    assert_eq!(sample["object"], "routecodex.v3.client_response_snapshot");
    assert_eq!(sample["bodyKind"], "sse");
    assert!(sample["rawSse"]
        .as_str()
        .unwrap()
        .contains("response.completed"));
    assert_responses_sample_sse_delivered_business_text(&sample, "relay sse final text");
    assert_eq!(sample["materializedResponse"]["id"], "resp_sse");
    assert_eq!(sample["materializedResponse"]["status"], "completed");
    assert_eq!(
        sample["materializedResponse"]["output"][0]["summary"][0]["text"],
        "relay sse reasoning summary"
    );
    assert_eq!(
        sample["materializedResponse"]["output"][1]["content"][0]["text"],
        "relay sse final text"
    );
}

#[tokio::test]
async fn responses_relay_endpoint_uses_hub_relay_runtime_for_json_and_sse() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();

    let json_response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model":"client-test",
            "input":"relay json",
            "stream":false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(json_response.status(), 200);
    let json_body: Value = json_response.json().await.unwrap();
    assert_eq!(json_body["status"], "completed");

    let first_capture = captures.recv().await.unwrap();
    assert_eq!(first_capture.body["model"], "wire-test");
    assert!(first_capture.body["input"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["role"] == "user"
                && item["content"].as_array().is_some_and(|content| {
                    content
                        .iter()
                        .any(|part| part["type"] == "input_text" && part["text"] == "relay json")
                })
        })
    }));

    let sse_response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("accept", "text/event-stream")
        .json(&json!({
            "model":"client-test",
            "input":"relay sse",
            "stream":true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_response.status(), 200);
    assert_eq!(
        sse_response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "text/event-stream"
    );
    let sse_body = sse_response.text().await.unwrap();
    assert!(sse_body.starts_with(": keepalive\n\n"), "{sse_body}");
    // Responses 客户端帧只由协议终态收口，不得追加 Chat Completions 的 [DONE]。
    assert!(!sse_body.contains("[DONE]"), "{sse_body}");
    assert!(sse_body.contains("event: response.completed"), "{sse_body}");
    let second_capture = captures.recv().await.unwrap();
    assert_eq!(second_capture.body["model"], "wire-test");
    assert_eq!(second_capture.body["stream"], true);

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_openai_chat_reasoning_content_survives_public_entry() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-chat-reasoning-content");
    let reasoning_text = "Chat reasoning content must survive Responses projection";
    let check_reasoning_item = |item: &Value, body: &str| {
        assert_eq!(item["summary"][0]["text"], reasoning_text, "{body}");
        assert_eq!(item["content"][0]["type"], "reasoning_text", "{body}");
        assert_eq!(item["content"][0]["text"], reasoning_text, "{body}");
    };
    let cases: [(bool, &'static str, Vec<u8>); 2] = [
        (
            false,
            "application/json",
            json!({
                "id": "chatcmpl_reasoning_json",
                "object": "chat.completion",
                "created": 1,
                "model": "wire-test",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "visible JSON answer",
                        "reasoning_content": reasoning_text
                    },
                    "finish_reason": "stop"
                }]
            })
            .to_string()
            .into_bytes(),
        ),
        (
            true,
            "text/event-stream",
            format!(
                r#"data: {{"id":"chatcmpl_reasoning_sse","object":"chat.completion.chunk","created":1,"model":"wire-test","choices":[{{"index":0,"delta":{{"role":"assistant","reasoning_content":"{reasoning_text}"}},"finish_reason":null}}]}}

data: {{"id":"chatcmpl_reasoning_sse","object":"chat.completion.chunk","created":1,"model":"wire-test","choices":[{{"index":0,"delta":{{"content":"visible SSE answer"}},"finish_reason":null}}]}}

data: {{"id":"chatcmpl_reasoning_sse","object":"chat.completion.chunk","created":1,"model":"wire-test","choices":[{{"index":0,"delta":{{}},"finish_reason":"stop"}}]}}

data: [DONE]

"#
            )
            .into_bytes(),
        ),
    ];

    for (stream, upstream_content_type, upstream_body) in cases {
        let (provider_base_url, mut captures, upstream_shutdown) =
            start_controlled_terminal_upstream_with_body(
                StatusCode::OK,
                upstream_content_type,
                upstream_body,
            )
            .await;
        let handle = spawn_v3_server_aggregate(responses_relay_provider_protocol_manifest(
            free_port(),
            free_port(),
            &provider_base_url,
            "openai_chat",
            None,
        ))
        .await
        .unwrap();
        let input = if stream {
            "chat reasoning sse"
        } else {
            "chat reasoning json"
        };
        let response = reqwest::Client::new()
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .header(
                "accept",
                if stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            )
            .json(&json!({
                "model": "client-test",
                "input": input,
                "stream": stream
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let client_content_type = response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let body = response.text().await.unwrap();
        let capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .expect("controlled Chat upstream must receive the request")
            .unwrap();
        handle.shutdown().await;
        upstream_shutdown.send(()).unwrap();

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(capture.body["model"], "wire-test", "{body}");
        assert!(
            capture.body["messages"].as_array().is_some(),
            "upstream request must be Chat wire shape: {body}"
        );
        if stream {
            assert!(
                client_content_type.starts_with("text/event-stream"),
                "{client_content_type}"
            );
            let events: Vec<Value> = body
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter(|data| *data != "[DONE]")
                .map(|data| serde_json::from_str(data).unwrap())
                .collect();
            let done_reasoning = events
                .iter()
                .find(|event| {
                    event["type"] == "response.output_item.done"
                        && event["item"]["type"] == "reasoning"
                })
                .and_then(|event| event.get("item"))
                .expect("public SSE must emit the reasoning output item");
            check_reasoning_item(done_reasoning, &body);
            let completed_reasoning = events
                .iter()
                .find(|event| event["type"] == "response.completed")
                .and_then(|event| event["response"]["output"].as_array())
                .and_then(|output| output.iter().find(|item| item["type"] == "reasoning"))
                .expect("public SSE completed response must retain the reasoning item");
            check_reasoning_item(completed_reasoning, &body);
        } else {
            assert!(
                client_content_type.starts_with("application/json"),
                "{client_content_type}"
            );
            let payload: Value = serde_json::from_str(&body).unwrap();
            let reasoning = payload["output"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["type"] == "reasoning")
                .expect("public JSON response must expose the reasoning item");
            check_reasoning_item(reasoning, &body);
        }
    }
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_native_responses_null_reasoning_content_preserves_business_response_without_reselection(
) {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-native-null-reasoning-content");

    let check_reasoning_item = |item: &Value, body: &str| {
        assert_eq!(item["type"], "reasoning", "{body}");
        assert_eq!(
            item["summary"][0]["text"], "native reasoning summary",
            "{body}"
        );
        assert_eq!(
            item.get("content"),
            Some(&Value::Null),
            "explicit reasoning.content null must be preserved, not dropped or reselected: {body}"
        );
    };

    let cases: [(bool, &'static str, &'static str, Vec<u8>); 2] = [
        (
            false,
            "application/json",
            "resp_native_null_json",
            json!({
                "object": "response",
                "id": "resp_native_null_json",
                "status": "completed",
                "output_text": "native json answer",
                "output": [
                    {
                        "type": "reasoning",
                        "id": "rs_native_null_json",
                        "summary": [{"type": "summary_text", "text": "native reasoning summary"}],
                        "content": null
                    },
                    {"type": "output_text", "text": "native json answer"}
                ]
            })
            .to_string()
            .into_bytes(),
        ),
        (
            true,
            "text/event-stream",
            "resp_native_null_sse",
            concat!(
                "event: response.created\n",
                "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_native_null_sse\",\"status\":\"in_progress\"}}\n\n",
                "event: response.output_item.done\n",
                "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"reasoning\",\"id\":\"rs_native_null_sse\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"native reasoning summary\"}],\"content\":null}}\n\n",
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_native_null_sse\",\"status\":\"completed\",\"output\":[{\"type\":\"reasoning\",\"id\":\"rs_native_null_sse\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"native reasoning summary\"}],\"content\":null},{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"native sse answer\"}]}]}}\n\n",
                "data: [DONE]\n\n"
            )
            .as_bytes()
            .to_vec(),
        ),
    ];

    for (stream, upstream_content_type, expected_response_id, upstream_body) in cases {
        let (provider_base_url, mut captures, upstream_shutdown) =
            start_controlled_terminal_upstream_with_body(
                StatusCode::OK,
                upstream_content_type,
                upstream_body,
            )
            .await;
        let (fallback_base_url, mut fallback_captures, fallback_shutdown) =
            start_controlled_responses_relay_upstream().await;
        let manifest = responses_relay_provider_protocol_manifest(
            free_port(),
            free_port(),
            &provider_base_url,
            "responses",
            Some(&fallback_base_url),
        );
        let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
        let input = if stream {
            "native null reasoning sse"
        } else {
            "native null reasoning json"
        };
        let response = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap()
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .header(
                "accept",
                if stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            )
            .json(&json!({
                "model": "client-test",
                "input": input,
                "stream": stream
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let client_content_type = response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let body = response.text().await.expect(
            "successful provider business response must finish the client transfer normally",
        );
        let capture = timeout(Duration::from_secs(15), captures.recv())
            .await
            .expect("native Responses mock must receive provider request")
            .unwrap();
        handle.shutdown().await;
        upstream_shutdown.send(()).unwrap();
        fallback_shutdown.send(()).unwrap();

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(capture.body["model"], "wire-test", "{body}");
        if stream {
            assert!(
                client_content_type.starts_with("text/event-stream"),
                "{client_content_type}"
            );
            let events: Vec<Value> = body
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter(|data| *data != "[DONE]")
                .map(|data| serde_json::from_str(data).expect("client SSE data must be JSON"))
                .collect();
            assert!(
                !events.iter().any(|event| matches!(
                    event["type"].as_str(),
                    Some("error" | "response.failed")
                )),
                "explicit null reasoning content must not become a client error terminal: {body}"
            );
            let done_reasoning = events
                .iter()
                .find(|event| {
                    event["type"] == "response.output_item.done"
                        && event["item"]["type"] == "reasoning"
                })
                .and_then(|event| event.get("item"))
                .expect("client SSE must emit the native reasoning item");
            check_reasoning_item(done_reasoning, &body);
            let completed = events
                .iter()
                .find(|event| event["type"] == "response.completed")
                .expect("client SSE must close with response.completed");
            assert_eq!(
                completed["response"]["id"], expected_response_id,
                "terminal response id must come from the primary provider: {body}"
            );
            let completed_reasoning = completed["response"]["output"]
                .as_array()
                .and_then(|output| output.iter().find(|item| item["type"] == "reasoning"))
                .expect("completed response must retain the native reasoning item");
            check_reasoning_item(completed_reasoning, &body);
        } else {
            assert!(
                client_content_type.starts_with("application/json"),
                "{client_content_type}"
            );
            let payload: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                payload["id"], expected_response_id,
                "JSON response id must come from the primary provider: {body}"
            );
            assert_eq!(payload["status"], "completed", "{body}");
            let reasoning = payload["output"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["type"] == "reasoning")
                .expect("public JSON response must expose the reasoning item");
            check_reasoning_item(reasoning, &body);
        }
        assert!(
            captures.try_recv().is_err(),
            "the primary provider must receive exactly one business request"
        );
        assert!(
            fallback_captures.try_recv().is_err(),
            "a preserved native business response must not trigger provider reselection"
        );
    }
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_provider_503_reaches_the_client() {
    let _test_guard = TEST_LOCK.lock().await;
    let (failure_base_url, failure_shutdown) =
        start_controlled_failure_upstream_all_protocols().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-failure");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &failure_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":"relay failure json",
            "stream":false
        }))
        .send()
        .await
        .expect("complete final Provider HTTP error projection");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"error":"controlled_unavailable"})
    );

    handle.shutdown().await;
    failure_shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_503_failure_derives_status_external_classification() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("35aa0d1-relay-503-status-external");
    let (failure_base_url, failure_shutdown) =
        start_controlled_failure_upstream_all_protocols().await;
    let (success_base_url, mut success_capture, success_shutdown) =
        start_controlled_openai_chat_upstream().await;
    std::env::set_var("V3_RELAY_503_FAIL_KEY", "secret-relay-503-fail");
    std::env::set_var("V3_RELAY_503_OK_KEY", "secret-relay-503-ok");
    let port_a = free_port();
    let port_b = free_port();
    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{HUB_V1_TEST_SERVER_EXECUTION}
[providers.relay_fail]
type = "openai_chat"
base_url = "{failure_base_url}"
default_model = "relay-fail"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_RELAY_503_FAIL_KEY" }}] }}
[providers.relay_fail.models.relay-fail]
wire_name = "wire-relay-fail"
[providers.relay_ok]
type = "openai_chat"
base_url = "{success_base_url}"
default_model = "relay-ok"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_RELAY_503_OK_KEY" }}] }}
[providers.relay_ok.models.relay-ok]
wire_name = "wire-relay-ok"
[forwarders.relay503]
model = "client-test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "relay_fail", model = "relay-fail", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "relay_ok", model = "relay-ok", key = "key", priority = 1 }}
]
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 128 }}
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "forwarder", id = "relay503", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "relay503", priority = 1 }}]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    // Negative: the real relay provider 503 is provider-private and must not
    // become a client error payload. Positive: the typed failure switches to
    // the healthy candidate and the same client request completes.
    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "input":"relay 503 status classification",
            "stream":false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{response:?}");
    let body: Value = response.json().await.unwrap();
    assert!(body.get("error").is_none(), "{body}");
    let ok_capture = success_capture.recv().await.unwrap();
    assert_eq!(ok_capture.body["model"], "wire-relay-ok");

    let evidence = wait_for_concurrency_failure_source(
        &home_guard.codex_samples_root(handle.listeners[0].addr.port()),
    )
    .await;
    let attempts = evidence["attempts"]
        .as_array()
        .unwrap_or_else(|| panic!("failure evidence must carry attempts: {evidence}"));
    let attempt = attempts.first().unwrap_or_else(|| {
        panic!("failure evidence must carry a real upstream attempt: {evidence}")
    });
    assert_eq!(attempt["status"], 503, "{attempt}");
    assert_eq!(attempt["provider_status"], 503, "{attempt}");
    assert_eq!(attempt["external_error_code"], "HTTP_503", "{attempt}");
    assert_eq!(
        attempt["diagnostic_source"]["code"], "provider_http_503",
        "{attempt}"
    );
    assert_eq!(
        attempt["diagnostic_source"]["external_error"]["code"], "HTTP_503",
        "{attempt}"
    );
    assert_eq!(
        attempt["diagnostic_source"]["external_error"]["status"], 503,
        "{attempt}"
    );
    assert_eq!(
        attempt["failed_attempt_evidence"]["provider_response"]["status"], 503,
        "{attempt}"
    );

    std::env::remove_var("V3_RELAY_503_FAIL_KEY");
    std::env::remove_var("V3_RELAY_503_OK_KEY");
    handle.shutdown().await;
    failure_shutdown.send(()).unwrap();
    success_shutdown.send(()).unwrap();
}

#[tokio::test]
// feature_id: v3.responses_inbound_websocket_proxy
async fn responses_relay_websocket_uses_hub_relay_runtime_instead_of_direct_runtime() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_responses_relay_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-relay-ws");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);

    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "input": "relay websocket",
                "stream": false
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let event = loop {
        let message = socket.next().await.unwrap().unwrap();
        let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        if event["type"] == "response.completed" {
            break event;
        }
    };
    assert_eq!(event["type"], "response.completed");
    assert_eq!(event["response"]["status"], "completed");

    let capture = captures.recv().await.unwrap();
    assert_eq!(capture.body["model"], "wire-test");
    assert!(capture.body["input"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["role"] == "user"
                && item["content"].as_array().is_some_and(|content| {
                    content.iter().any(|part| {
                        part["type"] == "input_text" && part["text"] == "relay websocket"
                    })
                })
        })
    }));

    let _ = socket.close(None).await;
    handle.shutdown().await;
    let _ = shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
// feature_id: v3.responses_inbound_websocket_proxy
async fn responses_relay_websocket_consumes_direct_handoff_instead_of_projecting_null() {
    let _test_guard = TEST_LOCK.lock().await;
    let (failed_base_url, failed_shutdown) =
        start_controlled_failure_upstream_all_protocols().await;
    let (success_base_url, mut captures, success_shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_NESTED_HANDOFF_RELAY_FIRST_KEY", "secret-relay-first");
    std::env::set_var(
        "V3_NESTED_HANDOFF_DIRECT_SECOND_KEY",
        "secret-direct-second",
    );
    std::env::set_var("V3_NESTED_HANDOFF_RELAY_THIRD_KEY", "secret-relay-third");
    std::env::set_var("V3_NESTED_HANDOFF_DIRECT_FINAL_KEY", "secret-direct-final");
    let handle = spawn_v3_server_aggregate(responses_relay_nested_protocol_handoff_manifest(
        free_port(),
        free_port(),
        &failed_base_url,
        &success_base_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    request.headers_mut().insert(
        "session-id",
        HeaderValue::from_static("nested-websocket-handoff-session"),
    );
    request.headers_mut().insert(
        "thread-id",
        HeaderValue::from_static("nested-websocket-handoff-thread"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);

    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "input": "relay websocket must execute typed direct handoff",
                "previous_response_id": null,
                "stream": false
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let message = socket.next().await.unwrap().unwrap();
    let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], "response.completed", "{event}");
    assert_eq!(event["response"]["id"], "resp_json", "{event}");
    assert_ne!(event["response"], Value::Null, "{event}");

    let capture = captures.recv().await.unwrap();
    assert_eq!(
        capture.authorization.as_deref(),
        Some("Bearer secret-direct-final")
    );
    assert_eq!(capture.body["model"], "wire-direct-final");

    let _ = socket.close(None).await;
    handle.shutdown().await;
    std::env::remove_var("V3_NESTED_HANDOFF_RELAY_FIRST_KEY");
    std::env::remove_var("V3_NESTED_HANDOFF_DIRECT_SECOND_KEY");
    std::env::remove_var("V3_NESTED_HANDOFF_RELAY_THIRD_KEY");
    std::env::remove_var("V3_NESTED_HANDOFF_DIRECT_FINAL_KEY");
    failed_shutdown.send(()).unwrap();
    success_shutdown.send(()).unwrap();
}

#[tokio::test]
async fn p6_responses_endpoint_uses_runtime_provider_path_and_projects_json() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model": "client-test",
            "input": "hello",
            "metadata": {"client_field": "preserve"}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "application/json"
    );
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["id"], "resp_json");
    assert_eq!(body["output_text"], "ok");
    if !body["status"].is_null() {
        assert_eq!(body["status"], "completed");
    }
    if let Some(output) = body["output"].as_array() {
        assert_eq!(output[0]["type"], "output_text");
        assert_eq!(output[0]["text"], "ok");
    }

    let capture = captures.recv().await.unwrap();
    assert_eq!(capture.authorization.as_deref(), Some("Bearer secret-p6"));
    assert_eq!(capture.accept.as_deref(), Some("application/json"));
    assert_eq!(capture.body["model"], "wire-test");
    assert_eq!(
        capture.body["metadata"],
        json!({"client_field": "preserve"})
    );

    let logs: Value = client
        .get(format!(
            "http://{}/_routecodex/debug/logs",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let serialized_logs = serde_json::to_string(&logs).unwrap();
    for node in [
        "V3ProviderReqOutbound08WirePayload",
        "V3ProviderReqOutbound09TransportRequest",
        "V3ProviderRespInbound01Raw",
        "V3ServerRespOutbound06ClientFrame",
    ] {
        assert!(serialized_logs.contains(node), "{node}");
    }
    assert!(!serialized_logs.contains("secret-p6"));
    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

fn dbc3d38_accepts_structured_output_wire(body: &Value) -> bool {
    body.get("output_config")
        .and_then(|config| config.get("format"))
        .and_then(Value::as_object)
        .is_some_and(|format| {
            format.len() == 2
                && format.get("type").and_then(Value::as_str) == Some("json_schema")
                && format.get("schema").is_some_and(Value::is_object)
                && !format.contains_key("strict")
        })
}

fn dbc3d38_accepts_structured_output_wire_after_unknown_drop(body: &Value) -> bool {
    body.get("output_config")
        .and_then(|config| config.get("format"))
        .and_then(Value::as_object)
        .is_some_and(|format| {
            format.len() == 2
                && format.get("type").and_then(Value::as_str) == Some("json_schema")
                && format.get("schema").is_some_and(Value::is_object)
                && ["strict", "description"]
                    .iter()
                    .all(|key| !format.contains_key(*key))
        })
}

fn dbc3d38_client_output_text(response: &Value) -> Option<&str> {
    response
        .get("output")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|item| {
                item.get("content")
                    .and_then(Value::as_array)
                    .and_then(|content| {
                        content.iter().find_map(|part| {
                            (part.get("type").and_then(Value::as_str) == Some("output_text"))
                                .then(|| part.get("text").and_then(Value::as_str))
                                .flatten()
                        })
                    })
            })
        })
}

#[tokio::test]
async fn dbc3d38_responses_anthropic_structured_output_strict_false_public() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("dbc3d38-strict-false-public");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let provider_response = serde_json::to_vec(&json!({
        "id":"msg_strict_false",
        "type":"message",
        "role":"assistant",
        "model":"wire-protocol",
        "content":[{"type":"text","text":"{\"answer\":\"ok\"}"}],
        "usage":{"input_tokens":3,"output_tokens":5},
        "stop_reason":"end_turn"
    }))
    .unwrap();
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_terminal_upstream_with_body_when(
            StatusCode::OK,
            "application/json",
            provider_response,
            dbc3d38_accepts_structured_output_wire,
        )
        .await;
    std::env::set_var(
        "V3_PROTOCOL_DECISION_KEY",
        "controlled-dbc3d38-strict-false",
    );
    let handle = spawn_v3_server_aggregate(responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "anthropic",
        provider_base_url.trim_end_matches("/v1"),
        r#""direct", "relay""#,
    ))
    .await
    .unwrap();
    let schema = json!({
        "type":"object",
        "properties":{"answer":{"type":"string"}},
        "required":["answer"],
        "additionalProperties":false
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let response = client
        .post(&endpoint)
        .header("accept", "application/json")
        .json(&json!({
            "model":"client-test",
            "input":[{"role":"user","content":[{"type":"input_text","text":"Return structured output"}]}],
            "text":{"format":{
                "type":"json_schema",
                "name":"contract_name",
                "schema":schema,
                "strict":false
            }},
            "stream":false
        }))
        .send()
        .await
        .expect("public Responses request must reach one provider attempt");
    assert_eq!(response.status(), StatusCode::OK);
    let client_response: Value = response.json().await.unwrap();
    assert_eq!(client_response["status"], "completed", "{client_response}");
    assert_eq!(
        dbc3d38_client_output_text(&client_response),
        Some("{\"answer\":\"ok\"}"),
        "{client_response}"
    );

    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("first provider attempt must reach controlled upstream")
        .expect("controlled upstream must capture request");
    assert_eq!(
        capture.body["output_config"]["format"],
        json!({"type":"json_schema","schema":schema}),
        "Anthropic must receive the target structured-output shape without source-only strict=false: {}",
        capture.body
    );
    assert!(
        capture.body["output_config"]["format"]
            .get("strict")
            .is_none(),
        "strict=false is a source-only field in the registered target projection: {}",
        capture.body
    );
    assert!(
        timeout(Duration::from_millis(150), captures.recv())
            .await
            .is_err(),
        "a successful projection must need no provider switch or second attempt"
    );

    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn dbc3d38_responses_anthropic_structured_output_strict_false_sse_public() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("dbc3d38-strict-false-sse-public");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_terminal_upstream_with_body_when(
            StatusCode::OK,
            "text/event-stream",
            anthropic_sse_text_fixture("{\"answer\":\"ok\"}", false),
            dbc3d38_accepts_structured_output_wire,
        )
        .await;
    std::env::set_var(
        "V3_PROTOCOL_DECISION_KEY",
        "controlled-dbc3d38-strict-false-sse",
    );
    let handle = spawn_v3_server_aggregate(responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "anthropic",
        provider_base_url.trim_end_matches("/v1"),
        r#""direct", "relay""#,
    ))
    .await
    .unwrap();
    let schema = json!({
        "type":"object",
        "properties":{"answer":{"type":"string"}},
        "required":["answer"],
        "additionalProperties":false
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let response = client
        .post(&endpoint)
        .header("accept", "text/event-stream")
        .json(&json!({
            "model":"client-test",
            "input":[{"role":"user","content":[{"type":"input_text","text":"Return structured output"}]}],
            "text":{"format":{
                "type":"json_schema",
                "name":"contract_name",
                "schema":schema,
                "strict":false
            }},
            "stream":true
        }))
        .send()
        .await
        .expect("public Responses SSE request must reach one provider attempt");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    let body = response.text().await.unwrap();
    let terminal = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .find(|event| event["type"] == "response.completed")
        .expect("SSE client must receive a completed business terminal");
    assert_eq!(terminal["response"]["status"], "completed", "{body}");
    assert_eq!(
        dbc3d38_client_output_text(&terminal["response"]),
        Some("{\"answer\":\"ok\"}"),
        "{body}"
    );

    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("first provider attempt must reach controlled upstream")
        .expect("controlled upstream must capture request");
    assert!(
        dbc3d38_accepts_structured_output_wire(&capture.body),
        "Anthropic must receive the exact target structured-output shape: {}",
        capture.body
    );
    assert!(
        timeout(Duration::from_millis(150), captures.recv())
            .await
            .is_err(),
        "a successful SSE projection must need no provider switch or second attempt"
    );

    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn dbc3d38_responses_anthropic_unknown_text_format_field_is_dropped_public() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("dbc3d38-unknown-format-public");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let provider_response = serde_json::to_vec(&json!({
        "id":"msg_unknown_format_dropped",
        "type":"message",
        "role":"assistant",
        "model":"wire-protocol",
        "content":[{"type":"text","text":"{\"answer\":\"ok\"}"}],
        "usage":{"input_tokens":3,"output_tokens":5},
        "stop_reason":"end_turn"
    }))
    .unwrap();
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_terminal_upstream_with_body_when(
            StatusCode::OK,
            "application/json",
            provider_response,
            dbc3d38_accepts_structured_output_wire_after_unknown_drop,
        )
        .await;
    std::env::set_var(
        "V3_PROTOCOL_DECISION_KEY",
        "controlled-dbc3d38-unknown-format",
    );
    let mut manifest = responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "anthropic",
        provider_base_url.trim_end_matches("/v1"),
        r#""direct", "relay""#,
    );
    let drop_log = home_guard.path.join("projection-drops.jsonl");
    manifest.debug.projection_drop_log_file = Some(drop_log.display().to_string());
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let schema = json!({
        "type":"object",
        "properties":{"answer":{"type":"string"}},
        "required":["answer"],
        "additionalProperties":false
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let response = client
        .post(&endpoint)
        .header("accept", "application/json")
        .json(&json!({
            "model":"client-test",
            "input":[{"role":"user","content":[{"type":"input_text","text":"Return structured output"}]}],
            "text":{"format":{
                "type":"json_schema",
                "name":"contract_name",
                "description":"source-only schema description",
                "schema":schema,
                "strict":false
            }},
            "stream":false
        }))
        .send()
        .await
        .expect("unknown text.format field must not become a pre-provider error");
    assert_eq!(response.status(), StatusCode::OK);
    let client_response: Value = response.json().await.unwrap();
    assert_eq!(client_response["status"], "completed", "{client_response}");
    assert_eq!(
        dbc3d38_client_output_text(&client_response),
        Some("{\"answer\":\"ok\"}"),
        "{client_response}"
    );

    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("first provider attempt must reach controlled upstream")
        .expect("controlled upstream must capture request");
    assert!(
        dbc3d38_accepts_structured_output_wire_after_unknown_drop(&capture.body),
        "the mapped remainder must reach Anthropic without the unknown field: {}",
        capture.body
    );
    assert!(
        timeout(Duration::from_millis(150), captures.recv())
            .await
            .is_err(),
        "an unmapped sibling field must not cause a provider switch or second attempt"
    );
    let diagnostic = fs::read_to_string(&drop_log)
        .expect("the unsupported field must be persisted to projection drop evidence");
    let record: Value = diagnostic
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .expect("projection drop log must contain one JSON record");
    assert_eq!(record["target_protocol"], "anthropic", "{record}");
    assert_eq!(record["json_path"], "$.text.format.description", "{record}");
    assert_eq!(
        record["canonical_value"], "source-only schema description",
        "{record}"
    );
    assert_eq!(
        record["source_value"], "source-only schema description",
        "{record}"
    );

    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn capture_node_preconnection_matches_responses_http_success_and_failure() {
    let _test_guard = TEST_LOCK.lock().await;
    // This case counts upstream attempts, so the Chat Process continuation
    // must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-node01-compare");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::new();
    let valid =
        json!({"model":"client-test","input":"hello","metadata":{"client_field":"preserve"}});
    let captured_valid = routecodex_v3_runtime::operation_runner::execute_v3_operation_runner_request_capture_client_json(valid.clone())
        .expect("capture valid request");
    assert_eq!(captured_valid, valid);
    let original = client.post(&endpoint).json(&valid).send().await.unwrap();
    let projected = client
        .post(&endpoint)
        .json(&captured_valid)
        .send()
        .await
        .unwrap();
    assert_eq!(original.status(), projected.status());
    let original_body: Value = original.json().await.unwrap();
    let projected_body: Value = projected.json().await.unwrap();
    assert_eq!(original_body["output_text"], projected_body["output_text"]);
    assert_eq!(
        captures.recv().await.unwrap().body,
        captures.recv().await.unwrap().body
    );

    let invalid = json!([]);
    let captured_invalid = routecodex_v3_runtime::operation_runner::execute_v3_operation_runner_request_capture_client_json(invalid.clone())
        .expect("capture preserves invalid protocol shape");
    assert_eq!(captured_invalid, invalid);
    let original = client.post(&endpoint).json(&invalid).send().await;
    let projected = client.post(&endpoint).json(&captured_invalid).send().await;
    assert!(
        original.is_err() && projected.is_err(),
        "both invalid shapes must close without a client error"
    );

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

fn p6_manifest_with_isolated_provider_capacity(
    provider_base_url: &str,
    max_in_flight: u32,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let mut manifest = p6_manifest(free_port(), free_port(), provider_base_url);
    let alias = format!("capacity-{}", manifest.servers["a"].port);
    let provider = manifest.providers.get_mut("test").unwrap();
    provider.auth.entries[0].alias = alias.clone();
    provider.concurrency = Some(routecodex_v3_config::V3ProviderConcurrencyAuthoringConfig {
        max_in_flight,
        acquire_timeout_ms: 60_000,
        stale_lease_ms: 300_000,
        wait_until_slot: false,
        backoff_ladder_ms: None,
    });
    for pool in manifest
        .route_groups
        .get_mut("default")
        .unwrap()
        .pools
        .values_mut()
    {
        for target in &mut pool.targets {
            target.key = Some(alias.clone());
        }
    }
    manifest
}

fn concurrency_switch_manifest(
    first_url: &str,
    second_url: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let port_a = free_port();
    let port_b = free_port();
    let first_id = format!("concurrency_first_{port_a}");
    let second_id = format!("concurrency_second_{port_a}");
    let providers = [(&first_id, first_url), (&second_id, second_url)]
        .into_iter()
        .map(|(id, url)| {
            format!(
                r#"
[providers.{id}]
type = "responses"
base_url = "{url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_P6_TEST_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 60000, stale_lease_ms = 120000 }}
responses = {{ process = "chat", streaming = "always" }}
[providers.{id}.models.test]
wire_name = "wire-test"
capabilities = ["text", "tools", "vision"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
"#
            )
        })
        .collect::<String>();
    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{HUB_V1_TEST_SERVER_EXECUTION}
{providers}
[forwarders.concurrency]
model = "client-test"
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "{first_id}", model = "test", key = "key", priority = 2 }}, {{ kind = "provider_model", provider = "{second_id}", model = "test", key = "key", priority = 1 }}]
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "forwarder", id = "concurrency", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "concurrency", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn spawn_concurrency_client(
    endpoint: &str,
    session: &str,
) -> tokio::task::JoinHandle<(StatusCode, String)> {
    let endpoint = endpoint.to_string();
    let session = session.to_string();
    tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(endpoint)
            .header("session-id", &session)
            .header("thread-id", &session)
            .json(&json!({"model":"client-test","input":"held","stream":true}))
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.text().await.unwrap())
    })
}

#[tokio::test]
async fn responses_provider_concurrency_is_not_admission_gated() {
    let _test_guard = TEST_LOCK.lock().await;
    // This case counts upstream provider attempts, so the Chat Process
    // continuation must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (first_url, mut first_captures, first_release, first_shutdown) =
        start_controlled_held_upstream().await;
    let (second_url, mut second_captures, second_release, second_shutdown) =
        start_controlled_held_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-concurrency-switch");
    let handle = spawn_v3_server_aggregate(concurrency_switch_manifest(&first_url, &second_url))
        .await
        .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let first = spawn_concurrency_client(&endpoint, "concurrency-first");
    timeout(Duration::from_secs(2), first_captures.recv())
        .await
        .unwrap()
        .unwrap();
    let second = spawn_concurrency_client(&endpoint, "concurrency-second");
    timeout(Duration::from_millis(500), second_captures.recv())
        .await
        .expect("when the first provider is at max_in_flight=1, the second request must immediately route to the second provider")
        .unwrap();
    assert!(
        !first.is_finished(),
        "the first provider must still be held"
    );
    assert!(
        first_captures.try_recv().is_err(),
        "the first provider must not receive a second request while in_flight == max_in_flight"
    );
    first_release.add_permits(1);
    second_release.add_permits(1);
    for task in [first, second] {
        let (status, body) = timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("response.completed"), "{body}");
        assert_responses_sse_delivered_business_text(&body, "held response released");
    }
    let third = spawn_concurrency_client(&endpoint, "concurrency-third");
    timeout(Duration::from_secs(2), first_captures.recv())
        .await
        .expect("once the first provider releases its in-flight slot, the next request must route back to it")
        .unwrap();
    first_release.add_permits(1);
    let (status, body) = timeout(Duration::from_secs(2), third)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("response.completed"), "{body}");
    assert_responses_sse_delivered_business_text(&body, "held response released");
    handle.shutdown().await;
    first_shutdown.send(()).unwrap();
    second_shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_provider_concurrency_waits_when_all_saturated_then_succeeds() {
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    for mode in [
        V3EntryProtocolExecutionMode::Direct,
        V3EntryProtocolExecutionMode::Relay,
    ] {
        let (first_url, mut first_captures, first_release, first_shutdown) =
            start_controlled_held_upstream().await;
        let (second_url, mut second_captures, second_release, second_shutdown) =
            start_controlled_held_upstream().await;
        std::env::set_var("V3_P6_TEST_KEY", "secret-concurrency-wait");
        let mut manifest = concurrency_switch_manifest_with_mode(&first_url, &second_url, mode);
        for provider in manifest.providers.values_mut() {
            if let Some(concurrency) = provider.concurrency.as_mut() {
                concurrency.acquire_timeout_ms = 2000;
            }
        }
        let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
        let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

        // Occupy both providers (max_in_flight = 1 each).
        let first = spawn_concurrency_client(&endpoint, "concurrency-wait-first");
        timeout(Duration::from_secs(2), first_captures.recv())
            .await
            .unwrap()
            .unwrap();
        let second = spawn_concurrency_client(&endpoint, "concurrency-wait-second");
        timeout(Duration::from_secs(2), second_captures.recv())
            .await
            .unwrap()
            .unwrap();

        // Third request arrives while all candidates are saturated; it must wait, not 502.
        let third = spawn_concurrency_client(&endpoint, "concurrency-wait-third");
        sleep(Duration::from_millis(80)).await;
        assert!(
            !third.is_finished(),
            "third request must wait for slot release instead of immediately failing"
        );

        // Release first provider; third request must wake up, route to first, and succeed.
        first_release.add_permits(1);
        let (status, body) = timeout(Duration::from_secs(2), first)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");

        timeout(Duration::from_secs(2), first_captures.recv())
            .await
            .expect("waiting third request must dispatch to first provider once slot is released")
            .unwrap();
        first_release.add_permits(1);
        second_release.add_permits(1);

        for task in [second, third] {
            let (status, body) = timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body.contains("response.completed"), "{body}");
            assert_responses_sse_delivered_business_text(&body, "held response released");
        }

        handle.shutdown().await;
        first_shutdown.send(()).unwrap();
        second_shutdown.send(()).unwrap();
    }
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_provider_concurrency_wait_timeout_returns_502() {
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (first_url, mut first_captures, first_release, first_shutdown) =
        start_controlled_held_upstream().await;
    let (second_url, mut second_captures, second_release, second_shutdown) =
        start_controlled_held_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-concurrency-timeout");
    let mut manifest = concurrency_switch_manifest(&first_url, &second_url);
    for provider in manifest.providers.values_mut() {
        if let Some(concurrency) = provider.concurrency.as_mut() {
            concurrency.acquire_timeout_ms = 80;
        }
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let first = spawn_concurrency_client(&endpoint, "concurrency-timeout-first");
    timeout(Duration::from_secs(2), first_captures.recv())
        .await
        .unwrap()
        .unwrap();
    let second = spawn_concurrency_client(&endpoint, "concurrency-timeout-second");
    timeout(Duration::from_secs(2), second_captures.recv())
        .await
        .unwrap()
        .unwrap();

    // Third request waits ~80ms and then exhausts cleanly without dispatching upstream.
    let third = reqwest::Client::new()
        .post(&endpoint)
        .header("session-id", "concurrency-timeout-third")
        .header("thread-id", "concurrency-timeout-third")
        .json(&json!({"model":"client-test","input":"held","stream":true}))
        .send();
    if let Ok(response) = timeout(Duration::from_secs(2), third)
        .await
        .expect("third request must time out after acquire_timeout_ms")
    {
        let status = response.status();
        let body_res = response.text().await;
        assert!(
            status == StatusCode::BAD_GATEWAY || body_res.is_err(),
            "expected 502 or transport termination after concurrency wait timeout, got status={status} body={body_res:?}"
        );
    }
    assert!(
        first_captures.try_recv().is_err() && second_captures.try_recv().is_err(),
        "timed-out request must not dispatch to saturated upstreams"
    );

    first_release.add_permits(1);
    second_release.add_permits(1);
    for task in [first, second] {
        let (status, body) = timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    handle.shutdown().await;
    first_shutdown.send(()).unwrap();
    second_shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

fn local_wait_single_provider_manifest(
    url: &str,
    max_in_flight: u32,
    acquire_timeout_ms: u64,
    backoff_ladder_toml: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let port_a = free_port();
    let port_b = free_port();
    let provider_id = format!("local_omlx_{port_a}");
    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{HUB_V1_TEST_SERVER_EXECUTION}
[providers.{provider_id}]
type = "responses"
base_url = "{url}"
default_model = "test"
local = true
request_timeout_ms = 30000
sse_first_frame_timeout_ms = 30000
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "V3_P6_TEST_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
concurrency = {{ max_in_flight = {max_in_flight}, acquire_timeout_ms = {acquire_timeout_ms}, stale_lease_ms = 120000, wait_until_slot = true{backoff_ladder_toml} }}
responses = {{ process = "chat", streaming = "always" }}
[providers.{provider_id}.models.test]
wire_name = "wire-test"
capabilities = ["text", "tools", "vision"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[forwarders.local_fwd]
model = "client-test"
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "{provider_id}", model = "test", key = "key1", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "local_fwd", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn minimal_responses_sse_ok(text: &str) -> String {
    let created = json!({"type":"response.created","response":{"id":"resp_local","object":"response","status":"in_progress","model":"wire-test","output":[]}});
    let item_added = json!({"type":"response.output_item.added","output_index":0,"item":{"id":"msg_1","type":"message","role":"assistant","status":"in_progress","content":[]}});
    let part_added = json!({"type":"response.content_part.added","item_id":"msg_1","output_index":0,"content_index":0,"part":{"type":"output_text","text":""}});
    let delta = json!({"type":"response.output_text.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":text});
    let done_text = json!({"type":"response.output_text.done","item_id":"msg_1","output_index":0,"content_index":0,"text":text});
    let completed = json!({"type":"response.completed","response":{"id":"resp_local","object":"response","status":"completed","model":"wire-test","output":[{"id":"msg_1","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":text}]}]}});
    format!(
        "event: response.created\ndata: {created}\n\n\
         event: response.output_item.added\ndata: {item_added}\n\n\
         event: response.content_part.added\ndata: {part_added}\n\n\
         event: response.output_text.delta\ndata: {delta}\n\n\
         event: response.output_text.done\ndata: {done_text}\n\n\
         event: response.completed\ndata: {completed}\n\n"
    )
}

#[tokio::test]
async fn local_provider_fifo_wait_queues_beyond_acquire_timeout_and_caps_in_flight() {
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_P6_TEST_KEY", "secret-local-fifo");

    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let max_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = Router::new().route(
        "/responses",
        post({
            let active = Arc::clone(&active);
            let max_seen = Arc::clone(&max_seen);
            move || {
                let active = Arc::clone(&active);
                let max_seen = Arc::clone(&max_seen);
                async move {
                    let cur = active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    max_seen.fetch_max(cur, std::sync::atomic::Ordering::SeqCst);
                    sleep(Duration::from_millis(80)).await;
                    active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        minimal_responses_sse_ok("local fifo ok"),
                    )
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // acquire_timeout_ms = 50 is shorter than even a single 80ms request;
    // wait_until_slot = true must queue all 8 requests in FIFO order without failing.
    let manifest = local_wait_single_provider_manifest(&url, 2, 50, "");
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let mut tasks = Vec::new();
    for i in 0..8 {
        tasks.push(spawn_concurrency_client(
            &endpoint,
            &format!("local-fifo-session-{i}"),
        ));
    }
    for (i, task) in tasks.into_iter().enumerate() {
        let (status, body) = timeout(Duration::from_secs(5), task)
            .await
            .unwrap_or_else(|_| panic!("request {i} timed out waiting in local FIFO queue"))
            .unwrap();
        assert_eq!(status, StatusCode::OK, "request {i}: {body}");
        assert!(body.contains("response.completed"), "request {i}: {body}");
    }
    assert!(
        max_seen.load(std::sync::atomic::Ordering::SeqCst) <= 2,
        "local provider must never exceed max_in_flight=2, saw {}",
        max_seen.load(std::sync::atomic::Ordering::SeqCst)
    );

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn local_provider_overload_backoff_escalates_recovers_and_resets_on_success() {
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_P6_TEST_KEY", "secret-local-backoff");

    let call_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let timestamps = Arc::new(std::sync::Mutex::new(Vec::<std::time::Instant>::new()));
    let app = Router::new().route(
        "/responses",
        post({
            let call_count = Arc::clone(&call_count);
            let timestamps = Arc::clone(&timestamps);
            move || {
                let call_count = Arc::clone(&call_count);
                let timestamps = Arc::clone(&timestamps);
                async move {
                    let n = call_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    timestamps.lock().unwrap().push(std::time::Instant::now());
                    // Attempts 1, 2 -> 429; attempt 3 -> 200 (success resets ordinal);
                    // attempt 4 -> 429; attempt 5 -> 200.
                    if matches!(n, 1 | 2 | 4) {
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            r#"{"error":{"message":"local overloaded","type":"rate_limit_error"}}"#
                                .to_string(),
                        )
                    } else {
                        (
                            StatusCode::OK,
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            minimal_responses_sse_ok("recovered"),
                        )
                    }
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let manifest =
        local_wait_single_provider_manifest(&url, 4, 5000, ", backoff_ladder_ms = [40, 80, 140]");
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let (status1, body1) = timeout(
        Duration::from_secs(5),
        spawn_concurrency_client(&endpoint, "local-backoff-1"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(status1, StatusCode::OK, "{body1}");
    assert!(body1.contains("response.completed"), "{body1}");

    let (status2, body2) = timeout(
        Duration::from_secs(5),
        spawn_concurrency_client(&endpoint, "local-backoff-2"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(status2, StatusCode::OK, "{body2}");
    assert!(body2.contains("response.completed"), "{body2}");

    let ts = timestamps.lock().unwrap().clone();
    assert_eq!(
        ts.len(),
        5,
        "expected 5 upstream attempts, got {}",
        ts.len()
    );
    let gap_1_2 = ts[1].duration_since(ts[0]);
    let gap_2_3 = ts[2].duration_since(ts[1]);
    let gap_4_5 = ts[4].duration_since(ts[3]);
    assert!(
        gap_1_2 >= Duration::from_millis(30),
        "first overload backoff should wait ~40ms, got {gap_1_2:?}"
    );
    assert!(
        gap_2_3 >= Duration::from_millis(65),
        "second overload backoff should escalate to ~80ms, got {gap_2_3:?}"
    );
    assert!(
        gap_4_5 >= Duration::from_millis(30) && gap_4_5 < Duration::from_millis(120),
        "after success reset, overload backoff should reset to ~40ms (not 140ms), got {gap_4_5:?}"
    );

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

fn concurrency_switch_manifest_with_mode(
    first_url: &str,
    second_url: &str,
    execution_mode: V3EntryProtocolExecutionMode,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let mut manifest = concurrency_switch_manifest(first_url, second_url);
    for provider in manifest.providers.values_mut() {
        if let Some(health) = provider.health.as_mut() {
            health.enabled = true;
        }
    }
    match execution_mode {
        V3EntryProtocolExecutionMode::Direct => {}
        V3EntryProtocolExecutionMode::Relay => {
            let binding = manifest
                .hub_v1
                .as_mut()
                .expect("concurrency fixture must declare hub_v1")
                .entry_protocol_bindings
                .iter_mut()
                .find(|binding| binding.entry_protocol == "responses")
                .expect("concurrency fixture must declare the Responses binding");
            binding.execution_mode = V3EntryProtocolExecutionMode::Relay;
            binding.protocol_profile_owner = "v3.hub_relay_runtime_closeout".to_string();
            binding.forbidden_reentry_behavior = "Responses endpoint must enter Hub Relay runtime and must not fall through to Direct/P6 or pending runtime.".to_string();
            binding.runtime_owner_symbol =
                Some("execute_v3_responses_relay_runtime_with_default_transport".to_string());
            binding.runtime_owner_path = Some(
                "v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_runtime.rs".to_string(),
            );
        }
        _ => panic!("concurrency typed-source red tests require Direct or Relay mode"),
    }
    manifest
}

async fn wait_for_concurrency_failure_source(samples_root: &std::path::Path) -> Value {
    for _ in 0..200 {
        if let Ok(entries) = fs::read_dir(samples_root) {
            for entry in entries.flatten() {
                let path = entry.path().join("provider-failed-attempts.json");
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(evidence) = serde_json::from_str::<Value>(&raw) {
                        return evidence;
                    }
                }
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
    panic!("provider failure source evidence must appear under {samples_root:?}");
}

#[derive(Clone, Copy, Debug)]
struct ProviderHttpStatusCase {
    status: StatusCode,
    body_type: &'static str,
}

const PROVIDER_HTTP_STATUS_CASES: [ProviderHttpStatusCase; 3] = [
    ProviderHttpStatusCase {
        status: StatusCode::BAD_REQUEST,
        body_type: "invalid_request_error",
    },
    ProviderHttpStatusCase {
        status: StatusCode::TOO_MANY_REQUESTS,
        body_type: "rate_limit_error",
    },
    ProviderHttpStatusCase {
        status: StatusCode::SERVICE_UNAVAILABLE,
        body_type: "server_error",
    },
];

async fn wait_for_provider_http_status_failure_source(
    samples_root: &std::path::Path,
    status: u16,
) -> Value {
    for _ in 0..200 {
        if let Ok(entries) = fs::read_dir(samples_root) {
            for entry in entries.flatten() {
                let path = entry.path().join("provider-failed-attempts.json");
                if let Ok(raw) = fs::read_to_string(&path) {
                    if let Ok(evidence) = serde_json::from_str::<Value>(&raw) {
                        let matches = evidence["attempts"].as_array().is_some_and(|attempts| {
                            attempts.iter().any(|attempt| {
                                attempt["provider_status"].as_u64() == Some(status as u64)
                            })
                        });
                        if matches {
                            return evidence;
                        }
                    }
                }
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
    panic!("provider HTTP {status} failure evidence must appear under {samples_root:?}");
}

fn provider_http_status_case_body(case: ProviderHttpStatusCase) -> Vec<u8> {
    format!(
        r#"{{"error":{{"type":"{}","message":"controlled {}"}}}}"#,
        case.body_type,
        case.status.as_u16()
    )
    .into_bytes()
}

fn assert_provider_http_status_failure_evidence(
    evidence: &Value,
    case: ProviderHttpStatusCase,
    expected_body: &[u8],
) {
    let status = case.status.as_u16();
    let attempts = evidence["attempts"]
        .as_array()
        .unwrap_or_else(|| panic!("failure evidence must carry attempts: {evidence}"));
    let attempt = attempts
        .iter()
        .find(|attempt| attempt["provider_status"].as_u64() == Some(status as u64))
        .unwrap_or_else(|| panic!("missing HTTP {status} attempt: {evidence}"));
    assert_eq!(attempt["status"], status, "{attempt}");
    assert_eq!(attempt["provider_status"], status, "{attempt}");
    assert_eq!(
        attempt["diagnostic_source"]["code"],
        format!("provider_http_{status}"),
        "{attempt}"
    );
    assert_eq!(
        attempt["external_error_code"],
        format!("HTTP_{status}"),
        "{attempt}"
    );
    assert_eq!(
        attempt["diagnostic_source"]["external_error"]["code"],
        format!("HTTP_{status}"),
        "{attempt}"
    );
    assert_eq!(
        attempt["diagnostic_source"]["external_error"]["status"], status,
        "{attempt}"
    );
    assert_eq!(
        attempt["failed_attempt_evidence"]["provider_response"]["status"], status,
        "{attempt}"
    );
    assert_eq!(
        attempt["failed_attempt_evidence"]["provider_response"]["body"]["bytes"],
        json!(expected_body),
        "provider body must stay in typed diagnostics: {attempt}"
    );
    let retained_body: Value = serde_json::from_slice(expected_body).unwrap();
    assert_eq!(retained_body["error"]["type"], case.body_type, "{attempt}");
}

async fn assert_provider_http_status_request_record(
    home: &std::path::Path,
    port: u16,
    case: ProviderHttpStatusCase,
) {
    let status = case.status.as_u16();
    let path = home
        .join(".rcc")
        .join("logs")
        .join(format!("server-v3-{port}.request-records.jsonl"));
    for _ in 0..200 {
        if let Ok(content) = fs::read_to_string(&path) {
            for line in content.lines().filter(|line| !line.trim().is_empty()) {
                let envelope: Value = serde_json::from_str(line).unwrap();
                let row = &envelope["row"];
                if row["event_type"] == "request.provider_attempt_failed"
                    && row["meta"]["provider_status"].as_u64() == Some(status as u64)
                {
                    assert_eq!(
                        row["meta"]["error_category"],
                        format!("provider_http_{status}"),
                        "the request record must use the real provider HTTP status: {row}"
                    );
                    assert!(
                        row["meta"]["error_detail"]
                            .as_str()
                            .is_some_and(|detail| !detail.trim().is_empty()),
                        "the typed provider failure detail remains diagnostic evidence: {row}"
                    );
                    assert_eq!(
                        row["meta"]["observed_error"]["external_error_status"], status,
                        "the observed attempt keeps the real provider HTTP status: {row}"
                    );
                    return;
                }
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "provider HTTP {status} attempt row must appear in request records at {}",
        path.display()
    );
}

#[tokio::test]
async fn responses_direct_provider_http_400_429_503_status_classification_public_gate() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("35aa0d1-direct-status-classification");

    for case in PROVIDER_HTTP_STATUS_CASES {
        let expected_body = provider_http_status_case_body(case);
        let (failure_base_url, mut failure_captures, failure_shutdown) =
            start_controlled_terminal_upstream_with_body(
                case.status,
                "application/json",
                expected_body.clone(),
            )
            .await;
        let (success_base_url, mut success_captures, success_shutdown) =
            start_controlled_upstream().await;
        std::env::set_var("V3_35AA_DIRECT_FAIL_KEY", "secret-direct-fail");
        std::env::set_var("V3_35AA_DIRECT_OK_KEY", "secret-direct-ok");
        let manifest = p6_reselection_manifest(
            free_port(),
            free_port(),
            &failure_base_url,
            &success_base_url,
            "V3_35AA_DIRECT_FAIL_KEY",
            "V3_35AA_DIRECT_OK_KEY",
        );
        let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
        let port = handle.listeners[0].addr.port();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let response = client
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .json(&json!({
                "model": "client-test",
                "input": format!("direct status {}", case.status),
                "stream": false
            }))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "healthy direct candidate must complete after HTTP {}: {error}",
                    case.status
                )
            });
        assert_eq!(response.status(), StatusCode::OK, "{case:?}");
        let response_body: Value = response.json().await.unwrap();
        assert_eq!(response_body["output_text"], "ok", "{response_body}");
        assert_eq!(response_body["status"], "completed", "{response_body}");
        assert!(response_body.get("error").is_none(), "{response_body}");

        let failure_capture = timeout(Duration::from_secs(5), failure_captures.recv())
            .await
            .expect("the declared failing candidate must receive the original request")
            .unwrap();
        assert_eq!(failure_capture.body["model"], "wire-first");
        let success_capture = timeout(Duration::from_secs(5), success_captures.recv())
            .await
            .expect("the healthy candidate must continue the original request")
            .unwrap();
        assert_eq!(success_capture.body["model"], "wire-second");
        assert_eq!(success_capture.body["input"], failure_capture.body["input"]);
        assert!(
            timeout(Duration::from_millis(100), failure_captures.recv())
                .await
                .is_err(),
            "a failed provider must not be retried for HTTP {}",
            case.status
        );

        let evidence = wait_for_provider_http_status_failure_source(
            &home_guard.codex_samples_root(port),
            case.status.as_u16(),
        )
        .await;
        assert_provider_http_status_failure_evidence(&evidence, case, &expected_body);
        assert_provider_http_status_request_record(&home_guard.path, port, case).await;

        handle.shutdown().await;
        failure_shutdown.send(()).unwrap();
        success_shutdown.send(()).unwrap();
        std::env::remove_var("V3_35AA_DIRECT_FAIL_KEY");
        std::env::remove_var("V3_35AA_DIRECT_OK_KEY");
    }
}

fn responses_relay_openai_chat_status_manifest(
    port_a: u16,
    port_b: u16,
    failure_base_url: &str,
    success_base_url: Option<&str>,
    residence_timeout_ms: u64,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let direct_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" }"#;
    let relay_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "relay", protocol_profile_owner = "v3.hub_relay_runtime_closeout", implemented = true, forbidden_reentry_behavior = "Responses endpoint must enter Hub Relay runtime and must not fall through to Direct/P6 or pending runtime.", runtime_owner_symbol = "execute_v3_responses_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_runtime.rs" }"#;
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION.replace(direct_binding, relay_binding);
    let success_provider = success_base_url.map_or(String::new(), |base_url| {
        format!(
            r#"
[providers.relay_ok]
type = "openai_chat"
base_url = "{base_url}"
default_model = "relay-ok"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_35AA_RELAY_OK_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.relay_ok.models.relay-ok]
wire_name = "wire-relay-ok"
"#
        )
    });
    let targets = if success_base_url.is_some() {
        "{ kind = \"provider_model\", provider = \"relay_fail\", model = \"relay-fail\", key = \"key\", priority = 2 }, { kind = \"provider_model\", provider = \"relay_ok\", model = \"relay-ok\", key = \"key\", priority = 1 }"
    } else {
        "{ kind = \"provider_model\", provider = \"relay_fail\", model = \"relay-fail\", key = \"key\", priority = 1 }"
    };
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{HUB_V1_TEST_SERVER_EXECUTION}
[servers.a.execution.attempt_store]
residence_timeout_ms = {residence_timeout_ms}
[servers.b.execution.attempt_store]
residence_timeout_ms = {residence_timeout_ms}
[providers.relay_fail]
type = "openai_chat"
base_url = "{failure_base_url}"
default_model = "relay-fail"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_35AA_RELAY_FAIL_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.relay_fail.models.relay-fail]
wire_name = "wire-relay-fail"
{success_provider}
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 128 }}
[forwarders.relay_status]
model = "client-test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [{targets}]
[route_groups.default.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, models = ["client-test"] }}
targets = [{{ kind = "forwarder", id = "relay_status", priority = 1 }}]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "relay_status", priority = 1 }}]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn rename_manifest_provider(
    manifest: &mut routecodex_v3_config::V3Config05ManifestPublished,
    old_id: &str,
    new_id: &str,
) {
    let mut provider = manifest
        .providers
        .remove(old_id)
        .unwrap_or_else(|| panic!("manifest must declare provider {old_id}"));
    provider.id = new_id.to_string();
    manifest.providers.insert(new_id.to_string(), provider);
    for group in manifest.route_groups.values_mut() {
        for pool in group.pools.values_mut() {
            for target in &mut pool.targets {
                if target.provider.as_deref() == Some(old_id) {
                    target.provider = Some(new_id.to_string());
                }
            }
        }
    }
    for forwarder in manifest.forwarders.values_mut() {
        for target in &mut forwarder.targets {
            if target.provider.as_deref() == Some(old_id) {
                target.provider = Some(new_id.to_string());
            }
        }
    }
}

#[tokio::test]
async fn responses_relay_openai_chat_provider_http_400_429_503_status_classification_public_gate() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("35aa0d1-relay-status-classification");

    for case in PROVIDER_HTTP_STATUS_CASES {
        let expected_body = provider_http_status_case_body(case);
        let (failure_base_url, mut failure_captures, failure_shutdown) =
            start_controlled_terminal_upstream_with_body(
                case.status,
                "application/json",
                expected_body.clone(),
            )
            .await;
        let (success_base_url, mut success_captures, success_shutdown) =
            start_controlled_openai_chat_upstream().await;
        std::env::set_var("V3_35AA_RELAY_FAIL_KEY", "secret-relay-fail");
        std::env::set_var("V3_35AA_RELAY_OK_KEY", "secret-relay-ok");
        let mut manifest = responses_relay_openai_chat_status_manifest(
            free_port(),
            free_port(),
            &failure_base_url,
            Some(&success_base_url),
            2_000,
        );
        rename_manifest_provider(
            &mut manifest,
            "relay_fail",
            &format!("relay_fail_{}", case.status.as_u16()),
        );
        rename_manifest_provider(
            &mut manifest,
            "relay_ok",
            &format!("relay_ok_{}", case.status.as_u16()),
        );
        let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
        let port = handle.listeners[0].addr.port();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let response = client
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .json(&json!({
                "model": "client-test",
                "input": format!("relay status {}", case.status.as_u16()),
                "stream": false
            }))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "healthy Relay candidate must complete after HTTP {}: {error}",
                    case.status.as_u16()
                )
            });
        assert_eq!(response.status(), StatusCode::OK, "{case:?}");
        let response_bytes = response.bytes().await.unwrap();
        assert!(
            !response_bytes
                .windows(expected_body.len())
                .any(|window| window == expected_body),
            "provider error body must not reach the client for {case:?}"
        );
        let response_body: Value = serde_json::from_slice(&response_bytes).unwrap();
        assert_eq!(
            response_body["output_text"], "controlled chat JSON",
            "{response_body}"
        );
        assert_eq!(response_body["status"], "completed", "{response_body}");
        assert!(response_body.get("error").is_none(), "{response_body}");

        let failure_capture = timeout(Duration::from_secs(5), failure_captures.recv())
            .await
            .expect("the declared failing Relay candidate must receive the original request")
            .unwrap();
        assert_eq!(failure_capture.body["model"], "wire-relay-fail");
        assert_eq!(
            failure_capture.body["messages"],
            json!([{
                "role": "user",
                "content": format!("relay status {}", case.status.as_u16())
            }]),
            "Relay wire messages must preserve the original client input"
        );
        let success_capture = timeout(Duration::from_secs(5), success_captures.recv())
            .await
            .expect("the healthy Relay candidate must continue the original request")
            .unwrap();
        assert_eq!(success_capture.body["model"], "wire-relay-ok");
        assert_eq!(
            success_capture.body["messages"],
            failure_capture.body["messages"]
        );
        assert!(
            timeout(Duration::from_millis(100), failure_captures.recv())
                .await
                .is_err(),
            "a failed Relay provider must not be retried for HTTP {}",
            case.status.as_u16()
        );

        let evidence = wait_for_provider_http_status_failure_source(
            &home_guard.codex_samples_root(port),
            case.status.as_u16(),
        )
        .await;
        assert_provider_http_status_failure_evidence(&evidence, case, &expected_body);
        assert_provider_http_status_request_record(&home_guard.path, port, case).await;

        handle.shutdown().await;
        failure_shutdown.send(()).unwrap();
        success_shutdown.send(()).unwrap();
        std::env::remove_var("V3_35AA_RELAY_FAIL_KEY");
        std::env::remove_var("V3_35AA_RELAY_OK_KEY");
    }
}

#[tokio::test]
async fn responses_same_listener_same_session_admits_independent_requests() {
    run_matching_identity_independence("session-overlap", "conversation-overlap").await;
}

#[tokio::test]
async fn responses_independent_matching_identity_session_only() {
    run_matching_identity_independence("session-overlap", "conversation-other").await;
}

#[tokio::test]
async fn responses_independent_matching_identity_conversation_only() {
    run_matching_identity_independence("session-other", "conversation-overlap").await;
}

async fn run_matching_identity_independence(second_session: &str, second_conversation: &str) {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, release, shutdown) =
        start_controlled_held_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-session-admission");
    let mut manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    pool_empty_recovery_blackbox::use_native_direct_responses(&mut manifest);
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let request = json!({"model":"client-test","input":"held","stream":true});

    let first_client = client.clone();
    let first_endpoint = endpoint.clone();
    let first_request = request.clone();
    let first_task = tokio::spawn(async move {
        first_client
            .post(first_endpoint)
            .header("accept", "text/event-stream")
            .header("session-id", "session-overlap")
            .header("thread-id", "conversation-overlap")
            .json(&first_request)
            .send()
            .await
            .unwrap()
    });
    captures.recv().await.expect("first provider request");

    let second_client = client.clone();
    let second_endpoint = endpoint.clone();
    let second_request = request.clone();
    let second_session = second_session.to_string();
    let second_conversation = second_conversation.to_string();
    let mut second_task = tokio::spawn(async move {
        let response = second_client
            .post(second_endpoint)
            .header("accept", "text/event-stream")
            .header("session-id", second_session)
            .header("thread-id", second_conversation)
            .json(&second_request)
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        (status, body)
    });
    timeout(Duration::from_millis(700), captures.recv())
        .await
        .expect(
            "the same session must not block another independent request before provider selection",
        )
        .expect("second independent provider request must arrive while the first is held");
    assert!(timeout(Duration::from_millis(100), &mut second_task)
        .await
        .is_err());

    release.add_permits(2);
    let first = timeout(Duration::from_secs(2), first_task)
        .await
        .expect("first response headers must arrive after provider release")
        .expect("first request task must not panic");
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = first.text().await.unwrap();
    assert_responses_sse_delivered_business_text(&first_body, "held response released");
    let (status, body) = timeout(Duration::from_secs(2), second_task)
        .await
        .expect("second independent request must complete after its provider release")
        .expect("second request task must not panic");
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("request_in_flight"));
    assert_responses_sse_delivered_business_text(&body, "held response released");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_same_session_waiter_obeys_maintenance_after_active_body_finishes() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home = TestHomeGuard::new("maintenance-session-waiter");
    // This case counts upstream attempts, so the Chat Process continuation
    // must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (base_url, mut captures, release, shutdown) = start_controlled_held_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-maintenance-session");
    let handle = spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &base_url))
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let request = json!({"model":"client-test", "input":"held", "stream":true});
    let first_client = client.clone();
    let first_endpoint = endpoint.clone();
    let first_request = request.clone();
    let first = tokio::spawn(async move {
        let response = first_client
            .post(first_endpoint)
            .header("session-id", "maintenance-session")
            .json(&first_request)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.text().await.unwrap()
    });
    timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    let preparation = timeout(Duration::from_secs(2), handle.prepare_exec_attempt())
        .await
        .expect("exec preparation must not wait for the held business response")
        .unwrap();
    let mut queued = Box::pin(async {
        let response = client
            .post(&endpoint)
            .header("session-id", "maintenance-session")
            .json(&request)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.text().await.unwrap())
    });
    assert!(timeout(Duration::from_millis(100), &mut queued)
        .await
        .is_err());
    release.add_permits(1);
    let first_body = timeout(Duration::from_secs(5), first)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_body.matches("event: response.completed").count(), 1);
    assert_responses_sse_delivered_business_text(&first_body, "held response released");
    // Only explicit maintenance pauses dispatch. The first response finishing
    // must not let a new request escape that maintenance owner.
    assert!(timeout(Duration::from_millis(100), &mut queued)
        .await
        .is_err());
    assert!(
        captures.try_recv().is_err(),
        "independent request escaped maintenance"
    );
    drop(preparation);
    tokio::select! {
        result = &mut queued => panic!("provider body is held: {result:?}"),
        captured = captures.recv() => { captured.unwrap(); }
        _ = sleep(Duration::from_secs(5)) => panic!("cancelled maintenance did not resume session waiter"),
    }
    release.add_permits(1);
    let (status, body) = timeout(Duration::from_secs(5), queued).await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.matches("event: response.completed").count(), 1);
    assert_responses_sse_delivered_business_text(&body, "held response released");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_keepalive_next_request_waits_for_maintenance_cancellation() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home = TestHomeGuard::new("maintenance-keepalive");
    // This case counts upstream attempts, so the Chat Process continuation
    // must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-maintenance-keepalive");
    let handle = spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &base_url))
        .await
        .unwrap();
    let mut socket = TcpStream::connect(handle.listeners[0].addr).await.unwrap();
    let body = json!({"model":"client-test", "input":"keepalive", "stream":false}).to_string();
    let request = format!(
        "POST /v1/responses HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let first = timeout(
        Duration::from_secs(5),
        read_raw_business_response(&mut socket),
    )
    .await
    .unwrap();
    assert!(first.starts_with(b"HTTP/1.1 200"));
    assert!(String::from_utf8(first).unwrap().contains("resp_json"));
    captures.recv().await.unwrap();
    let preparation = handle.prepare_exec_attempt().await.unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    assert!(timeout(Duration::from_millis(100), captures.recv())
        .await
        .is_err());
    drop(preparation);
    let second = timeout(
        Duration::from_secs(5),
        read_raw_business_response(&mut socket),
    )
    .await
    .unwrap();
    assert!(second.starts_with(b"HTTP/1.1 200"));
    assert!(String::from_utf8(second).unwrap().contains("resp_json"));
    captures.recv().await.unwrap();
    drop(socket);
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

// Read one actual HTTP response without closing the socket. Business bodies
// can use chunked framing because their activity permit follows a body stream.
async fn read_raw_business_response(socket: &mut TcpStream) -> Vec<u8> {
    async fn read_line(socket: &mut TcpStream) -> Vec<u8> {
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            line.push(socket.read_u8().await.unwrap());
        }
        line
    }
    let mut wire = Vec::new();
    while !wire.ends_with(b"\r\n\r\n") {
        wire.extend(read_line(socket).await);
    }
    let head = String::from_utf8(wire.clone())
        .unwrap()
        .to_ascii_lowercase();
    if head.contains("transfer-encoding: chunked") {
        loop {
            let size = read_line(socket).await;
            let size = String::from_utf8(size).unwrap();
            let size = usize::from_str_radix(size.trim().split(';').next().unwrap(), 16).unwrap();
            if size == 0 {
                // Consume trailers through their empty line, leaving the next
                // response untouched on this same keepalive connection.
                while read_line(socket).await != b"\r\n" {}
                return wire;
            }
            let start = wire.len();
            wire.resize(start + size, 0);
            socket.read_exact(&mut wire[start..]).await.unwrap();
            let mut crlf = [0; 2];
            socket.read_exact(&mut crlf).await.unwrap();
            assert_eq!(crlf, *b"\r\n");
        }
    }
    let length = head
        .lines()
        .find_map(|line| {
            line.strip_prefix("content-length:")
                .map(|value| value.trim().parse::<usize>().unwrap())
        })
        .expect("keepalive response must declare chunked framing or Content-Length");
    let start = wire.len();
    wire.resize(start + length, 0);
    socket.read_exact(&mut wire[start..]).await.unwrap();
    wire
}

#[tokio::test]
async fn responses_same_listener_different_session_remains_concurrent() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, release, shutdown) =
        start_controlled_held_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-session-concurrency");
    let handle = spawn_v3_server_aggregate(p6_manifest_with_isolated_provider_capacity(
        &provider_base_url,
        2,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let request = json!({"model":"client-test","input":"held","stream":true});

    let first_client = client.clone();
    let first_endpoint = endpoint.clone();
    let first_request = request.clone();
    let first_task = tokio::spawn(async move {
        first_client
            .post(first_endpoint)
            .header("accept", "text/event-stream")
            .header("session-id", "session-a")
            .header("thread-id", "conversation-a")
            .json(&first_request)
            .send()
            .await
            .unwrap()
    });
    captures.recv().await.expect("first provider request");

    let second_client = client.clone();
    let second_endpoint = endpoint.clone();
    let second_request = request.clone();
    let second_task = tokio::spawn(async move {
        second_client
            .post(second_endpoint)
            .header("accept", "text/event-stream")
            .header("session-id", "session-b")
            .header("thread-id", "conversation-b")
            .json(&second_request)
            .send()
            .await
            .unwrap()
    });
    timeout(Duration::from_secs(2), captures.recv())
        .await
        .expect("different session must reach the provider concurrently")
        .expect("second provider capture must remain open");
    release.add_permits(2);
    let first = timeout(Duration::from_secs(2), first_task)
        .await
        .expect("first response headers must arrive after provider release")
        .expect("first request task must not panic");
    let second = timeout(Duration::from_secs(2), second_task)
        .await
        .expect("different-session response headers must remain concurrent")
        .expect("different-session task must not panic");
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::OK);
    let first_body = first.text().await.unwrap();
    let second_body = second.text().await.unwrap();
    assert_responses_sse_delivered_business_text(&first_body, "held response released");
    assert_responses_sse_delivered_business_text(&second_body, "held response released");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_client_drop_releases_same_session_before_provider_eof() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, release, shutdown) =
        start_controlled_held_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-session-drop");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let listener_addr = handle.listeners[0].addr;
    let request = json!({"model":"client-test","input":"drop","stream":true});
    let request_body = serde_json::to_vec(&request).unwrap();
    let request_head = format!(
        "POST /v1/responses HTTP/1.1\r\nHost: {listener_addr}\r\nAccept: text/event-stream\r\nSession-Id: session-client-drop\r\nThread-Id: conversation-client-drop\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        request_body.len()
    );
    let mut socket = TcpStream::connect(listener_addr).await.unwrap();
    socket.write_all(request_head.as_bytes()).await.unwrap();
    socket.write_all(&request_body).await.unwrap();
    captures.recv().await.expect("first provider request");

    let retry = reqwest::Client::new()
        .post(format!("http://{listener_addr}/v1/responses"))
        .header("accept", "text/event-stream")
        .header("session-id", "session-client-drop")
        .header("thread-id", "conversation-client-drop")
        .json(&request);
    let retry_task = tokio::spawn(async move { retry.send().await.unwrap() });
    timeout(Duration::from_secs(2), captures.recv())
        .await
        .expect("second request must reach upstream before the first client is cancelled")
        .unwrap();
    drop(socket);
    // Release both independent upstream handlers. Cancelling the first client
    // must not cancel the second request or remove its delivery rights.
    release.add_permits(2);
    let response = timeout(Duration::from_secs(3), retry_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = timeout(Duration::from_secs(3), response.text())
        .await
        .unwrap()
        .unwrap();
    assert_responses_sse_delivered_business_text(&body, "held response released");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn p6_responses_endpoint_accepts_image_payload_above_one_mib() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-large-image");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let client = reqwest::Client::new();
    let image_url = format!(
        "data:image/png;base64,iVBORw0KGgoA{}",
        "A".repeat(1_200_000)
    );
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model": "client-test",
            "input": [{
                "role": "user",
                "content": [
                    {"type": "input_text", "text": "Describe this image."},
                    {"type": "input_image", "image_url": image_url}
                ]
            }]
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "V3 must preserve the V2 64MiB HTTP body contract for image-bearing requests"
    );
    let capture = captures.recv().await.unwrap();
    assert!(
        capture.body["input"][0]["content"][1]["image_url"]
            .as_str()
            .is_some_and(|value| value.len() > 1_000_000),
        "provider wire request must retain the original image payload"
    );

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn p6_responses_endpoint_projects_sse_without_materialize_repair() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model": "client-test",
            "input": "hello",
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    let body = response.text().await.unwrap();
    assert!(
        body.contains("event: response.created")
            && body.contains("event: response.in_progress")
            && body.contains("event: response.completed"),
        "relay SSE stream must project created/in_progress/completed frames: {body}"
    );
    assert_responses_sse_delivered_business_text(&body, "controlled SSE response");
    // Responses 客户端帧只由协议终态收口：不得追加 response.done 或 [DONE]。
    assert!(!body.contains("event: response.done"), "{body}");
    assert!(!body.contains("data: [DONE]"), "{body}");
    let capture = captures.recv().await.unwrap();
    assert_eq!(capture.accept.as_deref(), Some("text/event-stream"));
    assert_eq!(capture.body["stream"], true);
    assert_eq!(capture.body["model"], "wire-test");
    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn responses_direct_previous_response_id_is_rejected_after_continuation_removal() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-continuation");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let metadata = json!({
        "session_id":"session-server-a",
        "thread_id":"conversation-server-a",
        "turn_id":"turn-server-1"
    })
    .to_string();
    let first = client
        .post(&endpoint)
        .header("session-id", "session-server-a")
        .header("thread-id", "conversation-server-a")
        .header("x-codex-turn-metadata", &metadata)
        .json(&json!({
            "model":"client-test",
            "input":"use tool",
            "tools":[{"type":"function","name":"lookup"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 200);
    let first_body: Value = first.json().await.unwrap();
    assert_eq!(first_body["id"], "resp_server_remote_1");

    let second = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "previous_response_id":"resp_server_remote_1",
            "input":[{"type":"function_call_output","call_id":"call_server_1","output":"ok"}]
        }))
        .send()
        .await;
    assert!(
        second.is_err(),
        "retired continuation must fail without client error response"
    );

    let handshake_capture = captures.recv().await.unwrap();
    assert_eq!(
        handshake_capture.authorization.as_deref(),
        Some("Bearer secret-p6-continuation")
    );
    let first_capture = captures.recv().await.unwrap();
    assert_eq!(first_capture.body["model"], "wire-test");
    assert_eq!(first_capture.body["type"], "response.create");
    assert!(first_capture.body.get("stream").is_none());
    assert!(first_capture.body.get("background").is_none());
    for body in [&first_capture.body] {
        for forbidden in [
            "session_id",
            "thread_id",
            "provider_id",
            "auth_alias",
            "continuation_owner",
            "capability_revision",
            "routing_group",
        ] {
            assert!(body.get(forbidden).is_none(), "{forbidden}: {body}");
        }
    }
    assert_no_remote_continuation_provider_send(&mut captures).await;

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    let _ = shutdown.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn responses_direct_sse_previous_response_id_is_rejected_after_continuation_removal() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-continuation-sse");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let first = client
        .post(&endpoint)
        .header("session-id", "session-server-sse")
        .header("thread-id", "conversation-server-sse")
        .json(&json!({
            "model":"client-test",
            "stream":true,
            "input":"use tool",
            "tools":[{"type":"function","name":"lookup"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 200);
    assert_eq!(first.headers()["content-type"], "text/event-stream");
    assert!(first.text().await.unwrap().contains("resp_server_remote_1"));

    let second = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test",
            "stream":true,
            "previous_response_id":"resp_server_remote_1",
            "input":[{"type":"function_call_output","call_id":"call_server_1","output":"ok"}]
        }))
        .send()
        .await;
    assert_incomplete_sse_or_no_response(second).await;

    let handshake_capture = captures.recv().await.unwrap();
    assert_eq!(
        handshake_capture.authorization.as_deref(),
        Some("Bearer secret-p6-continuation-sse")
    );
    let first_capture = captures.recv().await.unwrap();
    assert!(first_capture.body.get("stream").is_none());
    assert_control_fields_absent(&first_capture.body);
    assert_no_remote_continuation_provider_send(&mut captures).await;

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    let _ = shutdown.send(());
}

#[tokio::test]
// feature_id: v3.responses_inbound_websocket_proxy
async fn responses_inbound_websocket_requires_beta_upgrade_and_handles_ping() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-handshake");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let http_endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let plain_get = reqwest::Client::new()
        .get(&http_endpoint)
        .header("openai-beta", "responses_websockets=2026-02-06")
        .send()
        .await;
    assert!(
        plain_get.is_err(),
        "invalid upgrade must not receive an error response"
    );

    let ws_endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let missing_beta_error = connect_async(ws_endpoint.clone())
        .await
        .expect_err("missing beta handshake must be rejected");
    assert!(
        !matches!(
            missing_beta_error,
            tokio_tungstenite::tungstenite::Error::Http(_)
        ),
        "invalid beta must close without an HTTP error: {missing_beta_error}"
    );

    let mut request = ws_endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Ping(vec![1_u8, 2_u8, 3_u8]))
        .await
        .unwrap();
    let pong = socket.next().await.unwrap().unwrap();
    assert_eq!(pong, Message::Pong(vec![1_u8, 2_u8, 3_u8]));
    assert!(captures.try_recv().is_err());

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = socket.close(None).await;
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_inbound_websocket_projects_json_completed_event_and_enters_runtime() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-json");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    request.headers_mut().insert(
        "session-id",
        HeaderValue::from_static("session-inbound-json"),
    );
    request
        .headers_mut()
        .insert("thread-id", HeaderValue::from_static("thread-inbound-json"));
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);

    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "test",
                "input": "use tool",
                "tools": [{"type":"function","name":"lookup"}]
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let message = socket.next().await.unwrap().unwrap();
    let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], "response.completed", "{event}");
    assert_eq!(event["response"]["id"], "resp_server_remote_1");
    assert_eq!(event["response"]["output"][0]["type"], "function_call");

    let handshake_capture = captures.recv().await.unwrap();
    assert_eq!(
        handshake_capture.authorization.as_deref(),
        Some("Bearer secret-p6-inbound-ws-json")
    );
    let provider_event = captures.recv().await.unwrap();
    assert_eq!(provider_event.body["type"], "response.create");
    assert_eq!(provider_event.body["model"], "wire-test");
    let projected_input = provider_event.body["input"]
        .as_array()
        .expect("Hub Relay WebSocket request must project canonical input items");
    assert!(projected_input.iter().any(|item| {
        item["role"] == "user"
            && item["content"].as_array().is_some_and(|content| {
                content
                    .iter()
                    .any(|part| part["type"] == "input_text" && part["text"] == "use tool")
            })
    }));
    assert_control_fields_absent(&provider_event.body);

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = socket.close(None).await;
    handle.shutdown().await;
    let _ = shutdown.send(());
}

#[tokio::test]
async fn capture_node_preconnection_matches_responses_websocket_projection() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_url, mut captures, shutdown) = start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-node01-ws-compare");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &provider_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let original = json!({
        "type":"response.create", "model":"test", "input":"use tool",
        "tools":[{"type":"function","name":"lookup"}]
    });
    let captured = routecodex_v3_runtime::operation_runner::execute_v3_operation_runner_request_capture_client_json(original.clone())
        .expect("capture WebSocket JSON frame");
    assert_eq!(captured, original);
    let mut request = endpoint.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    request
        .headers_mut()
        .insert("session-id", HeaderValue::from_static("node01-ws-captured"));
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(captured.to_string()))
        .await
        .unwrap();
    let message = socket.next().await.unwrap().unwrap();
    let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], "response.completed");
    assert_eq!(event["response"]["output"][0]["type"], "function_call");
    let _handshake_capture = captures.recv().await.unwrap();
    let provider_event = captures.recv().await.unwrap();
    assert_eq!(provider_event.body["model"], "wire-test");
    let _ = socket.close(None).await;
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_inbound_websocket_accepts_binary_response_create_payload() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-binary");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);

    socket
        .send(Message::Binary(
            json!({
                "type": "response.create",
                "model": "client-test",
                "input": "binary ok"
            })
            .to_string()
            .into_bytes(),
        ))
        .await
        .unwrap();
    let message = timeout(Duration::from_secs(10), socket.next())
        .await
        .unwrap_or_else(|error| {
            panic!(
                "binary event timeout: {error}; provider capture: {:?}",
                captures.try_recv()
            )
        })
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], "response.completed", "{event}");
    assert_eq!(event["response"]["id"], "resp_server_remote_1");

    let _handshake_capture = captures.recv().await.unwrap();
    let provider_event = captures.recv().await.unwrap();
    assert!(provider_event.body["input"]
        .as_array()
        .is_some_and(|items| {
            items.iter().any(|item| {
                item["role"] == "user"
                    && item["content"].as_array().is_some_and(|content| {
                        content
                            .iter()
                            .any(|part| part["type"] == "input_text" && part["text"] == "binary ok")
                    })
            })
        }));
    assert_control_fields_absent(&provider_event.body);

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = socket.close(None).await;
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_inbound_websocket_projects_sse_runtime_events_as_websocket_frames() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-sse");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    request.headers_mut().insert(
        "session-id",
        HeaderValue::from_static("session-inbound-sse"),
    );
    request
        .headers_mut()
        .insert("thread-id", HeaderValue::from_static("thread-inbound-sse"));
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);

    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "stream": true,
                "input": "use tool",
                "tools": [{"type":"function","name":"lookup"}]
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let event = loop {
        let message = socket.next().await.unwrap().unwrap();
        let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        if event["type"] == "response.completed" {
            break event;
        }
    };
    assert_eq!(event["type"], "response.completed");
    assert_eq!(event["response"]["id"], "resp_server_remote_1");

    let _handshake_capture = captures.recv().await.unwrap();
    let provider_event = captures.recv().await.unwrap();
    assert_eq!(provider_event.body["type"], "response.create");
    assert!(provider_event.body.get("stream").is_none());
    assert_eq!(provider_event.body["model"], "wire-test");
    assert_control_fields_absent(&provider_event.body);

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = socket.close(None).await;
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_inbound_websocket_rejects_malformed_client_event_without_provider_send() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-malformed");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    for invalid_event in [
        "{not-json".to_string(),
        json!({"model": "client-test", "input": "missing type"}).to_string(),
        json!({"type": "response.cancel", "response_id": "resp_bad"}).to_string(),
        json!({
            "type": "response.create",
            "response": {"model": "client-test", "input": "nested shape"}
        })
        .to_string(),
    ] {
        let mut request = endpoint.clone().into_client_request().unwrap();
        request.headers_mut().insert(
            "openai-beta",
            HeaderValue::from_static("responses_websockets=2026-02-06"),
        );
        let (mut socket, handshake) = connect_async(request).await.unwrap();
        assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
        socket.send(Message::Text(invalid_event)).await.unwrap();
        assert_websocket_closes_without_data(&mut socket).await;
        let _ = socket.close(None).await;
    }
    assert!(captures.try_recv().is_err());

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_inbound_websocket_rejects_second_previous_response_id_without_provider_send() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-two-turn");
    let mut continuation_manifest =
        p6_remote_continuation_manifest(free_port(), free_port(), &websocket_v2_url);
    continuation_manifest
        .providers
        .get_mut("test")
        .and_then(|provider| provider.responses.as_mut())
        .expect("remote continuation fixture must publish Responses transport")
        .process = "direct".to_string();
    let handle = spawn_v3_server_aggregate(continuation_manifest)
        .await
        .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    request.headers_mut().insert(
        "session-id",
        HeaderValue::from_static("session-inbound-two-turn"),
    );
    request.headers_mut().insert(
        "thread-id",
        HeaderValue::from_static("thread-inbound-two-turn"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);

    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "input": "use tool",
                "tools": [{"type":"function","name":"lookup"}]
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let first_message = socket.next().await.unwrap().unwrap();
    let first_event: Value = serde_json::from_str(first_message.to_text().unwrap()).unwrap();
    assert_eq!(first_event["type"], "response.completed");
    assert_eq!(first_event["response"]["id"], "resp_server_remote_1");
    assert_eq!(
        first_event["response"]["output"][0]["type"],
        "function_call"
    );

    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "previous_response_id": "resp_server_remote_1",
                "input": [{"type":"function_call_output","call_id":"call_server_1","output":"ok"}]
            })
            .to_string(),
        ))
        .await
        .unwrap();
    assert_websocket_closes_without_data(&mut socket).await;

    let handshake_capture = captures.recv().await.unwrap();
    assert_eq!(
        handshake_capture.authorization.as_deref(),
        Some("Bearer secret-p6-inbound-ws-two-turn")
    );
    let first_capture = captures.recv().await.unwrap();
    assert_eq!(first_capture.body["type"], "response.create");
    assert_control_fields_absent(&first_capture.body);
    assert!(
        timeout(Duration::from_millis(100), captures.recv())
            .await
            .is_err(),
        "second previous_response_id request must fail before provider send"
    );

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = socket.close(None).await;
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_inbound_websocket_scope_mismatch_fails_before_provider_send() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, shutdown) =
        start_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-scope");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut first_request = endpoint.clone().into_client_request().unwrap();
    first_request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    first_request.headers_mut().insert(
        "session-id",
        HeaderValue::from_static("session-inbound-scope-a"),
    );
    first_request.headers_mut().insert(
        "thread-id",
        HeaderValue::from_static("thread-inbound-scope-a"),
    );
    let (mut first_socket, _) = connect_async(first_request).await.unwrap();
    first_socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "input": "use tool",
                "tools": [{"type":"function","name":"lookup"}]
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let first_message = first_socket.next().await.unwrap().unwrap();
    let first_event: Value = serde_json::from_str(first_message.to_text().unwrap()).unwrap();
    assert_eq!(first_event["response"]["id"], "resp_server_remote_1");
    let _ = first_socket.close(None).await;

    let mut second_request = endpoint.into_client_request().unwrap();
    second_request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    second_request.headers_mut().insert(
        "session-id",
        HeaderValue::from_static("session-inbound-scope-b"),
    );
    second_request.headers_mut().insert(
        "thread-id",
        HeaderValue::from_static("thread-inbound-scope-b"),
    );
    let (mut second_socket, _) = connect_async(second_request).await.unwrap();
    second_socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "previous_response_id": "resp_server_remote_1",
                "input": [{"type":"function_call_output","call_id":"call_server_1","output":"ok"}]
            })
            .to_string(),
        ))
        .await
        .unwrap();
    assert_websocket_closes_without_data(&mut second_socket).await;

    let _handshake_capture = captures.recv().await.unwrap();
    let first_capture = captures.recv().await.unwrap();
    assert_eq!(first_capture.body["type"], "response.create");
    assert!(captures.try_recv().is_err());

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = second_socket.close(None).await;
    handle.shutdown().await;
    let _ = shutdown.send(());
}

#[tokio::test]
async fn responses_inbound_websocket_transport_failure_closes_without_fabricated_event() {
    let _test_guard = TEST_LOCK.lock().await;
    let closed_websocket_url = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("ws://{addr}/v1/responses")
    };
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-provider-error");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &closed_websocket_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    let mut second_request = endpoint.as_str().into_client_request().unwrap();
    second_request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut second_socket, second_handshake) = connect_async(second_request).await.unwrap();
    assert_eq!(second_handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "test",
                "input": "hello"
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let message = timeout(Duration::from_secs(30), socket.next())
        .await
        .expect("provider no-response must close the WebSocket");
    assert!(
        !matches!(
            message,
            Some(Ok(Message::Text(_))) | Some(Ok(Message::Binary(_)))
        ),
        "provider no-response must not synthesize an error or completion event"
    );
    second_socket
        .send(Message::Ping(vec![1, 2, 3]))
        .await
        .unwrap();
    let second_message = timeout(Duration::from_secs(3), second_socket.next())
        .await
        .expect("another active WebSocket must remain live")
        .expect("another active WebSocket must not be closed")
        .unwrap();
    assert!(matches!(second_message, Message::Pong(payload) if payload == vec![1, 2, 3]));

    std::env::remove_var("V3_P6_TEST_KEY");
    let _ = socket.close(None).await;
    let _ = second_socket.close(None).await;
    handle.shutdown().await;
}

#[tokio::test]
async fn responses_inbound_websocket_provider_429_reaches_the_client() {
    let _test_guard = TEST_LOCK.lock().await;
    let upstream_body = json!({
        "error": {"type":"rate_limit_error","message":"slow down","param":"upstream"},
        "request_id": "provider-request-429",
        "rate_limit": {"retry_after_seconds": 17}
    });
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::TOO_MANY_REQUESTS,
        "application/json",
        serde_json::to_vec(&upstream_body).unwrap(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-ws-429");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(
            json!({"type":"response.create","model":"client-test","input":"ws 429"}).to_string(),
        ))
        .await
        .unwrap();
    assert_websocket_provider_error(&mut socket, 429, "slow down").await;
    assert_eq!(captures.try_recv().unwrap().body["model"], "wire-test");
    assert!(captures.try_recv().is_err());

    let _ = socket.close(None).await;
    handle.shutdown().await;
    let _ = shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_inbound_websocket_upstream_502_uses_the_error_protocol() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_terminal_upstream(StatusCode::BAD_GATEWAY).await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-ws-502");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(
            json!({"type":"response.create","model":"client-test","input":"ws 502"}).to_string(),
        ))
        .await
        .unwrap();
    assert_websocket_provider_error(&mut socket, 502, "slow down").await;
    assert_eq!(captures.try_recv().unwrap().body["model"], "wire-test");
    assert!(captures.try_recv().is_err());

    handle.shutdown().await;
    let _ = shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_inbound_websocket_binary_provider_error_body_never_reaches_the_client() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::TOO_MANY_REQUESTS,
        "application/octet-stream",
        vec![0xff, 0xfe],
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-ws-binary-error");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(
            json!({"type":"response.create","model":"client-test","input":"ws binary error"})
                .to_string(),
        ))
        .await
        .unwrap();
    assert_websocket_closes_without_data(&mut socket).await;
    assert_eq!(captures.try_recv().unwrap().body["model"], "wire-test");
    assert!(captures.try_recv().is_err());

    handle.shutdown().await;
    let _ = shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_inbound_websocket_client_disconnect_drops_incremental_runtime_stream() {
    let _test_guard = TEST_LOCK.lock().await;
    let (websocket_v2_url, mut captures, provider_closed) =
        start_incremental_controlled_continuation_websocket().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-p6-inbound-ws-disconnect");
    let handle = spawn_v3_server_aggregate(p6_remote_continuation_manifest(
        free_port(),
        free_port(),
        &websocket_v2_url,
    ))
    .await
    .unwrap();
    let endpoint = format!("ws://{}/v1/responses", handle.listeners[0].addr);
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, handshake) = connect_async(request).await.unwrap();
    assert_eq!(handshake.status(), StatusCode::SWITCHING_PROTOCOLS);
    socket
        .send(Message::Text(
            json!({
                "type": "response.create",
                "model": "client-test",
                "stream": true,
                "input": "stream then disconnect"
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let first_message = timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_event: Value = serde_json::from_str(first_message.to_text().unwrap()).unwrap();
    assert_eq!(first_event["type"], "response.created");
    drop(socket);
    timeout(Duration::from_secs(3), provider_closed)
        .await
        .expect("provider websocket must observe client disconnect")
        .unwrap();

    let handshake_capture = captures.recv().await.unwrap();
    assert_eq!(
        handshake_capture.authorization.as_deref(),
        Some("Bearer secret-p6-inbound-ws-disconnect")
    );
    let provider_event = captures.recv().await.unwrap();
    assert_eq!(provider_event.body["type"], "response.create");
    assert_control_fields_absent(&provider_event.body);

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
}

fn assert_control_fields_absent(body: &Value) {
    for forbidden in [
        "session_id",
        "thread_id",
        "provider_id",
        "auth_alias",
        "continuation_owner",
        "capability_revision",
        "routing_group",
    ] {
        assert!(body.get(forbidden).is_none(), "{forbidden}: {body}");
    }
}

#[tokio::test]
async fn issue4aeb668_compat_failure_reselects_later_tier() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("issue4aeb668-compat-evidence");
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_4AEB668_KEY", "controlled-key");
    let mut manifest = p6_reselection_manifest(
        free_port(),
        free_port(),
        "http://127.0.0.1:9/v1",
        &provider_base_url,
        "V3_4AEB668_KEY",
        "V3_4AEB668_KEY",
    );
    let first = manifest.providers.get_mut("first").unwrap();
    first.provider_type = "anthropic".into();
    for interface in first.interfaces.values_mut() {
        interface.provider_type = "anthropic".into();
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model":"client-test", "stream":false,
            "input":[
                {"type":"reasoning", "summary":[{"type":"summary_text","text":"prior thought"}], "encrypted_content":{"opaque":true}},
                {"role":"user","content":"hello"}
            ]
        }))
        .send().await;
    let result = match response {
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap();
            assert_eq!(status, StatusCode::OK, "{body}");
            serde_json::from_str::<Value>(&body).unwrap()
        }
        Err(error) => panic!("compat failure must try the later eligible tier: {error}"),
    };
    assert_eq!(result["output_text"], "ok");
    assert!(result.get("error").is_none());
    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(capture.body["model"], "wire-second");
    let evidence = wait_for_concurrency_failure_source(
        &home_guard.codex_samples_root(handle.listeners[0].addr.port()),
    )
    .await;
    let failure = &evidence["attempts"][0];
    assert_eq!(failure["provider_id"], "first", "{evidence}");
    assert_eq!(failure["status"], 598, "{evidence}");
    assert_eq!(
        failure["diagnostic_source"]["code"], "provider_request_payload_invalid",
        "{evidence}"
    );
    assert!(failure["provider_status"].is_null(), "{evidence}");
    assert_eq!(failure["action"], "switch_provider", "{evidence}");
    assert!(
        failure["next_provider_key"]
            .as_str()
            .unwrap()
            .contains("second"),
        "{evidence}"
    );
    let logs: Value = reqwest::Client::new()
        .get(format!(
            "http://{}/_routecodex/debug/logs",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let events = logs["logs"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["node_id"] == "V3TargetLocalReselected"),
        "retained event nodes: {:?}",
        events
            .iter()
            .map(|event| &event["node_id"])
            .collect::<Vec<_>>()
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event["node_id"] == "V3Router07OpaqueTargetHitOnce")
            .count(),
        1
    );
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_4AEB668_KEY");
}

#[tokio::test]
async fn issue4aeb668_actual_exhaustion_has_no_client_error_payload() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_4AEB668_EXHAUST_KEY", "controlled-key");
    let mut manifest = p6_reselection_manifest(
        free_port(),
        free_port(),
        "http://127.0.0.1:9/v1",
        "http://127.0.0.1:9/v1",
        "V3_4AEB668_EXHAUST_KEY",
        "V3_4AEB668_EXHAUST_KEY",
    );
    manifest
        .forwarders
        .get_mut("responses")
        .unwrap()
        .targets
        .truncate(1);
    let provider = manifest.providers.get_mut("first").unwrap();
    provider.provider_type = "anthropic".into();
    for interface in provider.interfaces.values_mut() {
        interface.provider_type = "anthropic".into();
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let addr = handle.listeners[0].addr;
    for stream in [false, true] {
        let body = serde_json::to_vec(&json!({"model":"client-test", "stream":stream, "input":[
            {"type":"reasoning","summary":[{"type":"summary_text","text":"thought"}],"encrypted_content":{"opaque":true}},
            {"role":"user","content":"hello"}
        ]})).unwrap();
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket.write_all(format!("POST /v1/responses HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        socket.write_all(&body).await.unwrap();
        let mut wire = Vec::new();
        let _ = timeout(Duration::from_secs(10), socket.read_to_end(&mut wire))
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&wire);
        assert!(
            !text.contains("\"error\"")
                && !text.contains("598")
                && !text.contains("response.failed")
                && !text.contains("response.completed")
                && !text.contains("[DONE]"),
            "{text}"
        );
        assert!(
            !wire.ends_with(b"0\r\n\r\n"),
            "exhaustion cannot be a normal empty completion"
        );
    }
    handle.shutdown().await;
    std::env::remove_var("V3_4AEB668_EXHAUST_KEY");
}

#[tokio::test]
async fn p6_provider_failure_reselects_inside_target_without_router_reentry() {
    let _test_guard = TEST_LOCK.lock().await;
    let (failed_provider_base_url, failed_shutdown) = start_controlled_failure_upstream().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_RESELECT_FIRST_KEY", "secret-first");
    std::env::set_var("V3_P6_RESELECT_SECOND_KEY", "secret-second");
    let handle = spawn_v3_server_aggregate(p6_reselection_manifest(
        free_port(),
        free_port(),
        &failed_provider_base_url,
        &provider_base_url,
        "V3_P6_RESELECT_FIRST_KEY",
        "V3_P6_RESELECT_SECOND_KEY",
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","input":"hello"}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let body: Value = serde_json::from_str(&response_body).unwrap();
    assert_eq!(body["id"], "resp_json");
    assert_eq!(body["output_text"], "ok");
    if !body["status"].is_null() {
        assert_eq!(body["status"], "completed");
    }
    if let Some(output) = body["output"].as_array() {
        assert_eq!(output[0]["type"], "output_text");
        assert_eq!(output[0]["text"], "ok");
    }
    let capture = captures.recv().await.unwrap();
    assert_eq!(
        capture.authorization.as_deref(),
        Some("Bearer secret-second")
    );
    assert_eq!(capture.body["model"], "wire-second");

    let logs: Value = client
        .get(format!(
            "http://{}/_routecodex/debug/logs",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let events = logs["logs"].as_array().unwrap();
    let router_hits = events
        .iter()
        .filter(|event| event["node_id"] == "V3Router07OpaqueTargetHitOnce")
        .count();
    assert_eq!(
        router_hits, 1,
        "Target reselection must not re-enter Router"
    );
    assert!(events
        .iter()
        .any(|event| event["node_id"] == "V3TargetLocalReselected"));
    std::env::remove_var("V3_P6_RESELECT_FIRST_KEY");
    std::env::remove_var("V3_P6_RESELECT_SECOND_KEY");
    handle.shutdown().await;
    failed_shutdown.send(()).unwrap();
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_relay_direct_relay_nested_handoff_drains_before_http_projection() {
    assert_nested_handoff_observations(NestedHandoffCase::default()).await;
}

#[tokio::test]
async fn issue4aeb668_nested_trace_published_once() {
    assert_nested_handoff_observations(NestedHandoffCase {
        check_trace: true,
        ..Default::default()
    })
    .await;
}

#[tokio::test]
async fn issue4aeb668_nested_failure_evidence_keeps_all_attempts() {
    assert_nested_handoff_observations(NestedHandoffCase {
        check_failures: true,
        ..Default::default()
    })
    .await;
}

#[tokio::test]
async fn issue4aeb668_nested_final_relay_trace_published_once() {
    assert_nested_handoff_observations(NestedHandoffCase {
        check_trace: true,
        check_failures: true,
        final_relay: true,
        ..Default::default()
    })
    .await;
}

#[tokio::test]
async fn issue4aeb668_nested_sse_keeps_complete_observations() {
    assert_nested_handoff_observations(NestedHandoffCase {
        check_trace: true,
        check_failures: true,
        stream: true,
        ..Default::default()
    })
    .await;
}

#[test]
fn issue4aeb668_nested_exhaustion_keeps_terminal_observations() {
    // Mixed Direct/Relay recovery nests runtime futures for every retry. Give
    // this fixture enough stack to exercise all four identities to exhaustion.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(assert_nested_handoff_observations(NestedHandoffCase {
                    check_trace: true,
                    check_failures: true,
                    exhausted: true,
                    ..Default::default()
                }));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[tokio::test]
async fn issue4aeb668_nested_local_compat_keeps_original_source() {
    assert_nested_handoff_observations(NestedHandoffCase {
        check_trace: true,
        check_failures: true,
        local_compat: true,
        ..Default::default()
    })
    .await;
}

#[tokio::test]
async fn issue4aeb668_nested_committed_sse_keeps_enclosing_evidence() {
    assert_nested_handoff_observations(NestedHandoffCase {
        check_trace: true,
        check_failures: true,
        stream: true,
        committed_failure: true,
        ..Default::default()
    })
    .await;
}

async fn start_nested_committed_failure_upstream() -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures, received) = mpsc::unbounded_channel();
    let (shutdown, stop) = oneshot::channel();
    let app = Router::new().route("/v1/responses", post(|State(state): State<Arc<ProviderState>>, headers: HeaderMap, axum::Json(body): axum::Json<Value>| async move {
        state.captures.send(ProviderCapture::from_http(&headers, body)).unwrap();
        let frames = [
            ("response.output_text.delta", json!({"type":"response.output_text.delta","item_id":"msg_nested_commit","output_index":0,"content_index":0,"delta":"committed-prefix"})),
            ("response.output_text.delta", json!({"type":"response.output_text.delta","item_id":"msg_nested_commit","output_index":0,"content_index":0,"delta":"<thinking>secret</thinking>"})),
            ("response.completed", json!({"type":"response.completed","response":{"id":"resp_nested_commit","object":"response","status":"completed","output":[{"id":"msg_nested_commit","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"committed-prefix <thinking>secret</thinking>","annotations":[]}]}]}})),
        ];
        let stream = futures_util::stream::iter(frames.into_iter().map(|(event, data)| Ok::<_, std::convert::Infallible>(format!("event: {event}\ndata: {data}\n\n"))));
        Response::builder().status(200).header("content-type", "text/event-stream").body(Body::from_stream(stream)).unwrap()
    })).with_state(Arc::new(ProviderState { captures }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), received, shutdown)
}

#[derive(Default)]
struct NestedHandoffCase {
    check_trace: bool,
    check_failures: bool,
    final_relay: bool,
    stream: bool,
    exhausted: bool,
    local_compat: bool,
    committed_failure: bool,
}

#[tokio::test]
async fn issue4aeb668_refill_recovery_keeps_ordered_observations() {
    assert_refill_round_observations(false, false, false, false).await;
}

#[tokio::test]
async fn issue4aeb668_refill_exhaustion_keeps_prior_observations() {
    assert_refill_round_observations(true, false, false, false).await;
}

#[tokio::test]
async fn responses_relay_refill_does_not_resend_a_failed_identity() {
    assert_refill_round_observations(false, true, false, false).await;
}

#[tokio::test]
async fn responses_relay_refill_projects_only_the_final_error_after_exhaustion() {
    assert_refill_round_observations(true, true, false, false).await;
}

#[tokio::test]
async fn responses_refill_direct_to_relay_keeps_continuation_request() {
    assert_refill_round_observations(false, false, true, false).await;
}

#[tokio::test]
async fn responses_refill_relay_to_direct_keeps_continuation_request() {
    assert_refill_round_observations(false, true, true, false).await;
}

#[tokio::test]
async fn responses_streaming_refill_handoffs_deliver_both_rounds() {
    assert_refill_round_observations(false, false, true, true).await;
    assert_refill_round_observations(false, true, true, true).await;
}

async fn assert_refill_round_observations(
    exhausted: bool,
    relay: bool,
    switch_mode: bool,
    stream: bool,
) {
    type RefillObservationState = Arc<(Arc<Mutex<Vec<Value>>>, bool, bool)>;

    let _guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(None);
    let home = TestHomeGuard::new("issue4aeb668-refill-observations");
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let state: RefillObservationState = Arc::new((calls.clone(), exhausted, stream));
    let app = Router::new().route("/v1/responses", post(
        |State(state): State<RefillObservationState>,
         axum::Json(body): axum::Json<Value>| async move {
            assert!(body["input"].is_array() || body["input"].is_string(), "provider requires Responses input: {body}");
            assert!(body.get("messages").is_none(), "conflicting Chat history: {body}");
            if body["input"] == json!([{"role":"user","content":[{"type":"input_text","text":"ping; reply pong"}]}]) {
                return Response::builder().status(200).header("content-type", "application/json")
                    .body(Body::from("{}")).unwrap();
            }
            assert!(body.to_string().contains("issue4aeb668-refill"), "missing paired history: {body}");
            let mut calls = state.0.lock().await;
            let model = body["model"].as_str().unwrap().to_owned();
            let occurrence = calls.iter().filter(|call| call["model"] == model).count();
            if model == "wire-last" || (model == "wire-second" && occurrence > 0) {
                assert!(body["input"].to_string().contains("wire-second"), "refill must retain the first round's actual message item: {body}");
            }
            calls.push(body);
            let failed = model == "wire-first"
                || (model == "wire-second" && occurrence > 0)
                || (model == "wire-last" && state.1);
            let response = if failed {
                json!({"error":{"type":"server_error","code":"overloaded","message":"controlled refill provider failure"}})
            } else {
                json!({"id":format!("resp_{model}"),"object":"response","status":"completed",
                    "model":model,"output":[{"type":"message","id":format!("msg_{model}"),
                    "role":"assistant","status":"completed","content":[{"type":"output_text","text":model}]}],
                    "usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}})
            };
            if state.2 && !failed {
                let event = json!({"type":"response.completed","response":response});
                Response::builder().status(200).header("content-type", "text/event-stream")
                    .body(Body::from(format!("event: response.completed\ndata: {event}\n\ndata: [DONE]\n\n"))).unwrap()
            } else {
                Response::builder().status(if failed { 503 } else { 200 })
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&response).unwrap())).unwrap()
            }
        }
    )).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    std::env::set_var("V3_REFILL_OBSERVATIONS_KEY", "refill-observations-secret");
    let providers = ["first", "second", "last"]
        .map(|id| {
            let provider_relay = if id == "last" && switch_mode {
                !relay
            } else {
                relay
            };
            let process = if provider_relay { "chat" } else { "direct" };
            format!(
                r#"
[providers.{id}]
type = "responses"
base_url = "{base}"
default_model = "{id}"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_REFILL_OBSERVATIONS_KEY" }}] }}
responses = {{ process = "{process}", streaming = "client" }}
[providers.{id}.models.{id}]
wire_name = "wire-{id}"
"#
            )
        })
        .join("\n");
    let port_a = free_port();
    let port_b = free_port();
    let declaration = HUB_V1_TEST_DECLARATION;
    let execution = HUB_V1_TEST_SERVER_EXECUTION;
    let source = format!(
        r#"
version = 3
{declaration}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{execution}
{providers}
[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 256 }}
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "first", model = "first", key = "key", priority = 3 }},
  {{ kind = "provider_model", provider = "second", model = "second", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "last", model = "last", key = "key", priority = 1 }}
]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let root = format!("http://{}", handle.listeners[0].addr);
    let response = client
        .post(format!("{root}/v1/responses"))
        .json(&json!({"model":"client-test","input":"issue4aeb668-refill","tools":[{"type":"function","name":"lookup","parameters":{"type":"object","properties":{}}}],"stream":stream}))
        .send()
        .await;
    let business = if exhausted {
        let response = response.expect("complete final refill HTTP error projection");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["message"],
            "controlled refill provider failure"
        );
        None
    } else {
        let response = response.expect("real refill recovery must deliver");
        assert_eq!(response.status(), 200);
        if stream {
            let body = response.text().await.expect("complete refill stream");
            let completions = body
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter_map(|data| serde_json::from_str::<Value>(data).ok())
                .filter(|event| event["type"] == "response.completed")
                .collect::<Vec<_>>();
            assert_eq!(completions.len(), 1, "{body}");
            Some(completions[0]["response"].clone())
        } else {
            Some(
                response
                    .json::<Value>()
                    .await
                    .expect("real refill response body"),
            )
        }
    };
    let logs: Value = client
        .get(format!("{root}/_routecodex/debug/logs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let evidence = wait_for_concurrency_failure_source(&home.codex_samples_root(port_a)).await;
    let calls = calls.lock().await.clone();
    handle.shutdown().await;
    stop.send(()).unwrap();
    std::env::remove_var("V3_REFILL_OBSERVATIONS_KEY");
    let models: Vec<_> = calls
        .iter()
        .map(|call| call["model"].as_str().unwrap())
        .collect();
    assert_eq!(
        models,
        ["wire-first", "wire-second", "wire-second", "wire-last"],
        "actual execution/recovery sequence: {calls:?}"
    );
    if let Some(body) = business {
        let output_texts = body["output"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item.pointer("/content/0/text").and_then(Value::as_str))
            .collect::<Vec<_>>();
        assert_eq!(output_texts, ["wire-second", "wire-last"], "{body}");
        assert_eq!(body["usage"]["total_tokens"], 10, "{body}");
    }
    let transport = if relay {
        "V3ProviderReqOutbound09TransportRequest"
    } else {
        "V3Transport13ResponsesHttpRequest"
    };
    let sends = logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| {
            event["node_id"] == transport
                || (switch_mode
                    && event["node_id"]
                        == if relay {
                            "V3Transport13ResponsesHttpRequest"
                        } else {
                            "V3ProviderReqOutbound09TransportRequest"
                        })
        })
        .count();
    if !exhausted {
        let refill_captures = logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["node_id"] == "capture_client_json")
            .count();
        assert_eq!(
            refill_captures, 1,
            "one Capture for the newly generated refill: {logs}"
        );
        let refill_normalizations = logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["node_id"] == "normalize_request_losslessly:internal_followup")
            .count();
        assert_eq!(
            refill_normalizations,
            if switch_mode { 2 } else { 1 },
            "Normalize must receive the refill origin in each execution mode: {logs}"
        );
    }
    assert_eq!(
        sends,
        models.len(),
        "all actual round transport nodes must be published once: {logs}"
    );
    let attempts = evidence["attempts"].as_array().unwrap();
    let ids: Vec<_> = attempts
        .iter()
        .map(|attempt| attempt["provider_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        if exhausted {
            vec!["first", "second", "last"]
        } else {
            vec!["first", "second"]
        },
        "all real round failures must survive: {evidence}"
    );
    for attempt in attempts {
        let id = attempt["provider_id"].as_str().unwrap();
        assert_eq!(
            attempt["provider_key"],
            format!("{id}:default:key:{id}"),
            "{attempt}"
        );
        assert_eq!(attempt["status"], 503, "{attempt}");
        assert_eq!(attempt["provider_status"], 503, "{attempt}");
        assert_eq!(
            attempt["diagnostic_source"]["code"], "provider_http_503",
            "{attempt}"
        );
        assert_eq!(
            attempt["failed_attempt_evidence"]["provider_response"]["status"], 503,
            "{attempt}"
        );
    }
}

async fn assert_nested_handoff_observations(case: NestedHandoffCase) {
    let NestedHandoffCase {
        check_trace,
        check_failures,
        final_relay,
        stream,
        exhausted,
        local_compat,
        committed_failure,
    } = case;
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(None);
    let home_guard = TestHomeGuard::new("issue4aeb668-nested-observations");
    let (failed_base_url, failed_shutdown) =
        start_controlled_failure_upstream_all_protocols().await;
    let (success_base_url, mut captures, success_shutdown) = if committed_failure {
        start_nested_committed_failure_upstream().await
    } else if final_relay {
        start_controlled_openai_chat_upstream().await
    } else {
        start_controlled_upstream().await
    };
    std::env::set_var("V3_NESTED_HANDOFF_RELAY_FIRST_KEY", "secret-relay-first");
    std::env::set_var(
        "V3_NESTED_HANDOFF_DIRECT_SECOND_KEY",
        "secret-direct-second",
    );
    std::env::set_var("V3_NESTED_HANDOFF_RELAY_THIRD_KEY", "secret-relay-third");
    std::env::set_var("V3_NESTED_HANDOFF_DIRECT_FINAL_KEY", "secret-direct-final");
    let mut manifest = responses_relay_nested_protocol_handoff_manifest(
        free_port(),
        free_port(),
        &failed_base_url,
        if exhausted {
            &failed_base_url
        } else {
            &success_base_url
        },
    );
    if exhausted {
        // Retain every nested retry node, including the original route hit.
        manifest.debug.retention.insert("events".into(), 512);
    }
    if final_relay {
        let provider = manifest.providers.get_mut("direct_final").unwrap();
        provider.provider_type = "openai_chat".into();
        for interface in provider.interfaces.values_mut() {
            interface.provider_type = "openai_chat".into();
        }
    }
    if local_compat {
        let provider = manifest.providers.get_mut("relay_first").unwrap();
        provider.provider_type = "anthropic".into();
        for interface in provider.interfaces.values_mut() {
            interface.provider_type = "anthropic".into();
        }
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("session-id", "nested-handoff-session")
        .header("thread-id", "nested-handoff-thread")
        .json(&json!({
            "model":"client-test",
            "input": if local_compat { json!([
                {"type":"reasoning","summary":[],"encrypted_content":{"opaque":true}},
                {"role":"user","content":"relay direct relay direct handoff drain"}
            ]) } else { json!("relay direct relay direct handoff drain") },
            "tools":[{"type":"function","name":"lookup","parameters":{"type":"object","properties":{}}}],
            "stream":stream
        }))
        .send()
        .await;
    let business_response = if exhausted {
        let response = response.expect("complete final nested HTTP error projection");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value = response.json().await.unwrap();
        assert!(
            body.to_string().contains("controlled_unavailable"),
            "{body}"
        );
        None
    } else if committed_failure {
        let response = response.unwrap();
        let status = response.status();
        Some((status, response.text().await.unwrap()))
    } else {
        let response = response.unwrap();
        Some((response.status(), response.text().await.unwrap()))
    };
    let logs: Value = client
        .get(format!(
            "http://{}/_routecodex/debug/logs",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let evidence = wait_for_concurrency_failure_source(
        &home_guard.codex_samples_root(handle.listeners[0].addr.port()),
    )
    .await;
    handle.shutdown().await;
    std::env::remove_var("V3_NESTED_HANDOFF_RELAY_FIRST_KEY");
    std::env::remove_var("V3_NESTED_HANDOFF_DIRECT_SECOND_KEY");
    std::env::remove_var("V3_NESTED_HANDOFF_RELAY_THIRD_KEY");
    std::env::remove_var("V3_NESTED_HANDOFF_DIRECT_FINAL_KEY");
    failed_shutdown.send(()).unwrap();
    success_shutdown.send(()).unwrap();

    if let Some((status, response_body)) = business_response {
        assert_eq!(status, 200, "unexpected response body: {response_body}");
        if committed_failure {
            assert!(
                response_body.contains("committed-prefix"),
                "{response_body}"
            );
            for forbidden in ["<thinking>", "response.failed", "[DONE]"] {
                assert!(!response_body.contains(forbidden), "{response_body}");
            }
            assert!(
                response_body.contains("\"text\":\"secret\""),
                "the governed reasoning text must remain available: {response_body}"
            );
            assert!(
                response_body.contains("response.completed"),
                "the complete buffered attempt must close normally: {response_body}"
            );
        } else if stream {
            assert_eq!(
                response_body.matches("event: response.completed").count(),
                1,
                "{response_body}"
            );
            assert!(
                !response_body.contains("response.failed"),
                "{response_body}"
            );
        } else {
            let body: Value = serde_json::from_str(&response_body).unwrap();
            if final_relay {
                assert!(body.to_string().contains("controlled chat JSON"), "{body}");
            } else {
                assert_eq!(body["id"], "resp_json");
                assert_eq!(body["output_text"], "ok");
            }
        }
        let capture = captures.recv().await.unwrap();
        assert_eq!(
            capture.authorization.as_deref(),
            Some("Bearer secret-direct-final")
        );
        assert_eq!(capture.body["model"], "wire-direct-final");
        if !committed_failure {
            let refill = timeout(Duration::from_secs(1), captures.recv())
                .await
                .expect("the native completion must trigger the real default refill")
                .expect("refill upstream capture must be retained");
            assert_eq!(refill.authorization, capture.authorization);
            assert_eq!(refill.body["model"], "wire-direct-final");
            let history_field = if final_relay { "messages" } else { "input" };
            let history = &refill.body[history_field];
            assert!(history.is_array(), "{}", refill.body);
            assert!(
                history
                    .to_string()
                    .contains("relay direct relay direct handoff drain"),
                "refill must retain original history: {}",
                refill.body
            );
        }
    } else {
        assert!(
            captures.try_recv().is_err(),
            "exhausted request must not reach the success upstream"
        );
    }
    if check_trace {
        let nodes: Vec<_> = logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|event| event["node_id"].as_str())
            .collect();
        assert_eq!(
            nodes
                .iter()
                .filter(|node| **node == "V3Router07OpaqueTargetHitOnce")
                .count(),
            1,
            "nested execution must publish its initial route once: {nodes:?}"
        );
        assert_eq!(
            nodes
                .iter()
                .filter(|node| **node == "V3TargetLocalReselected")
                .count(),
            3,
            "the four candidates have exactly three successful selection transitions: {nodes:?}; failure attempts: {}",
            evidence["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|attempt| attempt["provider_id"].as_str().unwrap())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let sends: Vec<_> = nodes
            .iter()
            .copied()
            .filter(|node| {
                matches!(
                    *node,
                    "V3ProviderReqOutbound09TransportRequest" | "V3Transport13ResponsesHttpRequest"
                )
            })
            .collect();
        let mut expected_sends = Vec::new();
        if !local_compat {
            expected_sends.push("V3ProviderReqOutbound09TransportRequest");
        }
        expected_sends.extend([
            "V3Transport13ResponsesHttpRequest",
            "V3ProviderReqOutbound09TransportRequest",
        ]);
        expected_sends.push(if final_relay {
            "V3ProviderReqOutbound09TransportRequest"
        } else {
            "V3Transport13ResponsesHttpRequest"
        });
        if !exhausted {
            expected_sends.push(if final_relay {
                "V3ProviderReqOutbound09TransportRequest"
            } else {
                "V3Transport13ResponsesHttpRequest"
            });
        }
        assert_eq!(
            sends, expected_sends,
            "each actual protocol segment must be published in execution order: {nodes:?}"
        );
    }
    if check_failures {
        let attempts = evidence["attempts"].as_array().unwrap();
        let identities: Vec<_> = attempts
            .iter()
            .map(|attempt| attempt["provider_id"].as_str().unwrap())
            .collect();
        let mut expected = vec!["relay_first", "direct_second", "relay_third"];
        if exhausted {
            expected.push("direct_final");
        }
        assert_eq!(
            identities, expected,
            "all enclosing and nested failures must survive in attempt order: {evidence}"
        );
        for attempt in attempts {
            let model = match attempt["provider_id"].as_str().unwrap() {
                "relay_first" => "relay-first",
                "direct_second" => "direct-second",
                "relay_third" => "relay-third",
                "direct_final" => "direct-final",
                other => panic!("unexpected attempted identity {other}"),
            };
            assert_eq!(
                attempt["provider_key"],
                format!(
                    "{}:default:key:{model}",
                    attempt["provider_id"].as_str().unwrap()
                ),
                "{attempt}"
            );
            if local_compat && attempt["provider_id"] == "relay_first" {
                assert_eq!(attempt["status"], 598, "{attempt}");
                assert!(attempt["provider_status"].is_null(), "{attempt}");
                assert_eq!(
                    attempt["diagnostic_source"]["code"], "provider_request_payload_invalid",
                    "{attempt}"
                );
            } else {
                assert_eq!(attempt["status"], 503, "{attempt}");
                assert_eq!(attempt["provider_status"], 503, "{attempt}");
                assert_eq!(
                    attempt["diagnostic_source"]["code"], "provider_http_503",
                    "{attempt}"
                );
                assert_eq!(
                    attempt["failed_attempt_evidence"]["provider_response"]["status"], 503,
                    "{attempt}"
                );
            }
            assert!(attempt["diagnostic_source"].is_object(), "{attempt}");
        }
    }
}

#[tokio::test]
async fn responses_direct_without_failure_session_header_reaches_provider() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model":"client-test",
            "input":"missing session header reaches provider",
            "metadata": {"session_id":"business-session-only"}
        }))
        .send()
        .await
        .unwrap();
    assert_ne!(response.status(), 400);
    let body: Value = response.json().await.unwrap();
    assert_ne!(body["error"]["code"], "malformed_json");
    let capture = timeout(Duration::from_millis(100), captures.recv())
        .await
        .expect("provider must receive the request")
        .expect("provider capture channel must remain open");
    assert_eq!(
        capture.body["input"][0]["content"][0]["text"],
        "missing session header reaches provider"
    );
    assert_eq!(
        capture.body["metadata"]["session_id"],
        "business-session-only"
    );
    assert!(capture.session_id.is_none());
    assert!(capture.x_session_id.is_none());

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_direct_shared_provider_health_reselects_after_unrecoverable_failure() {
    let _test_guard = TEST_LOCK.lock().await;
    let (failed_provider_base_url, mut failed_captures, failed_shutdown) =
        start_controlled_capturing_failure_upstream().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_RESELECT_FIRST_KEY", "secret-first");
    std::env::set_var("V3_P6_RESELECT_SECOND_KEY", "secret-second");
    let handle = spawn_v3_server_aggregate(p6_reselection_manifest(
        free_port(),
        free_port(),
        &failed_provider_base_url,
        &provider_base_url,
        "V3_P6_RESELECT_FIRST_KEY",
        "V3_P6_RESELECT_SECOND_KEY",
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let session_id = "shared-provider-health-session";

    {
        let response = client
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .header("session-id", session_id)
            .header("thread-id", session_id)
            .json(&json!({
                "model":"client-test",
                "input":"trigger unrecoverable provider failure"
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let response_body = response.text().await.unwrap();
        assert_eq!(status, 200, "unexpected response body: {response_body}");
        let failed_capture = timeout(Duration::from_secs(1), failed_captures.recv())
            .await
            .expect("unrecoverable provider must receive the initial attempt")
            .unwrap();
        assert_eq!(failed_capture.body["model"], "wire-first");
        let success_capture = captures.recv().await.unwrap();
        assert_eq!(success_capture.body["model"], "wire-second");
    }

    let cooled_response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("session-id", session_id)
        .header("thread-id", session_id)
        .json(&json!({
            "model":"client-test",
            "input":"cooled provider should be skipped"
        }))
        .send()
        .await
        .unwrap();
    let status = cooled_response.status();
    let response_body = cooled_response.text().await.unwrap();
    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let success_capture = captures.recv().await.unwrap();
    assert_eq!(success_capture.body["model"], "wire-second");
    let _ = failed_captures.try_recv();

    std::env::remove_var("V3_P6_RESELECT_FIRST_KEY");
    std::env::remove_var("V3_P6_RESELECT_SECOND_KEY");
    handle.shutdown().await;
    failed_shutdown.send(()).unwrap();
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_direct_provider_request_dry_run_does_not_send_to_any_provider() {
    let _test_guard = TEST_LOCK.lock().await;
    let (failed_provider_base_url, mut failed_captures, failed_shutdown) =
        start_controlled_capturing_failure_upstream().await;
    let (provider_base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_RESELECT_FIRST_KEY", "secret-first");
    std::env::set_var("V3_P6_RESELECT_SECOND_KEY", "secret-second");
    let handle = spawn_v3_server_aggregate(p6_reselection_manifest(
        free_port(),
        free_port(),
        &failed_provider_base_url,
        &provider_base_url,
        "V3_P6_RESELECT_FIRST_KEY",
        "V3_P6_RESELECT_SECOND_KEY",
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let session_id = "shared-provider-health-dry-run-session";

    {
        let response = client
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .header("session-id", session_id)
            .header("thread-id", session_id)
            .json(&json!({"model":"client-test","input":"cool unrecoverable provider"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let _ = timeout(Duration::from_secs(1), failed_captures.recv())
            .await
            .expect("unrecoverable provider must receive the initial attempt")
            .unwrap();
        let _ = captures.recv().await.unwrap();
    }

    let dry_run_response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("session-id", session_id)
        .header("thread-id", session_id)
        .header("x-routecodex-dry-run", "provider-request")
        .json(&json!({"model":"client-test","input":"dry-run must not heal cooldown"}))
        .send()
        .await
        .unwrap();
    assert_eq!(dry_run_response.status(), 200);
    let dry_run_body: Value = dry_run_response.json().await.unwrap();
    assert_eq!(dry_run_body["object"], "routecodex.pipeline_dry_run");
    assert_eq!(dry_run_body["evidence"]["providerNetworkSend"], false);
    assert!(
        timeout(Duration::from_millis(100), failed_captures.recv())
            .await
            .is_err(),
        "provider-request dry-run must not send to the cooled provider"
    );
    assert!(
        timeout(Duration::from_millis(100), captures.recv())
            .await
            .is_err(),
        "provider-request dry-run must not send to any provider"
    );

    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("session-id", session_id)
        .header("thread-id", session_id)
        .json(&json!({"model":"client-test","input":"cooldown must remain after dry-run"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let success_capture = captures.recv().await.unwrap();
    assert_eq!(success_capture.body["model"], "wire-second");
    let _ = failed_captures.try_recv();

    std::env::remove_var("V3_P6_RESELECT_FIRST_KEY");
    std::env::remove_var("V3_P6_RESELECT_SECOND_KEY");
    handle.shutdown().await;
    failed_shutdown.send(()).unwrap();
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_direct_projects_final_real_provider_http_error() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("final-provider-http-error");
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_capturing_failure_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &provider_base_url))
            .await
            .unwrap();
    let client = reqwest::Client::new();

    let response = timeout(
        Duration::from_secs(2),
        client
            .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .header("session-id", "direct-terminal-provider-error-no-wait")
            .header("thread-id", "direct-terminal-provider-error-no-wait")
            .json(&json!({"model":"test.test","input":"preserve provider HTTP error"}))
            .send(),
    )
    .await
    .expect("the sole failed Provider must exhaust immediately")
    .expect("complete final provider error projection");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(response
        .text()
        .await
        .unwrap()
        .contains("controlled_unavailable"));
    let capture = captures.try_recv().expect("one actual Provider attempt");
    assert_eq!(capture.body["model"], "wire-test");
    assert!(
        timeout(Duration::from_millis(100), captures.recv())
            .await
            .is_err(),
        "no provider attempt may follow exhaustion"
    );
    let logs: Value = client
        .get(format!(
            "http://{}/_routecodex/debug/logs",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(logs["logs"].as_array().is_some());

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn model_entries_never_deliver_provider_or_sse_decode_errors_blackbox() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("client-transport-error-observation");
    std::env::set_var("V3_P6_TEST_KEY", "controlled-no-client-errors");
    for (status, content_type, provider_body) in [
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "application/json",
            r#"{"error":"controlled_unavailable"}"#,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            "application/json",
            r#"{"error":{"message":"controlled_unavailable","type":"rate_limit_error"}}"#,
        ),
        (
            StatusCode::OK,
            "application/json",
            r#"{"error":{"message":"controlled_unavailable","type":"provider_error"}}"#,
        ),
        (
            StatusCode::OK,
            "text/event-stream",
            "event: error\ndata: {\"type\":\"error\",\"code\":\"provider_error\",\"message\":\"controlled_unavailable\"}\n\n",
        ),
        (
            StatusCode::OK,
            "text/event-stream",
            "data: {invalid-json}\n\n",
        ),
    ] {
        for endpoint in [
            "/v1/responses",
            "/v1/responses/compact",
            "/v1/chat/completions",
            "/v1/messages",
            "/v1beta/models/wire-test/generateContent",
        ] {
            for streaming in [false, true] {
                let (provider_url, mut captures, shutdown) =
                    start_controlled_terminal_upstream_with_body(
                        status,
                        content_type,
                        provider_body.as_bytes().to_vec(),
                    )
                    .await;
                let mut config = p6_manifest(free_port(), free_port(), &provider_url);
                let transport_log =
                    std::env::temp_dir().join(format!("v3-isolation-wire-{}.jsonl", free_port()));
                config.debug.log_file = Some(transport_log.to_string_lossy().into_owned());
                if endpoint.starts_with("/v1beta/") {
                    let provider = config.providers.get_mut("test").unwrap();
                    let interface = provider
                        .interfaces
                        .get_mut("default")
                        .expect("p6 provider default interface");
                    provider.provider_type = "gemini".to_owned();
                    provider.base_url = provider_url.trim_end_matches("/v1").to_owned() + "/v1beta";
                    provider.responses = None;
                    interface.provider_type = provider.provider_type.clone();
                    interface.base_url = provider.base_url.clone();
                    interface.responses = None;
                }
                if endpoint == "/v1/responses/compact" {
                    let group = config.route_groups.get_mut("default").unwrap();
                    group.compact_route_object = Some("controlled-compact".to_owned());
                    let mut pool = group.pools["client_test"].clone();
                    pool.id = "compact".to_owned();
                    pool.route_object = Some("controlled-compact".to_owned());
                    group.pools.insert("compact".to_owned(), pool);
                }
                for server in config.servers.values_mut() {
                    server.endpoints.push("openai_chat".to_owned());
                    server.endpoints.push("anthropic".to_owned());
                    server.endpoints.push("gemini".to_owned());
                }
                let handle = spawn_v3_server_aggregate(config).await.unwrap();
                let addr = handle.listeners[0].addr;
                let payload = if endpoint.starts_with("/v1/responses") {
                    json!({"model":"client-test", "input":"hello", "stream":streaming})
                } else if endpoint.starts_with("/v1beta/") {
                    json!({"model":"client-test", "contents":[{"role":"user","parts":[{"text":"hello"}]}], "stream":streaming})
                } else {
                    json!({"model":"client-test", "max_tokens":64, "messages":[{"role":"user","content":"hello"}], "stream":streaming})
                };
                let body = serde_json::to_vec(&payload).unwrap();
                let mut socket = TcpStream::connect(addr).await.unwrap();
                socket.write_all(format!("POST {endpoint} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
                let mut wire = Vec::new();
                let received =
                    timeout(Duration::from_secs(40), socket.read_to_end(&mut wire)).await;
                // Shutdown our servers before asserting, including the red baseline.
                handle.shutdown().await;
                shutdown.send(()).unwrap();
                let records = fs::read_to_string(&transport_log).unwrap();
                fs::remove_file(&transport_log).unwrap();
                let observations = records
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .filter(|event| event["event"] == "client_transport")
                    .collect::<Vec<_>>();
                assert!(
                    observations
                        .iter()
                        .any(|e| e["stage"] == "request_identified"
                            && e["request_id"].as_str().is_some()),
                    "{endpoint} needs the actual allocated request identity"
                );
                let writes = observations
                    .iter()
                    .filter(|e| e["stage"] == "socket_write")
                    .collect::<Vec<_>>();
                assert_eq!(
                    writes
                        .iter()
                        .map(|e| e["written_bytes"].as_u64().unwrap())
                        .sum::<u64>(),
                    wire.len() as u64,
                    "{endpoint} socket receipts must match actual received bytes"
                );
                let capture = captures.try_recv().unwrap_or_else(|_| {
                    panic!("{endpoint} must exercise actual provider transport")
                });
                if endpoint == "/v1/responses/compact" && streaming {
                    assert_eq!(
                        capture.body,
                        json!({
                            "model":"wire-test",
                            "input":"hello",
                            "max_output_tokens":4096
                        }),
                        "native compact must omit the client stream field from its provider body"
                    );
                }
                assert!(
                    received.is_ok(),
                    "{endpoint} failed to reach a terminal transport outcome"
                );
                let text = String::from_utf8_lossy(&wire);
                if !status.is_success() {
                    if streaming && text.starts_with("HTTP/1.1 200 ") {
                        assert!(text.contains("text/event-stream"), "{endpoint}: {text}");
                    } else {
                        let expected_head = format!("HTTP/1.1 {} ", status.as_u16());
                        assert!(text.starts_with(&expected_head), "{endpoint}: {text}");
                        assert!(text.contains("retry-after: 17"), "{endpoint}: {text}");
                    }
                    assert!(text.contains("controlled_unavailable"), "{endpoint}: {text}");
                    assert!(!text.contains("response.completed"), "{endpoint}: {text}");
                    continue;
                }
                assert!(
                    writes.iter().all(|event| {
                        event["prepared_status"] == 200
                            && event["request_id"].as_str().is_some()
                    }),
                    "{endpoint} client transport status must never project error codes: {text}"
                );
                assert!(
                    !text.contains("controlled_unavailable")
                        && !text.contains("provider transport break")
                        && !text.contains("provider pool exhausted")
                        && !text.contains("response.failed")
                        && !text.contains("event: error"),
                    "{endpoint} stream={streaming} upstream={status} leaked client error: {text}"
                );
                if !streaming {
                    assert!(
                        wire.is_empty(),
                        "{endpoint} JSON failure must have zero response bytes: {text}"
                    );
                } else if !wire.is_empty() {
                    assert!(
                        text.starts_with("HTTP/1.1 200") && text.contains("text/event-stream"),
                        "{endpoint} sent an error status: {text}"
                    );
                    assert!(
                        !text.contains("response.completed")
                            && !text.contains("[DONE]")
                            && !wire.ends_with(b"0\r\n\r\n"),
                        "{endpoint} disguised failure as a completed transfer: {text}"
                    );
                }
            }
        }
    }
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_inbound_websocket_sse_decode_failure_never_sends_client_error() {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "text/event-stream",
        b"data: {invalid-json}\n\n".to_vec(),
    )
    .await;
    std::env::set_var("V3_P6_TEST_KEY", "controlled-ws-sse-decode-error");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_url,
    ))
    .await
    .unwrap();
    let mut request = format!("ws://{}/v1/responses", handle.listeners[0].addr)
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "openai-beta",
        HeaderValue::from_static("responses_websockets=2026-02-06"),
    );
    let (mut socket, _) = connect_async(request).await.unwrap();
    socket.send(Message::Text(json!({"type":"response.create", "model":"client-test", "input":"hello", "stream":true}).to_string())).await.unwrap();
    assert_websocket_closes_without_data(&mut socket).await;
    assert!(
        captures.try_recv().is_ok(),
        "decode failure must exercise real provider transport"
    );
    handle.shutdown().await;
    let _ = shutdown.send(());
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn p6_all_transport_failures_close_without_http_response() {
    let _test_guard = TEST_LOCK.lock().await;
    let closed_a = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}/v1")
    };
    let closed_b = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}/v1")
    };
    std::env::set_var("V3_P6_EXHAUST_FIRST_KEY", "secret-first");
    std::env::set_var("V3_P6_EXHAUST_SECOND_KEY", "secret-second");
    let handle = spawn_v3_server_aggregate(p6_reselection_manifest(
        free_port(),
        free_port(),
        &closed_a,
        &closed_b,
        "V3_P6_EXHAUST_FIRST_KEY",
        "V3_P6_EXHAUST_SECOND_KEY",
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","input":"hello"}))
        .send()
        .await;
    assert!(
        response.is_err(),
        "no upstream HTTP response must not fabricate a status"
    );
    std::env::remove_var("V3_P6_EXHAUST_FIRST_KEY");
    std::env::remove_var("V3_P6_EXHAUST_SECOND_KEY");
    handle.shutdown().await;
}

#[tokio::test]
async fn p6_provider_503_reaches_a_streaming_client() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("p6-provider-503-terminal-evidence");
    let (failure_base_url, failure_shutdown) =
        start_controlled_failure_upstream_all_protocols().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-direct-sse");
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), &failure_base_url))
            .await
            .unwrap();
    let port = handle.listeners[0].addr.port();
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","input":"hello","stream":true}))
        .send()
        .await
        .unwrap();
    let sse_committed = response.status() == StatusCode::OK;
    if sse_committed {
        assert_eq!(response.headers()["content-type"], "text/event-stream");
    } else {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["content-type"], "application/json");
    }
    let wire_text = response.text().await.unwrap();
    if sse_committed {
        assert_eq!(wire_text.matches("event: error").count(), 1, "{wire_text}");
    }
    assert!(wire_text.contains("controlled_unavailable"), "{wire_text}");
    assert!(!wire_text.contains("response.completed"), "{wire_text}");

    // The provider's real 503 and its body remain typed evidence alongside the
    // qualified fast HTTP projection.
    let evidence =
        wait_for_v3_provider_terminal_evidence(&home_guard.codex_samples_root(port)).await;
    assert_eq!(evidence["kind"], "external_http");
    assert_eq!(evidence["status"], 503);
    assert_eq!(
        evidence["body"],
        json!(r#"{"error":"controlled_unavailable"}"#.as_bytes())
    );

    std::env::remove_var("V3_P6_TEST_KEY");
    handle.shutdown().await;
    failure_shutdown.send(()).unwrap();
}

const TARGET_ORIGIN_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);

struct TargetOriginEnvGuard {
    previous: Vec<(&'static str, Option<OsString>)>,
}

impl TargetOriginEnvGuard {
    fn new(key_value: Option<&str>, cooldown_state: Option<&str>) -> Self {
        let previous = vec![
            ("V3_P6_TEST_KEY", std::env::var_os("V3_P6_TEST_KEY")),
            (
                "ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE",
                std::env::var_os("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE"),
            ),
        ];
        for (name, value) in [
            ("V3_P6_TEST_KEY", key_value),
            ("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE", cooldown_state),
        ] {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        Self { previous }
    }
}

impl Drop for TargetOriginEnvGuard {
    fn drop(&mut self) {
        for (name, value) in &self.previous {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

struct TargetOriginHttpResponse {
    status: StatusCode,
    body: Vec<u8>,
}

async fn target_origin_http(
    client: &reqwest::Client,
    request: reqwest::Request,
    context: &str,
) -> TargetOriginHttpResponse {
    timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, async {
        let response = client
            .execute(request)
            .await
            .unwrap_or_else(|error| panic!("{context} request failed: {error}"));
        let status = response.status();
        let body = response
            .bytes()
            .await
            .unwrap_or_else(|error| panic!("{context} body failed: {error}"))
            .to_vec();
        TargetOriginHttpResponse { status, body }
    })
    .await
    .unwrap_or_else(|_| panic!("{context} exchange must not time out"))
}

async fn target_origin_raw_request(
    addr: std::net::SocketAddr,
    head: String,
    body: &[u8],
    context: &str,
) -> Vec<u8> {
    timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, async {
        let mut socket = TcpStream::connect(addr)
            .await
            .unwrap_or_else(|error| panic!("{context} connect failed: {error}"));
        socket
            .write_all(head.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{context} head write failed: {error}"));
        socket
            .write_all(body)
            .await
            .unwrap_or_else(|error| panic!("{context} body write failed: {error}"));
        let mut wire = Vec::new();
        socket
            .read_to_end(&mut wire)
            .await
            .unwrap_or_else(|error| panic!("{context} close failed: {error}"));
        wire
    })
    .await
    .unwrap_or_else(|_| panic!("{context} must complete without a transport timeout"))
}

async fn target_origin_raw_json(addr: std::net::SocketAddr, context: &str) -> Vec<u8> {
    let body = serde_json::to_vec(&json!({"model":"client-test","input":"hello"})).unwrap();
    target_origin_raw_request(
        addr,
        format!(
            "POST /v1/responses HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ),
        &body,
        context,
    )
    .await
}

async fn assert_target_origin_listener_healthy(
    client: &reqwest::Client,
    addr: std::net::SocketAddr,
    context: &str,
) {
    let health = client.get(format!("http://{addr}/health")).build().unwrap();
    let health = target_origin_http(client, health, &format!("{context} health")).await;
    assert!(
        health.status.is_success(),
        "{context} health returned {}: {:?}",
        health.status,
        String::from_utf8_lossy(&health.body)
    );
    let cooldown = client
        .get(format!("http://{addr}/_routecodex/health/cooldown-pool"))
        .build()
        .unwrap();
    let cooldown = target_origin_http(client, cooldown, &format!("{context} cooldown")).await;
    assert!(
        cooldown.status.is_success(),
        "{context} cooldown returned {}: {:?}",
        cooldown.status,
        String::from_utf8_lossy(&cooldown.body)
    );
    let cooldown: Value = serde_json::from_slice(&cooldown.body)
        .unwrap_or_else(|error| panic!("{context} cooldown body is not JSON: {error}"));
    assert_eq!(cooldown["entries"], json!([]), "{context}");
}

async fn close_target_origin_upstream(
    shutdown: oneshot::Sender<()>,
    mut task: tokio::task::JoinHandle<()>,
    address: std::net::SocketAddr,
    context: &str,
) {
    let mut errors = Vec::new();
    if shutdown.send(()).is_err() {
        errors.push(format!("{context} upstream shutdown receiver was lost"));
    }
    match timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, &mut task).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => errors.push(format!("{context} upstream task failed: {error}")),
        Err(_) => {
            task.abort();
            let joined = timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, task).await;
            errors.push(format!(
                "{context} upstream shutdown timed out; aborted task join: {joined:?}"
            ));
        }
    }
    errors.extend(wait_for_target_origin_addresses_released(&[address], context).await);
    assert!(
        errors.is_empty(),
        "{context} upstream closeout failed: {errors:?}"
    );
}

async fn wait_for_target_origin_addresses_released(
    addresses: &[std::net::SocketAddr],
    context: &str,
) -> Vec<String> {
    let mut errors = Vec::new();
    for address in addresses {
        let release = timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, async {
            loop {
                match tokio::net::TcpListener::bind(address).await {
                    Ok(listener) => {
                        drop(listener);
                        return Ok(());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                        sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => return Err(error.to_string()),
                }
            }
        })
        .await;
        match release {
            Ok(Ok(())) => eprintln!("{context} address={address} released=true"),
            Ok(Err(error)) => errors.push(format!(
                "{context} address {address} release check failed: {error}"
            )),
            Err(_) => errors.push(format!(
                "{context} address {address} was not released within {TARGET_ORIGIN_EXCHANGE_TIMEOUT:?}"
            )),
        }
    }
    errors
}

struct TargetOriginAggregatePhaseOutcome {
    phase: Result<(), Box<dyn std::any::Any + Send>>,
    closeout_errors: Vec<String>,
}

struct TargetOriginPublicPhases {
    enabled: TargetOriginAggregatePhaseOutcome,
    disabled: TargetOriginAggregatePhaseOutcome,
}

struct TargetOriginPublicFixtureOutcome {
    execution: Result<TargetOriginPublicPhases, Box<dyn std::any::Any + Send>>,
    upstream_cleanup: Result<(), Box<dyn std::any::Any + Send>>,
    ingress_after_upstream: usize,
    capture_after_upstream_empty: bool,
    env_restored: bool,
    home_removed: bool,
}

fn target_origin_panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            panic
                .downcast_ref::<&str>()
                .map(|message| message.to_string())
        })
        .unwrap_or_else(|| "non-string panic payload".to_string())
}

fn assert_target_origin_aggregate_phase_succeeded(
    outcome: &TargetOriginAggregatePhaseOutcome,
    context: &str,
) {
    assert!(
        outcome.phase.is_ok(),
        "{context} phase failed: {}",
        outcome
            .phase
            .as_ref()
            .err()
            .map(|panic| target_origin_panic_message(panic.as_ref()))
            .unwrap_or_default()
    );
    assert!(
        outcome.closeout_errors.is_empty(),
        "{context} closeout failed: {:?}",
        outcome.closeout_errors
    );
}

async fn run_target_origin_aggregate_phase(
    handle: routecodex_v3_server::V3ServerAggregateHandle,
    addresses: Vec<std::net::SocketAddr>,
    phase: impl std::future::Future<Output = ()>,
    context: &str,
) -> TargetOriginAggregatePhaseOutcome {
    let phase = std::panic::AssertUnwindSafe(phase).catch_unwind().await;
    let mut closeout_errors = Vec::new();
    let closeout = timeout(
        TARGET_ORIGIN_EXCHANGE_TIMEOUT,
        std::panic::AssertUnwindSafe(handle.shutdown()).catch_unwind(),
    )
    .await;
    match closeout {
        Ok(Ok(report)) => {
            if !report.is_empty() || report.pending_controls.is_some() {
                closeout_errors.push(format!("{context} aggregate shutdown failure: {report:?}"));
            }
        }
        Ok(Err(panic)) => closeout_errors.push(format!(
            "{context} aggregate shutdown panicked while preserving later assertion ownership: {}",
            panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    panic
                        .downcast_ref::<&str>()
                        .map(|message| message.to_string())
                })
                .unwrap_or_else(|| "non-string panic payload".to_string())
        )),
        Err(_) => closeout_errors.push(format!(
            "{context} aggregate shutdown exceeded {TARGET_ORIGIN_EXCHANGE_TIMEOUT:?}"
        )),
    }
    closeout_errors.extend(
        wait_for_target_origin_addresses_released(&addresses, &format!("{context} closeout")).await,
    );
    if phase.is_err() && !closeout_errors.is_empty() {
        eprintln!(
            "{context} aggregate closeout failed while preserving the original phase assertion: {closeout_errors:?}"
        );
    }
    TargetOriginAggregatePhaseOutcome {
        phase,
        closeout_errors,
    }
}

#[tokio::test]
async fn responses_selection_exhaustion_never_reaches_the_client() {
    let outcome = run_target_origin_public_fixture(false).await;
    let phases = outcome.execution.as_ref().unwrap_or_else(|panic| {
        panic!(
            "legal public fixture execution failed before cleanup: {}",
            target_origin_panic_message(panic.as_ref())
        )
    });
    assert_target_origin_aggregate_phase_succeeded(&phases.enabled, "enabled provider control");
    assert_target_origin_aggregate_phase_succeeded(&phases.disabled, "disabled provider Target09");
    assert_eq!(
        outcome.ingress_after_upstream, 1,
        "legal fixture must retain exactly the enabled control ingress after the upstream join"
    );
    assert!(
        outcome.capture_after_upstream_empty,
        "legal fixture must leave no parsed capture after the upstream join"
    );
    outcome.upstream_cleanup.as_ref().unwrap_or_else(|panic| {
        panic!(
            "upstream cleanup failed after the legal fixture: {}",
            target_origin_panic_message(panic.as_ref())
        )
    });
    assert!(
        outcome.env_restored,
        "fixture environment variables must be restored"
    );
    assert!(
        outcome.home_removed,
        "isolated fixture directory must be removed"
    );
}

#[tokio::test]
async fn target_origin_disabled_phase_rejects_pre_handler_ingress() {
    let outcome = run_target_origin_public_fixture(true).await;
    let preserved_phase_message = outcome
        .execution
        .as_ref()
        .ok()
        .and_then(|phases| phases.disabled.phase.as_ref().err())
        .map(|panic| target_origin_panic_message(panic.as_ref()))
        .unwrap_or_else(|| "<disabled phase did not panic>".to_string());
    assert!(
        outcome.capture_after_upstream_empty,
        "the negative control must not accept any parsed capture"
    );
    assert_eq!(
        outcome.ingress_after_upstream, 2,
        "negative control must observe exactly one enabled request plus one injected pre-handler request through the upstream join"
    );
    outcome.upstream_cleanup.as_ref().unwrap_or_else(|panic| {
        panic!(
            "upstream cleanup failed after the negative control: {}; preserved disabled phase: {preserved_phase_message}",
            target_origin_panic_message(panic.as_ref()),
        )
    });
    assert!(
        outcome.env_restored,
        "fixture environment variables must be restored"
    );
    assert!(
        outcome.home_removed,
        "isolated fixture directory must be removed"
    );
    let phases = outcome.execution.as_ref().unwrap_or_else(|panic| {
        panic!(
            "negative control execution failed before cleanup: {}",
            target_origin_panic_message(panic.as_ref())
        )
    });
    assert_target_origin_aggregate_phase_succeeded(
        &phases.enabled,
        "negative-control enabled provider phase",
    );
    assert!(
        phases.disabled.closeout_errors.is_empty(),
        "negative-control disabled-phase closeout failed: {:?}; preserved disabled phase: {preserved_phase_message}",
        phases.disabled.closeout_errors,
    );
    let disabled_panic = phases.disabled.phase.as_ref().unwrap_err();
    let message = target_origin_panic_message(disabled_panic.as_ref());
    assert!(
        message.contains("disabled pre-handler ingress must retain the enabled total"),
        "shared pre-request guard was not preserved: {message}"
    );
    eprintln!(
        "pre-handler counterexample: original ingress assertion preserved after fixture cleanup; ingress_after_upstream=2 capture_empty=true"
    );
}

async fn run_target_origin_public_fixture(
    inject_pre_handler_ingress: bool,
) -> TargetOriginPublicFixtureOutcome {
    let _test_guard = TEST_LOCK.lock().await;
    let original_home = std::env::var_os("HOME");
    let fixture_home = TestHomeGuard::new("target-origin-public");
    let debug_log = fixture_home.path.join("target-origin-debug.log");
    let original_key = std::env::var_os("V3_P6_TEST_KEY");
    let original_state = std::env::var_os("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE");
    let env_guard = TargetOriginEnvGuard::new(Some("secret-selection-exhaustion"), None);
    let (success_base_url, mut captures, ingress, success_shutdown, upstream_task, upstream_addr) =
        start_target_origin_upstream().await;
    let client = reqwest::Client::new();
    let execution = std::panic::AssertUnwindSafe(async {
        let handle = spawn_v3_server_aggregate(target_origin_manifest(
            free_port(),
            free_port(),
            &success_base_url,
            true,
            &debug_log,
        ))
        .await
        .unwrap();
        let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
        let enabled_listener_addresses = handle
            .listeners
            .iter()
            .map(|listener| listener.addr)
            .collect::<Vec<_>>();
        let enabled = run_target_origin_aggregate_phase(
            handle,
            enabled_listener_addresses,
            async {
                let request = client
                    .post(&endpoint)
                    .json(&json!({"model":"client-test","input":"hello"}))
                    .build()
                    .unwrap();
                let served = target_origin_http(&client, request, "enabled provider control").await;
                assert_eq!(served.status, StatusCode::OK);
                let served_body: Value = serde_json::from_slice(&served.body).unwrap();
                assert_eq!(served_body["output_text"], "ok");
                assert_eq!(served_body["status"], "completed");
                let control_capture = timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, captures.recv())
                    .await
                    .expect("enabled provider capture must not time out")
                    .expect("enabled provider must capture the control request");
                assert_eq!(control_capture.body["model"], "wire-test");
                assert_eq!(
                    control_capture.body["input"],
                    json!([{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}])
                );
                assert!(matches!(
                    captures.try_recv(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    1,
                    "the enabled control must reach the controlled origin once"
                );
            },
            "enabled provider control",
        )
        .await;
        assert_target_origin_aggregate_phase_succeeded(&enabled, "enabled provider control");
        let enabled_control_ingress = ingress.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            enabled_control_ingress, 1,
            "the enabled control total must remain one after aggregate release"
        );
        let disabled_ingress_expected = enabled_control_ingress;

        let handle = spawn_v3_server_aggregate(target_origin_manifest(
            free_port(),
            free_port(),
            &success_base_url,
            false,
            &debug_log,
        ))
        .await
        .unwrap();
        let listeners = handle
            .listeners
            .iter()
            .map(|listener| listener.addr)
            .collect::<Vec<_>>();
        let addr = listeners[0];
        let disabled = run_target_origin_aggregate_phase(
            handle,
            listeners.clone(),
            async {
                let endpoint = format!("http://{addr}/v1/responses");
                let mut diagnostic_offset =
                    fs::read_to_string(&debug_log).unwrap_or_default().len();
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    enabled_control_ingress,
                    "disabled startup must not replace the enabled ingress total"
                );
                let expected_terminal = format!(
                    "[{}] v3 model transport terminal source_kind=RuntimeFailure source_stage=V3Target09CandidateSetExpanded code=target_resolution_candidate_expansion_failed message=provider test is absent or disabled",
                    addr.port()
                );
                let assert_target09 = |fresh: &str| {
                    let terminals = fresh
                        .lines()
                        .filter(|line| line.contains("v3 model transport terminal"))
                        .collect::<Vec<_>>();
                    assert_eq!(terminals.len(), 1, "{fresh}");
                    assert_eq!(terminals[0], expected_terminal, "{fresh}");
                };
                for &listener in &listeners {
                    assert_target_origin_listener_healthy(
                        &client,
                        listener,
                        "disabled baseline",
                    )
                    .await;
                }
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    enabled_control_ingress,
                    "disabled baseline must not reach the controlled origin"
                );

                if inject_pre_handler_ingress {
                    let malformed = b"{\"model\":";
                    let malformed_wire = target_origin_raw_request(
                        upstream_addr,
                        format!(
                            "POST /v1/responses HTTP/1.1\r\nHost: {upstream_addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            malformed.len()
                        ),
                        malformed,
                        "disabled pre-handler counterexample",
                    )
                    .await;
                    assert!(
                        !malformed_wire.is_empty(),
                        "the pre-handler counterexample must receive a rejected HTTP response"
                    );
                    let malformed_status = String::from_utf8_lossy(&malformed_wire)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    assert!(
                        malformed_status.contains(" 400 "),
                        "malformed pre-handler JSON must be rejected: {malformed_status}"
                    );
                }
                assert!(matches!(
                    captures.try_recv(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    enabled_control_ingress,
                    "disabled pre-handler ingress must retain the enabled total"
                );
                let request = client
                    .post(&endpoint)
                    .json(&json!({"model":"client-test","input":"hello","stream":true}))
                    .build()
                    .unwrap();
                let deadline = tokio::time::Instant::now() + TARGET_ORIGIN_EXCHANGE_TIMEOUT;
                let mut streaming =
                    tokio::time::timeout_at(deadline, client.execute(request))
                        .await
                        .expect("SSE response head must not time out")
                        .expect("a streaming client must receive the SSE response head");
                assert_eq!(streaming.status(), StatusCode::OK);
                assert_eq!(streaming.headers()["content-type"], "text/event-stream");
                let mut stream_bytes = Vec::new();
                let mut ended_with_transport_error = false;
                loop {
                    match tokio::time::timeout_at(deadline, streaming.chunk())
                        .await
                        .expect("SSE Target09 termination must not time out")
                    {
                        Ok(Some(chunk)) => stream_bytes.extend_from_slice(&chunk),
                        Err(_) => {
                            ended_with_transport_error = true;
                            break;
                        }
                        Ok(None) => break,
                    }
                }
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    disabled_ingress_expected,
                    "SSE Target09 must not reach the controlled origin"
                );
                assert!(matches!(
                    captures.try_recv(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
                let diagnostic = fs::read_to_string(&debug_log).unwrap_or_default();
                assert_target09(&diagnostic[diagnostic_offset..]);
                diagnostic_offset = diagnostic.len();
                let stream_text = String::from_utf8(stream_bytes).unwrap();
                assert!(
                    stream_text.starts_with(":"),
                    "SSE must emit a transport comment: {stream_text}"
                );
                assert!(
                    stream_text
                        .lines()
                        .all(|line| line.is_empty() || line.starts_with(':')),
                    "Target09 SSE must emit only comments, no business/error/DONE events: {stream_text}"
                );
                assert!(
                    ended_with_transport_error,
                    "Target09 SSE must abort instead of reaching clean EOF"
                );
                for &listener in &listeners {
                    assert_target_origin_listener_healthy(
                        &client,
                        listener,
                        "after SSE Target09",
                    )
                    .await;
                }

                let request = client
                    .post(&endpoint)
                    .json(&json!({"model":"client-test","input":"hello"}))
                    .build()
                    .unwrap();
                let nonstreaming =
                    timeout(TARGET_ORIGIN_EXCHANGE_TIMEOUT, client.execute(request))
                        .await
                        .expect("JSON Target09 termination must not time out");
                let nonstreaming = nonstreaming.expect_err(
                    "a Target09 failure must close the nonstreaming client without a payload",
                );
                assert!(!nonstreaming.is_timeout(), "{nonstreaming}");
                assert!(matches!(
                    captures.try_recv(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    disabled_ingress_expected,
                    "JSON Target09 must not reach the controlled origin"
                );
                let diagnostic = fs::read_to_string(&debug_log).unwrap_or_default();
                assert_target09(&diagnostic[diagnostic_offset..]);
                diagnostic_offset = diagnostic.len();
                for &listener in &listeners {
                    assert_target_origin_listener_healthy(
                        &client,
                        listener,
                        "after JSON Target09",
                    )
                    .await;
                }

                let wire = target_origin_raw_json(addr, "raw JSON Target09").await;
                assert!(
                    wire.is_empty(),
                    "JSON Target09 failure must send zero response bytes: {wire:?}"
                );
                let diagnostic = fs::read_to_string(&debug_log).unwrap_or_default();
                assert_target09(&diagnostic[diagnostic_offset..]);
                assert!(matches!(
                    captures.try_recv(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
                assert_eq!(
                    ingress.load(std::sync::atomic::Ordering::SeqCst),
                    disabled_ingress_expected,
                    "raw JSON Target09 must not reach the controlled origin"
                );
                for &listener in &listeners {
                    assert_target_origin_listener_healthy(
                        &client,
                        listener,
                        "after raw JSON Target09",
                    )
                    .await;
                }
            },
            "disabled provider Target09",
        )
        .await;
        TargetOriginPublicPhases { enabled, disabled }
    })
    .catch_unwind()
    .await;

    let upstream_cleanup = std::panic::AssertUnwindSafe(close_target_origin_upstream(
        success_shutdown,
        upstream_task,
        upstream_addr,
        "target-origin",
    ))
    .catch_unwind()
    .await;
    drop(env_guard);
    let ingress_after_upstream = ingress.load(std::sync::atomic::Ordering::SeqCst);
    let capture_after_upstream_empty = captures.try_recv().is_err();
    let fixture_path = fixture_home.path.clone();
    drop(fixture_home);
    let env_restored = std::env::var_os("V3_P6_TEST_KEY") == original_key
        && std::env::var_os("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE") == original_state
        && std::env::var_os("HOME") == original_home;
    let home_removed = !fixture_path.exists();
    eprintln!(
        "target-origin cleanup: upstream_released={} env_restored={env_restored} home_removed={home_removed} ingress_after_upstream={ingress_after_upstream} capture_empty={capture_after_upstream_empty} execution_failed={}",
        upstream_cleanup.is_ok(),
        execution.is_err()
    );
    TargetOriginPublicFixtureOutcome {
        execution,
        upstream_cleanup,
        ingress_after_upstream,
        capture_after_upstream_empty,
        env_restored,
        home_removed,
    }
}

#[tokio::test]
async fn target_origin_ingress_counter_observes_requests_before_provider_capture() {
    let _test_guard = TEST_LOCK.lock().await;
    let (_, mut captures, ingress, shutdown, task, address) = start_target_origin_upstream().await;
    let malformed = b"{\"model\":";
    let malformed_wire = target_origin_raw_request(
        address,
        format!(
            "POST /v1/responses HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            malformed.len()
        ),
        malformed,
        "malformed provider JSON proof",
    )
    .await;
    assert!(
        !malformed_wire.is_empty(),
        "the rejected JSON must receive an HTTP response"
    );
    assert_eq!(
        ingress.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "ingress must count malformed JSON before the handler parses it"
    );
    assert!(matches!(
        captures.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));

    let wrong_path_wire = target_origin_raw_request(
        address,
        format!(
            "POST /v1/unmatched HTTP/1.1\r\nHost: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
        b"",
        "unmatched provider route proof",
    )
    .await;
    assert!(
        !wrong_path_wire.is_empty(),
        "the unmatched route must receive an HTTP response"
    );
    assert_eq!(
        ingress.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "ingress must count an unmatched route before route matching"
    );
    assert!(matches!(
        captures.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    close_target_origin_upstream(shutdown, task, address, "ingress proof").await;
}

#[tokio::test]
async fn target_origin_stalled_body_times_out_and_releases_owned_upstream() {
    let _test_guard = TEST_LOCK.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, shutdown_rx) = oneshot::channel();
    let app = Router::new().route(
        "/v1/responses",
        post(|| async {
            Response::builder()
                .header("content-type", "application/json")
                .body(Body::from_stream(futures_util::stream::pending::<
                    Result<Vec<u8>, std::io::Error>,
                >()))
                .unwrap()
        }),
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    let client = reqwest::Client::new();
    let request = client
        .post(format!("http://{address}/v1/responses"))
        .json(&json!({"model":"client-test","input":"hello"}))
        .build()
        .unwrap();
    let result = std::panic::AssertUnwindSafe(target_origin_http(
        &client,
        request,
        "intentional stalled response body",
    ))
    .catch_unwind()
    .await;
    drop(client);
    close_target_origin_upstream(shutdown, task, address, "stalled body proof").await;
    let panic = result.err().expect("a stalled body must fail the exchange");
    let message = panic.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("intentional stalled response body exchange must not time out"),
        "{message}"
    );
    eprintln!("stalled body counterexample: timeout detected; owned upstream released");
}

#[tokio::test]
async fn anthropic_messages_provider_failure_uses_the_client_error_protocol() {
    let _test_guard = TEST_LOCK.lock().await;
    let (failure_base_url, failure_shutdown) =
        start_controlled_failure_upstream_all_protocols().await;
    let provider_base_url = failure_base_url
        .strip_suffix("/v1")
        .expect("controlled provider base URL must end in /v1")
        .to_string();
    std::env::set_var("V3_P6_ANTHROPIC_KEY", "secret-anthropic");
    let handle = spawn_v3_server_aggregate(anthropic_failure_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    // A final real Provider HTTP failure either wins before the SSE head is
    // committed and keeps its real HTTP response, or arrives after the
    // transport-only head and emits one Anthropic error event.
    let response = client
        .post(format!("http://{}/v1/messages", handle.listeners[0].addr))
        .header("anthropic-version", "2023-06-01")
        .json(&json!({
            "model":"anthropic-client",
            "max_tokens":64,
            "messages":[{"role":"user","content":"provider is unavailable"}],
            "stream":true
        }))
        .send()
        .await;
    {
        let response = response.expect("complete final HTTP error SSE projection");
        let sse_committed = response.status() == StatusCode::OK;
        if sse_committed {
            assert_eq!(response.headers()["content-type"], "text/event-stream");
        } else {
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(response.headers()["content-type"], "application/json");
        }
        let wire = response.text().await.expect("projected error must finish");
        assert!(!wire.contains("event: message_start"), "{wire}");
        let payload = if sse_committed {
            assert_eq!(wire.matches("event: error\n").count(), 1, "{wire}");
            wire.lines()
                .find_map(|line| line.strip_prefix("data: "))
                .expect("Anthropic error payload")
        } else {
            wire.as_str()
        };
        let error: Value = serde_json::from_str(payload).unwrap();
        if sse_committed {
            assert_eq!(error["type"], "error");
        }
        assert!(
            error.to_string().contains("controlled_unavailable"),
            "{error}"
        );
    }

    handle.shutdown().await;
    let json_handle = spawn_v3_server_aggregate(anthropic_failure_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let json_response = timeout(
        Duration::from_secs(5),
        client
            .post(format!(
                "http://{}/v1/messages",
                json_handle.listeners[0].addr
            ))
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model":"anthropic-client",
                "max_tokens":64,
                "messages":[{"role":"user","content":"provider is unavailable"}],
                "stream":false
            }))
            .send(),
    )
    .await
    .expect("fresh JSON request must finish after its only Provider attempt");
    let response = json_response.expect("complete final HTTP error projection");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let error: Value = response.json().await.unwrap();
    assert!(
        error.to_string().contains("controlled_unavailable"),
        "{error}"
    );

    std::env::remove_var("V3_P6_ANTHROPIC_KEY");
    json_handle.shutdown().await;
    failure_shutdown.send(()).unwrap();
}

#[tokio::test]
async fn responses_direct_followup_preserves_function_strict_presence() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("strict-presence-followup");
    // Stable public regression: JSON/SSE × strict true/false/absence, two business attempts.
    let mut original: Value = serde_json::from_str(
        r#"{
  "model": "client-test",
  "stream": false,
  "reasoning": {"effort": "medium"},
  "input": [
    {"role": "user", "content": [{"type": "input_text", "text": "Acceptance marker: PR390_GPT_5_JSON. Think through this task, then call acceptance_add exactly once with a=17 and b=25. Do not calculate the final answer before receiving the tool result. After the tool result, answer with the marker followed by the sum."}]},
    {"content": [{"text": "The user wants me to call acceptance_add with a=17 and b=25. Let me do that.", "type": "reasoning_text"}], "summary": [{"text": "The user wants me to call acceptance_add with a=17 and b=25. Let me do that.", "type": "summary_text"}], "type": "reasoning"},
    {"arguments": "{\"a\": 17, \"b\": 25}", "call_id": "call_00_5b97PyhFvP41SWnsrTVR6642", "name": "acceptance_add", "type": "function_call"}
  ],
  "tools": [{"type": "function", "name": "acceptance_add", "description": "Return the sum of the two integer arguments.", "parameters": {"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}}, "required": ["a", "b"], "additionalProperties": false}, "strict": true}],
  "tool_choice": "auto"
}"#,
    )
    .unwrap();
    // Only the user message is sent initially; these two items are provider output.
    let provider_output = original["input"].as_array().unwrap()[1..3].to_vec();
    original["input"].as_array_mut().unwrap().truncate(1);
    // bug03df769: a business schema property is not a proxy control resource.
    // The controlled peer compares the complete tools on both actual attempts.
    original["tools"][0]["parameters"]["properties"]["assignmentFields"] = json!({
        "type":"object",
        "properties":{"requiredCapabilities":{"type":"array","items":{"type":"string"}}},
        "required":["requiredCapabilities"]
    });

    struct StrictRoundtripState {
        captures: mpsc::UnboundedSender<ProviderCapture>,
        expected: Mutex<std::collections::VecDeque<Value>>,
        output: Vec<Value>,
    }

    async fn strict_roundtrip_upstream(
        State(state): State<Arc<StrictRoundtripState>>,
        headers: HeaderMap,
        axum::Json(body): axum::Json<Value>,
    ) -> Response<Body> {
        // The declared Responses health probe is separate from business attempts.
        if body
            == json!({
                "model":"wire-protocol",
                "input":[{"role":"user","content":[{"type":"input_text","text":"ping; reply pong"}]}],
                "stream":false
            })
        {
            return Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"id":"resp_probe","status":"completed","output_text":"pong"}"#,
                ))
                .unwrap();
        }
        state
            .captures
            .send(ProviderCapture::from_http(&headers, body.clone()))
            .unwrap();
        let mut expected = state.expected.lock().await;
        let accepted = expected.front().is_some_and(|request| {
            [
                "model",
                "tools",
                "input",
                "tool_choice",
                "reasoning",
                "stream",
            ]
            .iter()
            .all(|field| body.get(*field) == request.get(*field))
        });
        if !accepted {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Body::from("strict declaration or paired history mismatch"))
                .unwrap();
        }
        expected.pop_front();
        let followup = body["tool_choice"] == "none";
        let output = if followup {
            vec![
                json!({"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"42"}]}),
            ]
        } else {
            state.output.clone()
        };
        let response = json!({
            "id":if followup {"resp_strict_final"} else {"resp_strict_call"},
            "object":"response", "status":"completed", "model":"wire-protocol", "output":output
        });
        if body["stream"] == true {
            let mut wire = format!(
                "event: response.created\ndata: {}\n\n",
                json!({
                    "type":"response.created", "response":{"id":response["id"],"status":"in_progress","output":[]}
                })
            );
            for (index, item) in output.iter().enumerate() {
                wire.push_str(&format!(
                    "event: response.output_item.done\ndata: {}\n\n",
                    json!({
                        "type":"response.output_item.done", "output_index":index, "item":item
                    })
                ));
            }
            wire.push_str(&format!(
                "event: response.completed\ndata: {}\n\ndata: [DONE]\n\n",
                json!({
                    "type":"response.completed", "response":response
                })
            ));
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(wire))
                .unwrap()
        } else {
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(response.to_string()))
                .unwrap()
        }
    }

    let capture_dir = std::env::temp_dir().join(format!(
        "routecodex-4ce7349-strict-captures-{}",
        std::process::id()
    ));
    fs::create_dir_all(&capture_dir).unwrap();
    println!("strict presence upstream bodies: {}", capture_dir.display());

    let mut cases = Vec::new();
    let mut expected = std::collections::VecDeque::new();
    for stream in [false, true] {
        for (label, strict) in [
            ("true", Some(json!(true))),
            ("false", Some(json!(false))),
            ("absent", None),
        ] {
            let mut request = original.clone();
            request["stream"] = json!(stream);
            let tool = request["tools"][0].as_object_mut().unwrap();
            if let Some(value) = strict {
                tool.insert("strict".to_owned(), value);
            } else {
                tool.remove("strict");
            }
            let mut first_wire = request.clone();
            first_wire["model"] = json!("wire-protocol");
            expected.push_back(first_wire.clone());
            let mut followup_wire = first_wire;
            followup_wire["input"]
                .as_array_mut()
                .unwrap()
                .extend(provider_output.clone());
            followup_wire["input"].as_array_mut().unwrap().push(json!({
                "type":"function_call_output", "call_id":provider_output[1]["call_id"], "output":"{\"sum\":42}"
            }));
            followup_wire["tool_choice"] = json!("none");
            expected.push_back(followup_wire);
            cases.push((
                format!("{}-{label}", if stream { "sse" } else { "json" }),
                request,
            ));
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (captures_tx, mut captures) = mpsc::unbounded_channel();
    let (shutdown, shutdown_rx) = oneshot::channel();
    let state = Arc::new(StrictRoundtripState {
        captures: captures_tx,
        expected: Mutex::new(expected),
        output: provider_output.clone(),
    });
    let app = Router::new()
        .route("/v1/responses", post(strict_roundtrip_upstream))
        .with_state(Arc::clone(&state));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "controlled-strict-presence");
    let manifest = responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "responses",
        &base_url,
        "\"direct\"",
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();

    for (label, mut request) in cases {
        for turn in 0..2 {
            let response = client
                .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
                .header(
                    "accept",
                    if request["stream"] == true {
                        "text/event-stream"
                    } else {
                        "application/json"
                    },
                )
                .json(&request)
                .send()
                .await;
            let received = timeout(Duration::from_secs(5), captures.recv())
                .await
                .expect("first provider attempt must reach controlled upstream")
                .expect("controlled upstream must capture request");
            let capture_path = capture_dir.join(format!("{label}-turn{turn}-upstream-body.json"));
            fs::write(
                &capture_path,
                serde_json::to_vec_pretty(&received.body).unwrap(),
            )
            .unwrap();
            assert_eq!(
                received.body["tools"][0].get("strict"),
                request["tools"][0].get("strict"),
                "strict presence changed for {label}; body saved at {}",
                capture_path.display()
            );
            assert_eq!(received.body["tools"], request["tools"], "{label}: tools");
            assert_eq!(received.body["input"], request["input"], "{label}: history");
            assert_eq!(received.body["tool_choice"], request["tool_choice"]);
            assert_eq!(received.body["reasoning"], request["reasoning"]);
            assert_eq!(received.body["stream"], request["stream"]);
            let response = response.expect("public Responses request must complete");
            assert_eq!(response.status(), StatusCode::OK);
            let content_type = response.headers()["content-type"]
                .to_str()
                .unwrap()
                .to_owned();
            let wire = response
                .text()
                .await
                .expect("accepted provider response must complete");
            fs::write(
                capture_dir.join(format!("{label}-turn{turn}-client.txt")),
                &wire,
            )
            .unwrap();
            let body: Value = if request["stream"] == true {
                assert!(content_type.starts_with("text/event-stream"));
                let events: Vec<Value> = wire
                    .lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .filter(|data| *data != "[DONE]")
                    .map(|data| serde_json::from_str(data).unwrap())
                    .collect();
                assert!(!events.iter().any(|event| matches!(
                    event["type"].as_str(),
                    Some("error" | "response.failed")
                )));
                let completed = events
                    .iter()
                    .find(|event| event["type"] == "response.completed")
                    .expect("SSE completion");
                for item in completed["response"]["output"].as_array().unwrap() {
                    assert!(events
                        .iter()
                        .any(|event| event["type"] == "response.output_item.done"
                            && event["item"] == *item));
                }
                completed["response"].clone()
            } else {
                assert!(content_type.starts_with("application/json"));
                serde_json::from_str(&wire).unwrap()
            };
            assert_eq!(body["status"], "completed");
            if turn == 0 {
                assert_eq!(
                    body["output"],
                    json!(provider_output),
                    "complete provider output"
                );
                let call = body["output"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|item| item["type"] == "function_call")
                    .unwrap();
                assert_eq!(call["name"], "acceptance_add");
                let arguments: Value =
                    serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
                assert_eq!(arguments, json!({"a":17,"b":25}));
                let sum = arguments["a"].as_i64().unwrap() + arguments["b"].as_i64().unwrap();
                assert_eq!(sum, 42);
                let output = json!({"sum":sum}).to_string();
                let receipt = json!({"name":call["name"], "call_id":call["call_id"], "arguments":arguments, "output":output});
                fs::write(
                    capture_dir.join(format!("{label}-execution-receipt.json")),
                    serde_json::to_vec_pretty(&receipt).unwrap(),
                )
                .unwrap();
                request["input"]
                    .as_array_mut()
                    .unwrap()
                    .extend(body["output"].as_array().unwrap().clone());
                request["input"].as_array_mut().unwrap().push(json!({"type":"function_call_output", "call_id":call["call_id"], "output":output}));
                request["tool_choice"] = json!("none");
            } else {
                assert_eq!(body["output"][0]["content"][0]["text"], "42");
            }
            assert!(
                timeout(Duration::from_millis(100), captures.recv())
                    .await
                    .is_err(),
                "unexpected extra business attempt"
            );
        }
    }
    assert!(
        state.expected.lock().await.is_empty(),
        "all twelve business attempts accepted"
    );

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
}

#[tokio::test]
async fn responses_direct_declared_namespace_restores_mcp_identity_for_public_consumer() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("direct-namespace-identity");
    // This case counts provider attempts and pairs the follow-up history, so the
    // Chat Process continuation must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "controlled-namespace-identity");

    #[derive(Clone)]
    struct NamespaceIdentityState {
        captures: mpsc::UnboundedSender<ProviderCapture>,
    }

    async fn namespace_identity_upstream(
        State(state): State<Arc<NamespaceIdentityState>>,
        headers: HeaderMap,
        axum::Json(body): axum::Json<Value>,
    ) -> Response<Body> {
        state
            .captures
            .send(ProviderCapture::from_http(&headers, body.clone()))
            .unwrap();
        let input_text =
            serde_json::to_string(body.get("input").unwrap_or(&Value::Null)).unwrap_or_default();
        let has_tool_output = body
            .get("input")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("type").and_then(Value::as_str) == Some("function_call_output")
                })
            });
        let declares = |name: &str| {
            body.get("tools")
                .and_then(Value::as_array)
                .is_some_and(|tools| {
                    tools.iter().any(|tool| {
                        tool.get("name").and_then(Value::as_str) == Some(name)
                            || tool.pointer("/function/name").and_then(Value::as_str) == Some(name)
                    })
                })
        };
        let output = if has_tool_output {
            json!([{
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "NS_DIRECT_ROUNDTRIP_DONE"}]
            }])
        } else if input_text.contains("NS_REQUEST_B") {
            json!([{
                "type": "function_call",
                "call_id": "call_ns_request_b",
                "name": "mcp__codex_app__list_threads",
                "arguments": "{\"limit\":1}"
            }])
        } else if input_text.contains("NS_UNDECLARED") {
            json!([{
                "type": "function_call",
                "call_id": "call_ns_undeclared",
                "name": "mcp__undeclared__tool",
                "arguments": "{}"
            }])
        } else if input_text.contains("NS_ORDINARY_DOUBLE_UNDERSCORE") {
            json!([{
                "type": "function_call",
                "call_id": "call_ns_ordinary",
                "name": "mcp__workspace",
                "arguments": "{}"
            }])
        } else if input_text.contains("NS_EXISTING_NAMESPACE") {
            json!([{
                "type": "function_call",
                "call_id": "call_ns_existing",
                "name": "existing",
                "namespace": "mcp__provider",
                "arguments": "{}"
            }])
        } else if declares("mcp__codex_app__list_threads")
            || input_text.contains("NS_DIRECT_ROUNDTRIP")
        {
            json!([{
                "type": "function_call",
                "call_id": "call_ns_list_threads",
                "name": "mcp__codex_app__list_threads",
                "arguments": "{\"limit\":1}"
            }])
        } else if declares("mcp__codex_apps__gmail___archive_emails") {
            json!([{
                "type": "function_call",
                "call_id": "call_ns_archive",
                "name": "mcp__codex_apps__gmail___archive_emails",
                "arguments": "{\"thread_ids\":[\"t1\"]}"
            }])
        } else {
            json!([{
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "NS_DIRECT_NO_CALL"}]
            }])
        };
        let response = json!({
            "id": "resp_ns_identity",
            "object": "response",
            "status": "completed",
            "model": "wire-protocol",
            "output": output
        });
        if body.get("stream").and_then(Value::as_bool) == Some(true) {
            let mut wire = format!(
                "event: response.created\ndata: {}\n\n",
                json!({
                    "type": "response.created",
                    "response": {"id": "resp_ns_identity", "status": "in_progress", "output": []}
                })
            );
            for (index, item) in output.as_array().unwrap().iter().enumerate() {
                wire.push_str(&format!(
                    "event: response.output_item.added\ndata: {}\n\n",
                    json!({
                        "type": "response.output_item.added",
                        "output_index": index,
                        "item": item
                    })
                ));
                wire.push_str(&format!(
                    "event: response.output_item.done\ndata: {}\n\n",
                    json!({
                        "type": "response.output_item.done",
                        "output_index": index,
                        "item": item
                    })
                ));
            }
            wire.push_str(&format!(
                "event: response.completed\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"type": "response.completed", "response": response})
            ));
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(wire))
                .unwrap()
        } else {
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(response.to_string()))
                .unwrap()
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (captures_tx, mut captures) = mpsc::unbounded_channel();
    let (shutdown, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(namespace_identity_upstream))
        .with_state(Arc::new(NamespaceIdentityState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    let manifest = responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "responses",
        &base_url,
        r#""direct""#,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let declared_tool = json!({
        "type": "namespace",
        "name": "mcp__codex_app",
        "tools": [{
            "type": "function",
            "name": "list_threads",
            "description": "List threads",
            "parameters": {"type": "object", "properties": {"limit": {"type": "integer"}}}
        }]
    });

    for stream in [false, true] {
        let request = json!({
            "model": "client-test",
            "stream": stream,
            "input": [{
                "role": "user",
                "content": [{"type": "input_text", "text": "NS_DIRECT_ROUNDTRIP list_threads"}]
            }],
            "tools": [declared_tool.clone()]
        });
        let response = client
            .post(&endpoint)
            .header(
                "accept",
                if stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            )
            .json(&request)
            .send()
            .await
            .expect("public Direct Responses request must complete");
        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response.headers()["content-type"]
            .to_str()
            .unwrap()
            .to_owned();
        let wire = response.text().await.unwrap();
        let first_capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .expect("first provider attempt must reach controlled upstream")
            .expect("controlled upstream must capture first request");
        let provider_tools = first_capture.body["tools"].as_array().unwrap();
        assert!(
            provider_tools.iter().any(|tool| {
                tool.get("name").and_then(Value::as_str) == Some("mcp__codex_app__list_threads")
                    || tool.pointer("/function/name").and_then(Value::as_str)
                        == Some("mcp__codex_app__list_threads")
            }),
            "provider-bound declaration must carry the flattened namespace name: {}",
            first_capture.body
        );

        let call = if stream {
            assert!(content_type.starts_with("text/event-stream"));
            let events = wire
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter(|data| *data != "[DONE]")
                .map(|data| serde_json::from_str::<Value>(data).unwrap())
                .collect::<Vec<_>>();
            let added = events
                .iter()
                .find(|event| event["type"] == "response.output_item.added")
                .expect("client SSE must include response.output_item.added");
            let done = events
                .iter()
                .find(|event| event["type"] == "response.output_item.done")
                .expect("client SSE must include response.output_item.done");
            let completed = events
                .iter()
                .find(|event| event["type"] == "response.completed")
                .expect("client SSE must include response.completed");
            let call = completed["response"]["output"][0].clone();
            for item in [&added["item"], &done["item"], &call] {
                assert_eq!(item["call_id"], "call_ns_list_threads");
                assert_eq!(item["arguments"], "{\"limit\":1}");
                assert_eq!(
                    item["namespace"], "mcp__codex_app",
                    "client SSE item must carry the declared namespace: {item}"
                );
                assert_eq!(
                    item["name"], "list_threads",
                    "client SSE item must carry the declared tool leaf: {item}"
                );
            }
            call
        } else {
            assert!(content_type.starts_with("application/json"));
            let body: Value = serde_json::from_str(&wire).unwrap();
            let call = body["output"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["type"] == "function_call")
                .cloned()
                .expect("client JSON must carry the function call");
            assert_eq!(call["call_id"], "call_ns_list_threads");
            assert_eq!(call["arguments"], "{\"limit\":1}");
            assert_eq!(
                call["namespace"], "mcp__codex_app",
                "client JSON must carry the declared namespace: {call}"
            );
            assert_eq!(
                call["name"], "list_threads",
                "client JSON must carry the declared tool leaf: {call}"
            );
            call
        };

        let output = match (call["namespace"].as_str(), call["name"].as_str()) {
            (Some("mcp__codex_app"), Some("list_threads")) => {
                json!({"threads": [{"id": "thread-1"}], "read_only": true})
            }
            _ => panic!("consumer unsupported call: {}", call),
        };
        let output_text = output.to_string();

        let mut followup = request.clone();
        followup["input"].as_array_mut().unwrap().push(call.clone());
        followup["input"].as_array_mut().unwrap().push(json!({
            "type": "function_call_output",
            "call_id": call["call_id"],
            "output": output_text
        }));
        followup["tool_choice"] = json!("none");
        let second = client
            .post(&endpoint)
            .header(
                "accept",
                if stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            )
            .json(&followup)
            .send()
            .await
            .expect("public Direct follow-up request must complete");
        assert_eq!(second.status(), StatusCode::OK);
        let second_wire = second.text().await.unwrap();
        let second_capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .expect("second provider attempt must reach controlled upstream")
            .expect("controlled upstream must capture second request");
        let second_input = second_capture.body["input"].as_array().unwrap();
        let paired_call = second_input
            .iter()
            .find(|item| {
                item["type"] == "function_call" && item["call_id"] == "call_ns_list_threads"
            })
            .expect("follow-up provider request must retain the function call");
        let paired_output = second_input
            .iter()
            .find(|item| {
                item["type"] == "function_call_output" && item["call_id"] == "call_ns_list_threads"
            })
            .expect("follow-up provider request must retain the paired tool output");
        assert_eq!(paired_call["call_id"], paired_output["call_id"]);
        assert_eq!(paired_output["output"], output_text);
        assert!(
            second_wire.contains("NS_DIRECT_ROUNDTRIP_DONE"),
            "follow-up client response must carry the completed business response: {second_wire}"
        );
    }

    for (marker, expected_name, expected_namespace, expected_call_id) in [
        (
            "NS_UNDECLARED",
            "mcp__undeclared__tool",
            None,
            "call_ns_undeclared",
        ),
        (
            "NS_ORDINARY_DOUBLE_UNDERSCORE",
            "mcp__workspace",
            None,
            "call_ns_ordinary",
        ),
        (
            "NS_EXISTING_NAMESPACE",
            "existing",
            Some("mcp__provider"),
            "call_ns_existing",
        ),
        (
            "NS_REQUEST_B",
            "mcp__codex_app__list_threads",
            None,
            "call_ns_request_b",
        ),
    ] {
        let request = json!({
            "model": "client-test",
            "stream": false,
            "input": [{
                "role": "user",
                "content": [{"type": "input_text", "text": marker}]
            }],
            "tools": [{
                "type": "namespace",
                "name": "mcp__declared",
                "tools": [{
                    "type": "function",
                    "name": "existing",
                    "parameters": {"type": "object"}
                }]
            }]
        });
        let response = client
            .post(&endpoint)
            .json(&request)
            .send()
            .await
            .expect("negative namespace request must complete");
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        let call = body["output"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "function_call")
            .cloned()
            .expect("negative case must return a function call");
        let _capture = timeout(Duration::from_secs(5), captures.recv())
            .await
            .expect("negative provider attempt must reach controlled upstream")
            .expect("controlled upstream must capture negative request");
        assert_eq!(call["call_id"], expected_call_id);
        assert_eq!(call["name"], expected_name);
        match expected_namespace {
            Some(namespace) => assert_eq!(call["namespace"], namespace),
            None => assert!(
                call.get("namespace").is_none(),
                "undeclared or request-local identity must not gain namespace: {call}"
            ),
        }
    }

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
}

#[derive(Clone)]
struct NamespacePublicUpstreamState {
    captures: mpsc::UnboundedSender<ProviderCapture>,
}

fn namespace_public_tool_wire_name(tool: &Value) -> Option<&str> {
    tool.get("name")
        .and_then(Value::as_str)
        .or_else(|| tool.pointer("/function/name").and_then(Value::as_str))
}

fn namespace_public_tool_description(tool: &Value) -> Option<&str> {
    tool.get("description").and_then(Value::as_str).or_else(|| {
        tool.pointer("/function/description")
            .and_then(Value::as_str)
    })
}

fn namespace_public_provider_tools(body: &Value) -> Vec<Value> {
    fn collect(tools: &[Value], path: &mut Vec<String>, output: &mut Vec<Value>) {
        for tool in tools {
            if tool["type"] == "namespace" {
                path.push(tool["name"].as_str().unwrap().to_owned());
                collect(tool["tools"].as_array().unwrap(), path, output);
                path.pop();
            } else {
                let mut tool = tool.clone();
                if !path.is_empty() {
                    if let Some(name) = tool["name"].as_str().map(str::to_owned) {
                        tool["name"] = json!(format!("{}__{name}", path.join("__")));
                        tool["namespace"] = json!(path.join("."));
                        tool["leaf"] = json!(name);
                    }
                }
                output.push(tool);
            }
        }
    }
    let mut tools = body
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for item in body["input"].as_array().into_iter().flatten() {
        if item["type"] == "additional_tools" {
            collect(
                item["tools"].as_array().unwrap(),
                &mut Vec::new(),
                &mut tools,
            );
        }
    }
    tools
}

const COLLISION_CALL: &str = "call_ns_additional_collision";

fn check_collision_namespace_attempt(body: &Value, tools: &[Value]) -> Option<bool> {
    let input = body["input"].as_array()?;
    let latest = tools
        .iter()
        .find(|tool| tool["description"] == format!("NS_DECL:{COLLISION_CALL}"))?;
    let previous = tools
        .iter()
        .find(|tool| tool["description"] == "Prior collision schema");
    let alias = latest["name"].as_str();
    let state = |id: &str, ty: &str| {
        input
            .iter()
            .find(|item| item["type"] == ty && item["call_id"] == id)
    };
    let prior_call = state("prior_collision", "function_call");
    let prior_output = state("prior_collision", "function_call_output");
    let wrong_kind = state("wrong_kind_history", "function_call");
    let carriers: Vec<_> = input
        .iter()
        .enumerate()
        .filter(|(_, item)| item["type"] == "additional_tools")
        .collect();
    let local_flat_declaration = |description: &str, argument: &str| {
        json!({
            "type":"function", "name":"fixture__lookup_1", "description":description,
            "opaque":argument, "parameters":{"type":"object","properties":{(argument):{"type":"integer"}}}
        })
    };
    let ordered_carriers = match carriers.as_slice() {
        [(old, old_carrier), (new, new_carrier)] => {
            let call = input.iter().position(|item| {
                item["call_id"] == "prior_collision" && item["type"] == "function_call"
            });
            let output = input.iter().position(|item| {
                item["call_id"] == "prior_collision" && item["type"] == "function_call_output"
            });
            matches!((call, output), (Some(call), Some(output)) if *old < call && call < output && output < *new)
                && old_carrier["tools"][0]
                    == local_flat_declaration("Prior collision schema", "old_probe")
                && new_carrier["tools"].as_array().is_some_and(|tools| {
                    tools.contains(&local_flat_declaration(
                        &format!("NS_DECL:{COLLISION_CALL}"),
                        "probe",
                    ))
                })
        }
        _ => false,
    };
    let keeps_history = previous.is_some_and(|tool| {
        tool["name"] == latest["name"]
            && tool["parameters"]["properties"]["old_probe"]["type"] == "integer"
            && tool["opaque"] == "old_probe"
    }) && prior_call.is_some_and(|item| {
        item["name"] == latest["name"] && item["arguments"] == "{\"old_probe\":2}"
    }) && prior_output.is_some_and(|item| item["output"] == "prior result")
        && wrong_kind
            .is_some_and(|item| item["name"] == "native.keep" && item.get("namespace").is_none());
    let has_declarations = alias == Some("fixture__lookup_1")
        && latest["parameters"]["properties"]["probe"]["type"] == "integer"
        && latest["opaque"] == "probe"
        && tools.iter().any(|tool| {
            tool["name"] == "fixture__lookup" && tool["description"] == "NS_PLAIN:fixture__lookup"
        })
        && tools.iter().any(|tool| {
            tool["namespace"] == "native" && tool["leaf"] == "keep" && tool["type"] == "custom"
        });
    if !ordered_carriers || !keeps_history || !has_declarations {
        return Some(false);
    }
    if body["tool_choice"] == "none" {
        return Some(
            state(COLLISION_CALL, "function_call").is_some_and(|item| {
                item["name"] == latest["name"] && item["arguments"] == "{\"probe\":1}"
            }) && state(COLLISION_CALL, "function_call_output").is_some_and(|item| {
                item["output"] == "{\"handled\":\"lookup\",\"read_only\":true,\"result\":42}"
            }) && [
                ("wrong_kind_response", "fixture__lookup_1", "raw wrong kind"),
                ("unemitted_alias", "native__keep", "raw undeclared spelling"),
            ]
            .into_iter()
            .all(|(id, name, input)| {
                state(id, "custom_tool_call").is_some_and(|item| {
                    item["name"] == name
                        && item["input"] == input
                        && item.get("namespace").is_none()
                }) && state(id, "custom_tool_call_output")
                    .is_some_and(|item| item["output"] == "unsupported fixture tool")
            }),
        );
    }
    Some(
        body["tool_choice"]
            == json!({
                "type":"allowed_tools","mode":"required","tools":[
                    {"type":"function","name":"fixture__lookup_1"},
                    {"type":"custom","namespace":"native","name":"keep"},
                    {"type":"mcp","server_label":"remote","name":"fixture.lookup"}
                ]
            }),
    )
}

async fn namespace_public_upstream(
    State(state): State<Arc<NamespacePublicUpstreamState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();
    let tools = namespace_public_provider_tools(&body);
    let collision = check_collision_namespace_attempt(&body, &tools);
    if let Some(dotted) = tools
        .iter()
        .find(|tool| tool["description"] == "NS_DECL:call_ns_dotted_flat")
    {
        let name = namespace_public_tool_wire_name(dotted);
        let history = body["input"].as_array().unwrap();
        let binding_ok = name == Some("probe_lookup_1")
            && match body["tool_choice"].as_str() {
                Some("none") => {
                    history.iter().any(|item| {
                        item["type"] == "function_call"
                            && item["call_id"] == "call_ns_dotted_flat"
                            && item["name"] == "probe_lookup_1"
                            && item["arguments"] == "{\"probe\":1}"
                    }) && history.iter().any(|item| {
                        item["type"] == "function_call_output"
                            && item["call_id"] == "call_ns_dotted_flat"
                            && item["output"] == "{\"handled\":\"probe.lookup\",\"read_only\":true}"
                    })
                }
                _ => body["tool_choice"]["name"] == "probe_lookup_1",
            };
        if !binding_ok {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Body::from(
                    "invalid flat function binding or paired history",
                ))
                .unwrap();
        }
    }
    if collision == Some(false) {
        return Response::builder()
            .status(StatusCode::UNPROCESSABLE_ENTITY)
            .body(Body::from(
                "namespace declaration, selection or paired result mismatched",
            ))
            .unwrap();
    }
    let has_tool_output = if collision.is_some() {
        body["tool_choice"] == "none"
    } else {
        body.get("input")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    matches!(
                        item.get("type").and_then(Value::as_str),
                        Some("function_call_output" | "custom_tool_call_output")
                    )
                })
            })
    };
    let output = if has_tool_output {
        json!([{
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": "NS_CASE_DONE"}]
        }])
    } else {
        let discovered = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "tool_search_output")
            .flat_map(|item| item["tools"].as_array().into_iter().flatten())
            .filter_map(namespace_public_tool_wire_name)
            .collect::<std::collections::BTreeSet<_>>();
        let mut calls = tools
            .iter()
            .filter_map(|tool| {
                let call_id = namespace_public_tool_description(tool)?.strip_prefix("NS_DECL:")?;
                let wire_name = namespace_public_tool_wire_name(tool)?;
                let namespace = tool["namespace"].as_str().filter(|_| !discovered.contains(wire_name));
                let name = namespace.and_then(|_| tool["leaf"].as_str()).unwrap_or(wire_name);
                let mut call = if tool.get("type").and_then(Value::as_str) == Some("custom") {
                    json!({"type":"custom_tool_call","call_id":call_id,"name":name,"input":"raw_probe"})
                } else {
                    json!({"type":"function_call","call_id":call_id,"name":name,"arguments":"{\"probe\":1}"})
                };
                if let Some(namespace) = namespace {
                    call["namespace"] = json!(namespace);
                }
                Some(call)
            })
            .collect::<Vec<_>>();
        if collision.is_some() {
            calls.push(json!({"type":"custom_tool_call","call_id":"wrong_kind_response","name":"fixture__lookup_1","input":"raw wrong kind"}));
            calls.push(json!({"type":"custom_tool_call","call_id":"unemitted_alias","name":"native__keep","input":"raw undeclared spelling"}));
        }
        if calls.is_empty() {
            json!([{
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "NS_CASE_NO_DECLARATION"}]
            }])
        } else {
            Value::Array(calls)
        }
    };
    let response = json!({
        "id": "resp_ns_public",
        "object": "response",
        "status": "completed",
        "model": "wire-protocol",
        "output": output
    });
    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        let mut wire = format!(
            "event: response.created\ndata: {}\n\n",
            json!({
                "type": "response.created",
                "response": {"id": "resp_ns_public", "status": "in_progress", "output": []}
            })
        );
        for (index, item) in output.as_array().unwrap().iter().enumerate() {
            wire.push_str(&format!(
                "event: response.output_item.added\ndata: {}\n\n",
                json!({
                    "type": "response.output_item.added",
                    "output_index": index,
                    "item": item
                })
            ));
            wire.push_str(&format!(
                "event: response.output_item.done\ndata: {}\n\n",
                json!({
                    "type": "response.output_item.done",
                    "output_index": index,
                    "item": item
                })
            ));
        }
        wire.push_str(&format!(
            "event: response.completed\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"type": "response.completed", "response": response})
        ));
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(wire))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(response.to_string()))
            .unwrap()
    }
}

fn namespace_public_client_call(wire: &str, stream: bool, call_id: &str) -> Value {
    if stream {
        let events = wire
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter(|data| *data != "[DONE]")
            .map(|data| serde_json::from_str::<Value>(data).unwrap())
            .collect::<Vec<_>>();
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap_or_else(|| panic!("client SSE must include response.completed: {wire}"));
        let call = completed["response"]["output"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["call_id"] == call_id)
            .cloned()
            .unwrap_or_else(|| panic!("client SSE must carry call {call_id}: {wire}"));
        for kind in ["response.output_item.added", "response.output_item.done"] {
            let item = events
                .iter()
                .find(|event| event["type"] == kind && event["item"]["call_id"] == call_id)
                .unwrap_or_else(|| panic!("client SSE must include {kind} for {call_id}: {wire}"));
            assert_eq!(item["item"]["namespace"], call["namespace"]);
            assert_eq!(item["item"]["name"], call["name"]);
            assert_eq!(item["item"]["type"], call["type"]);
            assert_eq!(item["item"]["input"], call["input"]);
            assert_eq!(item["item"]["arguments"], call["arguments"]);
        }
        call
    } else {
        let body: Value = serde_json::from_str(wire).unwrap();
        body["output"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["call_id"] == call_id)
            .cloned()
            .unwrap_or_else(|| panic!("client JSON must carry call {call_id}: {wire}"))
    }
}

#[tokio::test]
async fn namespace_wire_bindings_preserve_plain_calls_colliding_paths_and_native_custom() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("namespace-wire-binding-consumer");
    // This case counts upstream attempts, so the Chat Process continuation
    // must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var(
        "V3_PROTOCOL_DECISION_KEY",
        "namespace-wire-binding-consumer",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let (tx, mut captures) = mpsc::unbounded_channel();
    let (shutdown, rx) = oneshot::channel();
    tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/responses", post(namespace_public_upstream))
                .with_state(Arc::new(NamespacePublicUpstreamState { captures: tx })),
        )
        .with_graceful_shutdown(async {
            let _ = rx.await;
        })
        .await
        .unwrap();
    });
    let handle = spawn_v3_server_aggregate(responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "responses",
        &base,
        r#""direct""#,
    ))
    .await
    .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::new();
    for stream in [false, true] {
        let mut request = json!({"model":"gpt-5.5","stream":stream,"input":[{"role":"user","content":"read local probes"}],
            "tool_choice":{"type":"function","name":"alpha__read"},"tools":[
            {"type":"function","name":"alpha__read","description":"NS_DECL:plain","parameters":{"type":"object"}},
            {"type":"namespace","name":"alpha","tools":[
                {"type":"function","name":"read","description":"NS_DECL:namespaced","parameters":{"type":"object"}},
                {"type":"function","name":"beta__read","description":"NS_DECL:separator","parameters":{"type":"object"}},
                {"type":"custom","name":"read","description":"NS_DECL:custom","format":{"type":"text"}}]},
            {"type":"namespace","name":"alpha__beta","tools":[
                {"type":"function","name":"read","description":"NS_DECL:nested-collision","parameters":{"type":"object"}}]}
        ]});
        let response = client.post(&endpoint).json(&request).send().await.unwrap();
        let status = response.status();
        let wire = response.text().await.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "all declared identities must reach provider: {wire}"
        );
        let first = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        println!("namespace_binding_first_wire={}", first.body);
        let tools = namespace_public_provider_tools(&first.body);
        let bindings: std::collections::BTreeMap<_, _> = tools
            .iter()
            .filter_map(|t| {
                Some((
                    namespace_public_tool_description(t)?
                        .strip_prefix("NS_DECL:")?
                        .to_owned(),
                    namespace_public_tool_wire_name(t)?.to_owned(),
                ))
            })
            .collect();
        assert_eq!(
            bindings.len(),
            5,
            "declarations/kinds must survive: {}",
            first.body
        );
        assert_eq!(
            bindings
                .values()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            5
        );
        assert_eq!(first.body["tool_choice"]["name"], bindings["plain"]);
        for (id, namespace, name, kind) in [
            ("plain", None, "alpha__read", "function_call"),
            ("namespaced", Some("alpha"), "read", "function_call"),
            ("separator", Some("alpha"), "beta__read", "function_call"),
            (
                "nested-collision",
                Some("alpha__beta"),
                "read",
                "function_call",
            ),
            ("custom", Some("alpha"), "read", "custom_tool_call"),
        ] {
            let call = namespace_public_client_call(&wire, stream, id);
            assert_eq!(call["name"], name, "{id}: {call}");
            assert_eq!(call["namespace"].as_str(), namespace, "{id}: {call}");
            assert_eq!(call["type"], kind, "{id}: {call}");
            let output = if kind == "custom_tool_call" {
                assert_eq!(call["input"], "raw_probe");
                "custom_tool_call_output"
            } else {
                assert_eq!(call["arguments"], "{\"probe\":1}");
                "function_call_output"
            };
            // A real local consumer dispatches by the original namespace/name/kind.
            let handled = format!("READ_ONLY:{id}");
            request["input"].as_array_mut().unwrap().push(call);
            request["input"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":output,"call_id":id,"output":handled}));
        }
        request["tool_choice"] = json!("none");
        let second = client.post(&endpoint).json(&request).send().await.unwrap();
        assert_eq!(second.status(), StatusCode::OK);
        assert!(second.text().await.unwrap().contains("NS_CASE_DONE"));
        let second = timeout(Duration::from_secs(5), captures.recv())
            .await
            .unwrap()
            .unwrap();
        println!("namespace_binding_followup_wire={}", second.body);
        for (id, name) in bindings {
            let history = second.body["input"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| {
                    v["call_id"] == id
                        && matches!(
                            v["type"].as_str(),
                            Some("function_call" | "custom_tool_call")
                        )
                })
                .unwrap();
            assert_eq!(
                history["name"], name,
                "paired history must use same wire binding"
            );
            let output = second.body["input"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| {
                    v["call_id"] == id
                        && matches!(
                            v["type"].as_str(),
                            Some("function_call_output" | "custom_tool_call_output")
                        )
                })
                .unwrap();
            assert_eq!(output["output"], format!("READ_ONLY:{id}"));
        }
    }
    assert!(handle.shutdown().await.is_empty());
    let _ = shutdown.send(());
}

struct NamespacePublicCase {
    native_additional: bool,
    label: &'static str,
    call_id: &'static str,
    expected_provider_name: Option<&'static str>,
    expected_namespace: &'static str,
    expected_name: &'static str,
    stream: bool,
    expect_provider_choice: bool,
    distinct_from_description: Option<&'static str>,
}

async fn run_namespace_public_case(
    client: &reqwest::Client,
    endpoint: &str,
    captures: &mut mpsc::UnboundedReceiver<ProviderCapture>,
    case: &NamespacePublicCase,
    request: Value,
) -> String {
    let response = client
        .post(endpoint)
        .header(
            "accept",
            if case.stream {
                "text/event-stream"
            } else {
                "application/json"
            },
        )
        .json(&request)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!(
                "[{}] public request must complete through /v1/responses: {error}",
                case.label
            )
        });
    let status = response.status();
    let content_type = response.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_owned();
    let wire = response.text().await.unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "[{}] public request must succeed: {wire}",
        case.label
    );
    assert!(
        content_type.starts_with(if case.stream {
            "text/event-stream"
        } else {
            "application/json"
        }),
        "[{}] unexpected client content type {content_type}",
        case.label
    );

    let first_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap_or_else(|_| {
            panic!(
                "[{}] first provider attempt must reach controlled upstream",
                case.label
            )
        })
        .unwrap_or_else(|| {
            panic!(
                "[{}] controlled upstream must capture first request",
                case.label
            )
        });
    if request["input"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["type"] == "tool_search_output" && item["call_id"] == "search_nested")
    {
        let wire_input = first_capture.body["input"].as_array().unwrap();
        let discovery = wire_input
            .iter()
            .find(|item| item["type"] == "tool_search_output" && item["call_id"] == "search_nested")
            .expect("the provider must receive the original discovery result");
        assert!(
            discovery["tools"].as_array().unwrap().iter().any(|tool| {
                tool["type"] == "function"
                    && tool["name"] == "outer__inner__leaf"
                    && tool["description"] == "NS_DECL:call_ns_nested"
            }),
            "the provider must receive the declared discovery alias: {discovery}"
        );
        let additional = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "additional_tools")
            .unwrap();
        assert!(
            wire_input.contains(additional),
            "the native declaration must remain in its carrier"
        );
    }
    let provider_tools = namespace_public_provider_tools(&first_capture.body);
    let expected_description = format!("NS_DECL:{}", case.call_id);
    let declared = provider_tools
        .iter()
        .find(|tool| {
            namespace_public_tool_description(tool)
                .is_some_and(|description| description == expected_description)
        })
        .unwrap_or_else(|| {
            panic!(
                "[{}] provider-bound tools must declare {expected_description}; client_wire={wire}; provider_body={}",
                case.label, first_capture.body
            )
        });
    let wire_name = namespace_public_tool_wire_name(declared)
        .unwrap_or_else(|| {
            panic!(
                "[{}] declared tool must have a wire name: {declared}",
                case.label
            )
        })
        .to_owned();
    if let Some(expected) = case.expected_provider_name {
        assert_eq!(
            wire_name, expected,
            "[{}] provider-bound declaration must use the flattened namespace name: {}",
            case.label, first_capture.body
        );
    }
    if let Some(plain_description) = case.distinct_from_description {
        let plain = provider_tools
            .iter()
            .find(|tool| {
                namespace_public_tool_description(tool)
                    .is_some_and(|description| description == plain_description)
            })
            .unwrap_or_else(|| {
                panic!(
                    "[{}] provider-bound tools must keep colliding declaration {plain_description}: {}",
                    case.label, first_capture.body
                )
            });
        let plain_name = namespace_public_tool_wire_name(plain).unwrap_or_else(|| {
            panic!(
                "[{}] colliding plain declaration must have a wire name: {plain}",
                case.label
            )
        });
        assert_ne!(
            plain_name, wire_name,
            "[{}] colliding declarations must receive distinct wire names: {}",
            case.label, first_capture.body
        );
    }
    if case.expect_provider_choice {
        assert_eq!(
            first_capture.body["tool_choice"]["name"].as_str(),
            Some(wire_name.as_str()),
            "[{}] provider-bound tool_choice must be synchronized with the declaration; client_wire={wire}; provider_body={}",
            case.label,
            first_capture.body
        );
    }

    let call = namespace_public_client_call(&wire, case.stream, case.call_id);
    let mut rejected = Vec::new();
    if case.call_id == COLLISION_CALL {
        for (id, name, input) in [
            ("wrong_kind_response", "fixture__lookup_1", "raw wrong kind"),
            ("unemitted_alias", "native__keep", "raw undeclared spelling"),
        ] {
            let untouched = namespace_public_client_call(&wire, case.stream, id);
            assert_eq!(untouched["type"], "custom_tool_call");
            assert_eq!(untouched["name"], name);
            assert_eq!(untouched["input"], input);
            assert!(untouched.get("namespace").is_none());
            rejected.push(untouched);
        }
    }
    let expected_namespace =
        (!case.expected_namespace.is_empty()).then_some(case.expected_namespace);
    assert_eq!(
        call.get("namespace").and_then(Value::as_str),
        expected_namespace,
        "[{}] client identity namespace: {call}; client_wire={wire}",
        case.label
    );
    assert_eq!(
        call["name"], case.expected_name,
        "[{}] client identity leaf: {call}; client_wire={wire}",
        case.label
    );
    let custom = declared["type"] == "custom";
    assert_eq!(
        call["type"],
        if custom {
            "custom_tool_call"
        } else {
            "function_call"
        }
    );
    if custom {
        assert_eq!(call["input"], "raw_probe", "{}: {call}", case.label);
        assert_eq!(declared["format"], json!({"type":"text"}));
    } else {
        assert_eq!(call["arguments"], "{\"probe\":1}", "{}: {call}", case.label);
    }
    assert_eq!(call["call_id"], case.call_id);

    let mut output = json!({"handled": call["name"], "read_only": true});
    if case.call_id == COLLISION_CALL {
        let arguments: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        output["result"] = json!(arguments["probe"].as_i64().unwrap() + 41);
    }
    let output_text = output.to_string();

    let mut followup = request.clone();
    followup["input"].as_array_mut().unwrap().push(call.clone());
    followup["input"].as_array_mut().unwrap().push(json!({
        "type": if custom { "custom_tool_call_output" } else { "function_call_output" },
        "call_id": case.call_id,
        "output": output_text
    }));
    for rejected_call in rejected {
        let error = json!({"type":"custom_tool_call_output", "call_id":rejected_call["call_id"], "output":"unsupported fixture tool"});
        followup["input"]
            .as_array_mut()
            .unwrap()
            .extend([rejected_call, error]);
    }
    followup["tool_choice"] = json!("none");
    let second = client
        .post(endpoint)
        .header(
            "accept",
            if case.stream {
                "text/event-stream"
            } else {
                "application/json"
            },
        )
        .json(&followup)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!(
                "[{}] follow-up request must complete through /v1/responses: {error}",
                case.label
            )
        });
    assert_eq!(
        second.status(),
        StatusCode::OK,
        "[{}] follow-up request must succeed",
        case.label
    );
    let second_wire = second.text().await.unwrap();
    assert!(
        second_wire.contains("NS_CASE_DONE"),
        "[{}] follow-up client response must carry the business completion: {second_wire}",
        case.label
    );
    let second_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap_or_else(|_| {
            panic!(
                "[{}] follow-up provider attempt must reach controlled upstream",
                case.label
            )
        })
        .unwrap_or_else(|| {
            panic!(
                "[{}] controlled upstream must capture follow-up request",
                case.label
            )
        });
    assert_eq!(
        second_capture.body["tool_choice"], "none",
        "[{}] follow-up provider choice: {}",
        case.label, second_capture.body
    );
    let second_input = second_capture.body["input"].as_array().unwrap_or_else(|| {
        panic!(
            "[{}] follow-up provider input must be an array: {}",
            case.label, second_capture.body
        )
    });
    let history_call = second_input
        .iter()
        .find(|item| {
            item["type"]
                == if custom {
                    "custom_tool_call"
                } else {
                    "function_call"
                }
                && item["call_id"] == case.call_id
        })
        .unwrap_or_else(|| {
            panic!(
                "[{}] follow-up provider input must retain the function call: {}",
                case.label, second_capture.body
            )
        });
    assert_eq!(
        history_call[if custom { "input" } else { "arguments" }],
        if custom { "raw_probe" } else { "{\"probe\":1}" },
        "[{}] follow-up history arguments: {}",
        case.label,
        second_capture.body
    );
    if case.native_additional {
        assert_eq!(history_call["namespace"], case.expected_namespace);
        assert_eq!(history_call["name"], case.expected_name);
    } else {
        assert_eq!(history_call["name"].as_str(), Some(wire_name.as_str()));
        assert!(history_call.get("namespace").is_none());
    }
    let history_output = second_input
        .iter()
        .find(|item| {
            item["type"]
                == if custom {
                    "custom_tool_call_output"
                } else {
                    "function_call_output"
                }
                && item["call_id"] == case.call_id
        })
        .unwrap_or_else(|| {
            panic!(
                "[{}] follow-up provider input must retain the paired tool output: {}",
                case.label, second_capture.body
            )
        });
    assert_eq!(
        history_output["output"], output_text,
        "[{}] follow-up tool output: {}",
        case.label, second_capture.body
    );

    wire_name
}

// Public negative coverage for the unified namespace identity contract. Each case
// binds a distinct failure mechanism: source discovery, nested traversal, separator
// preservation, custom kind projection, or plain-name collision allocation.
#[tokio::test]
async fn responses_direct_namespace_identity_covers_declaration_sources_and_collisions_for_public_consumer(
) {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("direct-namespace-public-sources");
    // This case counts provider attempts per declared source, so the Chat Process
    // continuation must not add an extra execution.
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var(
        "V3_PROTOCOL_DECISION_KEY",
        "controlled-namespace-public-sources",
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (captures_tx, mut captures) = mpsc::unbounded_channel();
    let (shutdown, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(namespace_public_upstream))
        .with_state(Arc::new(NamespacePublicUpstreamState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    let manifest = responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "responses",
        &base_url,
        r#""direct""#,
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let user_message = |marker: &str| {
        json!({
            "role": "user",
            "content": [{"type": "input_text", "text": marker}]
        })
    };

    let ordinary = NamespacePublicCase {
        native_additional: false,
        label: "ordinary-namespace-separator",
        call_id: "call_ns_ordinary",
        expected_provider_name: Some("workspace__tools__read"),
        expected_namespace: "workspace__tools",
        expected_name: "read",
        stream: false,
        expect_provider_choice: true,
        distinct_from_description: None,
    };
    let ordinary_request = json!({
        "model": "client-test",
        "stream": false,
        "input": [user_message("NS_CASE_ORDINARY")],
        "tools": [{
            "type": "namespace",
            "name": "workspace__tools",
            "tools": [{
                "type": "function",
                "name": "read",
                "description": "NS_DECL:call_ns_ordinary",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}
            }]
        }],
        "tool_choice": {"type": "function", "name": "workspace__tools.read"}
    });
    run_namespace_public_case(
        &client,
        &endpoint,
        &mut captures,
        &ordinary,
        ordinary_request,
    )
    .await;

    for stream in [false, true] {
        let dotted = NamespacePublicCase {
            native_additional: false,
            label: "dotted-flat-function",
            call_id: "call_ns_dotted_flat",
            expected_provider_name: Some("probe_lookup_1"),
            expected_namespace: "",
            expected_name: "probe.lookup",
            stream,
            expect_provider_choice: true,
            distinct_from_description: Some("already legal flat name"),
        };
        let dotted_request = json!({
            "model":"client-test",
            "stream":stream,
            "input":[user_message("NS_CASE_DOTTED_FLAT")],
            "tools":[
                {"type":"function","name":"probe.lookup","description":"NS_DECL:call_ns_dotted_flat","parameters":{"type":"object"}},
                {"type":"function","name":"probe_lookup","description":"already legal flat name","parameters":{"type":"object"}}
            ],
            "tool_choice":{"type":"function","name":"probe.lookup"}
        });
        run_namespace_public_case(&client, &endpoint, &mut captures, &dotted, dotted_request).await;
    }

    for (stream, discover) in [(false, false), (true, false), (false, true), (true, true)] {
        let nested = NamespacePublicCase {
            native_additional: true,
            label: if stream {
                "nested-additional-tools-sse"
            } else {
                "nested-additional-tools-json"
            },
            call_id: "call_ns_nested",
            expected_provider_name: Some("outer__inner__leaf"),
            expected_namespace: "outer.inner",
            expected_name: "leaf",
            stream,
            expect_provider_choice: false,
            distinct_from_description: None,
        };
        let mut nested_request = json!({
            "model": "client-test",
            "stream": stream,
            "tools": [{
                "type": "function",
                "name": "outer..inner..leaf",
                "parameters": {"type": "object"}
            }],
            "input": [
                {
                    "type": "additional_tools",
                    "tools": [{
                        "type": "namespace",
                        "name": "outer",
                        "tools": [{
                            "type": "namespace",
                            "name": "inner",
                            "tools": [{
                                "type": "function",
                                "name": "leaf",
                                "description": "NS_DECL:call_ns_nested",
                                "parameters": {"type": "object"}
                            }]
                        }]
                    }]
                },
                user_message("NS_CASE_NESTED")
            ]
        });
        if discover {
            let discovered = nested_request["input"][0]["tools"].clone();
            nested_request["tools"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"tool_search","execution":"client"}));
            nested_request["input"].as_array_mut().unwrap().splice(0..0, [
                json!({"type":"tool_search_call","call_id":"search_nested","execution":"client","status":"completed","arguments":{"query":"fixture leaf"}}),
                json!({"type":"tool_search_output","call_id":"search_nested","execution":"client","status":"completed","tools":discovered})
            ]);
        }
        run_namespace_public_case(&client, &endpoint, &mut captures, &nested, nested_request).await;
    }

    let discovered = NamespacePublicCase {
        native_additional: false,
        label: "discovered-leading-underscore-leaf",
        call_id: "call_ns_discovered",
        expected_provider_name: Some("mcp__codex_apps__gmail___archive_emails"),
        expected_namespace: "mcp__codex_apps__gmail",
        expected_name: "_archive_emails",
        stream: false,
        expect_provider_choice: false,
        distinct_from_description: None,
    };
    let discovered_request = json!({
        "model": "client-test",
        "stream": false,
        "input": [
            {
                "type": "tool_search_call",
                "call_id": "call_search",
                "execution": "client",
                "status": "completed",
                "arguments": {"query": "gmail archive"}
            },
            {
                "type": "tool_search_output",
                "call_id": "call_search",
                "execution": "client",
                "status": "completed",
                "tools": [{
                    "type": "namespace",
                    "name": "mcp__codex_apps__gmail",
                    "tools": [{
                        "type": "function",
                        "name": "_archive_emails",
                        "description": "NS_DECL:call_ns_discovered",
                        "parameters": {"type": "object"}
                    }]
                }]
            },
            user_message("NS_CASE_DISCOVERED")
        ]
    });
    run_namespace_public_case(
        &client,
        &endpoint,
        &mut captures,
        &discovered,
        discovered_request,
    )
    .await;

    let custom = NamespacePublicCase {
        native_additional: false,
        label: "custom-child",
        call_id: "call_ns_custom",
        expected_provider_name: Some("workspace__run"),
        expected_namespace: "workspace",
        expected_name: "run",
        stream: false,
        expect_provider_choice: false,
        distinct_from_description: None,
    };
    let custom_request = json!({
        "model": "client-test",
        "stream": false,
        "input": [user_message("NS_CASE_CUSTOM")],
        "tools": [{
            "type": "namespace",
            "name": "workspace",
            "tools": [{
                "type": "custom",
                "name": "run",
                "description": "NS_DECL:call_ns_custom",
                "format": {"type": "text"}
            }]
        }]
    });
    run_namespace_public_case(&client, &endpoint, &mut captures, &custom, custom_request).await;

    let collision = NamespacePublicCase {
        native_additional: false,
        label: "plain-name-collision",
        call_id: "call_ns_collision",
        expected_provider_name: None,
        expected_namespace: "collision",
        expected_name: "leaf",
        stream: false,
        expect_provider_choice: true,
        distinct_from_description: Some("NS_PLAIN:collision__leaf"),
    };
    let collision_request = json!({
        "model": "client-test",
        "stream": false,
        "input": [user_message("NS_CASE_COLLISION")],
        "tools": [
            {
                "type": "namespace",
                "name": "collision",
                "tools": [{
                    "type": "function",
                    "name": "leaf",
                    "description": "NS_DECL:call_ns_collision",
                    "parameters": {
                        "type": "object",
                        "properties": {"namespace_side": {"type": "string"}}
                    }
                }]
            },
            {
                "type": "function",
                "name": "collision__leaf",
                "description": "NS_PLAIN:collision__leaf",
                "parameters": {
                    "type": "object",
                    "properties": {"plain_side": {"type": "string"}}
                }
            }
        ],
        "tool_choice": {"type": "function", "name": "collision.leaf"}
    });
    run_namespace_public_case(
        &client,
        &endpoint,
        &mut captures,
        &collision,
        collision_request,
    )
    .await;

    for stream in [false, true] {
        let case = NamespacePublicCase {
            native_additional: false,
            label: "additional-tools-collision-with-history",
            call_id: COLLISION_CALL,
            expected_provider_name: Some("fixture__lookup_1"),
            expected_namespace: "fixture",
            expected_name: "lookup",
            stream,
            expect_provider_choice: false,
            distinct_from_description: Some("NS_PLAIN:fixture__lookup"),
        };
        let namespace_tool = |description: &str, argument: &str| {
            json!({
                "type":"namespace","name":"fixture","tools":[{
                    "type":"function","name":"lookup","description": description,"opaque":argument,
                    "parameters":{"type":"object","properties":{(argument):{"type":"integer"}}}
                }]
            })
        };
        let request = json!({
            "model":"client-test","stream":stream,
            "tools":[{"type":"function","name":"fixture__lookup","description":"NS_PLAIN:fixture__lookup","parameters":{"type":"object"}}],
            "input":[
                {"type":"additional_tools","role":"developer","tools":[namespace_tool("Prior collision schema", "old_probe")]},
                user_message("NS_CASE_ADDITIONAL_COLLISION"),
                {"type":"function_call","namespace":"fixture","name":"lookup","call_id":"prior_collision","arguments":"{\"old_probe\":2}"},
                {"type":"function_call_output","call_id":"prior_collision","output":"prior result"},
                {"type":"additional_tools","role":"developer","tools":[
                    namespace_tool(&format!("NS_DECL:{COLLISION_CALL}"), "probe"),
                    {"type":"namespace","name":"native","tools":[{"type":"custom","name":"keep","format":{"type":"text"}}]}
                ]},
                {"type":"function_call","name":"native.keep","call_id":"wrong_kind_history","arguments":"{}"},
                {"type":"function_call_output","call_id":"wrong_kind_history","output":"unsupported function"}
            ],
            "tool_choice":{"type":"allowed_tools","mode":"required","tools":[
                {"type":"function","namespace":"fixture","name":"lookup"},
                {"type":"custom","namespace":"native","name":"keep"},
                {"type":"mcp","server_label":"remote","name":"fixture.lookup"}
            ]}
        });
        run_namespace_public_case(&client, &endpoint, &mut captures, &case, request).await;
        assert!(
            captures.try_recv().is_err(),
            "unexpected additional provider attempt"
        );
    }

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
}

#[tokio::test]
async fn responses_without_snap_authorization_writes_no_codex_sample() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("no-snap-authorization");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = false;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();

    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "direct-binding-openai-chat-dry-run")
        .header("x-conversation-id", "direct-binding-openai-chat-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "no snap authorization must not persist",
            "max_output_tokens": 8
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let provider_hit = timeout(Duration::from_millis(100), captures.recv())
        .await
        .is_ok();

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    assert!(
        !samples_root.exists(),
        "configured Debug snapshots cannot authorize Codex-sample filesystem writes"
    );
    assert!(
        !provider_hit,
        "provider-request dry-run must not send upstream"
    );
}

#[tokio::test]
async fn responses_direct_relay_only_snap_scope_writes_no_codex_sample() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("direct-relay-only-snap");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.codex_samples = true;
    manifest.debug.snapshot_direct = false;
    let provider = manifest.providers.get_mut("test").unwrap();
    provider.responses = None;
    provider
        .interfaces
        .get_mut("default")
        .expect("p6 provider default interface")
        .responses = None;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();

    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "direct-binding-anthropic-dry-run")
        .header("x-conversation-id", "direct-binding-anthropic-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "direct relay-only snap must not persist",
            "max_output_tokens": 8
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let provider_hit = timeout(Duration::from_millis(100), captures.recv())
        .await
        .is_ok();

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    assert!(
        !samples_root.exists(),
        "Relay-only snapshot scope must not create a Direct request directory"
    );
    assert!(
        !provider_hit,
        "provider-request dry-run must not send upstream"
    );
}

#[tokio::test]
async fn responses_direct_full_snap_scope_persists_live_json_and_sse_responses() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("direct-full-snap-live-response");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);

    let json_response = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "input": "direct full snap json response",
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(json_response.status(), 200);
    assert_eq!(
        json_response.json::<Value>().await.unwrap()["id"],
        "resp_json"
    );

    let sse_response = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "input": "direct full snap sse response",
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_response.status(), 200);
    let sse_body = sse_response.text().await.unwrap();
    assert!(sse_body.contains("response.completed"), "{sse_body}");
    assert_responses_sse_delivered_business_text(&sse_body, "controlled SSE response");
    handle
        .wait_for_codex_sample_persistence()
        .await
        .expect("accepted Direct samples must finish before the E2E inspects disk");

    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let json_sample = read_responses_sample_response_by_request_marker(
        &samples_root,
        "direct full snap json response",
    );
    let sse_sample = read_responses_sample_response_by_request_marker(
        &samples_root,
        "direct full snap sse response",
    );

    assert_eq!(json_sample["id"], "resp_json");
    assert_eq!(sse_sample["bodyKind"], "sse");
    assert!(sse_sample["rawSse"]
        .as_str()
        .is_some_and(|value| value.contains("response.completed")));
    assert_responses_sample_sse_delivered_business_text(&sse_sample, "controlled SSE response");
    assert!(!serde_json::to_string(&json_sample)
        .unwrap()
        .contains("secret-key"));
    assert!(!serde_json::to_string(&sse_sample)
        .unwrap()
        .contains("secret-key"));
    assert!(captures.recv().await.is_some());
    assert!(captures.recv().await.is_some());

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_direct_sample_persist_failure_is_reported_after_live_sse_succeeds() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("direct-sample-persist-failure");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    fs::create_dir_all(samples_root.parent().unwrap()).unwrap();
    fs::write(&samples_root, b"block sample directory creation").unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model": "client-test",
            "input": "direct sample persistence failure stays visible",
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert!(body.contains("response.completed"), "{body}");
    assert_responses_sse_delivered_business_text(&body, "controlled SSE response");
    assert!(captures.recv().await.is_some());

    let persist_failures = handle.shutdown().await;
    assert!(
        persist_failures
            .codex_sample_persist_failures
            .iter()
            .any(|failure| failure.file_name == "request.json"),
        "aggregate shutdown must return the residual request sample failure"
    );
    assert!(persist_failures
        .codex_sample_persist_failures
        .iter()
        .all(|failure| { !failure.request_id.is_empty() && !failure.reason.is_empty() }));
    assert!(persist_failures.control_cleanup_failures.is_empty());
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_direct_exec_cutoff_drains_and_resumes_original_sample_worker() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("exec-sample-cutoff");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let sample_lock_path = routecodex_v3_debug::resolve_v3_codex_samples_root()
        .unwrap()
        .join(".retention.lock");
    fs::create_dir_all(sample_lock_path.parent().unwrap()).unwrap();
    let sample_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(sample_lock_path)
        .unwrap();
    sample_lock.lock().unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    for marker in ["accepted before cutoff", "second accepted before cutoff"] {
        let response = client
            .post(&endpoint)
            .json(&json!({
                "model": "client-test", "input": marker, "stream": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.json::<Value>().await.unwrap()["id"], "resp_json");
        assert!(captures.recv().await.is_some());
    }
    let mut preparation = Box::pin(handle.prepare_exec_attempt());
    std::future::poll_fn(|context| {
        use std::future::Future;
        assert!(
            preparation.as_mut().poll(context).is_pending(),
            "accepted sample writes are blocked by a real filesystem lock"
        );
        std::task::Poll::Ready(())
    })
    .await;
    let mut queued = Box::pin(client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test", "input": "queued while draining accepted jobs", "stream": false
        }))
        .send());
    assert!(timeout(Duration::from_millis(100), &mut queued)
        .await
        .is_err());
    assert!(
        captures.try_recv().is_err(),
        "maintenance must block provider dispatch"
    );
    drop(sample_lock);
    let preparation = preparation.await.unwrap();
    for marker in ["accepted before cutoff", "second accepted before cutoff"] {
        assert_eq!(
            read_responses_sample_response_by_request_marker(&samples_root, marker)["id"],
            "resp_json"
        );
    }
    for request in fs::read_dir(&samples_root).unwrap() {
        for artifact in fs::read_dir(request.unwrap().path()).unwrap() {
            let path = artifact.unwrap().path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                serde_json::from_slice::<Value>(&fs::read(&path).unwrap())
                    .expect("every accepted sample is complete JSON before exec");
            }
        }
    }
    assert!(timeout(Duration::from_millis(100), &mut queued)
        .await
        .is_err());
    assert!(
        captures.try_recv().is_err(),
        "prepared maintenance must retain admission"
    );
    drop(preparation);
    let response = timeout(Duration::from_secs(5), queued)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.json::<Value>().await.unwrap()["id"], "resp_json");
    assert!(captures.recv().await.is_some());
    drop(handle.prepare_exec_attempt().await.unwrap());
    let response = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test", "input": "persist after rejected preparation", "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.json::<Value>().await.unwrap()["id"], "resp_json");
    assert!(captures.recv().await.is_some());
    drop(handle.prepare_exec_attempt().await.unwrap());
    assert_eq!(
        read_responses_sample_response_by_request_marker(
            &samples_root,
            "persist after rejected preparation"
        )["id"],
        "resp_json"
    );
    let failures = handle.shutdown().await;
    assert!(
        failures.is_empty(),
        "queued requests must preserve diagnostics: {failures:?}"
    );
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_direct_historical_sample_failure_does_not_reject_exec_preparation() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("exec-historical-sample-failure");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    fs::create_dir_all(samples_root.parent().unwrap()).unwrap();
    fs::write(&samples_root, b"block diagnostic directory").unwrap();
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test", "input":"historical write failure", "stream":false}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.json::<Value>().await.unwrap()["id"], "resp_json");
    assert!(captures.recv().await.is_some());
    let preparation = handle
        .prepare_exec_attempt()
        .await
        .expect("diagnostic failures do not deny restart");
    assert!(preparation
        .codex_sample_persist_failures
        .iter()
        .any(|failure| failure.file_name == "request.json"));
    drop(preparation);
    fs::remove_file(&samples_root).unwrap();
    let preparation = handle
        .prepare_exec_attempt()
        .await
        .expect("history must not permanently deny restart");
    drop(preparation);
    let failures = handle.shutdown().await;
    assert!(
        !failures.is_empty(),
        "original failure evidence must remain reportable"
    );
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_direct_exec_sample_drain_timeout_keeps_listener_and_admission() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("exec-sample-timeout");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let sample_lock_path = routecodex_v3_debug::resolve_v3_codex_samples_root()
        .unwrap()
        .join(".retention.lock");
    fs::create_dir_all(sample_lock_path.parent().unwrap()).unwrap();
    let sample_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(sample_lock_path)
        .unwrap();
    sample_lock.lock().unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::new();
    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test", "input":"accepted before timeout", "stream":false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.json::<Value>().await.unwrap()["id"], "resp_json");
    assert!(captures.recv().await.is_some());
    let error = handle.prepare_exec_attempt().await.unwrap_err();
    assert!(error.contains("timed out; worker retained"), "{error}");
    let response = client
        .post(&endpoint)
        .json(&json!({
            "model":"client-test", "input":"accepted after timeout", "stream":false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.json::<Value>().await.unwrap()["id"], "resp_json");
    assert!(captures.recv().await.is_some());
    drop(sample_lock);
    let preparation = handle.prepare_exec_attempt().await.unwrap();
    assert!(preparation.codex_sample_persist_failures.is_empty());
    for marker in ["accepted before timeout", "accepted after timeout"] {
        assert_eq!(
            read_responses_sample_response_by_request_marker(&samples_root, marker)["id"],
            "resp_json"
        );
    }
    drop(preparation);
    assert!(handle.shutdown().await.is_empty());
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_full_sampling_burst_does_not_drop_sample_writes() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("full-sampling-burst-no-drop");
    let (base_url, _captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    // Sampling acceptance needs capacity for all 80 concurrent clients. Use a
    // distinct auth identity so other tests' adaptive limits cannot affect it.
    let mut manifest = p6_manifest_with_isolated_provider_capacity(&base_url, 80);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let port = handle.listeners[0].addr.port();
    let samples_root = home_guard.codex_samples_root(port);

    let client = reqwest::Client::new();
    let requests = (0..80)
        .map(|_| async {
            client
                .post(format!("http://127.0.0.1:{port}/v1/responses"))
                .json(&json!({
                    "model": "client-test",
                    "input": "burst sample writes stay verbatim",
                    "stream": true
                }))
                .send()
                .await
                .unwrap()
        })
        .collect::<Vec<_>>();
    for response in join_all(requests).await {
        assert_eq!(response.status(), 200);
        let body = response.text().await.expect("complete SSE body");
        assert!(body.contains("response.completed"), "{body}");
        assert_responses_sse_delivered_business_text(&body, "controlled SSE response");
    }

    let failures = handle.shutdown().await;
    assert!(
        failures.is_empty(),
        "full-sampling burst must not drop sample writes: {failures:?}"
    );
    let written = fs::read_dir(&samples_root)
        .unwrap()
        .filter_map(Result::ok)
        .count();
    assert!(
        written >= 80,
        "expected at least one request sample dir per request, found {written}"
    );

    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_direct_sample_persist_failure_is_reported_during_exec_preparation() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("direct-sample-persist-exec-failure");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    fs::create_dir_all(samples_root.parent().unwrap()).unwrap();
    fs::write(&samples_root, b"block sample directory creation").unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({
            "model": "client-test",
            "input": "direct sample persistence failure before exec",
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert!(body.contains("response.completed"), "{body}");
    assert_responses_sse_delivered_business_text(&body, "controlled SSE response");
    assert!(captures.recv().await.is_some());

    let preparation = handle.prepare_for_exec().await;
    assert!(
        preparation
            .codex_sample_persist_failures
            .iter()
            .any(|failure| failure.file_name == "request.json"),
        "exec preparation must return the residual request sample failure"
    );
    assert!(preparation
        .codex_sample_persist_failures
        .iter()
        .all(|failure| !failure.request_id.is_empty() && !failure.reason.is_empty()));
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn server_start_enforces_codex_sample_retention_without_snapshot_authorization() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("startup-sample-retention");
    let port_a = free_port();
    let port_b = free_port();
    let samples_root = home_guard.codex_samples_root(port_a);
    fs::create_dir_all(&samples_root).unwrap();
    for index in 0..=200 {
        let request_dir = samples_root.join(format!("request-{index:03}"));
        fs::create_dir_all(&request_dir).unwrap();
        fs::write(request_dir.join("request.json"), b"{}\n").unwrap();
    }
    let mut manifest = p6_manifest(port_a, port_b, "http://127.0.0.1:1");
    manifest.debug.snapshots = false;
    manifest.debug.snapshot_direct = false;
    manifest.debug.codex_samples = true;

    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let retained = fs::read_dir(&samples_root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .count();

    handle.shutdown().await;

    assert_eq!(
        retained, 100,
        "server startup must enforce the persisted-sample cap even when capture is disabled"
    );
    assert!(
        !samples_root.join("request-000").exists(),
        "startup retention must remove the oldest request directory"
    );
}

#[tokio::test]
async fn p6_provider_request_dry_run_header_returns_final_request_without_upstream_send() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("direct-dry-run-blackbox");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &base_url);
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "direct-binding-relay-disabled-dry-run")
        .header("x-conversation-id", "direct-binding-relay-disabled-dry-run")
        .header("x-session-id", "direct-provider-request-dry-run")
        .header("x-conversation-id", "direct-provider-request-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "dry-run no upstream send",
            "max_output_tokens": 8
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    let debug_status: Value = client
        .get(format!(
            "http://{}/_routecodex/debug/status",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let provider_hit = timeout(Duration::from_millis(100), captures.recv())
        .await
        .is_ok();
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let body: Value = serde_json::from_str(&response_body).unwrap();
    assert_eq!(debug_status["debug"]["raw_request_count"], 1);
    assert_eq!(debug_status["debug"]["raw_response_count"], 1);
    assert_single_responses_sample_pair(
        &samples_root,
        "dry-run no upstream send",
        "routecodex.pipeline_dry_run",
    );
    assert_eq!(body["object"], "routecodex.pipeline_dry_run");
    assert_eq!(body["kind"], "provider_request");
    assert_eq!(body["dryRun"], true);
    assert_eq!(body["evidence"]["stoppedBeforeProviderSend"], true);
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    assert_eq!(body["providerRequest"]["method"], "POST");
    assert!(body["providerRequest"]["url"]
        .as_str()
        .unwrap()
        .ends_with("/responses"));
    assert!(
        body["providerRequest"]["headers"]
            .get("authorization")
            .is_none(),
        "provider-request dry-run must not synthesize a redacted authorization field"
    );
    assert_eq!(body["providerRequest"]["body"]["model"], "wire-test");
    assert!(
        body["providerRequest"]["body"]["input"]
            .as_array()
            .expect("Responses provider input")
            .iter()
            .any(
                |item| item["content"].as_array().is_some_and(|content| content
                    .iter()
                    .any(|part| part["text"] == "dry-run no upstream send"))
            ),
        "the governed Direct handoff must preserve the original user input: {body}"
    );
    assert!(
        !response_body.contains("\"id\":\"dry_run_")
            && !response_body.contains("\"previous_response_id\":\"dry_run_"),
        "provider-request dry-run must not expose client-consumable continuation ids: {response_body}"
    );
    assert_eq!(
        body["dry_run"]["response_payload"]["object"],
        "routecodex.provider_request_dry_run_terminal"
    );
    assert!(body["dry_run"]["response_payload"].get("id").is_none());
    assert!(body["dry_run"]["response_payload"]
        .get("previous_response_id")
        .is_none());
    assert!(
        !provider_hit,
        "provider-request dry-run must not call the controlled upstream"
    );
    assert!(
        !response_body.contains("secret-key"),
        "dry-run projection must not leak auth secrets"
    );
}

#[tokio::test]
async fn responses_direct_binding_uses_post_target_relay_for_openai_chat_provider_dry_run() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "secret-key");
    let handle = spawn_v3_server_aggregate(responses_direct_binding_openai_chat_provider_manifest(
        free_port(),
        free_port(),
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "direct-binding-openai-chat-dry-run")
        .header("x-conversation-id", "direct-binding-openai-chat-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "route openai chat provider through relay",
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    handle.shutdown().await;
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let body: Value = serde_json::from_str(&response_body).unwrap();
    assert_eq!(body["object"], "routecodex.pipeline_dry_run");
    assert_eq!(body["kind"], "provider_request");
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    assert!(body["providerRequest"]["url"]
        .as_str()
        .unwrap()
        .ends_with("/chat/completions"));
    assert_eq!(body["providerRequest"]["body"]["model"], "wire-protocol");
    assert!(body["providerRequest"]["body"].get("messages").is_some());
    assert!(body["providerRequest"]["body"].get("input").is_none());
    let node_ids = body["dry_run"]["node_ids"].as_array().unwrap();
    assert!(
        node_ids
            .iter()
            .any(|node| node.as_str() == Some("V3HubReqTarget06Resolved")),
        "post-Chat target selection must appear in the dry-run trace: {body}"
    );
    assert!(!node_ids
        .iter()
        .any(|node| node.as_str() == Some("V3Execution11ProtocolDecision")));
    assert!(!node_ids
        .iter()
        .any(|node| node.as_str() == Some("V3ResponsesDirect11Policy")));
    assert!(
        !response_body.contains("secret-key"),
        "dry-run projection must not leak auth secrets"
    );
}

#[tokio::test]
async fn responses_direct_binding_uses_post_target_relay_for_anthropic_provider_dry_run() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "secret-key");
    let handle = spawn_v3_server_aggregate(responses_direct_binding_anthropic_provider_manifest(
        free_port(),
        free_port(),
    ))
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "direct-binding-anthropic-dry-run")
        .header("x-conversation-id", "direct-binding-anthropic-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "route anthropic provider through relay",
            "service_tier": "priority",
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    handle.shutdown().await;
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let body: Value = serde_json::from_str(&response_body).unwrap();
    assert_eq!(body["object"], "routecodex.pipeline_dry_run");
    assert_eq!(body["kind"], "provider_request");
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    let provider_url = body["providerRequest"]["url"].as_str().unwrap();
    assert!(
        provider_url
            .split('?')
            .next()
            .unwrap_or(provider_url)
            .ends_with("/v1/messages"),
        "unexpected Anthropic provider dry-run URL: {provider_url}; body: {response_body}"
    );
    assert_eq!(body["providerRequest"]["body"]["model"], "wire-protocol");
    assert!(body["providerRequest"]["body"].get("messages").is_some());
    assert!(body["providerRequest"]["body"].get("input").is_none());
    assert_eq!(body["providerRequest"]["body"]["service_tier"], "priority");
    let node_ids = body["dry_run"]["node_ids"].as_array().unwrap();
    assert!(
        node_ids
            .iter()
            .any(|node| node.as_str() == Some("V3HubReqTarget06Resolved")),
        "post-Chat target selection must appear in the dry-run trace: {body}"
    );
    assert!(!node_ids
        .iter()
        .any(|node| node.as_str() == Some("V3Execution11ProtocolDecision")));
    assert!(!node_ids
        .iter()
        .any(|node| node.as_str() == Some("V3ResponsesDirect11Policy")));
}

#[tokio::test]
async fn responses_direct_binding_protocol_mismatch_without_relay_allowed_fails_before_provider_send(
) {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "secret-key");
    let handle = spawn_v3_server_aggregate(
        responses_direct_binding_openai_chat_provider_direct_only_manifest(
            free_port(),
            free_port(),
        ),
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "direct-binding-relay-disabled-dry-run")
        .header("x-conversation-id", "direct-binding-relay-disabled-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "relay disabled should fail before provider send",
            "stream": false
        }))
        .send()
        .await;
    handle.shutdown().await;
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
    assert!(
        response.is_err(),
        "failed admission must not fabricate any client response"
    );
}

#[tokio::test]
async fn error01_protocol_decision_normal_http_failure_no_client_error() {
    let _test_guard = TEST_LOCK.lock().await;
    let home = TestHomeGuard::new("protocol-decision-http");
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let sends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = sends.clone();
    let app = Router::new().fallback(move |request: axum::http::Request<Body>| {
        if request.method() == axum::http::Method::POST {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        async { StatusCode::OK }
    });
    let (stop, stopped) = oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        axum::serve(upstream, app)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "secret-key");
    let log = home.path.join("protocol-decision.log");
    let mut manifest = responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "openai_chat",
        &format!("http://{upstream_addr}/v1"),
        r#""direct""#,
    );
    manifest.debug.log_file = Some(log.to_string_lossy().into_owned());
    manifest.debug.log_console = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let address = handle.listeners[0].addr;
    let response = client
        .post(format!("http://{address}/v1/responses"))
        .json(&json!({"model":"client-test","input":"protocol decision control","stream":false}))
        .send()
        .await;
    let health = client.get(format!("http://{address}/health")).send().await;
    handle.shutdown().await;
    let _ = stop.send(());
    upstream_task.await.unwrap();
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");
    let diagnostic = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        response.is_err(),
        "failure must end transport without a client response"
    );
    assert!(
        !response.unwrap_err().is_timeout(),
        "the request must end detectably before timeout"
    );
    assert_eq!(sends.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(health
        .expect("listener remains available")
        .status()
        .is_success());
    assert!(
        diagnostic.contains("V3Execution11ProtocolDecision"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("protocol_mismatch_relay_not_allowed"),
        "{diagnostic}"
    );
}

#[tokio::test]
async fn responses_relay_provider_request_dry_run_header_returns_final_request_without_upstream_send(
) {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("relay-dry-run-blackbox");
    let (base_url, mut captures, shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = responses_relay_manifest(free_port(), free_port(), &base_url);
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = false;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .header("x-session-id", "relay-provider-request-dry-run")
        .header("x-conversation-id", "relay-provider-request-dry-run")
        .json(&json!({
            "model": "client-test",
            "input": "relay dry-run no upstream send",
            "max_output_tokens": 8
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    let debug_status: Value = client
        .get(format!(
            "http://{}/_routecodex/debug/status",
            handle.listeners[0].addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let samples_root = home_guard.codex_samples_root(handle.listeners[0].addr.port());
    let provider_hit = timeout(Duration::from_millis(100), captures.recv())
        .await
        .is_ok();
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let body: Value = serde_json::from_str(&response_body).unwrap();
    assert_eq!(debug_status["debug"]["raw_request_count"], 1);
    assert_eq!(debug_status["debug"]["raw_response_count"], 1);
    assert_single_responses_sample_pair(
        &samples_root,
        "relay dry-run no upstream send",
        "routecodex.pipeline_dry_run",
    );
    let node_ids = body["dry_run"]["node_ids"]
        .as_array()
        .expect("dry-run body must expose node ids")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    assert!(
        node_ids.contains(&"V3DryRunNoNetworkTerminalEffect"),
        "node ids must include dry-run terminal effect: {node_ids:?}"
    );
    assert!(
        !node_ids.contains(&"V3ResponsesDirect11Policy"),
        "Responses Relay dry-run must not enter Direct/P6 policy: {node_ids:?}"
    );
    assert_eq!(body["object"], "routecodex.pipeline_dry_run");
    assert_eq!(body["kind"], "provider_request");
    assert_eq!(body["dryRun"], true);
    assert_eq!(body["evidence"]["stoppedBeforeProviderSend"], true);
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    assert_eq!(body["providerRequest"]["method"], "POST");
    assert!(
        body["providerRequest"]["headers"]
            .get("authorization")
            .is_none(),
        "provider-request dry-run must not synthesize a redacted authorization field"
    );
    assert_eq!(body["providerRequest"]["body"]["model"], "wire-test");
    assert!(
        body["providerRequest"]["body"]["input"]
            .as_array()
            .expect("Responses provider input")
            .iter()
            .any(
                |item| item["content"].as_array().is_some_and(|content| content
                    .iter()
                    .any(|part| part["text"] == "relay dry-run no upstream send"))
            ),
        "the governed Relay provider request must preserve the original user input: {body}"
    );
    assert!(
        !response_body.contains("\"id\":\"dry_run_")
            && !response_body.contains("\"previous_response_id\":\"dry_run_"),
        "Responses Relay provider-request dry-run must not expose client-consumable continuation ids: {response_body}"
    );
    assert_eq!(
        body["dry_run"]["response_payload"]["object"],
        "routecodex.provider_request_dry_run_terminal"
    );
    assert!(body["dry_run"]["response_payload"].get("id").is_none());
    assert!(body["dry_run"]["response_payload"]
        .get("previous_response_id")
        .is_none());
    assert!(
        !provider_hit,
        "Responses Relay provider-request dry-run must not call upstream"
    );
    assert!(
        !response_body.contains("secret-key"),
        "dry-run projection must not leak auth secrets"
    );
}

#[tokio::test]
async fn anthropic_messages_relay_provider_request_dry_run_header_returns_final_request_without_upstream_send(
) {
    let _test_guard = TEST_LOCK.lock().await;
    let (provider_base_url, mut captures, shutdown) =
        start_controlled_anthropic_wire_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-key");
    let mut manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    for server in manifest.servers.values_mut() {
        server.endpoints = vec!["responses".to_string(), "anthropic".to_string()];
    }
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let response = client
        .post(format!("http://{}/v1/messages", handle.listeners[0].addr))
        .header("x-routecodex-dry-run", "provider-request")
        .json(&json!({
            "model": "client-test",
            "max_tokens": 8,
            "messages": [{"role":"user","content":"anthropic dry-run no upstream send"}],
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let response_body = response.text().await.unwrap();
    let provider_hit = timeout(Duration::from_millis(100), captures.recv())
        .await
        .is_ok();
    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");

    assert_eq!(status, 200, "unexpected response body: {response_body}");
    let body: Value = serde_json::from_str(&response_body).unwrap();
    assert_eq!(body["object"], "routecodex.pipeline_dry_run");
    assert_eq!(body["kind"], "provider_request");
    assert_eq!(body["dryRun"], true);
    assert_eq!(body["evidence"]["stoppedBeforeProviderSend"], true);
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    assert_eq!(body["providerRequest"]["method"], "POST");
    assert!(
        body["providerRequest"]["headers"]
            .get("authorization")
            .is_none(),
        "provider-request dry-run must not synthesize a redacted authorization field"
    );
    assert_eq!(body["providerRequest"]["body"]["model"], "wire-test");
    assert_eq!(body["providerRequest"]["body"]["input"][0]["role"], "user");
    assert_eq!(
        body["providerRequest"]["body"]["input"][0]["content"][0]["text"],
        "anthropic dry-run no upstream send"
    );
    assert!(
        !provider_hit,
        "Anthropic Messages provider-request dry-run must not call upstream"
    );
    assert!(
        !response_body.contains("secret-key"),
        "dry-run projection must not leak auth secrets"
    );
}

#[tokio::test]
async fn debug_endpoints_project_shared_runtime_state_and_dry_run_no_send() {
    let _test_guard = TEST_LOCK.lock().await;
    let handle = spawn_v3_server_aggregate(manifest(free_port(), free_port()))
        .await
        .unwrap();
    let listener = &handle.listeners[0];
    let client = reqwest::Client::new();
    let runtime_response = client
        .post(format!("http://{}/v1/responses", listener.addr))
        .json(&serde_json::json!({
            "model": "test",
            "input": "hello",
            "Authorization": "Bearer sk-v3-secret"
        }))
        .send()
        .await;
    // An ordinary RuntimeFailure is not ProviderFailure eligibility. Consume
    // the terminal so this test exercises the debug surfaces below; its
    // transport shape stays owned by the dedicated transport gates.
    if let Ok(response) = runtime_response {
        let _ = response.bytes().await;
    }

    let status: serde_json::Value = client
        .get(format!("http://{}/_routecodex/debug/status", listener.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(status["debug"]["event_count"].as_u64().unwrap() >= 3);
    assert_eq!(status["debug"]["raw_request_count"], 1);
    assert!(
        status["debug"]["snapshot_count"].as_u64().unwrap() > 0,
        "snapshots=true must record live /v1/responses node snapshots"
    );

    let live_snapshots: serde_json::Value = client
        .get(format!(
            "http://{}/_routecodex/debug/snapshots",
            listener.addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let serialized_live_snapshots = serde_json::to_string(&live_snapshots).unwrap();
    assert!(serialized_live_snapshots.contains("V3Server03HttpRequestRaw"));
    assert!(serialized_live_snapshots.contains("\"live\":true"));
    assert!(!serialized_live_snapshots.contains("sk-v3-secret"));

    let vr_dry_run: serde_json::Value = client
        .post(format!(
            "http://{}/_routecodex/diagnostics/virtual-router/dry-run",
            listener.addr
        ))
        .json(&serde_json::json!({
            "request": {
                "model": "test",
                "input": "hello",
                "stream": true
            },
            "metadata": {
                "requestId": "vr-dry-run-1",
                "entryEndpoint": "/v1/responses"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(vr_dry_run["ok"], true);
    assert_eq!(vr_dry_run["localPort"], listener.addr.port());
    assert_eq!(vr_dry_run["routingPolicyGroup"], "default");
    assert_eq!(
        vr_dry_run["diagnostics"]["decision"]["selectedProviderKey"],
        "test:default:key:test"
    );
    assert_eq!(
        vr_dry_run["diagnostics"]["decision"]["wouldReturnProviderNotAvailable"],
        false
    );
    assert_eq!(
        vr_dry_run["diagnostics"]["diagnosticInput"]["entryEndpoint"],
        "/v1/responses"
    );

    let logs: serde_json::Value = client
        .get(format!("http://{}/_routecodex/debug/logs", listener.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let serialized_logs = serde_json::to_string(&logs).unwrap();
    assert!(serialized_logs.contains("V3Server03HttpRequestRaw"));
    assert!(serialized_logs.contains("V3Error06ClientProjected"));

    let dry_run: serde_json::Value = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            listener.addr
        ))
        .json(&serde_json::json!({
            "fixture_id": "server-dry-run",
            "method": "POST",
            "path": "/v1/responses",
            "request_payload": {"input": "fixed", "authorization": "Bearer dry-run-request-secret"},
            "response_payload": {
                "id": "fixed-response",
                "api_key": "dry-run-response-secret",
                "status": "completed",
                "output": [{"type":"message","role":"assistant","content":[{"type":"output_text","text":"dry-run business response"}]}]
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dry_run["dry_run"]["terminal_effect"], "no_network_send");
    assert_eq!(dry_run["dry_run"]["provider_pipeline_executed"], true);
    assert_eq!(dry_run["dry_run"]["provider_network_send"], false);
    assert_eq!(dry_run["dry_run"]["stopped_before_network_send"], true);
    assert_eq!(dry_run["dry_run"]["stopped_before_provider_send"], true);
    assert_eq!(
        dry_run["dry_run"]["response_payload"]["object"],
        "routecodex.provider_request_dry_run_terminal"
    );
    let serialized_dry_run = serde_json::to_string(&dry_run).unwrap();
    assert!(serialized_dry_run.contains("dry-run-request-secret"));
    let node_ids = dry_run["dry_run"]["node_ids"].as_array().unwrap();
    for node in [
        "V3Server03HttpRequestRaw",
        "V3Req04StandardizedResponses",
        "V3Router05RequestClassified",
        "V3Router06RoutePoolResolved",
        "V3Router07OpaqueTargetHitOnce",
        "V3Target08KindClassified",
        "V3Target09CandidateSetExpanded",
        "V3Target10ConcreteProviderSelected",
        "V3ResponsesDirect11Policy",
        "V3Provider12ResponsesWirePayload",
        "V3Transport13ResponsesHttpRequest",
        "V3DryRunNoNetworkTerminalEffect",
        "V3ProviderResp14Raw",
        "V3Resp15ClientPayload",
        "V3Server16HttpFrame",
    ] {
        assert!(node_ids.iter().any(|value| value == node), "{node}");
    }
    assert!(
        !dry_run["dry_run"]["snapshots"]
            .as_array()
            .unwrap()
            .is_empty(),
        "dry run response should carry this execution's transient snapshots"
    );

    let snapshots: serde_json::Value = client
        .get(format!(
            "http://{}/_routecodex/debug/snapshots",
            listener.addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let retained_dry_run_snapshots = snapshots["snapshots"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|snapshot| {
            snapshot["session_id"]
                .as_str()
                .is_some_and(|session_id| session_id.starts_with("snap-dry-run-"))
        })
        .collect::<Vec<_>>();
    assert!(
        retained_dry_run_snapshots.is_empty(),
        "dry run snapshot session must be released after response projection"
    );
    handle.shutdown().await;
}

#[tokio::test]
async fn debug_response_dry_run_replays_captured_sse_through_direct_resp03_without_network() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_TEST_KEY", "response-dry-run-key");
    let mut response_manifest = manifest(free_port(), free_port());
    for server in response_manifest.servers.values_mut() {
        server
            .features
            .extend([("tool_thinking".to_string(), true)]);
    }
    let handle = spawn_v3_server_aggregate(response_manifest).await.unwrap();
    let listener = &handle.listeners[0];
    let client = reqwest::Client::new();
    let raw_sse = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_replay\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_replay\",\"type\":\"function_call\",\"name\":\"probe\",\"call_id\":\"call_replay\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"output_index\":0,\"item_id\":\"fc_replay\",\"arguments\":\"{\\\"cmd\\\":\\\"pwd\\\",\\\"reason\\\":\\\"确认当前工作目录\\\"}\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"fc_replay\",\"type\":\"function_call\",\"name\":\"probe\",\"call_id\":\"call_replay\",\"status\":\"completed\",\"arguments\":\"{\\\"cmd\\\":\\\"pwd\\\",\\\"reason\\\":\\\"确认当前工作目录\\\"}\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_replay\",\"status\":\"completed\",\"output\":[{\"id\":\"fc_replay\",\"type\":\"function_call\",\"name\":\"probe\",\"call_id\":\"call_replay\",\"status\":\"completed\",\"arguments\":\"{\\\"cmd\\\":\\\"pwd\\\",\\\"reason\\\":\\\"确认当前工作目录\\\"}\"}]}}\n\n",
    );
    let response = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            listener.addr
        ))
        .json(&serde_json::json!({
            "fixture_id": "captured-provider-response-sse",
            "method": "POST",
            "path": "/v1/responses",
            "request_payload": {
                "model": "test",
                "input": "inspect the workspace",
                "stream": true,
                "tools": [{
                    "type": "function",
                    "name": "probe",
                    "description": "Inspect the workspace",
                    "parameters": {
                        "type": "object",
                        "properties": {"cmd": {"type": "string"}},
                        "required": ["cmd"]
                    }
                }]
            },
            "response_payload": {
                "object": "routecodex.v3.provider_response_snapshot",
                "stage": "provider-response",
                "bodyKind": "sse",
                "rawSse": raw_sse
            }
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    handle.shutdown().await;
    std::env::remove_var("V3_TEST_KEY");

    assert_eq!(status, 200, "response dry-run failed: {body}");
    assert_eq!(body["kind"], "provider_response");
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    assert_eq!(body["evidence"]["providerResponseConsumed"], true);
    let projected = body["clientResponse"]["rawSse"]
        .as_str()
        .expect("response dry-run must materialize client SSE");
    // The dry-run preserves the provider SSE shape without manufacturing a
    // client-visible message.
    assert!(!projected.contains("调用工具 probe：确认当前工作目录"));
    let projected_events = projected
        .split("\n\n")
        .filter_map(|frame| {
            frame
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .and_then(|data| serde_json::from_str::<Value>(data).ok())
        })
        .collect::<Vec<_>>();
    assert!(projected_events
        .iter()
        .any(|event| event.get("type").and_then(Value::as_str) == Some("response.completed")));
    assert!(!projected_events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("response.output_item.added")
            && event.pointer("/item/type").and_then(Value::as_str) == Some("message")
    }));
}

#[tokio::test]
async fn debug_response_dry_run_preserves_missing_reason_and_rejects_malformed_envelope() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_TEST_KEY", "response-dry-run-negative-key");
    let mut response_manifest = manifest(free_port(), free_port());
    for server in response_manifest.servers.values_mut() {
        server
            .features
            .extend([("tool_thinking".to_string(), true)]);
    }
    let handle = spawn_v3_server_aggregate(response_manifest).await.unwrap();
    let listener = &handle.listeners[0];
    let client = reqwest::Client::new();
    let request_payload = serde_json::json!({
        "model": "test",
        "input": "inspect the workspace",
        "stream": true,
        "tools": [{
            "type": "function",
            "name": "probe",
            "description": "Inspect the workspace",
            "parameters": {
                "type": "object",
                "properties": {"cmd": {"type": "string"}},
                "required": ["cmd"]
            }
        }]
    });
    let raw_sse = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_missing\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"fc_missing\",\"type\":\"function_call\",\"name\":\"probe\",\"call_id\":\"call_missing\",\"status\":\"completed\",\"arguments\":\"{\\\"cmd\\\":\\\"pwd\\\"}\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_missing\",\"status\":\"completed\",\"output\":[{\"id\":\"fc_missing\",\"type\":\"function_call\",\"name\":\"probe\",\"call_id\":\"call_missing\",\"status\":\"completed\",\"arguments\":\"{\\\"cmd\\\":\\\"pwd\\\"}\"}]}}\n\n",
    );
    let missing_reason = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            listener.addr
        ))
        .json(&serde_json::json!({
            "fixture_id": "captured-provider-response-missing-reason",
            "method": "POST",
            "path": "/v1/responses",
            "request_payload": request_payload,
            "response_payload": {
                "object": "routecodex.v3.provider_response_snapshot",
                "stage": "provider-response",
                "bodyKind": "sse",
                "rawSse": raw_sse
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_reason.status(), 200);
    let missing_reason_body: Value = missing_reason.json().await.unwrap();
    let missing_reason_projection = missing_reason_body["clientResponse"]["rawSse"]
        .as_str()
        .expect("missing-reason response dry-run must materialize client SSE");
    assert!(missing_reason_projection.contains("fc_missing"));
    assert!(!missing_reason_projection.contains("rcc_reason_"));

    let malformed = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            listener.addr
        ))
        .json(&serde_json::json!({
            "fixture_id": "captured-provider-response-malformed",
            "method": "POST",
            "path": "/v1/responses",
            "request_payload": {"model": "test", "input": "inspect", "stream": true},
            "response_payload": {
                "object": "routecodex.v3.provider_response_snapshot",
                "stage": "provider-response",
                "bodyKind": "text",
                "rawBody": "not a registered response body"
            }
        }))
        .send()
        .await
        .unwrap();
    let malformed_status = malformed.status();
    let malformed_body: Value = malformed.json().await.unwrap();
    handle.shutdown().await;
    std::env::remove_var("V3_TEST_KEY");

    assert!(
        malformed_status.is_server_error(),
        "malformed captured response must fail explicitly: {malformed_body}"
    );
    assert_eq!(
        malformed_body["clientResponse"]["body"]["error"]["code"], "network_error",
        "malformed response must remain on the typed provider-response error chain: {malformed_body}"
    );
}

#[tokio::test]
async fn debug_response_dry_run_replays_anthropic_provider_json_through_relay_resp03() {
    let _test_guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "anthropic-response-dry-run-key");
    let mut response_manifest =
        responses_direct_binding_anthropic_provider_manifest(free_port(), free_port());
    for server in response_manifest.servers.values_mut() {
        server
            .features
            .extend([("tool_thinking".to_string(), true)]);
    }
    let handle = spawn_v3_server_aggregate(response_manifest).await.unwrap();
    let listener = &handle.listeners[0];
    let client = reqwest::Client::new();
    let response = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            listener.addr
        ))
        .json(&serde_json::json!({
            "fixture_id": "captured-anthropic-provider-response-json",
            "method": "POST",
            "path": "/v1/messages",
            "request_payload": {
                "model": "client-test",
                "max_tokens": 256,
                "messages": [{"role": "user", "content": "inspect the workspace"}],
                "tools": [{
                    "name": "probe",
                    "description": "Inspect the workspace",
                    "input_schema": {
                        "type": "object",
                        "properties": {"cmd": {"type": "string"}},
                        "required": ["cmd"]
                    }
                }]
            },
            "response_payload": {
                "object": "routecodex.v3.provider_response_snapshot",
                "stage": "provider-response",
                "bodyKind": "json",
                "body": {
                    "id": "msg_provider_replay",
                    "type": "message",
                    "role": "assistant",
                    "model": "wire-protocol",
                    "content": [{
                        "type": "tool_use",
                        "id": "toolu_replay",
                        "name": "probe",
                        "input": {"cmd": "pwd", "reason": "确认当前工作目录"}
                    }],
                    "stop_reason": "tool_use",
                    "stop_sequence": null,
                    "usage": {"input_tokens": 1, "output_tokens": 1}
                }
            }
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    handle.shutdown().await;
    std::env::remove_var("V3_PROTOCOL_DECISION_KEY");

    assert_eq!(status, 200, "Anthropic response dry-run failed: {body}");
    assert_eq!(body["kind"], "provider_response");
    assert_eq!(body["evidence"]["providerNetworkSend"], false);
    assert_eq!(body["evidence"]["providerResponseConsumed"], true);
    assert!(body["providerRequest"].is_object());
    assert_eq!(
        body["providerRequest"]["body"]["tools"][0]["input_schema"]["required"],
        json!(["cmd", "reason", "goal_alignment_confidence"])
    );
    let content = body["clientResponse"]["content"]
        .as_array()
        .expect("Anthropic client response content");
    assert!(
        content
            .iter()
            .all(|part| part.get("type").and_then(Value::as_str) != Some("text")),
        "retired projection must not synthesize client text: {content:?}"
    );
    let tool_use = content
        .iter()
        .find(|part| part.get("type").and_then(Value::as_str) == Some("tool_use"))
        .expect("Anthropic tool_use must remain projected");
    assert_eq!(tool_use["input"], json!({"cmd": "pwd"}));
}

#[tokio::test]
async fn malformed_and_disabled_dry_run_enter_six_node_error_chain_without_panic() {
    let _test_guard = TEST_LOCK.lock().await;
    let client = reqwest::Client::new();
    let enabled = spawn_v3_server_aggregate(manifest(free_port(), free_port()))
        .await
        .unwrap();
    let malformed = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            enabled.listeners[0].addr
        ))
        .json(&serde_json::json!({"fixture_id": "missing-required-fields"}))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), 598);
    let malformed_body: serde_json::Value = malformed.json().await.unwrap();
    assert_eq!(malformed_body["error"]["code"], "v3_debug_failure");
    assert!(malformed_body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("malformed dry-run fixture"));
    enabled.shutdown().await;

    let disabled =
        spawn_v3_server_aggregate(manifest_with_debug(free_port(), free_port(), true, false))
            .await
            .unwrap();
    let response = client
        .post(format!(
            "http://{}/_routecodex/debug/dry-run",
            disabled.listeners[0].addr
        ))
        .json(&serde_json::json!({
            "fixture_id": "disabled",
            "method": "POST",
            "path": "/v1/responses",
            "request_payload": {"input": "fixed"},
            "response_payload": {"id": "fixed"}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 598);
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("debug feature disabled: dry_run"));
    disabled.shutdown().await;
}

#[tokio::test]
async fn one_bind_failure_prevents_aggregate_start() {
    let _test_guard = TEST_LOCK.lock().await;
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    let first_port = free_port();
    let result = spawn_v3_server_aggregate(manifest(first_port, occupied_port)).await;
    assert!(result.is_err());
    let rebound = TcpListener::bind(("127.0.0.1", first_port));
    assert!(
        rebound.is_ok(),
        "aggregate failure must release earlier preflight binds"
    );
}

#[tokio::test]
async fn invalid_http_boundaries_fail_before_runtime_with_typed_error_chain() {
    let _test_guard = TEST_LOCK.lock().await;
    let mut strict_manifest = manifest(free_port(), free_port());
    for server in strict_manifest.servers.values_mut() {
        server.endpoints = vec!["responses".to_string()];
    }
    let handle = spawn_v3_server_aggregate(strict_manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::new();

    for (path, method, content_type, body) in [
        ("/v1/messages", "POST", Some("application/json"), "{}"),
        ("/v1/responses", "GET", None, ""),
        ("/v1/unknown", "POST", None, ""),
        ("/v1/responses", "POST", None, r#"{"input":"hello"}"#),
        (
            "/v1/responses",
            "POST",
            Some("text/plain"),
            r#"{"input":"hello"}"#,
        ),
        ("/v1/responses", "POST", Some("application/json"), "{"),
    ] {
        let mut request = client.request(method.parse().unwrap(), format!("{base}{path}"));
        if let Some(content_type) = content_type {
            request = request.header("content-type", content_type);
        }
        let response = timeout(Duration::from_secs(5), request.body(body).send())
            .await
            .expect("invalid boundary must reach terminal transport outcome");
        assert!(
            response.is_err(),
            "{method} {path} must not deliver an error response"
        );
    }
    assert!(
        client
            .post(format!("{base}/v1/responses"))
            .header("content-type", "application/json")
            .body(vec![b'x'; 256 * 1024 * 1024 + 1])
            .send()
            .await
            .is_err(),
        "oversized input must not deliver an error response"
    );

    let logs: Value = client
        .get(format!("{base}/_routecodex/debug/logs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let serialized_logs = serde_json::to_string(&logs).unwrap();
    for runtime_node in [
        "V3HubReqInbound01ClientRaw",
        "V3HubReqExecution05Planned",
        "V3ResponsesDirect11Policy",
    ] {
        assert!(
            !serialized_logs.contains(runtime_node),
            "invalid HTTP input must not enter Runtime node {runtime_node}"
        );
    }
    handle.shutdown().await;
}

/// Request-lane evidence for issue b878f6c: a real POST that fails at the
/// request boundary enters the typed Error chain (`node=V3Error06ClientProjected`)
/// and breaks the client transport, without any provider attempt and without any
/// provider-health mutation.
///
/// `invalid_http_boundaries_fail_before_runtime_with_typed_error_chain` already
/// proves the transport break and that no Runtime node is entered. This case adds
/// the two missing side-effect checks against a live controlled upstream: the
/// provider is never contacted, and no untried `provider.model.key` is cooled.
#[tokio::test]
async fn request_boundary_error_makes_no_provider_attempt_and_no_health_mutation() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("request-boundary-error-lane");
    let (provider_base_url, mut captures, upstream_shutdown) = start_controlled_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-request-boundary-error-lane");
    let mut manifest = p6_manifest(free_port(), free_port(), &provider_base_url);
    // `p6_manifest` disables provider health; enable it so a spurious cooldown
    // caused by a request-boundary error would be observable.
    let provider = manifest.providers.get_mut("test").unwrap();
    let health = provider
        .health
        .as_mut()
        .expect("p6 manifest declares provider health");
    health.enabled = true;
    health.failure_threshold = 1;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", handle.listeners[0].addr);
    let client = reqwest::Client::new();

    // Each request fails at the request boundary: an unknown path, a protocol
    // that is not enabled on this listener, and a malformed JSON body.
    for (path, content_type, body) in [
        (
            "/v1/unknown",
            Some("application/json"),
            r#"{"model":"client-test","input":"x"}"#,
        ),
        (
            "/v1/messages",
            Some("application/json"),
            r#"{"model":"client-test","messages":[]}"#,
        ),
        ("/v1/responses", Some("application/json"), "{"),
    ] {
        let mut request = client.post(format!("{base}{path}"));
        if let Some(content_type) = content_type {
            request = request.header("content-type", content_type);
        }
        let response = timeout(Duration::from_secs(5), request.body(body).send())
            .await
            .expect("a request-boundary error must terminate the transport");
        assert!(
            response.is_err(),
            "{path} must break the client transport, not deliver an error or empty completion"
        );
    }

    // No provider attempt was made for any boundary error.
    assert!(
        captures.try_recv().is_err(),
        "a request-boundary error must not reach the provider"
    );
    // No untried provider identity was cooled.
    let pool: Value = client
        .get(format!("{base}/_routecodex/health/cooldown-pool"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        pool["entries"].as_array().map(Vec::len),
        Some(0),
        "a request-boundary error must not mutate provider health: {pool}"
    );

    // Positive control: the provider channel is live, so the empty capture above
    // is meaningful. A valid request is forwarded and captured.
    let ok = client
        .post(format!("{base}/v1/responses"))
        .header("content-type", "application/json")
        .json(&json!({"model":"client-test","input":"hello"}))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("the controlled provider must receive the valid request")
        .expect("the capture channel stays open");
    assert_eq!(capture.body["model"], "wire-test");

    handle.shutdown().await;
    upstream_shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn observability_projection_is_isolated_per_listener() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("observability-isolation");
    let (provider_base_url, _captures, shutdown) =
        start_controlled_responses_relay_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "secret-webui-port-isolation");
    let handle = spawn_v3_server_aggregate(responses_relay_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
    ))
    .await
    .unwrap();
    let [first, second] = handle.listeners.as_slice() else {
        panic!("aggregate must expose exactly two listeners");
    };
    let client = reqwest::Client::new();

    for listener in [&first, &second] {
        let response = client
            .post(format!("http://{}/v1/responses", listener.addr))
            .json(&json!({
                "model": "client-test",
                "input": "webui observability port marker"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    for expected_port in [first.addr.port(), second.addr.port()] {
        let store_path = home_guard
            .path
            .join(".rcc")
            .join("logs")
            .join(format!("server-v3-{expected_port}.request-records.jsonl"));
        let content = timeout(Duration::from_secs(5), async {
            loop {
                if store_path.exists() {
                    let content = fs::read_to_string(&store_path).unwrap_or_default();
                    let envelopes = content
                        .lines()
                        .filter(|line| !line.trim().is_empty())
                        .count();
                    if envelopes >= 2 {
                        return content;
                    }
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("listener must persist lifecycle updates to its own observability store");
        let envelopes = content
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert!(
            envelopes.len() >= 2,
            "listener {expected_port} must persist lifecycle updates, got {}",
            envelopes.len()
        );
        assert_eq!(
            envelopes
                .first()
                .and_then(|envelope| envelope.get("row"))
                .and_then(|row| row.get("event_type"))
                .and_then(Value::as_str),
            Some("request.started")
        );
        for envelope in envelopes {
            let row = envelope.get("row").unwrap();
            let port = row["scope"]["port"].as_u64().unwrap() as u16;
            assert!(
                port == expected_port,
                "listener {expected_port} leaked a request owned by port {port}"
            );
        }
    }

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

// ---------------------------------------------------------------------------
// Error-isolation black-box regressions (F3/F4/F5/F7).
//
// Stable public gate: test:v3-server-debug-error-blackbox (workspace CI).
// Every case drives the real aggregate-server entry
// (`spawn_v3_server_aggregate`) over real TCP/HTTP bytes and asserts an
// externally observable outcome: an optional-capability failure (debug sample
// retention, debug log sink, a status probe) must not stop the declared
// listeners, and a listener that loses one accept() must keep accepting.
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn current_v3_test_nofile_limit() -> (libc::rlim_t, libc::rlim_t) {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
        0,
        "read RLIMIT_NOFILE"
    );
    (limit.rlim_cur, limit.rlim_max)
}

#[cfg(unix)]
fn set_v3_test_nofile_limit(soft: libc::rlim_t, hard: libc::rlim_t) {
    let limit = libc::rlimit {
        rlim_cur: soft,
        rlim_max: hard,
    };
    assert_eq!(
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) },
        0,
        "set RLIMIT_NOFILE"
    );
}

#[cfg(unix)]
fn v3_test_loopback_sockaddr(addr: std::net::SocketAddr) -> libc::sockaddr_in {
    let mut sockaddr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        sockaddr.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
    }
    sockaddr.sin_family = libc::AF_INET as libc::sa_family_t;
    sockaddr.sin_port = addr.port().to_be();
    sockaddr.sin_addr.s_addr = match addr.ip() {
        std::net::IpAddr::V4(ip) => u32::from(ip).to_be(),
        std::net::IpAddr::V6(_) => panic!("the accept-error case drives an IPv4 loopback listener"),
    };
    sockaddr
}

/// F3: startup sample retention is optional housekeeping, never business truth.
///
/// One sample port directory is unreadable (mode `0o000`), so retention's
/// per-entry scan fails with a real filesystem error while the process-shared
/// sample lock in the samples root stays usable. The aggregate server must
/// still bind every declared listener and serve real HTTP on it.
///
/// Before the fix the Debug owner propagated that per-entry error
/// (`fs::read_dir(port_dir.path())...?`), so startup returned `Err` and no
/// listener was bound. The contract-bound case stays fatal: an invalid
/// process-shared sample lock must still produce an explicit startup error
/// (`shared_sample_retention_invalid_lock_is_explicit_blackbox`).
#[tokio::test]
async fn codex_sample_retention_failure_keeps_declared_listeners_serving_blackbox() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("sample-retention-unavailable");
    let port_a = free_port();
    let port_b = free_port();
    let samples_root = home_guard.path.join(".rcc").join("codex-samples");
    let unreadable_port_dir = samples_root
        .join("openai-responses")
        .join("ports")
        .join("65535");
    fs::create_dir_all(&unreadable_port_dir).unwrap();
    fs::set_permissions(&unreadable_port_dir, fs::Permissions::from_mode(0o000)).unwrap();

    let mut manifest = p6_manifest(port_a, port_b, "http://127.0.0.1:1");
    manifest.debug.codex_samples = true;

    let handle = spawn_v3_server_aggregate(manifest).await.expect(
        "an unavailable debug sample retention directory must not stop the aggregate server",
    );
    assert_eq!(
        handle.listeners.len(),
        2,
        "every declared listener must still bind"
    );
    assert!(
        handle.has_active_listener(),
        "the aggregate server must still report an active listener"
    );

    let client = reqwest::Client::new();
    for listener in &handle.listeners {
        let health = timeout(
            Duration::from_secs(10),
            client
                .get(format!("http://{}/health", listener.addr))
                .send(),
        )
        .await
        .expect("health request must not hang")
        .expect("health request must reach the declared listener");
        assert_eq!(
            health.status(),
            StatusCode::OK,
            "declared listener {} must serve a real request",
            listener.server_id
        );
        let body: Value = health.json().await.unwrap();
        assert_eq!(body["server_id"], listener.server_id.as_str());
    }
    // The business surface, not only the status probe, must be serving.
    let models = timeout(
        Duration::from_secs(10),
        client
            .get(format!("http://{}/v1/models", handle.listeners[0].addr))
            .send(),
    )
    .await
    .expect("models request must not hang")
    .expect("models request must reach the declared listener");
    assert_eq!(models.status(), StatusCode::OK);
    let models: Value = models.json().await.unwrap();
    assert_eq!(models["object"], "list");
    assert!(models["data"]
        .as_array()
        .is_some_and(|data| !data.is_empty()));

    // Restore the scan permission so the test home can be removed.
    fs::set_permissions(&unreadable_port_dir, fs::Permissions::from_mode(0o700)).unwrap();
    handle.shutdown().await;
}

#[tokio::test]
async fn snapall_openai_chat_direct_persists_complete_four_stage_wire() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("snapall-openai-chat-direct");
    let (base_url, mut captures, shutdown) = start_controlled_openai_chat_upstream().await;
    std::env::set_var("V3_SNAPALL_TEST_KEY", "secret-key");
    let mut manifest = snapall_openai_chat_direct_manifest(free_port(), free_port(), &base_url);
    manifest.debug.snapshots = true;
    manifest.debug.codex_samples = true;
    manifest.debug.full_codex_sampling = true;
    manifest.debug.snapshot_direct = true;
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/chat/completions", handle.listeners[0].addr);
    let client = reqwest::Client::new();
    let large_marker = format!("snapall-chat-direct-{}", "x".repeat(200_000));

    let json_response = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "messages": [{"role": "user", "content": large_marker}],
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(json_response.status(), 200);
    let json_body = json_response.json::<Value>().await.unwrap();
    assert_eq!(json_body["id"], "chatcmpl_json");

    let sse_response = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "messages": [{"role": "user", "content": "snapall chat direct sse"}],
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_response.status(), 200);
    let sse_wire = sse_response.text().await.unwrap();
    assert!(
        sse_wire.contains("controlled chat SSE"),
        "client must receive the provider SSE business text: {sse_wire}"
    );

    handle
        .wait_for_codex_sample_persistence()
        .await
        .expect("accepted snapall samples must finish before disk inspection");
    let samples_root = home_guard
        .codex_samples_root_for("openai-chat-completions", handle.listeners[0].addr.port());
    let mut json_sample_dir = None;
    let mut sse_sample_dir = None;
    for entry in fs::read_dir(&samples_root)
        .unwrap_or_else(|error| panic!("sample root must exist at {samples_root:?}: {error}"))
    {
        let path = entry.unwrap().path();
        let request = fs::read_to_string(path.join("request.json")).unwrap_or_default();
        if request.contains("snapall-chat-direct-") {
            json_sample_dir = Some(path);
        } else if request.contains("snapall chat direct sse") {
            sse_sample_dir = Some(path);
        }
    }
    let json_sample_dir = json_sample_dir.expect("JSON request sample directory");
    let sse_sample_dir = sse_sample_dir.expect("SSE request sample directory");
    for sample_dir in [&json_sample_dir, &sse_sample_dir] {
        for artifact in [
            "request.json",
            "provider-request.json",
            "provider-response.json",
            "response.json",
        ] {
            assert!(
                sample_dir.join(artifact).is_file(),
                "snapall must persist {artifact} under {sample_dir:?}"
            );
        }
    }

    let json_request: Value =
        serde_json::from_str(&fs::read_to_string(json_sample_dir.join("request.json")).unwrap())
            .unwrap();
    assert_eq!(
        json_request["messages"][0]["content"].as_str(),
        Some(large_marker.as_str()),
        "request.json must preserve the complete large client payload"
    );
    let json_provider_request: Value = serde_json::from_str(
        &fs::read_to_string(json_sample_dir.join("provider-request.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(json_provider_request["body"]["model"], "chat-test");
    assert_eq!(
        json_provider_request["body"]["messages"][0]["content"].as_str(),
        Some(large_marker.as_str()),
        "provider-request.json must preserve the complete provider-bound request"
    );
    let json_provider_response: Value = serde_json::from_str(
        &fs::read_to_string(json_sample_dir.join("provider-response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(json_provider_response["bodyKind"], "json");
    assert_eq!(json_provider_response["body"]["id"], "chatcmpl_json");
    let json_response_sample: Value =
        serde_json::from_str(&fs::read_to_string(json_sample_dir.join("response.json")).unwrap())
            .unwrap();
    assert_eq!(json_response_sample["bodyKind"], "json");
    assert_eq!(json_response_sample["rawBody"], json_body);

    let sse_provider_response: Value = serde_json::from_str(
        &fs::read_to_string(sse_sample_dir.join("provider-response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(sse_provider_response["bodyKind"], "sse");
    assert!(sse_provider_response["rawSse"]
        .as_str()
        .is_some_and(|raw| raw.contains("controlled chat SSE")));
    let sse_response_sample: Value =
        serde_json::from_str(&fs::read_to_string(sse_sample_dir.join("response.json")).unwrap())
            .unwrap();
    assert_eq!(sse_response_sample["bodyKind"], "sse");
    assert_eq!(
        sse_response_sample["rawSse"].as_str(),
        Some(sse_wire.as_str()),
        "persisted rawSse must equal the exact wire received by the client"
    );
    assert!(captures.recv().await.is_some());
    assert!(captures.recv().await.is_some());

    let failures = handle.shutdown().await;
    assert!(failures.is_empty(), "sample writes failed: {failures:?}");
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_SNAPALL_TEST_KEY");
}

#[tokio::test]
async fn snapall_direct_matrix_persists_four_stage_exact_wire_for_all_protocols() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("snapall-direct-matrix");
    let (upstream_base, _captures, shutdown) = start_controlled_snapall_upstream().await;
    std::env::set_var("V3_SNAPALL_MATRIX_KEY", "snapall-matrix-secret");
    let mut manifest = snapall_all_protocols_manifest(free_port(), free_port(), &upstream_base);
    set_snapall_entry_protocol_modes(&mut manifest, V3EntryProtocolExecutionMode::Direct);
    enable_snapall_full_sampling(&mut manifest);
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.listeners[0].addr);

    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "openai-responses",
        &format!("{base}/v1/responses"),
        &format!("{base}/v1/responses"),
        json!({"model":"responses_ok.responses-wire","input":"snapall direct responses json","stream":false}),
        json!({"model":"responses_ok.responses-wire","input":"snapall direct responses sse","stream":true}),
        "snapall direct responses json",
        "snapall direct responses sse",
        "controlled responses JSON",
        "controlled responses SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "openai-chat-completions",
        &format!("{base}/v1/chat/completions"),
        &format!("{base}/v1/chat/completions"),
        json!({"model":"chat_ok.chat-wire","messages":[{"role":"user","content":"snapall direct chat json"}],"stream":false}),
        json!({"model":"chat_ok.chat-wire","messages":[{"role":"user","content":"snapall direct chat sse"}],"stream":true}),
        "snapall direct chat json",
        "snapall direct chat sse",
        "controlled chat JSON",
        "controlled chat SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "anthropic-messages",
        &format!("{base}/v1/messages"),
        &format!("{base}/v1/messages"),
        json!({"model":"anthropic_ok.anthropic-wire","max_tokens":32,"messages":[{"role":"user","content":"snapall direct anthropic json"}],"stream":false}),
        json!({"model":"anthropic_ok.anthropic-wire","max_tokens":32,"messages":[{"role":"user","content":"snapall direct anthropic sse"}],"stream":true}),
        "snapall direct anthropic json",
        "snapall direct anthropic sse",
        "controlled anthropic JSON",
        "controlled anthropic SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "gemini-generate-content",
        &format!("{base}/v1beta/models/gemini_ok.gemini-wire:generateContent"),
        &format!("{base}/v1beta/models/gemini_ok.gemini-wire:streamGenerateContent?alt=sse"),
        json!({"contents":[{"role":"user","parts":[{"text":"snapall direct gemini json"}]}]}),
        json!({"contents":[{"role":"user","parts":[{"text":"snapall direct gemini sse"}]}]}),
        "snapall direct gemini json",
        "snapall direct gemini sse",
        "controlled gemini JSON",
        "controlled gemini SSE",
    )
    .await;

    let failures = handle.shutdown().await;
    assert!(failures.is_empty(), "sample writes failed: {failures:?}");
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_SNAPALL_MATRIX_KEY");
}

#[tokio::test]
async fn snapall_relay_matrix_persists_four_stage_exact_wire_for_all_protocols() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("snapall-relay-matrix");
    let (upstream_base, _captures, shutdown) = start_controlled_snapall_upstream().await;
    std::env::set_var("V3_SNAPALL_MATRIX_KEY", "snapall-matrix-secret");
    let mut manifest = snapall_all_protocols_manifest(free_port(), free_port(), &upstream_base);
    set_snapall_entry_protocol_modes(&mut manifest, V3EntryProtocolExecutionMode::Relay);
    enable_snapall_full_sampling(&mut manifest);
    manifest
        .debug
        .retention
        .insert("raw_requests".to_string(), 0);
    manifest
        .debug
        .retention
        .insert("raw_responses".to_string(), 0);
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.listeners[0].addr);

    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "openai-responses",
        &format!("{base}/v1/responses"),
        &format!("{base}/v1/responses"),
        json!({"model":"responses_ok.responses-wire","input":"snapall relay responses json","stream":false}),
        json!({"model":"responses_ok.responses-wire","input":"snapall relay responses sse","stream":true}),
        "snapall relay responses json",
        "snapall relay responses sse",
        "controlled responses JSON",
        "controlled responses SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "openai-chat-completions",
        &format!("{base}/v1/chat/completions"),
        &format!("{base}/v1/chat/completions"),
        json!({"model":"chat_ok.chat-wire","messages":[{"role":"user","content":"snapall relay chat json"}],"stream":false}),
        json!({"model":"chat_ok.chat-wire","messages":[{"role":"user","content":"snapall relay chat sse"}],"stream":true}),
        "snapall relay chat json",
        "snapall relay chat sse",
        "controlled chat JSON",
        "controlled chat SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "anthropic-messages",
        &format!("{base}/v1/messages"),
        &format!("{base}/v1/messages"),
        json!({"model":"anthropic_ok.anthropic-wire","max_tokens":32,"messages":[{"role":"user","content":"snapall relay anthropic json"}],"stream":false}),
        json!({"model":"anthropic_ok.anthropic-wire","max_tokens":32,"messages":[{"role":"user","content":"snapall relay anthropic sse"}],"stream":true}),
        "snapall relay anthropic json",
        "snapall relay anthropic sse",
        "controlled anthropic JSON",
        "controlled anthropic SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "gemini-generate-content",
        &format!("{base}/v1beta/models/gemini_ok.gemini-wire:generateContent"),
        &format!("{base}/v1beta/models/gemini_ok.gemini-wire:streamGenerateContent?alt=sse"),
        json!({"contents":[{"role":"user","parts":[{"text":"snapall relay gemini json"}]}]}),
        json!({"contents":[{"role":"user","parts":[{"text":"snapall relay gemini sse"}]}]}),
        "snapall relay gemini json",
        "snapall relay gemini sse",
        "controlled gemini JSON",
        "controlled gemini SSE",
    )
    .await;

    let failures = handle.shutdown().await;
    assert!(failures.is_empty(), "sample writes failed: {failures:?}");
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_SNAPALL_MATRIX_KEY");
}

#[tokio::test]
async fn snapall_direct_relay_handoffs_persist_four_stage_exact_wire() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("snapall-handoff-matrix");
    let (upstream_base, mut captures, shutdown) = start_controlled_snapall_upstream().await;
    std::env::set_var("V3_SNAPALL_MATRIX_KEY", "snapall-matrix-secret");
    let mut manifest = snapall_handoff_manifest(free_port(), free_port(), &upstream_base);
    set_snapall_entry_protocol_modes(&mut manifest, V3EntryProtocolExecutionMode::Direct);
    enable_snapall_full_sampling(&mut manifest);
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.listeners[0].addr);

    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "openai-chat-completions",
        &format!("{base}/v1/chat/completions"),
        &format!("{base}/v1/chat/completions"),
        json!({"model":"chat-alpha-wire","messages":[{"role":"user","content":"snapall handoff chat json"}],"stream":false}),
        json!({"model":"chat-alpha-wire","messages":[{"role":"user","content":"snapall handoff chat sse"}],"stream":true}),
        "snapall handoff chat json",
        "snapall handoff chat sse",
        "controlled responses JSON",
        "controlled responses SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "anthropic-messages",
        &format!("{base}/v1/messages"),
        &format!("{base}/v1/messages"),
        json!({"model":"anthropic-alpha-wire","max_tokens":32,"messages":[{"role":"user","content":"snapall handoff anthropic json"}],"stream":false}),
        json!({"model":"anthropic-alpha-wire","max_tokens":32,"messages":[{"role":"user","content":"snapall handoff anthropic sse"}],"stream":true}),
        "snapall handoff anthropic json",
        "snapall handoff anthropic sse",
        "controlled chat JSON",
        "controlled chat SSE",
    )
    .await;
    assert_snapall_protocol_json_and_sse(
        &handle,
        &home_guard,
        &client,
        "gemini-generate-content",
        &format!("{base}/v1beta/models/gemini-alpha-wire:generateContent"),
        &format!("{base}/v1beta/models/gemini-alpha-wire:streamGenerateContent?alt=sse"),
        json!({"contents":[{"role":"user","parts":[{"text":"snapall handoff gemini json"}]}]}),
        json!({"contents":[{"role":"user","parts":[{"text":"snapall handoff gemini sse"}]}]}),
        "snapall handoff gemini json",
        "snapall handoff gemini sse",
        "controlled chat JSON",
        "controlled chat SSE",
    )
    .await;

    for (marker, direct_model, relay_model) in [
        (
            "snapall handoff chat json",
            Some("chat-alpha-wire"),
            "responses-wire",
        ),
        (
            "snapall handoff chat sse",
            Some("chat-alpha-wire"),
            "responses-wire",
        ),
        (
            "snapall handoff anthropic json",
            Some("anthropic-alpha-wire"),
            "chat-ok-wire",
        ),
        (
            "snapall handoff anthropic sse",
            Some("anthropic-alpha-wire"),
            "chat-ok-wire",
        ),
        ("snapall handoff gemini json", None, "chat-ok-wire"),
        ("snapall handoff gemini sse", None, "chat-ok-wire"),
    ] {
        let direct = captures
            .try_recv()
            .expect("the failing Direct provider must be attempted");
        let relay = captures
            .try_recv()
            .expect("the Relay provider must recover that request");
        assert!(
            direct.body.to_string().contains(marker),
            "Direct attempt must preserve its request: {direct:?}"
        );
        assert!(
            relay.body.to_string().contains(marker),
            "Relay attempt must preserve the same request: {relay:?}"
        );
        if let Some(model) = direct_model {
            assert_eq!(direct.body["model"], model);
        } else {
            assert!(
                direct.body["contents"].is_array(),
                "the first Gemini attempt must use the actual Gemini wire"
            );
        }
        assert_eq!(relay.body["model"], relay_model);
    }
    assert!(
        captures.try_recv().is_err(),
        "handoff must not create extra provider attempts"
    );

    let failures = handle.shutdown().await;
    assert!(failures.is_empty(), "sample writes failed: {failures:?}");
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_SNAPALL_MATRIX_KEY");
}

/// F5: a configured debug `log_file` that cannot be opened must degrade the
/// optional sink, not stop the server, and must be reported as unavailable.
///
/// The sink's parent path is a regular file, so opening the sink fails for real.
/// The case asserts the server starts, serves real HTTP, and the debug status
/// projection reports `log_sink_failure` with a reason instead of reporting a
/// working sink.
///
/// Before the fix this startup returned `Err`
/// (`build_v3_debug_runtime_from_manifest(...).map_err(std::io::Error::other)?`),
/// so the `expect` below failed and `log_sink_failure` did not exist at all.
#[tokio::test]
async fn debug_log_sink_failure_degrades_and_is_reported_unavailable_blackbox() {
    let _test_guard = TEST_LOCK.lock().await;
    let port_a = free_port();
    let port_b = free_port();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-debug-log-sink-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let blocking_parent = root.join("log-parent-is-a-file");
    fs::write(&blocking_parent, b"not a directory\n").unwrap();
    let log_file = blocking_parent.join("debug.log");
    let log_file_text = log_file.display().to_string();

    let mut manifest = p6_manifest(port_a, port_b, "http://127.0.0.1:1");
    manifest.debug.log_file = Some(log_file_text.clone());

    let handle = spawn_v3_server_aggregate(manifest)
        .await
        .expect("an unopenable debug log sink must not stop the aggregate server");

    let client = reqwest::Client::new();
    let health = timeout(
        Duration::from_secs(10),
        client
            .get(format!("http://{}/health", handle.listeners[0].addr))
            .send(),
    )
    .await
    .expect("health request must not hang")
    .expect("health request must reach the listener");
    assert_eq!(health.status(), StatusCode::OK);

    let status: Value = timeout(
        Duration::from_secs(10),
        client
            .get(format!(
                "http://{}/_routecodex/debug/status",
                handle.listeners[0].addr
            ))
            .send(),
    )
    .await
    .expect("debug status request must not hang")
    .expect("debug status request must reach the listener")
    .json()
    .await
    .unwrap();
    let reason = status["debug"]["log_sink_failure"]
        .as_str()
        .expect("a degraded debug log sink must be reported as unavailable, not as working");
    assert!(
        reason.contains("unavailable"),
        "the degraded sink reason must state the sink is unavailable, got {reason}"
    );
    assert!(
        reason.contains(&log_file_text),
        "the degraded sink reason must name the configured sink, got {reason}"
    );
    assert!(
        !log_file.exists(),
        "a degraded sink must not silently create the configured file"
    );

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&root);
}

/// F7: `/health` is a status probe. It must always answer with a complete HTTP
/// response carrying a JSON body, never a connection reset, and it must not take
/// the server down.
///
/// The case accepts either the 200 projection (build version available) or the
/// typed internal request-stage projection 598 (`error.code` present), then
/// proves a following request still works. A `RuntimeFailure` projection
/// resolves its own internal status, so 598 is the observable error status.
///
/// Before the fix the handler used `.expect(...)` on the build-version lookup and
/// would panic (no complete HTTP response) whenever that lookup failed. In this
/// test binary `ROUTECODEX_BUILD_VERSION` is always embedded at compile time by
/// `routecodex-v3-config/build.rs`, so the panic branch is not reachable here and
/// this case cannot discriminate pre/post fix by construction.
#[tokio::test]
async fn health_probe_always_returns_a_complete_http_json_projection_blackbox() {
    let _test_guard = TEST_LOCK.lock().await;
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), "http://127.0.0.1:1"))
            .await
            .expect("the aggregate server must start");
    let addr = handle.listeners[0].addr;

    let mut stream = timeout(Duration::from_secs(10), TcpStream::connect(addr))
        .await
        .expect("health connect must not hang")
        .expect("health connect must reach the listener");
    timeout(
        Duration::from_secs(10),
        stream.write_all(b"GET /health HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n"),
    )
    .await
    .expect("health request write must not hang")
    .unwrap();
    let wire = timeout(
        Duration::from_secs(10),
        read_raw_content_length_response(&mut stream),
    )
    .await
    .expect("a status probe must answer with a complete HTTP response, never a reset");
    let text = String::from_utf8(wire).unwrap();
    let (head, body_text) = text
        .split_once("\r\n\r\n")
        .expect("a status probe must return a complete HTTP response head");
    let body: Value =
        serde_json::from_str(body_text).expect("the status probe must return a JSON body");
    assert!(
        body.is_object(),
        "the health projection must be a JSON object, got {body}"
    );
    if head.starts_with("HTTP/1.1 200") {
        assert_eq!(body["status"], "ok");
        assert!(
            body["build_version"]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty()),
            "a 200 health projection must carry the build version, got {body}"
        );
    } else {
        assert!(
            head.starts_with("HTTP/1.1 598"),
            "unexpected health status line: {head}"
        );
        assert!(
            body["error"]["code"]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty()),
            "an unavailable build version must project a typed error, got {body}"
        );
    }

    // The probe must not take the server down.
    let follow_up = timeout(
        Duration::from_secs(10),
        reqwest::Client::new()
            .get(format!("http://{addr}/health"))
            .send(),
    )
    .await
    .expect("follow-up health request must not hang")
    .expect("follow-up health request must reach the listener");
    assert!(
        matches!(
            follow_up.status(),
            StatusCode::OK | StatusCode::INTERNAL_SERVER_ERROR
        ),
        "unexpected follow-up status {}",
        follow_up.status()
    );
    let follow_up_body: Value = follow_up
        .json()
        .await
        .expect("the follow-up probe must also return a JSON body");
    assert!(follow_up_body.is_object());

    handle.shutdown().await;
}

const V3_SERVER_ACCEPT_ERROR_CHILD_ENV: &str = "RCC_V3_SERVER_ACCEPT_ERROR_CHILD";

/// F4 (parent): RLIMIT_NOFILE is process-wide, so the inducing case runs in a
/// dedicated child process; this case asserts on the child's observed result.
///
/// Before the fix the child cannot even compile (the listener accept-failure
/// accessors did not exist) and, at runtime, the listener task exited on the
/// first `accept()` error (`let Ok((stream, remote_addr)) = accepted else {
/// break }`), so the queued connection was never answered.
#[cfg(unix)]
#[test]
fn v3_listener_survives_real_accept_error_blackbox() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "v3_listener_survives_real_accept_error_child_blackbox",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(V3_SERVER_ACCEPT_ERROR_CHILD_ENV, "1")
        .output()
        .expect("spawn the dedicated accept-error child process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "child accept-error case did not pass:\nstatus={:?}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains("V3_ACCEPT_ERROR_KEEPS_SERVING=ok"),
        "child must report that the listener kept serving:\n{stdout}"
    );
    let count = stdout
        .split("V3_ACCEPT_FAILURE_COUNT=")
        .nth(1)
        .and_then(|rest| {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().ok()
        })
        .unwrap_or_else(|| {
            panic!("child must report the observed accept failure count:\n{stdout}")
        });
    assert!(
        count > 0,
        "the real accept failure must be recorded instead of silent, got {count}"
    );
}

/// F4 (child): start the real aggregate server, prove a real HTTP request
/// succeeds, exhaust the process descriptor limit so the next `accept()` fails
/// with a real EMFILE, then prove the listener still answers the connection that
/// was queued during the failure and still serves fresh connections.
#[cfg(unix)]
#[tokio::test]
async fn v3_listener_survives_real_accept_error_child_blackbox() {
    if std::env::var_os(V3_SERVER_ACCEPT_ERROR_CHILD_ENV).is_none() {
        // The descriptor limit change below is process-wide, so this case only
        // runs inside the dedicated child process spawned by the parent case.
        return;
    }
    use std::os::unix::io::FromRawFd;

    let _test_guard = TEST_LOCK.lock().await;
    let handle =
        spawn_v3_server_aggregate(p6_manifest(free_port(), free_port(), "http://127.0.0.1:1"))
            .await
            .expect("the aggregate server must start");
    let addr = handle.listeners[0].addr;
    let server_id = handle.listeners[0].server_id.clone();
    let client = reqwest::Client::new();

    let baseline = timeout(
        Duration::from_secs(10),
        client.get(format!("http://{addr}/health")).send(),
    )
    .await
    .expect("baseline health request must not hang")
    .expect("baseline health request must reach the listener");
    assert_eq!(baseline.status(), StatusCode::OK);
    let failures_before = handle.listener_accept_failure_count();

    // Pre-create the client socket while descriptors are still available, then
    // exhaust the limit. `connect()` reuses that descriptor, so the kernel still
    // queues the connection while the server cannot accept it.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    assert!(
        fd >= 0,
        "pre-created client socket: {}",
        std::io::Error::last_os_error()
    );
    let (saved_soft, saved_hard) = current_v3_test_nofile_limit();
    set_v3_test_nofile_limit(0, saved_hard);
    let sockaddr = v3_test_loopback_sockaddr(addr);
    let connected = unsafe {
        libc::connect(
            fd,
            &sockaddr as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    assert_eq!(
        connected,
        0,
        "the queued connection must complete while the server cannot accept it: {}",
        std::io::Error::last_os_error()
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while handle.listener_accept_failure_count() == failures_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a real accept failure must be recorded while descriptors are exhausted"
        );
        sleep(Duration::from_millis(10)).await;
    }
    set_v3_test_nofile_limit(saved_soft, saved_hard);

    // The connection queued during the failure is not part of the contract: the
    // kernel may abort it while accept() keeps failing with EMFILE. Release it
    // and prove the listener still accepts and serves a fresh real connection.
    drop(unsafe { std::net::TcpStream::from_raw_fd(fd) });

    assert!(
        handle.has_active_listener(),
        "the listener must still report active after a transient accept failure"
    );
    let follow_up = timeout(
        Duration::from_secs(10),
        client.get(format!("http://{addr}/health")).send(),
    )
    .await
    .expect("follow-up health request must not hang")
    .expect("follow-up health request must reach the listener");
    assert_eq!(
        follow_up.status(),
        StatusCode::OK,
        "the listener must keep serving after a real accept error"
    );
    let follow_up_body: Value = follow_up.json().await.unwrap();
    assert_eq!(follow_up_body["server_id"], server_id.as_str());

    let failures_after = handle.listener_accept_failure_count();
    let last_error = handle.listener_last_accept_error();
    assert!(
        failures_after > failures_before,
        "the accept failure must be recorded: before={failures_before} after={failures_after}"
    );
    assert!(
        last_error.is_some_and(|reason| !reason.trim().is_empty()),
        "the accept failure must not be silent"
    );
    println!("V3_ACCEPT_FAILURE_COUNT={failures_after}");
    println!("V3_ACCEPT_ERROR_KEEPS_SERVING=ok");

    handle.shutdown().await;
}

/// Native Responses history must remain lossless for an unprofiled provider.
/// Real public entry: client request -> responses direct provider projection ->
/// controlled upstream captures the outgoing body. Both the opaque encrypted
/// part and visible input text must survive. Provider-private profiles perform
/// their scoped compatibility adjustment after this standard projection.
#[tokio::test]
async fn responses_direct_agent_message_encrypted_content_reaches_provider_wire() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("agent-message-cipher-direct");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "agent-message-cipher-key");
    let provider_body = serde_json::to_vec(&json!({
        "id": "resp_am",
        "object": "response",
        "status": "completed",
        "model": "wire-protocol",
        "output": [{
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": "ok"}]
        }]
    }))
    .unwrap();
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "application/json",
        provider_body,
    )
    .await;
    let handle = spawn_v3_server_aggregate(responses_direct_binding_provider_protocol_manifest(
        free_port(),
        free_port(),
        "responses",
        &provider_base_url,
        r#""direct""#,
    ))
    .await
    .unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let response = client
        .post(&endpoint)
        .header("accept", "application/json")
        .json(&json!({
            "model": "client-test",
            "stream": false,
            "input": [
                {"type": "agent_message", "author": "/root", "recipient": "/worker",
                 "content": [
                    {"type": "input_text", "text": "Message Type: NEW_TASK"},
                    {"type": "encrypted_content", "encrypted_content": "gAAAA_FERNET_HOST_CIPHER"}
                 ]},
                {"role": "user", "content": [{"type": "input_text", "text": "hi"}]}
            ]
        }))
        .send()
        .await
        .expect("public Responses request must reach provider");
    assert_eq!(response.status(), StatusCode::OK);
    let client_response: Value = response.json().await.unwrap();
    assert_eq!(client_response["status"], "completed", "{client_response}");

    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("provider attempt must reach controlled upstream")
        .expect("controlled upstream must capture request");
    let input = capture.body["input"]
        .as_array()
        .expect("provider wire input must be an array");
    let agent = input
        .iter()
        .find(|item| item.get("type").and_then(|v| v.as_str()) == Some("agent_message"))
        .expect("agent_message must be forwarded to the provider wire");
    let parts = agent["content"]
        .as_array()
        .expect("agent_message content array");
    assert!(
        parts.iter().any(|part| {
            part.get("type").and_then(|v| v.as_str()) == Some("encrypted_content")
                && part.get("encrypted_content").and_then(|v| v.as_str())
                    == Some("gAAAA_FERNET_HOST_CIPHER")
        }),
        "native Fernet ciphertext part must reach the unprofiled provider wire: {}",
        capture.body
    );
    assert!(
        parts
            .iter()
            .any(|part| part.get("text").and_then(|v| v.as_str()) == Some("Message Type: NEW_TASK")),
        "visible input_text part must be preserved: {}",
        capture.body
    );

    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

/// Defense-in-depth for non-single-provider routes: even when the selected
/// model is in the `gpt-*` family, a multi-provider route must strip
/// `reasoning.encrypted_content` on the request side without injecting a
/// synthetic `text` field, while a single-provider `gpt-*` route retains it.
#[tokio::test]
async fn responses_direct_multi_provider_gpt_strips_request_reasoning_encrypted_content() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("multi-provider-request-cipher-defense");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_PROTOCOL_DECISION_KEY", "multi-provider-cipher-key");
    let provider_body = serde_json::to_vec(&json!({
        "id": "resp_mp",
        "object": "response",
        "status": "completed",
        "model": "gpt-6.1-sol",
        "output": [{
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": "ok"}]
        }]
    }))
    .unwrap();
    let (provider_base_url, mut captures, shutdown) = start_controlled_terminal_upstream_with_body(
        StatusCode::OK,
        "application/json",
        provider_body,
    )
    .await;
    let port_multi = free_port();
    let port_single = free_port();
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let source = format!(
        r#"
version = 3
{hub_v1_declaration}
[servers.multi]
bind = "127.0.0.1"
port = {port_multi}
routing_group = "multi"
endpoints = ["responses"]
[servers.multi.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[servers.single]
bind = "127.0.0.1"
port = {port_single}
routing_group = "single"
endpoints = ["responses"]
[servers.single.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[providers.primary]
type = "responses"
base_url = "{provider_base_url}"
default_model = "gpt-6.1-sol"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_PROTOCOL_DECISION_KEY" }}] }}
[providers.primary.models."gpt-6.1-sol"]
wire_name = "gpt-6.1-sol"
capabilities = ["text", "tools"]
supports_streaming = true
supports_thinking = true
max_tokens = 4096
max_context_tokens = 128000

[providers.secondary]
type = "responses"
base_url = "{provider_base_url}"
default_model = "gpt-6.1-sol"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_PROTOCOL_DECISION_KEY" }}] }}
[providers.secondary.models."gpt-6.1-sol"]
wire_name = "gpt-6.1-sol"
capabilities = ["text", "tools"]
supports_streaming = true
supports_thinking = true
max_tokens = 4096
max_context_tokens = 128000

[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 8, raw_responses = 8, events = 64 }}

[route_groups.multi.pools.default]
selection = {{ strategy = "priority" }}
targets = [
    {{ kind = "provider_model", provider = "primary", model = "gpt-6.1-sol", key = "key", priority = 1 }},
    {{ kind = "provider_model", provider = "secondary", model = "gpt-6.1-sol", key = "key", priority = 2 }},
]

[route_groups.single.pools.default]
selection = {{ strategy = "priority" }}
targets = [
    {{ kind = "provider_model", provider = "primary", model = "gpt-6.1-sol", key = "key", priority = 1 }},
]
"#
    );
    let authored = routecodex_v3_config::parse_v3_config_02_authoring(&source).unwrap();
    let manifest = routecodex_v3_config::compile_v3_config_05_manifest(authored).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let payload = json!({
        "model": "gpt-6.1-sol",
        "stream": false,
        "input": [
            {
                "type": "reasoning",
                "id": "rs_hist",
                "summary": [{"type": "summary_text", "text": "visible"}],
                "encrypted_content": "rsn_foreign_cipher"
            },
            {"role": "user", "content": [{"type": "input_text", "text": "hi"}]}
        ]
    });

    // 1. Multi-provider gpt route must strip reasoning.encrypted_content on request side.
    let multi_res = client
        .post(format!("http://127.0.0.1:{port_multi}/v1/responses"))
        .header("accept", "application/json")
        .json(&payload)
        .send()
        .await
        .expect("multi-provider request must succeed");
    assert_eq!(multi_res.status(), StatusCode::OK);
    let multi_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("multi-provider attempt must reach upstream")
        .expect("capture");
    let multi_reasoning = &multi_capture.body["input"][0];
    assert!(
        multi_reasoning.get("encrypted_content").is_none(),
        "multi-provider request must strip reasoning.encrypted_content: {}",
        multi_capture.body
    );
    assert!(
        multi_reasoning.get("text").is_none(),
        "OpenAI Responses reasoning must not inject synthetic text field: {}",
        multi_capture.body
    );
    assert_eq!(multi_reasoning["summary"][0]["text"], "visible");

    // 2. Single-provider gpt route must retain reasoning.encrypted_content.
    let single_res = client
        .post(format!("http://127.0.0.1:{port_single}/v1/responses"))
        .header("accept", "application/json")
        .json(&payload)
        .send()
        .await
        .expect("single-provider request must succeed");
    assert_eq!(single_res.status(), StatusCode::OK);
    let single_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .expect("single-provider attempt must reach upstream")
        .expect("capture");
    assert_eq!(
        single_capture.body["input"][0]["encrypted_content"], "rsn_foreign_cipher",
        "single-provider gpt route must retain reasoning.encrypted_content"
    );

    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

fn a50622c_assert_gemini_store_records(
    records: &[Value],
    expected_path: Option<&str>,
    expected_value: Option<bool>,
) {
    assert_eq!(
        records.len(),
        usize::from(expected_value.is_some()),
        "{records:?}"
    );
    for record in records {
        assert_eq!(record["target_protocol"], "gemini", "{record}");
        assert_eq!(record["json_path"], expected_path.unwrap(), "{record}");
        assert_eq!(
            record["source_value"],
            json!(expected_value.unwrap()),
            "{record}"
        );
        assert_eq!(
            record["canonical_value"],
            json!(expected_value.unwrap()),
            "{record}"
        );
        assert_eq!(
            record["stage"], "outbound_target_protocol_projection",
            "{record}"
        );
        assert_eq!(
            record["reason"], "unmapped_target_protocol_field_unrepresentable",
            "{record}"
        );
        assert!(
            record["request_id"]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "{record}"
        );
        assert!(
            record["entry_port"]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "{record}"
        );
        assert_eq!(
            record["drop_site"], "project_gemini_store_to_wire",
            "{record}"
        );
    }
}

#[tokio::test]
async fn a50622c_gemini_store_public() {
    let _test_guard = TEST_LOCK.lock().await;
    let home_guard = TestHomeGuard::new("a50622c-gemini-store");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let (provider_url, mut captures, shutdown) = start_controlled_snapall_upstream().await;
    std::env::set_var("V3_P6_TEST_KEY", "controlled-a50622c-gemini-store");
    let mut manifest = responses_relay_provider_protocol_manifest(
        free_port(),
        free_port(),
        provider_url.trim_end_matches("/v1"),
        "gemini",
        None,
    );
    for server in manifest.servers.values_mut() {
        server.endpoints = vec!["gemini".to_string()];
    }
    let drop_log = home_guard.path.join("projection-drops.jsonl");
    manifest.debug.projection_drop_log_file = Some(drop_log.display().to_string());
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let endpoint = format!(
        "http://{}/v1beta/models/client-test:generateContent",
        handle.listeners[0].addr
    );
    for (marker, root_store, ext_store, expected_path, expected_value) in [
        ("root-true", Some(true), None, Some("$.store"), Some(true)),
        (
            "root-false",
            Some(false),
            None,
            Some("$.store"),
            Some(false),
        ),
        ("absent", None, None, None, None),
        (
            "ext-true",
            None,
            Some(true),
            Some("$.routecodex_chat_extension.responses_request.store"),
            Some(true),
        ),
        (
            "ext-false",
            None,
            Some(false),
            Some("$.routecodex_chat_extension.responses_request.store"),
            Some(false),
        ),
    ] {
        let mut request = json!({
            "contents": [{"role": "user", "parts": [{"text": "gemini store request"}]}],
            "generationConfig": {"temperature": 0.2}
        });
        if let Some(store) = root_store {
            request["store"] = json!(store);
        }
        if let Some(ext_store) = ext_store {
            request["routecodex_chat_extension"] = json!({
                "responses_request": { "store": ext_store }
            });
        }
        let response = client
            .post(&endpoint)
            .header("accept", "application/json")
            .json(&request)
            .send()
            .await;
        let (status, body) = match response {
            Ok(response) => (response.status(), response.text().await),
            Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, Err(error)),
        };
        let first = captures.try_recv().ok();
        let duplicate = captures.try_recv().ok();
        let records: Vec<Value> = fs::read_to_string(&drop_log)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let _ = fs::remove_file(&drop_log);

        assert_eq!(
            status,
            StatusCode::OK,
            "store={marker} {body:?} first={first:?}"
        );
        let body = body.expect("client business response must finish");
        let client_response: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            client_response["candidates"][0]["content"]["parts"][0]["text"],
            "controlled gemini JSON",
            "{body}"
        );
        let first = first.expect("Gemini provider must receive the first attempt");
        assert!(
            first.body.get("store").is_none(),
            "store={marker} body={} records={records:?}",
            first.body
        );
        assert!(
            first.body.get("routecodex_chat_extension").is_none(),
            "{}",
            first.body
        );
        assert_eq!(
            first
                .body
                .pointer("/contents/0/parts/0/text")
                .and_then(Value::as_str),
            Some("gemini store request"),
            "{}",
            first.body
        );
        assert!(duplicate.is_none(), "store={marker}");
        a50622c_assert_gemini_store_records(&records, expected_path, expected_value);
    }

    // Malformed non-boolean or conflicting root/extension `store` must fail explicitly before hitting the provider.
    for (label, invalid_payload) in [
        (
            "malformed",
            json!({
                "contents": [{"role": "user", "parts": [{"text": "bad store"}]}],
                "store": "true"
            }),
        ),
        (
            "conflicting",
            json!({
                "contents": [{"role": "user", "parts": [{"text": "conflicting store"}]}],
                "store": true,
                "routecodex_chat_extension": {
                    "responses_request": { "store": false }
                }
            }),
        ),
    ] {
        let invalid = client
            .post(&endpoint)
            .header("accept", "application/json")
            .json(&invalid_payload)
            .send()
            .await;
        assert!(
            invalid.as_ref().is_err() || !invalid.as_ref().unwrap().status().is_success(),
            "{label} Gemini store must fail locally"
        );
        assert!(
            captures.try_recv().is_err(),
            "{label} Gemini store must not reach provider upstream"
        );
    }

    handle.shutdown().await;
    shutdown.send(()).unwrap();
    std::env::remove_var("V3_P6_TEST_KEY");
}

#[tokio::test]
async fn responses_relay_openai_chat_namespaced_custom_exec_unprefixed_leaf_roundtrip_blackbox() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _test_guard = TEST_LOCK.lock().await;
    let turn_counter = Arc::new(AtomicUsize::new(0));
    let captured_bodies = Arc::new(tokio::sync::Mutex::new(Vec::<Value>::new()));
    let turn_counter_route = Arc::clone(&turn_counter);
    let captured_bodies_route = Arc::clone(&captured_bodies);

    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |axum::Json(body): axum::Json<Value>| {
            let turn_counter = Arc::clone(&turn_counter_route);
            let captured_bodies = Arc::clone(&captured_bodies_route);
            async move {
                let turn = turn_counter.fetch_add(1, Ordering::SeqCst);
                captured_bodies.lock().await.push(body);
                if turn == 0 {
                    axum::Json(json!({
                        "id": "chatcmpl_leaf_exec_turn1",
                        "object": "chat.completion",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "",
                                "tool_calls": [{
                                    "id": "call_00_leaf_exec",
                                    "type": "function",
                                    "function": {
                                        "name": "exec",
                                        "arguments": "{\"input\":\"const r = await tools.exec_command({cmd:\\\"pwd\\\"}); text(r.output);\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }]
                    }))
                } else {
                    axum::Json(json!({
                        "id": "chatcmpl_leaf_exec_turn2",
                        "object": "chat.completion",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "pwd completed"
                            },
                            "finish_reason": "stop"
                        }]
                    }))
                }
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    std::env::set_var("V3_35AA_RELAY_FAIL_KEY", "secret-fail-key");
    std::env::set_var("V3_35AA_RELAY_OK_KEY", "secret-ok-key");
    let handle = spawn_v3_server_aggregate(responses_relay_openai_chat_status_manifest(
        free_port(),
        free_port(),
        &provider_base_url,
        Some(&provider_base_url),
        60_000,
    ))
    .await
    .unwrap();

    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let additional_tools = json!({
        "type": "additional_tools",
        "role": "developer",
        "tools": [{
            "type": "namespace",
            "name": "functions",
            "tools": [{
                "type": "custom",
                "name": "exec",
                "description": "Run JavaScript code"
            }]
        }]
    });

    let first = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "input": [
                additional_tools.clone(),
                {"role": "user", "content": "run pwd"}
            ],
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first_body: Value = first.json().await.unwrap();
    let call = &first_body["output"][0];
    assert_eq!(
        call["type"], "custom_tool_call",
        "unexpected output item: {first_body}"
    );
    assert_eq!(call["namespace"], "functions");
    assert_eq!(call["name"], "exec");
    assert_eq!(call["call_id"], "call_00_leaf_exec");
    assert_eq!(
        call["input"],
        "const r = await tools.exec_command({cmd:\"pwd\"}); text(r.output);"
    );

    let second = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "input": [
                additional_tools,
                {"role": "user", "content": "run pwd"},
                call.clone(),
                {"type": "custom_tool_call_output", "call_id": "call_00_leaf_exec", "output": "/tmp"}
            ],
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    let second_body: Value = second.json().await.unwrap();
    assert_eq!(second_body["status"], "completed");

    let captured = captured_bodies.lock().await;
    assert_eq!(captured.len(), 2);
    assert!(
        captured[1]["messages"].as_array().is_some_and(|msgs| {
            msgs.iter().any(|m| {
                m["role"] == "tool"
                    && m["tool_call_id"] == "call_00_leaf_exec"
                    && m["content"] == "/tmp"
            })
        }),
        "turn 2 must carry paired tool output: {:?}",
        captured[1]
    );

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_35AA_RELAY_FAIL_KEY");
    std::env::remove_var("V3_35AA_RELAY_OK_KEY");
}

#[tokio::test]
async fn responses_relay_fallback_to_direct_preserves_native_input_without_chat_roundtrip() {
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let relay_hit = Arc::new(AtomicUsize::new(0));
    let direct_bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let relay_hit_route = Arc::clone(&relay_hit);
    let direct_bodies_route = Arc::clone(&direct_bodies);

    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(move || {
                let relay_hit = Arc::clone(&relay_hit_route);
                async move {
                    relay_hit.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        axum::Json(json!({"error":{"type":"rate_limit_error","message":"busy"}})),
                    )
                }
            }),
        )
        .route(
            "/v1/responses",
            post(move |axum::Json(body): axum::Json<Value>| {
                let direct_bodies = Arc::clone(&direct_bodies_route);
                async move {
                    direct_bodies.lock().await.push(body);
                    axum::Json(json!({
                        "id": "resp_direct_handoff_ok",
                        "object": "response",
                        "status": "completed",
                        "output": [
                            {
                                "id": "rs_ok",
                                "type": "reasoning",
                                "summary": [{"type": "summary_text", "text": "Native handoff completed"}]
                            },
                            {
                                "id": "msg_ok",
                                "type": "message",
                                "role": "assistant",
                                "status": "completed",
                                "content": [{"type": "output_text", "text": "native direct handoff ok"}]
                            }
                        ]
                    }))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    std::env::set_var("V3_RELAY_TO_DIRECT_KEY", "secret-key");
    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.a.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]
[providers.relay_chat]
type = "openai_chat"
base_url = "{provider_base_url}"
default_model = "chat-m"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_RELAY_TO_DIRECT_KEY" }}] }}
health = {{ enabled = true, failure_threshold = 5, cooldown_ms = 5000 }}
[providers.relay_chat.models.chat-m]
wire_name = "chat-m"
capabilities = ["text", "tools", "reasoning"]
[providers.direct_resp]
type = "responses"
base_url = "{provider_base_url}"
default_model = "resp-m"
compatibility_profile = "responses:xingchiapi-agent-message"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_RELAY_TO_DIRECT_KEY" }}] }}
health = {{ enabled = true, failure_threshold = 5, cooldown_ms = 5000 }}
[providers.direct_resp.models.resp-m]
wire_name = "resp-m"
capabilities = ["text", "tools", "reasoning"]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [
    {{ kind = "provider_model", provider = "relay_chat", model = "chat-m", key = "key", priority = 2 }},
    {{ kind = "provider_model", provider = "direct_resp", model = "resp-m", key = "key", priority = 1 }}
]
"#,
        port_a = free_port(),
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();

    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let response = client
        .post(&endpoint)
        .json(&json!({
            "model": "client-test",
            "instructions": "Keep exact native Responses payload",
            "input": [
                {"role": "user", "content": "Inspect file"},
                {"type": "agent_message", "content": [{"type": "input_text", "text": "visible agent text"}]},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Calling custom tool"}]},
                {"type": "custom_tool_call", "call_id": "call_c1", "name": "apply_patch", "input": "*** Begin Patch ***"},
                {"type": "custom_tool_call_output", "call_id": "call_c1", "output": "applied"}
            ],
            "tools": [
                {"type": "custom", "name": "apply_patch", "description": "Apply patch"},
                {"type": "function", "name": "exec_command", "parameters": {"type": "object"}}
            ],
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["status"], "completed");
    assert_eq!(relay_hit.load(Ordering::SeqCst), 1);

    let direct_captured = direct_bodies.lock().await;
    assert_eq!(direct_captured.len(), 1);
    let sent = &direct_captured[0];
    assert!(
        sent.get("messages").is_none(),
        "Direct handoff must not carry Chat messages: {sent}"
    );
    assert_eq!(sent["instructions"], "Keep exact native Responses payload");
    assert_eq!(sent["tools"][0]["type"], "custom");
    assert_eq!(sent["input"][1]["type"], "agent_message");
    assert_eq!(sent["input"][2]["role"], "assistant");
    assert_eq!(
        sent["input"][2]["content"][0]["text"],
        "Calling custom tool"
    );
    assert_eq!(sent["input"][3]["type"], "custom_tool_call");
    assert_eq!(sent["input"][4]["type"], "custom_tool_call_output");

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_RELAY_TO_DIRECT_KEY");
}

#[tokio::test]
async fn responses_exclude_at_estimated_turns_95_filters_agent_message_and_hosted_calls_across_relay_and_direct(
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    std::env::set_var("V3_TURN_LIMIT_95_KEY", "secret-key");
    let xingchi_hits = Arc::new(AtomicUsize::new(0));
    let relay_hits = Arc::new(AtomicUsize::new(0));
    let fallback_hits = Arc::new(AtomicUsize::new(0));

    let xingchi_hits_route = Arc::clone(&xingchi_hits);
    let relay_hits_route = Arc::clone(&relay_hits);
    let fallback_hits_route = Arc::clone(&fallback_hits);
    let app = Router::new()
        .route(
            "/xingchi/v1/responses",
            post(move || {
                let hits = Arc::clone(&xingchi_hits_route);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    axum::Json(json!({
                        "id": "resp_xingchi_ok",
                        "object": "response",
                        "status": "completed",
                        "output": [
                            {"id": "rs_x", "type": "reasoning", "summary": [{"type": "summary_text", "text": "ok"}]},
                            {"id": "msg_x", "type": "message", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "xingchi ok"}]}
                        ]
                    }))
                }
            }),
        )
        .route(
            "/relay/v1/chat/completions",
            post(move || {
                let hits = Arc::clone(&relay_hits_route);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        axum::Json(json!({"error":{"type":"rate_limit_error","message":"busy"}})),
                    )
                }
            }),
        )
        .route(
            "/fallback/v1/responses",
            post(move || {
                let hits = Arc::clone(&fallback_hits_route);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    axum::Json(json!({
                        "id": "resp_fallback_ok",
                        "object": "response",
                        "status": "completed",
                        "output": [
                            {"id": "rs_f", "type": "reasoning", "summary": [{"type": "summary_text", "text": "ok"}]},
                            {"id": "msg_f", "type": "message", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "fallback ok"}]}
                        ]
                    }))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses"]
[servers.a.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "direct_only"
endpoints = ["responses"]
[servers.b.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]
[providers.xingchi_limited]
type = "responses"
base_url = "{base_url}/xingchi/v1"
default_model = "gpt-6.1-sol"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_TURN_LIMIT_95_KEY" }}] }}
[providers.xingchi_limited.models."gpt-6.1-sol"]
wire_name = "gpt-6.1-sol"
exclude_at_estimated_turns = 95
capabilities = ["text", "tools", "reasoning"]
[providers.relay_fail]
type = "openai_chat"
base_url = "{base_url}/relay/v1"
default_model = "chat-m"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_TURN_LIMIT_95_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 5, cooldown_ms = 5000 }}
[providers.relay_fail.models.chat-m]
wire_name = "chat-m"
capabilities = ["text", "tools", "reasoning"]
[providers.fallback_resp]
type = "responses"
base_url = "{base_url}/fallback/v1"
default_model = "resp-ok"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_TURN_LIMIT_95_KEY" }}] }}
[providers.fallback_resp.models.resp-ok]
wire_name = "resp-ok"
capabilities = ["text", "tools", "reasoning"]
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [
    {{ kind = "provider_model", provider = "relay_fail", model = "chat-m", key = "key", priority = 3 }},
    {{ kind = "provider_model", provider = "xingchi_limited", model = "gpt-6.1-sol", key = "key", priority = 2 }},
    {{ kind = "provider_model", provider = "fallback_resp", model = "resp-ok", key = "key", priority = 1 }}
]
[route_groups.direct_only.pools.default]
selection = {{ strategy = "priority" }}
targets = [
    {{ kind = "provider_model", provider = "xingchi_limited", model = "gpt-6.1-sol", key = "key", priority = 2 }},
    {{ kind = "provider_model", provider = "fallback_resp", model = "resp-ok", key = "key", priority = 1 }}
]
"#,
        port_a = free_port(),
        port_b = free_port(),
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let direct_endpoint = format!("http://{}/v1/responses", handle.listeners[1].addr);

    let mut under_limit = Vec::new();
    for idx in 0..47 {
        under_limit.push(json!({"role": "user", "content": format!("u {idx}")}));
        under_limit.push(json!({"role": "assistant", "content": format!("a {idx}")}));
    }
    under_limit.push(json!({"role": "user", "content": "current 94"}));
    let res_94 = client
        .post(&endpoint)
        .json(&json!({"model": "client-test", "input": under_limit, "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res_94.status(), StatusCode::OK);
    let body_94: Value = res_94.json().await.unwrap();
    assert_eq!(body_94["id"], "resp_xingchi_ok");
    assert_eq!(xingchi_hits.load(Ordering::SeqCst), 1);

    let mut relay_at_limit = Vec::new();
    for idx in 0..40 {
        relay_at_limit.push(json!({"role": "user", "content": format!("u {idx}")}));
        relay_at_limit.push(json!({"role": "assistant", "content": format!("a {idx}")}));
    }
    for idx in 0..5 {
        relay_at_limit.push(json!({"type": "agent_message", "content": [{"type": "input_text", "text": format!("agent {idx}")}]}));
        relay_at_limit.push(json!({"type": "function_call", "call_id": format!("fc_{idx}"), "name": "exec_command", "arguments": "{}"}));
        relay_at_limit.push(
            json!({"type": "function_call_output", "call_id": format!("fc_{idx}"), "output": "ok"}),
        );
        relay_at_limit.push(json!({"type": "custom_tool_call", "call_id": format!("cc_{idx}"), "name": "apply_patch", "input": "***"}));
        relay_at_limit.push(json!({"type": "custom_tool_call_output", "call_id": format!("cc_{idx}"), "output": "ok"}));
    }
    relay_at_limit.push(json!({"role": "user", "content": "current 95"}));
    let res_relay_95 = client
        .post(&endpoint)
        .json(&json!({"model": "client-test", "input": relay_at_limit, "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res_relay_95.status(), StatusCode::OK);
    let body_relay_95: Value = res_relay_95.json().await.unwrap();
    assert_eq!(body_relay_95["id"], "resp_fallback_ok");

    let mut direct_at_limit = Vec::new();
    for idx in 0..40 {
        direct_at_limit.push(json!({"role": "user", "content": format!("u {idx}")}));
        direct_at_limit.push(json!({"role": "assistant", "content": format!("a {idx}")}));
    }
    for idx in 0..5 {
        direct_at_limit.push(json!({"type": "agent_message", "content": [{"type": "output_text", "text": format!("agent {idx}")}]}));
        direct_at_limit.push(
            json!({"type": "web_search_call", "id": format!("ws_{idx}"), "status": "completed"}),
        );
        direct_at_limit.push(json!({"type": "local_shell_call", "call_id": format!("sh_{idx}")}));
    }
    direct_at_limit.push(json!({"role": "user", "content": "current 95 direct"}));
    let res_direct_95 = client
        .post(&direct_endpoint)
        .json(&json!({"model": "client-test", "input": direct_at_limit, "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res_direct_95.status(), StatusCode::OK);
    let body_direct_95: Value = res_direct_95.json().await.unwrap();
    assert_eq!(body_direct_95["id"], "resp_fallback_ok");

    assert_eq!(
        xingchi_hits.load(Ordering::SeqCst),
        1,
        "95-turn requests (including agent_message and hosted tool calls) must never reach xingchi_limited"
    );
    assert_eq!(relay_hits.load(Ordering::SeqCst), 2);
    assert_eq!(fallback_hits.load(Ordering::SeqCst), 2);

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_TURN_LIMIT_95_KEY");
}

#[tokio::test]
async fn responses_and_chat_clamp_client_output_cap_to_declared_max_tokens() {
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_OUTPUT_CAP_CLAMP_KEY", "secret-output-cap");

    let recorded_bodies = Arc::new(tokio::sync::Mutex::new(Vec::<Value>::new()));
    let app = Router::new().route(
        "/chat/completions",
        post({
            let recorded_bodies = Arc::clone(&recorded_bodies);
            move |axum::Json(body): axum::Json<Value>| {
                let recorded_bodies = Arc::clone(&recorded_bodies);
                async move {
                    recorded_bodies.lock().await.push(body);
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "id": "chatcmpl_cap_test",
                            "object": "chat.completion",
                            "created": 1700000000,
                            "model": "wire-cap-model",
                            "choices": [{
                                "index": 0,
                                "message": {"role": "assistant", "content": "OK"},
                                "finish_reason": "stop"
                            }],
                            "usage": {"prompt_tokens": 4, "completion_tokens": 1, "total_tokens": 5}
                        })),
                    )
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let port_a = free_port();
    let port_b = free_port();
    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses", "openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{HUB_V1_TEST_SERVER_EXECUTION}
[providers.cap_chat]
type = "openai_chat"
base_url = "{provider_url}"
default_model = "cap-model"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_OUTPUT_CAP_CLAMP_KEY" }}] }}
[providers.cap_chat.models.cap-model]
wire_name = "wire-cap-model"
capabilities = ["text"]
supports_streaming = true
max_tokens = 32768
max_context_tokens = 128000
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "cap_chat", model = "cap-model", key = "key", priority = 1 }}]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let responses_url = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let chat_url = format!("http://{}/v1/chat/completions", handle.listeners[0].addr);
    let client = reqwest::Client::new();

    // 1. Relay /v1/responses with max_output_tokens=128000 -> clamped to 32768
    let res1 = client
        .post(&responses_url)
        .json(&json!({
            "model": "cap-model",
            "input": "Reply OK",
            "max_output_tokens": 128000,
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res1.status(),
        StatusCode::OK,
        "{}",
        res1.text().await.unwrap()
    );

    // 2. Relay /v1/responses with max_output_tokens=64 -> preserved as 64
    let res2 = client
        .post(&responses_url)
        .json(&json!({
            "model": "cap-model",
            "input": "Reply OK",
            "max_output_tokens": 64,
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res2.status(),
        StatusCode::OK,
        "{}",
        res2.text().await.unwrap()
    );

    // 3. Direct /v1/chat/completions with max_tokens=128000 -> clamped to 32768
    let res3 = client
        .post(&chat_url)
        .json(&json!({
            "model": "cap-model",
            "messages": [{"role": "user", "content": "Reply OK"}],
            "max_tokens": 128000,
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res3.status(),
        StatusCode::OK,
        "{}",
        res3.text().await.unwrap()
    );

    let bodies = recorded_bodies.lock().await;
    assert_eq!(bodies.len(), 3);

    let wire_cap = |body: &Value| -> Option<u64> {
        body.get("max_completion_tokens")
            .or_else(|| body.get("max_tokens"))
            .or_else(|| body.get("max_output_tokens"))
            .and_then(Value::as_u64)
    };
    assert_eq!(
        wire_cap(&bodies[0]),
        Some(32_768),
        "req1 body: {}",
        bodies[0]
    );
    for k in ["max_completion_tokens", "max_tokens", "max_output_tokens"] {
        assert_ne!(
            bodies[0].get(k).and_then(Value::as_u64),
            Some(128_000),
            "req1 leaked 128000 in {k}: {}",
            bodies[0]
        );
    }
    assert_eq!(wire_cap(&bodies[1]), Some(64), "req2 body: {}", bodies[1]);
    assert_eq!(
        bodies[2].get("max_tokens").and_then(Value::as_u64),
        Some(32_768),
        "req3 body: {}",
        bodies[2]
    );

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_OUTPUT_CAP_CLAMP_KEY");
}

#[tokio::test]
async fn responses_relay_and_chat_direct_deliver_reasoning_only_length_truncation_without_502() {
    let _test_guard = TEST_LOCK.lock().await;
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    std::env::set_var("V3_LENGTH_TERM_KEY", "secret-length-term");

    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = Router::new().route(
        "/chat/completions",
        post({
            let hits = Arc::clone(&hits);
            move || {
                let hits = Arc::clone(&hits);
                async move {
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let sse = concat!(
                        "data: {\"id\":\"chatcmpl_len\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"wire-len-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
                        "data: {\"id\":\"chatcmpl_len\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"wire-len-model\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking loop...\"},\"finish_reason\":null}]}\n\n",
                        "data: {\"id\":\"chatcmpl_len\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"wire-len-model\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
                        "data: {\"id\":\"chatcmpl_len\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"wire-len-model\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":32768,\"total_tokens\":32778}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        sse,
                    )
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_url = format!("http://{}", listener.local_addr().unwrap());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let port_a = free_port();
    let port_b = free_port();
    let source = format!(
        r#"
version = 3
{HUB_V1_TEST_DECLARATION}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses", "openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses"]
{HUB_V1_TEST_SERVER_EXECUTION}
[providers.len_chat]
type = "openai_chat"
base_url = "{provider_url}"
default_model = "len-model"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_LENGTH_TERM_KEY" }}] }}
[providers.len_chat.models.len-model]
wire_name = "wire-len-model"
capabilities = ["text", "reasoning"]
supports_streaming = true
max_tokens = 32768
max_context_tokens = 128000
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "len_chat", model = "len-model", key = "key", priority = 1 }}]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let responses_url = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let chat_url = format!("http://{}/v1/chat/completions", handle.listeners[0].addr);
    let client = reqwest::Client::new();

    // 1. Relay /v1/responses SSE: reasoning-only finish_reason=length must return 200 response.incomplete (max_output_tokens)
    let res1 = client
        .post(&responses_url)
        .json(&json!({
            "model": "len-model",
            "input": "Think forever",
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res1.status(), StatusCode::OK);
    let body1 = res1.text().await.unwrap();
    assert!(
        body1.contains("event: response.incomplete"),
        "expected response.incomplete terminal, got: {body1}"
    );
    assert!(
        body1.contains("\"status\":\"incomplete\""),
        "expected status=incomplete, got: {body1}"
    );
    assert!(
        body1.contains("\"reason\":\"max_output_tokens\""),
        "expected reason=max_output_tokens, got: {body1}"
    );
    assert!(
        body1.contains("thinking loop..."),
        "expected reasoning text preserved, got: {body1}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "must not retry length truncation"
    );

    // 2. Direct /v1/chat/completions SSE: reasoning-only finish_reason=length must return 200 with finish_reason=length
    let res2 = client
        .post(&chat_url)
        .json(&json!({
            "model": "len-model",
            "messages": [{"role": "user", "content": "Think forever"}],
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    let body2 = res2.text().await.unwrap();
    assert!(
        body2.contains("\"finish_reason\":\"length\""),
        "expected finish_reason=length, got: {body2}"
    );
    assert!(
        body2.contains("thinking loop..."),
        "expected reasoning text preserved, got: {body2}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "must hit upstream exactly once per request"
    );

    handle.shutdown().await;
    let _ = shutdown_tx.send(());
    std::env::remove_var("V3_LENGTH_TERM_KEY");
}
