//! Gemini standard business response to the existing Responses canonical shape.
use super::gemini_terminal_semantics::interpret_gemini_terminal;
use serde_json::{json, Value};

pub(crate) fn project_gemini_response(payload: &Value, request_id: &str) -> Result<Value, String> {
    let terminal = interpret_gemini_terminal(payload)?;
    routecodex_v3_protocol_ir::gemini_response_inbound::project_gemini_response(
        payload,
        request_id,
        terminal.candidates,
        terminal.finish_reason,
        terminal.incomplete_reason,
    )
}

pub(crate) fn project_responses_to_gemini_client(
    payload: &Value,
    source: super::V3HubProviderWireProtocol,
) -> Result<Value, String> {
    routecodex_v3_protocol_ir::gemini_client_response::project_responses_to_gemini_client(
        payload,
        source == super::V3HubProviderWireProtocol::Gemini,
    )
}

/// Resp03 consumes the exact request attempt's standard binding.
pub(crate) fn restore_gemini_tool_kinds(
    response: &mut Value,
    registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
) {
    use provider_compat_core::namespace_tools::ToolKind;
    for item in response
        .get_mut("output")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            continue;
        }
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(identity) = registry
            .identities()
            .find(|identity| identity.actual_wire_name == name)
        else {
            continue;
        };
        if identity.kind == ToolKind::Custom {
            let arguments = item.get("arguments").cloned().unwrap_or(Value::Null);
            let parsed = arguments
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok());
            let input = parsed
                .as_ref()
                .and_then(Value::as_object)
                .filter(|object| object.len() == 1)
                .and_then(|object| object.get("input"))
                .filter(|value| value.is_string())
                .cloned()
                .unwrap_or(arguments);
            item.as_object_mut().unwrap().remove("arguments");
            item["type"] = json!("custom_tool_call");
            item["input"] = input;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn gemini_client_inverse_preserves_candidate_parts_and_native_id_presence() {
        use super::*;
        let source = json!({"responseId":"native","opaque":{"keep":true},"candidates":[
            {"index":4,"content":{"role":"model","parts":[{"text":"one","opaque":1},{"inlineData":{"mimeType":"image/png","data":"AA=="}}]},"finishReason":"MAX_TOKENS"},
            {"content":{"parts":[{"functionCall":{"name":"tool","args":"invalid arguments"},"thoughtSignature":"sig"}]},"finishReason":"STOP"}
        ],"usageMetadata":{"promptTokenCount":7,"candidatesTokenCount":2,"totalTokenCount":9,"opaqueCount":11}});
        let canonical = project_gemini_response(&source, "real-request").unwrap();
        let projected = project_responses_to_gemini_client(
            &canonical,
            crate::hub_v1::V3HubProviderWireProtocol::Gemini,
        )
        .unwrap();
        assert_eq!(projected, source);
    }

    #[test]
    fn gemini_usage_keeps_chat_alias_precedence_and_unknown_fields() {
        let canonical = json!({"status":"completed","output":[],"usage":{
            "input_tokens":1, "prompt_tokens":7, "output_tokens":3, "completion_tokens":2,
            "total_tokens":9, "opaqueCount":11
        }});
        let projected = project_responses_to_gemini_client(
            &canonical,
            crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        )
        .unwrap();
        assert_eq!(
            projected["usageMetadata"],
            json!({
                "promptTokenCount":7, "candidatesTokenCount":2, "totalTokenCount":9, "opaqueCount":11
            })
        );
    }

    #[test]
    fn gemini_client_inverse_keeps_all_parts_and_raw_tool_arguments() {
        use super::*;
        let canonical = json!({"id":"upstream","status":"completed","output":[
            {"type":"message","content":[{"type":"output_text","text":"first"},{"type":"output_text","text":"second","annotation":1}]},
            {"type":"function_call","call_id":"paired","name":"tool","arguments":"broken json"}
        ],"usage":{"input_tokens":7,"output_tokens":2,"total_tokens":9}});
        let projected = project_responses_to_gemini_client(
            &canonical,
            crate::hub_v1::V3HubProviderWireProtocol::Responses,
        )
        .unwrap();
        assert_eq!(
            projected["candidates"][0]["content"]["parts"],
            json!([
                {"text":"first"},{"text":"second","annotation":1},{"functionCall":{"id":"paired","name":"tool","args":"broken json"}}
            ])
        );
        assert_eq!(projected["usageMetadata"]["totalTokenCount"], 9);
        assert_eq!(projected["candidates"][0]["finishReason"], "STOP");
    }

    use super::*;
    #[test]
    fn gemini_terminal_mixed_outcomes_are_order_independent_and_associated() {
        for (reason, incomplete) in [
            ("SAFETY", "content_filter"),
            ("MAX_TOKENS", "max_output_tokens"),
        ] {
            for reversed in [false, true] {
                let mut candidates = vec![
                    json!({"index":7,"finishReason":reason,"finishMessage":"original","content":{"parts":[{"text":"seven"}]}}),
                    json!({"index":3,"finishReason":"STOP","content":{"parts":[{"text":"three"}]}}),
                ];
                if reversed {
                    candidates.reverse();
                }
                let response =
                    project_gemini_response(&json!({"candidates":candidates}), "mixed").unwrap();
                assert_eq!(response["status"], "incomplete");
                assert_eq!(response["incomplete_details"]["reason"], incomplete);
                let rows = response["gemini_candidate_outcomes"]
                    .as_array()
                    .expect("original candidate outcomes");
                for (index, terminal, text) in [(7, reason, "seven"), (3, "STOP", "three")] {
                    let row = rows.iter().find(|r| r["candidate_index"] == index).unwrap();
                    assert_eq!(row["finishReason"], terminal);
                    let output = row["output_indices"][0].as_u64().unwrap() as usize;
                    assert_eq!(response["output"][output]["content"][0]["text"], text);
                }
                assert_eq!(
                    rows.iter().find(|r| r["candidate_index"] == 7).unwrap()["finishMessage"],
                    "original"
                );
            }
        }
    }

    #[test]
    fn gemini_terminal_json_unfinished_is_not_default_stop_or_prompt_block() {
        for reason in [None, Some(""), Some("FINISH_REASON_UNSPECIFIED")] {
            for feedback in ["", "BLOCK_REASON_UNSPECIFIED", "SAFETY"] {
                let mut candidate = json!({"content":{"parts":[{"text":"unfinished"}]}});
                if let Some(reason) = reason {
                    candidate["finishReason"] = json!(reason);
                }
                assert!(project_gemini_response(
                    &json!({"candidates":[candidate],"promptFeedback":{"blockReason":feedback}}),
                    "unfinished"
                )
                .is_err());
            }
        }
    }
    #[test]
    fn gemini_prompt_feedback_is_the_terminal_without_candidates() {
        for reason in [
            "SAFETY",
            "OTHER",
            "BLOCKLIST",
            "PROHIBITED_CONTENT",
            "IMAGE_SAFETY",
        ] {
            for candidates in [None, Some(json!([]))] {
                let mut payload = json!({"promptFeedback":{"blockReason":reason,"safetyRatings":[{"category":"original"}]},"usageMetadata":{"promptTokenCount":7,"totalTokenCount":7}});
                if let Some(candidates) = candidates {
                    payload["candidates"] = candidates;
                }
                let response = project_gemini_response(&payload, "blocked").unwrap();
                assert_eq!(response["status"], "incomplete");
                assert_eq!(response["incomplete_details"]["reason"], "content_filter");
                assert_eq!(response["finishReason"], reason);
                assert_eq!(response["promptFeedback"], payload["promptFeedback"]);
                assert_eq!(response["usage"]["total_tokens"], 7);
                assert_eq!(response["output"], json!([]));
            }
        }
        for feedback in [
            json!({}),
            json!({"blockReason":""}),
            json!({"blockReason":"BLOCK_REASON_UNSPECIFIED"}),
        ] {
            assert!(
                project_gemini_response(&json!({"promptFeedback":feedback}), "not_blocked")
                    .is_err()
            );
        }
    }

    #[test]
    fn gemini_signatures_remain_call_local_through_canonical_history() {
        use routecodex_v3_protocol_ir::responses_request_inbound::project_v3_responses_tool_call_to_openai_chat;
        let payload = json!({"candidates":[{"content":{"parts":[
            {"functionCall":{"id":"signed","name":"function","args":{"left":19,"right":23}},"thoughtSignature":"opaque/function/+=="},
            {"functionCall":{"id":"custom","name":"custom","args":{"input":"19 + 23"}},"thoughtSignature":"opaque/custom/+=="},
            {"functionCall":{"id":"unsigned","name":"unsigned","args":"{malformed"}}
        ]},"finishReason":"STOP"}]});
        let mut response = project_gemini_response(&payload, "signed_request").unwrap();
        let registry =
            provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
                &json!({"tools":[{"type":"custom","name":"custom","format":{"type":"text"}}]}),
                "gemini",
            )
            .unwrap();
        restore_gemini_tool_kinds(&mut response, &registry);
        assert_eq!(response["output"][1]["type"], "custom_tool_call");
        for (index, item) in response["output"].as_array().unwrap().iter().enumerate() {
            let original = &payload["candidates"][0]["content"]["parts"][index];
            assert_eq!(
                item.get("thought_signature"),
                original.get("thoughtSignature")
            );
            let call = project_v3_responses_tool_call_to_openai_chat(
                item.as_object().unwrap(),
                item["call_id"].as_str().unwrap(),
                item["name"].as_str().unwrap(),
            );
            assert_eq!(
                call.get("thought_signature"),
                original.get("thoughtSignature")
            );
        }
        assert_eq!(response["output"][2]["arguments"], "{malformed");
    }

    #[test]
    fn gemini_normalization_preserves_malformed_arguments_and_provider_terminal() {
        let response = project_gemini_response(&json!({"responseId":"provider_id","candidates":[{
            "content":{"parts":[{"functionCall":{"id":"provider_call","name":"unregistered","args":"{malformed"}}]},
            "finishReason":"SAFETY"
        }],"usageMetadata":{"promptTokenCount":2,"candidatesTokenCount":3,"totalTokenCount":5}}), "request_identity").unwrap();
        assert_eq!(response["output"][0]["arguments"], "{malformed");
        assert_eq!(response["output"][0]["call_id"], "provider_call");
        assert_eq!(response["status"], "incomplete");
        assert_eq!(response["incomplete_details"]["reason"], "content_filter");
        assert_eq!(response["usage"]["total_tokens"], 5);
    }

    #[test]
    fn gemini_custom_wrapper_keeps_extra_business_arguments() {
        let registry = provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
            &json!({"tools":[{"type":"custom","name":"declared_custom","format":{"type":"text"}}]}), "gemini",
        ).unwrap();
        let arguments = r#"{"input":"complete","extra":[1,2]}"#;
        let mut response = json!({"output":[{"type":"function_call","name":"declared_custom","arguments":arguments,"call_id":"provider_call"}]});
        restore_gemini_tool_kinds(&mut response, &registry);
        assert_eq!(response["output"][0]["type"], "custom_tool_call");
        assert_eq!(response["output"][0]["input"], arguments);
        assert_eq!(response["output"][0]["call_id"], "provider_call");
    }
}
