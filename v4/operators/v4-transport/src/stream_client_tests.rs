// @chip:circuit-pure
#[cfg(test)]
pub(crate) mod tests {
    use super::super::*;

    #[test]
    fn detect_deliverable_sse_line_distinguishes_reasoning_and_deliverable() {
        let mut ev = None;
        assert!(!stream_client::detect_deliverable_sse_line(&mut ev, "data: [DONE]"));
        assert_eq!(
            extract_terminal_sse_error(
                Some("error"),
                &serde_json::json!({ "type": "provider.failure", "error": { "type": "rate_limit_error" } }),
            ).as_deref(),
            Some(r#"{"error":{"type":"rate_limit_error"},"type":"provider.failure"}"#),
        );
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"choices":[{"delta":{"role":"assistant","reasoning_content":"think"}}]}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"choices":[{"delta":{"refusal":"no"}}]}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{}"}}]}}]}"#,
        ));

        let mut resp_ev = None;
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut resp_ev,
            "event: response.reasoning_summary_text.delta",
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut resp_ev,
            r#"data: {"type":"response.reasoning_summary_text.delta","delta":"hmm"}"#,
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut resp_ev,
            r#"data: {"type":"response.output_item.done","item":{"type":"reasoning","summary":[]}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut resp_ev,
            r#"data: {"type":"response.output_text.delta","delta":"ok"}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut resp_ev,
            r#"data: {"type":"response.function_call_arguments.delta","delta":"{\"a\":1}"}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut resp_ev,
            r#"data: {"type":"response.output_item.done","item":{"type":"function_call","name":"f"}}"#,
        ));

        let mut ant_ev = None;
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ant_ev,
            "event: content_block_delta",
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ant_ev,
            r#"data: {"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"step"}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ant_ev,
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ant_ev,
            r#"data: {"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"x\":1}"}}"#,
        ));

        let mut gem_ev = None;
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut gem_ev,
            r#"data: {"candidates":[{"content":{"parts":[{"text":"why","thought":true}]}}]}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut gem_ev,
            r#"data: {"candidates":[{"content":{"parts":[{"text":"answer"}]}}]}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut gem_ev,
            r#"data: {"candidates":[{"content":{"parts":[{"functionCall":{"name":"go","args":{}}}]}}]}"#,
        ));
    }

    #[test]
    fn detect_deliverable_responses_extended_events_and_completed_items() {
        let mut ev = None;
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.output_text.done","text":""}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.output_text.done","text":"done text"}"#,
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.refusal.done","refusal":""}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.refusal.done","refusal":"cannot"}"#,
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.function_call_arguments.done","arguments":""}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.function_call_arguments.done","arguments":"{}"}"#,
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.custom_tool_call_input.delta","delta":""}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.custom_tool_call_input.delta","delta":"*** Begin Patch"}"#,
        ));
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.custom_tool_call_input.done","input":""}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.custom_tool_call_input.done","input":"*** End Patch"}"#,
        ));

        for kind in ["function_call", "custom_tool_call", "mcp_call", "web_search_call", "agent_message"] {
            let empty_added = format!(
                r#"data: {{"type":"response.output_item.added","item":{{"type":"{kind}"}}}}"#
            );
            assert!(
                !stream_client::detect_deliverable_sse_line(&mut ev, &empty_added),
                "empty added {kind} must not commit prematurely"
            );
            let done = format!(
                r#"data: {{"type":"response.output_item.done","item":{{"type":"{kind}"}}}}"#
            );
            assert!(stream_client::detect_deliverable_sse_line(&mut ev, &done), "done {kind}");
        }
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.output_item.added","item":{"type":"function_call","arguments":"{\"a\":1}"}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.output_item.added","item":{"type":"custom_tool_call","input":"patch"}}"#,
        ));
        assert_eq!(
            extract_terminal_sse_error(
                Some("response.failed"),
                &serde_json::json!({
                    "type": "response.failed",
                    "response": { "status": "failed", "error": { "code": "upstream_fail", "message": "boom" } }
                }),
            )
            .as_deref(),
            Some(r#"{"error":{"code":"upstream_fail","message":"boom"},"status":"failed"}"#)
        );
        assert_eq!(
            extract_terminal_sse_error(
                Some("error"),
                &serde_json::json!({ "error": { "message": "stream broke" } }),
            )
            .as_deref(),
            Some(r#"{"error":{"message":"stream broke"}}"#)
        );
        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.output_item.added","item":{"type":"message","content":[]}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.output_item.done","item":{"type":"message","content":[{"type":"refusal","refusal":"nope"}]}}"#,
        ));

        assert!(!stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.completed","response":{"output":[{"type":"reasoning","summary":[]}]}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.completed","response":{"output":[{"type":"reasoning"},{"type":"custom_tool_call","name":"apply_patch"}]}}"#,
        ));
        assert!(stream_client::detect_deliverable_sse_line(
            &mut ev,
            r#"data: {"type":"response.incomplete","response":{"output":[{"type":"web_search_call"}]}}"#,
        ));
    }

    #[test]
    fn extract_usage_covers_chat_responses_anthropic_and_gemini() {
        let chat = serde_json::json!({
            "choices": [{ "finish_reason": "tool_calls" }],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 25,
                "total_tokens": 125,
                "prompt_tokens_details": { "cached_tokens": 40 }
            }
        });
        assert_eq!(
            extract_usage_from_value(&chat),
            StreamUsageSummary {
                finish_reason: Some("tool_calls".to_owned()),
                input_tokens: Some(100),
                output_tokens: Some(25),
                cached_tokens: Some(40),
                total_tokens: Some(125),
            }
        );

        let resp = serde_json::json!({
            "object": "response",
            "status": "completed",
            "usage": {
                "input_tokens": 300,
                "output_tokens": 50,
                "total_tokens": 350,
                "input_tokens_details": { "cached_tokens": 150 }
            }
        });
        assert_eq!(
            extract_usage_from_value(&resp),
            StreamUsageSummary {
                finish_reason: Some("completed".to_owned()),
                input_tokens: Some(300),
                output_tokens: Some(50),
                cached_tokens: Some(150),
                total_tokens: Some(350),
            }
        );

        let ant = serde_json::json!({
            "type": "message",
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 10,
                "cache_read_input_tokens": 80,
                "cache_creation_input_tokens": 10,
                "output_tokens": 20
            }
        });
        assert_eq!(
            extract_usage_from_value(&ant),
            StreamUsageSummary {
                finish_reason: Some("end_turn".to_owned()),
                input_tokens: Some(100),
                output_tokens: Some(20),
                cached_tokens: Some(80),
                total_tokens: Some(120),
            }
        );

        let gem = serde_json::json!({
            "candidates": [{ "finishReason": "STOP" }],
            "usageMetadata": {
                "promptTokenCount": 60,
                "candidatesTokenCount": 12,
                "totalTokenCount": 72,
                "cachedContentTokenCount": 30
            }
        });
        assert_eq!(
            extract_usage_from_value(&gem),
            StreamUsageSummary {
                finish_reason: Some("STOP".to_owned()),
                input_tokens: Some(60),
                output_tokens: Some(12),
                cached_tokens: Some(30),
                total_tokens: Some(72),
            }
        );
    }

    pub(crate) fn mint_test_dispatch_auth(provider: &str, attempt: &str) -> DispatchAuth {
        use v4_ontology::sealed::{issue_dispatch_auth, AttemptId, ProviderId, SealedState};
        use v4_ontology::states::{
            ActiveKeySlotEvent, ActiveKeySlotState, ACTIVE_KEY_SLOT_TRANSITIONS,
        };
        let (slot, _) = SealedState::<ActiveKeySlotState>::init()
            .advance(ACTIVE_KEY_SLOT_TRANSITIONS, ActiveKeySlotEvent::Lease)
            .expect("slot leased");
        let pid = ProviderId::parse(provider).expect("pid");
        let aid = AttemptId::parse(attempt).expect("aid");
        issue_dispatch_auth(&slot, pid, aid).expect("auth issued")
    }

    #[tokio::test]
    async fn sse_first_frame_timeout_triggers_pre_commit_before_total_timeout() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let chunk = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"thinking...\"}}]}\n\n";
                let framed = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                let _ = sock.write_all(framed.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            }
        });

        let auth = mint_test_dispatch_auth("slow_sse", "att-1");
        let started = std::time::Instant::now();
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"),
            path: "/v1/chat/completions".to_owned(),
            api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer,
            body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 2000,
            sse_first_frame_timeout_ms: 100,
            headers: Vec::new(),
        };
        let outcome = execute_streaming_attempt(auth, req).await;
        let elapsed = started.elapsed();
        assert!(elapsed < std::time::Duration::from_millis(1000), "elapsed={elapsed:?}");
        match outcome {
            ProviderAttemptOutcome::TransportError { message } => {
                assert!(message.contains("UPSTREAM_SSE_FIRST_FRAME_TIMEOUT"), "msg={message}");
            }
            other => panic!("expected first-frame timeout error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn translated_streaming_forwards_incremental_chunks_and_finish() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        struct UpperTranslator(usize);
        impl SseLineTranslator for UpperTranslator {
            fn translate_line(&mut self, line: &str) -> Vec<Vec<u8>> {
                if line.starts_with("data:") {
                    self.0 += 1;
                    vec![format!("TR#{}:{}", self.0, line).into_bytes()]
                } else {
                    Vec::new()
                }
            }
            fn finish(&mut self) -> Vec<Vec<u8>> {
                vec![format!("FIN:{}", self.0).into_bytes()]
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}]}\n\n",
                    "data: [DONE]\n\n"
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });

        let auth = mint_test_dispatch_auth("tr_sse", "att-2");
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"),
            path: "/v1/chat/completions".to_owned(),
            api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer,
            body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 2000,
            sse_first_frame_timeout_ms: 1000,
            headers: Vec::new(),
        };
        let outcome =
            execute_streaming_attempt_with_translator(auth, req, Box::new(UpperTranslator(0)))
                .await;
        match outcome {
            ProviderAttemptOutcome::StreamingSuccess { initial_chunks, mut rx, .. } => {
                let mut all = String::new();
                for c in initial_chunks {
                    all.push_str(&String::from_utf8_lossy(&c));
                }
                while let Some(item) = rx.recv().await {
                    let bytes = item.expect("chunk ok");
                    all.push_str(&String::from_utf8_lossy(&bytes));
                }
                assert!(all.contains("TR#1:data:"), "all={all}");
                assert!(all.contains("TR#2:data:"), "all={all}");
                assert!(all.contains("FIN:3"), "all={all}");
            }
            other => panic!("expected StreamingSuccess, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn client_disconnect_cancels_stalled_stream_immediately() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n";
                let framed = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                let _ = sock.write_all(framed.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
            }
        });

        let auth = mint_test_dispatch_auth("cancel_sse", "att-3");
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"),
            path: "/v1/chat/completions".to_owned(),
            api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer,
            body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 4000,
            sse_first_frame_timeout_ms: 1000,
            headers: Vec::new(),
        };
        let outcome = execute_streaming_attempt(auth, req).await;
        match outcome {
            ProviderAttemptOutcome::StreamingSuccess { rx, settlement_rx, .. } => {
                let started = std::time::Instant::now();
                drop(rx);
                let settlement = tokio::time::timeout(std::time::Duration::from_millis(500), settlement_rx)
                    .await
                    .expect("background task must exit promptly when client drops rx")
                    .expect("settlement delivered on client disconnect");
                assert_eq!(settlement.terminal_error.as_deref(), Some("CLIENT_DISCONNECT"));
                assert!(started.elapsed() < std::time::Duration::from_millis(500));
            }
            other => panic!("expected StreamingSuccess, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn active_reasoning_deltas_extend_pre_commit_deadline_until_deliverable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                for _ in 0..3 {
                    let chunk = "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"thinking\"}\n\n";
                    let framed = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                    let _ = sock.write_all(framed.as_bytes()).await;
                    let _ = sock.flush().await;
                    tokio::time::sleep(std::time::Duration::from_millis(90)).await;
                }
                let final_chunk = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"READY\"}\n\n";
                let framed = format!("{:x}\r\n{final_chunk}\r\n0\r\n\r\n", final_chunk.len());
                let _ = sock.write_all(framed.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });

        let auth = mint_test_dispatch_auth("reasoning_extend", "att-4");
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"),
            path: "/v1/responses".to_owned(),
            api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer,
            body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 2000,
            sse_first_frame_timeout_ms: 180,
            headers: Vec::new(),
        };
        match execute_streaming_attempt(auth, req).await {
            ProviderAttemptOutcome::StreamingSuccess { initial_chunks, mut rx, .. } => {
                let mut collected = String::new();
                for c in initial_chunks { collected.push_str(&String::from_utf8_lossy(&c)); }
                while let Some(item) = rx.recv().await {
                    collected.push_str(&String::from_utf8_lossy(&item.expect("no io error")));
                }
                assert!(collected.contains("READY"), "{collected}");
            }
            other => panic!("expected StreamingSuccess after reasoning progress, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn post_commit_stream_read_error_emits_protocol_error_frame() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        for (path, expected_event) in [
            ("/v1/responses", "event: response.failed"),
            ("/v1/chat/completions", "event: error"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("addr");
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(headers.as_bytes()).await;
                    let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
                    let framed = format!("{:x}\r\n{chunk}\r\n40\r\ndata: {{\"broken\":", chunk.len());
                    let _ = sock.write_all(framed.as_bytes()).await;
                    let _ = sock.flush().await;
                }
            });
            let auth = mint_test_dispatch_auth("mid_drop", "att-5");
            let req = ProviderWireRequest {
                base_url: format!("http://{addr}"),
                path: path.to_owned(),
                api_key: String::new(),
                auth_scheme: UpstreamAuthScheme::Bearer,
                body: serde_json::json!({ "model": "m", "stream": true }),
                timeout_ms: 2000,
                sse_first_frame_timeout_ms: 1000,
                headers: Vec::new(),
            };
            match execute_streaming_attempt(auth, req).await {
                ProviderAttemptOutcome::StreamingSuccess { initial_chunks, mut rx, settlement_rx, .. } => {
                    let mut all = String::new();
                    for c in initial_chunks { all.push_str(&String::from_utf8_lossy(&c)); }
                    while let Some(item) = rx.recv().await {
                        let bytes = item.expect("mid-stream error must convert to SSE error frame");
                        all.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    assert!(all.contains(expected_event), "path={path} body={all}");
                    assert!(all.contains("upstream_stream_interrupted"), "path={path} body={all}");
                    assert!(!all.contains("response.completed"), "path={path} body={all}");
                    let settlement = settlement_rx.await.expect("settlement after read error");
                    let cause = settlement.terminal_error.expect("read error carried as typed cause");
                    assert!(cause.starts_with("UPSTREAM_STREAM_READ_ERROR"), "path={path} cause={cause}");
                }
                other => panic!("expected StreamingSuccess, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn commit_on_sse_headers_returns_immediately_before_body_arrives() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await;
                let _ = sock.flush().await;
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"LOCAL_OK\"}}]}\n\n";
                let _ = sock.write_all(format!("{:x}\r\n{chunk}\r\n0\r\n\r\n", chunk.len()).as_bytes()).await;
            }
        });
        let req = ProviderWireRequest {
            base_url: format!("http://{addr}"), path: "/v1/responses".to_owned(), api_key: String::new(),
            auth_scheme: UpstreamAuthScheme::Bearer, body: serde_json::json!({ "model": "m", "stream": true }),
            timeout_ms: 2000, sse_first_frame_timeout_ms: 1000, headers: Vec::new(),
        };
        let t0 = std::time::Instant::now();
        match execute_streaming_attempt_with_options(mint_test_dispatch_auth("local_hdr", "att-6"), req, None, true).await {
            ProviderAttemptOutcome::StreamingSuccess { mut rx, .. } => {
                assert!(t0.elapsed() < std::time::Duration::from_millis(100));
                let first = String::from_utf8_lossy(&rx.recv().await.expect("chunk").expect("ok")).into_owned();
                assert!(first.contains("LOCAL_OK"), "{first}");
            }
            other => panic!("expected StreamingSuccess, got {other:?}"),
        }
    }
}
