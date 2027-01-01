// @chip:circuit-pure
//! Unit tests covering reasoning/thinking fidelity, refusal/content_filter,
//! multi-part content projection, history image placeholder replacement, and
//! `v4_protocol_continuation_bind_circuit`.

#[cfg(test)]
mod tests {
    use crate::*;
    use pipeline_runtime::ontology::CompositeChip;
    use serde_json::json;

    #[test]
    fn reasoning_only_200_stays_empty502_across_all_four_protocols() {
        let cases = [
            (
                WireProtocol::OpenAiChat,
                json!({
                    "id": "c1",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": "", "reasoning_content": "just thinking" },
                        "finish_reason": "stop"
                    }]
                }),
            ),
            (
                WireProtocol::OpenAiResponses,
                json!({
                    "id": "r1",
                    "output": [{ "type": "reasoning", "summary": [{ "type": "summary_text", "text": "step 1" }] }]
                }),
            ),
            (
                WireProtocol::AnthropicMessages,
                json!({
                    "id": "m1",
                    "content": [{ "type": "thinking", "thinking": "deep thought" }],
                    "stop_reason": "end_turn"
                }),
            ),
            (
                WireProtocol::GeminiChat,
                json!({
                    "candidates": [{
                        "content": { "parts": [{ "thought": true, "text": "internal" }] },
                        "finishReason": "STOP"
                    }]
                }),
            ),
        ];
        for (proto, raw) in cases {
            let canon = normalize_upstream_response(proto, raw);
            let settled = project_client_response(WireProtocol::OpenAiChat, canon, false, "m1");
            assert_eq!(
                settled,
                DeliverySettlementOutcome::Empty502 {
                    reason: "EMPTY_MODEL_RESPONSE"
                },
                "expected Empty502 for reasoning-only {proto:?}"
            );
        }
    }

    #[test]
    fn reasoning_preserved_alongside_text_across_all_four_protocols() {
        let ant = normalize_upstream_response(
            WireProtocol::AnthropicMessages,
            json!({
                "id": "m2",
                "model": "claude-3",
                "content": [
                    { "type": "thinking", "thinking": "check math" },
                    { "type": "text", "text": "42" }
                ],
                "stop_reason": "end_turn"
            }),
        );
        assert_eq!(ant["choices"][0]["message"]["reasoning_content"], "check math");
        assert_eq!(ant["choices"][0]["message"]["content"], "42");

        // Project canonical -> Responses (JSON + SSE)
        match project_client_response(WireProtocol::OpenAiResponses, ant.clone(), true, "gpt-4o") {
            DeliverySettlementOutcome::Sse(frames) => {
                assert!(frames.iter().any(|f| f.event.as_deref() == Some("response.reasoning_summary_text.delta")));
            }
            other => panic!("expected Responses SSE, got {other:?}"),
        }
        // Project canonical -> Gemini JSON
        match project_client_response(WireProtocol::GeminiChat, ant.clone(), false, "gemini-2.0") {
            DeliverySettlementOutcome::Json(body) => {
                assert_eq!(body["candidates"][0]["content"]["parts"][0]["thought"], true);
                assert_eq!(body["candidates"][0]["content"]["parts"][0]["text"], "check math");
                assert_eq!(body["candidates"][0]["content"]["parts"][1]["text"], "42");
            }
            other => panic!("expected Gemini JSON, got {other:?}"),
        }
        // Project canonical -> Chat SSE preserves reasoning_content
        match project_client_response(WireProtocol::OpenAiChat, ant, true, "gpt-4o") {
            DeliverySettlementOutcome::Sse(frames) => {
                let first: serde_json::Value = serde_json::from_str(&frames[0].data).unwrap();
                assert_eq!(first["choices"][0]["delta"]["reasoning_content"], "check math");
                assert_eq!(first["choices"][0]["delta"]["content"], "42");
            }
            other => panic!("expected Chat SSE, got {other:?}"),
        }

        // OpenAI Chat with `reasoning` field projects to Anthropic `thinking` block
        let chat_reasoning = json!({
            "id": "cr1",
            "model": "gpt-5",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "ok", "reasoning": "plan first" },
                "finish_reason": "stop"
            }]
        });
        match project_client_response(WireProtocol::AnthropicMessages, chat_reasoning, false, "claude-3") {
            DeliverySettlementOutcome::Json(body) => {
                assert_eq!(body["content"][0]["type"], "thinking");
                assert_eq!(body["content"][0]["thinking"], "plan first");
                assert_eq!(body["content"][1]["type"], "text");
                assert_eq!(body["content"][1]["text"], "ok");
            }
            other => panic!("expected Anthropic JSON, got {other:?}"),
        }
    }

    #[test]
    fn refusal_and_content_filter_remain_deliverable() {
        let refusal_canon = normalize_upstream_response(
            WireProtocol::OpenAiResponses,
            json!({
                "id": "ref1",
                "model": "gpt-4o",
                "output": [{
                    "type": "message",
                    "content": [{ "type": "refusal", "refusal": "cannot comply" }]
                }],
                "incomplete_details": { "reason": "content_filter" }
            }),
        );
        assert_eq!(refusal_canon["choices"][0]["message"]["refusal"], "cannot comply");
        assert_eq!(refusal_canon["choices"][0]["finish_reason"], "content_filter");

        match project_client_response(WireProtocol::AnthropicMessages, refusal_canon.clone(), false, "claude-3") {
            DeliverySettlementOutcome::Json(body) => assert_eq!(body["stop_reason"], "refusal"),
            other => panic!("expected deliverable refusal JSON, got {other:?}"),
        }
        match project_client_response(WireProtocol::GeminiChat, refusal_canon, false, "gemini-2.0") {
            DeliverySettlementOutcome::Json(body) => {
                assert_eq!(body["candidates"][0]["finishReason"], "SAFETY");
            }
            other => panic!("expected deliverable Gemini SAFETY JSON, got {other:?}"),
        }

        // Empty text with finish_reason=content_filter must NOT become Empty502
        let cf_only = normalize_upstream_response(
            WireProtocol::GeminiChat,
            json!({
                "candidates": [{ "content": { "parts": [] }, "finishReason": "SAFETY" }],
                "modelVersion": "gemini-2.0"
            }),
        );
        assert_eq!(cf_only["choices"][0]["finish_reason"], "content_filter");
        match project_client_response(WireProtocol::OpenAiChat, cf_only, false, "gemini-2.0") {
            DeliverySettlementOutcome::Json(body) => {
                assert_eq!(body["choices"][0]["finish_reason"], "content_filter");
            }
            other => panic!("expected deliverable content_filter, got {other:?}"),
        }
    }

    #[test]
    fn multipart_content_and_tool_results_relay_across_protocols() {
        let chat_img = json!({
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": "describe" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
                ]
            }]
        });
        let to_ant = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::OpenAiChat,
                    target_protocol: WireProtocol::AnthropicMessages,
                    body: chat_img.clone(),
                    model: "claude-3".to_owned(),
                },
            )
            .expect("chat -> anthropic image");
        assert_eq!(to_ant.body["messages"][0]["content"][1]["type"], "image");
        assert_eq!(to_ant.body["messages"][0]["content"][1]["source"]["media_type"], "image/png");

        let to_gem = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::AnthropicMessages,
                    target_protocol: WireProtocol::GeminiChat,
                    body: to_ant.body,
                    model: "gemini-2.0".to_owned(),
                },
            )
            .expect("anthropic -> gemini inlineData");
        assert_eq!(to_gem.body["contents"][0]["parts"][1]["inlineData"]["data"], "AAAA");

        let to_resp = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::GeminiChat,
                    target_protocol: WireProtocol::OpenAiResponses,
                    body: to_gem.body,
                    model: "gpt-4o".to_owned(),
                },
            )
            .expect("gemini -> responses input_image");
        assert_eq!(to_resp.body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(to_resp.body["input"][0]["content"][1]["type"], "input_image");

        // Gemini functionResponse -> Anthropic tool_result
        let gem_tr = json!({
            "contents": [
                { "role": "model", "parts": [{ "functionCall": { "name": "lookup", "args": { "q": "x" } } }] },
                { "role": "user", "parts": [{ "functionResponse": { "name": "lookup", "response": { "hit": true } } }] }
            ]
        });
        let gem_to_ant = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::GeminiChat,
                    target_protocol: WireProtocol::AnthropicMessages,
                    body: gem_tr,
                    model: "claude-3".to_owned(),
                },
            )
            .expect("gemini -> anthropic tool_use/result");
        assert_eq!(gem_to_ant.body["messages"][0]["content"][0]["type"], "tool_use");
        assert_eq!(gem_to_ant.body["messages"][1]["content"][0]["type"], "tool_result");
        assert_eq!(gem_to_ant.body["messages"][1]["content"][0]["tool_use_id"], "lookup");
    }

    #[test]
    fn projects_history_images_to_text_placeholder() {
        let chat = project_history_images_to_text(&json!({
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": "old" },
                    { "type": "image_url", "image_url": { "url": "https://x/a.png" } },
                    { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AA" } }
                ]
            }]
        }));
        assert_eq!(chat["messages"][0]["content"][1]["text"], HISTORICAL_IMAGE_PLACEHOLDER);
        assert_eq!(chat["messages"][0]["content"][2]["text"], HISTORICAL_IMAGE_PLACEHOLDER);

        let resp = project_history_images_to_text(&json!({
            "input": [{ "role": "user", "content": [{ "type": "input_image", "image_url": "https://x/b.png" }] }]
        }));
        assert_eq!(resp["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(resp["input"][0]["content"][0]["text"], HISTORICAL_IMAGE_PLACEHOLDER);

        let gem = project_history_images_to_text(&json!({
            "contents": [{ "role": "user", "parts": [{ "inlineData": { "mimeType": "image/png", "data": "BB" } }] }]
        }));
        assert_eq!(gem["contents"][0]["parts"][0]["text"], HISTORICAL_IMAGE_PLACEHOLDER);
    }

    #[test]
    fn continuation_bind_circuit_covers_bind_miss_refill_and_stop() {
        let run = |input| {
            v4_protocol_continuation_bind_circuit()
                .run(&DEFAULT_CONTINUATION_BIND_POLICY, input)
                .expect("circuit executes")
        };
        assert_eq!(
            run(ContinuationBindInput {
                has_previous_response_id: false,
                found_history: false,
                refill_count: 0,
                needs_refill: false,
            }),
            ContinuationBindOutcome::NoContinuation
        );
        assert_eq!(
            run(ContinuationBindInput {
                has_previous_response_id: true,
                found_history: true,
                refill_count: 0,
                needs_refill: false,
            }),
            ContinuationBindOutcome::BindHistory
        );
        assert_eq!(
            run(ContinuationBindInput {
                has_previous_response_id: true,
                found_history: false,
                refill_count: 0,
                needs_refill: false,
            }),
            ContinuationBindOutcome::HistoryMiss
        );
        assert_eq!(
            run(ContinuationBindInput {
                has_previous_response_id: true,
                found_history: true,
                refill_count: 0,
                needs_refill: true,
            }),
            ContinuationBindOutcome::Refill { next_refill_count: 1 }
        );
        assert_eq!(
            run(ContinuationBindInput {
                has_previous_response_id: true,
                found_history: true,
                refill_count: 1,
                needs_refill: true,
            }),
            ContinuationBindOutcome::Stop {
                reason: "REFILL_BUDGET_EXHAUSTED"
            }
        );
        assert!(should_refill_attempt(&DEFAULT_CONTINUATION_BIND_POLICY, 0, true));
        assert!(!should_refill_attempt(&DEFAULT_CONTINUATION_BIND_POLICY, 1, true));
        assert!(!should_refill_attempt(&DEFAULT_CONTINUATION_BIND_POLICY, 0, false));
    }
}
