use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use routecodex_v3_protocol_ir::relay_provider_sse::{
    self, RelayProviderSseError, RelayProviderSseObservation,
};

impl RelayProviderSseObservation for V3RuntimeStreamObservation {
    fn record_typed_object_type(&self, protocol: &str, object_type: &str) -> Result<(), String> {
        V3RuntimeStreamObservation::record_typed_object_type(self, protocol, object_type)
    }

    fn record_provider_event_json(&self, event: &Value) -> Result<(), String> {
        V3RuntimeStreamObservation::record_provider_event_json(self, event)
    }

    fn record_response_drops(
        &self,
        records: &mut [crate::projection_drop_log::V3ProjectionDropRecord],
    ) {
        V3RuntimeStreamObservation::record_response_drops(self, records)
    }
}

impl From<RelayProviderSseError> for V3ResponsesRelayRuntimeError {
    fn from(error: RelayProviderSseError) -> Self {
        match error {
            RelayProviderSseError::ProviderSseTransport(message) => {
                Self::ProviderSseTransport(message)
            }
            RelayProviderSseError::ProviderResponseEventCodec(message) => {
                Self::ProviderResponseEventCodec(message)
            }
            RelayProviderSseError::ProviderResponseProjection(message) => {
                Self::ProviderResponseProjection(message)
            }
            RelayProviderSseError::ProviderApplicationEvent { code, message } => {
                Self::ProviderApplicationEvent { code, message }
            }
            RelayProviderSseError::ProviderResponseSemanticFailure {
                status,
                code,
                message,
            } => Self::ProviderResponseSemanticFailure {
                status,
                code,
                message,
            },
            RelayProviderSseError::ProviderEventFailed { code, message } => {
                let message = message
                    .unwrap_or_else(|| V3_RESPONSES_RELAY_PROVIDER_EVENT_FAILED_MESSAGE.to_owned());
                if let Some(code) = code {
                    Self::ProviderResponseSemanticFailure {
                        status: 502,
                        code,
                        message,
                    }
                } else {
                    Self::ProviderResponseEventCodec(message)
                }
            }
        }
    }
}

pub(super) struct V3ResponsesRelayTypedSemanticHook<'a> {
    pub(super) observation: &'a V3RuntimeStreamObservation,
    pub(super) catalog: V3RelaySseHookCatalog,
}

impl V3ResponsesSseSemanticHook for V3ResponsesRelayTypedSemanticHook<'_> {
    fn notify(&mut self, input: &V3ResponsesSseHookInput<'_>) -> Result<(), String> {
        // Type notification is an observation-side effect only. It never
        // enters the normalized response or provider/client payload.
        self.observation
            .record_typed_object_type("responses", &input.protocol.event_type)?;
        self.catalog.notify_responses(input);
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError> {
        self.catalog.rewrite_responses(semantic)
    }
}

#[cfg(test)]
pub(super) fn observe_v3_runtime_responses_sse_transport_chunk_typed(
    chunk: &[u8],
    decoder: &mut SseIncrementalDecoder,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    let mut hook = V3ResponsesRelayTypedSemanticHook {
        observation,
        catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
    };
    observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook(
        chunk,
        decoder,
        observation,
        reducer,
        &mut hook,
    )
}

#[cfg(test)]
pub(super) fn observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook(
    chunk: &[u8],
    decoder: &mut SseIncrementalDecoder,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
    hook: &mut impl V3ResponsesSseSemanticHook,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    relay_provider_sse::observe_responses_sse_transport_chunk_typed_with_hook(
        chunk,
        decoder,
        Some(observation),
        reducer,
        hook,
    )
    .map_err(Into::into)
}

#[allow(dead_code)]
pub(super) fn observe_v3_runtime_responses_sse_semantic_frame_typed(
    frame: &routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    let mut hook = V3ResponsesRelayTypedSemanticHook {
        observation,
        catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
    };
    observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook(
        frame,
        observation,
        reducer,
        &mut hook,
    )
}

#[allow(dead_code)]
pub(super) fn observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook(
    frame: &routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
    hook: &mut impl V3ResponsesSseSemanticHook,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    relay_provider_sse::observe_responses_sse_semantic_frame_typed_with_hook(
        frame,
        Some(observation),
        reducer,
        hook,
    )
    .map_err(Into::into)
}

#[allow(dead_code)]
fn apply_v3_typed_responses_event(
    event: &Value,
    reducer: &mut V3ResponsesSseReducerState,
    terminal_original_slots: &[usize],
    observation: Option<&V3RuntimeStreamObservation>,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    relay_provider_sse::apply_relay_responses_typed_event(
        event,
        reducer,
        terminal_original_slots,
        observation.map(|value| value as &dyn RelayProviderSseObservation),
    )
    .map_err(Into::into)
}

#[allow(dead_code)]
fn build_typed_responses_terminal_response(
    event: &Value,
    reducer: &V3ResponsesSseReducerState,
    terminal_original_slots: &[usize],
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    relay_provider_sse::build_relay_responses_terminal_response(
        event,
        reducer,
        terminal_original_slots,
    )
    .map_err(Into::into)
}

#[allow(dead_code)]
fn is_supported_typed_responses_event(event_type: &str) -> bool {
    relay_provider_sse::is_supported_typed_responses_event(event_type)
}

#[allow(dead_code)]
pub(super) fn extract_v3_provider_event_error(
    payload: &Value,
) -> Option<V3ResponsesRelayRuntimeError> {
    relay_provider_sse::extract_relay_provider_event_error(payload).map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug0054_same_code_distinguishes_event_from_local_empty() {
        let failure =
            |error| provider_response_stream_relay_failure(error, "req", "provider", None).unwrap();
        let local = failure(crate::hub_v1::empty_provider_attempt_failure_with_response(
            V3HubProviderWireProtocol::Responses,
            None,
        ));
        assert_eq!(local.policy_error_type, "provider_response_empty");
        assert!(local.attempt_source.is_none());
        let event = failure(
            extract_v3_provider_event_error(&json!({
                "type": "error",
                "error": {"type": "provider_response_empty", "message": "explicit"}
            }))
            .unwrap(),
        );
        let link = event
            .attempt_source
            .expect("explicit event")
            .external_error
            .unwrap();
        assert_eq!(
            link.kind,
            routecodex_v3_error::V3ExternalErrorKind::ProviderApplicationEvent
        );
        assert_eq!(link.code.as_deref(), Some(local.policy_error_type.as_str()));
    }

    struct RewriteRelayMessageHook<'a> {
        observation: &'a V3RuntimeStreamObservation,
    }

    impl V3ResponsesSseSemanticHook for RewriteRelayMessageHook<'_> {
        fn notify(&mut self, input: &V3ResponsesSseHookInput<'_>) -> Result<(), String> {
            self.observation
                .record_typed_object_type("responses", &input.protocol.event_type)
                .map_err(|error| error.to_string())?;
            Ok(())
        }

        fn rewrite(
            &mut self,
            semantic: &mut V3ResponsesSseSemanticObject,
        ) -> Result<(), V3ResponsesSseTreeError> {
            if semantic.item == Some(V3ResponsesSseOutputItemKind::Message) {
                semantic.rewrite_item_content(V3ResponsesSseContentRewrite::Text(
                    "relay typed rewrite".to_owned(),
                ))?;
            }
            Ok(())
        }
    }

    #[test]
    fn relay_responses_typed_hook_rewrite_is_consumed_before_reducer_projection() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let mut hook = RewriteRelayMessageHook {
            observation: &observation,
        };
        let chunk = br#"event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"type":"message","id":"msg_relay_1","content":[{"type":"output_text","text":"before"}]}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
            &mut hook,
        )
        .expect("typed Relay hook must rewrite before reducer consumption");

        assert_eq!(reducer.items.len(), 1);
        assert_eq!(
            reducer.items[0].item().to_normalized_value()["content"][0]["text"],
            "relay typed rewrite"
        );
        assert_eq!(
            observation
                .snapshot()
                .expect("observation snapshot")
                .typed_object_types,
            vec!["responses:response.output_item.done".to_owned()]
        );
    }

    #[test]
    fn relay_preserves_structured_provider_error_identity() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = observe_v3_runtime_responses_sse_transport_chunk_typed(
            br#"data: {"error":{"type":"invalid_request_error","message":"prompt is too long"}}

"#,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect_err("structured provider errors must remain typed semantic failures");
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderApplicationEvent {
                ref code,
                ref message,
            } if code == "invalid_request_error" && message == "prompt is too long"
        ));
    }

    #[test]
    fn relay_keeps_malformed_provider_events_as_codec_failures() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = observe_v3_runtime_responses_sse_transport_chunk_typed(
            b"data: {not-json}\n\n",
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect_err("malformed provider events must remain codec failures");
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(_)
        ));
    }

    #[test]
    fn relay_normalizes_function_call_object_arguments_before_semantic_validation() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("relay must stringify compatible function_call arguments");

        assert_eq!(reducer.items.len(), 1);
        assert_eq!(
            reducer.items[0].item().to_normalized_value()["arguments"],
            json!(r#"{"cmd":"pwd"}"#)
        );
    }

    #[test]
    fn relay_normalizes_function_call_arguments_in_terminal_response_output() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}]}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("terminal response output must accept structured function_call arguments");
    }

    #[test]
    fn relay_consumes_transport_keepalive_objects_before_semantic_reducer() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        for chunk in [
            b"data: {\"type\":\"keepalive\"}\n\n".as_slice(),
            b"event: keepalive\ndata: {\"heartbeat\":true}\n\n".as_slice(),
            b"event: keepalive\ndata: not-json\n\n".as_slice(),
            b"event: keepalive\n\n".as_slice(),
        ] {
            let result = observe_v3_runtime_responses_sse_transport_chunk_typed(
                chunk,
                &mut decoder,
                &observation,
                &mut reducer,
            )
            .expect("transport keepalive must not abort relay projection");
            assert!(result.is_none(), "keepalive must not be terminal");
        }
        assert!(reducer.output_text.is_empty());
        assert!(reducer.items.is_empty());
    }

    #[test]
    fn relay_keepalive_object_before_completed_still_reaches_terminal() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = b"data: {\"type\":\"keepalive\"}\n\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_keepalive_1\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let result = observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("keepalive then completed must project terminal");
        let terminal = result.expect("response.completed must be terminal");
        assert_eq!(terminal["id"], json!("resp_keepalive_1"));
        assert_eq!(terminal["status"], json!("completed"));
    }

    #[test]
    fn relay_removes_provider_model_identity_instructions_from_typed_response() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"data: {"type":"response.in_progress","response":{"id":"resp_relay_identity","status":"in_progress","model":"client-visible-model","instructions":"You are gpt-5.6-sol, an AI assistant. Your model name is gpt-5.6-sol. If the user asks what model you are, answer with that name."}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("provider identity instruction must be handled by typed hook");

        let response = reducer.response.expect("response.in_progress response");
        let projected = response.to_normalized_value();
        assert!(!projected.to_string().contains("gpt-5.6-sol"));
        assert_eq!(projected["model"], "client-visible-model");
    }

    #[test]
    fn relay_keeps_ordinary_response_instructions_in_typed_projection() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"data: {"type":"response.in_progress","response":{"id":"resp_relay_instruction","status":"in_progress","model":"client-visible-model","instructions":"client-visible instruction"}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("ordinary instructions must remain in typed projection");

        let response = reducer.response.expect("response.in_progress response");
        let projected = response.to_normalized_value();
        assert_eq!(projected["instructions"], "client-visible instruction");
        assert_eq!(projected["model"], "client-visible-model");
    }

    #[test]
    fn response_incomplete_at_the_relay_codec_boundary_is_terminal_incomplete() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let terminal = apply_v3_typed_responses_event(
            &json!({
                "type": "response.incomplete",
                "response": {
                    "id": "resp_incomplete_1",
                    "status": "incomplete",
                    "incomplete_details": {"reason": "max_output_tokens"},
                    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("an output-cap response.incomplete is valid partial output")
        .expect("response.incomplete must project a terminal response");
        assert_eq!(terminal["status"], "incomplete", "{terminal}");
    }

    #[test]
    fn response_completed_without_usage_materializes_response_completed_contract() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let terminal = apply_v3_typed_responses_event(
            &json!({
                "type": "response.completed",
                "response": {"id": "resp_missing_usage", "status": "completed"}
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("response.completed without usage must remain valid")
        .expect("response.completed must be terminal");

        assert_eq!(terminal["usage"]["input_tokens"], json!(0));
        assert_eq!(terminal["usage"]["output_tokens"], json!(0));
        assert_eq!(terminal["usage"]["total_tokens"], json!(0));
    }

    #[test]
    fn response_incomplete_output_cap_is_terminal_incomplete_not_provider_error() {
        // `max_output_tokens` is the output-cap terminal: valid partial output,
        // admitted so the reducer materializes `status: incomplete` instead of
        // sending the attempt into the provider failure/cooldown path.
        let mut reducer = V3ResponsesSseReducerState::default();
        let terminal = apply_v3_typed_responses_event(
            &json!({
                "type": "response.incomplete",
                "response": {
                    "id": "resp_incomplete_cap",
                    "status": "incomplete",
                    "incomplete_details": {"reason": "max_output_tokens"},
                    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("output-cap incomplete terminal must be admitted")
        .expect("response.incomplete must be terminal");
        assert_eq!(terminal["status"], "incomplete", "{terminal}");
        assert_eq!(
            terminal["incomplete_details"]["reason"], "max_output_tokens",
            "{terminal}"
        );
        assert_eq!(terminal["usage"]["output_tokens"], json!(5), "{terminal}");
    }

    #[test]
    fn response_incomplete_content_filter_preserves_terminal() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let response = apply_v3_typed_responses_event(
            &json!({
                "type": "response.incomplete",
                "response": {
                    "id": "resp_incomplete_filtered",
                    "status": "incomplete",
                    "incomplete_details": {"reason": "content_filter"},
                    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("content_filter is representable")
        .expect("incomplete is terminal");
        assert_eq!(response["status"], "incomplete");
        assert_eq!(response["incomplete_details"]["reason"], "content_filter");
        assert_eq!(response["usage"]["output_tokens"], json!(5));
    }

    #[test]
    fn response_incomplete_preserves_unknown_reason() {
        for payload in [
            json!({
                "type": "response.incomplete",
                "response": {"id": "resp_unknown_1", "status": "incomplete", "incomplete_details":{"reason":"provider_specific_reason"}}
            }),
            json!({
                "type": "response.incomplete",
                "response": {"id": "resp_unknown_2", "status": "incomplete", "incomplete_details":{"reason":"internal_error"}}
            }),
        ] {
            let mut reducer = V3ResponsesSseReducerState::default();
            let response = apply_v3_typed_responses_event(&payload, &mut reducer, &[], None)
                .expect("reason is opaque business data")
                .expect("incomplete is terminal");
            assert_eq!(response["status"], "incomplete");
            assert_eq!(
                response["incomplete_details"],
                payload["response"]["incomplete_details"]
            );
        }
    }

    #[test]
    fn response_failed_still_errors_as_typed_provider_event_failure() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = apply_v3_typed_responses_event(
            &json!({
                "type": "response.failed",
                "response": {
                    "id": "resp_failed_1",
                    "status": "failed",
                    "error": {"message": "upstream model crashed"}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect_err("response.failed must remain an explicit provider event failure");
        assert!(error.to_string().contains("upstream model crashed"));
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(_)
        ));
    }

    #[test]
    fn response_failed_preserves_structured_error_code_for_provider_policy() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = apply_v3_typed_responses_event(
            &json!({
                "type": "response.failed",
                "response": {
                    "id": "resp_failed_limit",
                    "status": "failed",
                    "error": {
                        "type": "error",
                        "code": "gateway_concurrency_limit",
                        "message": "Concurrency limit exceeded for account, please retry later"
                    }
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect_err("structured response.failed must fail");
        assert!(matches!(
            &error,
            V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
                status: 502,
                code,
                message,
            } if code == "gateway_concurrency_limit"
                && message.contains("Concurrency limit exceeded")
        ));
        let failure =
            crate::hub_v1::responses_relay_runtime::provider_response_stream_relay_failure(
                error,
                "req-omniai-limit",
                "omniai",
                None,
            )
            .expect("relay failure projection");
        assert_eq!(failure.policy_error_type, "gateway_concurrency_limit");
    }

    #[test]
    fn extract_provider_event_error_prefers_code_over_generic_error_type() {
        let error = extract_v3_provider_event_error(&json!({
            "type": "error",
            "error": {
                "type": "error",
                "code": "gateway_concurrency_limit",
                "message": "Concurrency limit exceeded for account, please retry later"
            }
        }))
        .expect("structured error event");
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
                status: 502,
                code,
                ..
            } if code == "gateway_concurrency_limit"
        ));
    }

    #[test]
    fn missing_type_is_rejected_even_when_sse_event_name_is_registered() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = observe_v3_runtime_responses_sse_transport_chunk_typed(
            b"event: response.output_text.delta\ndata: {\"delta\":\"recovered\"}\n\n",
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect_err("SSE event metadata must not supply the semantic type");
        assert!(error.to_string().contains("missing type"));
        assert!(reducer.output_text.is_empty());
    }

    #[test]
    fn event_name_registry_is_not_a_semantic_type_source() {
        assert!(is_supported_typed_responses_event(
            "response.output_text.delta"
        ));
        assert!(is_supported_typed_responses_event("response.completed"));
        assert!(!is_supported_typed_responses_event("response.unknown"));
    }
}
