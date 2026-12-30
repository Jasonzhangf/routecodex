//! Pure request outbound dispatch, target protocol transform selection,
//! projection and drop aggregation. No runtime/lifecycle dependency.

use serde_json::Value;

use routecodex_v3_config::table_fsm::select;

use crate::anthropic_request_field_projection::project_chat_store_to_anthropic_wire;
use crate::openai_chat_request_outbound::{
    apply_openai_chat_outbound_projection, project_openai_chat_request_from_chat_canonical,
};
use crate::outbound_projection::OutboundProjectionDrop;
use crate::projection_drop_log::{
    remove_v3_json_path, resolve_v3_json_path, V3ProjectionDropRecord,
};
use crate::request_outbound_chat_extension::{
    project_openai_responses_reasoning_extensions_to_reasoning,
    project_responses_request_chat_extension_to_openai_responses,
};
use crate::request_outbound_metadata::validate_openai_metadata;
use crate::request_outbound_tool_projection::{
    omit_incompatible_native_search_declarations as protocol_omit_native_search_declarations,
    project_openai_responses_custom_tools_to_function_schema,
    promote_additional_tools_to_provider_tools, promote_tool_search_output_tools_to_provider_tools,
};
use crate::responses_request_inbound::RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION;
use crate::responses_request_outbound::{
    normalize_responses_input_content_parts,
    project_responses_request_from_projected_chat_canonical,
};

/// Outbound target wire protocol selector (protocol-neutral).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundTargetProtocol {
    OpenAiChat,
    OpenAiResponses,
    Anthropic,
    Gemini,
}

// @table:decisions object=OutboundTargetName module=outbound-format
const OUTBOUND_TARGET_NAMES: &[(OutboundTargetProtocol, &str)] = &[
    (OutboundTargetProtocol::OpenAiResponses, "responses"),
    (OutboundTargetProtocol::OpenAiChat, "openai_chat"),
    (OutboundTargetProtocol::Anthropic, "anthropic"),
    (OutboundTargetProtocol::Gemini, "gemini"),
];

impl OutboundTargetProtocol {
    /// Registered outbound wire name for this target protocol.
    pub fn name(self) -> &'static str {
        select(OUTBOUND_TARGET_NAMES, |row| row.0 == self)
            .map(|row| row.1)
            .expect("outbound target name table must cover every target protocol")
    }
}

/// Map protocol-neutral outbound drops into the shared drop record.
pub fn map_protocol_drops(drops: Vec<OutboundProjectionDrop>) -> Vec<V3ProjectionDropRecord> {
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

/// Stage-3 openai_chat outbound projection returning drops.
pub fn build_openai_chat_standard_request_from_chat_canonical(
    payload: &Value,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let (projected, drops) = project_openai_chat_request_from_chat_canonical(payload)?;
    Ok((projected, map_protocol_drops(drops)))
}

/// Stage-3 Responses outbound projection returning drops.
pub fn build_openai_responses_standard_request_for_selected_target_with_drops(
    payload: &Value,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    build_openai_responses_standard_request_for_selected_target_with_drops_and_options(
        payload, false,
    )
}

/// Responses projection retaining client `custom` tool declarations when requested.
pub fn build_openai_responses_standard_request_for_selected_target_with_drops_and_options(
    payload: &Value,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let (projected, mut drops) =
        build_responses_request_from_chat_canonical_with_drops_and_options(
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

fn build_responses_request_from_chat_canonical_with_drops_and_options(
    payload: &Value,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    if payload.get("reasoning").is_some() {
        return Err(
            "RawPayloadShortcut target_protocol=responses path=$.reasoning; use registered Chat reasoning fields"
                .to_string(),
        );
    }
    let (projected_source, drops) = project_after_gemini_preprojection(
        payload,
        OutboundTargetProtocol::OpenAiResponses,
        preserve_responses_custom_tools,
    )?;
    let projected = project_responses_request_from_projected_chat_canonical(projected_source)?;
    Ok((projected, drops))
}

/// Normalize an already-selected Responses provider request payload.
pub fn normalize_responses_provider_request_payload(payload: &mut Value) -> Result<(), String> {
    promote_tool_search_output_tools_to_provider_tools(payload)?;
    promote_additional_tools_to_provider_tools(payload)?;
    normalize_responses_input_content_parts(payload);
    Ok(())
}

/// Project a canonical Chat payload onto the selected outbound target wire.
pub fn project_after_gemini_preprojection(
    source: &Value,
    target: OutboundTargetProtocol,
    preserve_responses_custom_tools: bool,
) -> Result<(Value, Vec<V3ProjectionDropRecord>), String> {
    let mut source = source.clone();
    let mut drops = Vec::new();
    promote_tool_search_output_tools_to_provider_tools(&mut source)?;
    let source = &source;
    let unmapped = collect_unmapped_outbound_field_paths(source, target);
    for json_path in &unmapped {
        drops.push(V3ProjectionDropRecord::new(
            target.name(),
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
        target,
        preserve_responses_custom_tools,
        &mut drops,
    )?;
    Ok((projected, drops))
}

fn apply_outbound_projection_transforms(
    projected: &mut Value,
    target: OutboundTargetProtocol,
    preserve_responses_custom_tools: bool,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    if target != OutboundTargetProtocol::OpenAiResponses {
        if let Some(messages) = projected.get_mut("messages").and_then(Value::as_array_mut) {
            let mut index = 0;
            messages.retain(|message| {
                let path_index = index;
                index += 1;
                let Some(item) = message
                    .get("routecodex_chat_extension")
                    .and_then(|extension| extension.get(RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION))
                else {
                    return true;
                };
                drops.push(V3ProjectionDropRecord::new(
                    target.name(),
                    format!("$.messages[{path_index}].routecodex_chat_extension.{RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION}"),
                    "unmapped_target_protocol_field_unrepresentable",
                    item.clone(),
                    "apply_outbound_projection_transforms",
                ));
                false
            });
        }
    }
    let transform = outbound_protocol_handler(target);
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
        apply_openai_chat_outbound_projection(projected, protocol_drops)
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

type OutboundProjectionTransform =
    fn(&mut Value, bool, &mut Vec<V3ProjectionDropRecord>) -> Result<(), String>;

// @table:protocols id=outbound.protocol_handlers direction=out
const OUTBOUND_PROTOCOL_HANDLERS: &[(OutboundTargetProtocol, OutboundProjectionTransform)] = &[
    (
        OutboundTargetProtocol::OpenAiResponses,
        apply_openai_responses_projection,
    ),
    (
        OutboundTargetProtocol::OpenAiChat,
        apply_openai_chat_projection,
    ),
    (
        OutboundTargetProtocol::Anthropic,
        apply_anthropic_projection,
    ),
    (OutboundTargetProtocol::Gemini, apply_gemini_projection),
];

fn outbound_protocol_handler(protocol: OutboundTargetProtocol) -> OutboundProjectionTransform {
    select(OUTBOUND_PROTOCOL_HANDLERS, |row| row.0 == protocol)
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
    target: OutboundTargetProtocol,
) -> Vec<String> {
    let mut paths =
        crate::outbound_projection::unrepresentable_call_extension_paths(source, target.name());
    if !matches!(target, OutboundTargetProtocol::OpenAiResponses) {
        if let Some(messages) = source.get("messages").and_then(Value::as_array) {
            for (index, message) in messages.iter().enumerate() {
                if message
                    .pointer("/routecodex_chat_extension/responses_tool_output_extra_fields")
                    .is_some_and(|fields| {
                        fields.as_object().is_none_or(|fields| !fields.is_empty())
                    })
                {
                    paths.push(format!(
                        "$.messages[{index}].routecodex_chat_extension.responses_tool_output_extra_fields"
                    ));
                }
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn target_names_cover_every_target() {
        let expected = [
            (OutboundTargetProtocol::OpenAiResponses, "responses"),
            (OutboundTargetProtocol::OpenAiChat, "openai_chat"),
            (OutboundTargetProtocol::Anthropic, "anthropic"),
            (OutboundTargetProtocol::Gemini, "gemini"),
        ];
        for (target, name) in expected {
            assert_eq!(target.name(), name);
        }
    }

    #[test]
    fn map_protocol_drops_carries_fields_verbatim() {
        let drops = vec![OutboundProjectionDrop::new(
            "anthropic",
            "$.messages[0].tool_calls[0].thought_signature",
            "unmapped_target_protocol_field_unrepresentable",
            json!({"sig": "abc"}),
            "inner",
        )];
        let records = map_protocol_drops(drops);
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.target_protocol, "anthropic");
        assert_eq!(
            record.json_path,
            "$.messages[0].tool_calls[0].thought_signature"
        );
        assert_eq!(
            record.reason,
            "unmapped_target_protocol_field_unrepresentable"
        );
        assert_eq!(record.canonical_value, json!({"sig": "abc"}));
        assert_eq!(record.drop_site, "inner");
    }

    #[test]
    fn previous_response_id_is_recorded_on_responses_build() {
        let payload = json!({
            "model": "m",
            "previous_response_id": "resp_123",
            "messages": [{"role": "user", "content": "hi"}]
        });
        let (_, drops) =
            build_openai_responses_standard_request_for_selected_target_with_drops_and_options(
                &payload, false,
            )
            .expect("responses projection should accept a plain Chat canonical payload");
        let previous = drops
            .iter()
            .find(|drop| drop.json_path == "$.previous_response_id")
            .expect("previous_response_id must be recorded as a responses drop");
        assert_eq!(previous.target_protocol, "responses");
        assert_eq!(previous.canonical_value, json!("resp_123"));
        assert_eq!(
            previous.drop_site,
            "build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options"
        );
    }

    #[test]
    fn reasoning_payload_shortcut_errors() {
        let payload = json!({
            "reasoning": {"summary": "x"},
            "messages": [{"role": "user", "content": "hi"}]
        });
        let error =
            build_openai_responses_standard_request_for_selected_target_with_drops(&payload)
                .expect_err("raw reasoning must be rejected before Responses projection");
        assert_eq!(
            error,
            "RawPayloadShortcut target_protocol=responses path=$.reasoning; use registered Chat reasoning fields"
        );
    }

    #[test]
    fn thought_signature_is_unmapped_for_openai_chat_and_anthropic() {
        let payload = json!({
            "messages": [{
                "role": "assistant",
                "tool_calls": [{
                    "type": "function",
                    "thought_signature": json!({"sig": "abc"})
                }]
            }]
        });
        for target in [
            OutboundTargetProtocol::OpenAiChat,
            OutboundTargetProtocol::Anthropic,
        ] {
            let (projected, drops) = project_after_gemini_preprojection(&payload, target, false)
                .expect("projection should accept a plain Chat message");
            let path = "$.messages[0].tool_calls[0].thought_signature";
            assert!(
                drops.iter().any(|drop| drop.json_path == path
                    && drop.target_protocol == target.name()
                    && drop.canonical_value == json!({"sig": "abc"})),
                "thought_signature must be recorded for {target:?}"
            );
            assert!(
                projected
                    .pointer("/messages/0/tool_calls/0/thought_signature")
                    .is_none(),
                "thought_signature must be removed from the projected {target:?} payload"
            );
        }
    }

    #[test]
    fn responses_tool_output_extra_fields_dropped_for_non_responses_targets() {
        let payload = json!({
            "messages": [{
                "role": "tool",
                "content": "ok",
                "routecodex_chat_extension": {
                    "responses_tool_output_extra_fields": {"extra": true}
                }
            }]
        });
        let (projected, drops) =
            project_after_gemini_preprojection(&payload, OutboundTargetProtocol::Anthropic, false)
                .expect("projection should accept a plain Chat tool message");
        let path = "$.messages[0].routecodex_chat_extension.responses_tool_output_extra_fields";
        assert!(
            drops.iter().any(|drop| drop.json_path == path),
            "extra fields must be recorded for Anthropic target"
        );
        assert!(
            projected
                .pointer("/messages/0/routecodex_chat_extension/responses_tool_output_extra_fields")
                .is_none(),
            "extra fields must be removed from the Anthropic projected payload"
        );

        let (_, responses_drops) = project_after_gemini_preprojection(
            &payload,
            OutboundTargetProtocol::OpenAiResponses,
            false,
        )
        .expect("responses projection should accept a plain Chat tool message");
        assert!(
            !responses_drops.iter().any(|drop| drop.json_path == path),
            "responses target retains the extra fields extension"
        );
    }

    #[test]
    fn native_search_item_extension_is_stripped_for_non_responses_targets() {
        let payload = json!({
            "messages": [
                {
                    "role": "assistant",
                    "routecodex_chat_extension": {
                        RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION: json!({"item": "search"})
                    }
                },
                {"role": "user", "content": "hi"}
            ]
        });
        let (projected, drops) =
            project_after_gemini_preprojection(&payload, OutboundTargetProtocol::Anthropic, false)
                .expect("projection should accept a plain Chat payload");
        let path = format!(
            "$.messages[0].routecodex_chat_extension.{RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION}"
        );
        assert!(
            drops.iter().any(|drop| drop.json_path == path
                && drop.drop_site == "apply_outbound_projection_transforms"),
            "native search item extension must be recorded for Anthropic target"
        );
        assert_eq!(
            projected
                .get("messages")
                .and_then(Value::as_array)
                .map(|messages| messages.len()),
            Some(1),
            "native search item message must be stripped from the Anthropic payload"
        );
    }

    #[test]
    fn gemini_transport_intent_stream_is_consumed() {
        let mut payload = json!({"stream": true, "model": "m"});
        consume_gemini_transport_intent(&mut payload).expect("bool stream is valid");
        assert!(payload.get("stream").is_none());

        let mut malformed = json!({"stream": "not-a-bool"});
        let error = consume_gemini_transport_intent(&mut malformed)
            .expect_err("non-bool stream must be rejected");
        assert_eq!(
            error,
            "MalformedOutboundField target_protocol=gemini path=$.request.stream"
        );
        assert!(malformed.get("stream").is_none());
    }

    #[test]
    fn responses_custom_apply_patch_tool_is_converted_by_default() {
        let payload = json!({
            "tools": [{"type": "custom", "name": "apply_patch", "description": "patch"}],
            "messages": [{"role": "user", "content": "hi"}]
        });
        let (projected, _) =
            build_openai_responses_standard_request_for_selected_target_with_drops(&payload)
                .expect("responses projection should accept a custom tool declaration");
        let tool = projected
            .pointer("/tools/0")
            .expect("responses payload keeps the tool declaration");
        assert_eq!(tool.get("type").and_then(Value::as_str), Some("function"));
        assert_eq!(
            tool.pointer("/function/name").and_then(Value::as_str),
            Some("apply_patch")
        );
    }

    #[test]
    fn responses_custom_tool_declaration_is_retained_when_preserved() {
        let payload = json!({
            "tools": [{"type": "custom", "name": "apply_patch", "description": "patch"}],
            "messages": [{"role": "user", "content": "hi"}]
        });
        let (projected, _) =
            build_openai_responses_standard_request_for_selected_target_with_drops_and_options(
                &payload, true,
            )
            .expect("responses projection should accept a preserved custom tool declaration");
        let tool = projected
            .pointer("/tools/0")
            .expect("responses payload keeps the preserved tool declaration");
        assert_eq!(tool.get("type").and_then(Value::as_str), Some("custom"));
    }
}
