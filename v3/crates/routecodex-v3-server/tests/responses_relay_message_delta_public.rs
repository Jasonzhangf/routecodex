//! Public HTTP black-box regression test proving that Responses relay over an
//! Anthropic upstream emitting `text -> tool_use -> text` delivers standard
//! `response.output_text.delta` frames for every message item so clients that
//! accumulate deltas (like `inference-sse-decode-chip`) preserve the full text.
use axum::{
    body::Body,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::{spawn_v3_server_aggregate, V3ServerAggregateHandle};
use serde_json::{json, Value};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

const PREFIX_TEXT: &str = "我将检";
const SUFFIX_TEXT: &str = "查 /tmp/demo.txt 这个文件的内容。\n\n";
const FULL_TEXT: &str = "我将检查 /tmp/demo.txt 这个文件的内容。\n\n";

async fn mock_anthropic_split_text_upstream(
    _headers: HeaderMap,
    Json(_body): Json<Value>,
) -> Response<Body> {
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_split_pub\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"minimax-m4\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"\\u6211\\u5c06\\u68c0\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_read_pub\",\"name\":\"read_file\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"/tmp/demo.txt\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"\\u67e5 /tmp/demo.txt \\u8fd9\\u4e2a\\u6587\\u4ef6\\u7684\\u5185\\u5bb9\\u3002\\n\\n\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":42}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(sse))
        .unwrap()
}

struct RelayHarness {
    base: String,
    handle: Option<V3ServerAggregateHandle>,
    upstream_task: tokio::task::JoinHandle<()>,
}

impl Drop for RelayHarness {
    fn drop(&mut self) {
        self.upstream_task.abort();
        if let Some(handle) = self.handle.take() {
            tokio::spawn(async move {
                handle.shutdown().await;
            });
        }
    }
}

impl RelayHarness {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        let server_port = test_ports::free_port();
        assert!(![4444, 7777, 10000].contains(&server_port));

        let app = Router::new()
            .route("/v1/messages", post(mock_anthropic_split_text_upstream))
            .fallback(post(mock_anthropic_split_text_upstream));
        let upstream_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        std::env::set_var("RELAY_MSG_DELTA_PUB_KEY", "test-anthropic-key");
        let source = format!(
            r#"
version = 3
{declaration}
[servers.relay_msg_delta_public]
bind = "127.0.0.1"
port = {server_port}
routing_group = "relay_msg_delta_public"
endpoints = ["responses"]
{execution}
[providers.anth_split]
type = "anthropic"
base_url = "http://127.0.0.1:{upstream_port}"
default_model = "minimax-m4"
auth = {{ type = "api_key", entries = [{{alias="k1",env="RELAY_MSG_DELTA_PUB_KEY"}}] }}
[providers.anth_split.models.minimax-m4]
wire_name = "minimax-m4"
capabilities = ["text", "tools"]
supports_streaming = true

[route_groups.relay_msg_delta_public.pools.default]
targets = [
  {{kind="provider_model",provider="anth_split",model="minimax-m4",priority=1,weight=100}}
]
"#,
            declaration = hub_v1_fixture::hub_v1_test_declaration(),
            execution = hub_v1_fixture::hub_v1_server_execution("relay_msg_delta_public"),
        );

        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(&source).expect("relay authoring"),
        )
        .expect("relay manifest");
        let handle = spawn_v3_server_aggregate(manifest)
            .await
            .expect("spawn relay server");
        Self {
            base: format!("http://127.0.0.1:{server_port}"),
            handle: Some(handle),
            upstream_task,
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
async fn anthropic_relay_split_text_around_tool_use_preserves_full_text_for_delta_decoder() {
    let _guard = LOCK.lock().await;
    let harness = RelayHarness::start().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/v1/responses", harness.base))
        .json(&json!({
            "model": "minimax-m4",
            "stream": true,
            "input": [{"role": "user", "content": "read demo file"}],
            "tools": [{
                "type": "function",
                "name": "read_file",
                "description": "Read a text file",
                "parameters": {
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"]
                }
            }]
        }))
        .send()
        .await
        .expect("responses relay request");
    assert_eq!(resp.status(), StatusCode::OK);
    let raw_sse = resp.text().await.expect("responses SSE body");

    let events: Vec<Value> = raw_sse
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .collect();

    // Simulate `inference-sse-decode-chip` accumulation rules:
    // - `response.output_text.delta` always appends delta
    // - `response.output_item.done` only appends message text when accumulated text is empty
    let mut delta_texts = Vec::new();
    let mut decoded_text = String::new();
    let mut tool_calls = Vec::new();
    for event in &events {
        match event["type"].as_str() {
            Some("response.output_text.delta") => {
                let d = event["delta"].as_str().expect("delta string");
                delta_texts.push(d.to_owned());
                decoded_text.push_str(d);
            }
            Some("response.output_item.done") => {
                let item = &event["item"];
                if item["type"] == "message" && decoded_text.is_empty() {
                    if let Some(parts) = item["content"].as_array() {
                        for part in parts {
                            if part["type"] == "output_text" {
                                if let Some(text) = part["text"].as_str() {
                                    decoded_text.push_str(text);
                                }
                            }
                        }
                    }
                } else if item["type"] == "function_call" {
                    tool_calls.push((
                        item["name"].as_str().unwrap_or_default().to_owned(),
                        item["arguments"].as_str().unwrap_or_default().to_owned(),
                    ));
                }
            }
            _ => {}
        }
    }

    assert_eq!(
        delta_texts,
        vec![PREFIX_TEXT.to_owned(), SUFFIX_TEXT.to_owned()],
        "Responses relay must emit response.output_text.delta for every message item: {raw_sse}"
    );
    assert_eq!(
        decoded_text, FULL_TEXT,
        "inference-sse-decode-chip compatible decoding must recover full text across tool_use: {raw_sse}"
    );
    assert_eq!(
        tool_calls,
        vec![(
            "read_file".to_owned(),
            r#"{"path":"/tmp/demo.txt"}"#.to_owned()
        )]
    );

    harness.shutdown().await;
}
