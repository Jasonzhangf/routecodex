pub(crate) use super::common::V3ChatProcessRefillDisposition;
use super::*;
use crate::tool_markup::{
    scan_tool_markup, ParsedToolCall, ToolMarkupDeclarations, ToolMarkupKind,
    ToolMarkupSegment,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

#[path = "operators/chat_process_resp/resp_chat_process_tool_markup.rs"]
mod tool_markup;
pub(crate) use tool_markup::harvest_chat_text;

include!("operators/chat_process_resp/resp_chat_process_03_governed_provider_identity.rs");

crate::operation_runner::define_graph_callback_operator!(
    GovernChatResponseGraphOperator,
    "routecodex.v3.operation.govern_chat_response"
);
// `#[path]` 解析基准是本文件所在目录的父目录（即 `hub_v1/`），因此 tool_markup
// 子模块、`include!` 证据注入与操作符宏都留在本层：本文件是唯一挂载点，子模块目录
// 只承载职责实现。

// 本文件是组合骨架：共享前置 + 契约宏 + 编译器 include! 证据注入 + 子模块重组。
// 各子模块单一职责；本层先做内部接线（让本文件与其 `#[cfg(test)]` 子模块按拆分前
// 的方式解析兄弟算子），再按原可见性把对外的 `pub` / `pub(crate)` 名字重新收口，
// `crate::hub_v1::*` 的既有使用点、可见性与语义与拆分前一致。

mod tool_thinking;
mod governance;
mod refill_decision;
mod refill_request;
mod refill_accumulation;
mod response_hooks;
mod resp03_response_body;
mod apply_patch;



pub(crate) use tool_thinking::*;
pub use governance::*;
pub(crate) use refill_decision::*;
pub(crate) use refill_request::*;
pub(crate) use refill_accumulation::*;
pub use response_hooks::*;
pub(crate) use resp03_response_body::*;
pub(crate) use apply_patch::*;

#[cfg(test)]
#[path = "operators/chat_process_resp/resp_chat_process_03_governed_tests.rs"]
mod resp_chat_process_03_governed_tests;

#[cfg(test)]
#[path = "operators/chat_process_resp/resp_chat_process_03_governed_inline_tests.rs"]
mod tests;

#[cfg(test)]
mod canonical_govern_registry_tests {
    use super::*;

    #[test]
    fn p5_ws2_encoded_custom_wrapper_unwraps_complete_json() {
        let encoded =
            serde_json::to_string(r#"{"input":"native input","reason":"call the tool"}"#).unwrap();
        let mut call = json!({"type":"custom_tool_call","name":"apply_patch","input":encoded});
        assert_eq!(
            v3_custom_tool_thinking_wrapper_at_resp03(call.as_object().unwrap())
                .unwrap()
                .1,
            "native input"
        );
        strip_v3_tool_thinking_fields_from_json_at_resp03(&mut call);
        assert_eq!(call["input"], "native input");
    }

    #[test]
    fn p5_ws2_encoded_custom_wrapper_trailing_data_preserves_raw_input() {
        let encoded =
            serde_json::to_string(r#"{"input":"native input","reason":"call the tool"}"#).unwrap();
        for suffix in [" trailing", " {}", " null", "\"second string\""] {
            let raw = format!("  {encoded}{suffix}\n");
            let mut call = json!({"type":"custom_tool_call","name":"apply_patch","input":raw});
            assert!(v3_custom_tool_thinking_wrapper_at_resp03(call.as_object().unwrap()).is_none());
            strip_v3_tool_thinking_fields_from_json_at_resp03(&mut call);
            assert_eq!(call["input"], raw);
        }
    }

    #[test]
    fn p5_ws2_resp03_disabled_policy_preserves_payload_arc_and_argument_text() {
        for arguments in [
            r#"{"x":1,"x":2}"#,
            "not json",
            r#"{"input":"native","reason":"opaque"}"#,
        ] {
            let input = resp02(json!({"id":"p5", "status":"completed", "output":[
                {"type":"function_call", "call_id":"call_p5", "name":"tool", "arguments":arguments}]}));
            let original = Arc::clone(input.provider_payload());
            let outcome = compile_v3_hub_relay_response_hooks()
                .govern(
                    input,
                    &V3HubRelayResponseHookProfile::empty().with_complete_provider_attempt(true),
                )
                .unwrap();
            assert!(Arc::ptr_eq(
                &original,
                outcome.data.previous.provider_payload()
            ));
            assert_eq!(
                outcome.finalized_payload()["output"][0]["arguments"],
                arguments
            );
        }
    }

    #[test]
    fn p5_ws2_resp03_ambiguous_wrapper_is_not_lossily_rewritten() {
        assert!(parse_v3_custom_tool_wrapper_for_resp03(
            r#"{"input":"one","input":"two","reason":"why"}"#
        )
        .is_none());
        let (input, _) =
            parse_v3_custom_tool_wrapper_for_resp03(r#"{"input":"one","reason":"why"}"#).unwrap();
        assert_eq!(input, "one");
    }

    fn resp02(payload: Value) -> V3HubRespInbound02Normalized {
        let resp01 = build_v3_provider_resp_inbound_01_raw(
            payload,
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01)
            .expect("Resp01 must normalize");
        build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat)
            .expect("Resp02 must build")
    }

    fn success_payload() -> Value {
        json!({
            "id": "resp_registry_sidecar",
            "model": "client-visible-model",
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "content": [{
                        "type": "output_text",
                        "text": "<think>typed sidecar</think>visible"
                    }]
                },
                {
                    "type": "function_call",
                    "call_id": "call_registry_web_search",
                    "name": "web_search",
                    "arguments": "{\"query\":\"registry\"}"
                },
                {
                    "type": "function_call",
                    "call_id": "call_registry_followup",
                    "name": "registry_followup",
                    "arguments": "{\"item\":\"preserved\"}"
                }
            ]
        })
    }

    fn success_profile() -> V3HubRelayResponseHookProfile {
        V3HubRelayResponseHookProfile::empty()
    }

    #[test]
    fn canonical_registry_govern_returns_transformation_and_typed_side_outputs() {
        let profile = success_profile();
        let expected = govern_v3_hub_relay_response(resp02(success_payload()), &profile)
            .expect("direct governance must succeed")
            .finalized_payload()
            .clone();
        assert_eq!(
            expected["output"][0]["summary"][0]["text"],
            json!("typed sidecar")
        );
        assert!(!expected.to_string().contains("<think>"));
        assert!(expected.to_string().contains("call_registry_web_search"));
        assert!(expected.to_string().contains("call_registry_followup"));
        assert!(expected.to_string().contains("preserved"));

        let outcome = compile_v3_hub_relay_response_hooks()
            .govern(resp02(success_payload()), &profile)
            .expect("public registry governance must succeed");

        assert_eq!(outcome.finalized_payload(), &expected);
        assert_eq!(outcome.terminality(), V3HubResponseTerminality::NonTerminal);
    }

    #[test]
    fn canonical_registry_govern_preserves_the_original_typed_error() {
        let expected = V3HubRelayResponseError::UnsupportedStatus {
            status: "typed-registry-error".to_string(),
        };
        let error = compile_v3_hub_relay_response_hooks()
            .govern(
                resp02(json!({
                    "id": "resp_registry_error",
                    "status": "typed-registry-error",
                    "output": []
                })),
                &V3HubRelayResponseHookProfile::empty(),
            )
            .expect_err("typed governance failure must remain an error");

        assert_eq!(error, expected);
    }

    fn assert_sdk_payload(
        input: V3HubRespInbound02Normalized,
        _: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        assert_eq!(input.provider_payload().as_ref()["id"], "sdk-input-truth");
        Err(V3HubRelayResponseError::UnsupportedStatus {
            status: "sdk-input-observed".to_string(),
        })
    }

    #[test]
    fn direct_governance_preserves_the_typed_projection_input_and_error() {
        let error = assert_sdk_payload(
            resp02(json!({
                "id": "sdk-input-truth",
                "status": "completed",
                "output": []
            })),
            &V3HubRelayResponseHookProfile::empty(),
        )
        .expect_err("typed governance failure must not return empty business success");

        assert_eq!(
            error,
            V3HubRelayResponseError::UnsupportedStatus {
                status: "sdk-input-observed".to_string(),
            }
        );
    }

    fn typed_success_from_sdk_input(
        mut input: V3HubRespInbound02Normalized,
        _: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        assert_eq!(input.provider_payload().as_ref()["id"], "sdk-input-truth");
        let mut payload = input.provider_payload().as_ref().clone();
        payload["transformed_by"] = json!("sdk-output");
        *input.provider_payload_mut() = Arc::new(payload);
        Ok(V3HubRespChatProcess03Outcome {
            data: V3HubRespChatProcess03Governed {
                previous: input,
                terminality: V3HubResponseTerminality::Terminal,
                tool_calls: Vec::new(),
            },
        })
    }

    #[test]
    fn direct_governance_preserves_the_typed_success_payload() {
        let output = typed_success_from_sdk_input(
            resp02(json!({
                "id": "sdk-input-truth",
                "status": "completed",
                "output": []
            })),
            &V3HubRelayResponseHookProfile::empty(),
        )
        .expect("successful typed governance must preserve business output");

        assert_eq!(output.finalized_payload()["id"], "sdk-input-truth");
        assert_eq!(output.finalized_payload()["transformed_by"], "sdk-output");
    }
}
