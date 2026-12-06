//! P6 seeded Relay terminal-failure public-entry case.

use super::*;
use futures_util::StreamExt;
use reqwest::StatusCode;
use std::time::Duration;

/// P6: seeded Relay A(503) -> B(503) exhaustion. The artifact still records the
/// ordered [A, B] and carries B's original terminal source; the client receives
/// B's final real HTTP error with required protocol framing only.
#[tokio::test]
async fn fa22072_seeded_relay_terminal_failure_evidence_public_entry() {
    let (home, _lock) = LOCK.lock().await;
    std::env::set_var(KEY_ENV, KEY);
    let client = recovery_client();
    let mut controls = Vec::new();
    let mut diagnostics = Vec::new();
    for stream in [false, true] {
        let mut case = start_http_case_with_held_peer(
            "relay_recovery_terminal",
            &[
                CasePeer {
                    id: "alpha",
                    wire: ALPHA_WIRE,
                    interface: "openai_chat",
                    priority: Some(2),
                    reply: PeerReply::HttpError {
                        status: 503,
                        body: owned_a_503_body(),
                    },
                },
                CasePeer {
                    id: "beta",
                    wire: BETA_WIRE,
                    interface: "responses",
                    priority: Some(1),
                    reply: PeerReply::HttpError {
                        status: 503,
                        body: owned_b_503_body(),
                    },
                },
                CasePeer {
                    id: "decoy",
                    wire: "decoy-wire",
                    interface: "responses",
                    priority: None,
                    reply: PeerReply::Business {
                        text: "DECOY",
                        wire: "decoy-wire",
                    },
                },
            ],
            stream.then_some("beta"),
        )
        .await;
        let label = format!("seeded-relay-terminal stream={stream}");
        let marker = format!("OWNED_RECOVERY_P6_STREAM_{stream}");
        let response = client
            .post(format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                case.port
            ))
            .json(&recovery_chat_request(&marker, stream))
            .send()
            .await;
        if stream {
            // Keep Beta's terminal response pending until the client has
            // received its head. Beta's arrival proves the real fallback ran.
            let beta = &mut case.peers[1];
            if !matches!(
                tokio::time::timeout(Duration::from_secs(3), beta.arrived.take().unwrap()).await,
                Ok(Ok(_))
            ) {
                controls.push(format!("{label}: held Beta never received the fallback"));
            }
            if beta.release.take().unwrap().send(()).is_err() {
                controls.push(format!("{label}: failed to release the held Beta response"));
            }
        }
        let expected_body = owned_b_503_body().to_string();
        match response {
            Ok(response) if stream => {
                let status = response.status();
                let content_type = response.headers().get("content-type");
                if status != StatusCode::OK
                    || !content_type.is_some_and(|header| header == "text/event-stream")
                {
                    controls.push(format!(
                        "{label}: expected a committed SSE head, got {status} {content_type:?}"
                    ));
                }
                let mut wire = Vec::new();
                let mut body = response.bytes_stream();
                while let Some(chunk) = body.next().await {
                    match chunk {
                        Ok(bytes) => wire.extend_from_slice(&bytes),
                        Err(error) => {
                            if error.is_timeout() {
                                controls.push(format!("{label}: SSE did not settle: {error}"));
                            }
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&wire);
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                let frames: Vec<_> = normalized
                    .split("\n\n")
                    .map(|frame| {
                        frame
                            .lines()
                            .filter(|line| !line.starts_with(':'))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .filter(|frame| !frame.is_empty())
                    .collect();
                let expected_frame = format!("data: {expected_body}");
                if frames != [expected_frame]
                    || !normalized.ends_with("\n\n")
                    || text.contains(KEY)
                    || text.contains("OWNED_A_503_PRIVATE")
                    || text.contains("[DONE]")
                {
                    controls.push(format!(
                        "{label}: SSE must carry only Beta's exact error frame: {text:?}"
                    ));
                }
            }
            Ok(response) => {
                let status = response.status();
                let content_type = response.headers().get("content-type");
                let source = response.headers().get("x-owned-provider");
                if status != StatusCode::SERVICE_UNAVAILABLE
                    || !content_type.is_some_and(|header| header == "application/json")
                    || !source.is_some_and(|header| header == "beta")
                {
                    controls.push(format!(
                        "{label}: Beta 503 lost status or headers: {status} {content_type:?} {source:?}"
                    ));
                }
                match response.bytes().await {
                    Ok(body) if body.as_ref() == expected_body.as_bytes() => {}
                    actual => controls.push(format!(
                        "{label}: expected Beta's complete 503 body, got {actual:?}"
                    )),
                }
            }
            Err(error) => controls.push(format!("{label}: client received no head: {error}")),
        }
        let counts = case.counts().await;
        let order = case.order.lock().await.clone();
        if counts != [1, 1, 0] || order != ["alpha", "beta"] {
            controls.push(format!(
                "{label}: expected one send each to A and B with decoy zero: counts={counts:?} order={order:?}"
            ));
        }
        if let Err(error) = case.barrier().await {
            controls.push(format!("{label}: diagnostic worker did not drain: {error}"));
        }
        let (_dirs, artifact) = read_case_artifact(case.port, &marker, &mut controls, &label);
        match artifact {
            Some(artifact) => {
                check_failed_wire_pair(&artifact, &marker, &mut diagnostics);
                if artifact_sources(&artifact) != expected_pair()
                    || artifact["attempts"][0]["provider_status"] != 503
                    || artifact["attempts"][1]["provider_status"] != 503
                    || artifact["terminal_source"]
                        != serde_json::to_value(expected_relay_b()).unwrap()
                {
                    diagnostics.push(format!(
                        "{label}: seeded Relay exhaustion must keep the ordered [A, B] and B's terminal source: {artifact:?}"
                    ));
                }
            }
            None => diagnostics.push(format!(
                "{label}: seeded Relay exhaustion lost its [A, B] artifact"
            )),
        }
        case.shutdown(&mut controls).await;
    }
    std::env::remove_var(KEY_ENV);
    drop(home);
    assert!(
        controls.is_empty(),
        "seeded Relay terminal controls failed: {controls:?}"
    );
    assert!(
        diagnostics.is_empty(),
        "seeded Relay terminal diagnostic RED: {diagnostics:?}"
    );
}
