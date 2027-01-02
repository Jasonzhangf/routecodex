// @chip:circuit-pure
//! Upstream SSE chunk decoders for OpenAI Chat, Responses, Anthropic, and Gemini.

use crate::chat_settle::is_non_empty_str;
use crate::proto_tables::json_str_or_empty;
use crate::resp_norm::{map_stop_reason, ANTHROPIC_STOP_MAP, GEMINI_FINISH_MAP};
use crate::stream_translate::{non_empty_owned, push_meta_delta, CanonicalDelta, DecodeState};
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Value};

pub(crate) fn decode_chat_chunk(
    _st: &mut DecodeState,
    _ev: Option<&str>,
    chunk: &Value,
) -> Vec<CanonicalDelta> {
    let mut out = Vec::new();
    push_meta_delta(&mut out, chunk);
    chunk
        .get("usage")
        .filter(|v| v.is_object())
        .into_iter()
        .for_each(|u| {
            out.push(CanonicalDelta {
                usage: Some(u.clone()),
                ..CanonicalDelta::default()
            });
        });
    let choice = chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first());
    let delta = choice.and_then(|c| c.get("delta"));
    let reasoning = delta.and_then(|d| {
        non_empty_owned(d.get("reasoning_content").or_else(|| d.get("reasoning")))
    });
    let text = delta.and_then(|d| non_empty_owned(d.get("content")));
    let refusal = delta.and_then(|d| non_empty_owned(d.get("refusal")));
    let has_textish = logic::or(
        cmp::is_some(&reasoning),
        logic::or(cmp::is_some(&text), cmp::is_some(&refusal)),
    );
    let () = mux::gate_opt(has_textish, ()).map_or((), |()| {
        out.push(CanonicalDelta {
            reasoning,
            text,
            refusal,
            ..CanonicalDelta::default()
        });
    });
    delta
        .and_then(|d| d.get("tool_calls"))
        .and_then(Value::as_array)
        .into_iter()
        .for_each(|calls| {
            calls.iter().for_each(|tc| {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let func = tc.get("function");
                let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
                let name = func
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                mux::gate_opt(logic::or(is_non_empty_str(id), is_non_empty_str(name)), ())
                    .into_iter()
                    .for_each(|()| {
                        out.push(CanonicalDelta {
                            tool_start: Some((idx, id.to_owned(), name.to_owned())),
                            ..CanonicalDelta::default()
                        });
                    });
                func.and_then(|f| non_empty_owned(f.get("arguments")))
                    .into_iter()
                    .for_each(|args| {
                        out.push(CanonicalDelta {
                            tool_args: Some((idx, args)),
                            ..CanonicalDelta::default()
                        });
                    });
            });
        });
    choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .into_iter()
        .for_each(|r| {
            out.push(CanonicalDelta {
                finish: Some(r.to_owned()),
                ..CanonicalDelta::default()
            });
        });
    out
}

pub(crate) fn decode_responses_chunk(
    st: &mut DecodeState,
    ev_name: Option<&str>,
    chunk: &Value,
) -> Vec<CanonicalDelta> {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(ev_name)
        .unwrap_or("");
    let mut out = Vec::new();
    chunk
        .get("response")
        .into_iter()
        .for_each(|resp| push_meta_delta(&mut out, resp));
    mux::gate_opt(
        logic::or(
            cmp::eq(ev, "response.reasoning_summary_text.delta"),
            cmp::eq(ev, "response.reasoning_text.delta"),
        ),
        (),
    )
    .and_then(|()| non_empty_owned(chunk.get("delta")))
    .into_iter()
    .for_each(|d| {
        out.push(CanonicalDelta {
            reasoning: Some(d),
            ..CanonicalDelta::default()
        });
    });
    mux::gate_opt(cmp::eq(ev, "response.output_text.delta"), ())
        .and_then(|()| non_empty_owned(chunk.get("delta")))
        .into_iter()
        .for_each(|d| {
            out.push(CanonicalDelta {
                text: Some(d),
                ..CanonicalDelta::default()
            });
        });
    mux::gate_opt(cmp::eq(ev, "response.refusal.delta"), ())
        .and_then(|()| non_empty_owned(chunk.get("delta")))
        .into_iter()
        .for_each(|d| {
            out.push(CanonicalDelta {
                refusal: Some(d),
                ..CanonicalDelta::default()
            });
        });
    mux::gate_opt(cmp::eq(ev, "response.output_item.added"), ())
        .and_then(|()| chunk.get("item"))
        .filter(|it| {
            let kind = it.get("type").and_then(Value::as_str).unwrap_or("");
            logic::or(cmp::eq(kind, "function_call"), cmp::eq(kind, "custom_tool_call"))
        })
        .into_iter()
        .for_each(|it| {
            let idx = st.next_tool_idx;
            st.next_tool_idx += 1;
            it.get("id").and_then(Value::as_str).into_iter().for_each(|item_id| {
                st.item_to_tool_idx.insert(item_id.to_owned(), idx);
            });
            let call_id = it
                .get("call_id")
                .or_else(|| it.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            out.push(CanonicalDelta {
                tool_start: Some((idx, call_id, json_str_or_empty(it, "name"))),
                ..CanonicalDelta::default()
            });
        });
    mux::gate_opt(
        logic::or(
            cmp::eq(ev, "response.function_call_arguments.delta"),
            cmp::eq(ev, "response.custom_tool_call_input.delta"),
        ),
        (),
    )
    .and_then(|()| non_empty_owned(chunk.get("delta")))
    .into_iter()
    .for_each(|d| {
        let idx = chunk
            .get("item_id")
            .and_then(Value::as_str)
            .and_then(|k| st.item_to_tool_idx.get(k).copied())
            .unwrap_or_else(|| st.next_tool_idx.saturating_sub(1));
        out.push(CanonicalDelta {
            tool_args: Some((idx, d)),
            ..CanonicalDelta::default()
        });
    });
    mux::gate_opt(
        logic::or(cmp::eq(ev, "response.completed"), cmp::eq(ev, "response.incomplete")),
        (),
    )
    .and_then(|()| chunk.get("response"))
    .into_iter()
    .for_each(|resp| {
        let reason = mux::mux2(
            cmp::eq(ev, "response.incomplete"),
            "content_filter",
            mux::mux2(cmp::gt(st.next_tool_idx, 0), "tool_calls", "stop"),
        );
        out.push(CanonicalDelta {
            usage: resp.get("usage").filter(|v| v.is_object()).cloned(),
            finish: Some(reason.to_owned()),
            ..CanonicalDelta::default()
        });
    });
    out
}

pub(crate) fn decode_anthropic_chunk(
    st: &mut DecodeState,
    ev_name: Option<&str>,
    chunk: &Value,
) -> Vec<CanonicalDelta> {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(ev_name)
        .unwrap_or("");
    let block_idx = chunk.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut out = Vec::new();
    mux::gate_opt(cmp::eq(ev, "message_start"), ())
        .and_then(|()| chunk.get("message"))
        .into_iter()
        .for_each(|m| push_meta_delta(&mut out, m));
    mux::gate_opt(cmp::eq(ev, "content_block_start"), ())
        .and_then(|()| chunk.get("content_block"))
        .into_iter()
        .for_each(|b| {
            let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
            mux::gate_opt(cmp::eq(kind, "text"), ())
                .and_then(|()| non_empty_owned(b.get("text")))
                .into_iter()
                .for_each(|t| {
                    out.push(CanonicalDelta {
                        text: Some(t),
                        ..CanonicalDelta::default()
                    });
                });
            mux::gate_opt(cmp::eq(kind, "thinking"), ())
                .and_then(|()| non_empty_owned(b.get("thinking")))
                .into_iter()
                .for_each(|t| {
                    out.push(CanonicalDelta {
                        reasoning: Some(t),
                        ..CanonicalDelta::default()
                    });
                });
            mux::gate_opt(cmp::eq(kind, "tool_use"), ()).into_iter().for_each(|()| {
                let idx = st.next_tool_idx;
                st.next_tool_idx += 1;
                st.block_to_tool_idx.insert(block_idx, idx);
                out.push(CanonicalDelta {
                    tool_start: Some((
                        idx,
                        json_str_or_empty(b, "id"),
                        json_str_or_empty(b, "name"),
                    )),
                    ..CanonicalDelta::default()
                });
            });
        });
    mux::gate_opt(cmp::eq(ev, "content_block_delta"), ())
        .and_then(|()| chunk.get("delta"))
        .into_iter()
        .for_each(|d| {
            let dtype = d.get("type").and_then(Value::as_str).unwrap_or("");
            mux::gate_opt(cmp::eq(dtype, "text_delta"), ())
                .and_then(|()| non_empty_owned(d.get("text")))
                .into_iter()
                .for_each(|t| {
                    out.push(CanonicalDelta {
                        text: Some(t),
                        ..CanonicalDelta::default()
                    });
                });
            mux::gate_opt(cmp::eq(dtype, "thinking_delta"), ())
                .and_then(|()| non_empty_owned(d.get("thinking")))
                .into_iter()
                .for_each(|t| {
                    out.push(CanonicalDelta {
                        reasoning: Some(t),
                        ..CanonicalDelta::default()
                    });
                });
            mux::gate_opt(cmp::eq(dtype, "input_json_delta"), ())
                .and_then(|()| non_empty_owned(d.get("partial_json")))
                .into_iter()
                .for_each(|p| {
                    let idx = st
                        .block_to_tool_idx
                        .get(&block_idx)
                        .copied()
                        .unwrap_or(block_idx);
                    out.push(CanonicalDelta {
                        tool_args: Some((idx, p)),
                        ..CanonicalDelta::default()
                    });
                });
        });
    mux::gate_opt(cmp::eq(ev, "message_delta"), ()).into_iter().for_each(|()| {
        let usage = chunk.get("usage").filter(|v| v.is_object()).cloned();
        let finish = chunk
            .get("delta")
            .and_then(|d| d.get("stop_reason"))
            .and_then(Value::as_str)
            .filter(|s| is_non_empty_str(s))
            .map(|raw| map_stop_reason(ANTHROPIC_STOP_MAP, raw).to_owned());
        let () = mux::gate_opt(logic::or(cmp::is_some(&usage), cmp::is_some(&finish)), ()).map_or(
            (),
            |()| {
                out.push(CanonicalDelta {
                    usage,
                    finish,
                    ..CanonicalDelta::default()
                });
            },
        );
    });
    out
}

pub(crate) fn decode_gemini_chunk(
    st: &mut DecodeState,
    _ev: Option<&str>,
    chunk: &Value,
) -> Vec<CanonicalDelta> {
    let mut out = Vec::new();
    push_meta_delta(&mut out, chunk);
    chunk
        .get("usageMetadata")
        .filter(|v| v.is_object())
        .into_iter()
        .for_each(|u| {
            out.push(CanonicalDelta {
                usage: Some(u.clone()),
                ..CanonicalDelta::default()
            });
        });
    let cand = chunk
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    cand.and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .into_iter()
        .for_each(|parts| {
            parts.iter().for_each(|p| {
                let is_thought = p.get("thought").and_then(Value::as_bool).unwrap_or(false);
                non_empty_owned(p.get("text")).into_iter().for_each(|t| {
                    out.push(CanonicalDelta {
                        reasoning: mux::gate_opt(is_thought, t.clone()),
                        text: mux::gate_opt(logic::not(is_thought), t),
                        ..CanonicalDelta::default()
                    });
                });
                p.get("functionCall").into_iter().for_each(|fc| {
                    let idx = st.next_tool_idx;
                    st.next_tool_idx += 1;
                    let args = fc
                        .get("args")
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                        .to_string();
                    out.push(CanonicalDelta {
                        tool_start: Some((
                            idx,
                            format!("call_gemini_{idx}"),
                            json_str_or_empty(fc, "name"),
                        )),
                        tool_args: Some((idx, args)),
                        ..CanonicalDelta::default()
                    });
                });
            });
        });
    cand.and_then(|c| c.get("finishReason"))
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .into_iter()
        .for_each(|raw| {
            let mapped = map_stop_reason(GEMINI_FINISH_MAP, raw);
            let reason = mux::mux2(
                cmp::eq(mapped, "content_filter"),
                "content_filter",
                mux::mux2(cmp::gt(st.next_tool_idx, 0), "tool_calls", mapped),
            );
            out.push(CanonicalDelta {
                finish: Some(reason.to_owned()),
                ..CanonicalDelta::default()
            });
        });
    out
}
