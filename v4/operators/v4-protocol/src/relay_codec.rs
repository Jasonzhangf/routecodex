// @chip:circuit-pure
//! Canonical request IR and 4-protocol relay normalizers/projectors.

use crate::chat_settle::{insert_if_present, is_non_empty_str};
use crate::proto_tables::{
    extract_text_from_parts, json_str_or_empty, put_non_null, WireProtocol,
};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone)]
pub(crate) struct CanonicalMsg {
    pub(crate) role: String,
    pub(crate) text: String,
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
                .map(|m| CanonicalMsg {
                    role: m.get("role").and_then(Value::as_str).unwrap_or("user").to_owned(),
                    text: extract_text_from_parts(m.get("content")),
                    tool_calls: m.get("tool_calls").and_then(Value::as_array).cloned().unwrap_or_default(),
                    tool_call_id: m.get("tool_call_id").and_then(Value::as_str).map(str::to_owned),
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
    let fco_msg = CanonicalMsg {
        role: "tool".to_owned(),
        text: json_str_or_empty(item, "output"),
        tool_calls: Vec::new(),
        tool_call_id: item.get("call_id").and_then(Value::as_str).map(str::to_owned),
    };
    let regular = CanonicalMsg {
        role: item.get("role").and_then(Value::as_str).unwrap_or("user").to_owned(),
        text: extract_text_from_parts(item.get("content")),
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
    let text = blocks
        .map(|arr| {
            arr.iter()
                .filter_map(|b| {
                    let btype = b.get("type").and_then(Value::as_str).unwrap_or("text");
                    let keep = logic::or(cmp::eq(btype, "text"), cmp::eq(btype, "tool_result"));
                    mux::gate_opt(keep, ()).and_then(|_| b.get("text").or_else(|| b.get("content")).and_then(Value::as_str))
                })
                .collect::<Vec<&str>>()
                .join("")
        })
        .unwrap_or_else(|| extract_text_from_parts(content));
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
    CanonicalMsg { role, text, tool_calls, tool_call_id }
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
                    let role = mux::mux2(cmp::eq(raw_role, "model"), "assistant", raw_role);
                    let tool_calls = c
                        .get("parts")
                        .and_then(Value::as_array)
                        .map(|ps| {
                            ps.iter()
                                .enumerate()
                                .filter_map(|(idx, p)| {
                                    p.get("functionCall").map(|fc| {
                                        let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                                        json!({
                                            "id": format!("call_gemini_{idx}"),
                                            "type": "function",
                                            "function": {
                                                "name": json_str_or_empty(fc, "name"),
                                                "arguments": args.to_string()
                                            }
                                        })
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    CanonicalMsg {
                        role: role.to_owned(),
                        text: extract_text_from_parts(c.get("parts")),
                        tool_calls,
                        tool_call_id: None,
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

fn emit_chat(req: &CanonicalReq) -> Value {
    let mut messages: Vec<Value> = req
        .system
        .iter()
        .map(|s| json!({ "role": "system", "content": s }))
        .collect();
    messages.extend(req.messages.iter().map(|m| {
        let mut obj = Map::new();
        obj.insert("role".to_owned(), json!(m.role));
        let null_content = logic::and(m.text.is_empty(), cmp::gt(m.tool_calls.len(), 0));
        obj.insert("content".to_owned(), mux::mux2_owned(null_content, Value::Null, json!(m.text)));
        insert_if_present(&mut obj, "tool_calls", mux::gate_opt(cmp::gt(m.tool_calls.len(), 0), json!(m.tool_calls)));
        insert_if_present(&mut obj, "tool_call_id", m.tool_call_id.as_ref().map(|id| json!(id)));
        Value::Object(obj)
    }));
    let tools: Vec<Value> = req
        .tools
        .iter()
        .map(|t| json!({ "type": "function", "function": t }))
        .collect();
    let mut out = Map::new();
    out.insert("model".to_owned(), json!(req.model));
    out.insert("messages".to_owned(), Value::Array(messages));
    insert_if_present(&mut out, "tools", mux::gate_opt(cmp::gt(tools.len(), 0), Value::Array(tools)));
    put_non_null(&mut out, "temperature", req.temperature.clone());
    put_non_null(&mut out, "max_tokens", req.max_tokens.clone());
    insert_if_present(&mut out, "stream", mux::gate_opt(req.stream, json!(true)));
    Value::Object(out)
}

fn emit_responses(req: &CanonicalReq) -> Value {
    let input: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| cmp::ne(m.role.as_str(), "system"))
        .map(|m| {
            let tool_out = json!({
                "type": "function_call_output",
                "call_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                "output": m.text
            });
            let text_item = json!({ "role": m.role, "content": [{ "type": "input_text", "text": m.text }] });
            mux::mux2_owned(cmp::eq(m.role.as_str(), "tool"), tool_out, text_item)
        })
        .collect();
    let sys_from_msgs = req
        .messages
        .iter()
        .filter(|m| cmp::eq(m.role.as_str(), "system"))
        .map(|m| m.text.as_str())
        .collect::<Vec<&str>>()
        .join("\n");
    let instructions = req
        .system
        .clone()
        .or_else(|| mux::gate_opt(is_non_empty_str(&sys_from_msgs), sys_from_msgs));
    let mut out = Map::new();
    out.insert("model".to_owned(), json!(req.model));
    insert_if_present(&mut out, "instructions", instructions.map(Value::String));
    out.insert("input".to_owned(), Value::Array(input));
    insert_if_present(&mut out, "tools", mux::gate_opt(cmp::gt(req.tools.len(), 0), Value::Array(req.tools.clone())));
    put_non_null(&mut out, "temperature", req.temperature.clone());
    put_non_null(&mut out, "max_output_tokens", req.max_tokens.clone());
    insert_if_present(&mut out, "stream", mux::gate_opt(req.stream, json!(true)));
    Value::Object(out)
}

fn emit_anthropic(req: &CanonicalReq) -> Value {
    let msgs: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| cmp::ne(m.role.as_str(), "system"))
        .map(|m| {
            let role = mux::mux2(cmp::eq(m.role.as_str(), "assistant"), "assistant", "user");
            json!({ "role": role, "content": [{ "type": "text", "text": m.text }] })
        })
        .collect();
    let tools: Vec<Value> = req
        .tools
        .iter()
        .map(|t| {
            json!({
                "name": json_str_or_empty(t, "name"),
                "description": t.get("description").cloned().unwrap_or_else(|| json!("")),
                "input_schema": t.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object" }))
            })
        })
        .collect();
    let mut out = Map::new();
    out.insert("model".to_owned(), json!(req.model));
    out.insert("max_tokens".to_owned(), req.max_tokens.clone().unwrap_or_else(|| json!(1024)));
    insert_if_present(&mut out, "system", req.system.clone().map(Value::String));
    out.insert("messages".to_owned(), Value::Array(msgs));
    insert_if_present(&mut out, "tools", mux::gate_opt(cmp::gt(tools.len(), 0), Value::Array(tools)));
    put_non_null(&mut out, "temperature", req.temperature.clone());
    insert_if_present(&mut out, "stream", mux::gate_opt(req.stream, json!(true)));
    Value::Object(out)
}

fn emit_gemini(req: &CanonicalReq) -> Value {
    let contents: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| cmp::ne(m.role.as_str(), "system"))
        .map(|m| {
            let role = mux::mux2(cmp::eq(m.role.as_str(), "assistant"), "model", "user");
            json!({ "role": role, "parts": [{ "text": m.text }] })
        })
        .collect();
    let mut gen_cfg = Map::new();
    put_non_null(&mut gen_cfg, "temperature", req.temperature.clone());
    put_non_null(&mut gen_cfg, "maxOutputTokens", req.max_tokens.clone());
    let mut out = Map::new();
    insert_if_present(
        &mut out,
        "systemInstruction",
        req.system.as_ref().map(|s| json!({ "parts": [{ "text": s }] })),
    );
    out.insert("contents".to_owned(), Value::Array(contents));
    insert_if_present(
        &mut out,
        "tools",
        mux::gate_opt(cmp::gt(req.tools.len(), 0), json!([{ "functionDeclarations": req.tools }])),
    );
    insert_if_present(
        &mut out,
        "generationConfig",
        mux::gate_opt(cmp::gt(gen_cfg.len(), 0), Value::Object(gen_cfg)),
    );
    Value::Object(out)
}
