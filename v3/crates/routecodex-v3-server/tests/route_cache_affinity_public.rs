//! Public HTTP black-box tests for route cache affinity (sticky cache priority
//! and smooth failover across weighted pools without `active_keys`).
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::{spawn_v3_server_aggregate, V3ServerAggregateHandle};
use serde_json::{json, Value};
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

#[derive(Default)]
struct UpstreamState {
    calls: Vec<String>,
    fail_once_for: Option<String>,
    scripted_500s: VecDeque<String>,
}

async fn mock_upstream(
    State(state): State<Arc<Mutex<UpstreamState>>>,
    headers: HeaderMap,
    Json(_body): Json<Value>,
) -> Response<Body> {
    let token = headers
        .get("authorization")
        .or_else(|| headers.get("x-api-key"))
        .and_then(|v| v.to_str().ok())
        .map(|v| v.strip_prefix("Bearer ").unwrap_or(v).to_string())
        .expect("upstream auth token must be present");
    let fail = {
        let mut guard = state.lock().unwrap();
        guard.calls.push(token.clone());
        if guard.fail_once_for.as_deref() == Some(token.as_str()) {
            guard.fail_once_for = None;
            true
        } else if guard.scripted_500s.front().map(String::as_str) == Some(token.as_str()) {
            guard.scripted_500s.pop_front();
            true
        } else {
            false
        }
    };
    if fail {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"error":{"message":"injected upstream 500"}}"#,
            ))
            .unwrap();
    }
    let response_body = json!({
        "id": "resp-affinity",
        "object": "response",
        "status": "completed",
        "model": "wire",
        "output": [{
            "id": "msg-affinity",
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": token, "annotations": []}]
        }],
        "usage": {"input_tokens": 10, "output_tokens": 2, "total_tokens": 12}
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(response_body.to_string()))
        .unwrap()
}

struct AffinityHarness {
    base: String,
    handle: Option<V3ServerAggregateHandle>,
    upstream_task: tokio::task::JoinHandle<()>,
    upstream_state: Arc<Mutex<UpstreamState>>,
}

impl Drop for AffinityHarness {
    fn drop(&mut self) {
        self.upstream_task.abort();
        if let Some(handle) = self.handle.take() {
            tokio::spawn(async move {
                handle.shutdown().await;
            });
        }
    }
}

impl AffinityHarness {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        let server_port = test_ports::free_port();
        assert!(![4444, 7777].contains(&server_port) && ![4444, 7777].contains(&upstream_port));

        let upstream_state = Arc::new(Mutex::new(UpstreamState::default()));
        let app = Router::new()
            .route("/v1/responses", post(mock_upstream))
            .fallback(post(mock_upstream))
            .with_state(Arc::clone(&upstream_state));
        let upstream_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        for (env, val) in [
            ("AFFINITY_PUB_P1_K1", "p1:k1"),
            ("AFFINITY_PUB_P1_K2", "p1:k2"),
            ("AFFINITY_PUB_P2_K1", "p2:k1"),
            ("AFFINITY_PUB_P2_K2", "p2:k2"),
        ] {
            std::env::set_var(env, val);
        }

        let source = format!(
            r#"
version = 3
{declaration}
[servers.affinity_public]
bind = "127.0.0.1"
port = {server_port}
routing_group = "affinity_public"
endpoints = ["responses", "anthropic", "openai_chat"]
{execution}
[providers.p1]
type = "responses"
base_url = "http://127.0.0.1:{upstream_port}/v1"
default_model = "wire"
auth = {{ type = "api_key", entries = [{{alias="k1",env="AFFINITY_PUB_P1_K1"}},{{alias="k2",env="AFFINITY_PUB_P1_K2"}}] }}
[providers.p1.models.wire]
wire_name = "wire"
capabilities = ["text", "tools"]

[providers.p2]
type = "responses"
base_url = "http://127.0.0.1:{upstream_port}/v1"
default_model = "wire"
auth = {{ type = "api_key", entries = [{{alias="k1",env="AFFINITY_PUB_P2_K1"}},{{alias="k2",env="AFFINITY_PUB_P2_K2"}}] }}
[providers.p2.models.wire]
wire_name = "wire"
capabilities = ["text", "tools"]

[route_groups.affinity_public.pools.default]
selection = {{ strategy = "weighted" }}
targets = [
  {{kind="provider_model",provider="p1",model="wire",priority=1,weight=100}},
  {{kind="provider_model",provider="p2",model="wire",priority=1,weight=100}}
]
"#,
            declaration = hub_v1_fixture::hub_v1_test_declaration(),
            execution = hub_v1_fixture::hub_v1_server_execution("affinity_public"),
        );

        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(&source).expect("affinity authoring"),
        )
        .expect("affinity manifest");
        let handle = spawn_v3_server_aggregate(manifest)
            .await
            .expect("spawn affinity server");

        Self {
            base: format!("http://127.0.0.1:{server_port}"),
            handle: Some(handle),
            upstream_task,
            upstream_state,
        }
    }

    async fn shutdown(mut self) {
        self.upstream_task.abort();
        if let Some(handle) = self.handle.take() {
            handle.shutdown().await;
        }
    }
}

#[tokio::test]
async fn weighted_pool_sticks_to_same_provider_key_model_and_fails_over_smoothly() {
    let _guard = LOCK.lock().await;
    let harness = AffinityHarness::start().await;
    let client = reqwest::Client::new();

    // 1. Codex/DSH/HumanAgent multi-turn via body `prompt_cache_key` on `/v1/responses`:
    // all 6 turns must hit the exact same (provider, key, model).
    let mut first_session_targets = BTreeSet::new();
    for turn in 0..6 {
        let resp = client
            .post(format!("{}/v1/responses", harness.base))
            .json(&json!({
                "model": "wire",
                "prompt_cache_key": "codex-pck-sticky-1",
                "input": format!("turn {turn}")
            }))
            .send()
            .await
            .expect("responses request");
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.expect("responses json");
        let chosen = body["output"][0]["content"][0]["text"]
            .as_str()
            .expect("assistant text carrying upstream token")
            .to_string();
        first_session_targets.insert(chosen);
    }
    assert_eq!(
        first_session_targets.len(),
        1,
        "all turns for one prompt_cache_key must stick to one provider:key, got {first_session_targets:?}"
    );
    let pinned = first_session_targets.into_iter().next().unwrap();

    // 2. Smooth failover when the pinned provider:key returns 500:
    // client must still receive HTTP 200 from a healthy sibling, and the session
    // must rebind to that new healthy sibling on the following turn.
    harness.upstream_state.lock().unwrap().fail_once_for = Some(pinned.clone());
    let failover_resp = client
        .post(format!("{}/v1/responses", harness.base))
        .json(&json!({
            "model": "wire",
            "prompt_cache_key": "codex-pck-sticky-1",
            "input": "turn after 500"
        }))
        .send()
        .await
        .expect("failover responses request");
    assert_eq!(failover_resp.status(), StatusCode::OK);
    let failover_body: Value = failover_resp.json().await.expect("failover json");
    let rebound = failover_body["output"][0]["content"][0]["text"]
        .as_str()
        .expect("rebound target")
        .to_string();
    assert_ne!(rebound, pinned, "500 must fail over to a healthy sibling");

    // Next turn stays pinned to the rebound healthy provider:key.
    let followup_resp = client
        .post(format!("{}/v1/responses", harness.base))
        .json(&json!({
            "model": "wire",
            "prompt_cache_key": "codex-pck-sticky-1",
            "input": "turn after rebind"
        }))
        .send()
        .await
        .expect("followup responses request");
    assert_eq!(followup_resp.status(), StatusCode::OK);
    let followup_body: Value = followup_resp.json().await.expect("followup json");
    assert_eq!(
        followup_body["output"][0]["content"][0]["text"].as_str(),
        Some(rebound.as_str()),
        "subsequent turn must stick to the newly bound healthy provider:key"
    );

    // 3. Claude Code `/v1/messages` with `metadata.user_id` carrying `_session_<id>`:
    // all 6 turns must stick to one exact provider:key.
    let mut claude_targets = BTreeSet::new();
    for turn in 0..6 {
        let resp = client
            .post(format!("{}/v1/messages", harness.base))
            .json(&json!({
                "model": "wire",
                "max_tokens": 32,
                "metadata": {
                    "user_id": "user_hash_account_acct1_session_claude-code-42"
                },
                "messages": [{"role": "user", "content": format!("claude turn {turn}")}]
            }))
            .send()
            .await
            .expect("anthropic request");
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.expect("anthropic json");
        let chosen = body["content"][0]["text"]
            .as_str()
            .expect("anthropic text carrying upstream token")
            .to_string();
        claude_targets.insert(chosen);
    }
    assert_eq!(
        claude_targets.len(),
        1,
        "all turns for one Claude Code session must stick to one provider:key, got {claude_targets:?}"
    );

    harness.shutdown().await;
}

#[tokio::test]
async fn responses_prompt_cache_key_outranks_session_id_header_for_sticky_affinity() {
    let _guard = LOCK.lock().await;
    let harness = AffinityHarness::start().await;
    let client = reqwest::Client::new();

    // Part A: same prompt_cache_key across 6 distinct session-id headers must
    // stick to one exact (provider, key, model).
    let mut shared_pck_targets = BTreeSet::new();
    for turn in 0..6 {
        let resp = client
            .post(format!("{}/v1/responses", harness.base))
            .header("session-id", format!("sess-turn-{turn}"))
            .json(&json!({
                "model": "wire",
                "prompt_cache_key": "pck-shared-across-sessions",
                "input": format!("shared pck turn {turn}")
            }))
            .send()
            .await
            .expect("responses request with shared prompt_cache_key");
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.expect("responses json");
        let chosen = body["output"][0]["content"][0]["text"]
            .as_str()
            .expect("assistant text carrying upstream token")
            .to_string();
        shared_pck_targets.insert(chosen);
    }
    assert_eq!(
        shared_pck_targets.len(),
        1,
        "all turns sharing prompt_cache_key across distinct session-id headers must stick to one provider:key, got {shared_pck_targets:?}"
    );
    let pinned = shared_pck_targets.into_iter().next().unwrap();

    // Part B: 500 on pinned target fails over smoothly and rebinds by prompt_cache_key.
    harness.upstream_state.lock().unwrap().fail_once_for = Some(pinned.clone());
    let failover_resp = client
        .post(format!("{}/v1/responses", harness.base))
        .header("session-id", "sess-failover")
        .json(&json!({
            "model": "wire",
            "prompt_cache_key": "pck-shared-across-sessions",
            "input": "turn after 500"
        }))
        .send()
        .await
        .expect("failover responses request");
    assert_eq!(failover_resp.status(), StatusCode::OK);
    let failover_body: Value = failover_resp.json().await.expect("failover json");
    let rebound = failover_body["output"][0]["content"][0]["text"]
        .as_str()
        .expect("rebound target")
        .to_string();
    assert_ne!(rebound, pinned, "500 must fail over to a healthy sibling");

    let followup_resp = client
        .post(format!("{}/v1/responses", harness.base))
        .header("session-id", "sess-followup")
        .json(&json!({
            "model": "wire",
            "prompt_cache_key": "pck-shared-across-sessions",
            "input": "turn after rebind"
        }))
        .send()
        .await
        .expect("followup responses request");
    assert_eq!(followup_resp.status(), StatusCode::OK);
    let followup_body: Value = followup_resp.json().await.expect("followup json");
    assert_eq!(
        followup_body["output"][0]["content"][0]["text"].as_str(),
        Some(rebound.as_str()),
        "followup turn with same prompt_cache_key and new session-id must stick to rebound target"
    );

    // Part C: two distinct prompt_cache_key values sharing the same session-id
    // maintain independent sticky bindings; failing over branch A does not
    // rebind branch B away from its pinned target.
    let mut branch_a_target = String::new();
    let mut branch_b_target = String::new();
    for (pck, slot) in [
        ("pck-branch-a", &mut branch_a_target),
        ("pck-branch-b", &mut branch_b_target),
    ] {
        let resp = client
            .post(format!("{}/v1/responses", harness.base))
            .header("session-id", "sess-split")
            .json(&json!({
                "model": "wire",
                "prompt_cache_key": pck,
                "input": format!("seed {pck}")
            }))
            .send()
            .await
            .expect("seed branch request");
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = resp.json().await.expect("seed branch json");
        *slot = body["output"][0]["content"][0]["text"]
            .as_str()
            .expect("branch token")
            .to_string();
    }

    // Fail over branch A (with a 500 on branch A's pinned target).
    harness.upstream_state.lock().unwrap().fail_once_for = Some(branch_a_target.clone());
    let branch_a_failover = client
        .post(format!("{}/v1/responses", harness.base))
        .header("session-id", "sess-split")
        .json(&json!({
            "model": "wire",
            "prompt_cache_key": "pck-branch-a",
            "input": "failover branch a"
        }))
        .send()
        .await
        .expect("branch a failover request");
    assert_eq!(branch_a_failover.status(), StatusCode::OK);
    let branch_a_failover_body: Value = branch_a_failover.json().await.expect("branch a json");
    let branch_a_rebound = branch_a_failover_body["output"][0]["content"][0]["text"]
        .as_str()
        .expect("branch a rebound")
        .to_string();
    assert_ne!(branch_a_rebound, branch_a_target);

    // Branch B must still stick to its original pinned target.
    let branch_b_followup = client
        .post(format!("{}/v1/responses", harness.base))
        .header("session-id", "sess-split")
        .json(&json!({
            "model": "wire",
            "prompt_cache_key": "pck-branch-b",
            "input": "followup branch b"
        }))
        .send()
        .await
        .expect("branch b followup request");
    assert_eq!(branch_b_followup.status(), StatusCode::OK);
    let branch_b_followup_body: Value = branch_b_followup.json().await.expect("branch b json");
    assert_eq!(
        branch_b_followup_body["output"][0]["content"][0]["text"].as_str(),
        Some(branch_b_target.as_str()),
        "failing over pck-branch-a must not disturb pck-branch-b even when session-id is shared"
    );

    harness.shutdown().await;
}
