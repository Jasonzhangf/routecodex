// @chip:circuit-pure
//! Canonical request IR and 4-protocol relay normalizers/projectors with
//! multi-part content (`text`, `image_url`, `input_text`, `input_image`,
//! `image`, `inlineData`) and tool call/result fidelity.

use crate::chat_settle::is_non_empty_str;
use crate::content_parts::{
    extract_gemini_tool_response_text, join_canonical_text, parse_canonical_parts, CanonicalPart,
};
use crate::proto_tables::{
    extract_text_from_parts, json_str_or_empty, put_non_null, WireProtocol,
};
use crate::relay_emit::{emit_anthropic, emit_chat, emit_gemini, emit_responses};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone)]
pub(crate) struct CanonicalMsg {
    pub(crate) role: String,
    pub(crate) text: String,
    pub(crate) parts: Vec<CanonicalPart>,
    pub(crate) tool_calls: Vec<Value>,
    pub(crate) tool_call_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CanonicalReq {
    pub(crate) system: Option<String>,
    pub(crate) messages: Vec<CanonicalMsg>,
    pub(crate) tools: Vec<Value>,
    pub(crate) temperature: Option<Value>,
    pub(crate) max_tokens: Option<Value>,
    pub(crate) stream: bool,
    pub(crate) model: String,
}

type NormalizerFn = fn(&Value, &str) -> CanonicalReq;
type ProjectorFn = fn(&CanonicalReq) -> Value;

const NORMALIZERS: &[(WireProtocol, NormalizerFn)] = &[
    (WireProtocol::OpenAiChat, norm_chat),
    (WireProtocol::OpenAiResponses, norm_responses),
    (WireProtocol::AnthropicMessages, norm_anthropic),
    (WireProtocol::GeminiChat, norm_gemini),
];

const PROJECTORS: &[(WireProtocol, ProjectorFn)] = &[
    (WireProtocol::OpenAiChat, emit_chat),
    (WireProtocol::OpenAiResponses, emit_responses),
    (WireProtocol::AnthropicMessages, emit_anthropic),
    (WireProtocol::GeminiChat, emit_gemini),
];

pub(crate) fn relay_project(
    entry: WireProtocol,
    target: WireProtocol,
    body: &Value,
    model: &str,
) -> Result<Value, String> {
    let (_, norm_fn) =
        lut::lookup_unique(NORMALIZERS, |(p, _)| cmp::eq(*p, entry)).map_err(str::to_owned)?;
    let (_, emit_fn) =
        lut::lookup_unique(PROJECTORS, |(p, _)| cmp::eq(*p, target)).map_err(str::to_owned)?;
    let canonical = norm_fn(body, model);
    Ok(emit_fn(&canonical))
}

fn normalize_tool_def(tool: &Value) -> Value {
    let fn_obj = tool.get("function").unwrap_or(tool);
    let desc = fn_obj.get("description").cloned();
    let params = fn_obj
        .get("parameters")
        .or_else(|| fn_obj.get("input_schema"))
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    let mut out = Map::new();
    out.insert("name".to_owned(), json!(json_str_or_empty(fn_obj, "name")));
    put_non_null(&mut out, "description", desc);
    out.insert("parameters".to_owned(), params);
    Value::Object(out)
}

fn map_tools(arr: Option<&Vec<Value>>) -> Vec<Value> {
    arr.map(|items| items.iter().map(normalize_tool_def).collect())
        .unwrap_or_default()
}

fn norm_chat(body: &Value, model: &str) -> CanonicalReq {
    let messages: Vec<CanonicalMsg> = body
        .get("messages")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|m| {
                    let parts = parse_canonical_parts(m.get("content"));
                    let text = join_canonical_text(&parts);
                    CanonicalMsg {
                        role: m.get("role").and_then(Value::as_str).unwrap_or("user").to_owned(),
                        text,
                        parts,
                        tool_calls: m.get("tool_calls").and_then(Value::as_array).cloned().unwrap_or_default(),
                        tool_call_id: m.get("tool_call_id").and_then(Value::as_str).map(str::to_owned),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    CanonicalReq {
        system: None,
        messages,
        tools: map_tools(body.get("tools").and_then(Value::as_array)),
        temperature: body.get("temperature").cloned(),
        max_tokens: body.get("max_tokens").or_else(|| body.get("max_completion_tokens")).cloned(),
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        model: model.to_owned(),
    }
}

fn norm_responses_item(item: &Value) -> CanonicalMsg {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("message");
    let fc_msg = CanonicalMsg {
        role: "assistant".to_owned(),
        text: String::new(),
        parts: Vec::new(),
        tool_calls: vec![json!({
            "id": item.get("call_id").or_else(|| item.get("id")).and_then(Value::as_str).unwrap_or("call_0"),
            "type": "function",
            "function": {
                "name": json_str_or_empty(item, "name"),
                "arguments": item.get("arguments").and_then(Value::as_str).unwrap_or("{}")
            }
        })],
        tool_call_id: None,
    };
    let output_text = item
        .get("output")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .unwrap_or_default();
    let fco_msg = CanonicalMsg {
        role: "tool".to_owned(),
        text: output_text,
        parts: Vec::new(),
        tool_calls: Vec::new(),
        tool_call_id: item.get("call_id").and_then(Value::as_str).map(str::to_owned),
    };
    let reg_parts = parse_canonical_parts(item.get("content"));
    let reg_text = join_canonical_text(&reg_parts);
    let regular = CanonicalMsg {
        role: item.get("role").and_then(Value::as_str).unwrap_or("user").to_owned(),
        text: reg_text,
        parts: reg_parts,
        tool_calls: Vec::new(),
        tool_call_id: None,
    };
    mux::mux2_owned(
        cmp::eq(kind, "function_call"),
        fc_msg,
        mux::mux2_owned(cmp::eq(kind, "function_call_output"), fco_msg, regular),
    )
}

fn norm_responses(body: &Value, model: &str) -> CanonicalReq {
    let from_str = body.get("input").and_then(Value::as_str).map(|s| {
        vec![CanonicalMsg {
            role: "user".to_owned(),
            text: s.to_owned(),
            parts: vec![CanonicalPart::text(s.to_owned())],
            tool_calls: Vec::new(),
            tool_call_id: None,
        }]
    });
    let from_arr = body
        .get("input")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(norm_responses_item).collect());
    CanonicalReq {
        system: body.get("instructions").and_then(Value::as_str).map(str::to_owned),
        messages: from_str.or(from_arr).unwrap_or_default(),
        tools: map_tools(body.get("tools").and_then(Value::as_array)),
        temperature: body.get("temperature").cloned(),
        max_tokens: body.get("max_output_tokens").cloned(),
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        model: model.to_owned(),
    }
}

fn norm_anthropic_msg(msg: &Value) -> CanonicalMsg {
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("user").to_owned();
    let content = msg.get("content");
    let blocks = content.and_then(Value::as_array);
    let parts = blocks
        .map(|arr| {
            arr.iter().fold(Vec::new(), |mut acc, b| {
                let btype = b.get("type").and_then(Value::as_str).unwrap_or("text");
                let is_tr = cmp::eq(btype, "tool_result");
                mux::gate_opt(is_tr, ()).into_iter().for_each(|()| {
                    let tr_text = extract_text_from_parts(b.get("content"));
                    let () = mux::gate_opt(is_non_empty_str(&tr_text), ()).map_or((), |()| {
                        acc.push(CanonicalPart::text(tr_text));
                    });
                });
                mux::gate_opt(logic::not(logic::or(is_tr, cmp::eq(btype, "tool_use"))), ())
                    .into_iter()
                    .for_each(|()| {
                        acc.extend(parse_canonical_parts(Some(&Value::Array(vec![b.clone()]))));
                    });
                acc
            })
        })
        .unwrap_or_else(|| parse_canonical_parts(content));
    let text = join_canonical_text(&parts);
    let tool_calls = blocks
        .map(|arr| {
            arr.iter()
                .filter(|b| cmp::eq(b.get("type").and_then(Value::as_str), Some("tool_use")))
                .map(|b| {
                    let args = b.get("input").cloned().unwrap_or_else(|| json!({}));
                    json!({
                        "id": json_str_or_empty(b, "id"),
                        "type": "function",
                        "function": { "name": json_str_or_empty(b, "name"), "arguments": args.to_string() }
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let tool_call_id = blocks.and_then(|arr| {
        arr.iter()
            .filter_map(|b| {
                let is_tr = cmp::eq(b.get("type").and_then(Value::as_str), Some("tool_result"));
                mux::gate_opt(is_tr, ())
                    .and_then(|_| b.get("tool_use_id").and_then(Value::as_str))
                    .map(str::to_owned)
            })
            .next()
    });
    let resolved_role = mux::mux2_owned(
        logic::and(cmp::is_some(&tool_call_id), cmp::eq(role.as_str(), "user")),
        "tool".to_owned(),
        role,
    );
    CanonicalMsg { role: resolved_role, text, parts, tool_calls, tool_call_id }
}

fn norm_anthropic(body: &Value, model: &str) -> CanonicalReq {
    let sys_text = extract_text_from_parts(body.get("system"));
    CanonicalReq {
        system: mux::gate_opt(is_non_empty_str(&sys_text), sys_text),
        messages: body
            .get("messages")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(norm_anthropic_msg).collect())
            .unwrap_or_default(),
        tools: map_tools(body.get("tools").and_then(Value::as_array)),
        temperature: body.get("temperature").cloned(),
        max_tokens: body.get("max_tokens").cloned(),
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        model: model.to_owned(),
    }
}

fn norm_gemini(body: &Value, model: &str) -> CanonicalReq {
    let sys = body
        .get("systemInstruction")
        .map(|s| extract_text_from_parts(s.get("parts")))
        .filter(|s| is_non_empty_str(s));
    let messages = body
        .get("contents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    let raw_role = c.get("role").and_then(Value::as_str).unwrap_or("user");
                    let ps_opt = c.get("parts").and_then(Value::as_array);
                    let mut parts = parse_canonical_parts(c.get("parts"));
                    let (tool_calls, tool_resp) = ps_opt
                        .map(|ps| {
                            ps.iter().enumerate().fold(
                                (Vec::new(), None::<(String, String)>),
                                |(mut calls, resp_acc), (idx, p)| {
                                    p.get("functionCall").into_iter().for_each(|fc| {
                                        let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                                        calls.push(json!({
                                            "id": format!("call_gemini_{idx}"),
                                            "type": "function",
                                            "function": { "name": json_str_or_empty(fc, "name"), "arguments": args.to_string() }
                                        }));
                                    });
                                    let next_resp = resp_acc.or_else(|| extract_gemini_tool_response_text(p));
                                    (calls, next_resp)
                                },
                            )
                        })
                        .unwrap_or_default();
                    tool_resp.as_ref().into_iter().for_each(|(_, rtxt)| {
                        parts.push(CanonicalPart::text(rtxt.clone()));
                    });
                    let text = join_canonical_text(&parts);
                    let has_resp = cmp::is_some(&tool_resp);
                    let base_role = mux::mux2(cmp::eq(raw_role, "model"), "assistant", raw_role);
                    let role = mux::mux2(has_resp, "tool", base_role);
                    CanonicalMsg {
                        role: role.to_owned(),
                        text,
                        parts,
                        tool_calls,
                        tool_call_id: tool_resp.map(|(name, _)| name),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let tools = map_tools(
        body.get("tools")
            .and_then(Value::as_array)
            .and_then(|t| t.first())
            .and_then(|first| first.get("functionDeclarations"))
            .and_then(Value::as_array),
    );
    let gen = body.get("generationConfig");
    CanonicalReq {
        system: sys,
        messages,
        tools,
        temperature: gen.and_then(|g| g.get("temperature")).cloned(),
        max_tokens: gen.and_then(|g| g.get("maxOutputTokens")).cloned(),
        stream: false,
        model: model.to_owned(),
    }
}
