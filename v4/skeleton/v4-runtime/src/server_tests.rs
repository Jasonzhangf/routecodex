// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::console_meta::{extract_console_meta, parse_gemini_model_action};
    use axum::http::{HeaderMap, HeaderValue};
    use serde_json::json;

    #[test]
    fn extract_console_meta_prioritizes_cache_key_and_session_over_project() {
        let mut headers = HeaderMap::new();
        headers.insert("user-agent", HeaderValue::from_static("codex-cli/1.0"));
        headers.insert("x-workdir", HeaderValue::from_static("/Users/me/repo"));

        let meta_ck =
            extract_console_meta(&headers, &json!({ "prompt_cache_key": "cache-alpha" }));
        assert_eq!(meta_ck.color_key.as_deref(), Some("cache-alpha"));
        assert_eq!(meta_ck.session_id.as_deref(), Some("cache-alpha"));
        assert_eq!(meta_ck.project.as_deref(), Some("repo"));

        let meta_cid =
            extract_console_meta(&headers, &json!({ "prompt_cache_id": "cache-beta" }));
        assert_eq!(meta_cid.color_key.as_deref(), Some("cache-beta"));
        assert_eq!(meta_cid.session_id.as_deref(), Some("cache-beta"));

        let mut sess_headers = headers.clone();
        sess_headers.insert("x-session-id", HeaderValue::from_static("sess-gamma"));
        let meta_sess = extract_console_meta(&sess_headers, &json!({}));
        assert_eq!(meta_sess.color_key.as_deref(), Some("sess-gamma"));
        assert_eq!(meta_sess.session_id.as_deref(), Some("sess-gamma"));

        let meta_ck_beats_sess = extract_console_meta(
            &sess_headers,
            &json!({ "prompt_cache_key": "cache-override" }),
        );
        assert_eq!(
            meta_ck_beats_sess.color_key.as_deref(),
            Some("cache-override")
        );
        assert_eq!(meta_ck_beats_sess.session_id.as_deref(), Some("sess-gamma"));

        let meta_fallback = extract_console_meta(&headers, &json!({}));
        assert_eq!(
            meta_fallback.color_key.as_deref(),
            Some("rcc-session:codex:repo")
        );
        assert_eq!(meta_fallback.session_id, None);
    }

    #[test]
    fn parse_gemini_model_action_handles_stream_nonstream_and_invalid() {
        assert_eq!(
            parse_gemini_model_action("/gemini-2.5-pro:streamGenerateContent"),
            Ok(("gemini-2.5-pro".to_owned(), true))
        );
        assert_eq!(
            parse_gemini_model_action("gemini-2.5-flash:generateContent"),
            Ok(("gemini-2.5-flash".to_owned(), false))
        );
        assert_eq!(
            parse_gemini_model_action(":generateContent"),
            Err("EMPTY_GEMINI_MODEL")
        );
        assert_eq!(
            parse_gemini_model_action("gemini-2.5-pro:countTokens"),
            Err("UNSUPPORTED_GEMINI_ACTION")
        );
    }

    #[tokio::test]
    async fn streaming_sse_emits_keepalive_and_releases_inflight_guard() {
        use super::super::{build_streaming_sse_response_with_keepalive, InFlightGuard};
        use futures_util::StreamExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::sync::{mpsc, Notify};

        let active = Arc::new(AtomicUsize::new(0));
        let notify = Arc::new(Notify::new());
        let guard = InFlightGuard::acquire(&active, &notify);
        assert_eq!(active.load(Ordering::Acquire), 1);

        let (tx, rx) = mpsc::channel(4);
        let resp = build_streaming_sse_response_with_keepalive(
            200,
            vec![b"data: first\n\n".to_vec()],
            rx,
            40,
            guard,
        );
        let mut body = resp.into_body().into_data_stream();
        let first = body.next().await.expect("first").expect("ok");
        assert_eq!(&first[..], b"data: first\n\n");
        let ka = body.next().await.expect("keepalive").expect("ok");
        assert_eq!(&ka[..], b": keep-alive\n\n");
        tx.send(Ok(b"data: second\n\n".to_vec())).await.expect("send");
        drop(tx);
        let second = body.next().await.expect("second").expect("ok");
        assert_eq!(&second[..], b"data: second\n\n");
        assert!(body.next().await.is_none());
        drop(body);
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn wait_for_inflight_drain_returns_when_last_guard_drops() {
        use super::super::{wait_for_inflight_drain, InFlightGuard};
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;
        use tokio::sync::Notify;

        let active = Arc::new(AtomicUsize::new(0));
        let notify = Arc::new(Notify::new());
        let trackers = vec![(active.clone(), notify.clone())];

        let t0 = std::time::Instant::now();
        wait_for_inflight_drain(&trackers, 500).await;
        assert!(t0.elapsed() < std::time::Duration::from_millis(100));

        let guard = InFlightGuard::acquire(&active, &notify);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            drop(guard);
        });
        let t1 = std::time::Instant::now();
        wait_for_inflight_drain(&trackers, 1000).await;
        assert!(t1.elapsed() < std::time::Duration::from_millis(400));
    }
}
