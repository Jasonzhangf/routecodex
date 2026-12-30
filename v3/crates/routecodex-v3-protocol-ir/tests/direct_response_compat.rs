use routecodex_v3_protocol_ir::direct_response_compat::{
    apply_v3_direct_json_response_compat, compile_direct_response_compat_plan,
    normalize_v3_direct_complete_json_response, rewrite_v3_direct_complete_response_attempt,
    DirectResponseCompatFacts, DirectResponseCompatProtocol, V3DirectResponseCompatBlock,
};
use routecodex_v3_protocol_ir::tool_markup::V3DirectDsmlContext;
use serde_json::{json, Value};

fn facts<'a>(
    protocol: DirectResponseCompatProtocol,
    profile: Option<&'a str>,
    capabilities: &'a [&'a str],
) -> DirectResponseCompatFacts<'a> {
    DirectResponseCompatFacts {
        provider_protocol: protocol,
        canonical_model_id: "gpt-5.6-sol",
        model_capabilities: capabilities,
        compatibility_profile: profile,
    }
}

#[test]
fn compat_plan_uses_configured_profile_and_canonical_model() {
    let plan = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::Responses,
        Some("responses:thinking-tags"),
        &["text", "reasoning"],
    ))
    .expect("configured profile must compile");
    assert_eq!(plan.canonical_model_id, "gpt-5.6-sol");
    assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::ThinkingTags]);
}

#[test]
fn compat_plan_does_not_guess_from_provider_or_model() {
    let mut facts = facts(DirectResponseCompatProtocol::Responses, None, &["text"]);
    facts.canonical_model_id = "cc-sol-looking-model";
    let plan = compile_direct_response_compat_plan(facts).expect("missing profile passthrough");
    assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::Passthrough]);
}

#[test]
fn compat_plan_accepts_chat_wire_profiles_for_direct() {
    for profile in [
        "chat:glm",
        "chat:glm-unsupported-prompt-cache-key-verbosity",
        "chat:minimax",
        "chat:gemini",
        "chat:lmstudio",
    ] {
        let plan = compile_direct_response_compat_plan(facts(
            DirectResponseCompatProtocol::OpenAiChat,
            Some(profile),
            &["text"],
        ))
        .unwrap_or_else(|error| panic!("chat-wire profile {profile} must compile: {error}"));
        assert_eq!(
            plan.blocks,
            vec![V3DirectResponseCompatBlock::ProviderResponseCompat],
            "profile {profile} must route through the provider response compat owner"
        );
        assert_eq!(
            plan.provider_compat_profile.as_deref(),
            Some(profile),
            "profile {profile} must be carried to the owner verbatim"
        );
    }
}

#[test]
fn compat_plan_routes_unknown_responses_profile_to_owner_not_err() {
    let plan = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::Responses,
        Some("responses:lmstudio"),
        &["text"],
    ))
    .expect("responses:lmstudio must compile through the owner");
    assert_eq!(
        plan.blocks,
        vec![V3DirectResponseCompatBlock::ProviderResponseCompat]
    );
    assert_eq!(
        plan.provider_compat_profile.as_deref(),
        Some("responses:lmstudio")
    );
}

#[test]
fn compat_plan_keeps_passthrough_for_compat_passthrough() {
    let plan = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::OpenAiChat,
        Some("compat:passthrough"),
        &["text"],
    ))
    .expect("compat:passthrough must compile");
    assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::Passthrough]);
}

#[test]
fn compat_plan_rejects_profile_protocol_mismatch() {
    let error = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::OpenAiChat,
        Some("responses:thinking-tags"),
        &["text"],
    ))
    .expect_err("responses profile must not attach to Chat direct");
    assert!(error.contains("unsupported direct response compatibility profile"));
}

#[test]
fn chat_direct_accepts_openai_compat_profile_without_response_rewrite() {
    let plan = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::OpenAiChat,
        Some("chat:openai"),
        &["text", "tools"],
    ))
    .expect("chat:openai is a declared Chat provider profile");
    assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::Passthrough]);
    let mixed_case = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::OpenAiChat,
        Some("chat:OpenAI"),
        &["text", "tools"],
    ))
    .expect("profile matching follows request compat normalization");
    assert_eq!(
        mixed_case.blocks,
        vec![V3DirectResponseCompatBlock::Passthrough]
    );
}

#[test]
fn compat_plan_requires_reasoning_capability_for_thinking_profiles() {
    for profile in ["responses:thinking-tags", "responses:deepseek-console-go"] {
        let error = compile_direct_response_compat_plan(facts(
            DirectResponseCompatProtocol::Responses,
            Some(profile),
            &["text"],
        ))
        .expect_err("thinking profile requires reasoning capability");
        assert!(error.contains("requires reasoning capability"), "{error}");
    }
    let plan = compile_direct_response_compat_plan(facts(
        DirectResponseCompatProtocol::Responses,
        Some("responses:deepseek-console-go"),
        &["thinking"],
    ))
    .expect("thinking alias authorizes reasoning capability");
    assert_eq!(
        plan.blocks,
        vec![V3DirectResponseCompatBlock::DeepseekConsoleGoResponseShape]
    );
}

#[test]
fn complete_json_response_hook_composes_tool_markup_and_thinking_normalization() {
    let mut payload = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [{
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "<thinking>plan</thinking>visible"}]
        }],
        "output_text": "<thinking>plan</thinking>visible"
    });
    normalize_v3_direct_complete_json_response(&mut payload, &V3DirectDsmlContext::default())
        .expect("complete response normalization succeeds");
    assert_eq!(payload["output"][0]["content"][0]["text"], "visible");
    assert_eq!(payload["output"][1]["type"], "reasoning");
    assert_eq!(payload["output"][1]["summary"][0]["text"], "plan");
    assert_eq!(payload["output_text"], "visible");
}

#[test]
fn complete_sse_attempt_hook_rewrites_thinking_frames() {
    let frames = vec![
        bytes::Bytes::from(
            b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"item_id\":\"msg_1\",\"content_index\":0,\"delta\":\"<thinking>plan</thinking>visible\"}\n\n".to_vec(),
        ),
        bytes::Bytes::from(
            b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"<thinking>plan</thinking>visible\"}]}]}}\n\n".to_vec(),
        ),
    ];
    let (rewritten, terminal_index) =
        rewrite_v3_direct_complete_response_attempt(&frames, 0, &V3DirectDsmlContext::default())
            .expect("complete attempt rewrite succeeds")
            .expect("thinking rewrite applies");
    assert_eq!(terminal_index, rewritten.len() - 1);
    let values = rewritten
        .iter()
        .filter_map(|frame| {
            std::str::from_utf8(frame).ok().and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .and_then(|data| serde_json::from_str::<Value>(data).ok())
            })
        })
        .collect::<Vec<_>>();
    assert!(values
        .iter()
        .any(|value| value["type"] == "response.reasoning_summary_text.delta"));
    assert!(rewritten
        .iter()
        .all(|frame| !String::from_utf8_lossy(frame).contains("<thinking>")));
}

#[test]
fn json_response_compat_applies_thinking_then_deepseek_shape() {
    let thinking = apply_v3_direct_json_response_compat(
        json!({"choices":[{"message":{"role":"assistant","content":"<thinking>plan</thinking>answer"}}]}),
        true,
        false,
    );
    assert_eq!(thinking["choices"][0]["message"]["content"], "answer");
    assert_eq!(
        thinking["choices"][0]["message"]["reasoning_content"],
        "plan"
    );

    let deepseek = apply_v3_direct_json_response_compat(
        json!({
            "output": [{
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"input\":\"ls\"}"
            }]
        }),
        false,
        true,
    );
    assert_eq!(deepseek["output"][0]["type"], "custom_tool_call");
    assert_eq!(deepseek["output"][0]["input"], "ls");
    assert!(deepseek["output"][0].get("arguments").is_none());

    let both = apply_v3_direct_json_response_compat(
        json!({
            "choices":[{"message":{"role":"assistant","content":"<thinking>plan</thinking>answer"}}],
            "output": [{"type":"function_call","name":"exec_command","arguments":"{\"input\":\"ls\"}"}]
        }),
        true,
        true,
    );
    assert_eq!(both["choices"][0]["message"]["content"], "answer");
    assert_eq!(both["output"][0]["type"], "custom_tool_call");
}
