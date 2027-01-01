// @chip:circuit-pure
//! RouteCodex V4 upstream wire transport domain.
//!
//! Owns `ProviderAttempt` transitions, static credential resolution, and
//! buffered HTTP/SSE upstream attempts consuming linear `DispatchAuth` tokens.

pub mod credentials;
pub mod http_client;
pub mod sse_fold;

pub use credentials::resolve_static_credential;
pub use http_client::{
    execute_attempt, filter_custom_headers, ProviderAttemptOutcome, ProviderWireRequest,
};
pub use sse_fold::fold_sse_to_completion_json;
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
            "data: {\"id\":\"cmpl-s1\",\"created\":10,\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hel\",\"reasoning_content\":\"Plan \"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-s1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\",\"reasoning_content\":\"done\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"fn_a\",\"arguments\":\"{\\\"x\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-s1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let folded = fold_sse_to_completion_json(sse).expect("sse folds");
        assert_eq!(folded["object"], "chat.completion");
        assert_eq!(folded["model"], "m1");
        assert_eq!(folded["choices"][0]["message"]["content"], "Hello");
        assert_eq!(folded["choices"][0]["message"]["reasoning_content"], "Plan done");
        assert_eq!(folded["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(
            folded["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"x\":1}"
        );
    }

    #[test]
    fn fold_sse_supports_responses_anthropic_and_gemini() {
        let resp_sse = concat!(
            "event: response.reasoning_summary_text.delta\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Think\"}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"RespOK\"}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_1\",\"call_id\":\"call_r1\",\"type\":\"function_call\",\"name\":\"lookup\"}}\n\n",
            "event: response.function_call_arguments.delta\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"q\\\":\\\"a\\\"}\"}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp-99\",\"model\":\"m-resp\"}}\n\n"
        );
        let r = fold_sse_to_completion_json(resp_sse).expect("responses sse folds");
        assert_eq!(r["id"], "resp-99");
        assert_eq!(r["model"], "m-resp");
        assert_eq!(r["choices"][0]["message"]["content"], "RespOK");
        assert_eq!(r["choices"][0]["message"]["reasoning_content"], "Think");
        assert_eq!(r["choices"][0]["message"]["tool_calls"][0]["id"], "call_r1");
        assert_eq!(r["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"], "{\"q\":\"a\"}");

        let ant_sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg-7\",\"model\":\"claude-m\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Step1\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"AntOK\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_1\",\"name\":\"ping\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"h\\\":1}\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let a = fold_sse_to_completion_json(ant_sse).expect("anthropic sse folds");
        assert_eq!(a["id"], "msg-7");
        assert_eq!(a["choices"][0]["message"]["reasoning_content"], "Step1");
        assert_eq!(a["choices"][0]["message"]["content"], "AntOK");
        assert_eq!(a["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "ping");
        assert_eq!(a["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"], "{\"h\":1}");
        assert_eq!(a["choices"][0]["finish_reason"], "tool_calls");

        let gem_sse = concat!(
            "data: {\"modelVersion\":\"gem-2\",\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Why\",\"thought\":true}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"GemOK\"},{\"functionCall\":{\"name\":\"go\",\"args\":{\"k\":2}}}]},\"finishReason\":\"STOP\"}]}\n\n"
        );
        let g = fold_sse_to_completion_json(gem_sse).expect("gemini sse folds");
        assert_eq!(g["model"], "gem-2");
        assert_eq!(g["choices"][0]["message"]["reasoning_content"], "Why");
        assert_eq!(g["choices"][0]["message"]["content"], "GemOK");
        assert_eq!(g["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "go");
    }

    #[test]
    fn filter_custom_headers_skips_empty_and_reserved_names() {
        let raw = vec![
            ("X-Custom".to_owned(), "  val1 ".to_owned()),
            ("".to_owned(), "skip".to_owned()),
            ("X-Empty".to_owned(), "   ".to_owned()),
            ("Content-Type".to_owned(), "text/plain".to_owned()),
            ("Authorization".to_owned(), "Bearer override".to_owned()),
            ("Host".to_owned(), "evil.invalid".to_owned()),
        ];
        let with_key = filter_custom_headers(&raw, true);
        assert_eq!(with_key, vec![("X-Custom".to_owned(), "val1".to_owned())]);
        let without_key = filter_custom_headers(&raw, false);
        assert_eq!(
            without_key,
            vec![
                ("X-Custom".to_owned(), "val1".to_owned()),
                ("Authorization".to_owned(), "Bearer override".to_owned()),
            ]
        );
    }
}
