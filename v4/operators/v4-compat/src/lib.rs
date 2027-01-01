// @chip:circuit-pure
//! RouteCodex V4 declarative provider compatibility rule engine.

mod apply_circuit;
mod profiles;

pub use apply_circuit::{
    v4_compat_apply_circuit, CompatApplyInput, CompatApplyOutput, V4CompatApplyColdPolicy,
    COMPAT_PROFILE_PLA, DEFAULT_COMPAT_APPLY_POLICY,
};
pub use profiles::{CompatOp, CompatRule, COMPAT_PROFILES};
pub use v4_ontology::sealed::ProviderId;

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use serde_json::json;

    #[test]
    fn deepseek_console_drops_store_reasoning_and_renames_max_completion_tokens() {
        let out = v4_compat_apply_circuit()
            .run(
                &DEFAULT_COMPAT_APPLY_POLICY,
                CompatApplyInput {
                    profile: Some("deepseek_console".to_string()),
                    body: json!({
                        "model": "deepseek-chat",
                        "store": true,
                        "reasoning": { "effort": "high" },
                        "max_completion_tokens": 512,
                        "messages": [{ "role": "user", "content": "hi" }]
                    }),
                },
            )
            .expect("compat circuit ok");
        assert_eq!(out.applied_profile, "deepseek_console");
        assert!(out.body.get("store").is_none());
        assert!(out.body.get("reasoning").is_none());
        assert!(out.body.get("max_completion_tokens").is_none());
        assert_eq!(out.body["max_tokens"], 512);
        assert_eq!(out.body["messages"][0]["content"], "hi");
    }

    #[test]
    fn minimax_anthropic_drops_frequency_and_presence_penalty() {
        let out = v4_compat_apply_circuit()
            .run(
                &DEFAULT_COMPAT_APPLY_POLICY,
                CompatApplyInput {
                    profile: Some("minimax_anthropic".to_string()),
                    body: json!({
                        "model": "MiniMax-M2",
                        "metadata": { "user_id": "u1" },
                        "frequency_penalty": 0.4,
                        "presence_penalty": 0.2,
                        "temperature": 0.7
                    }),
                },
            )
            .expect("compat circuit ok");
        assert_eq!(out.applied_profile, "minimax_anthropic");
        assert!(out.body.get("metadata").is_none());
        assert!(out.body.get("frequency_penalty").is_none());
        assert!(out.body.get("presence_penalty").is_none());
        assert_eq!(out.body["temperature"], 0.7);
    }

    #[test]
    fn default_and_unknown_profiles_preserve_fields_losslessly() {
        let body = json!({
            "model": "gpt-4o-mini",
            "store": true,
            "max_completion_tokens": 128,
            "custom": { "nested": [1, 2] }
        });
        for profile in [None, Some("default".to_string()), Some("unknown_future".to_string())] {
            let out = v4_compat_apply_circuit()
                .run(
                    &DEFAULT_COMPAT_APPLY_POLICY,
                    CompatApplyInput {
                        profile,
                        body: body.clone(),
                    },
                )
                .expect("transparent fallback ok");
            assert_eq!(out.applied_profile, "default");
            assert_eq!(out.body, body);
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
}
