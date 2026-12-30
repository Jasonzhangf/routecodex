use super::V3HubEntryProtocol;
use routecodex_v3_protocol_ir::gemini_request_outbound;
use routecodex_v3_protocol_ir::outbound_projection::OutboundProjectionDrop;
use routecodex_v3_protocol_ir::request_outbound_dispatch as dispatch;
use serde_json::Value;

use crate::projection_drop_log::{V3ProjectionDropContext, V3ProjectionDropRecord};

/// Runtime alias for the protocol-neutral dispatch target enum.
pub(crate) use dispatch::OutboundTargetProtocol as V3OutboundTargetProtocol;

/// Gemini URL actions carry transport intent; other protocols set `stream`.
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

/// Map protocol-neutral projection drops into the shared drop record.
pub(super) fn map_protocol_drops(
    drops: Vec<OutboundProjectionDrop>,
) -> Vec<V3ProjectionDropRecord> {
    dispatch::map_protocol_drops(drops)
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

/// Stage-3 openai_chat projection returning the projected value plus drops.
pub(crate) fn build_v3_openai_chat_standard_request_from_chat_canonical_recording(
    payload: &Value,
    _drop_context: &V3ProjectionDropContext,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    dispatch::build_openai_chat_standard_request_from_chat_canonical(payload)
}

/// Stage-3 Responses projection; drops go to the request drop log.
pub(crate) fn build_v3_openai_responses_standard_request_for_selected_target_with_drops(
    payload: &Value,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    dispatch::build_openai_responses_standard_request_for_selected_target_with_drops(payload)
}

/// Responses projection variant retaining client `custom` tool declarations.
pub(crate) fn build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options(
    payload: &Value,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    dispatch::build_openai_responses_standard_request_for_selected_target_with_drops_and_options(
        payload,
        preserve_responses_custom_tools,
    )
}

/// Promote provider-visible tools and normalize Responses input content parts.
pub(crate) fn normalize_v3_openai_responses_provider_request_payload(
    payload: &mut Value,
) -> Result<(), String> {
    dispatch::normalize_responses_provider_request_payload(payload)
}

/// Anthropic entry validation stays in runtime; projection delegates to protocol-ir.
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

/// Remove an unsupported Gemini `store` preference and record its source value.
pub(crate) fn project_gemini_store_to_wire(
    source: &mut Value,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    with_protocol_drops(drops, |protocol_drops| {
        gemini_request_outbound::project_gemini_store_to_wire(source, protocol_drops)
    })
}

/// Stage-3 target output-protocol projection returning drops.
pub(crate) fn project_outbound_payload_for_target_protocol_with_drops(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    project_inner(source, target_protocol, None, false)
}

/// Selected-target capability projection returning drops.
pub(crate) fn project_outbound_payload_for_selected_target_protocol_with_drops(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
    model_capabilities: &[String],
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    project_inner(source, target_protocol, Some(model_capabilities), false)
}

fn project_inner(
    source: &Value,
    target_protocol: V3OutboundTargetProtocol,
    gemini_model_capabilities: Option<&[String]>,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let mut source = source.clone();
    let mut drops = Vec::new();
    // Runtime-owned Gemini preprojection bridge: the include adapter collects
    // its own runtime drops before the protocol-ir pure projection core runs.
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
    let (projected, protocol_drops) = dispatch::project_after_gemini_preprojection(
        &source,
        target_protocol,
        preserve_responses_custom_tools,
    )?;
    drops.extend(protocol_drops);
    Ok((projected, drops))
}

include!("request_outbound_gemini.rs");
