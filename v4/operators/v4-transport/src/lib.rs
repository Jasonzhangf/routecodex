// @chip:circuit-pure
//! RouteCodex V4 upstream wire transport domain.
//!
//! Owns `ProviderAttempt` transitions, static credential resolution, and
//! buffered HTTP/SSE upstream attempts consuming linear `DispatchAuth` tokens.

pub mod credentials;
pub mod http_client;

pub use credentials::resolve_static_credential;
pub use http_client::{
    execute_attempt, fold_sse_to_completion_json, ProviderAttemptOutcome, ProviderWireRequest,
};
pub use v4_ontology::sealed::DispatchAuth;
pub use v4_ontology::states::{
    ProviderAttemptAction, ProviderAttemptEvent, ProviderAttemptState,
    PROVIDER_ATTEMPT_TRANSITIONS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock valid")
            .as_nanos();
        std::env::temp_dir().join(format!("rccv4-transport-{label}-{nanos}.tmp"))
    }

    #[test]
    fn resolve_static_credential_supports_literal_env_token_secret_and_fails_closed() {
        let lit = resolve_static_credential(
            "lit-alias",
            None,
            Some("  sk-literal-123  "),
            None,
            None,
            None,
        )
        .expect("literal key resolves");
        assert_eq!(lit, "sk-literal-123");

        let env_name = "RCCV4_TRANSPORT_TEST_KEY_ENV";
        std::env::set_var(env_name, "sk-env-456\n");
        let env_val =
            resolve_static_credential("env-alias", Some(env_name), None, None, None, None)
                .expect("env var resolves");
        std::env::remove_var(env_name);
        assert_eq!(env_val, "sk-env-456");

        let secret_path = unique_temp_path("secret");
        std::fs::write(
            &secret_path,
            "# comment\nOTHER = ignore\nexport OPENAI_KEY = \"sk-secret-789\"\n",
        )
        .expect("write secret file");
        let secret_val = resolve_static_credential(
            "secret-alias",
            None,
            None,
            None,
            Some(secret_path.to_str().unwrap()),
            Some("OPENAI_KEY"),
        )
        .expect("secret file resolves");
        let _ = std::fs::remove_file(&secret_path);
        assert_eq!(secret_val, "sk-secret-789");

        let token_path = unique_temp_path("token");
        std::fs::write(&token_path, "  tok-file-000 \n").expect("write token file");
        let tok_val = resolve_static_credential(
            "tok-alias",
            None,
            None,
            Some(token_path.to_str().unwrap()),
            None,
            None,
        )
        .expect("token file resolves");
        let _ = std::fs::remove_file(&token_path);
        assert_eq!(tok_val, "tok-file-000");

        let missing = resolve_static_credential("missing-alias", None, None, None, None, None)
            .expect_err("missing credential must fail closed");
        assert!(missing.contains("CRED_MISSING_SOURCE"), "err={missing}");

        let missing_env = resolve_static_credential(
            "missing-env",
            Some("RCCV4_DEFINITELY_UNSET_KEY_999"),
            None,
            None,
            None,
            None,
        )
        .expect_err("unset env must fail closed");
        assert!(missing_env.contains("CRED_ENV_MISSING"), "err={missing_env}");
    }

    #[test]
    fn fold_sse_merges_text_and_tool_call_deltas() {
        let sse = concat!(
            "data: {\"id\":\"cmpl-s1\",\"created\":10,\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-s1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"fn_a\",\"arguments\":\"{\\\"x\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-s1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let folded = fold_sse_to_completion_json(sse).expect("sse folds");
        assert_eq!(folded["object"], "chat.completion");
        assert_eq!(folded["model"], "m1");
        assert_eq!(folded["choices"][0]["message"]["content"], "Hello");
        assert_eq!(folded["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(
            folded["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"x\":1}"
        );
    }
}
