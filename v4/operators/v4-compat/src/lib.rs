// @chip:circuit-pure
//! RouteCodex V4 declarative provider compatibility rule engine.

mod apply_circuit;
mod profiles;
mod restore;
mod sanitize;

pub use apply_circuit::{
    v4_compat_apply_circuit, CompatApplyInput, CompatApplyOutput, V4CompatApplyColdPolicy,
    COMPAT_PROFILE_PLA, DEFAULT_COMPAT_APPLY_POLICY,
};
pub use profiles::{CompatOp, CompatRule, COMPAT_PROFILES, COMPAT_PROFILE_ALIASES};
pub use restore::{
    restore_compat_response, restore_tool_namespace, sanitize_tool_namespace,
    CUSTOM_TOOL_WIRE_PREFIX,
};
pub use sanitize::{normalize_responses_function_tools, strip_foreign_encrypted_content};
pub use v4_ontology::sealed::ProviderId;

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use serde_json::{json, Value};

    fn apply_with_default(profile: Option<&str>, body: Value) -> CompatApplyOutput {
        v4_compat_apply_circuit()
            .run(
                &DEFAULT_COMPAT_APPLY_POLICY,
                CompatApplyInput {
                    profile: profile.map(str::to_owned),
                    body,
                },
            )
            .expect("compat circuit ok")
    }

    #[test]
    fn deepseek_console_and_alias_drop_store_reasoning_and_rename_tokens() {
        for name in ["responses:deepseek-console-go", "deepseek_console"] {
            let out = apply_with_default(
                Some(name),
                json!({
                    "model": "deepseek-chat",
                    "store": true,
                    "reasoning": { "effort": "high" },
                    "max_completion_tokens": 512,
                    "messages": [{ "role": "user", "content": "hi" }]
                }),
            );
            assert_eq!(out.applied_profile, "responses:deepseek-console-go");
            assert!(out.body.get("store").is_none());
            assert!(out.body.get("reasoning").is_none());
            assert!(out.body.get("max_completion_tokens").is_none());
            assert_eq!(out.body["max_tokens"], 512);
            assert_eq!(out.body["messages"][0]["content"], "hi");
        }
    }

    #[test]
    fn minimax_and_alias_drop_metadata_and_penalties() {
        for name in ["chat:minimax", "minimax_anthropic"] {
            let out = apply_with_default(
                Some(name),
                json!({
                    "model": "MiniMax-M2",
                    "metadata": { "user_id": "u1" },
                    "frequency_penalty": 0.4,
                    "presence_penalty": 0.2,
                    "temperature": 0.7
                }),
            );
            assert_eq!(out.applied_profile, "chat:minimax");
            assert!(out.body.get("metadata").is_none());
            assert!(out.body.get("frequency_penalty").is_none());
            assert!(out.body.get("presence_penalty").is_none());
            assert_eq!(out.body["temperature"], 0.7);
        }
    }

    #[test]
    fn all_eight_production_profiles_and_aliases_apply_deterministically() {
        assert_eq!(COMPAT_PROFILES.len(), 8);

        let passthrough_body = json!({
            "model": "gpt-4o-mini",
            "store": true,
            "prompt_cache_key": "k1",
            "verbosity": "high"
        });
        for name in [Some("compat:passthrough"), Some("default"), None, Some("unknown_future")] {
            let out = apply_with_default(name, passthrough_body.clone());
            assert_eq!(out.applied_profile, "compat:passthrough");
            assert_eq!(out.body, passthrough_body);
        }

        let openai = apply_with_default(
            Some("chat:openai"),
            json!({ "model": "gpt-4o", "prompt_cache_key": "k", "verbosity": "low", "stream": false }),
        );
        assert_eq!(openai.applied_profile, "chat:openai");
        assert!(openai.body.get("prompt_cache_key").is_none());
        assert!(openai.body.get("verbosity").is_none());
        assert_eq!(openai.body["stream"], false);

        let zen = apply_with_default(
            Some("chat:opencode-zen-tcm"),
            json!({
                "model": "zen-1",
                "prompt_cache_key": "k",
                "parallel_tool_calls": true,
                "max_completion_tokens": 300
            }),
        );
        assert_eq!(zen.applied_profile, "chat:opencode-zen-tcm");
        assert!(zen.body.get("prompt_cache_key").is_none());
        assert!(zen.body.get("parallel_tool_calls").is_none());
        assert!(zen.body.get("max_completion_tokens").is_none());
        assert_eq!(zen.body["max_tokens"], 300);

        let goai = apply_with_default(
            Some("anthropic:goaichat"),
            json!({ "model": "glm", "store": true, "prompt_cache_key": "k", "verbosity": "med", "max_tokens": 64 }),
        );
        assert_eq!(goai.applied_profile, "anthropic:goaichat");
        assert!(goai.body.get("store").is_none());
        assert!(goai.body.get("prompt_cache_key").is_none());
        assert!(goai.body.get("verbosity").is_none());
        assert_eq!(goai.body["max_tokens"], 64);

        for name in ["responses:custom-tool-function", "custom_tool_function"] {
            let out = apply_with_default(
                Some(name),
                json!({ "parallel_tool_calls": true, "max_output_tokens": 1024, "model": "m" }),
            );
            assert_eq!(out.applied_profile, "responses:custom-tool-function");
            assert!(out.body.get("parallel_tool_calls").is_none());
            assert!(out.body.get("max_output_tokens").is_none());
            assert_eq!(out.body["max_tokens"], 1024);
        }

        let xingchi = apply_with_default(
            Some("responses:xingchiapi-agent-message"),
            json!({
                "model": "gpt",
                "routecodex_chat_extension": { "x": 1 },
                "prompt_cache_key": "k",
                "input": [{ "type": "message", "role": "user", "content": "hi" }]
            }),
        );
        assert_eq!(xingchi.applied_profile, "responses:xingchiapi-agent-message");
        assert!(xingchi.body.get("routecodex_chat_extension").is_none());
        assert_eq!(xingchi.body["prompt_cache_key"], "k");
        assert_eq!(xingchi.body["input"][0]["content"], "hi");
    }

    #[test]
    fn tool_namespace_round_trips_bijectively_without_dots_or_slashes() {
        for raw in [
            "exec_command",
            "mcp__mcpx__read",
            "ns.tool",
            "ns/tool",
            "mcp/server.v1:read_file",
            "literal__rcd_name",
            "nested__rc__rcd",
            ".leading/trailing:",
            "__rc",
        ] {
            let safe = sanitize_tool_namespace(raw);
            assert!(!safe.contains('.'), "dot leaked for {raw} -> {safe}");
            assert!(!safe.contains('/'), "slash leaked for {raw} -> {safe}");
            assert!(!safe.contains(':'), "colon leaked for {raw} -> {safe}");
            assert_eq!(restore_tool_namespace(&safe), raw, "round-trip failed for {raw}");
        }
        assert_eq!(sanitize_tool_namespace("plain_tool"), "plain_tool");
        assert_eq!(restore_tool_namespace("foo__rcx"), "foo__rcx");
    }

    #[test]
    fn restore_compat_response_handles_custom_tools_namespaces_and_passthrough() {
        let encoded_ns = sanitize_tool_namespace("mcp.fs/read");
        let custom_wire = format!("{CUSTOM_TOOL_WIRE_PREFIX}{}", sanitize_tool_namespace("functions.exec"));
        let responses_body = json!({
            "id": "resp_1",
            "output": [
                {
                    "type": "function_call",
                    "name": custom_wire,
                    "call_id": "call_1",
                    "arguments": "{\"input\":\"echo hi\"}"
                },
                {
                    "type": "function_call",
                    "name": encoded_ns,
                    "call_id": "call_2",
                    "arguments": "{\"path\":\"a.txt\"}"
                },
                {
                    "type": "message",
                    "name": encoded_ns,
                    "content": [{ "type": "output_text", "text": "ok" }]
                }
            ]
        });

        for profile in [
            Some("responses:custom-tool-function"),
            Some("custom_tool_function"),
            Some("responses:deepseek-console-go"),
            Some("deepseek_console"),
        ] {
            let restored = restore_compat_response(profile, responses_body.clone());
            assert_eq!(restored["output"][0]["type"], "custom_tool_call");
            assert_eq!(restored["output"][0]["name"], "functions.exec");
            assert_eq!(restored["output"][0]["input"], "echo hi");
            assert!(restored["output"][0].get("arguments").is_none());
            assert_eq!(restored["output"][1]["type"], "function_call");
            assert_eq!(restored["output"][1]["name"], "mcp.fs/read");
            assert_eq!(restored["output"][2]["name"], encoded_ns);
        }

        let chat_body = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "t1",
                        "type": "function",
                        "function": { "name": encoded_ns, "arguments": "{}" }
                    }]
                }
            }]
        });
        let zen_restored = restore_compat_response(Some("chat:opencode-zen-tcm"), chat_body.clone());
        assert_eq!(
            zen_restored["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "mcp.fs/read"
        );

        let anth_body = json!({
            "content": [{ "type": "tool_use", "id": "u1", "name": encoded_ns, "input": {} }]
        });
        let goai_restored = restore_compat_response(Some("anthropic:goaichat"), anth_body);
        assert_eq!(goai_restored["content"][0]["name"], "mcp.fs/read");

        let xingchi_restored = restore_compat_response(
            Some("responses:xingchiapi-agent-message"),
            responses_body.clone(),
        );
        assert_eq!(xingchi_restored["output"][1]["name"], "mcp.fs/read");
        assert_eq!(xingchi_restored["output"][0]["type"], "function_call");

        let minimax_body = json!({
            "choices": [{ "message": { "content": "]<]minimax[>[<think\nfinal answer" } }]
        });
        let mm_restored = restore_compat_response(Some("minimax_anthropic"), minimax_body);
        assert_eq!(mm_restored["choices"][0]["message"]["content"], "final answer");

        for pass in [None, Some("compat:passthrough"), Some("default"), Some("unknown")] {
            assert_eq!(restore_compat_response(pass, responses_body.clone()), responses_body);
        }
    }

    #[test]
    fn overriding_compat_rule_table_changes_outbound_wire_json() {
        const OVERRIDE_RULES: &[CompatRule] = &[
            CompatRule {
                from: "/custom/legacy_flag",
                to: "",
                op: CompatOp::DropField,
            },
            CompatRule {
                from: "/stream",
                to: "false",
                op: CompatOp::SetDefaultBool,
            },
            CompatRule {
                from: "/tool_choice",
                to: "auto",
                op: CompatOp::SetDefaultStr,
            },
        ];
        const OVERRIDE_PROFILES: &[(&str, &[CompatRule])] = &[
            ("default", &[]),
            ("deepseek_console", OVERRIDE_RULES),
        ];
        let policy = V4CompatApplyColdPolicy {
            pla_rows: COMPAT_PROFILE_PLA,
            profiles: OVERRIDE_PROFILES,
        };
        let out = v4_compat_apply_circuit()
            .run(
                &policy,
                CompatApplyInput {
                    profile: Some("deepseek_console".to_string()),
                    body: json!({
                        "store": true,
                        "max_completion_tokens": 256,
                        "custom": { "legacy_flag": 1, "keep": "yes" }
                    }),
                },
            )
            .expect("override compat circuit ok");
        assert_eq!(out.applied_profile, "deepseek_console");
        assert_eq!(out.body["store"], true);
        assert_eq!(out.body["max_completion_tokens"], 256);
        assert!(out.body["custom"].get("legacy_flag").is_none());
        assert_eq!(out.body["custom"]["keep"], "yes");
        assert_eq!(out.body["stream"], false);
        assert_eq!(out.body["tool_choice"], "auto");

        let fallback = v4_compat_apply_circuit()
            .run(
                &policy,
                CompatApplyInput {
                    profile: Some("unknown".to_string()),
                    body: json!({ "ok": true }),
                },
            )
            .expect("legacy default fallback ok");
        assert_eq!(fallback.applied_profile, "default");
        assert_eq!(fallback.body, json!({ "ok": true }));
    }

    #[test]
    fn rename_preserves_existing_target_and_unescapes_rfc6901() {
        const RULES: &[CompatRule] = &[
            CompatRule {
                from: "/max_completion_tokens",
                to: "/max_tokens",
                op: CompatOp::RenameField,
            },
            CompatRule {
                from: "/meta/a~1b~0c",
                to: "",
                op: CompatOp::DropField,
            },
        ];
        const PROFILES: &[(&str, &[CompatRule])] = &[("default", &[]), ("escaped", RULES)];
        let policy = V4CompatApplyColdPolicy {
            pla_rows: COMPAT_PROFILE_PLA,
            profiles: PROFILES,
        };
        let out = v4_compat_apply_circuit()
            .run(
                &policy,
                CompatApplyInput {
                    profile: Some("escaped".to_string()),
                    body: json!({
                        "max_completion_tokens": 999,
                        "max_tokens": 111,
                        "meta": { "a/b~c": "drop-me", "ok": true }
                    }),
                },
            )
            .expect("escaped pointer circuit ok");
        assert!(out.body.get("max_completion_tokens").is_none());
        assert_eq!(out.body["max_tokens"], 111);
        assert!(out.body["meta"].get("a/b~c").is_none());
        assert_eq!(out.body["meta"]["ok"], true);
    }

    #[test]
    fn strip_foreign_encrypted_content_handles_reasoning_and_agent_message() {
        let body = json!({
            "model": "gpt-5",
            "input": [
                {
                    "type": "reasoning",
                    "summary": [{ "type": "summary_text", "text": "s" }],
                    "encrypted_content": "cipher-r1"
                },
                {
                    "type": "agent_message",
                    "content": [
                        { "type": "encrypted_content", "data": "cipher-a1" },
                        { "type": "input_text", "text": "keep-me" }
                    ]
                },
                {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "hi" }]
                }
            ]
        });

        let stripped = strip_foreign_encrypted_content(body.clone(), true).expect("mixed ok");
        assert_eq!(stripped["model"], "gpt-5");
        assert!(stripped["input"][0].get("encrypted_content").is_none());
        assert_eq!(stripped["input"][0]["summary"][0]["text"], "s");
        assert_eq!(stripped["input"][1]["content"], json!([{ "type": "input_text", "text": "keep-me" }]));
        assert_eq!(stripped["input"][2], body["input"][2]);

        let preserved = strip_foreign_encrypted_content(body, false).expect("preserve ok");
        assert!(preserved["input"][0].get("encrypted_content").is_none());
        assert_eq!(preserved["input"][1]["content"].as_array().unwrap().len(), 2);

        let cipher_only = json!({
            "input": [{
                "type": "agent_message",
                "content": [{ "type": "encrypted_content", "data": "only-cipher" }]
            }]
        });
        assert_eq!(
            strip_foreign_encrypted_content(cipher_only, true),
            Err("COMPAT_INCOMPATIBLE_CIPHER_ONLY".to_owned())
        );

        let empty_agent = json!({
            "input": [{ "type": "agent_message", "content": [] }]
        });
        assert!(strip_foreign_encrypted_content(empty_agent, true).is_ok());
    }

    #[test]
    fn normalize_responses_function_tools_flattens_nested_and_preserves_flat_and_custom() {
        let already_flat = json!({
            "type": "function",
            "name": "flat_tool",
            "description": "already flat",
            "parameters": { "type": "object", "properties": { "q": { "type": "string" } } },
            "strict": true,
            "extra": "preserved"
        });
        let custom_tool = json!({ "type": "web_search", "search_context_size": "low" });
        let body = json!({
            "model": "gpt-5",
            "tools": [
                {
                    "type": "function",
                    "description": "outer desc",
                    "function": {
                        "name": "nested_fn",
                        "description": "inner desc",
                        "parameters": { "type": "object", "properties": { "x": { "type": "integer" } } },
                        "strict": false
                    }
                },
                already_flat.clone(),
                custom_tool.clone()
            ]
        });

        let out = normalize_responses_function_tools(body);
        assert_eq!(out["model"], "gpt-5");
        assert_eq!(
            out["tools"][0],
            json!({
                "type": "function",
                "name": "nested_fn",
                "description": "outer desc",
                "parameters": { "type": "object", "properties": { "x": { "type": "integer" } } },
                "strict": false
            })
        );
        assert_eq!(out["tools"][1], already_flat);
        assert_eq!(out["tools"][2], custom_tool);
    }
}
