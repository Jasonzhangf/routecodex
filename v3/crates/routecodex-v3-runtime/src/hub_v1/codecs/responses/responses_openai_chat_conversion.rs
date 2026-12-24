use super::*;
use crate::protocol_tables::stage_tables::{run_stage, V3Stage, V3StageOperator};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub(crate) struct V3ClientCustomToolName {
    name: String,
    namespace: Option<String>,
}

// @table:decisions object=ResponsesOpenAiChatIncompleteReasons module=responses-codec
const RESPONSES_OPENAI_CHAT_INCOMPLETE_REASONS: &[(&str, &str)] = &[
    ("length", "max_output_tokens"),
    ("max_tokens", "max_output_tokens"),
    ("max_output_tokens", "max_output_tokens"),
    ("content_filter", "content_filter"),
];

fn client_custom_tool_call(
    call_id: &str,
    client_tool: &V3ClientCustomToolName,
    input: Option<Value>,
) -> Value {
    let mut call = json!({
        "type":"custom_tool_call",
        "call_id":call_id,
        "name":client_tool.name
    });
    if let Some(input) = input {
        call["input"] = input;
    }
    if let Some(namespace) = &client_tool.namespace {
        call["namespace"] = Value::String(namespace.clone());
    }
    call
}

/// Request-local resolver for one OpenAI Chat `tool_call` -> Responses item.
///
/// The buffered response builder and the incremental Relay client projector
/// both call this owner, so tool kind (`function_call` vs `custom_tool_call`),
/// namespace, client leaf name, call id and custom input never diverge between
/// the JSON path and the first-frame SSE path.
#[derive(Clone)]
pub(crate) struct V3OpenAiChatToolCallProjection {
    custom_tool_names: BTreeMap<String, V3ClientCustomToolName>,
    mcp_tool_identities: std::collections::HashMap<String, (String, String)>,
    native_tool_search: bool,
}

impl V3OpenAiChatToolCallProjection {
    pub(crate) fn from_request(request: &Value) -> Result<Self, V3ResponsesRelayRuntimeError> {
        let registry =
            provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
                request,
                "openai-chat",
            )
            .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
        let mut custom_tool_names: BTreeMap<String, V3ClientCustomToolName> = registry
            .identities()
            .filter(|identity| {
                identity.kind == provider_compat_core::namespace_tools::ToolKind::Custom
            })
            .map(|identity| {
                (
                    identity.actual_wire_name.clone(),
                    V3ClientCustomToolName {
                        name: identity.leaf_name.clone(),
                        namespace: identity
                            .is_namespaced()
                            .then(|| identity.client_namespace()),
                    },
                )
            })
            .collect();
        insert_unambiguous_namespaced_custom_aliases(&registry, &mut custom_tool_names);
        let mcp_tool_identities = registry.restore_identities();
        let native_tool_search = registry.declares_native_tool_search();
        Ok(Self {
            custom_tool_names,
            mcp_tool_identities,
            native_tool_search,
        })
    }

    pub(crate) fn project(&self, call: &Value) -> Result<Value, V3ResponsesRelayRuntimeError> {
        build_v3_responses_function_call_from_openai_chat_tool_call(
            call,
            &self.custom_tool_names,
            &self.mcp_tool_identities,
            self.native_tool_search,
        )
    }
}

fn insert_unambiguous_namespaced_custom_aliases(
    registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    custom_tool_names: &mut BTreeMap<String, V3ClientCustomToolName>,
) {
    use provider_compat_core::namespace_tools::ToolKind;
    let mut leaf_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut dotted_counts: BTreeMap<String, usize> = BTreeMap::new();
    for identity in registry.identities() {
        if !matches!(identity.kind, ToolKind::Function | ToolKind::Custom) {
            continue;
        }
        *leaf_counts.entry(identity.leaf_name.as_str()).or_insert(0) += 1;
        if identity.is_namespaced() {
            let dotted = format!("{}.{}", identity.client_namespace(), identity.leaf_name);
            *dotted_counts.entry(dotted).or_insert(0) += 1;
        }
    }
    for identity in registry.identities() {
        if identity.kind != ToolKind::Custom || !identity.is_namespaced() {
            continue;
        }
        let target = V3ClientCustomToolName {
            name: identity.leaf_name.clone(),
            namespace: Some(identity.client_namespace()),
        };
        if leaf_counts.get(identity.leaf_name.as_str()) == Some(&1)
            && !registry.declared_wire_names().contains(&identity.leaf_name)
            && !custom_tool_names.contains_key(&identity.leaf_name)
        {
            custom_tool_names.insert(identity.leaf_name.clone(), target.clone());
        }
        let dotted = format!("{}.{}", identity.client_namespace(), identity.leaf_name);
        if dotted_counts.get(&dotted) == Some(&1)
            && !registry.declared_wire_names().contains(&dotted)
            && !custom_tool_names.contains_key(&dotted)
        {
            custom_tool_names.insert(dotted, target);
        }
    }
}

pub(crate) fn build_v3_responses_provider_response_from_openai_chat_payload(
    payload: &Value,
    provider_semantic_body: &Value,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    payload
        .get("choices")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "OpenAI Chat provider response must contain choices before Responses projection"
                    .to_string(),
            )
        })?;
    // One shared owner decides tool kind, namespace, client name, call id and
    // custom input from the request-local declaration registry. The incremental
    // Relay projector uses this same resolver.
    let tool_call_projection =
        V3OpenAiChatToolCallProjection::from_request(provider_semantic_body)?;
    run_stage(
        V3Stage::ResponseInbound,
        "openai_chat",
        payload,
        &OpenAiChatResponseInboundOperators {
            tool_call_projection,
        },
    )
    .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)
}

struct OpenAiChatResponseInboundOperators {
    tool_call_projection: V3OpenAiChatToolCallProjection,
}

impl V3StageOperator for OpenAiChatResponseInboundOperators {
    fn apply(
        &self,
        operator: &str,
        root: &Value,
        source: Option<&Value>,
        output: &mut Map<String, Value>,
        _scratch: &mut BTreeMap<String, Value>,
    ) -> Result<(), String> {
        match operator {
            "responses.id_from_openai_chat" => {
                output.insert(
                    "id".to_string(),
                    root.get("id")
                        .cloned()
                        .unwrap_or_else(|| Value::String("resp_openai_chat_relay".to_string())),
                );
                Ok(())
            }
            "responses.usage_from_openai_chat" => {
                if let Some(usage) = source.and_then(project_v3_responses_usage_from_canonical) {
                    output.insert("usage".to_string(), usage);
                }
                Ok(())
            }
            "responses.output_from_openai_chat_choices" => {
                let choices = source.and_then(Value::as_array).ok_or_else(|| {
                    "OpenAI Chat provider response must contain choices before Responses projection"
                        .to_string()
                })?;
                let mut items = Vec::new();
                let mut output_text_parts = Vec::new();
                let mut finish_reason = None;
                for choice in choices {
                    if finish_reason.is_none() {
                        finish_reason = choice
                            .get("finish_reason")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    if let Some(message) = choice.get("message").and_then(Value::as_object) {
                        if let Some(reasoning) =
                            build_v3_responses_reasoning_item_from_openai_chat_message(message)
                        {
                            items.push(reasoning);
                        }
                        if let Some(content) = message.get("content").and_then(Value::as_str) {
                            if !content.trim().is_empty() {
                                output_text_parts.push(content.to_string());
                                items.push(json!({"type":"output_text","text":content}));
                            }
                        }
                        if let Some(tool_calls) =
                            message.get("tool_calls").and_then(Value::as_array)
                        {
                            for call in tool_calls {
                                items.push(
                                    self.tool_call_projection
                                        .project(call)
                                        .map_err(|error| error.to_string())?,
                                );
                            }
                        }
                        if let Some(refusal) = message.get("refusal").and_then(Value::as_str) {
                            items.push(json!({
                                "type":"message",
                                "role":"assistant",
                                "content":[{"type":"refusal","refusal":refusal}]
                            }));
                        }
                    }
                }
                // A tool call is a normal Responses output item, so a completed provider turn
                // keeps the terminal status `completed`. `requires_action` is not a Responses
                // status; fabricating it here makes clients that wait for a terminal status
                // hang. The presence of tool calls is carried by `output`, not by `status`.
                // Content filtering and output caps are business terminals, represented by
                // Responses incomplete details without changing the provider output.
                let incomplete_reason = finish_reason.as_deref().and_then(|reason| {
                    routecodex_v3_config::table_fsm::select(
                        RESPONSES_OPENAI_CHAT_INCOMPLETE_REASONS,
                        |row| row.0 == reason,
                    )
                    .map(|row| row.1)
                });
                output.insert(
                    "status".to_string(),
                    Value::String(
                        if incomplete_reason.is_some() {
                            "incomplete"
                        } else {
                            "completed"
                        }
                        .to_string(),
                    ),
                );
                output.insert("output".to_string(), Value::Array(items));
                if !output_text_parts.is_empty() {
                    output.insert(
                        "output_text".to_string(),
                        Value::String(output_text_parts.join("")),
                    );
                }
                if let Some(reason) = incomplete_reason {
                    output.insert("incomplete_details".to_string(), json!({"reason": reason}));
                }
                Ok(())
            }
            other => Err(format!(
                "unknown openai_chat response inbound stage operator '{other}'"
            )),
        }
    }
}

pub(crate) fn build_v3_responses_reasoning_item_from_openai_chat_message(
    message: &Map<String, Value>,
) -> Option<Value> {
    let mut summary = Vec::new();
    let mut encrypted_content = None;

    if let Some(reasoning) = message.get("reasoning") {
        if let Some(reasoning_row) = reasoning.as_object() {
            summary = collect_v3_reasoning_summary_entries(reasoning_row.get("summary"));
            if summary.is_empty() {
                summary = collect_v3_reasoning_content_entries(reasoning_row.get("content"))
                    .into_iter()
                    .map(v3_reasoning_summary_text_entry)
                    .collect();
            }
            encrypted_content = read_v3_trimmed_string(reasoning_row.get("encrypted_content"));
        } else if let Some(text) = flatten_v3_reasoning_text(reasoning) {
            summary.push(v3_reasoning_summary_text_entry(text));
        }
    }

    if summary.is_empty() {
        // @table:decisions object=ResponsesReasoningAliasFields module=responses-openai-codec
        const RESPONSES_REASONING_ALIAS_FIELDS: &[(&str, bool)] =
            &[("reasoning_content", true), ("reasoning_text", true)];
        if let Some(text) = routecodex_v3_config::table_fsm::matching_map(
            RESPONSES_REASONING_ALIAS_FIELDS,
            |&(key, _)| message.get(key).and_then(flatten_v3_reasoning_text),
        )
        .next()
        {
            summary.push(v3_reasoning_summary_text_entry(text));
        }
    }

    if summary.is_empty() && encrypted_content.is_none() {
        return None;
    }

    let mut item = Map::new();
    item.insert("type".to_string(), Value::String("reasoning".to_string()));
    if !summary.is_empty() {
        item.insert("summary".to_string(), Value::Array(summary));
        // 明文推理同时作为 content 供客户端回传：Codex 只把 content（完整推理）
        // 回传到下一轮；缺失 content 时客户端发保留标记（rsn_*），导致 wire
        // reasoning_content 字节与上一轮不匹配 -> ds4 续写缓存 miss -> provider
        // 失忆（"没有之前的上下文"）。content 与 summary 同源（当前 provider
        // 明文即完整推理，无摘要/完整之分）。
        let content: Vec<Value> = item
            .get("summary")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("text").cloned())
            .map(|text| json!({"type": "reasoning_text", "text": text}))
            .collect();
        if !content.is_empty() {
            item.insert("content".to_string(), Value::Array(content));
        }
    }
    if let Some(encrypted_content) = encrypted_content {
        item.insert(
            "encrypted_content".to_string(),
            Value::String(encrypted_content),
        );
    }
    Some(Value::Object(item))
}

pub(crate) fn collect_v3_reasoning_summary_entries(value: Option<&Value>) -> Vec<Value> {
    collect_v3_reasoning_text_entries(value, Some("summary_text"))
        .into_iter()
        .map(v3_reasoning_summary_text_entry)
        .collect()
}

pub(crate) fn collect_v3_reasoning_content_entries(value: Option<&Value>) -> Vec<String> {
    collect_v3_reasoning_text_entries(value, Some("reasoning_text"))
}

pub(crate) fn collect_v3_reasoning_text_entries(
    value: Option<&Value>,
    expected_type: Option<&str>,
) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    match value {
        Value::String(text) => v3_non_empty_reasoning_text(text).into_iter().collect(),
        Value::Array(entries) => entries
            .iter()
            .flat_map(|entry| collect_v3_reasoning_text_entries(Some(entry), expected_type))
            .collect(),
        Value::Object(row) => {
            if let Some(expected_type) = expected_type {
                let kind = row
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or(expected_type)
                    .trim()
                    .to_ascii_lowercase();
                if kind != expected_type && kind != "text" {
                    return Vec::new();
                }
            }
            row.get("text")
                .or_else(|| row.get("content"))
                .and_then(flatten_v3_reasoning_text)
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

pub(crate) fn flatten_v3_reasoning_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => v3_non_empty_reasoning_text(text),
        Value::Array(entries) => {
            let mut joined = String::new();
            for text in entries.iter().filter_map(flatten_v3_reasoning_text) {
                if !joined.is_empty() {
                    joined.push('\n');
                }
                joined.push_str(&text);
            }
            v3_non_empty_reasoning_text(joined.as_str())
        }
        Value::Object(row) => row
            .get("text")
            .or_else(|| row.get("content"))
            .and_then(flatten_v3_reasoning_text),
        _ => None,
    }
}

fn v3_non_empty_reasoning_text(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

pub(crate) fn v3_reasoning_summary_text_entry(text: String) -> Value {
    json!({"type":"summary_text","text":text})
}

/// Canonical usage -> Responses client wire usage 唯一归一化入口（JSON 响应与 SSE 终帧共用）。
///
/// 输入侧语义判定与 `effective_input` / `cached` 推导唯一真源是
/// `crate::hub_v1::usage_normalization::split_v3_canonical_usage_cache`；
/// Anthropic 私有字段不得出现在 Responses client payload。
pub(crate) use crate::hub_v1::usage_normalization::project_v3_responses_usage_from_canonical;

pub(crate) fn build_v3_responses_function_call_from_openai_chat_tool_call(
    call: &Value,
    custom_tool_names: &BTreeMap<String, V3ClientCustomToolName>,
    mcp_tool_identities: &std::collections::HashMap<String, (String, String)>,
    native_tool_search: bool,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    let object = call.as_object().ok_or_else(|| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "OpenAI Chat tool_call must be an object before Responses projection".to_string(),
        )
    })?;
    let call_id = object
        .get("id")
        .or_else(|| object.get("call_id"))
        .or_else(|| object.get("tool_call_id"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "OpenAI Chat tool_call id is required before Responses projection".to_string(),
            )
        })?;
    if object.get("type").and_then(Value::as_str) == Some("custom") {
        let custom = object
            .get("custom")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "OpenAI Chat custom tool_call.custom must be an object before Responses projection"
                        .to_string(),
                )
            })?;
        let name = custom
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "OpenAI Chat custom tool name is required before Responses projection"
                        .to_string(),
                )
            })?;
        let Some(client_name) = custom_tool_names.get(name) else {
            return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "OpenAI Chat custom tool response requires an active governed custom declaration"
                    .to_string(),
            ));
        };
        let input = custom.get("input").and_then(Value::as_str).ok_or_else(|| {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "OpenAI Chat custom tool input must be a string before Responses projection"
                    .to_string(),
            )
        })?;
        return Ok(client_custom_tool_call(
            call_id,
            client_name,
            Some(Value::String(input.to_string())),
        ));
    }
    let function = object
        .get("function")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "OpenAI Chat tool_call.function must be an object before Responses projection"
                    .to_string(),
            )
        })?;
    let name = function
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "OpenAI Chat tool_call.function.name is required before Responses projection"
                    .to_string(),
            )
        })?;
    let arguments = function.get("arguments").map(|value| match value {
        Value::String(value) => value.clone(),
        value => value.to_string(),
    });
    if let Some(client_name) = custom_tool_names.get(name) {
        // 请求侧 custom -> function 扁平化后，provider 返回 function tool_call；
        // 按客户端声明的 custom 名归类回 custom_tool_call，保持客户端契约。
        // Decode the known input wrapper; preserve other model arguments for
        // client validation and the paired tool-error recovery turn.
        if let Some(arguments) = arguments.as_deref() {
            let input = parse_v3_openai_chat_custom_tool_input(arguments);
            return Ok(client_custom_tool_call(call_id, client_name, Some(input)));
        }
        return Ok(client_custom_tool_call(call_id, client_name, None));
    }
    if name == "tool_search" && native_tool_search {
        let mut item = json!({"type":"tool_search_call","call_id":call_id,"execution":"client"});
        if let Some(arguments) = function.get("arguments") {
            item["arguments"] = match arguments {
                Value::String(text) => {
                    let serialized = object
                        .get("routecodex_chat_extension")
                        .and_then(|extension| extension.get("responses_arguments_serialized"))
                        .and_then(Value::as_bool)
                        == Some(true);
                    serde_json::from_str::<Value>(text)
                        .ok()
                        .filter(|value| serialized || value.is_object())
                        .unwrap_or_else(|| arguments.clone())
                }
                _ => arguments.clone(),
            };
        }
        return Ok(item);
    }
    let mut item = Map::from_iter([
        (
            "type".to_string(),
            Value::String("function_call".to_string()),
        ),
        ("call_id".to_string(), Value::String(call_id.to_string())),
        ("name".to_string(), Value::String(name.to_string())),
    ]);
    if let Some(arguments) = arguments {
        item.insert("arguments".to_string(), Value::String(arguments));
    }
    super::request_outbound_mcp_names::restore_responses_mcp_namespace(
        &mut item,
        mcp_tool_identities,
    );
    Ok(Value::Object(item))
}

fn parse_v3_openai_chat_custom_tool_input(arguments: &str) -> Value {
    match serde_json::from_str::<Value>(arguments) {
        Ok(Value::Object(parsed)) => match parsed.get("input") {
            Some(input) => input.clone(),
            None => Value::String(arguments.to_string()),
        },
        Ok(Value::String(value)) => Value::String(value),
        _ => Value::String(arguments.to_string()),
    }
}
