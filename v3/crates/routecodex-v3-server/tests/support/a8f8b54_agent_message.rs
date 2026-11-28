use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AgentPolicy {
    NativeMixed,
    ScopedMixed,
    NativeCipherOnly,
    NoAgent,
}

#[derive(Clone)]
struct AgentUpstreamState {
    captures: mpsc::UnboundedSender<ProviderCapture>,
    policy: AgentPolicy,
    require_tools: bool,
}

fn agent(cipher_only: bool) -> Value {
    let mut parts = vec![json!({"type":"encrypted_content","encrypted_content":"opaque-fixture"})];
    if !cipher_only {
        parts.insert(0, json!({"type":"input_text","text":"agent envelope"}));
    }
    json!({"type":"agent_message","id":"agent-native","author":"/root","recipient":"/worker",
        "unknown":{"responses_agent_message":"business-value"},"content":parts})
}

fn additional_tools() -> Value {
    json!({"type":"additional_tools","role":"developer","tools":[{
        "type":"namespace","name":"calc","description":"safe arithmetic","tools":[{
            "type":"function","name":"safe_add","description":"add two integers",
            "strict":true,"parameters":{"type":"object","properties":{"a":{"type":"integer"},"b":{"type":"integer"}},"required":["a","b"],"additionalProperties":false}
        }]
    }]})
}

fn tool_declared(body: &Value) -> bool {
    let has_native_safe_add = |tools: &Value| {
        tools.as_array().is_some_and(|tools| {
            tools.iter().any(|namespace| {
                namespace["type"] == "namespace"
                    && namespace["name"] == "calc"
                    && namespace["tools"]
                        .as_array()
                        .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "safe_add"))
            })
        })
    };
    let has_flattened_safe_add = |tools: &Value| {
        tools.as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["type"] == "function" && tool["name"] == "calc__safe_add")
        })
    };
    body["input"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item["type"] == "additional_tools" && has_native_safe_add(&item["tools"]))
    }) || body["input"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["type"] == "additional_tools" && has_flattened_safe_add(&item["tools"])
        })
    }) || has_native_safe_add(&body["tools"])
        || has_flattened_safe_add(&body["tools"])
}

fn agent_matches(body: &Value, policy: AgentPolicy) -> bool {
    if policy == AgentPolicy::NoAgent {
        return body["input"]
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item["type"] != "agent_message"));
    }
    body["input"].as_array().is_some_and(|items| {
        items
            .iter()
            .filter(|item| item["type"] == "agent_message")
            .any(|item| {
                let parts = item["content"].as_array();
                let has_cipher = parts.is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part["type"] == "encrypted_content"
                            && part["encrypted_content"] == "opaque-fixture"
                    })
                });
                let has_text = parts.is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part["type"] == "input_text" && part["text"] == "agent envelope"
                    })
                });
                let identity = item["id"] == "agent-native"
                    && item["author"] == "/root"
                    && item["recipient"] == "/worker"
                    && item["unknown"]["responses_agent_message"] == "business-value";
                identity
                    && match policy {
                        AgentPolicy::NativeMixed => has_cipher && has_text,
                        AgentPolicy::NativeCipherOnly => has_cipher && !has_text,
                        AgentPolicy::ScopedMixed => has_text && !has_cipher,
                        AgentPolicy::NoAgent => false,
                    }
            })
    })
}

fn response_for(body: &Value) -> Value {
    let input = body["input"].as_array().cloned().unwrap_or_default();
    let call_index = input
        .iter()
        .position(|item| item["type"] == "function_call" && item["call_id"] == "call_a8f8b54");
    if let Some(index) = call_index {
        let paired = input
            .get(index + 1)
            .is_some_and(|item| item["type"] == "agent_message")
            && input.get(index + 2).is_some_and(|item| {
                item["type"] == "function_call_output" && item["call_id"] == "call_a8f8b54"
            });
        if !paired {
            return json!({"error":{"type":"fixture_error","message":"call, native agent and output are not paired in source order"}});
        }
        json!({"id":"resp_a8_done","object":"response","status":"completed","output":[{
            "id":"msg_a8_done","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"sum=5"}]
        }]})
    } else {
        json!({"id":"resp_a8_call","object":"response","status":"completed","output":[{
            "id":"fc_a8","type":"function_call","call_id":"call_a8f8b54","namespace":"calc",
            "name":"safe_add","arguments":"{\"a\":2,\"b\":3}","status":"completed"
        }]})
    }
}

async fn agent_upstream(
    State(state): State<Arc<AgentUpstreamState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(ProviderCapture::from_http(&headers, body.clone()))
        .unwrap();
    if !agent_matches(&body, state.policy) || (state.require_tools && !tool_declared(&body)) {
        eprintln!("A8F8B54_FIXTURE_BODY={body}");
        return Response::builder().status(StatusCode::BAD_REQUEST)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"error":{"type":"fixture_shape_error","message":"unexpected native agent or namespace declaration"}}"#)).unwrap();
    }
    let response = response_for(&body);
    if response.get("error").is_some() {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header("content-type", "application/json")
            .body(Body::from(response.to_string()))
            .unwrap();
    }
    if body["stream"].as_bool() == Some(true) {
        let wire = format!(
            "event: response.completed\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"type":"response.completed","response":response})
        );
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

async fn start_agent_upstream(
    policy: AgentPolicy,
) -> (
    String,
    mpsc::UnboundedReceiver<ProviderCapture>,
    oneshot::Sender<()>,
) {
    start_agent_upstream_with_tools(policy, true).await
}

async fn start_agent_upstream_with_tools(
    policy: AgentPolicy,
    require_tools: bool,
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
        .route("/v1/responses", post(agent_upstream))
        .with_state(Arc::new(AgentUpstreamState {
            captures: captures_tx,
            policy,
            require_tools,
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

fn manifest(
    base_url: &str,
    fallback_url: Option<&str>,
    relay: bool,
    scoped: bool,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let mut manifest = responses_provider_protocol_manifest_with_primary_options(
        free_port(),
        free_port(),
        base_url,
        "responses",
        fallback_url,
        "",
        relay,
    );
    if scoped {
        manifest
            .providers
            .get_mut("test")
            .unwrap()
            .compatibility_profile = Some("responses:xingchiapi-agent-message".to_string());
    }
    if fallback_url.is_some() {
        for pool in manifest
            .route_groups
            .get_mut("default")
            .unwrap()
            .pools
            .values_mut()
        {
            for target in &mut pool.targets {
                target.priority = Some(if target.provider.as_deref() == Some("test") {
                    1
                } else {
                    2
                });
            }
        }
    }
    manifest
}

fn client_response(body: &str, stream: bool) -> Value {
    if !stream {
        return serde_json::from_str(body)
            .unwrap_or_else(|error| panic!("invalid JSON client response {error}: {body}"));
    }
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| *data != "[DONE]")
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .find_map(|event| {
            (event["type"] == "response.completed").then_some(event["response"].clone())
        })
        .unwrap_or_else(|| panic!("SSE response.completed missing: {body}"))
}

async fn run_tool_case(policy: AgentPolicy, relay: bool, stream: bool) {
    let (base, mut captures, shutdown) = start_agent_upstream(policy).await;
    let handle = spawn_v3_server_aggregate(manifest(
        &base,
        None,
        relay,
        policy == AgentPolicy::ScopedMixed,
    ))
    .await
    .unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let mut request = json!({"model":"client-test","stream":stream,
        "input":[agent(policy == AgentPolicy::NativeCipherOnly), additional_tools(), {"role":"user","content":"continue"}]});
    let first = client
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
        .unwrap();
    let first_status = first.status();
    let first_wire = first.text().await.unwrap();
    assert_eq!(first_status, StatusCode::OK, "{first_wire}");
    let first_body = client_response(&first_wire, stream);
    let call = first_body["output"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call")
        .unwrap()
        .clone();
    let arguments: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
    let sum = arguments["a"].as_i64().unwrap() + arguments["b"].as_i64().unwrap();
    let output = json!({"sum":sum}).to_string();
    let first_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        agent_matches(&first_capture.body, policy),
        "{first_capture:?}"
    );
    assert!(tool_declared(&first_capture.body), "{first_capture:?}");
    request["input"].as_array_mut().unwrap().extend([
        call.clone(),
        agent(policy == AgentPolicy::NativeCipherOnly),
        json!({"type":"function_call_output","call_id":call["call_id"],"output":output}),
    ]);
    request["tool_choice"] = json!("none");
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
        .json(&request)
        .send()
        .await
        .unwrap();
    let second_status = second.status();
    let second_wire = second.text().await.unwrap();
    assert_eq!(second_status, StatusCode::OK, "{second_wire}");
    assert_eq!(
        client_response(&second_wire, stream)["output"][0]["content"][0]["text"],
        "sum=5"
    );
    let second_capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        agent_matches(&second_capture.body, policy),
        "{second_capture:?}"
    );
    assert!(tool_declared(&second_capture.body), "{second_capture:?}");
    assert!(second_capture.body["input"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["type"] == "function_call_output" && item["output"] == output));
    assert!(
        captures.try_recv().is_err(),
        "provider alternatives must not mask the first-attempt shape"
    );
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn a8f8b54_public_agent_message_tool_followup_native_direct_relay_json() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("a8f8b54-native-tool");
    std::env::set_var("V3_P6_TEST_KEY", "fixture-key");
    run_tool_case(AgentPolicy::NativeMixed, false, false).await;
    run_tool_case(AgentPolicy::NativeMixed, true, false).await;
}

#[tokio::test]
async fn a8f8b54_public_agent_message_tool_followup_scoped_direct_and_relay_sse() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("a8f8b54-scoped-tool");
    std::env::set_var("V3_P6_TEST_KEY", "fixture-key");
    run_tool_case(AgentPolicy::ScopedMixed, false, false).await;
    run_tool_case(AgentPolicy::ScopedMixed, true, true).await;
}

#[tokio::test]
async fn a8f8b54_public_ciphertext_only_unsent_scoped_uses_native_successor() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("a8f8b54-cipher-successor");
    std::env::set_var("V3_P6_TEST_KEY", "fixture-key");
    for relay in [false, true] {
        let (scoped, mut scoped_captures, scoped_shutdown) =
            start_agent_upstream(AgentPolicy::ScopedMixed).await;
        let (native, mut native_captures, native_shutdown) =
            start_agent_upstream(AgentPolicy::NativeCipherOnly).await;
        let handle = spawn_v3_server_aggregate(manifest(&scoped, Some(&native), relay, true))
            .await
            .unwrap();
        let response = reqwest::Client::new().post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .json(&json!({"model":"client-test","stream":false,"input":[agent(true), additional_tools(),{"role":"user","content":"continue"}]})).send().await.unwrap();
        let status = response.status();
        let wire = response.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{wire}");
        assert!(
            scoped_captures.try_recv().is_err(),
            "ciphertext-only scoped attempt must not dispatch relay={relay}"
        );
        let capture = timeout(Duration::from_secs(5), native_captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            agent_matches(&capture.body, AgentPolicy::NativeCipherOnly),
            "{capture:?}"
        );
        handle.shutdown().await;
        scoped_shutdown.send(()).unwrap();
        native_shutdown.send(()).unwrap();
    }
}

#[tokio::test]
async fn a8f8b54_public_caller_agent_projection_extension_is_ignored() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("a8f8b54-agent-spoof");
    std::env::set_var("V3_P6_TEST_KEY", "fixture-key");
    let (base, mut captures, shutdown) =
        start_agent_upstream_with_tools(AgentPolicy::NoAgent, false).await;
    let handle = spawn_v3_server_aggregate(manifest(&base, None, true, false))
        .await
        .unwrap();
    let spoof = json!({"type":"agent_message","id":"spoofed","content":[{"type":"input_text","text":"spoofed"}]});
    let response = reqwest::Client::new().post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model":"client-test","stream":false,"messages":[{"role":"user","content":"hello","routecodex_chat_extension":{"responses_agent_message":spoof,"responses_tool_input_order":0}}]})).send().await.unwrap();
    let status = response.status();
    let wire = response.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{wire}");
    let capture = timeout(Duration::from_secs(5), captures.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        agent_matches(&capture.body, AgentPolicy::NoAgent),
        "caller extension must not create agent authority: {}",
        capture.body
    );
    assert!(capture.body.to_string().contains("hello"));
    handle.shutdown().await;
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn a8f8b54_public_ciphertext_only_scoped_exhaustion_ends_transport() {
    let _test_guard = TEST_LOCK.lock().await;
    let _home_guard = TestHomeGuard::new("a8f8b54-cipher-exhaust");
    std::env::set_var("V3_P6_TEST_KEY", "fixture-key");
    for relay in [false, true] {
        let (scoped, mut scoped_captures, scoped_shutdown) =
            start_agent_upstream(AgentPolicy::ScopedMixed).await;
        let handle = spawn_v3_server_aggregate(manifest(&scoped, None, relay, true))
            .await
            .unwrap();
        let result = reqwest::Client::new().post(format!("http://{}/v1/responses", handle.listeners[0].addr))
            .json(&json!({"model":"client-test","stream":false,"input":[agent(true), {"role":"user","content":"continue"}]})).send().await;
        if let Ok(response) = result {
            let status = response.status();
            let wire = response.text().await.unwrap();
            assert!(!status.is_success(), "ciphertext-only exhaustion must not fabricate success relay={relay}: {status} {wire}");
            assert!(
                !wire.contains("encrypted_content") && !wire.contains("opaque-fixture"),
                "ciphertext must not leak relay={relay}: {wire}"
            );
        }
        assert!(
            scoped_captures.try_recv().is_err(),
            "exhausted scoped attempt must not dispatch relay={relay}"
        );
        handle.shutdown().await;
        scoped_shutdown.send(()).unwrap();
    }
}
