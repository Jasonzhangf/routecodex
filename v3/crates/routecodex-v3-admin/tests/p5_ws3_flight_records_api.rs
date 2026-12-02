use routecodex_v3_admin::{router, AppState};
use routecodex_v3_debug::{
    encode_v3_codex_sample_path_segment, format_v3_codex_sample_endpoint_dir,
};
use serde_json::Value;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use tower_service::Service;

const REQUEST_ID: &str = "ws3-api-record-canary-20261201";

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).expect("create temp directory");
    path
}

fn write_record(root: &Path, request_id: &str, listener: &str, port: u16) {
    let endpoint = "/v1/responses";
    let dir = root
        .join(format_v3_codex_sample_endpoint_dir("responses", endpoint))
        .join("ports")
        .join(port.to_string())
        .join(encode_v3_codex_sample_path_segment(request_id));
    std::fs::create_dir_all(&dir).expect("flight record directory");
    let artifacts = [
        (
            "client-request.json",
            r#"{"model":"m1","api_key":"[REDACTED]","input":"test"}"#,
        ),
        ("attempts/1/provider-request.json", r#"{"api_key":"[REDACTED]"}"#),
        (
            "attempts/1/provider-response.json",
            r#"{"output":"ok","password":"[REDACTED]"}"#,
        ),
        (
            "replay.sh",
            "#!/bin/sh\nset -eu\n[ \"$#\" -eq 2 ] || { echo 'usage: replay.sh BASE_URL CREDENTIAL_ENV_VAR' >&2; exit 2; }\nbase_url=$1\ncredential_env=$2\ncredential=$(printenv \"$credential_env\")\nrecord_dir=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\nexec curl --header \"Authorization: Bearer $credential\" --data-binary \"@$record_dir/client-request.json\" \"${base_url%/}/v1/responses\"\n",
        ),
    ];
    for (name, body) in artifacts {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).expect("artifact parent");
        std::fs::write(path, body).expect("artifact bytes");
    }
    let manifest = serde_json::json!({
        "schema_version": 1,
        "record": {
            "capture": {
                "request_id": request_id,
                "listener": listener,
                "port": port,
                "entry_protocol": "responses",
                "method": "POST",
                "endpoint": endpoint,
                "client_headers": {"authorization":"[REDACTED]"},
                "attempts": [],
                "triggers": ["explicit_debug"]
            },
            "final_outcome": {"kind":"business_success"}
        },
        "replay_complete": true,
        "incomplete_artifacts": {},
        "artifacts": artifacts.iter().map(|(name, _)| name).collect::<Vec<_>>()
    });
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .expect("manifest bytes");
}

async fn serve(home: &Path) -> (axum::Router, String) {
    let config = home.join("config.toml");
    std::fs::write(&config, "version = 3\n").expect("config fixture");
    let state = AppState::new(config);
    assert!(
        state.admin_token.is_some(),
        "Admin token must be provisioned"
    );
    let token = state.admin_token.clone().expect("admin token");
    (router(state), token)
}

async fn get(app: &axum::Router, path: &str) -> axum::response::Response {
    let mut app = app.clone();
    poll_fn(|cx| {
        <axum::Router as Service<axum::http::Request<axum::body::Body>>>::poll_ready(&mut app, cx)
    })
    .await
    .expect("router ready");
    <axum::Router as Service<axum::http::Request<axum::body::Body>>>::call(
        &mut app,
        axum::http::Request::builder()
            .uri(path)
            .header(axum::http::header::HOST, "127.0.0.1")
            .body(axum::body::Body::empty())
            .expect("admin request"),
    )
    .await
    .expect("admin response")
}

#[tokio::test]
async fn p5_ws3_flight_record_admin_api() {
    let home = temp_dir("p5-ws3-flight-home");
    std::env::set_var("HOME", &home);
    let samples_root = home.join(".rcc").join("codex-samples");
    write_record(&samples_root, REQUEST_ID, "test-listener", 19876);
    write_record(&samples_root, REQUEST_ID, "other-listener", 19877);

    let pending_id = "ws3-api-pending-20261201";
    let pending_dir = samples_root
        .join("openai-responses")
        .join("ports")
        .join("19878");
    std::fs::create_dir_all(&pending_dir).expect("pending parent");
    std::fs::create_dir_all(pending_dir.join(format!(".flight-{}-pending", std::process::id())))
        .expect("pending staging directory");
    // A request under the invisible staging name is not exposed as a complete record.
    let absent_final = pending_dir.join(pending_id);
    assert!(!absent_final.exists());

    let (app, _token) = serve(&home).await;
    let url = format!("/api/debug/flight-records/{REQUEST_ID}");

    let mut unauthorized_app = app.clone();
    poll_fn(|cx| {
        <axum::Router as Service<axum::http::Request<axum::body::Body>>>::poll_ready(
            &mut unauthorized_app,
            cx,
        )
    })
    .await
    .expect("router ready");
    let denied = <axum::Router as Service<axum::http::Request<axum::body::Body>>>::call(
        &mut unauthorized_app,
        axum::http::Request::builder()
            .uri(&url)
            .header(axum::http::header::HOST, "untrusted.example")
            .body(axum::body::Body::empty())
            .expect("unauthorized request"),
    )
    .await
    .expect("unauthorized response");
    assert_eq!(denied.status(), axum::http::StatusCode::FORBIDDEN);

    let ambiguous = get(&app, &url).await;
    assert_eq!(ambiguous.status(), axum::http::StatusCode::BAD_REQUEST);
    let authorized = get(&app, &format!("{url}?listener=test-listener")).await;
    assert_eq!(authorized.status(), axum::http::StatusCode::OK);
    let body: Value = response_json(authorized).await;
    assert_eq!(
        body["manifest"]["record"]["capture"]["request_id"],
        REQUEST_ID
    );
    assert!(body["manifest"]["replay_complete"].as_bool().unwrap());
    assert!(body["artifacts"].as_array().unwrap().iter().any(|item| {
        item["file"] == "client-request.json" && item["size_bytes"].as_u64().is_some()
    }));

    let export = get(&app, &format!("{url}?export=1&listener=test-listener")).await;
    assert_eq!(export.status(), axum::http::StatusCode::OK);
    let package: Value = response_json(export).await;
    assert!(package["artifacts"]["client-request.json"].is_string());
    assert!(package["artifacts"]["attempts/1/provider-request.json"].is_string());
    let replay = package["artifacts"]["replay.sh"]
        .as_str()
        .expect("replay script");
    assert!(replay.contains("BASE_URL CREDENTIAL_ENV_VAR"));
    assert!(replay.contains("client-request.json"));
    let output = serde_json::to_string(&package).unwrap();
    for canary in [
        "CLIENT_CANARY",
        "REQUEST_CANARY",
        "PROVIDER_CANARY",
        "PROVIDER_BODY_CANARY",
        "RESPONSE_CANARY",
    ] {
        assert!(!output.contains(canary), "credential leaked: {canary}");
    }

    for missing_id in ["not-found-flight-record", "expired-flight-record"] {
        if missing_id == "expired-flight-record" {
            std::fs::create_dir_all(
                samples_root
                    .join("openai-responses")
                    .join("ports")
                    .join("19876")
                    .join(missing_id),
            )
            .expect("expired directory fixture");
        }
        let missing = get(&app, &format!("/api/debug/flight-records/{missing_id}")).await;
        assert_eq!(missing.status(), axum::http::StatusCode::NOT_FOUND);
    }

    let malformed = get(&app, "/api/debug/flight-records/bad%20id").await;
    assert_eq!(malformed.status(), axum::http::StatusCode::BAD_REQUEST);
    let encoded_traversal = get(&app, "/api/debug/flight-records/%252e%252e").await;
    assert_eq!(
        encoded_traversal.status(),
        axum::http::StatusCode::BAD_REQUEST
    );
    assert!(!home
        .join(".rcc")
        .join("codex-samples")
        .parent()
        .unwrap()
        .join("etc")
        .exists());

    let pending = get(&app, &format!("/api/debug/flight-records/{pending_id}")).await;
    assert_eq!(pending.status(), axum::http::StatusCode::NOT_FOUND);

    let qualified = get(&app, &format!("{url}?listener=other-listener&port=19877")).await;
    assert_eq!(qualified.status(), axum::http::StatusCode::OK);

    std::fs::remove_dir_all(home).expect("remove isolated fixtures");
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    serde_json::from_slice(&bytes).expect("JSON response")
}
