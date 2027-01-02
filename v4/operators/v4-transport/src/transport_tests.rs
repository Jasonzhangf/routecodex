// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;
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
        let with_key = filter_custom_headers(&raw, true, UpstreamAuthScheme::Bearer);
        assert_eq!(with_key, vec![("X-Custom".to_owned(), "val1".to_owned())]);
        let without_key = filter_custom_headers(&raw, false, UpstreamAuthScheme::Bearer);
        assert_eq!(
            without_key,
            vec![
                ("X-Custom".to_owned(), "val1".to_owned()),
                ("Authorization".to_owned(), "Bearer override".to_owned()),
            ]
        );
    }

    #[test]
    fn auth_scheme_header_filtering_and_selection() {
        let custom = vec![
            ("Authorization".to_owned(), "Bearer user".to_owned()),
            ("X-Api-Key".to_owned(), "custom-ant".to_owned()),
            ("X-Goog-Api-Key".to_owned(), "custom-gem".to_owned()),
            ("X-Trace".to_owned(), "t1".to_owned()),
        ];

        let bearer =
            http_client::build_auth_header_entries("sk-b", &custom, UpstreamAuthScheme::Bearer);
        assert_eq!(
            bearer,
            vec![
                ("authorization".to_owned(), "Bearer sk-b".to_owned()),
                ("X-Api-Key".to_owned(), "custom-ant".to_owned()),
                ("X-Goog-Api-Key".to_owned(), "custom-gem".to_owned()),
                ("X-Trace".to_owned(), "t1".to_owned()),
            ]
        );

        let ant_default = http_client::build_auth_header_entries(
            "sk-a",
            &custom,
            UpstreamAuthScheme::AnthropicApiKey,
        );
        assert_eq!(
            ant_default,
            vec![
                ("x-api-key".to_owned(), "sk-a".to_owned()),
                ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
                ("Authorization".to_owned(), "Bearer user".to_owned()),
                ("X-Goog-Api-Key".to_owned(), "custom-gem".to_owned()),
                ("X-Trace".to_owned(), "t1".to_owned()),
            ]
        );

        let mut custom_with_ver = custom.clone();
        custom_with_ver.push(("Anthropic-Version".to_owned(), "2024-10-22".to_owned()));
        let ant_override = http_client::build_auth_header_entries(
            "sk-a",
            &custom_with_ver,
            UpstreamAuthScheme::AnthropicApiKey,
        );
        assert!(ant_override.contains(&("x-api-key".to_owned(), "sk-a".to_owned())));
        assert!(ant_override.contains(&("Anthropic-Version".to_owned(), "2024-10-22".to_owned())));
        assert!(!ant_override.iter().any(|(k, v)| k == "anthropic-version" && v == "2023-06-01"));

        let gem = http_client::build_auth_header_entries(
            "sk-g",
            &custom,
            UpstreamAuthScheme::GeminiApiKey,
        );
        assert_eq!(
            gem,
            vec![
                ("x-goog-api-key".to_owned(), "sk-g".to_owned()),
                ("Authorization".to_owned(), "Bearer user".to_owned()),
                ("X-Api-Key".to_owned(), "custom-ant".to_owned()),
                ("X-Trace".to_owned(), "t1".to_owned()),
            ]
        );
    }

    #[test]
    fn resolve_static_credential_for_provider_scoped_matching_and_fail_closed() {
        let p_scoped = unique_temp_path("scoped");
        std::fs::write(
            &p_scoped,
            concat!(
                "other.key1 = sk-other\n",
                "SHARED = sk-unscoped\n",
                "acme = sk-acme-exact\n",
                "acme.empty = \"\"\n",
                "acme.k1 = sk-acme-prefix\n",
            ),
        )
        .expect("write scoped secret file");
        let path_str = p_scoped.to_str().unwrap();

        let pref = resolve_static_credential_for_provider(
            Some("acme"),
            "a1",
            None,
            None,
            None,
            Some(path_str),
            None,
        )
        .expect("prefix match wins");
        assert_eq!(pref, "sk-acme-prefix");

        let exact_path = unique_temp_path("exact");
        std::fs::write(&exact_path, "SHARED = sk-unscoped\nacme = sk-acme-exact\n")
            .expect("write exact file");
        let exact = resolve_static_credential_for_provider(
            Some("acme"),
            "a2",
            None,
            None,
            None,
            Some(exact_path.to_str().unwrap()),
            None,
        )
        .expect("exact match beats unscoped");
        assert_eq!(exact, "sk-acme-exact");

        let fallback = resolve_static_credential_for_provider(
            Some("beta"),
            "b1",
            None,
            None,
            None,
            Some(path_str),
            None,
        )
        .expect("unscoped fallback succeeds");
        assert_eq!(fallback, "sk-unscoped");

        let only_other = unique_temp_path("only-other");
        std::fs::write(&only_other, "other.k1 = sk-other\nanother.k2 = sk-another\n")
            .expect("write cross-provider file");
        let err = resolve_static_credential_for_provider(
            Some("acme"),
            "a3",
            None,
            None,
            None,
            Some(only_other.to_str().unwrap()),
            None,
        )
        .expect_err("other providers' scoped keys must fail closed");
        assert!(err.contains("CRED_SECRET_KEY_MISSING"), "err={err}");

        let _ = std::fs::remove_file(&p_scoped);
        let _ = std::fs::remove_file(&exact_path);
        let _ = std::fs::remove_file(&only_other);
    }

    #[test]
    fn fold_sse_preserves_custom_tool_call_as_canonical_tool_calls() {
        let streamed_sse = concat!(
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ctc_1\",\"call_id\":\"call_patch_1\",\"type\":\"custom_tool_call\",\"name\":\"apply_patch\",\"input\":\"\"}}\n\n",
            "event: response.custom_tool_call_input.delta\n",
            "data: {\"type\":\"response.custom_tool_call_input.delta\",\"item_id\":\"ctc_1\",\"output_index\":0,\"delta\":\"*** Begin Patch\\n\"}\n\n",
            "event: response.custom_tool_call_input.delta\n",
            "data: {\"type\":\"response.custom_tool_call_input.delta\",\"item_id\":\"ctc_1\",\"output_index\":0,\"delta\":\"*** End Patch\"}\n\n",
            "event: response.custom_tool_call_input.done\n",
            "data: {\"type\":\"response.custom_tool_call_input.done\",\"item_id\":\"ctc_1\",\"output_index\":0,\"input\":\"*** Begin Patch\\n*** End Patch\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ctc_1\",\"call_id\":\"call_patch_1\",\"type\":\"custom_tool_call\",\"name\":\"apply_patch\",\"input\":\"*** Begin Patch\\n*** End Patch\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp-ctc-1\",\"model\":\"gpt-5\",\"output\":[{\"id\":\"ctc_1\",\"call_id\":\"call_patch_1\",\"type\":\"custom_tool_call\",\"name\":\"apply_patch\",\"input\":\"*** Begin Patch\\n*** End Patch\"}]}}\n\n"
        );
        let folded = fold_sse_to_completion_json(streamed_sse).expect("custom_tool_call folds");
        assert_eq!(folded["choices"][0]["finish_reason"], "tool_calls");
        let tc = &folded["choices"][0]["message"]["tool_calls"][0];
        assert_eq!(tc["id"], "call_patch_1");
        assert_eq!(tc["type"], "function");
        assert_eq!(tc["function"]["name"], "apply_patch");
        let parsed_args: serde_json::Value =
            serde_json::from_str(tc["function"]["arguments"].as_str().expect("args json"))
                .expect("args parses as json");
        assert_eq!(parsed_args["input"], "*** Begin Patch\n*** End Patch");

        let delta_only_sse = concat!(
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ctc_2\",\"call_id\":\"call_patch_2\",\"type\":\"custom_tool_call\",\"name\":\"apply_patch\"}}\n\n",
            "event: response.custom_tool_call_input.delta\n",
            "data: {\"type\":\"response.custom_tool_call_input.delta\",\"item_id\":\"ctc_2\",\"delta\":\"line1\\n\"}\n\n",
            "event: response.custom_tool_call_input.delta\n",
            "data: {\"type\":\"response.custom_tool_call_input.delta\",\"item_id\":\"ctc_2\",\"delta\":\"line2\"}\n\n"
        );
        let delta_folded = fold_sse_to_completion_json(delta_only_sse).expect("delta-only folds");
        let delta_args: serde_json::Value = serde_json::from_str(
            delta_folded["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .expect("args json"),
        )
        .expect("args parses as json");
        assert_eq!(delta_args["input"], "line1\nline2");

        let completed_only_sse = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp-ctc-3\",\"output\":[{\"id\":\"ctc_3\",\"call_id\":\"call_patch_3\",\"type\":\"custom_tool_call\",\"name\":\"apply_patch\",\"input\":\"direct-patch\"}]}}\n\n"
        );
        let completed_folded =
            fold_sse_to_completion_json(completed_only_sse).expect("completed-only folds");
        let ctc = &completed_folded["choices"][0]["message"]["tool_calls"][0];
        assert_eq!(ctc["id"], "call_patch_3");
        assert_eq!(ctc["function"]["name"], "apply_patch");
        let completed_args: serde_json::Value =
            serde_json::from_str(ctc["function"]["arguments"].as_str().expect("args json"))
                .expect("args parses as json");
        assert_eq!(completed_args["input"], "direct-patch");
    }

    #[tokio::test]
    async fn post_commit_terminal_error_is_carried_into_settlement() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await;
            let body = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"probe\"}\n\nevent: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}}\n\n";
            let _ = sock.write_all(format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len()).as_bytes()).await;
            let _ = sock.flush().await;
        });
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"), path: "/v1/responses".to_owned(), api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer, body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 2000, sse_first_frame_timeout_ms: 1000, headers: Vec::new(),
        };
        match execute_streaming_attempt_with_options(crate::stream_client_tests::tests::mint_test_dispatch_auth("settle", "att-9"), req, None, true).await {
            ProviderAttemptOutcome::StreamingSuccess { mut rx, settlement_rx, .. } => {
                while rx.recv().await.is_some() {}
                let err = settlement_rx.await.expect("settlement").terminal_error.expect("typed cause carried");
                assert!(err.contains("rate_limit_error"), "{err}");
            }
            other => panic!("expected StreamingSuccess, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn translator_tail_flush_disconnect_is_recorded_as_client_disconnect() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct TailHeavyTranslator(usize);
        impl SseLineTranslator for TailHeavyTranslator {
            fn translate_line(&mut self, line: &str) -> Vec<Vec<u8>> {
                if line.starts_with("data:") {
                    self.0 += 1;
                    vec![format!("TR#{}", self.0).into_bytes()]
                } else {
                    Vec::new()
                }
            }
            fn finish(&mut self) -> Vec<Vec<u8>> {
                (0..64).map(|i| format!("TAIL#{i}").into_bytes()).collect()
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await;
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
            let _ = sock.write_all(format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len()).as_bytes()).await;
            let _ = sock.flush().await;
        });
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"), path: "/v1/chat/completions".to_owned(), api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer, body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 2000, sse_first_frame_timeout_ms: 1000, headers: Vec::new(),
        };
        match execute_streaming_attempt_with_translator(
            crate::stream_client_tests::tests::mint_test_dispatch_auth("tail_close", "att-10"),
            req,
            Box::new(TailHeavyTranslator(0)),
        ).await {
            ProviderAttemptOutcome::StreamingSuccess { initial_chunks, rx, settlement_rx, .. } => {
                let delivered = String::from_utf8_lossy(&initial_chunks.concat()).into_owned();
                assert!(delivered.contains("TR#1"), "{delivered}");
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                drop(rx);
                let settlement = tokio::time::timeout(std::time::Duration::from_secs(2), settlement_rx)
                    .await
                    .expect("forwarder must settle after tail flush failure")
                    .expect("settlement delivered");
                assert_eq!(settlement.terminal_error.as_deref(), Some("CLIENT_DISCONNECT"));
            }
            other => panic!("expected StreamingSuccess, got {other:?}"),
        }
    }
}
