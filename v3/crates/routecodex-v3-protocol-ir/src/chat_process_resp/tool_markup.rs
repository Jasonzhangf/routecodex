//! Relay serialized-tool markup harvest and payload output construction.

use super::governed::{
    append_resp03_output_text_segments, is_resp03_empty_visible_text_item,
    remap_response_candidate_output_indices, resp03_reasoning_item,
};
use super::{ChatProcessRespError as Error, ChatProcessWireProtocol};
use crate::tool_markup::{
    scan_tool_markup, ParsedToolCall, ToolMarkupDeclarations, ToolMarkupIdentity, ToolMarkupKind,
    ToolMarkupSegment,
};
use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

fn table_allows(table: &[(&str, bool)], key: &str) -> bool {
    routecodex_v3_config::table_fsm::contains_key(table, key)
}
fn only_allowed_fields(row: &Map<String, Value>, table: &[(&str, bool)]) -> bool {
    row.keys().all(|key| table_allows(table, key))
}
fn type_is_known_text(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| table_allows(RESPONSES_TOOL_MARKUP_TEXT_PART_TYPES, kind))
}
fn part_is_known_text(part: &Value) -> bool {
    type_is_known_text(part.get("type").and_then(Value::as_str))
}

#[derive(Debug, Clone, PartialEq)]
pub struct SerializedToolIdentity {
    namespace: Option<String>,
    leaf: String,
    kind: ToolMarkupKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SerializedToolContext {
    declarations: ToolMarkupDeclarations,
    identities: HashMap<String, SerializedToolIdentity>,
}

impl SerializedToolContext {
    pub fn from_registry(registry: &NamespaceToolIdentityRegistry) -> Self {
        let inverse = registry.restore_identities();
        let mut context = Self::default();
        let mut ambiguous: HashSet<String> = HashSet::new();
        for identity in registry.identities() {
            let namespace = identity
                .is_namespaced()
                .then(|| identity.client_namespace());
            let resolved = SerializedToolIdentity {
                namespace: namespace.clone(),
                leaf: identity.leaf_name.clone(),
                kind: match identity.kind {
                    provider_compat_core::namespace_tools::ToolKind::Function => {
                        ToolMarkupKind::Function
                    }
                    provider_compat_core::namespace_tools::ToolKind::Custom => {
                        ToolMarkupKind::Custom
                    }
                },
            };
            let declaration = ToolMarkupIdentity {
                kind: resolved.kind,
                parameter_kinds: crate::tool_markup::declared_parameter_kinds(&identity.source),
            };
            let keys = std::iter::once(identity.actual_wire_name.clone())
                .chain(std::iter::once(identity.leaf_name.clone()))
                .chain(
                    inverse
                        .iter()
                        .filter(|(_, (ns, leaf))| {
                            leaf == &identity.leaf_name
                                && Some(ns.as_str()) == namespace.as_deref().or(Some(""))
                        })
                        .map(|(wire, _)| wire.clone()),
                );
            for key in keys {
                if context
                    .identities
                    .get(&key)
                    .is_some_and(|old| old != &resolved)
                {
                    ambiguous.insert(key.clone());
                }
                context.identities.insert(key.clone(), resolved.clone());
                context.declarations.insert(key, declaration.clone());
            }
        }
        for name in ambiguous {
            context.identities.remove(&name);
            context.declarations.remove(&name);
        }
        context
    }
    pub fn is_empty(&self) -> bool {
        self.identities.is_empty()
    }
    fn identity(&self, wire_name: &str) -> Option<&SerializedToolIdentity> {
        self.identities.get(wire_name)
    }
}
fn fresh_id(prefix: &str, used: &mut HashSet<String>) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let id = format!(
            "{prefix}_rcc_markup_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        if used.insert(id.clone()) {
            return id;
        }
    }
}
fn native(
    call: ParsedToolCall<'_>,
    context: &SerializedToolContext,
    used: &mut HashSet<String>,
) -> Value {
    let identity = context
        .identity(call.wire_name)
        .expect("parser and identity share the same declaration view");
    let call_id = call
        .call_id
        .map(str::to_owned)
        .unwrap_or_else(|| fresh_id("call", used));
    let mut item = json!({"type":"function_call", "id":fresh_id("fc", used), "name":identity.leaf,
        "call_id":call_id,"arguments":call.arguments,"status":"completed"});
    if let Some(namespace) = &identity.namespace {
        item["namespace"] = namespace.clone().into();
    }
    item
}
const RESPONSES_TOOL_MARKUP_TEXT_PART_TYPES: &[(&str, bool)] =
    &[("text", true), ("output_text", true)];
const RESPONSES_TOOL_MARKUP_MESSAGE_FIELDS: &[(&str, bool)] = &[
    ("id", true),
    ("type", true),
    ("role", true),
    ("status", true),
    ("content", true),
    ("output_index", true),
];
const RESPONSES_TOOL_MARKUP_TEXT_ITEM_FIELDS: &[(&str, bool)] =
    &[("id", true), ("type", true), ("text", true)];
const RESPONSES_TOOL_MARKUP_TOOL_CALL_TYPES: &[(&str, bool)] =
    &[("function_call", true), ("custom_tool_call", true)];
const RESPONSES_TOOL_MARKUP_ASSISTANT_MESSAGE_FIELDS: &[(&str, bool)] = &[
    ("id", true),
    ("type", true),
    ("role", true),
    ("status", true),
    ("content", true),
];

const RESPONSES_TOOL_MARKUP_REQUIRED_TEXT_PART_FIELDS: &[(&str, bool)] =
    &[("type", true), ("text", true)];
const RESPONSES_TOOL_MARKUP_EMPTY_OPTIONAL_FIELDS: &[(&str, bool)] =
    &[("annotations", true), ("logprobs", true)];
fn known_part(part: &Value) -> bool {
    part.as_object().is_some_and(|part| {
        type_is_known_text(part.get("type").and_then(Value::as_str))
            && part.get("text").is_some_and(Value::is_string)
            && part.iter().all(|(key, value)| {
                table_allows(RESPONSES_TOOL_MARKUP_REQUIRED_TEXT_PART_FIELDS, key)
                    || (table_allows(RESPONSES_TOOL_MARKUP_EMPTY_OPTIONAL_FIELDS, key)
                        && (value.is_null() || value.as_array().is_some_and(Vec::is_empty)))
            })
    })
}
fn scan<'a>(
    text: &'a str,
    context: &SerializedToolContext,
) -> Result<crate::tool_markup::ToolMarkupScan<'a>, Error> {
    let result = scan_tool_markup(text, &context.declarations);
    if result.incomplete_tool_invocation {
        return Err(Error::UnharvestableToolMarkup);
    }
    Ok(result)
}
fn flush_message(
    template: &Value,
    parts: &mut Vec<Value>,
    output: &mut Vec<Value>,
    used: &mut HashSet<String>,
    emitted: &mut bool,
) {
    if parts.is_empty() {
        return;
    }
    let mut message = template.clone();
    message["content"] = std::mem::take(parts).into();
    if *emitted && message.get("id").is_some() {
        message["id"] = fresh_id("msg", used).into();
    }
    *emitted = true;
    output.push(message);
}
fn message(
    item: &Value,
    context: &SerializedToolContext,
    used: &mut HashSet<String>,
) -> Result<Vec<Value>, Error> {
    let Some(parts) = item.get("content").and_then(Value::as_array) else {
        return Ok(vec![item.clone()]);
    };
    let representable = item.as_object().is_some_and(|row| {
        only_allowed_fields(row, RESPONSES_TOOL_MARKUP_MESSAGE_FIELDS)
            && row
                .get("output_index")
                .is_none_or(|value| value.as_u64().is_some())
    });
    let governed_part = |part: &Value| representable && known_part(part);
    let mut output = Vec::new();
    let mut pending = Vec::new();
    let mut emitted = false;
    for part in parts {
        let known_text_part = part_is_known_text(part);
        if !known_text_part {
            pending.push(part.clone());
            continue;
        }
        let Some(text) = part.get("text").and_then(Value::as_str) else {
            pending.push(part.clone());
            continue;
        };
        if !governed_part(part) {
            pending.push(part.clone());
            continue;
        }
        let result = scan(text, context)?;
        for segment in result.segments {
            match segment {
                ToolMarkupSegment::Text(text) => {
                    let mut part = part.clone();
                    part["text"] = text.into();
                    pending.push(part);
                }
                ToolMarkupSegment::Calls(calls) => {
                    flush_message(item, &mut pending, &mut output, used, &mut emitted);
                    output.extend(calls.into_iter().map(|call| native(call, context, used)));
                }
            }
        }
    }
    flush_message(item, &mut pending, &mut output, used, &mut emitted);
    Ok(output)
}
fn responses(payload: &mut Value, context: &SerializedToolContext) -> Result<(), Error> {
    let Some(previous) = payload.get("output").and_then(Value::as_array).cloned() else {
        return Ok(());
    };
    let mut old_text = String::new();
    for item in &previous {
        append_resp03_output_text_segments(&mut old_text, item);
    }
    let aggregate = payload.get("output_text").and_then(Value::as_str) == Some(old_text.as_str());
    let mut used: HashSet<String> = previous
        .iter()
        .flat_map(|item| [item.get("id"), item.get("call_id")])
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let mut output = Vec::new();
    let mut sources = Vec::new();
    for (index, item) in previous.iter().enumerate() {
        let replacements = if item["type"] == "message"
            && item
                .get("role")
                .and_then(Value::as_str)
                .is_none_or(|role| role == "assistant")
        {
            message(item, context, &mut used)?
        } else if item["type"] == "output_text" {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                if item.as_object().is_some_and(|row| {
                    only_allowed_fields(row, RESPONSES_TOOL_MARKUP_TEXT_ITEM_FIELDS)
                }) {
                    let result = scan(text, context)?;
                    let mut replacements = Vec::new();
                    let mut first = true;
                    for segment in result.segments {
                        match segment {
                            ToolMarkupSegment::Text(text) => {
                                let mut next = item.clone();
                                next["text"] = text.into();
                                if !first && next.get("id").is_some() {
                                    next["id"] = fresh_id("msg", &mut used).into();
                                }
                                first = false;
                                replacements.push(next);
                            }
                            ToolMarkupSegment::Calls(calls) => replacements.extend(
                                calls
                                    .into_iter()
                                    .map(|call| native(call, context, &mut used)),
                            ),
                        }
                    }
                    replacements
                } else {
                    vec![item.clone()]
                }
            } else {
                vec![item.clone()]
            }
        } else {
            vec![item.clone()]
        };
        sources.extend(std::iter::repeat_n(vec![index], replacements.len()));
        output.extend(replacements);
    }
    if aggregate {
        let mut text = String::new();
        for item in &output {
            append_resp03_output_text_segments(&mut text, item);
        }
        payload["output_text"] = text.into();
    }
    payload["output"] = output.into();
    remap_response_candidate_output_indices(payload, &sources);
    Ok(())
}
pub fn harvest_chat_text<'a>(
    text: &'a str,
    context: &SerializedToolContext,
    used: &mut HashSet<String>,
) -> Result<(Vec<&'a str>, Vec<Value>), Error> {
    let result = scan(text, context)?;
    let mut visible = Vec::new();
    let mut calls = Vec::new();
    for segment in result.segments {
        match segment {
            ToolMarkupSegment::Text(text) => visible.push(text),
            ToolMarkupSegment::Calls(parsed) => {
                for call in parsed {
                    let native = native(call, context, used);
                    let mut function =
                        json!({"name":native["name"],"arguments":native["arguments"]});
                    if let Some(namespace) = native.get("namespace") {
                        function["namespace"] = namespace.clone();
                    }
                    calls.push(
                        json!({"id":native["call_id"],"type":"function","function":function}),
                    );
                }
            }
        }
    }
    Ok((visible, calls))
}
fn chat(payload: &mut Value, context: &SerializedToolContext) -> Result<(), Error> {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for choice in choices {
        let Some(message) = choice.get_mut("message") else {
            continue;
        };
        if message
            .get("role")
            .and_then(Value::as_str)
            .is_some_and(|role| role != "assistant")
        {
            continue;
        }
        let Some(text) = message.get("content").and_then(Value::as_str) else {
            continue;
        };
        let mut used: HashSet<String> = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|call| call.get("id").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        let (visible, calls) = harvest_chat_text(text, context, &mut used)?;
        message["content"] = visible.concat().into();
        if !calls.is_empty() {
            if let Some(existing) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
                existing.extend(calls);
            } else {
                message["tool_calls"] = calls.into();
            }
            if choice["finish_reason"] != "content_filter" {
                choice["finish_reason"] = "tool_calls".into();
            }
        }
    }
    Ok(())
}
pub fn govern_tool_markup(
    payload: &mut Value,
    protocol: ChatProcessWireProtocol,
    context: &SerializedToolContext,
) -> Result<(), Error> {
    match protocol {
        ChatProcessWireProtocol::Responses => responses(payload, context),
        ChatProcessWireProtocol::OpenAiChat => chat(payload, context),
        ChatProcessWireProtocol::Gemini
        | ChatProcessWireProtocol::Anthropic
        | ChatProcessWireProtocol::OpenAiImages => Ok(()),
    }
}
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ThinkingTagProjection {
    pub visible: String,
    pub reasoning: Vec<String>,
    pub tag_observed: bool,
}

pub fn govern_thinking_tags<F>(payload: &mut Value, protocol: ChatProcessWireProtocol, project: F)
where
    F: Fn(&str, bool) -> ThinkingTagProjection,
{
    match protocol {
        ChatProcessWireProtocol::Responses => {
            let Some(previous) = payload.get("output").and_then(Value::as_array).cloned() else {
                return;
            };
            let tools = previous.iter().any(|item| {
                item["type"]
                    .as_str()
                    .is_some_and(|kind| table_allows(RESPONSES_TOOL_MARKUP_TOOL_CALL_TYPES, kind))
            });
            let mut original_text = String::new();
            for item in &previous {
                append_resp03_output_text_segments(&mut original_text, item);
            }
            let aggregate =
                payload.get("output_text").and_then(Value::as_str) == Some(original_text.as_str());
            let mut output = Vec::new();
            let mut sources = Vec::new();
            for (index, mut item) in previous.into_iter().enumerate() {
                let mut reasoning = Vec::new();
                if item["type"] == "output_text"
                    && item.as_object().is_some_and(|row| {
                        only_allowed_fields(row, RESPONSES_TOOL_MARKUP_TEXT_ITEM_FIELDS)
                    })
                {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        if !scan_tool_markup(text, &ToolMarkupDeclarations::default())
                            .opaque_invocation
                        {
                            let projection = project(text, tools);
                            if projection.tag_observed {
                                item["text"] = projection.visible.into();
                                reasoning.extend(projection.reasoning);
                            }
                        }
                    }
                }
                if item["type"] == "message"
                    && item
                        .get("role")
                        .and_then(Value::as_str)
                        .is_none_or(|role| role == "assistant")
                    && item.as_object().is_some_and(|row| {
                        only_allowed_fields(row, RESPONSES_TOOL_MARKUP_ASSISTANT_MESSAGE_FIELDS)
                    })
                {
                    if let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) {
                        for part in parts {
                            if !known_part(part) {
                                continue;
                            }
                            if scan_tool_markup(
                                part["text"].as_str().unwrap(),
                                &ToolMarkupDeclarations::default(),
                            )
                            .opaque_invocation
                            {
                                continue;
                            }
                            let projection = project(part["text"].as_str().unwrap(), tools);
                            if projection.tag_observed {
                                part["text"] = projection.visible.into();
                                reasoning.extend(projection.reasoning);
                            }
                        }
                    }
                }
                if !reasoning.is_empty() {
                    output.push(resp03_reasoning_item(reasoning));
                    sources.push(vec![index]);
                    if is_resp03_empty_visible_text_item(&item) {
                        continue;
                    }
                }
                output.push(item);
                sources.push(vec![index]);
            }
            if aggregate {
                let mut text = String::new();
                for item in &output {
                    append_resp03_output_text_segments(&mut text, item);
                }
                payload["output_text"] = text.into();
            }
            payload["output"] = output.into();
            remap_response_candidate_output_indices(payload, &sources);
        }
        ChatProcessWireProtocol::OpenAiChat => {
            if let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) {
                for choice in choices {
                    let Some(message) = choice.get_mut("message") else {
                        continue;
                    };
                    if message
                        .get("role")
                        .and_then(Value::as_str)
                        .is_some_and(|role| role != "assistant")
                    {
                        continue;
                    }
                    let tools = message
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|calls| !calls.is_empty());
                    let Some(text) = message.get("content").and_then(Value::as_str) else {
                        continue;
                    };
                    if scan_tool_markup(text, &ToolMarkupDeclarations::default()).opaque_invocation
                    {
                        continue;
                    }
                    let projection = project(text, tools);
                    if !projection.tag_observed {
                        continue;
                    }
                    if !projection.reasoning.is_empty()
                        && message
                            .get("reasoning_content")
                            .is_some_and(|value| !value.is_string() && !value.is_null())
                    {
                        continue;
                    }
                    message["content"] = projection.visible.into();
                    if !projection.reasoning.is_empty() {
                        let mut reasoning = message
                            .get("reasoning_content")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        reasoning.extend(projection.reasoning);
                        message["reasoning_content"] = reasoning.into();
                    }
                }
            }
        }
        ChatProcessWireProtocol::Gemini
        | ChatProcessWireProtocol::Anthropic
        | ChatProcessWireProtocol::OpenAiImages => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;
    use serde_json::json;

    fn context(custom: bool) -> SerializedToolContext {
        let tool = if custom {
            json!({"type":"custom","name":"bash","format":{"type":"text"}})
        } else {
            json!({"type":"function","name":"bash","parameters":{"type":"object","properties":{"command":{"type":"string"}}}})
        };
        let registry = NamespaceToolIdentityRegistry::from_tools(&[tool]).unwrap();
        SerializedToolContext::from_registry(&registry)
    }

    const TOOL_CALL: &str =
        "Before.<tool_call>bash<arg_key>command</arg_key><arg_value>printf SAFE</arg_value></tool_call>After.";

    #[test]
    fn harvest_chat_text_splits_visible_and_native_call() {
        let context = context(false);
        let mut used = HashSet::new();
        let (visible, calls) = harvest_chat_text(TOOL_CALL, &context, &mut used).unwrap();
        assert_eq!(visible.concat(), "Before.After.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["function"]["name"], "bash");
        assert_eq!(
            calls[0]["function"]["arguments"],
            r#"{"command":"printf SAFE"}"#
        );
        assert!(calls[0]["id"].as_str().unwrap().starts_with("call_"));
    }

    #[test]
    fn harvest_chat_text_custom_tool_stays_opaque_and_incomplete_is_typed_error() {
        let custom_context = context(true);
        let mut used = HashSet::new();
        let text =
            "x<tool_call>bash<arg_key>command</arg_key><arg_value>echo</arg_value></tool_call>y";
        let (visible, calls) = harvest_chat_text(text, &custom_context, &mut used).unwrap();
        assert_eq!(visible.concat(), text);
        assert!(calls.is_empty());

        let orphan = "must-not-leak\n\n</｜DSML｜tool_calls>";
        let function_context = context(false);
        assert!(matches!(
            harvest_chat_text(orphan, &function_context, &mut used),
            Err(Error::UnharvestableToolMarkup)
        ));
    }

    #[test]
    fn govern_tool_markup_rewrites_responses_and_chat_payloads() {
        let context = context(false);
        let mut responses = json!({
            "output":[
                {"type":"message","id":"msg_1","role":"assistant","content":[
                    {"type":"output_text","text":TOOL_CALL}
                ]}
            ],
            "output_text":TOOL_CALL
        });
        govern_tool_markup(&mut responses, ChatProcessWireProtocol::Responses, &context).unwrap();
        assert_eq!(responses["output_text"], "Before.After.");
        assert_eq!(responses["output"].as_array().unwrap().len(), 3);
        assert_eq!(responses["output"][0]["type"], "message");
        assert_eq!(responses["output"][0]["content"][0]["text"], "Before.");
        assert_eq!(responses["output"][1]["type"], "function_call");
        assert_eq!(responses["output"][1]["name"], "bash");
        assert_eq!(responses["output"][2]["type"], "message");
        assert_eq!(responses["output"][2]["content"][0]["text"], "After.");

        let mut chat = json!({"choices":[{"index":0,"finish_reason":"stop","message":{
            "role":"assistant","content":TOOL_CALL
        }}]});
        govern_tool_markup(&mut chat, ChatProcessWireProtocol::OpenAiChat, &context).unwrap();
        assert_eq!(chat["choices"][0]["message"]["content"], "Before.After.");
        assert_eq!(chat["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(
            chat["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "bash"
        );
    }

    #[test]
    fn govern_thinking_tags_walks_four_protocol_boundaries() {
        let project = |text: &str, _tools: bool| {
            if text.starts_with("r:") {
                ThinkingTagProjection {
                    visible: "visible".to_string(),
                    reasoning: vec!["why".to_string()],
                    tag_observed: true,
                }
            } else {
                ThinkingTagProjection::default()
            }
        };
        let mut responses = json!({
            "output":[
                {"type":"message","role":"assistant","id":"m1","content":[
                    {"type":"output_text","text":"r:raw"}
                ]},
                {"type":"function_call","call_id":"c1","name":"lookup","arguments":"{}"}
            ],
            "output_text":"r:raw",
            "gemini_candidate_outcomes":[{"output_indices":[0,1]}]
        });
        govern_thinking_tags(&mut responses, ChatProcessWireProtocol::Responses, project);
        assert_eq!(responses["output_text"], "visible");
        assert_eq!(responses["output"][0]["type"], "reasoning");
        assert_eq!(responses["output"][0]["summary"][0]["text"], "why");
        assert_eq!(responses["output"][1]["type"], "message");
        assert_eq!(responses["output"][2]["type"], "function_call");
        assert_eq!(
            responses["gemini_candidate_outcomes"][0]["output_indices"],
            json!([0, 1, 2])
        );

        let mut chat = json!({"choices":[{"message":{"role":"assistant","content":"r:raw","reasoning_content":"prior"}}]});
        govern_thinking_tags(&mut chat, ChatProcessWireProtocol::OpenAiChat, project);
        assert_eq!(chat["choices"][0]["message"]["content"], "visible");
        assert_eq!(
            chat["choices"][0]["message"]["reasoning_content"],
            "priorwhy"
        );

        let mut gemini = json!({"candidates":[{"content":{"parts":[{"text":"r:raw"}]}}]});
        govern_thinking_tags(&mut gemini, ChatProcessWireProtocol::Gemini, project);
        assert_eq!(
            gemini["candidates"][0]["content"]["parts"][0]["text"],
            "r:raw"
        );
    }
}
