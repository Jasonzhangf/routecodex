// @chip:circuit-pure
//! 4-protocol canonical request emitters (`emit_chat`, `emit_responses`,
//! `emit_anthropic`, `emit_gemini`).

use crate::chat_settle::{insert_if_present, is_non_empty_str};
use crate::content_parts::{parts_contain_image, project_parts};
use crate::proto_tables::{json_str_or_empty, put_non_null, WireProtocol};
use crate::relay_codec::CanonicalReq;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Map, Value};

fn parse_tool_call_args(tc: &Value) -> Value {
    let fn_obj = tc.get("function").unwrap_or(tc);
    fn_obj
        .get("arguments")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| json!({}))
}

pub(crate) fn emit_chat(req: &CanonicalReq) -> Value {
    let mut messages: Vec<Value> = req
        .system
        .iter()
        .map(|s| json!({ "role": "system", "content": s }))
        .collect();
    messages.extend(req.messages.iter().map(|m| {
        let mut obj = Map::new();
        obj.insert("role".to_owned(), json!(m.role));
        let has_img = parts_contain_image(&m.parts);
        let null_content = logic::and(m.text.is_empty(), cmp::gt(m.tool_calls.len(), 0));
        let content = mux::mux2_lazy(
            has_img,
            &m.parts,
            |ps| Value::Array(project_parts(ps, WireProtocol::OpenAiChat)),
            |_| mux::mux2_owned(null_content, Value::Null, json!(m.text)),
        );
        obj.insert("content".to_owned(), content);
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

pub(crate) fn emit_responses(req: &CanonicalReq) -> Value {
    let input: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| cmp::ne(m.role.as_str(), "system"))
        .flat_map(|m| {
            let is_tool = cmp::eq(m.role.as_str(), "tool");
            let mut items: Vec<Value> = Vec::new();
            mux::gate_opt(is_tool, ()).into_iter().for_each(|()| {
                items.push(json!({
                    "type": "function_call_output",
                    "call_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                    "output": m.text
                }));
            });
            mux::gate_opt(logic::not(is_tool), ()).into_iter().for_each(|()| {
                let has_img = parts_contain_image(&m.parts);
                let content = mux::mux2_lazy(
                    has_img,
                    &m.parts,
                    |ps| project_parts(ps, WireProtocol::OpenAiResponses),
                    |_| vec![json!({ "type": "input_text", "text": m.text })],
                );
                let show_msg = logic::or3(has_img, is_non_empty_str(&m.text), m.tool_calls.is_empty());
                mux::gate_opt(show_msg, ()).into_iter().for_each(|()| {
                    items.push(json!({ "role": m.role, "content": content }));
                });
                items.extend(m.tool_calls.iter().map(|tc| {
                    let fn_obj = tc.get("function").unwrap_or(tc);
                    json!({
                        "type": "function_call",
                        "call_id": json_str_or_empty(tc, "id"),
                        "name": json_str_or_empty(fn_obj, "name"),
                        "arguments": fn_obj.get("arguments").and_then(Value::as_str).unwrap_or("{}")
                    })
                }));
            });
            items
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

pub(crate) fn emit_anthropic(req: &CanonicalReq) -> Value {
    let msgs: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| cmp::ne(m.role.as_str(), "system"))
        .map(|m| {
            let role = mux::mux2(cmp::eq(m.role.as_str(), "assistant"), "assistant", "user");
            let is_tool = cmp::eq(m.role.as_str(), "tool");
            let mut blocks: Vec<Value> = mux::gate_opt(is_tool, ())
                .map(|_| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                        "content": m.text
                    })
                })
                .into_iter()
                .collect();
            mux::gate_opt(logic::not(is_tool), ()).into_iter().for_each(|()| {
                let has_img = parts_contain_image(&m.parts);
                mux::gate_opt(has_img, ()).into_iter().for_each(|()| {
                    blocks.extend(project_parts(&m.parts, WireProtocol::AnthropicMessages));
                });
                mux::gate_opt(logic::and(logic::not(has_img), is_non_empty_str(&m.text)), ())
                    .into_iter()
                    .for_each(|()| {
                        blocks.push(json!({ "type": "text", "text": m.text }));
                    });
                blocks.extend(m.tool_calls.iter().map(|tc| {
                    let fn_obj = tc.get("function").unwrap_or(tc);
                    json!({
                        "type": "tool_use",
                        "id": json_str_or_empty(tc, "id"),
                        "name": json_str_or_empty(fn_obj, "name"),
                        "input": parse_tool_call_args(tc)
                    })
                }));
            });
            json!({ "role": role, "content": blocks })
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

pub(crate) fn emit_gemini(req: &CanonicalReq) -> Value {
    let contents: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| cmp::ne(m.role.as_str(), "system"))
        .map(|m| {
            let role = mux::mux2(cmp::eq(m.role.as_str(), "assistant"), "model", "user");
            let is_tool = cmp::eq(m.role.as_str(), "tool");
            let mut parts: Vec<Value> = mux::gate_opt(is_tool, ())
                .map(|_| {
                    json!({
                        "functionResponse": {
                            "name": m.tool_call_id.as_deref().unwrap_or("tool"),
                            "response": { "result": m.text }
                        }
                    })
                })
                .into_iter()
                .collect();
            mux::gate_opt(logic::not(is_tool), ()).into_iter().for_each(|()| {
                let has_img = parts_contain_image(&m.parts);
                mux::gate_opt(has_img, ()).into_iter().for_each(|()| {
                    parts.extend(project_parts(&m.parts, WireProtocol::GeminiChat));
                });
                mux::gate_opt(logic::and(logic::not(has_img), is_non_empty_str(&m.text)), ())
                    .into_iter()
                    .for_each(|()| {
                        parts.push(json!({ "text": m.text }));
                    });
                parts.extend(m.tool_calls.iter().map(|tc| {
                    let fn_obj = tc.get("function").unwrap_or(tc);
                    json!({
                        "functionCall": {
                            "name": json_str_or_empty(fn_obj, "name"),
                            "args": parse_tool_call_args(tc)
                        }
                    })
                }));
            });
            json!({ "role": role, "parts": parts })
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
