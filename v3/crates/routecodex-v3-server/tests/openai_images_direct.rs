use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

struct TestHomeGuard {
    previous: Option<OsString>,
    path: PathBuf,
}

impl TestHomeGuard {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "routecodex-v3-images-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", &path);
        Self { previous, path }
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

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01";

fn test_manifest(
    image_base_url: &str,
    text_base_url: &str,
    shared_port: u16,
    disabled_port: u16,
    token_file: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let source = format!(
        r#"
version = 3
[pipelines.hub_v1]
skeleton = "hub_v1"
entry_protocols = ["responses", "anthropic", "gemini", "openai_chat", "openai_images"]
hook_set_id = "hub_v1.default"
entry_protocol_bindings = [
  {{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" }},
  {{ entry_protocol = "anthropic", endpoint_patterns = ["/v1/messages"], execution_mode = "relay", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Anthropic endpoint must not fall through to pending runtime.", runtime_owner_symbol = "execute_v3_anthropic_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs" }},
  {{ entry_protocol = "openai_chat", endpoint_patterns = ["/v1/chat/completions"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Chat endpoint must not fall through to pending runtime.", runtime_owner_symbol = "execute_v3_openai_chat_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" }},
  {{ entry_protocol = "gemini", endpoint_patterns = ["/v1beta/models/:model/generateContent"], execution_mode = "relay", protocol_profile_owner = "v3.gemini_relay_runtime_integration", implemented = true, forbidden_reentry_behavior = "Gemini endpoint must not fall through to pending runtime.", runtime_owner_symbol = "execute_v3_gemini_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs" }},
  {{ entry_protocol = "openai_images", endpoint_patterns = ["/v1/images/generations", "/v1/images/edits"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Images endpoint must enter its Direct runtime owner.", runtime_owner_symbol = "execute_v3_openai_images_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" }},
]
resources = {{ metadata_center = {{ kind = "control", scope = "request" }}, error_chain = {{ kind = "error", scope = "request" }}, debug_artifact = {{ kind = "debug", scope = "debug" }}, snapshot_buffer = {{ kind = "snapshot", scope = "debug" }}, provider_health = {{ kind = "provider_health", scope = "provider" }} }}
hooks = [
  {{ hook_id = "hub_v1.V3HubReqInbound01ClientRaw.entry.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "entry", requirement = "required", priority = 0, order = 0, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqInbound01ClientRaw.exit.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "exit", requirement = "required", priority = 0, order = 1, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqInbound02Normalized.entry.not_implemented", node = "V3HubReqInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 2, allowed_resources = ["metadata_center"], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqInbound02Normalized.exit.not_implemented", node = "V3HubReqInbound02Normalized", phase = "exit", requirement = "optional", enabled = false, priority = 0, order = 3, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqChatProcess04Governed.entry.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "entry", requirement = "required", priority = 0, order = 4, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqChatProcess04Governed.exit.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "exit", requirement = "required", priority = 0, order = 5, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqExecution05Planned.entry.not_implemented", node = "V3HubReqExecution05Planned", phase = "entry", requirement = "required", priority = 0, order = 6, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqExecution05Planned.exit.not_implemented", node = "V3HubReqExecution05Planned", phase = "exit", requirement = "required", priority = 0, order = 7, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqTarget06Resolved.entry.not_implemented", node = "V3HubReqTarget06Resolved", phase = "entry", requirement = "required", priority = 0, order = 8, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqTarget06Resolved.exit.not_implemented", node = "V3HubReqTarget06Resolved", phase = "exit", requirement = "required", priority = 0, order = 9, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.entry.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "entry", requirement = "required", priority = 0, order = 10, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.exit.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "exit", requirement = "required", priority = 0, order = 11, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.entry.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 12, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.exit.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 13, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.entry.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "entry", requirement = "required", priority = 0, order = 14, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.exit.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "exit", requirement = "required", priority = 0, order = 15, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.entry.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "entry", requirement = "required", priority = 0, order = 16, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.exit.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "exit", requirement = "required", priority = 0, order = 17, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ProviderRespInbound01Raw.entry.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "entry", requirement = "required", priority = 0, order = 18, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ProviderRespInbound01Raw.exit.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "exit", requirement = "required", priority = 0, order = 19, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.entry.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 20, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.exit.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 21, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubRespInbound02Normalized.entry.not_implemented", node = "V3HubRespInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 22, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubRespInbound02Normalized.exit.not_implemented", node = "V3HubRespInbound02Normalized", phase = "exit", requirement = "required", priority = 0, order = 23, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubRespChatProcess03Governed.entry.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "entry", requirement = "required", priority = 0, order = 24, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubRespChatProcess03Governed.exit.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "exit", requirement = "required", priority = 0, order = 25, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.entry.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "entry", requirement = "required", priority = 0, order = 26, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.exit.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "exit", requirement = "required", priority = 0, order = 27, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.entry.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "entry", requirement = "required", priority = 0, order = 28, allowed_resources = [], forbidden_resources = [] }},
  {{ hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "exit", requirement = "required", priority = 0, order = 29, allowed_resources = [], forbidden_resources = [] }}
]

[servers.shared]
bind = "127.0.0.1"
port = {shared_port}
routing_group = "shared"
endpoints = ["responses", "openai_images"]
[servers.shared.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json"]

[servers.disabled]
bind = "127.0.0.1"
port = {disabled_port}
routing_group = "shared"
endpoints = ["responses"]
[servers.disabled.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json"]

[providers.text_llm]
type = "responses"
base_url = "{text_base_url}"
default_model = "text-model"
auth = {{ type = "api_key", entries = [{{ alias = "key1", api_key = "text-secret" }}] }}
[providers.text_llm.models.text-model]
capabilities = ["text"]

[providers.local_image]
type = "openai_images"
base_url = "{image_base_url}"
local = true
default_model = "ideogram-4.6-dev-mlx-8bit"
request_timeout_ms = 60000
auth = {{ type = "api_key", entries = [{{ alias = "key1", token_file = "{token_file}" }}] }}
[providers.local_image.concurrency]
max_in_flight = 1
acquire_timeout_ms = 30000
stale_lease_ms = 60000
wait_until_slot = true
backoff_ladder_ms = [100, 200]
[providers.local_image.models."ideogram-4.6-dev-mlx-8bit"]
aliases = ["ideogram-4.6", "ideogram"]
capabilities = ["image_generation", "image_edit"]
supports_streaming = false

[route_groups.shared.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "text_llm", model = "text-model", priority = 1 }}]

[route_groups.shared.pools.image]
selection = {{ strategy = "priority" }}
match = {{ precedence = 0, entry_protocol = "openai_images", required_capabilities = ["image"] }}
targets = [{{ kind = "provider_model", provider = "local_image", model = "ideogram-4.6-dev-mlx-8bit", priority = 1 }}]
"#
    );
    let authoring = routecodex_v3_config::parse_v3_config_02_authoring(&source).unwrap();
    routecodex_v3_config::compile_v3_config_05_manifest(authoring).unwrap()
}

#[tokio::test]
async fn openai_images_direct_supports_generations_img2img_edits_isolation_and_fifo_queue() {
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let _home = TestHomeGuard::new("direct-blackbox");
    let token_path = _home.path.join("api_key");
    fs::write(&token_path, "local-img-secret\n").unwrap();

    let gen_calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let edit_calls = Arc::new(Mutex::new(Vec::<(String, String, Vec<u8>)>::new()));
    let text_calls = Arc::new(AtomicUsize::new(0));
    let active_img = Arc::new(AtomicUsize::new(0));
    let max_seen_img = Arc::new(AtomicUsize::new(0));
    let force_400 = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let img_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let img_addr = img_listener.local_addr().unwrap();
    let gen_calls_c = Arc::clone(&gen_calls);
    let edit_calls_c = Arc::clone(&edit_calls);
    let active_c = Arc::clone(&active_img);
    let max_c = Arc::clone(&max_seen_img);
    let force_400_c = Arc::clone(&force_400);
    let img_app = Router::new()
        .route(
            "/v1/images/generations",
            post(move |headers: HeaderMap, raw: Bytes| {
                let gen_calls_c = Arc::clone(&gen_calls_c);
                let active_c = Arc::clone(&active_c);
                let max_c = Arc::clone(&max_c);
                let force_400_c = Arc::clone(&force_400_c);
                async move {
                    let cur = active_c.fetch_add(1, Ordering::SeqCst) + 1;
                    max_c.fetch_max(cur, Ordering::SeqCst);
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let body: Value = serde_json::from_slice(&raw).unwrap();
                    let slow = body
                        .get("prompt")
                        .and_then(Value::as_str)
                        .is_some_and(|p| p.starts_with("slow:"));
                    if slow {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                    gen_calls_c.lock().unwrap().push((auth, body.clone()));
                    active_c.fetch_sub(1, Ordering::SeqCst);
                    if force_400_c.load(Ordering::SeqCst) {
                        return (
                            StatusCode::BAD_REQUEST,
                            [("content-type", "application/json")],
                            axum::Json(json!({"detail": "bad size"})),
                        );
                    }
                    (
                        StatusCode::OK,
                        [("content-type", "application/json")],
                        axum::Json(json!({
                            "created": 1234,
                            "data": [{"b64_json": "aW1hZ2U=", "url": "/files/test.png", "prompt_echo": body["prompt"]}]
                        })),
                    )
                }
            }),
        )
        .route(
            "/v1/images/edits",
            post(move |headers: HeaderMap, raw: Bytes| {
                let edit_calls_c = Arc::clone(&edit_calls_c);
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let ct = headers
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    edit_calls_c.lock().unwrap().push((auth, ct, raw.to_vec()));
                    (
                        StatusCode::OK,
                        [("content-type", "application/json")],
                        axum::Json(json!({
                            "created": 5678,
                            "data": [{"b64_json": "ZWRpdGVk", "url": "/files/edit.png"}]
                        })),
                    )
                }
            }),
        );
    let (img_tx, img_rx) = oneshot::channel::<()>();
    let img_server = tokio::spawn(async move {
        axum::serve(img_listener, img_app)
            .with_graceful_shutdown(async {
                let _ = img_rx.await;
            })
            .await
            .unwrap();
    });

    let text_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let text_addr = text_listener.local_addr().unwrap();
    let text_calls_c = Arc::clone(&text_calls);
    let text_app = Router::new().route(
        "/v1/responses",
        post(move || {
            let text_calls_c = Arc::clone(&text_calls_c);
            async move {
                text_calls_c.fetch_add(1, Ordering::SeqCst);
                (
                    StatusCode::OK,
                    [("content-type", "application/json")],
                    axum::Json(json!({
                        "id": "resp_text_ok",
                        "object": "response",
                        "status": "completed",
                        "output_text": "hello",
                        "output": [{
                            "type": "message",
                            "id": "msg_1",
                            "role": "assistant",
                            "status": "completed",
                            "content": [{"type": "output_text", "text": "hello", "annotations": []}]
                        }]
                    })),
                )
            }
        }),
    );
    let (text_tx, text_rx) = oneshot::channel::<()>();
    let text_server = tokio::spawn(async move {
        axum::serve(text_listener, text_app)
            .with_graceful_shutdown(async {
                let _ = text_rx.await;
            })
            .await
            .unwrap();
    });

    let (res_shared, res_disabled) = (
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
    );
    let (shared_port, disabled_port) = (
        res_shared.local_addr().unwrap().port(),
        res_disabled.local_addr().unwrap().port(),
    );
    drop((res_shared, res_disabled));

    let manifest = test_manifest(
        &format!("http://{img_addr}/v1"),
        &format!("http://{text_addr}/v1"),
        shared_port,
        disabled_port,
        token_path.to_str().unwrap(),
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let shared_base = format!("http://127.0.0.1:{shared_port}");
    let disabled_base = format!("http://127.0.0.1:{disabled_port}");

    // 1. Disabled port rejects both image endpoints via V3ModelClientNoResponse
    // transport termination (or HTTP >= 400) without touching image upstream.
    let disabled_gen = client
        .post(format!("{disabled_base}/v1/images/generations"))
        .header("connection", "close")
        .json(&json!({"prompt": "cat"}))
        .send()
        .await;
    if let Ok(resp) = disabled_gen {
        assert!(resp.status().as_u16() >= 400);
    }
    let disabled_edit = client
        .post(format!("{disabled_base}/v1/images/edits"))
        .header("connection", "close")
        .header("content-type", "multipart/form-data; boundary=xyz")
        .body("--xyz--\r\n")
        .send()
        .await;
    if let Ok(resp) = disabled_edit {
        assert!(resp.status().as_u16() >= 400);
    }
    assert_eq!(gen_calls.lock().unwrap().len(), 0);
    assert_eq!(edit_calls.lock().unwrap().len(), 0);

    // 2. Shared port text-to-image + reference_images (img2img).
    let gen_resp = client
        .post(format!("{shared_base}/v1/images/generations"))
        .json(&json!({
            "model": "ideogram-4.6",
            "prompt": "a red panda",
            "size": "512x512",
            "num_steps": 4,
            "reference_images": ["data:image/png;base64,aW1hZ2U="]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(gen_resp.status().as_u16(), 200);
    let gen_json: Value = gen_resp.json().await.unwrap();
    assert_eq!(gen_json["data"][0]["b64_json"], "aW1hZ2U=");
    {
        let calls = gen_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "Bearer local-img-secret");
        assert_eq!(calls[0].1["model"], "ideogram-4.6-dev-mlx-8bit");
        assert_eq!(calls[0].1["num_steps"], 4);
        assert_eq!(
            calls[0].1["reference_images"][0],
            "data:image/png;base64,aW1hZ2U="
        );
    }

    // 3. Shared port multipart edits preserves exact binary PNG bytes and rewrites model field.
    let boundary = "----rcc-img-test-boundary";
    let mut mp = Vec::new();
    mp.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nlocal_image.ideogram-4.6-dev-mlx-8bit\r\n").as_bytes(),
    );
    mp.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nadd a hat\r\n"
        )
        .as_bytes(),
    );
    mp.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n").as_bytes(),
    );
    mp.extend_from_slice(PNG_BYTES);
    mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let edit_resp = client
        .post(format!("{shared_base}/v1/images/edits"))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(mp)
        .send()
        .await
        .unwrap();
    assert_eq!(edit_resp.status().as_u16(), 200);
    let edit_json: Value = edit_resp.json().await.unwrap();
    assert_eq!(edit_json["data"][0]["b64_json"], "ZWRpdGVk");
    {
        let calls = edit_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "Bearer local-img-secret");
        assert!(calls[0].1.contains(boundary));
        assert!(calls[0].2.windows(PNG_BYTES.len()).any(|w| w == PNG_BYTES));
        let as_lossy = String::from_utf8_lossy(&calls[0].2);
        assert!(as_lossy.contains("\r\n\r\nideogram-4.6-dev-mlx-8bit\r\n"));
        assert!(!as_lossy.contains("local_image.ideogram-4.6-dev-mlx-8bit"));
    }

    // 4. Shared port /v1/responses stays isolated to text provider.
    let text_resp = client
        .post(format!("{shared_base}/v1/responses"))
        .json(&json!({"model": "text-model", "input": "hi", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(text_resp.status().as_u16(), 200);
    assert_eq!(text_calls.load(Ordering::SeqCst), 1);

    // 5. Two concurrent requests serialize through maxInFlight = 1 FIFO queue.
    let c1 = client.clone();
    let c2 = client.clone();
    let b1 = shared_base.clone();
    let b2 = shared_base.clone();
    let (r1, r2) = tokio::join!(
        async move {
            c1.post(format!("{b1}/v1/images/generations"))
                .json(&json!({"prompt": "slow:1"}))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        },
        async move {
            c2.post(format!("{b2}/v1/images/generations"))
                .json(&json!({"prompt": "slow:2"}))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    );
    assert_eq!(r1, 200);
    assert_eq!(r2, 200);
    assert_eq!(max_seen_img.load(Ordering::SeqCst), 1);

    // 6. Upstream HTTP 400 ends the transport without projecting provider
    //    status or body to the client.
    force_400.store(true, Ordering::SeqCst);
    let err_result = client
        .post(format!("{shared_base}/v1/images/generations"))
        .json(&json!({"prompt": "bad"}))
        .send()
        .await;
    let err = err_result
        .expect_err("provider HTTP 400 must not be projected as a client HTTP error response");
    let err_text = err.to_string();
    assert!(!err_text.contains("bad size"), "{err_text}");
    assert!(!err_text.contains("400"), "{err_text}");

    handle.shutdown().await;
    let _ = img_tx.send(());
    let _ = text_tx.send(());
    let _ = img_server.await;
    let _ = text_server.await;
}
