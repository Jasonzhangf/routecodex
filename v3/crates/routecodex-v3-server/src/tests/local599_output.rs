use super::*;

#[tokio::test]
async fn dagpipe_inspect_http_endpoint_serves_loopback_and_rejects_remote_peers() {
    let log = crate::test_instance_path("rcc-dagpipe-inspect", ".log");
    let state = test_v3_listener_state_with_debug(&log, 5555, false, false, None, false);
    let mut app_for_remote = build_v3_listener_router((*state).clone());
    let remote_request = axum::http::Request::builder()
        .method("GET")
        .uri("/_routecodex/dagpipe/inspect")
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [192, 0, 2, 10],
            4321,
        ))))
        .body(axum::body::Body::empty())
        .unwrap();
    let forbidden = tower_service::Service::call(&mut app_for_remote, remote_request)
        .await
        .unwrap();
    assert_eq!(forbidden.status(), axum::http::StatusCode::FORBIDDEN);

    let router = build_v3_listener_router((*state).clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .await
        .unwrap();
    });
    let response = reqwest::Client::new()
        .get(format!("http://{addr}/_routecodex/dagpipe/inspect"))
        .send()
        .await
        .expect("loopback dagpipe inspect HTTP call must succeed");
    assert_eq!(response.status().as_u16(), 200);
    let report: serde_json::Value = response.json().await.unwrap();
    assert_eq!(report["sdk"], "pipeline_runtime@0.4.0");
    assert_eq!(report["ontology"]["receipt"]["status"], "ok");
    assert_eq!(report["ontology"]["objects"].as_array().unwrap().len(), 12);
    assert_eq!(
        report["ontology"]["relations"].as_array().unwrap().len(),
        12
    );
    assert_eq!(
        report["ontology"]["write_guards"].as_array().unwrap().len(),
        6
    );
    assert_eq!(report["native_chip_chains"].as_array().unwrap().len(), 15);
    assert!(!report["canonical_operation_graphs"]["request"]
        .as_array()
        .unwrap()
        .is_empty());
    let _ = stop.send(());
    server.await.unwrap();
    let _ = std::fs::remove_file(&log);
}
