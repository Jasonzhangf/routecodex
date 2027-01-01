// @chip:circuit-pure
//! Upstream response canonicalization into OpenAI Chat completion JSON.

use crate::chat_settle::insert_if_present;
use crate::proto_tables::{json_str_or_empty, WireProtocol};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

type RespNormalizerFn = fn(Value) -> Value;

const RESPONSE_NORMALIZERS: &[(WireProtocol, RespNormalizerFn)] = &[
    (WireProtocol::OpenAiChat, norm_resp_chat),
    (WireProtocol::OpenAiResponses, norm_resp_responses),
    (WireProtocol::AnthropicMessages, norm_resp_anthropic),
    (WireProtocol::GeminiChat, norm_resp_gemini),
];

const ANTHROPIC_STOP_MAP: &[(&str, &str)] = &[
    ("tool_use", "tool_calls"),
    ("end_turn", "stop"),
    ("max_tokens", "length"),
];

const GEMINI_FINISH_MAP: &[(&str, &str)] = &[
    ("STOP", "stop"),
    ("MAX_TOKENS", "length"),
];

fn make_tool_call(id: String, name: String, arguments: String) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": { "name": name, "arguments": arguments }
    })
}

fn map_stop_reason(table: &'static [(&'static str, &'static str)], raw: &str) -> &'static str {
    lut::lookup_unique(table, |(k, _)| cmp::eq(*k, raw))
        .map(|(_, v)| *v)
        .unwrap_or("stop")
}

fn build_canonical_chat(
    id: &str,
    model: &str,
    text: String,
    tool_calls: Vec<Value>,
    finish_reason: &str,
    usage: Option<Value>,
) -> Value {
    let mut msg = Map::new();
    msg.insert("role".to_owned(), json!("assistant"));
    let null_content = logic::and(text.is_empty(), cmp::gt(tool_calls.len(), 0));
    msg.insert(
        "content".to_owned(),
        mux::mux2_owned(null_content, Value::Null, Value::String(text)),
    );
    insert_if_present(
        &mut msg,
        "tool_calls",
        mux::gate_opt(cmp::gt(tool_calls.len(), 0), Value::Array(tool_calls)),
    );
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(id));
    out.insert("object".to_owned(), json!("chat.completion"));
    out.insert("model".to_owned(), json!(model));
    out.insert(
        "choices".to_owned(),
        json!([{ "index": 0, "message": Value::Object(msg), "finish_reason": finish_reason }]),
    );
    insert_if_present(&mut out, "usage", usage);
    Value::Object(out)
}

fn norm_resp_chat(body: Value) -> Value {
    body
}

fn norm_resp_responses(body: Value) -> Value {
    let id = body.get("id").and_then(Value::as_str).unwrap_or("resp_v4");
    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
    let output = body.get("output").and_then(Value::as_array);
    let text = output
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("content").and_then(Value::as_array))
                .flat_map(|parts| parts.iter())
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<&str>>()
                .join("")
        })
        .unwrap_or_default();
    let tool_calls = output
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    cmp::eq(item.get("type").and_then(Value::as_str), Some("function_call"))
                })
                .map(|fc| {
                    let call_id = fc
                        .get("call_id")
                        .or_else(|| fc.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("call_0")
                        .to_owned();
                    let args = fc
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}")
                        .to_owned();
                    make_tool_call(call_id, json_str_or_empty(fc, "name"), args)
                })
                .collect::<Vec<Value>>()
        })
        .unwrap_or_default();
    let finish = mux::mux2(cmp::gt(tool_calls.len(), 0), "tool_calls", "stop");
    build_canonical_chat(id, model, text, tool_calls, finish, body.get("usage").cloned())
}

fn norm_resp_anthropic(body: Value) -> Value {
    let id = body.get("id").and_then(Value::as_str).unwrap_or("msg_v4");
    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
    let blocks = body.get("content").and_then(Value::as_array);
    let (text_parts, tool_calls) = blocks
        .map(|arr| {
            arr.iter().fold((Vec::new(), Vec::new()), |(mut texts, mut calls), b| {
                let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
                mux::gate_opt(cmp::eq(kind, "text"), ())
                    .and_then(|_| b.get("text").and_then(Value::as_str))
                    .into_iter()
                    .for_each(|t| texts.push(t));
                mux::gate_opt(cmp::eq(kind, "tool_use"), ()).into_iter().for_each(|_| {
                    let args = b.get("input").cloned().unwrap_or_else(|| json!({})).to_string();
                    calls.push(make_tool_call(json_str_or_empty(b, "id"), json_str_or_empty(b, "name"), args));
                });
                (texts, calls)
            })
        })
        .unwrap_or_default();
    let raw_stop = body.get("stop_reason").and_then(Value::as_str).unwrap_or("end_turn");
    let finish = map_stop_reason(ANTHROPIC_STOP_MAP, raw_stop);
    build_canonical_chat(id, model, text_parts.join(""), tool_calls, finish, body.get("usage").cloned())
}

fn norm_resp_gemini(body: Value) -> Value {
    let cand = body.get("candidates").and_then(Value::as_array).and_then(|c| c.first());
    let parts = cand.and_then(|c| c.get("content")).and_then(|c| c.get("parts")).and_then(Value::as_array);
    let (text_parts, tool_calls) = parts
        .map(|arr| {
            arr.iter().enumerate().fold((Vec::new(), Vec::new()), |(mut texts, mut calls), (idx, p)| {
                p.get("text").and_then(Value::as_str).into_iter().for_each(|t| texts.push(t));
                p.get("functionCall").into_iter().for_each(|fc| {
                    let args = fc.get("args").cloned().unwrap_or_else(|| json!({})).to_string();
                    calls.push(make_tool_call(format!("call_gemini_{idx}"), json_str_or_empty(fc, "name"), args));
                });
                (texts, calls)
            })
        })
        .unwrap_or_default();
    let raw_finish = cand.and_then(|c| c.get("finishReason")).and_then(Value::as_str).unwrap_or("STOP");
    let finish = mux::mux2(cmp::gt(tool_calls.len(), 0), "tool_calls", map_stop_reason(GEMINI_FINISH_MAP, raw_finish));
    let model = body.get("modelVersion").and_then(Value::as_str).unwrap_or("");
    build_canonical_chat("gemini_v4", model, text_parts.join(""), tool_calls, finish, None)
}

/// Normalize an upstream wire response from any supported protocol into canonical OpenAI Chat JSON.
pub fn normalize_upstream_response(upstream: WireProtocol, body: Value) -> Value {
    lut::lookup_unique(RESPONSE_NORMALIZERS, |(p, _)| cmp::eq(*p, upstream))
        .map(|(_, f)| f(body.clone()))
        .unwrap_or(body)
}
