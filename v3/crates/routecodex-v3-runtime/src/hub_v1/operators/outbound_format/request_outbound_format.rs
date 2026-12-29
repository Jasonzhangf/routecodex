use super::V3HubEntryProtocol;
use serde_json::Value;

/// Gemini's URL action carries transport intent. The other standard protocols
/// represent that same intent in the provider request's `stream` field.
pub(crate) fn project_standard_request_transport_intent(
    payload: &mut Value,
    entry: V3HubEntryProtocol,
    target: super::V3HubProviderWireProtocol,
    intent: super::V3HubTransportIntent,
) {
    if super::emit_standard_stream(entry, target, intent) {
        if let Some(row) = payload.as_object_mut() {
            row.insert("stream".into(), Value::Bool(true));
        }
    }
}

use crate::projection_drop_log::{
    remove_v3_json_path, resolve_v3_json_path, V3ProjectionDropContext, V3ProjectionDropRecord,
};

use routecodex_v3_protocol_ir::anthropic_request_field_projection::project_chat_store_to_anthropic_wire;
use routecodex_v3_protocol_ir::outbound_projection::OutboundProjectionDrop;
use routecodex_v3_protocol_ir::request_outbound_chat_extension::{
    project_openai_responses_reasoning_extensions_to_reasoning,
    project_responses_request_chat_extension_to_openai_responses,
};
use routecodex_v3_protocol_ir::request_outbound_tool_projection::{
    omit_incompatible_native_search_declarations as protocol_omit_native_search_declarations,
    project_openai_responses_custom_tools_to_function_schema,
    promote_additional_tools_to_provider_tools, promote_tool_search_output_tools_to_provider_tools,
};

pub(super) fn map_protocol_drops(
    drops: Vec<OutboundProjectionDrop>,
) -> Vec<V3ProjectionDropRecord> {
    drops
        .into_iter()
        .map(|drop| {
            V3ProjectionDropRecord::new(
                drop.target_protocol,
                drop.json_path,
                drop.reason,
                drop.canonical_value,
                drop.drop_site,
            )
        })
        .collect()
}

fn with_protocol_drops<T>(
    drops: &mut Vec<V3ProjectionDropRecord>,
    call: impl FnOnce(&mut Vec<OutboundProjectionDrop>) -> Result<T, String>,
) -> Result<T, String> {
    let mut protocol_drops = Vec::new();
    let outcome = call(&mut protocol_drops)?;
    drops.extend(map_protocol_drops(protocol_drops));
    Ok(outcome)
}

fn omit_incompatible_native_search_declarations(
    projected: &mut Value,
    protocol: &str,
    drops: &mut Vec<V3ProjectionDropRecord>,
) {
    let mut protocol_drops = Vec::new();
    protocol_omit_native_search_declarations(projected, protocol, &mut protocol_drops);
    drops.extend(map_protocol_drops(protocol_drops));
}
use routecodex_v3_protocol_ir::request_outbound_metadata::validate_openai_metadata;
use routecodex_v3_protocol_ir::responses_request_inbound::RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION;

/// stage-3 openai_chat 出站投影的 non-error carrier 版本：返回投影值 + 丢弃记录。
pub(crate) fn build_v3_openai_chat_standard_request_from_chat_canonical_recording(
    payload: &Value,
    _drop_context: &V3ProjectionDropContext,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let (projected, drops) =
        routecodex_v3_protocol_ir::openai_chat_request_outbound::project_openai_chat_request_from_chat_canonical(
            payload,
        )?;
    Ok((projected, map_protocol_drops(drops)))
}

/// non-error carrier：把投影阶段的丢弃记录交给请求作用域盖章落盘。
pub(crate) fn build_v3_openai_responses_standard_request_for_selected_target_with_drops(
    payload: &Value,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options(
        payload, false,
    )
}

/// 与 `build_v3_openai_responses_standard_request_for_selected_target_with_drops`
/// 相同，但当 `preserve_responses_custom_tools` 为真时保留客户端 `custom`
/// 工具声明，交由 provider compat profile 作为唯一 owner 投影。
pub(crate) fn build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options(
    payload: &Value,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let (projected, mut drops) =
        build_v3_openai_responses_request_from_chat_canonical_with_drops_and_options(
            payload,
            preserve_responses_custom_tools,
        )?;
    if let Some(previous_response_id) = payload.get("previous_response_id") {
        drops.push(V3ProjectionDropRecord::new(
            "responses",
            "$.previous_response_id",
            "unmapped_target_protocol_field_unrepresentable",
            previous_response_id.clone(),
            "build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options",
        ));
    }
    Ok((projected, drops))
}

fn build_v3_openai_responses_request_from_chat_canonical_with_drops_and_options(
    payload: &Value,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    if payload.get("reasoning").is_some() {
        return Err(
            "RawPayloadShortcut target_protocol=responses path=$.reasoning; use registered Chat reasoning fields"
                .to_string(),
        );
    }
    let (projected_source, drops) = match preserve_responses_custom_tools {
        true => project_outbound_payload_for_target_protocol_preserving_custom_tools_with_drops(
            payload,
            V3OutboundTargetProtocol::OpenAiResponses,
        )?,
        false => project_outbound_payload_for_target_protocol_with_drops(
            payload,
            V3OutboundTargetProtocol::OpenAiResponses,
        )?,
    };
    let projected = routecodex_v3_protocol_ir::responses_request_outbound::
        project_responses_request_from_projected_chat_canonical(projected_source)?;
    Ok((projected, drops))
}

pub(crate) fn normalize_v3_openai_responses_provider_request_payload(
    payload: &mut Value,
) -> Result<(), String> {
    promote_tool_search_output_tools_to_provider_tools(payload)?;
    promote_additional_tools_to_provider_tools(payload)?;
    routecodex_v3_protocol_ir::responses_request_outbound::normalize_responses_input_content_parts(
        payload,
    );
    Ok(())
}

/// non-error carrier：把投影阶段的丢弃记录交给请求作用域盖章落盘。
pub(crate) fn build_v3_anthropic_provider_request_source_from_chat_canonical_with_drops(
    payload: &Value,
    entry_protocol: V3HubEntryProtocol,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    if payload.get("messages").and_then(Value::as_array).is_none() {
        return Err(anthropic_outbound_entry_error(entry_protocol).to_string());
    }
    // Gemini 请求已在 ReqInbound02 归一化为 canonical Chat `messages`；这里
    // 复用与 Anthropic/OpenAiChat 相同的标准 Anthropic projection，不再需要
    // Gemini→Anthropic 成对 converter。
    project_outbound_payload_for_target_protocol_with_drops(
        payload,
        V3OutboundTargetProtocol::Anthropic,
    )
}

// @table:decisions object=AnthropicOutboundEntryError module=outbound-format
const ANTHROPIC_OUTBOUND_ENTRY_ERRORS: &[(V3HubEntryProtocol, &str)] = &[
    (
        V3HubEntryProtocol::Responses,
        "Responses entry to Anthropic provider wire requires governed Chat extension messages",
    ),
    (
        V3HubEntryProtocol::Anthropic,
        "Anthropic provider wire requires governed Chat/Anthropic messages",
    ),
    (
        V3HubEntryProtocol::OpenAiChat,
        "Anthropic provider wire requires governed Chat/Anthropic messages",
    ),
    (
        V3HubEntryProtocol::Gemini,
        "Gemini entry to Anthropic provider wire requires canonicalized Chat messages",
    ),
];

fn anthropic_outbound_entry_error(entry_protocol: V3HubEntryProtocol) -> &'static str {
    routecodex_v3_config::table_fsm::select(ANTHROPIC_OUTBOUND_ENTRY_ERRORS, |row| {
        row.0 == entry_protocol
    })
    .map(|row| row.1)
    .expect("Anthropic outbound entry error table must cover every entry protocol")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3OutboundTargetProtocol {
    OpenAiChat,
    OpenAiResponses,
    Anthropic,
    Gemini,
}

type OutboundProjectionTransform =
    fn(&mut Value, bool, &mut Vec<V3ProjectionDropRecord>) -> Result<(), String>;

impl V3OutboundTargetProtocol {
    fn as_str(self) -> &'static str {
        super::outbound_target_name(self)
    }
}

/// stage-3 target output-protocol whitelist projection 的 non-error carrier：
/// 返回投影值 + 丢弃记录，使丢弃走非错误通道（兼容优先，其次 drop+record+print）。
pub(crate) fn project_outbound_payload_for_target_protocol_with_drops(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    project_outbound_payload_for_target_protocol_inner_with_drops(
        source,
        target_protocol,
        None,
        false,
    )
}

/// Remove an unsupported Gemini request `store` preference from Direct Gemini
/// requests and record the complete source value. The governed source remains
/// untouched for another declared target or refill.
pub(crate) fn project_gemini_store_to_wire(
    source: &mut Value,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    with_protocol_drops(drops, |protocol_drops| {
        routecodex_v3_protocol_ir::gemini_request_outbound::project_gemini_store_to_wire(
            source,
            protocol_drops,
        )
    })
}

/// Responses 出站投影变体：保留客户端 `custom` 工具声明，交给显式配置的
/// provider compat profile（`responses:custom-tool-function`）作为唯一 owner
/// 完成 custom→function 投影。默认的 `apply_patch` 归一化若先行会消费掉
/// custom 声明，使该 profile 在 Relay 路径失去可投影输入。
pub(crate) fn project_outbound_payload_for_target_protocol_preserving_custom_tools_with_drops(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    project_outbound_payload_for_target_protocol_inner_with_drops(
        source,
        target_protocol,
        None,
        true,
    )
}

/// 选中目标能力的 non-error carrier：丢弃记录交给请求作用域盖章落盘，
/// 因此不会出现「投影算出丢弃但只有 stderr、没有持久化身份」的缺口。
pub(crate) fn project_outbound_payload_for_selected_target_protocol_with_drops(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
    model_capabilities: &[String],
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    project_outbound_payload_for_target_protocol_inner_with_drops(
        source,
        target_protocol,
        Some(model_capabilities),
        false,
    )
}

fn project_outbound_payload_for_target_protocol_inner_with_drops(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
    gemini_model_capabilities: Option<&[String]>,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let mut source = source.clone();
    let mut drops = Vec::new();
    if matches!(target_protocol, V3OutboundTargetProtocol::Gemini) {
        match gemini_model_capabilities {
            Some(model_capabilities) => project_gemini_compatible_fields_for_selected_target(
                &mut source,
                model_capabilities,
                &mut drops,
            )?,
            None => project_gemini_compatible_fields(&mut source, &mut drops)?,
        }
    }
    promote_tool_search_output_tools_to_provider_tools(&mut source)?;
    let source = &source;
    // Unknown business fields remain opaque. Only a concrete target-protocol
    // representation limit can produce a projection drop.
    let unmapped = collect_unmapped_outbound_field_paths(source, target_protocol);
    for json_path in &unmapped {
        drops.push(V3ProjectionDropRecord::new(
            target_protocol.as_str(),
            json_path.clone(),
            "unmapped_target_protocol_field_unrepresentable",
            resolve_v3_json_path(source, json_path).unwrap_or(Value::Null),
            "project_outbound_payload_for_target_protocol_inner_with_drops",
        ));
    }
    let mut projected = source.clone();
    for json_path in &unmapped {
        remove_v3_json_path(&mut projected, json_path);
    }
    apply_outbound_projection_transforms(
        &mut projected,
        target_protocol,
        preserve_responses_custom_tools,
        &mut drops,
    )?;
    Ok((projected, drops))
}

include!("request_outbound_gemini.rs");

fn apply_outbound_projection_transforms(
    projected: &mut Value,
    target_protocol: V3OutboundTargetProtocol,
    preserve_responses_custom_tools: bool,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    if target_protocol != V3OutboundTargetProtocol::OpenAiResponses {
        if let Some(messages) = projected.get_mut("messages").and_then(Value::as_array_mut) {
            let mut index = 0;
            messages.retain(|message| {
                let path_index = index;
                index += 1;
                let Some(item) = message.get("routecodex_chat_extension")
                    .and_then(|extension| extension.get(RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION))
                else {
                    return true;
                };
                drops.push(V3ProjectionDropRecord::new(
                    target_protocol.as_str(),
                    format!("$.messages[{path_index}].routecodex_chat_extension.{RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION}"),
                    "unmapped_target_protocol_field_unrepresentable",
                    item.clone(),
                    "apply_outbound_projection_transforms",
                ));
                false
            });
        }
    }
    let transform = outbound_protocol_handler(target_protocol);
    transform(projected, preserve_responses_custom_tools, drops)?;
    Ok(())
}

fn apply_openai_responses_projection(
    projected: &mut Value,
    preserve_responses_custom_tools: bool,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    omit_incompatible_native_search_declarations(projected, "responses", drops);
    project_responses_request_chat_extension_to_openai_responses(projected)?;
    if !preserve_responses_custom_tools {
        project_openai_responses_custom_tools_to_function_schema(projected)?;
    }
    validate_openai_metadata(projected, "responses")?;
    project_openai_responses_reasoning_extensions_to_reasoning(projected)?;
    Ok(())
}

fn apply_openai_chat_projection(
    projected: &mut Value,
    _preserve_responses_custom_tools: bool,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    with_protocol_drops(drops, |protocol_drops| {
        routecodex_v3_protocol_ir::openai_chat_request_outbound::apply_openai_chat_outbound_projection(
            projected,
            protocol_drops,
        )
    })
}

fn apply_anthropic_projection(
    projected: &mut Value,
    _preserve_responses_custom_tools: bool,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    project_chat_store_to_anthropic_wire(projected, drops)?;
    Ok(())
}

fn apply_gemini_projection(
    projected: &mut Value,
    _preserve_responses_custom_tools: bool,
    _drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    consume_gemini_transport_intent(projected)?;
    Ok(())
}

// @table:protocols id=outbound.protocol_handlers direction=out
const OUTBOUND_PROTOCOL_HANDLERS: &[(V3OutboundTargetProtocol, OutboundProjectionTransform)] = &[
    (
        V3OutboundTargetProtocol::OpenAiResponses,
        apply_openai_responses_projection,
    ),
    (
        V3OutboundTargetProtocol::OpenAiChat,
        apply_openai_chat_projection,
    ),
    (
        V3OutboundTargetProtocol::Anthropic,
        apply_anthropic_projection,
    ),
    (V3OutboundTargetProtocol::Gemini, apply_gemini_projection),
];

fn outbound_protocol_handler(protocol: V3OutboundTargetProtocol) -> OutboundProjectionTransform {
    routecodex_v3_config::table_fsm::select(OUTBOUND_PROTOCOL_HANDLERS, |row| row.0 == protocol)
        .map(|row| row.1)
        .expect("outbound protocol handler table must cover every target protocol")
}

fn consume_gemini_transport_intent(projected: &mut Value) -> Result<(), String> {
    let Some(row) = projected.as_object_mut() else {
        return Ok(());
    };
    let Some(stream) = row.remove("stream") else {
        return Ok(());
    };
    if stream.as_bool().is_none() {
        return Err(
            "MalformedOutboundField target_protocol=gemini path=$.request.stream".to_string(),
        );
    }
    Ok(())
}

fn collect_unmapped_outbound_field_paths(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
) -> Vec<String> {
    let mut paths =
        routecodex_v3_protocol_ir::outbound_projection::unrepresentable_call_extension_paths(
            source,
            target_protocol.as_str(),
        );
    if !matches!(target_protocol, V3OutboundTargetProtocol::OpenAiResponses) {
        if let Some(messages) = source.get("messages").and_then(Value::as_array) {
            for (index, message) in messages.iter().enumerate() {
                if message
                    .pointer("/routecodex_chat_extension/responses_tool_output_extra_fields")
                    .is_some_and(|fields| {
                        fields.as_object().is_none_or(|fields| !fields.is_empty())
                    })
                {
                    paths.push(format!("$.messages[{index}].routecodex_chat_extension.responses_tool_output_extra_fields"));
                }
            }
        }
    }
    paths
}
