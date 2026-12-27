use provider_compat_core::{
    is_deepseek_compat_target, is_deepseek_v4_compat_model, is_deepseek_v4_reasoning_rewrite_model,
    DEEPSEEK_CONSOLE_GO_COMPAT_PROFILE,
};

#[test]
fn deepseek_general_compat_and_reasoning_rewrite_predicates_stay_separate() {
    assert!(is_deepseek_v4_compat_model("deepseek-v4.1-flash"));
    assert!(!is_deepseek_v4_reasoning_rewrite_model(
        "deepseek-v4.1-flash"
    ));
    assert!(is_deepseek_v4_reasoning_rewrite_model(
        " DEEPSEEK-V4-FLASH "
    ));

    assert!(is_deepseek_compat_target(
        Some(DEEPSEEK_CONSOLE_GO_COMPAT_PROFILE),
        "client-alias",
        "custom-wire-model",
    ));
    assert!(is_deepseek_compat_target(
        None,
        "deepseek-v4.1-flash",
        "client-alias",
    ));
    assert!(!is_deepseek_compat_target(None, "gpt-5.4", "gpt-5.4",));
}
