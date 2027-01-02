// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock};

    use pipeline_runtime::ontology::CompositeChip;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use v4_config::{v4_config_publish_circuit, ConfigRawSource, V4ConfigPublishColdPolicy};
    use v4_protocol::WireProtocol;
    use v4_router::HealthStore;
    use v4_runtime::continuation_store::ContinuationStore;
    use v4_runtime::driver::{handle_proxy_request, AppState, DriverOutcome};
    use v4_runtime::event_ring::EventRing;
    use v4_runtime::images::handle_images_generations;
    use v4_runtime::sample_capture::SAMPLES_DIR_ENV;
    use v4_runtime::slot_store::SlotStore;

    static SAMPLES_DIR: OnceLock<PathBuf> = OnceLock::new();
    static ACTIVE_TESTS: AtomicUsize = AtomicUsize::new(0);

    struct SamplesDirGuard(&'static PathBuf);

    fn enter_isolated_samples_dir() -> SamplesDirGuard {
        let dir = SAMPLES_DIR.get_or_init(|| {
            let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../build-control/temp")
                .join(format!("pool-failover-samples-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&p);
            std::env::set_var(SAMPLES_DIR_ENV, &p);
            p
        });
        ACTIVE_TESTS.fetch_add(1, Ordering::AcqRel);
        SamplesDirGuard(dir)
    }

    impl Drop for SamplesDirGuard {
        fn drop(&mut self) {
            if ACTIVE_TESTS.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _ = std::fs::remove_dir_all(self.0);
            }
        }
    }

    async fn spawn_mock_upstream<F>(handler: F) -> String
    where
        F: Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let h = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(2048);
                    let mut tmp = [0u8; 1024];
                    while let Ok(n) = sock.read(&mut tmp).await {
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let auth = req
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("authorization").then(|| v.trim())
                        })
                        .unwrap_or("");
                    let (status, body) = h(path, auth);
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn build_app_state(toml: &str) -> Arc<AppState> {
        let manifest = v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(toml.to_owned()),
            )
            .expect("circuit ok")
            .expect("valid manifest");
        let server = manifest.enabled_servers()[0].clone();
        Arc::new(AppState::for_server(
            Arc::new(manifest),
            server,
            Arc::new(HealthStore::new()),
            Arc::new(ContinuationStore::default()),
            Arc::new(SlotStore::new()),
            Arc::new(EventRing::default()),
            1,
            1,
            None,
        ))
    }

    fn chat_ok_json(text: &str) -> String {
        json!({
            "id": "c1",
            "object": "chat.completion",
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": text }, "finish_reason": "stop" }]
        })
        .to_string()
    }

    #[tokio::test]
    async fn chat_pool_over_32_candidates_with_uncommon_statuses_recovers() {
        let _samples = enter_isolated_samples_dir();
        let base = spawn_mock_upstream(|path, _| {
            let idx: usize = path
                .trim_start_matches("/p")
                .split('/')
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            if idx == 35 {
                (200, chat_ok_json("RECOVERED_35"))
            } else {
                let code = [500, 402, 413, 429][idx % 4];
                (code, format!(r#"{{"error":{{"message":"fail-{idx}"}}}}"#))
            }
        })
        .await;
        let mut toml = String::from("version = 2\n");
        let mut tiers = Vec::new();
        for i in 1..=35 {
            toml.push_str(&format!(
                "[providers.p{i}]\nprotocol = \"openai-chat\"\nbase_url = \"{base}/p{i}/v1\"\nmodels = [\"m1\"]\n[providers.p{i}.auth]\ntype = \"api_key\"\napi_key = \"sk-{i}\"\n"
            ));
            tiers.push(format!("[{{ provider = \"p{i}\", model = \"m1\" }}]"));
        }
        toml.push_str(&format!(
            "[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18001\nendpoints = [\"openai-chat\"]\nexecution = {{ attempt_store = {{ residence_timeout_ms = 1000 }} }}\n[servers.s.routes.default]\ntiers = [{}]\n",
            tiers.join(", ")
        ));
        let state = build_app_state(&toml);
        let req = json!({ "model": "m1", "messages": [{ "role": "user", "content": "hi" }] });
        match handle_proxy_request(state, WireProtocol::OpenAiChat, None, req, Some(false)).await {
            DriverOutcome::Json { status, body } => {
                assert_eq!(status, 200);
                assert!(body.to_string().contains("RECOVERED_35"), "{body}");
            }
            other => panic!("expected recovered 200 from p35, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn chat_single_provider_tries_all_five_sibling_keys() {
        let _samples = enter_isolated_samples_dir();
        let base = spawn_mock_upstream(|_, auth| {
            if auth == "Bearer sk-5" {
                (200, chat_ok_json("KEY5_OK"))
            } else {
                (401, r#"{"error":{"message":"invalid_api_key"}}"#.to_owned())
            }
        })
        .await;
        let mut toml = format!(
            "version = 2\n[providers.pk]\nprotocol = \"openai-chat\"\nbase_url = \"{base}/v1\"\nmodels = [\"m1\"]\n[providers.pk.auth]\ntype = \"api_key\"\n"
        );
        for i in 1..=5 {
            toml.push_str(&format!(
                "[[providers.pk.auth.entries]]\nalias = \"k{i}\"\napi_key = \"sk-{i}\"\n"
            ));
        }
        toml.push_str("[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18002\nendpoints = [\"openai-chat\"]\nexecution = { attempt_store = { residence_timeout_ms = 1000 } }\n[servers.s.routes.default]\ntiers = [[{ provider = \"pk\", model = \"m1\" }]]\n");
        let state = build_app_state(&toml);
        let req = json!({ "model": "m1", "messages": [{ "role": "user", "content": "hi" }] });
        match handle_proxy_request(state, WireProtocol::OpenAiChat, None, req, Some(false)).await {
            DriverOutcome::Json { status, body } => {
                assert_eq!(status, 200);
                assert!(body.to_string().contains("KEY5_OK"), "{body}");
            }
            other => panic!("expected KEY5_OK after 4 sibling 401s, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn chat_prepare_failure_fails_over_to_next_provider() {
        let _samples = enter_isolated_samples_dir();
        let base = spawn_mock_upstream(|path, _| {
            if path.starts_with("/p2/") {
                let body = json!({
                    "id": "resp-p2",
                    "object": "response",
                    "status": "completed",
                    "output": [{ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "PREP_FALLBACK_OK" }] }]
                });
                (200, body.to_string())
            } else {
                (500, r#"{"error":{"message":"should_not_hit_p1"}}"#.to_owned())
            }
        })
        .await;
        let toml = format!(
            "version = 2\n\
[providers.p1]\nprotocol = \"openai-responses\"\nbase_url = \"{base}/p1/v1\"\nmodels = [\"m1\"]\ncompat_profile = \"responses:xingchiapi-agent-message\"\n[providers.p1.auth]\ntype = \"api_key\"\napi_key = \"sk-1\"\n\
[providers.p2]\nprotocol = \"openai-responses\"\nbase_url = \"{base}/p2/v1\"\nmodels = [\"m1\"]\n[providers.p2.auth]\ntype = \"api_key\"\napi_key = \"sk-2\"\n\
[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18003\nendpoints = [\"openai-responses\"]\n[servers.s.routes.default]\ntiers = [[{{ provider = \"p1\", model = \"m1\" }}], [{{ provider = \"p2\", model = \"m1\" }}]]\n"
        );
        let state = build_app_state(&toml);
        let req = json!({
            "model": "m1",
            "input": [{ "type": "agent_message", "content": [{ "type": "encrypted_content", "data": "cipher" }] }]
        });
        match handle_proxy_request(state, WireProtocol::OpenAiResponses, None, req, Some(false)).await {
            DriverOutcome::Json { status, body } => {
                assert_eq!(status, 200);
                assert!(body.to_string().contains("PREP_FALLBACK_OK"), "{body}");
            }
            other => panic!("expected PREP_FALLBACK_OK from p2, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn images_pool_over_8_exhaustion_abort_and_sibling_key_retry() {
        let _samples = enter_isolated_samples_dir();
        let base = spawn_mock_upstream(|path, auth| {
            if path.starts_with("/imgkey/") {
                if auth == "Bearer sk-img-2" {
                    (200, json!({ "data": [{ "url": "https://example.invalid/key2.png" }] }).to_string())
                } else {
                    (401, r#"{"error":{"message":"invalid_api_key"}}"#.to_owned())
                }
            } else if path.starts_with("/img10/") {
                (200, json!({ "data": [{ "url": "https://example.invalid/p10.png" }] }).to_string())
            } else {
                let code = if path.contains("img9") { 402 } else if path.contains("img8") { 429 } else { 500 };
                (code, r#"{"error":{"message":"UPSTREAM_IMG_SECRET_ERR"}}"#.to_owned())
            }
        })
        .await;
        let mut toml10 = String::from("version = 2\n");
        let mut tiers10 = Vec::new();
        for i in 1..=10 {
            toml10.push_str(&format!(
                "[providers.img{i}]\nprotocol = \"openai-images\"\nbase_url = \"{base}/img{i}/v1\"\nmodels = [\"gpt-image-1\"]\n[providers.img{i}.auth]\ntype = \"api_key\"\napi_key = \"sk-{i}\"\n"
            ));
            tiers10.push(format!("[{{ provider = \"img{i}\", model = \"gpt-image-1\" }}]"));
        }
        toml10.push_str(&format!(
            "[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18004\nendpoints = [\"openai-images\"]\n[servers.s.routes.image]\ntiers = [{}]\n",
            tiers10.join(", ")
        ));
        match handle_images_generations(build_app_state(&toml10), json!({ "prompt": "cat" })).await {
            DriverOutcome::Json { status, body } => {
                assert_eq!(status, 200);
                assert!(body.to_string().contains("p10.png"), "{body}");
            }
            other => panic!("expected img10 recovery, got {other:?}"),
        }

        let toml_exhaust = format!(
            "version = 2\n\
[providers.img8]\nprotocol = \"openai-images\"\nbase_url = \"{base}/img8/v1\"\nmodels = [\"gpt-image-1\"]\n[providers.img8.auth]\ntype = \"api_key\"\napi_key = \"sk-8\"\n\
[providers.img9]\nprotocol = \"openai-images\"\nbase_url = \"{base}/img9/v1\"\nmodels = [\"gpt-image-1\"]\n[providers.img9.auth]\ntype = \"api_key\"\napi_key = \"sk-9\"\n\
[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18005\nendpoints = [\"openai-images\"]\n[servers.s.routes.image]\ntiers = [[{{ provider = \"img8\", model = \"gpt-image-1\" }}], [{{ provider = \"img9\", model = \"gpt-image-1\" }}]]\n"
        );
        match handle_images_generations(build_app_state(&toml_exhaust), json!({ "prompt": "cat" })).await {
            DriverOutcome::TransportAbort { reason } => {
                assert!(!reason.contains("429") && !reason.contains("402") && !reason.contains("UPSTREAM_IMG_SECRET_ERR"), "{reason}");
            }
            other => panic!("expected TransportAbort on exhaustion, got {other:?}"),
        }

        let toml_key = format!(
            "version = 2\n[providers.imgk]\nprotocol = \"openai-images\"\nbase_url = \"{base}/imgkey/v1\"\nmodels = [\"gpt-image-1\"]\n[providers.imgk.auth]\ntype = \"api_key\"\n\
[[providers.imgk.auth.entries]]\nalias = \"k1\"\napi_key = \"sk-img-1\"\n\
[[providers.imgk.auth.entries]]\nalias = \"k2\"\napi_key = \"sk-img-2\"\n\
[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18006\nendpoints = [\"openai-images\"]\n[servers.s.routes.image]\ntiers = [[{{ provider = \"imgk\", model = \"gpt-image-1\" }}]]\n"
        );
        match handle_images_generations(build_app_state(&toml_key), json!({ "prompt": "cat" })).await {
            DriverOutcome::Json { status, body } => {
                assert_eq!(status, 200);
                assert!(body.to_string().contains("key2.png"), "{body}");
            }
            other => panic!("expected img sibling key retry success, got {other:?}"),
        }
    }

    async fn spawn_timed_mock(delay_for_path: impl Fn(&str) -> u64 + Send + Sync + 'static) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let delay_fn = Arc::new(delay_for_path);
        let (a_bg, p_bg) = (Arc::clone(&active), Arc::clone(&peak));
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let (act, pk, df) = (Arc::clone(&a_bg), Arc::clone(&p_bg), Arc::clone(&delay_fn));
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(1024);
                    let mut tmp = [0u8; 1024];
                    while let Ok(n) = sock.read(&mut tmp).await {
                        if n == 0 { break; }
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let cur = act.fetch_add(1, Ordering::AcqRel) + 1;
                    pk.fetch_max(cur, Ordering::AcqRel);
                    tokio::time::sleep(std::time::Duration::from_millis(df(path))).await;
                    let body = chat_ok_json(&format!("OK:{path}"));
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                    act.fetch_sub(1, Ordering::AcqRel);
                });
            }
        });
        (format!("http://{addr}"), peak)
    }

    #[tokio::test]
    async fn single_provider_saturated_blocks_in_fifo_backoff_without_error() {
        let _samples = enter_isolated_samples_dir();
        let (base, peak) = spawn_timed_mock(|_| 120).await;
        let toml = format!(
            "version = 2\n[providers.p1]\nprotocol = \"openai-chat\"\nbase_url = \"{base}/p1/v1\"\nmodels = [\"m1\"]\nlocal = false\n[providers.p1.concurrency]\nmax_in_flight = 1\nacquire_timeout_ms = 50\nbackoff_ladder_ms = [20, 40, 80]\n[providers.p1.auth]\ntype = \"api_key\"\napi_key = \"sk-1\"\n[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18011\nendpoints = [\"openai-chat\"]\n[servers.s.routes.default]\ntiers = [[{{ provider = \"p1\", model = \"m1\" }}]]\n"
        );
        let state = build_app_state(&toml);
        let req = json!({ "model": "m1", "messages": [{ "role": "user", "content": "hi" }] });
        let results = futures_util::future::join_all((0..3).map(|_| {
            handle_proxy_request(Arc::clone(&state), WireProtocol::OpenAiChat, None, req.clone(), Some(false))
        })).await;
        for out in results {
            assert!(matches!(out, DriverOutcome::Json { status: 200, .. }), "expected 200, got {out:?}");
        }
        assert!(peak.load(Ordering::Acquire) <= 1, "peak in-flight exceeded 1");
    }

    #[tokio::test]
    async fn multi_provider_all_saturated_waits_and_picks_first_freed_slot() {
        let _samples = enter_isolated_samples_dir();
        let (base, _peak) = spawn_timed_mock(|path| if path.starts_with("/p1/") { 240 } else { 80 }).await;
        let toml = format!(
            "version = 2\n[providers.p1]\nprotocol = \"openai-chat\"\nbase_url = \"{base}/p1/v1\"\nmodels = [\"m1\"]\nlocal = false\n[providers.p1.concurrency]\nmax_in_flight = 1\nacquire_timeout_ms = 50\nbackoff_ladder_ms = [20, 40]\n[providers.p1.auth]\ntype = \"api_key\"\napi_key = \"sk-1\"\n[providers.p2]\nprotocol = \"openai-chat\"\nbase_url = \"{base}/p2/v1\"\nmodels = [\"m1\"]\nlocal = false\n[providers.p2.concurrency]\nmax_in_flight = 1\nacquire_timeout_ms = 50\nbackoff_ladder_ms = [20, 40]\n[providers.p2.auth]\ntype = \"api_key\"\napi_key = \"sk-2\"\n[servers.s]\nenabled = true\nbind = \"127.0.0.1\"\nport = 18012\nendpoints = [\"openai-chat\"]\n[servers.s.routes.default]\ntiers = [[{{ provider = \"p1\", model = \"m1\" }}], [{{ provider = \"p2\", model = \"m1\" }}]]\n"
        );
        let state = build_app_state(&toml);
        let req = json!({ "model": "m1", "messages": [{ "role": "user", "content": "hi" }] });
        let results = futures_util::future::join_all((0..3).map(|_| {
            handle_proxy_request(Arc::clone(&state), WireProtocol::OpenAiChat, None, req.clone(), Some(false))
        })).await;
        for out in results {
            assert!(matches!(out, DriverOutcome::Json { status: 200, .. }), "expected 200, got {out:?}");
        }
    }
}
