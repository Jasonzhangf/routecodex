// @chip:circuit-pure
//! Upstream response canonicalization into OpenAI Chat completion JSON with
//! reasoning/thinking, refusal, content_filter, and multi-part fidelity.

use crate::chat_settle::{insert_if_present, is_non_empty_str};
use crate::content_parts::is_thought_or_reasoning_part;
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

pub(crate) const ANTHROPIC_STOP_MAP: &[(&str, &str)] = &[
    ("tool_use", "tool_calls"),
    ("end_turn", "stop"),
    ("stop_sequence", "stop"),
    ("max_tokens", "length"),
    ("refusal", "content_filter"),
    ("content_filter", "content_filter"),
];

pub(crate) const GEMINI_FINISH_MAP: &[(&str, &str)] = &[
    ("STOP", "stop"),
    ("MAX_TOKENS", "length"),
    ("SAFETY", "content_filter"),
    ("RECITATION", "content_filter"),
    ("BLOCKLIST", "content_filter"),
    ("PROHIBITED_CONTENT", "content_filter"),
    ("SPII", "content_filter"),
    ("CONTENT_FILTER", "content_filter"),
];

struct CanonicalRespFields {
    id: String,
    model: String,
    text: String,
    reasoning: String,
    refusal: String,
    tool_calls: Vec<Value>,
    finish_reason: &'static str,
    usage: Option<Value>,
}

fn make_tool_call(id: String, name: String, arguments: String) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": { "name": name, "arguments": arguments }
    })
}

pub(crate) fn map_stop_reason(table: &'static [(&'static str, &'static str)], raw: &str) -> &'static str {
    lut::lookup_unique(table, |(k, _)| cmp::eq(*k, raw))
        .map(|(_, v)| *v)
        .unwrap_or("stop")
}

fn build_canonical_chat(f: CanonicalRespFields) -> Value {
    let mut msg = Map::new();
    msg.insert("role".to_owned(), json!("assistant"));
    let has_tools = cmp::gt(f.tool_calls.len(), 0);
    let has_refusal = is_non_empty_str(&f.refusal);
    let null_content = logic::and(f.text.is_empty(), logic::or(has_tools, has_refusal));
    msg.insert(
        "content".to_owned(),
        mux::mux2_owned(null_content, Value::Null, Value::String(f.text)),
    );
    insert_if_present(
        &mut msg,
        "reasoning_content",
        mux::gate_opt(is_non_empty_str(&f.reasoning), Value::String(f.reasoning)),
    );
    insert_if_present(
        &mut msg,
        "refusal",
        mux::gate_opt(has_refusal, Value::String(f.refusal)),
    );
    insert_if_present(
        &mut msg,
        "tool_calls",
        mux::gate_opt(has_tools, Value::Array(f.tool_calls)),
    );
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(f.id));
    out.insert("object".to_owned(), json!("chat.completion"));
    out.insert("model".to_owned(), json!(f.model));
    out.insert(
        "choices".to_owned(),
        json!([{ "index": 0, "message": Value::Object(msg), "finish_reason": f.finish_reason }]),
    );
    insert_if_present(&mut out, "usage", f.usage);
    Value::Object(out)
}

fn norm_resp_chat(body: Value) -> Value {
    body
}

fn collect_responses_reasoning(item: &Value) -> String {
    let from_summary = item
        .get("summary")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("text").and_then(Value::as_str))
                .collect::<Vec<&str>>()
                .join("")
        })
        .unwrap_or_default();
    let from_content = item
        .get("content")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    s.get("text")
                        .or_else(|| s.get("thinking"))
                        .and_then(Value::as_str)
                })
                .collect::<Vec<&str>>()
                .join("")
        })
        .unwrap_or_default();
    let from_direct = item
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!("{from_summary}{from_content}{from_direct}")
}

fn norm_resp_responses(body: Value) -> Value {
    let id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("resp_v4")
        .to_owned();
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let output = body.get("output").and_then(Value::as_array);
    let (texts, reasonings, refusals, tool_calls) = output
        .map(|items| {
            items.iter().fold(
                (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
                |(mut txts, mut rsns, mut refs, mut calls), item| {
                    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                    mux::gate_opt(cmp::eq(item_type, "reasoning"), ()).into_iter().for_each(|()| {
                        let chunk = collect_responses_reasoning(item);
                        let () = mux::gate_opt(is_non_empty_str(&chunk), ()).map_or((), |()| {
                            rsns.push(chunk);
                        });
                    });
                    mux::gate_opt(cmp::eq(item_type, "function_call"), ()).into_iter().for_each(|()| {
                        let call_id = item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("call_0")
                            .to_owned();
                        let args = item
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("{}")
                            .to_owned();
                        calls.push(make_tool_call(call_id, json_str_or_empty(item, "name"), args));
                    });
                    mux::gate_opt(cmp::ne(item_type, "reasoning"), ())
                        .and_then(|()| item.get("content").and_then(Value::as_array))
                        .into_iter()
                        .for_each(|parts| {
                            parts.iter().for_each(|p| {
                                let pk = p.get("type").and_then(Value::as_str).unwrap_or("");
                                let is_thought = is_thought_or_reasoning_part(p);
                                let is_refusal = cmp::eq(pk, "refusal");
                                mux::gate_opt(is_thought, ())
                                    .and_then(|()| p.get("thinking").or_else(|| p.get("text")).and_then(Value::as_str))
                                    .into_iter()
                                    .for_each(|s| rsns.push(s.to_owned()));
                                mux::gate_opt(is_refusal, ())
                                    .and_then(|()| p.get("refusal").or_else(|| p.get("text")).and_then(Value::as_str))
                                    .into_iter()
                                    .for_each(|s| refs.push(s.to_owned()));
                                mux::gate_opt(logic::not(logic::or(is_thought, is_refusal)), ())
                                    .and_then(|()| p.get("text").and_then(Value::as_str))
                                    .into_iter()
                                    .for_each(|s| txts.push(s.to_owned()));
                            });
                        });
                    (txts, rsns, refs, calls)
                },
            )
        })
        .unwrap_or_default();
    let inc_reason = body
        .get("incomplete_details")
        .and_then(|d| d.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let is_cf = cmp::eq(inc_reason, "content_filter");
    let is_len = cmp::eq(inc_reason, "max_output_tokens");
    let has_tools = cmp::gt(tool_calls.len(), 0);
    let finish = mux::mux2(
        is_cf,
        "content_filter",
        mux::mux2(has_tools, "tool_calls", mux::mux2(is_len, "length", "stop")),
    );
    build_canonical_chat(CanonicalRespFields {
        id,
        model,
        text: texts.join(""),
        reasoning: reasonings.join(""),
        refusal: refusals.join(""),
        tool_calls,
        finish_reason: finish,
        usage: body.get("usage").cloned(),
    })
}

fn norm_resp_anthropic(body: Value) -> Value {
    let id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("msg_v4")
        .to_owned();
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let blocks = body.get("content").and_then(Value::as_array);
    let (texts, reasonings, tool_calls) = blocks
        .map(|arr| {
            arr.iter().fold(
                (Vec::new(), Vec::new(), Vec::new()),
                |(mut txts, mut rsns, mut calls), b| {
                    let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
                    mux::gate_opt(cmp::eq(kind, "text"), ())
                        .and_then(|()| b.get("text").and_then(Value::as_str))
                        .into_iter()
                        .for_each(|t| txts.push(t));
                    mux::gate_opt(cmp::eq(kind, "thinking"), ())
                        .and_then(|()| b.get("thinking").or_else(|| b.get("text")).and_then(Value::as_str))
                        .into_iter()
                        .for_each(|t| rsns.push(t));
                    mux::gate_opt(cmp::eq(kind, "tool_use"), ()).into_iter().for_each(|()| {
                        let args = b.get("input").cloned().unwrap_or_else(|| json!({})).to_string();
                        calls.push(make_tool_call(
                            json_str_or_empty(b, "id"),
                            json_str_or_empty(b, "name"),
                            args,
                        ));
                    });
                    (txts, rsns, calls)
                },
            )
        })
        .unwrap_or_default();
    let raw_stop = body
        .get("stop_reason")
        .and_then(Value::as_str)
        .unwrap_or("end_turn");
    let finish = map_stop_reason(ANTHROPIC_STOP_MAP, raw_stop);
    build_canonical_chat(CanonicalRespFields {
        id,
        model,
        text: texts.join(""),
        reasoning: reasonings.join(""),
        refusal: String::new(),
        tool_calls,
        finish_reason: finish,
        usage: body.get("usage").cloned(),
    })
}

fn norm_resp_gemini(body: Value) -> Value {
    let cand = body
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    let parts = cand
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array);
    let (texts, reasonings, tool_calls) = parts
        .map(|arr| {
            arr.iter().enumerate().fold(
                (Vec::new(), Vec::new(), Vec::new()),
                |(mut txts, mut rsns, mut calls), (idx, p)| {
                    let is_thought = is_thought_or_reasoning_part(p);
                    mux::gate_opt(is_thought, ())
                        .and_then(|()| p.get("text").and_then(Value::as_str))
                        .into_iter()
                        .for_each(|t| rsns.push(t));
                    mux::gate_opt(logic::not(is_thought), ())
                        .and_then(|()| p.get("text").and_then(Value::as_str))
                        .into_iter()
                        .for_each(|t| txts.push(t));
                    p.get("functionCall").into_iter().for_each(|fc| {
                        let args = fc.get("args").cloned().unwrap_or_else(|| json!({})).to_string();
                        calls.push(make_tool_call(
                            format!("call_gemini_{idx}"),
                            json_str_or_empty(fc, "name"),
                            args,
                        ));
                    });
                    (txts, rsns, calls)
                },
            )
        })
        .unwrap_or_default();
    let raw_finish = cand
        .and_then(|c| c.get("finishReason"))
        .and_then(Value::as_str)
        .unwrap_or("STOP");
    let mapped_finish = map_stop_reason(GEMINI_FINISH_MAP, raw_finish);
    let finish = mux::mux2(
        cmp::eq(mapped_finish, "content_filter"),
        "content_filter",
        mux::mux2(cmp::gt(tool_calls.len(), 0), "tool_calls", mapped_finish),
    );
    let model = body
        .get("modelVersion")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    build_canonical_chat(CanonicalRespFields {
        id: "gemini_v4".to_owned(),
        model,
        text: texts.join(""),
        reasoning: reasonings.join(""),
        refusal: String::new(),
        tool_calls,
        finish_reason: finish,
        usage: None,
    })
}

/// Normalize an upstream wire response from any supported protocol into canonical OpenAI Chat JSON.
pub fn normalize_upstream_response(upstream: WireProtocol, body: Value) -> Value {
    lut::lookup_unique(RESPONSE_NORMALIZERS, |(p, _)| cmp::eq(*p, upstream))
        .map(|(_, f)| f(body.clone()))
        .unwrap_or(body)
}
