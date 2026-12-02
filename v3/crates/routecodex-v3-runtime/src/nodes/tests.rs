use super::{
    build_v3_chat_req_04_standardized_from_v3_server_03,
    build_v3_req_04_standardized_responses_from_v3_server_03,
    build_v3_router_request_facts_for_entry, build_v3_router_request_facts_for_entry_with_control,
    build_v3_router_request_facts_from_v3_req_04,
    build_v3_router_request_facts_from_v3_req_04_chat, build_v3_server_03_http_request_raw,
    build_v3_server_03_http_request_raw_with_purpose,
    build_v3_server_03_http_request_raw_with_purpose_and_scope, V3RequestPurpose,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_error::V3ProviderFailureSessionScope;
use serde_json::json;

#[test]
fn estimated_turns_ignore_tool_results_and_only_use_the_protocol_history() {
    let responses = json!({
        "input": [
            {"role":"system","content":"instructions"},
            {"role":"user","content":"question"},
            {"type":"reasoning"},
            {"type":"function_call","call_id":"call-1"},
            {"type":"function_call_output","call_id":"call-1","output":"result"},
            {"type":"message","role":"assistant","content":"answer"},
            {"role":"user","content":"current"}
        ],
        "messages": [{"role":"user"}, {"role":"assistant"}, {"role":"assistant"}]
    });
    assert_eq!(super::estimate_history_turns(&responses, "responses"), 3);
    assert_eq!(super::estimate_history_turns(&responses, "openai_chat"), 3);
    let continuation = json!({"input":[
        {"role":"user","content":"question"},
        {"type":"function_call","call_id":"call-1"},
        {"type":"function_call_output","call_id":"call-1","output":"result"}
    ]});
    assert_eq!(super::estimate_history_turns(&continuation, "responses"), 2);
    for (call, output) in [
        ("custom_tool_call", "custom_tool_call_output"),
        ("tool_call", "tool_call_output"),
    ] {
        let continuation = json!({"input":[
            {"role":"user","content":"question"},
            {"type":call,"call_id":"call-1"},
            {"type":output,"call_id":"call-1","output":"result"}
        ]});
        assert_eq!(super::estimate_history_turns(&continuation, "responses"), 2);
    }
    let anthropic = json!({"messages":[
        {"role":"user","content":"question"},
        {"role":"assistant","content":[{"type":"tool_use","id":"tool-1"}]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"tool-1"}]}
    ]});
    assert_eq!(super::estimate_history_turns(&anthropic, "anthropic"), 2);
    let gemini = json!({"contents":[
        {"parts":[{"text":"question"}]},
        {"role":"model","parts":[{"functionCall":{"name":"lookup"}}]},
        {"parts":[{"functionResponse":{"name":"lookup"}}]}
    ]});
    assert_eq!(super::estimate_history_turns(&gemini, "gemini"), 2);
    let responses_hosted_and_agent = json!({"input":[
        {"role":"user","content":"start"},
        {"type":"agent_message","content":[{"type":"output_text","text":"step 1"}]},
        {"type":"web_search_call","id":"ws_1","status":"completed"},
        {"type":"tool_search_call","call_id":"ts_1"},
        {"type":"tool_search_output","call_id":"ts_1","output":"ok"},
        {"type":"local_shell_call","call_id":"sh_1"},
        {"type":"local_shell_call_output","call_id":"sh_1","output":"ok"},
        {"type":"apply_patch_call","call_id":"ap_1"},
        {"type":"apply_patch_call_output","call_id":"ap_1","output":"ok"},
        {"role":"user","content":"next"}
    ]});
    assert_eq!(
        super::estimate_history_turns(&responses_hosted_and_agent, "responses"),
        6
    );
    let compact = build_v3_router_request_facts_for_entry_with_control(
        &responses,
        "responses",
        None,
        true,
        None,
    );
    assert_eq!(compact.estimated_history_turns, None);
}

const TEST_LONGCONTEXT_THRESHOLD_TOKENS: Option<u64> = Some(180_000);

#[test]
fn req04_carries_listener_port_as_typed_scope_only() {
    let raw = build_v3_server_03_http_request_raw_with_purpose_and_scope(
        "server".to_string(),
        V3ProviderFailureSessionScope::new("server", "default", "request").expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/responses".to_string(),
        V3RequestPurpose::Conversation,
        Some(7777),
        Some("responses-pipeline-1".to_string()),
        json!({"model":"gpt-5.5","input":[]}),
    );
    let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("Responses inbound must preserve typed scope");
    assert_eq!(normalized.port, Some(7777));
    assert_eq!(
        normalized.pipeline_id.as_deref(),
        Some("responses-pipeline-1")
    );
    assert!(normalized.body.get("port").is_none());
}

#[test]
fn req04_preserves_responses_data_for_retired_previous_response_id() {
    let raw = build_v3_server_03_http_request_raw(
        "server".to_string(),
        V3ProviderFailureSessionScope::new("server", "default", "request").expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/responses".to_string(),
        json!({
            "model":"gpt-5.5",
            "previous_response_id":"resp_typed_1",
            "input":[{"role":"user","content":[{"type":"input_text","text":"hello"}]}],
            "include":["reasoning.encrypted_content"]
        }),
    );

    let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("Responses inbound must preserve same-protocol data");

    assert!(normalized.body.get("messages").is_none());
    assert!(normalized.body.get("input").is_some());
    assert_eq!(normalized.body["include"][0], "reasoning.encrypted_content");
    assert_eq!(normalized.body["previous_response_id"], "resp_typed_1");
}

#[test]
fn req04_treats_null_previous_response_id_as_fresh_request() {
    let raw = build_v3_server_03_http_request_raw(
        "server".to_string(),
        V3ProviderFailureSessionScope::new("server", "default", "request").expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/responses".to_string(),
        json!({
            "model":"gpt-5.5",
            "previous_response_id": null,
            "input":[{"role":"user","content":[{"type":"input_text","text":"hello"}]}]
        }),
    );

    let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("null previous_response_id is semantically absent");

    assert!(normalized.body["previous_response_id"].is_null());
    assert_eq!(normalized.body["model"], "gpt-5.5");
}

#[test]
fn req04_responses_keeps_history_tool_image_and_call_pairing() {
    let raw = build_v3_server_03_http_request_raw(
        "server".to_string(),
        V3ProviderFailureSessionScope::new("server", "default", "request").expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/responses".to_string(),
        json!({
            "model": "gpt-5.5",
            "input": [
                {"type":"message","role":"user","content":[{"type":"input_text","text":"look"}]},
                {"type":"function_call","call_id":"call_hist","name":"read_image","arguments":"{}"},
                {"type":"function_call_output","call_id":"call_hist","output":[
                    {"type":"input_image","image_url":"data:image/png;base64,HISTORY_TOOL"}
                ]},
                {"type":"message","role":"assistant","content":[{"type":"output_text","text":"seen"}]},
                {"type":"message","role":"user","content":[{"type":"input_text","text":"explain"}]}
            ]
        }),
    );

    let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("Responses Req04 must normalize");

    assert_eq!(
        normalized.body["input"][2]["call_id"], "call_hist",
        "history tool call pairing must survive standardization"
    );
    assert_eq!(
        normalized.body["input"][2]["output"][0]["image_url"], "data:image/png;base64,HISTORY_TOOL",
        "history tool image bytes must survive standardization"
    );
}

#[test]
fn anthropic_messages_req04_preserves_entry_protocol_for_route_facts() {
    let raw = build_v3_server_03_http_request_raw(
        "server".to_string(),
        V3ProviderFailureSessionScope::new("server", "default", "request").expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/messages".to_string(),
        json!({
            "model": "claude-client-alias",
            "messages": [{"role": "user", "content": "call pwd"}],
            "tools": [{"name": "pwd", "description": "cwd", "input_schema": {"type": "object"}}]
        }),
    );
    let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("Anthropic messages request must normalize");
    let facts = super::build_v3_router_request_facts_from_v3_req_04(
        &normalized,
        &hosted_websearch_manifest_for_routing_facts(),
    );

    assert_eq!(facts.entry_protocol, "anthropic");
}

#[test]
fn auxiliary_compaction_purpose_reaches_responses_route_facts() {
    let raw = build_v3_server_03_http_request_raw_with_purpose(
        "controlled".to_string(),
        V3ProviderFailureSessionScope::new("controlled", "controlled", "request")
            .expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/responses".to_string(),
        V3RequestPurpose::AuxiliaryCompaction,
        json!({
            "model": "gpt-5.5",
            "input": "compact this conversation"
        }),
    );
    let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("auxiliary compaction must normalize as Responses");
    let facts = super::build_v3_router_request_facts_from_v3_req_04(
        &normalized,
        &hosted_websearch_manifest_for_routing_facts(),
    );

    assert_eq!(facts.route_classification.route_name, "compact");
    assert!(facts
        .route_classification
        .reasoning
        .contains("compact:registered-ingress"));
}

#[test]
fn declared_web_search_tool_does_not_activate_web_search_route() {
    let request = serde_json::json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "fix the routing bug"}],
        "tools": [{"type": "function", "function": {
            "name": "web_search",
            "description": "search the web",
            "parameters": {"type": "object"}
        }}]
    });

    let facts = build_v3_router_request_facts_for_entry(&request, "chat", None);
    assert_ne!(
        facts.route_classification.route_name, "web_search",
        "declared tools are not current-turn web-search evidence"
    );
    assert!(!facts
        .route_classification
        .required_capabilities
        .iter()
        .any(|capability| capability == "web_search"));
}

#[test]
fn client_function_tool_named_web_search_does_not_contribute_hosted_capability() {
    // 回归：客户端本地 function 工具即使名为 web_search，也只贡献 tools 面，
    // 不得强制 hosted web_search 能力（否则普通工具列表把请求收窄到仅
    // web_search-capable 候选，cooldown 时 pool 耗尽投影 502）。
    let request = serde_json::json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "continue"}],
        "tools": [{"type": "function", "function": {
            "name": "web_search",
            "description": "client-side web search",
            "parameters": {"type": "object"}
        }}]
    });
    let facts = build_v3_router_request_facts_for_entry(&request, "chat", None);
    assert!(
        facts.capabilities.contains("tools"),
        "client-local function tool must still contribute tools surface: {:?}",
        facts.capabilities
    );
    assert!(
            !facts.capabilities.contains("web_search"),
            "client-local function tool named web_search must not force hosted web_search capability: {:?}",
            facts.capabilities
        );
}

#[test]
fn hosted_search_declaration_does_not_route_tool_result_continuation() {
    let manifest = hosted_websearch_manifest_for_routing_facts();
    let request = serde_json::json!({
        "model": "MiniMax-M3",
        "messages": [
            {"role": "user", "content": "read this file"},
            {"role": "assistant", "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "call_1", "content": "file contents"}
        ],
        "tools": [{"type": "web_search"}]
    });
    let facts = build_v3_router_request_facts_for_entry_with_control(
        &request,
        "chat",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        false,
        Some(&manifest),
    );
    assert!(!facts.capabilities.contains("web_search"));
    assert_ne!(facts.route_classification.route_name, "web_search");
}

#[test]
fn client_function_tool_named_web_search_stays_tools_only_with_manifest() {
    // 客户端本地 function 工具 web_search 依然不是 hosted 声明：只有标准
    // hosted 形状（type=web_search / web_search_preview / web_search_20250305）
    // 才贡献 hosted web_search 能力。
    let manifest = hosted_websearch_manifest_for_routing_facts();
    let request = serde_json::json!({
        "model": "MiniMax-M3",
        "messages": [{"role": "user", "content": "search routecodex"}],
        "tools": [{"type": "function", "function": {
            "name": "web_search",
            "description": "client-side web search",
            "parameters": {"type": "object"}
        }}]
    });
    let facts = build_v3_router_request_facts_for_entry_with_control(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        false,
        Some(&manifest),
    );
    assert!(
        facts.capabilities.contains("tools"),
        "client-local function tool must still contribute tools surface: {:?}",
        facts.capabilities
    );
    assert!(
        !facts.capabilities.contains("web_search"),
        "client-local function tool must not force hosted web_search capability: {:?}",
        facts.capabilities
    );
}

#[test]
fn req04_rejects_malformed_previous_response_id_instead_of_starting_fresh() {
    for previous_response_id in [json!(""), json!(42), json!({"id":"resp_1"}), json!([])] {
        let raw = build_v3_server_03_http_request_raw(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            json!({
                "model":"gpt-5.5",
                "previous_response_id": previous_response_id,
                "input":"hello"
            }),
        );

        let error = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect_err("malformed previous_response_id must fail before routing");
        assert_eq!(
            error,
            "previous_response_id must be null or a non-empty string"
        );
    }
}

#[test]
fn v3_routing_token_estimate_omits_image_payload_bytes() {
    let base = json!({
        "model": "gpt-5.6-sol",
        "input": [
            {
                "role": "user",
                "content": [
                    { "type": "input_text", "text": "Describe this image." }
                ]
            }
        ],
        "tools": []
    });
    let with_image = json!({
        "model": "gpt-5.6-sol",
        "input": [
            {
                "role": "user",
                "content": [
                    { "type": "input_text", "text": "Describe this image." },
                    {
                        "type": "input_image",
                        "image_url": {
                            "url": format!("data:image/png;base64,{}", "A".repeat(1_200_000))
                        }
                    }
                ]
            }
        ],
        "tools": []
    });

    let base_tokens = build_v3_router_request_facts_for_entry(
        &base,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    )
    .input_tokens;
    let image_tokens = build_v3_router_request_facts_for_entry(
        &with_image,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    )
    .input_tokens;

    assert!(
            image_tokens <= base_tokens + 8,
            "V3 routing token estimate must omit image/base64 bytes like the V2 Rust estimator; base={base_tokens}, image={image_tokens}"
        );
}

#[test]
fn v3_routing_facts_use_protocol_image_as_multimodal_signal() {
    let request = json!({
        "model": "gpt-5.6-sol",
        "input": [
            {
                "role": "user",
                "content": [
                    {"type": "input_text", "text": "Describe this image."},
                    {"type": "input_image", "image_url": {"url": "data:image/png;base64,AAAA"}}
                ]
            }
        ],
        "tools": []
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert!(facts.capabilities.contains("multimodal"));
    assert!(facts.capabilities.contains("vision"));
}

#[test]
fn v3_chat_direct_facts_current_turn_image_with_tool_history_routes_multimodal() {
    // 用户 TUI（pocketcode）真实特征：多轮工具历史 + reasoning_content + 当前轮图。
    // direct chat 路径 facts 必须仍识别当前轮图为 multimodal（曾落 default 打到
    // opencode-go 上游 → 400 unknown variant image_url）。
    let raw = build_v3_server_03_http_request_raw(
        "server".to_string(),
        V3ProviderFailureSessionScope::new("server", "default", "request").expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/chat/completions".to_string(),
        json!({
            "model": "deepseek-v4-flash",
            "messages": [
                {"role": "user", "content": "帮我看看当前仓库的改动"},
                {"role": "assistant", "content": null, "reasoning_content": "思考",
                 "tool_calls": [{"id": "call_1", "type": "function",
                                 "function": {"name": "bash", "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "call_1", "content": " M package.json"},
                {"role": "user", "content": "好的，继续"},
                {"role": "assistant", "content": "已看到", "reasoning_content": "确认"},
                {"role": "user", "content": [
                    {"type": "text", "text": "这张截图里有什么？"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
                ]}
            ]
        }),
    );
    let normalized =
        build_v3_chat_req_04_standardized_from_v3_server_03(raw).expect("chat req04 normalize");
    let facts = build_v3_router_request_facts_from_v3_req_04_chat(
        &normalized,
        &hosted_websearch_manifest_for_routing_facts(),
    );
    assert!(
        facts.capabilities.contains("multimodal"),
        "current-turn image with tool history must route multimodal; caps={:?}",
        facts.capabilities
    );
}

#[test]
fn v3_routing_facts_ignore_client_metadata_image_claim_without_protocol_image() {
    let request = json!({
        "model": "gpt-5.6-sol",
        "metadata": {"hasImageAttachment": true},
        "input": [{
            "role": "user",
            "content": [
                {"type": "input_text", "text": "Describe this image [Image #1]."}
            ]
        }]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert!(!facts.capabilities.contains("multimodal"));
    assert!(!facts.capabilities.contains("vision"));
}

#[test]
fn v3_routing_facts_ignore_client_runtime_control_metadata() {
    let request = json!({
        "model": "gpt-5.5",
        "metadata": {"runtime_control": {"serverToolFollowup": true}},
        "input": [{"role":"user","content":"continue"}]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert_eq!(facts.route_classification.route_name, "thinking");
    assert_eq!(
        facts.route_classification.candidates,
        ["thinking", "default"]
    );
}

#[test]
fn v3_routing_facts_do_not_model_stream_as_capability() {
    let request = json!({
        "model": "gpt-5.5",
        "stream": true,
        "input": [
            {
                "role": "user",
                "content": [
                    {"type": "input_text", "text": "ping"}
                ]
            }
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert!(facts.capabilities.contains("text"));
    assert!(
        !facts.capabilities.contains("streaming"),
        "stream is a transport intent, not a routing/model capability"
    );
}

#[test]
fn v3_routing_facts_do_not_use_reasoning_as_route_signal() {
    let request = json!({
        "model": "gpt-5.5",
        "reasoning": {"effort": "medium"},
        "input": [
            {"role":"user","content":"apply the patch"},
            {
                "type":"custom_tool_call",
                "name":"apply_patch",
                "call_id":"call_patch",
                "input":"*** Begin Patch\n*** Update File: a\n*** End Patch"
            },
            {
                "type":"custom_tool_call_output",
                "call_id":"call_patch",
                "output":"Done!"
            }
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert_eq!(facts.route_classification.route_name, "coding");
    assert!(!facts.capabilities.contains("coding"));
    assert!(!facts.capabilities.contains("thinking"));
    assert!(!facts.capabilities.contains("reasoning"));
}

#[test]
fn v3_routing_facts_mark_current_user_input_as_thinking() {
    let request = json!({
        "model": "gpt-5.5",
        "input": [{"role":"user","content":"继续按照合同进行修复"}]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert!(
        !facts.capabilities.contains("thinking"),
        "thinking is a route classification, not a target capability: {:?}",
        facts.capabilities
    );
    assert_eq!(facts.route_classification.route_name, "thinking");
    assert_eq!(
        facts.route_classification.candidates,
        ["thinking", "default"]
    );
}

#[test]
fn v3_routing_facts_use_configured_longcontext_threshold() {
    let request = json!({
        "model": "gpt-5.5",
        "input": [{"role":"user","content":"short request"}]
    });

    let below_configured_threshold =
        build_v3_router_request_facts_for_entry(&request, "responses", Some(10_000));
    assert_eq!(
        below_configured_threshold.route_classification.route_name,
        "thinking"
    );

    let at_configured_threshold =
        build_v3_router_request_facts_for_entry(&request, "responses", Some(1));
    assert_eq!(
        at_configured_threshold.route_classification.route_name,
        "longcontext"
    );
    assert_eq!(
        at_configured_threshold.route_classification.candidates,
        ["longcontext", "thinking", "default"]
    );
}

#[test]
fn v3_routing_long_context_ignores_long_completed_history() {
    let request = json!({
        "model": "gpt-5.5",
        "input": [
            {"role":"user","content":"alpha beta gamma delta ".repeat(4_000)},
            {"role":"assistant","content":"history response"},
            {"role":"user","content":"short current request"}
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(&request, "responses", Some(1_000));

    assert!(
        facts.input_tokens >= 1_000,
        "complete request tokens must remain available for provider capacity: {}",
        facts.input_tokens
    );
    assert!(
        facts.current_turn_input_tokens < 1_000
            && facts.current_turn_input_tokens < facts.input_tokens,
        "current-turn tokens must exclude completed history: current={} full={}",
        facts.current_turn_input_tokens,
        facts.input_tokens
    );
    assert_eq!(
        facts.route_classification.route_name, "thinking",
        "completed history must not satisfy the current-turn longcontext threshold"
    );
    assert!(!facts
        .route_classification
        .candidates
        .iter()
        .any(|candidate| candidate == "longcontext"));
}

#[test]
fn v3_routing_long_context_isolation_reaches_public_router_facts_builder() {
    let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.controlled]
bind = "127.0.0.1"
port = 1
routing_group = "controlled"
[providers.mm]
type = "anthropic"
base_url = "https://api.minimaxi.com/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_KEY" }] }
[providers.mm.models.MiniMax-M3]
wire_name = "MiniMax-M3"
capabilities = ["text", "tools"]
[route_groups.controlled.pools.longcontext]
selection = { strategy = "priority" }
match = { precedence = 1, min_input_tokens = 1_000 }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
[route_groups.controlled.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap();
    let raw = build_v3_server_03_http_request_raw(
        "controlled".to_string(),
        V3ProviderFailureSessionScope::new("controlled", "default", "request")
            .expect("failure scope"),
        "request".to_string(),
        "execution".to_string(),
        "POST".to_string(),
        "/v1/responses".to_string(),
        json!({
            "model": "gpt-5.5",
            "input": [
                {"role":"user","content":"alpha beta gamma delta ".repeat(4_000)},
                {"role":"assistant","content":"history response"},
                {"role":"user","content":"short current request"}
            ]
        }),
    );
    let standardized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
        .expect("Responses req04 must normalize");
    let facts = build_v3_router_request_facts_from_v3_req_04(&standardized, &manifest);

    assert!(
        facts.input_tokens >= 1_000,
        "public builder must preserve complete request capacity tokens: {}",
        facts.input_tokens
    );
    assert!(
            facts.current_turn_input_tokens < 1_000
                && facts.current_turn_input_tokens < facts.input_tokens,
            "public builder must keep current-turn tokens separate from full capacity: current={} full={}",
            facts.current_turn_input_tokens,
            facts.input_tokens
        );
    assert_eq!(
        facts.route_classification.route_name, "thinking",
        "public builder must classify only the current turn"
    );
}

#[test]
fn v3_routing_long_context_uses_active_tool_segment() {
    let request = json!({
        "model": "gpt-5.5",
        "input": [
            {"role":"user","content":"short history"},
            {"role":"assistant","content":"history response"},
            {"role":"user","content":"inspect the current result"},
            {
                "type":"function_call",
                "call_id":"call_current",
                "name":"exec_command",
                "arguments":"{\"cmd\":\"cargo test\"}"
            },
            {
                "type":"function_call_output",
                "call_id":"call_current",
                "output":"alpha beta gamma delta ".repeat(4_000)
            }
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(&request, "responses", Some(1_000));

    assert_eq!(
        facts.route_classification.route_name, "longcontext",
        "current-turn tool output must count toward the current-turn threshold"
    );
    assert_eq!(
        facts.route_classification.candidates,
        ["longcontext", "tools", "default"]
    );
}

#[test]
fn v3_routing_current_turn_image_survives_history_without_long_context() {
    let request = json!({
        "model": "gpt-5.5",
        "messages": [
            {"role":"user","content":[
                {"type":"text","text":"alpha beta gamma delta ".repeat(4_000)},
                {"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}
            ]},
            {"role":"assistant","content":"history response"},
            {"role":"user","content":[
                {"type":"text","text":"describe this"},
                {"type":"image_url","image_url":{"url":"data:image/png;base64,BBBB"}}
            ]}
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(&request, "openai_chat", Some(1_000));

    assert!(facts.capabilities.contains("multimodal"));
    assert_eq!(facts.route_classification.route_name, "multimodal");
    assert!(
        !facts
            .route_classification
            .candidates
            .iter()
            .any(|candidate| candidate == "longcontext"),
        "historical content must not trigger longcontext for a short current image turn"
    );
}

#[test]
fn v3_routing_facts_mark_declared_codex_tool_surface_for_tools_pool() {
    let request = json!({
        "model": "gpt-5.5",
        "input": [
            {
                "role": "developer",
                "tools": [
                    {"type":"function","name":"exec_command"},
                    {"type":"function","name":"apply_patch"},
                    {"type":"function","name":"tool_search"}
                ],
                "type": "additional_tools"
            },
            {"role":"user","content":"继续实现并验证"}
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert_eq!(facts.route_classification.route_name, "thinking");
    assert!(!facts.capabilities.contains("thinking"));
    assert!(facts.capabilities.contains("tools"));
    assert!(!facts.capabilities.contains("coding"));
    assert!(!facts.capabilities.contains("search"));
}

#[test]
fn v3_routing_facts_ignore_stringified_tool_surface_text() {
    let request = json!({
        "model": "gpt-5.5",
        "input": "[{\"role\":\"developer\",\"type\":\"additional_tools\",\"tools\":[{\"type\":\"function\",\"name\":\"exec_command\"}]}]",
        "messages": [{"role":"user","content":"继续实现并验证"}]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert!(!facts.capabilities.contains("tools"));
}

#[test]
fn v3_routing_facts_canonical_web_search_tool_declaration_contributes_capability() {
    // canonical（responses → chat）的 tools 数组含标准 `{"type":"web_search"}`
    // 声明（responses web_search item 转换形状）时必须产生 hosted web_search
    // 能力——真实路由的 facts 在 canonical 上构建（kernel/foundation 传 req04
    // 的 canonical payload），仅检测原始 input part 或 function/custom
    // websearch 名都会漏检 → web_search pool 不命中、落 default（真实故障 20260808）。
    let manifest = hosted_websearch_manifest_for_routing_facts();
    let request = json!({
        "model": "MiniMax-M3",
        "messages": [{"role": "user", "content": "search routecodex"}],
        "tools": [{"type": "web_search"}]
    });
    let facts = build_v3_router_request_facts_for_entry_with_control(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        false,
        Some(&manifest),
    );
    assert!(
        facts.capabilities.contains("web_search"),
        "canonical web_search tool declaration must contribute web_search capability: {:?}",
        facts.capabilities
    );
}

#[test]
fn v3_routing_facts_anthropic_hosted_web_search_20250305_declaration_contributes_capability() {
    // anthropic hosted server tool 风格声明（`{"type":"web_search_20250305",
    // "name":"web_search"}`，MiniMax/Anthropic hosted web_search）与 responses
    // 标准 `{"type":"web_search"}` 是两种 web search capability 形状，都必须
    // 贡献 web_search 路由能力（声明决定路由）——否则 anthropic 入口的 hosted
    // web_search 声明不命中 web_search 池、落 default（真实故障风险）。
    let manifest = hosted_websearch_manifest_for_routing_facts();
    let request = json!({
        "model": "MiniMax-M3",
        "messages": [{"role": "user", "content": "search routecodex"}],
        "tools": [{"type": "web_search_20250305", "name": "web_search"}]
    });
    let facts = build_v3_router_request_facts_for_entry_with_control(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        false,
        Some(&manifest),
    );
    assert!(
            facts.capabilities.contains("web_search"),
            "anthropic hosted web_search_20250305 declaration must contribute web_search capability: {:?}",
            facts.capabilities
        );
}

#[test]
fn v3_routing_facts_canonical_web_search_declaration_contributes_for_any_model() {
    // provider 原生 hosted web_search 声明与请求 model 无关，只要最新消息
    // 是用户消息就贡献 web_search 路由能力；RCC 不再执行本地搜索。
    let manifest = hosted_websearch_manifest_for_routing_facts();
    let request = json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "continue"}],
        "tools": [{"type": "web_search"}]
    });
    let facts = build_v3_router_request_facts_for_entry_with_control(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        false,
        Some(&manifest),
    );
    assert!(
        facts.capabilities.contains("web_search"),
        "hosted web_search declaration must contribute for any model: {:?}",
        facts.capabilities
    );
}

fn hosted_websearch_manifest_for_routing_facts() -> routecodex_v3_config::V3Config05ManifestPublished
{
    compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.controlled]
bind = "127.0.0.1"
port = 1
routing_group = "controlled"
[providers.mm]
type = "anthropic"
base_url = "https://api.minimaxi.com/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_KEY" }] }
[providers.mm.models.MiniMax-M3]
wire_name = "MiniMax-M3"
capabilities = ["text", "tools", "web_search"]
web_search_execution_mode = "native_remote_search_tool_mix"
[route_groups.controlled.pools.web_search]
selection = { strategy = "priority" }
match = { precedence = 20, required_capabilities = ["web_search"] }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
[route_groups.controlled.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap()
}

#[test]
fn v3_routing_facts_current_turn_web_search_input_part_contributes_capability() {
    // 当前轮显式 web_search part（Responses input 数组）必须产生 web_search
    // 能力（否则 web_search pool 不命中、落 default——真实故障 20260808）。
    let request = json!({
        "model": "MiniMax-M3",
        "input": [
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "search routecodex"}, {"type": "web_search", "query": "routecodex"}]
            }
        ]
    });
    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );
    assert!(
        facts.capabilities.contains("web_search"),
        "responses input web_search part must contribute web_search capability: {:?}",
        facts.capabilities
    );
}

#[test]
fn v3_routing_facts_classify_actual_current_turn_tools() {
    let classify = |name: &str, arguments: serde_json::Value| {
        let request = json!({
            "model": "gpt-5.5",
            "tools": [{"type":"web_search"}],
            "input": [
                {"role":"user","content":"continue"},
                {
                    "type":"function_call",
                    "name":name,
                    "call_id":"call_tool",
                    "arguments":arguments
                },
                {
                    "type":"function_call_output",
                    "call_id":"call_tool",
                    "output":"ok"
                }
            ]
        });
        build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        )
    };

    let thinking = classify("exec_command", json!({"cmd":"cat src/lib.rs"}));
    assert_eq!(thinking.route_classification.route_name, "thinking");
    assert!(!thinking.capabilities.contains("thinking"));
    assert!(!thinking.capabilities.contains("web_search"));

    let search = classify("exec_command", json!({"cmd":"rg -n route src"}));
    assert_eq!(search.route_classification.route_name, "search");
    assert!(!search.capabilities.contains("search"));

    let tools = classify("exec_command", json!({"cmd":"cargo test"}));
    assert_eq!(tools.route_classification.route_name, "tools");
    assert!(!tools.capabilities.contains("tools"));

    let web = classify("web_search", json!({"query":"latest release"}));
    assert_eq!(web.route_classification.route_name, "default");
    assert_eq!(web.route_classification.candidates, ["default"]);
    assert!(!web.capabilities.contains("web_search"));
}

#[test]
fn v3_routing_facts_ignore_historical_tools_after_new_user_turn() {
    let request = json!({
        "model": "gpt-5.5",
        "input": [
            {"role":"user","content":"search the repo"},
            {
                "type":"function_call",
                "name":"exec_command",
                "call_id":"call_old",
                "arguments":{"cmd":"rg -n route src"}
            },
            {"type":"function_call_output","call_id":"call_old","output":"old"},
            {"role":"user","content":"now explain the result"}
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert_eq!(facts.route_classification.route_name, "thinking");
    assert!(!facts.capabilities.contains("thinking"));
    assert!(!facts.capabilities.contains("search"));
    assert!(!facts.capabilities.contains("tools"));
}

#[test]
fn v3_routing_facts_classify_old_failure_sample_as_coding_not_web_search() {
    let request = json!({
        "model": "gpt-5.5",
        "metadata": null,
        "reasoning": {"effort":"medium","summary":"detailed"},
        "tools": [
            {"type":"web_search"},
            {"type":"custom","name":"apply_patch"}
        ],
        "input": [
            {"type":"message","role":"user","content":[{"type":"input_text","text":"continue"}]},
            {
                "type":"custom_tool_call",
                "name":"apply_patch",
                "call_id":"call_019fa961f9cc765083b8b8d3",
                "input":"*** Update File: v3/crates/routecodex-v3-server/src/lib.rs"
            },
            {
                "type":"custom_tool_call_output",
                "call_id":"call_019fa961f9cc765083b8b8d3",
                "output":"apply_patch verification failed"
            }
        ]
    });

    let facts = build_v3_router_request_facts_for_entry(
        &request,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    );

    assert_eq!(facts.route_classification.route_name, "coding");
    assert!(!facts.capabilities.contains("coding"));
    assert!(!facts.capabilities.contains("web_search"));
    assert_eq!(facts.route_classification.candidates, ["coding", "default"]);
}

#[test]
fn v3_routing_token_estimate_omits_stringified_media_payloads() {
    let base_input = serde_json::to_string(&json!([
        { "type": "input_text", "text": "Summarize this clip." }
    ]))
    .unwrap();
    let base = json!({
        "model": "gpt-5.6-sol",
        "input": base_input,
        "tools": []
    });
    let stringified = serde_json::to_string(&json!([
        { "type": "input_text", "text": "Summarize this clip." },
        {
            "type": "input_video",
            "video_url": format!("data:video/mp4;base64,{}", "B".repeat(1_200_000))
        }
    ]))
    .unwrap();
    let with_video = json!({
        "model": "gpt-5.6-sol",
        "input": stringified,
        "tools": []
    });

    let base_tokens = build_v3_router_request_facts_for_entry(
        &base,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    )
    .input_tokens;
    let video_tokens = build_v3_router_request_facts_for_entry(
        &with_video,
        "responses",
        TEST_LONGCONTEXT_THRESHOLD_TOKENS,
    )
    .input_tokens;

    assert!(
            video_tokens <= base_tokens + 12,
            "V3 routing token estimate must omit stringified media/base64 bytes like the V2 Rust estimator; base={base_tokens}, video={video_tokens}"
        );
}
