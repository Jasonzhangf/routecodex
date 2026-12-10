//! T09 public-entry black box: four-protocol tool round trip on the real HTTP
//! entry, with the identity, arguments and paired history preserved across two
//! client-driven turns and no provider switch on the first attempt.
//!
//! Each case enters through the real HTTP endpoint of a spawned aggregate
//! server (`/v1/chat/completions`, `/v1/responses`, `/v1/messages`,
//! `/v1beta/models/:model/generateContent`) and reaches one locally spawned
//! controlled upstream of the same protocol. The upstream records exactly what
//! it received, derives its answer from the declarations the client actually
//! sent, and refuses to answer when the declaration or the paired history is
//! wrong. No live provider is contacted.
//!
//! What this proves, per protocol:
//! - the first client turn returns the provider's tool call with the exact
//!   name, arguments and (where the protocol carries one) call id;
//! - the second client turn forwards that call plus its matched tool result
//!   into the provider request unchanged, in call/result adjacency;
//! - the request is answered by exactly one upstream attempt per turn, so no
//!   retry or provider switch happened;
//! - each turn preserves the registered tool and checks the complete unmapped
//!   value at its named wire path: Chat/Responses/Gemini pass it through, while
//!   Anthropic omits it. Existing projection diagnostics are read separately.

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{StatusCode, Uri},
    response::Response,
    routing::post,
    Router,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::oneshot;

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

/// The four entry protocols under test. Everything protocol-specific that is
/// not a wire shape lives here, so a new protocol is one row, not new logic.
struct Case {
    protocol: &'static str,
    /// Client-visible model alias.
    client_model: &'static str,
    /// Provider wire model name.
    wire_model: &'static str,
    tool: &'static str,
    call_id: &'static str,
    /// Chat/Responses carry exact malformed strings; Anthropic/Gemini objects.
    arguments: &'static str,
    object_arguments: bool,
    tool_result: &'static str,
    unmapped_passthrough: bool,
    key_env: &'static str,
}

const CASES: &[Case] = &[
    Case {
        protocol: "openai_chat",
        client_model: "chat-client",
        wire_model: "chat-wire",
        tool: "t09_chat_add",
        call_id: "call_t09_chat_1",
        arguments: r#"{"left":19}{"right":23}"#,
        object_arguments: false,
        tool_result: "client parse error: trailing characters after object",
        unmapped_passthrough: true,
        key_env: "T09_CHAT_KEY",
    },
    Case {
        protocol: "responses",
        client_model: "responses-client",
        wire_model: "responses-wire",
        tool: "t09_responses_add",
        call_id: "call_t09_responses_1",
        arguments: r#"{"left":19,"right":23"#,
        object_arguments: false,
        tool_result: "client parse error: EOF while parsing an object",
        unmapped_passthrough: true,
        key_env: "T09_RESPONSES_KEY",
    },
    Case {
        protocol: "anthropic",
        client_model: "anthropic-client",
        wire_model: "anthropic-wire",
        tool: "t09_anthropic_add",
        call_id: "toolu_t09_anthropic_1",
        arguments: r#"{"left":19,"right":23}"#,
        object_arguments: true,
        tool_result: "42",
        unmapped_passthrough: false,
        key_env: "T09_ANTHROPIC_KEY",
    },
    Case {
        protocol: "gemini",
        client_model: "gemini-client",
        wire_model: "gemini-wire",
        tool: "t09_gemini_add",
        call_id: "gemini_t09_call_1",
        // Gemini function args are a JSON object on the wire, not a string.
        arguments: r#"{"left":19,"right":23}"#,
        object_arguments: true,
        tool_result: r#"{"result":42,"operands":[19,23],"complete":true}"#,
        unmapped_passthrough: true,
        key_env: "T09_GEMINI_KEY",
    },
];

/// Opaque client business field. Its exact native wire behavior differs by
/// protocol, as declared by each case, and must be checked for both turns.
const UNMAPPED_KEY: &str = "t09_unmapped_extension";
const UNMAPPED_VALUE: &str = "t09-unmapped-marker";
const TURN_ONE: &str = "t09 roundtrip turn one";
const TURN_TWO: &str = "t09 roundtrip turn two";
const RESPONSES_ITEM_ID: &str = "fc_t09_provider_item";
const RESPONSES_ITEM_STATUS: &str = "completed";
const RESPONSES_ITEM_EXECUTION: &str = "client";
const FINAL_TEXT: &str = "t09 roundtrip complete";

struct TestHomeGuard {
    previous: Option<OsString>,
    path: PathBuf,
}

impl TestHomeGuard {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "routecodex-t09-roundtrip-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", &path);
        Self { previous, path }
    }
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Default)]
struct UpstreamState {
    /// One capture per provider request, tagged with the protocol.
    captures: Mutex<Vec<Value>>,
    /// Count every HTTP request before path classification or JSON parsing.
    raw_hits: AtomicUsize,
    /// One counter per protocol row in `CASES`.
    hits: Vec<AtomicUsize>,
}

impl UpstreamState {
    fn new() -> Self {
        Self {
            captures: Mutex::new(Vec::new()),
            raw_hits: AtomicUsize::new(0),
            hits: CASES.iter().map(|_| AtomicUsize::new(0)).collect(),
        }
    }
}

fn case_index(protocol: &str) -> usize {
    CASES
        .iter()
        .position(|case| case.protocol == protocol)
        .expect("protocol row")
}

/// Preserve the exact protocol type as well as the complete arguments value.
fn arguments_match(wire_arguments: Option<&Value>, case: &Case) -> bool {
    match case.object_arguments {
        false => wire_arguments.and_then(Value::as_str) == Some(case.arguments),
        true => wire_arguments == Some(&serde_json::from_str::<Value>(case.arguments).unwrap()),
    }
}

fn tool_names(body: &Value, protocol: &str) -> Vec<String> {
    match protocol {
        "openai_chat" => body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["function"]["name"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        "responses" => body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["name"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        "anthropic" => body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["name"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        "gemini" => body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .flat_map(|tool| {
                        tool["functionDeclarations"]
                            .as_array()
                            .into_iter()
                            .flatten()
                    })
                    .filter_map(|declaration| declaration["name"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        other => panic!("unexpected protocol {other}"),
    }
}

/// `Ok(true)` when the request already carries the matched tool call/result
/// pair, `Ok(false)` for the initial turn, `Err` when the pair is wrong.
fn history_phase(body: &Value, case: &Case) -> Result<bool, String> {
    match case.protocol {
        "openai_chat" => {
            let messages = body["messages"].as_array().ok_or("missing messages")?;
            let calls: Vec<&Value> = messages
                .iter()
                .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
                .collect();
            let results: Vec<&Value> = messages.iter().filter(|m| m["role"] == "tool").collect();
            if calls.is_empty() && results.is_empty() {
                return Ok(false);
            }
            if calls.len() != 1 || results.len() != 1 {
                return Err(format!("chat call/result cardinality changed: {body}"));
            }
            if calls[0]["id"] != case.call_id
                || calls[0]["function"]["name"] != case.tool
                || !arguments_match(calls[0]["function"].get("arguments"), case)
            {
                return Err(format!("chat tool call identity changed: {}", calls[0]));
            }
            if results[0]["tool_call_id"] != case.call_id
                || results[0]["content"] != case.tool_result
            {
                return Err(format!("chat tool result changed: {}", results[0]));
            }
            let call_index = messages
                .iter()
                .position(|m| m["tool_calls"].as_array().is_some_and(|c| !c.is_empty()))
                .unwrap();
            if messages.get(call_index + 1) != Some(results[0]) {
                return Err(format!("chat call/result adjacency changed: {body}"));
            }
            Ok(true)
        }
        "responses" => {
            let input = body["input"]
                .as_array()
                .ok_or("missing input array")?
                .iter()
                .filter(|item| {
                    matches!(
                        item["type"].as_str(),
                        Some("function_call" | "function_call_output")
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            if input.is_empty() {
                return Ok(false);
            }
            if input.len() != 2 {
                return Err(format!("responses call/result cardinality changed: {body}"));
            }
            if input[0]["type"] != "function_call"
                || input[0]["id"] != RESPONSES_ITEM_ID
                || input[0]["status"] != RESPONSES_ITEM_STATUS
                || input[0]["execution"] != RESPONSES_ITEM_EXECUTION
                || input[0]["call_id"] != case.call_id
                || input[0]["name"] != case.tool
                || !arguments_match(input[0].get("arguments"), case)
            {
                return Err(format!(
                    "responses tool call identity changed: {}",
                    input[0]
                ));
            }
            if input[1]["type"] != "function_call_output"
                || input[1]["call_id"] != case.call_id
                || input[1]["output"] != case.tool_result
            {
                return Err(format!("responses tool result changed: {}", input[1]));
            }
            Ok(true)
        }
        "anthropic" => {
            let messages = body["messages"].as_array().ok_or("missing messages")?;
            let uses: Vec<&Value> = messages
                .iter()
                .flat_map(|m| m["content"].as_array().into_iter().flatten())
                .filter(|block| block["type"] == "tool_use")
                .collect();
            let results: Vec<&Value> = messages
                .iter()
                .flat_map(|m| m["content"].as_array().into_iter().flatten())
                .filter(|block| block["type"] == "tool_result")
                .collect();
            if uses.is_empty() && results.is_empty() {
                return Ok(false);
            }
            if uses.len() != 1 || results.len() != 1 {
                return Err(format!("anthropic call/result cardinality changed: {body}"));
            }
            if uses[0]["id"] != case.call_id
                || uses[0]["name"] != case.tool
                || !arguments_match(uses[0].get("input"), case)
            {
                return Err(format!("anthropic tool call identity changed: {}", uses[0]));
            }
            if results[0]["tool_use_id"] != case.call_id
                || results[0]["content"] != case.tool_result
            {
                return Err(format!("anthropic tool result changed: {}", results[0]));
            }
            Ok(true)
        }
        "gemini" => {
            let contents = body["contents"].as_array().ok_or("missing contents")?;
            let calls: Vec<&Value> = contents
                .iter()
                .flat_map(|c| c["parts"].as_array().into_iter().flatten())
                .filter_map(|part| part.get("functionCall"))
                .collect();
            let results: Vec<&Value> = contents
                .iter()
                .flat_map(|c| c["parts"].as_array().into_iter().flatten())
                .filter_map(|part| part.get("functionResponse"))
                .collect();
            if calls.is_empty() && results.is_empty() {
                return Ok(false);
            }
            if calls.len() != 1 || results.len() != 1 {
                return Err(format!("gemini call/result cardinality changed: {body}"));
            }
            if calls[0]["id"] != case.call_id
                || calls[0]["name"] != case.tool
                || !arguments_match(calls[0].get("args"), case)
            {
                return Err(format!("gemini tool call identity changed: {}", calls[0]));
            }
            let expected_result = json!({
                "id": case.call_id,
                "name": case.tool,
                "response": serde_json::from_str::<Value>(case.tool_result).unwrap()
            });
            if results[0] != &expected_result {
                return Err(format!("gemini full tool result changed: {}", results[0]));
            }
            Ok(true)
        }
        other => panic!("unexpected protocol {other}"),
    }
}

fn provider_text(protocol: &str, model: &str) -> Value {
    match protocol {
        "openai_chat" => json!({
            "id": "chatcmpl_t09_final",
            "object": "chat.completion",
            "model": model,
            "choices": [{"index": 0, "finish_reason": "stop",
                "message": {"role": "assistant", "content": FINAL_TEXT}}],
            "usage": {"prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13}
        }),
        "responses" => json!({
            "id": "resp_t09_final",
            "object": "response",
            "status": "completed",
            "model": model,
            "output": [{"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": FINAL_TEXT}]}],
            "usage": {"input_tokens": 9, "output_tokens": 4, "total_tokens": 13}
        }),
        "anthropic" => json!({
            "id": "msg_t09_final",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [{"type": "text", "text": FINAL_TEXT}],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {"input_tokens": 9, "output_tokens": 4}
        }),
        "gemini" => json!({
            "candidates": [{"index": 0, "finishReason": "STOP",
                "content": {"role": "model", "parts": [{"text": FINAL_TEXT}]}}],
            "usageMetadata": {
                "promptTokenCount": 9, "candidatesTokenCount": 4, "totalTokenCount": 13
            }
        }),
        other => panic!("unexpected protocol {other}"),
    }
}

fn provider_tool_call(case: &Case) -> Value {
    match case.protocol {
        "openai_chat" => json!({
            "id": "chatcmpl_t09_tool",
            "object": "chat.completion",
            "model": case.wire_model,
            "choices": [{"index": 0, "finish_reason": "tool_calls",
                "message": {"role": "assistant", "content": null, "tool_calls": [{
                    "id": case.call_id,
                    "type": "function",
                    "function": {"name": case.tool, "arguments": case.arguments}
                }]}}],
            "usage": {"prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13}
        }),
        "responses" => json!({
            "id": "resp_t09_tool",
            "object": "response",
            "status": "completed",
            "model": case.wire_model,
            "output": [{
                "type": "function_call",
                "id": RESPONSES_ITEM_ID,
                "status": RESPONSES_ITEM_STATUS,
                "execution": RESPONSES_ITEM_EXECUTION,
                "call_id": case.call_id,
                "name": case.tool,
                "arguments": case.arguments
            }],
            "usage": {"input_tokens": 9, "output_tokens": 4, "total_tokens": 13}
        }),
        "anthropic" => json!({
            "id": "msg_t09_tool",
            "type": "message",
            "role": "assistant",
            "model": case.wire_model,
            "content": [{"type": "tool_use", "id": case.call_id,
                "name": case.tool, "input": serde_json::from_str::<Value>(case.arguments).unwrap()}],
            "stop_reason": "tool_use",
            "stop_sequence": null,
            "usage": {"input_tokens": 9, "output_tokens": 4}
        }),
        "gemini" => json!({
            "candidates": [{"index": 0, "finishReason": "STOP",
                "content": {"role": "model", "parts": [{"functionCall": {
                    "id": case.call_id, "name": case.tool,
                    "args": serde_json::from_str::<Value>(case.arguments).unwrap()
                }}]}}],
            "usageMetadata": {
                "promptTokenCount": 9, "candidatesTokenCount": 4, "totalTokenCount": 13
            }
        }),
        other => panic!("unexpected protocol {other}"),
    }
}

/// One controlled upstream answering every protocol wire. The protocol is
/// selected by the request path, which is the only wire-shape difference.
async fn controlled_upstream(
    State(state): State<Arc<UpstreamState>>,
    uri: Uri,
    body: Bytes,
) -> Response<Body> {
    state.raw_hits.fetch_add(1, Ordering::SeqCst);
    let body: Value = match serde_json::from_slice(&body) {
        Ok(body) => body,
        Err(error) => return bad_request(&format!("invalid provider JSON: {error}")),
    };
    let path = uri.path();
    let case = if path.ends_with("/chat/completions") {
        &CASES[case_index("openai_chat")]
    } else if path.ends_with("/messages") {
        &CASES[case_index("anthropic")]
    } else if path.contains(":generateContent") || path.contains(":streamGenerateContent") {
        &CASES[case_index("gemini")]
    } else if path.ends_with("/responses") {
        &CASES[case_index("responses")]
    } else {
        return bad_request(&format!("unexpected provider path {path}"));
    };

    let phase = history_phase(&body, case);
    let declared = tool_names(&body, case.protocol);
    state.hits[case_index(case.protocol)].fetch_add(1, Ordering::SeqCst);
    state.captures.lock().unwrap().push(json!({
        "protocol": case.protocol,
        "path": path,
        "body": body,
        "phase": phase.as_ref().ok().map(|paired| if *paired { "followup" } else { "initial" }),
        "error": phase.as_ref().err(),
    }));

    if let Err(reason) = &phase {
        return bad_request(reason);
    }
    if !declared.iter().any(|name| name == case.tool) {
        return bad_request(&format!(
            "{} declaration missing on provider wire: {:?}",
            case.tool, declared
        ));
    }
    let payload = if phase.unwrap() {
        provider_text(case.protocol, case.wire_model)
    } else {
        provider_tool_call(case)
    };
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

fn bad_request(reason: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"error": {"message": reason}}).to_string(),
        ))
        .unwrap()
}

fn entry_path(case: &Case) -> String {
    match case.protocol {
        "openai_chat" => "/v1/chat/completions".to_string(),
        "responses" => "/v1/responses".to_string(),
        "anthropic" => "/v1/messages".to_string(),
        "gemini" => format!("/v1beta/models/{}:generateContent", case.client_model),
        other => panic!("unexpected protocol {other}"),
    }
}

fn tools_declaration(case: &Case) -> Value {
    let parameters = json!({
        "type": "object",
        "properties": {"left": {"type": "integer"}, "right": {"type": "integer"}},
        "required": ["left", "right"],
        "additionalProperties": false
    });
    match case.protocol {
        "openai_chat" => json!([{
            "type": "function",
            "function": {"name": case.tool, "description": "t09 roundtrip adder",
                "parameters": parameters}
        }]),
        "responses" => json!([{
            "type": "function", "name": case.tool,
            "description": "t09 roundtrip adder", "parameters": parameters
        }]),
        "anthropic" => json!([{
            "name": case.tool, "description": "t09 roundtrip adder",
            "input_schema": parameters
        }]),
        "gemini" => json!([{
            "functionDeclarations": [{
                "name": case.tool, "description": "t09 roundtrip adder",
                "parameters": parameters
            }]
        }]),
        other => panic!("unexpected protocol {other}"),
    }
}

fn first_request(case: &Case) -> Value {
    let mut body = match case.protocol {
        "openai_chat" => json!({
            "model": case.client_model,
            "messages": [{"role": "user", "content": TURN_ONE}],
            "tools": tools_declaration(case)
        }),
        "responses" => json!({
            "model": case.client_model,
            "input": [{"role": "user", "content": TURN_ONE}],
            "tools": tools_declaration(case)
        }),
        "anthropic" => json!({
            "model": case.client_model,
            "max_tokens": 128,
            "messages": [{"role": "user", "content": TURN_ONE}],
            "tools": tools_declaration(case)
        }),
        "gemini" => json!({
            "contents": [{"role": "user", "parts": [{"text": TURN_ONE}]}],
            "tools": tools_declaration(case)
        }),
        other => panic!("unexpected protocol {other}"),
    };
    body[UNMAPPED_KEY] = json!({
        "marker": UNMAPPED_VALUE, "protocol": case.protocol, "turn": 1
    });
    body
}

fn client_tool_call(response: &Value, case: &Case) -> Result<Value, String> {
    match case.protocol {
        "openai_chat" => response["choices"][0]["message"]["tool_calls"][0]
            .as_object()
            .map(|row| Value::Object(row.clone()))
            .ok_or_else(|| format!("chat response has no tool call: {response}")),
        "responses" => response["output"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["type"] == "function_call"))
            .cloned()
            .ok_or_else(|| format!("responses output has no tool call: {response}")),
        "anthropic" => response["content"]
            .as_array()
            .and_then(|blocks| blocks.iter().find(|block| block["type"] == "tool_use"))
            .cloned()
            .ok_or_else(|| format!("anthropic content has no tool_use: {response}")),
        "gemini" => response["candidates"][0]["content"]["parts"]
            .as_array()
            .and_then(|parts| parts.iter().find(|part| part.get("functionCall").is_some()))
            .cloned()
            .ok_or_else(|| format!("gemini candidates have no functionCall: {response}")),
        other => panic!("unexpected protocol {other}"),
    }
}

/// Asserts the exact identity the client received on the first turn.
fn assert_client_tool_identity(call: &Value, case: &Case) -> Result<(), String> {
    match case.protocol {
        "openai_chat" => {
            if call["id"] != case.call_id
                || call["function"]["name"] != case.tool
                || !arguments_match(call["function"].get("arguments"), case)
            {
                return Err(format!("chat client tool call changed: {call}"));
            }
        }
        "responses" => {
            if call["call_id"] != case.call_id
                || call["id"] != RESPONSES_ITEM_ID
                || call["status"] != RESPONSES_ITEM_STATUS
                || call["execution"] != RESPONSES_ITEM_EXECUTION
                || call["name"] != case.tool
                || !arguments_match(call.get("arguments"), case)
            {
                return Err(format!("responses client tool call changed: {call}"));
            }
        }
        "anthropic" => {
            if call["id"] != case.call_id
                || call["name"] != case.tool
                || !arguments_match(call.get("input"), case)
            {
                return Err(format!("anthropic client tool call changed: {call}"));
            }
        }
        "gemini" => {
            if call["functionCall"]["id"] != case.call_id
                || call["functionCall"]["name"] != case.tool
                || !arguments_match(call["functionCall"].get("args"), case)
            {
                return Err(format!("gemini client tool call changed: {call}"));
            }
        }
        other => panic!("unexpected protocol {other}"),
    }
    Ok(())
}

/// Builds the second client turn: the first turn verbatim plus the returned
/// tool call and its matched result.
fn second_request(case: &Case, call: &Value) -> Value {
    let mut body = first_request(case);
    body[UNMAPPED_KEY]["turn"] = json!(2);
    match case.protocol {
        "openai_chat" => {
            let messages = body["messages"].as_array_mut().unwrap();
            messages.push(json!({"role": "assistant", "content": null, "tool_calls": [call]}));
            messages.push(json!({"role": "tool", "tool_call_id": case.call_id,
                "content": case.tool_result}));
            messages.push(json!({"role": "user", "content": TURN_TWO}));
        }
        "responses" => {
            let input = body["input"].as_array_mut().unwrap();
            input.push(call.clone());
            input.push(
                json!({"type": "function_call_output", "call_id": case.call_id,
                "output": case.tool_result}),
            );
            input.push(json!({"role": "user", "content": TURN_TWO}));
        }
        "anthropic" => {
            let messages = body["messages"].as_array_mut().unwrap();
            messages.push(json!({"role": "assistant", "content": [call]}));
            messages.push(json!({"role": "user", "content": [{
                "type": "tool_result", "tool_use_id": case.call_id, "content": case.tool_result
            }]}));
            messages.push(json!({"role": "user", "content": TURN_TWO}));
        }
        "gemini" => {
            let contents = body["contents"].as_array_mut().unwrap();
            contents.push(json!({"role": "model", "parts": [call]}));
            contents.push(json!({"role": "user", "parts": [{
                "functionResponse": {
                    "id": case.call_id, "name": case.tool,
                    "response": serde_json::from_str::<Value>(case.tool_result).unwrap()
                }
            }]}));
            contents.push(json!({"role": "user", "parts": [{"text": TURN_TWO}]}));
        }
        other => panic!("unexpected protocol {other}"),
    }
    body
}

fn final_text<'a>(response: &'a Value, case: &Case) -> Option<&'a str> {
    match case.protocol {
        "openai_chat" => response["choices"][0]["message"]["content"].as_str(),
        "responses" => response["output"][0]["content"][0]["text"].as_str(),
        "anthropic" => response["content"][0]["text"].as_str(),
        "gemini" => response["candidates"][0]["content"]["parts"][0]["text"].as_str(),
        other => panic!("unexpected protocol {other}"),
    }
}

fn manifest(
    upstream: &str,
    servers: &[(String, u16)],
    root: &std::path::Path,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    hub_v1_fixture::pin_test_process_refill_off();
    let mut source = format!(
        "version = 3\n{}\n",
        hub_v1_fixture::hub_v1_test_declaration()
    );
    for (case, (routing_group, port)) in CASES.iter().zip(servers) {
        source.push_str(&format!(
            r#"
[servers.{routing_group}]
bind = "127.0.0.1"
port = {port}
routing_group = "{routing_group}"
endpoints = ["{protocol}"]
{execution}
[providers.{routing_group}]
type = "{protocol}"
base_url = "{upstream}"
default_model = "{wire_model}"
auth = {{ type = "api_key", entries = [{{ alias = "k", env = "{key_env}" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000 }}
[providers.{routing_group}.models."{wire_model}"]
wire_name = "{wire_model}"
aliases = ["{client_model}"]
capabilities = ["text", "tools"]
supports_streaming = true
[route_groups.{routing_group}.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "{routing_group}", model = "{wire_model}", key = "k", priority = 1 }}]
"#,
            protocol = case.protocol,
            wire_model = case.wire_model,
            client_model = case.client_model,
            key_env = case.key_env,
            execution = hub_v1_fixture::hub_v1_server_execution(routing_group),
        ));
    }
    let mut manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    manifest.debug.projection_drop_log_file =
        Some(root.join("projection-drops.jsonl").display().to_string());
    manifest
}

async fn post_json(client: &reqwest::Client, url: String, body: &Value) -> Result<Value, String> {
    let response = client
        .post(&url)
        .json(body)
        .send()
        .await
        .map_err(|error| format!("public request failed: {error:?}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("public body failed: {error:?}"))?;
    if status != StatusCode::OK {
        return Err(format!("public status={status} url={url}: {text}"));
    }
    serde_json::from_str(&text).map_err(|error| format!("public body not JSON: {error}: {text}"))
}

fn assert_provider_turn(state: &UpstreamState, case: &Case, turn: usize, raw_hits: usize) {
    assert_eq!(
        state.raw_hits.load(Ordering::SeqCst),
        raw_hits,
        "all upstream HTTP attempts"
    );
    assert_eq!(
        state.hits[case_index(case.protocol)].load(Ordering::SeqCst),
        turn,
        "{} must make exactly one upstream attempt per turn",
        case.protocol
    );
    let captures = state.captures.lock().unwrap();
    let scoped: Vec<_> = captures
        .iter()
        .filter(|capture| capture["protocol"] == case.protocol)
        .collect();
    assert_eq!(scoped.len(), turn, "{} per-turn captures", case.protocol);
    let capture = scoped[turn - 1];
    assert!(
        capture["error"].is_null(),
        "upstream history rejected: {capture}"
    );
    assert_eq!(capture["phase"], ["initial", "followup"][turn - 1]);
    let body = &capture["body"];
    assert_eq!(tool_names(body, case.protocol), vec![case.tool]);
    let expected = json!({
        "marker": UNMAPPED_VALUE, "protocol": case.protocol, "turn": turn
    });
    let actual = body.get(UNMAPPED_KEY);
    assert_eq!(
        actual,
        case.unmapped_passthrough.then_some(&expected),
        "{} turn {turn} $.{UNMAPPED_KEY} changed on provider wire: {body}",
        case.protocol
    );
    println!(
        "T09_UNMAPPED_FIELD protocol={} turn={turn} json_path=$.{UNMAPPED_KEY} provider_wire={} upstream_attempts=1",
        case.protocol, actual.map_or(Value::Null, Clone::clone)
    );
    if turn == 2 {
        println!(
            "T09_PAIRED_HISTORY protocol={} provider_wire={body}",
            case.protocol
        );
    }
}

#[tokio::test]
async fn four_protocol_tool_roundtrip_preserves_identity_arguments_and_paired_history() {
    let home = TestHomeGuard::new("roundtrip");
    for case in CASES {
        std::env::set_var(case.key_env, "t09-fixture-key");
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let state = Arc::new(UpstreamState::new());
    let (shutdown, stop) = oneshot::channel();
    let served_state = Arc::clone(&state);
    let upstream_task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .fallback(post(controlled_upstream))
                .with_state(served_state),
        )
        .with_graceful_shutdown(async {
            let _ = stop.await;
        })
        .await
        .unwrap();
    });

    let servers: Vec<(String, u16)> = CASES
        .iter()
        .map(|case| (format!("t09_{}", case.protocol), test_ports::free_port()))
        .collect();
    let manifest = manifest(
        &format!("http://{upstream_addr}"),
        &servers,
        home.path.as_path(),
    );
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();

    for (index, (case, (_, port))) in CASES.iter().zip(&servers).enumerate() {
        let url = format!("http://127.0.0.1:{port}{}", entry_path(case));
        if !case.object_arguments {
            assert!(serde_json::from_str::<Value>(case.arguments).is_err());
        }

        let first = post_json(&client, url.clone(), &first_request(case))
            .await
            .unwrap_or_else(|error| panic!("{} turn one failed: {error}", case.protocol));
        let call = client_tool_call(&first, case)
            .unwrap_or_else(|error| panic!("{} turn one tool call: {error}", case.protocol));
        assert_client_tool_identity(&call, case)
            .unwrap_or_else(|error| panic!("{} turn one identity: {error}", case.protocol));
        assert_provider_turn(&state, case, 1, index * 2 + 1);
        println!(
            "T09_TURN_ONE protocol={} wire_tool_call={call}",
            case.protocol
        );

        let second = post_json(&client, url, &second_request(case, &call))
            .await
            .unwrap_or_else(|error| panic!("{} turn two failed: {error}", case.protocol));
        assert_eq!(
            final_text(&second, case),
            Some(FINAL_TEXT),
            "{} turn two business text changed: {second}",
            case.protocol
        );
        assert_provider_turn(&state, case, 2, index * 2 + 2);
        println!(
            "T09_TURN_TWO protocol={} business_text={FINAL_TEXT}",
            case.protocol
        );

        // One upstream attempt per client turn: no retry, no provider switch.
        let hits = state.hits[case_index(case.protocol)].load(Ordering::SeqCst);
        assert_eq!(
            hits, 2,
            "{} must be answered by exactly one upstream attempt per turn, saw {hits}",
            case.protocol
        );
    }

    // Keep the existing diagnostic channel visible independently from native
    // passthrough/omission; wire absence alone is not a diagnostic receipt.
    let drop_log = home.path.join("projection-drops.jsonl");
    let drops: Vec<Value> = std::fs::read_to_string(&drop_log)
        .expect("configured projection diagnostic file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("projection diagnostic JSON"))
        .collect();
    println!("T09_PROJECTION_DIAGNOSTICS records={}", json!(drops));

    // Every captured provider request is protocol-consistent and the follow-up
    // ones carry the matched pair.
    let captures = state.captures.lock().unwrap().clone();
    for case in CASES {
        let scoped: Vec<&Value> = captures
            .iter()
            .filter(|capture| capture["protocol"] == case.protocol)
            .collect();
        assert_eq!(scoped.len(), 2, "{} capture count", case.protocol);
        assert!(
            scoped.iter().all(|capture| capture["error"].is_null()),
            "{} upstream rejected a request: {scoped:?}",
            case.protocol
        );
        assert_eq!(
            scoped[0]["phase"], "initial",
            "{} first turn must be the initial phase",
            case.protocol
        );
        assert_eq!(
            scoped[1]["phase"], "followup",
            "{} second turn must carry the paired history",
            case.protocol
        );
    }

    let _ = shutdown.send(());
    let _ = upstream_task.await;
    handle.shutdown().await;
}
