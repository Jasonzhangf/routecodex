use provider_compat_core::deepseek_capability::{plan_deepseek_compat, DeepseekCompatFacts};

#[test]
fn deepseek_capability_prechange_equivalence_matrix() {
    for profile in [
        None,
        Some(""),
        Some(" "),
        Some("\t\r\n"),
        Some("chat:deepseek-max"),
        Some("responses:deepseek-console-go"),
        Some(" chat:deepseek-max "),
        Some("\tresponses:deepseek-console-go\r\n"),
        Some(" chat:deepseek-max "),
        Some(" responses:deepseek-console-go "),
        Some("\u{200B}chat:deepseek-max"),
        Some("chat:deepseek-max\u{200B}"),
        Some("CHAT:DEEPSEEK-MAX"),
        Some("chat: deepseek-max"),
        Some("xchat:deepseek-max"),
        Some("chat:deepseek-maxx"),
        Some("unknown"),
    ] {
        for model in [
            "alias",
            "deepseek-v4-flash",
            " DEEPSEEK-V4.1-FLASH ",
            "deepseek-v3",
        ] {
            for wire in ["other", "deepseek-v4.1-flash"] {
                for protocol in [
                    "openai_chat",
                    "responses",
                    "anthropic",
                    "gemini",
                    "OpenAi_Chat",
                ] {
                    let legacy_model = |s: &str| {
                        matches!(
                            s.trim().to_ascii_lowercase().as_str(),
                            "deepseek-v4-flash" | "deepseek-v4.1-flash"
                        )
                    };
                    let family = matches!(
                        profile,
                        Some("chat:deepseek-max" | "responses:deepseek-console-go")
                    ) || legacy_model(model)
                        || legacy_model(wire);
                    let plan = plan_deepseek_compat(DeepseekCompatFacts {
                        profile,
                        canonical_model: model,
                        wire_model: wire,
                        protocol,
                    });
                    assert_eq!(
                        plan.is_deepseek_family, family,
                        "{profile:?}/{model}/{wire}/{protocol}"
                    );
                    assert_eq!(
                        plan.apply_request_compat,
                        family && matches!(protocol, "openai_chat" | "responses"),
                        "{profile:?}/{model}/{wire}/{protocol}"
                    );
                }
            }
        }
    }
}
