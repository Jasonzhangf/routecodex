//! Responses client response outbound projection.
//!
//! Canonical Responses response -> client JSON body or Responses SSE client
//! frame stream (progress `response.created` / `response.in_progress`, item
//! done, and terminal frame). Transport-level attempt budget sealing stays in
//! runtime; this module owns the protocol JSON and frame content only.

use crate::registry::embedded_protocol_ir;
use crate::types::ProtocolId;
use routecodex_v3_config::table_fsm;
use routecodex_v3_config::table_fsm::l0_chips::{eval_slice_flag_pla, V3L0FlagPlaRow};
use serde_json::{json, Map, Value};

const RESPONSES_PROGRESS_TOOL_CALL_TYPES: &[(&str, bool)] = &[
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_call", true),
    ("tool_search_call", true),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3ResponsesClientMessagePartProgressAction {
    EmitTextDeltaAndDone,
    EmitEmptyTextPartDone,
    SkipPart,
}

// @table:decisions object=ResponsesClientMessagePartProgress module=responses-relay
const RESPONSES_CLIENT_MESSAGE_PART_PROGRESS_TABLE: &[V3L0FlagPlaRow<
    V3ResponsesClientMessagePartProgressAction,
>] = &[
    (
        &[Some(true), Some(true)],
        V3ResponsesClientMessagePartProgressAction::EmitTextDeltaAndDone,
    ),
    (
        &[Some(true), Some(false)],
        V3ResponsesClientMessagePartProgressAction::EmitEmptyTextPartDone,
    ),
    (
        &[Some(false), Some(false)],
        V3ResponsesClientMessagePartProgressAction::SkipPart,
    ),
    (
        &[Some(false), Some(true)],
        V3ResponsesClientMessagePartProgressAction::SkipPart,
    ),
];

fn resolve_v3_responses_client_message_part_progress_action(
    is_output_text: bool,
    has_non_empty_text: bool,
) -> V3ResponsesClientMessagePartProgressAction {
    eval_slice_flag_pla(
        RESPONSES_CLIENT_MESSAGE_PART_PROGRESS_TABLE,
        &[is_output_text, has_non_empty_text],
        "Responses client message part progress facts do not match any table row",
    )
    .expect("ResponsesClientMessagePartProgress table must cover all boolean combinations")
}

/// 客户端响应 id 剥离唯一入口：把 Responses body 中顶层 `id`（或嵌套
/// `response.id`）替换为空串。JSON 路径与 SSE data 帧共用，返回是否改写。
pub fn strip_v3_response_id_from_json_body(body: &mut Value) -> bool {
    let mut changed = false;
    if let Some(object) = body.as_object_mut() {
        if object
            .get("id")
            .is_some_and(|id| !id.as_str().unwrap_or("").is_empty())
        {
            object.insert("id".to_string(), Value::String(String::new()));
            changed = true;
        }
        if let Some(response) = object.get_mut("response").and_then(Value::as_object_mut) {
            if response
                .get("id")
                .is_some_and(|id| !id.as_str().unwrap_or("").is_empty())
            {
                response.insert("id".to_string(), Value::String(String::new()));
                changed = true;
            }
        }
    }
    changed
}

/// Responses 客户端 JSON 响应 body：按服务配置剥离响应 id 后原样返回
/// canonical 终态响应。
pub fn project_v3_responses_client_json_body(
    mut finalized_response: Value,
    strip_client_response_id: bool,
) -> Value {
    if strip_client_response_id {
        strip_v3_response_id_from_json_body(&mut finalized_response);
    }
    finalized_response
}

pub fn project_v3_responses_client_event_output_item_done_item(item: &Value) -> Value {
    if item.get("type").and_then(Value::as_str) != Some("output_text") {
        return item.clone();
    }
    let mut content_part = item.clone();
    if let Some(text) = content_part.get_mut("text") {
        if !text.is_string() {
            *text = Value::String(text.to_string());
        }
    }
    if let Some(object) = content_part.as_object_mut() {
        object.remove("id");
    }
    let mut projected = json!({
        "type": "message",
        "role": "assistant",
        "content": [content_part],
    });
    if let Some(id) = item.get("id").cloned() {
        projected["id"] = id;
    }
    projected
}

/// `response.created`/`response.in_progress` 的响应快照：保留 provider 身份
/// 与模型字段，但按 Responses 协议把状态固定为 `in_progress`、清空 output
/// （此刻尚未产生任何输出条目），并清掉只在终态成立的字段。禁止在
/// in-progress 帧里携带终态 status、最终 output、usage 或 incomplete_details。
fn build_v3_responses_client_progress_response(response: &Value, response_id: &str) -> Value {
    let mut progress = response.clone();
    if let Some(object) = progress.as_object_mut() {
        object.insert("id".to_string(), Value::String(response_id.to_string()));
        object.insert(
            "status".to_string(),
            Value::String("in_progress".to_string()),
        );
        object.insert("output".to_string(), Value::Array(Vec::new()));
        // Candidate outcomes describe the terminal output positions. Defer
        // this business extension until a snapshot contains that output.
        object.remove("gemini_candidate_outcomes");
        object.insert("usage".to_string(), Value::Null);
        object.insert("incomplete_details".to_string(), Value::Null);
        object.remove("completed_at");
        object.remove("stop_details");
    }
    progress
}

/// SSE 事件级 completed/done 内嵌 response 的 item 表示投影：与
/// `output_item.done` 事件保持一致（output_text -> message 包裹），
/// 避免同一 SSE 流内同一 output 条目出现两种 client 语义。
pub fn project_v3_responses_client_completed_response(response: &Value) -> Result<Value, String> {
    response
        .as_object()
        .ok_or("Responses client response must be an object")?;
    let mut client_response = response.clone();
    if let Some(items) = response.get("output").and_then(Value::as_array) {
        let projected = items
            .iter()
            .map(project_v3_responses_client_event_output_item_done_item)
            .collect::<Vec<_>>();
        client_response
            .as_object_mut()
            .expect("validated response object")
            .insert("output".to_string(), Value::Array(projected));
    }
    normalize_v3_responses_response_via_protocol_ir(&client_response)
}

fn normalize_v3_responses_response_via_protocol_ir(payload: &Value) -> Result<Value, String> {
    if !payload.is_object() {
        return Err("protocol IR Responses response payload must be an object".to_string());
    }
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("protocol IR Responses response serialization failed: {error}"))?;
    let state = embedded_protocol_ir()
        .ok_or_else(|| "protocol IR embedded responses registry failed".to_string())?;
    let engine = state.engine();
    let output = match engine
        .decode_response(ProtocolId::Responses, &bytes)
        .and_then(|decoded| engine.encode_response(ProtocolId::Responses, decoded.value))
        .and_then(|encoded| encoded.to_bytes())
    {
        Ok(output) => output,
        Err(_) => {
            // Client/provided field-type validation is owned by existing
            // downstream typed validation; keep malformed payloads intact so
            // that validation still projects its declared typed failure instead
            // of being narrowed into an inbound decode error.
            return Ok(payload.clone());
        }
    };
    serde_json::from_slice(&output)
        .map_err(|error| format!("protocol IR Responses response output parse failed: {error}"))
}

pub fn materialize_v3_responses_terminal_usage(response: &mut Value) {
    let Some(object) = response.as_object_mut() else {
        return;
    };
    let usage = object
        .entry("usage".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !usage.is_object() {
        *usage = Value::Object(Map::new());
    }
    let usage = usage
        .as_object_mut()
        .expect("usage was normalized to an object");
    usage
        .entry("input_tokens".to_owned())
        .or_insert(Value::from(0));
    usage
        .entry("output_tokens".to_owned())
        .or_insert(Value::from(0));
    let input = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    usage
        .entry("total_tokens".to_owned())
        .or_insert(Value::from(input.saturating_add(output)));
}

pub fn build_v3_responses_client_sse_json_frame(event: &str, payload: &Value) -> Vec<u8> {
    let data =
        serde_json::to_string(payload).expect("serde_json::Value serialization must not fail");
    format!("event: {event}\ndata: {data}\n\n").into_bytes()
}

fn append_v3_responses_client_reasoning_progress_frames(
    frames: &mut Vec<Vec<u8>>,
    response_id: &str,
    output_index: usize,
    item: &Value,
    reasoning_progress_emitted: &mut bool,
) {
    if *reasoning_progress_emitted || item.get("type").and_then(Value::as_str) != Some("reasoning")
    {
        return;
    }
    let Some(reasoning) = item
        .get("summary")
        .and_then(Value::as_array)
        .and_then(|summary| {
            summary.iter().find_map(|part| {
                let text = part.get("text").and_then(Value::as_str)?;
                text.starts_with("调用工具 ").then_some(text)
            })
        })
    else {
        return;
    };
    *reasoning_progress_emitted = true;
    let item_id = item
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .unwrap_or("rcc_reason_tool_call");
    let added_item = json!({
        "id": item_id,
        "type": "reasoning",
        "status": "in_progress",
        "summary": []
    });
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.output_item.added",
        &json!({
            "type": "response.output_item.added",
            "response_id": response_id,
            "output_index": output_index,
            "item": added_item,
        }),
    ));
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.reasoning_summary_part.added",
        &json!({
            "type": "response.reasoning_summary_part.added",
            "response_id": response_id,
            "output_index": output_index,
            "item_id": item_id,
            "summary_index": 0,
            "part": {"type": "summary_text", "text": ""},
        }),
    ));
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.reasoning_summary_text.delta",
        &json!({
            "type": "response.reasoning_summary_text.delta",
            "response_id": response_id,
            "output_index": output_index,
            "item_id": item_id,
            "summary_index": 0,
            "delta": reasoning,
        }),
    ));
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.reasoning_summary_text.done",
        &json!({
            "type": "response.reasoning_summary_text.done",
            "response_id": response_id,
            "output_index": output_index,
            "item_id": item_id,
            "summary_index": 0,
            "text": reasoning,
        }),
    ));
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.reasoning_summary_part.done",
        &json!({
            "type": "response.reasoning_summary_part.done",
            "response_id": response_id,
            "output_index": output_index,
            "item_id": item_id,
            "summary_index": 0,
            "part": {"type": "summary_text", "text": reasoning},
        }),
    ));
}

fn append_v3_responses_client_message_progress_frames(
    frames: &mut Vec<Vec<u8>>,
    response_id: &str,
    output_index: usize,
    item: &Value,
) {
    if item.get("type").and_then(Value::as_str) != Some("message") {
        return;
    }
    let Some(content) = item.get("content").and_then(Value::as_array) else {
        return;
    };
    let has_any_output_text = content.iter().any(|part| {
        part.get("type").and_then(Value::as_str) == Some("output_text")
            && part.get("text").and_then(Value::as_str).is_some()
    });
    if !has_any_output_text {
        return;
    }
    let synthetic_item_id = format!("msg_{response_id}_{output_index}");
    let item_id = item
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .unwrap_or(synthetic_item_id.as_str());
    let role = item
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("assistant");
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.output_item.added",
        &json!({
            "type": "response.output_item.added",
            "response_id": response_id,
            "output_index": output_index,
            "item": {
                "id": item_id,
                "type": "message",
                "role": role,
                "status": "in_progress",
                "content": [],
            },
        }),
    ));
    for (content_index, part) in content.iter().enumerate() {
        let text = part.get("text").and_then(Value::as_str);
        let is_output_text =
            part.get("type").and_then(Value::as_str) == Some("output_text") && text.is_some();
        let has_non_empty_text = text.is_some_and(|value| !value.is_empty());
        match resolve_v3_responses_client_message_part_progress_action(
            is_output_text,
            has_non_empty_text,
        ) {
            V3ResponsesClientMessagePartProgressAction::SkipPart => continue,
            V3ResponsesClientMessagePartProgressAction::EmitTextDeltaAndDone => {
                let text_str = text.expect("text checked above");
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.content_part.added",
                    &json!({
                        "type": "response.content_part.added",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "part": {"type": "output_text", "text": ""},
                    }),
                ));
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.output_text.delta",
                    &json!({
                        "type": "response.output_text.delta",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "delta": text_str,
                    }),
                ));
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.output_text.done",
                    &json!({
                        "type": "response.output_text.done",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "text": text_str,
                    }),
                ));
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.content_part.done",
                    &json!({
                        "type": "response.content_part.done",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "part": part,
                    }),
                ));
            }
            V3ResponsesClientMessagePartProgressAction::EmitEmptyTextPartDone => {
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.content_part.added",
                    &json!({
                        "type": "response.content_part.added",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "part": {"type": "output_text", "text": ""},
                    }),
                ));
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.output_text.done",
                    &json!({
                        "type": "response.output_text.done",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "text": "",
                    }),
                ));
                frames.push(build_v3_responses_client_sse_json_frame(
                    "response.content_part.done",
                    &json!({
                        "type": "response.content_part.done",
                        "response_id": response_id,
                        "output_index": output_index,
                        "item_id": item_id,
                        "content_index": content_index,
                        "part": part,
                    }),
                ));
            }
        }
    }
}

fn append_v3_responses_client_function_call_progress_frames(
    frames: &mut Vec<Vec<u8>>,
    response_id: &str,
    output_index: usize,
    item: &Value,
) -> Result<(), String> {
    let item_type = item.get("type").and_then(Value::as_str);
    if !item_type.is_some_and(|item_type| {
        table_fsm::contains_key(RESPONSES_PROGRESS_TOOL_CALL_TYPES, item_type)
    }) {
        return Ok(());
    }
    let mut added_item = item.clone();
    if item_type == Some("function_call") && item.get("arguments").is_some() {
        if let Some(object) = added_item.as_object_mut() {
            object.insert("arguments".to_string(), Value::String(String::new()));
        }
    }
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.output_item.added",
        &json!({
            "type": "response.output_item.added",
            "response_id": response_id,
            "output_index": output_index,
            "item": added_item,
        }),
    ));
    if item_type != Some("function_call") {
        return Ok(());
    }
    let call_id = item
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            "Responses client projection function_call is missing call_id".to_string()
        })?;
    // Responses clients require the progress event's arguments field to be a
    // string. Preserve an imperfect provider tool call instead of converting
    // it into a 502: native string arguments pass through byte-for-byte;
    // structured arguments are deterministically encoded; an absent field is
    // kept absent without an invented parameter progress event. This does
    // not infer or alter tool fields or the command object.
    let arguments = match item.get("arguments") {
        Some(Value::String(arguments)) => arguments.clone(),
        Some(arguments @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string(arguments)
            .map_err(|error| {
                format!("Responses client projection function_call arguments failed: {error}")
            })?,
        Some(value) => value.to_string(),
        None => return Ok(()),
    };
    frames.push(build_v3_responses_client_sse_json_frame(
        "response.function_call_arguments.done",
        &json!({
            "type": "response.function_call_arguments.done",
            "response_id": response_id,
            "output_index": output_index,
            "call_id": call_id,
            "arguments": arguments,
        }),
    ));
    Ok(())
}

/// 客户端 SSE 帧投影结果：帧序列与终态帧下标。
#[derive(Debug, Clone, PartialEq)]
pub struct ResponsesClientSseProjection {
    pub response: Value,
    pub frames: Vec<Vec<u8>>,
    pub terminal_frame_index: usize,
}

/// 构造 Responses 客户端 SSE 帧序列：progress (`response.created` /
/// `response.in_progress`)、逐 output item 进度与 `output_item.done`，
/// 以及终态帧（`response.failed` / `response.incomplete` /
/// `response.in_progress` / `response.completed`）。
pub fn project_v3_responses_client_sse_frames(
    mut response: Value,
    strip_client_response_id: bool,
) -> Result<ResponsesClientSseProjection, String> {
    if strip_client_response_id {
        strip_v3_response_id_from_json_body(&mut response);
    }
    materialize_v3_responses_terminal_usage(&mut response);
    let status = response.get("status").and_then(Value::as_str);
    // response.incomplete 是 Responses 协议合法终态（max_output_tokens 截断 /
    // content_filter 触发）：必须按协议投影 response.created + output_item.done
    // （部分输出）+ response.incomplete，禁止把它映射成 response.failed 丢弃部分
    // 输出；只有 status=failed 才是失败终态。
    //
    // Responses 客户端帧序列与 Direct 路径/上游 provider 保持一致：协议没有
    // `response.done` 事件，Chat Completions 的 `[DONE]` 终止符也不属于 Responses。
    // A paused provider turn retains response.in_progress at the end of this
    // exchange; it must not acquire a fabricated response.completed event.
    // 不得向 Responses 客户端追加非协议帧。
    let failed = status == Some("failed");
    let mut frames = Vec::new();
    if !failed {
        if let Some(response_id) = response.get("id").and_then(Value::as_str) {
            // response.created/response.in_progress 承载“尚未产生输出”的响应快照：
            // 与上游 provider 和 Direct 路径一致，status 为 in_progress、output 为空。
            let progress_response =
                build_v3_responses_client_progress_response(&response, response_id);
            frames.push(build_v3_responses_client_sse_json_frame(
                "response.created",
                &json!({
                    "type": "response.created",
                    "response": progress_response,
                }),
            ));
            frames.push(build_v3_responses_client_sse_json_frame(
                "response.in_progress",
                &json!({
                    "type": "response.in_progress",
                    "response": progress_response,
                }),
            ));
            if let Some(output) = response.get("output").and_then(Value::as_array) {
                let mut reasoning_progress_emitted = false;
                for (index, item) in output.iter().enumerate() {
                    let projected_item =
                        project_v3_responses_client_event_output_item_done_item(item);
                    append_v3_responses_client_reasoning_progress_frames(
                        &mut frames,
                        response_id,
                        index,
                        &projected_item,
                        &mut reasoning_progress_emitted,
                    );
                    append_v3_responses_client_message_progress_frames(
                        &mut frames,
                        response_id,
                        index,
                        &projected_item,
                    );
                    append_v3_responses_client_function_call_progress_frames(
                        &mut frames,
                        response_id,
                        index,
                        &projected_item,
                    )?;
                    frames.push(build_v3_responses_client_sse_json_frame(
                        "response.output_item.done",
                        &json!({
                            "type": "response.output_item.done",
                            "response_id": response_id,
                            "output_index": index,
                            "item": projected_item,
                        }),
                    ));
                }
            }
        }
    }

    let terminal_frame_index = if failed {
        frames.push(build_v3_responses_client_sse_json_frame(
            "response.failed",
            &json!({
                "type": "response.failed",
                "response": response,
            }),
        ));
        frames.len() - 1
    } else {
        let terminal_response = project_v3_responses_client_completed_response(&response)?;
        let terminal_event = match status {
            Some("incomplete") => "response.incomplete",
            Some("in_progress") => "response.in_progress",
            _ => "response.completed",
        };
        frames.push(build_v3_responses_client_sse_json_frame(
            terminal_event,
            &json!({
                "type": terminal_event,
                "response": terminal_response,
            }),
        ));
        frames.len() - 1
    };
    Ok(ResponsesClientSseProjection {
        response,
        frames,
        terminal_frame_index,
    })
}
