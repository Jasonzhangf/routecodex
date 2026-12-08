use super::*;
use crate::webui_observability::build_v3_obs_request_key;
use crate::webui_observability::V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT;
use routecodex_v3_runtime::V3RelayErrorOperatorFault;
use std::fs;

fn test_identity() -> V3ConsoleLogIdentity {
    V3ConsoleLogIdentity {
        color_key: None,
        session_id: "transport-disconnect".to_string(),
        project_path: Some("/tmp/rules".to_string()),
    }
}

fn test_state(name: &str) -> (Arc<V3ListenerState>, std::path::PathBuf) {
    let log_file = crate::tests::test_v3_console_log_file(name);
    let _ = fs::remove_file(&log_file);
    let state = crate::tests::test_v3_listener_state(&log_file, 5555);
    (state, log_file)
}

fn cancel_row(
    state: &Arc<V3ListenerState>,
    request_id: &str,
) -> crate::webui_observability::V3ObsRequestRow {
    let rows = state.webui_observability.rows().unwrap();
    assert_eq!(
        rows.len(),
        1,
        "one disconnect must fold to one terminal row"
    );
    rows.get(&build_v3_obs_request_key(5555, request_id))
        .expect("the disconnect consumer must record its terminal row")
        .clone()
}

#[test]
fn transport_disconnect_source_records_client_cancel_row() {
    let (state, log_file) = test_state("transport-disconnect-ok");
    let request_id = "req-transport-disconnect-ok";
    let source = routecodex_v3_runtime::foundation::project_v3_server_boundary_error_via_sdk(
        V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected while the runtime outcome was pending",
        (),
        None,
    )
    .expect("the ClientDisconnect source must raise through the boundary entry");

    record_v3_transport_disconnect_source_result(
        &state,
        "/v1/responses",
        request_id,
        "responses",
        &test_identity(),
        Ok(source),
    );

    let row = cancel_row(&state, request_id);
    assert_eq!(row.event_type, "request.cancelled", "{}", row.event_type);
    assert_eq!(row.result.as_deref(), Some("cancelled"));
    assert_eq!(row.meta.provider_status, None);
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("client_disconnect"),
        "{row:?}"
    );
    let observed = row
        .meta
        .observed_error
        .expect("cancel row keeps typed truth");
    assert_eq!(observed.source, V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT);
    assert!(
        observed.chain.is_empty(),
        "the source-only lane must not claim an Error06 chain: {observed:?}"
    );
    let _ = fs::remove_file(&log_file);
}

#[test]
fn transport_disconnect_source_fault_keeps_policy_and_original_cause() {
    let (state, log_file) = test_state("transport-disconnect-fault");
    let request_id = "req-transport-disconnect-fault";
    let original = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected while the runtime outcome was pending",
    );
    let policy = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Error01SourceRaised",
        "err01_source_operator_sdk_failure",
        "synthetic Err01 SDK fault consumer fixture",
    );

    record_v3_transport_disconnect_source_result(
        &state,
        "/v1/responses",
        request_id,
        "responses",
        &test_identity(),
        Err(V3RelayErrorOperatorFault {
            policy_failure: Box::new(policy.clone()),
            original_source: Some(Box::new(original.clone())),
        }),
    );

    let row = cancel_row(&state, request_id);
    assert_eq!(row.event_type, "request.cancelled", "{}", row.event_type);
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("client_disconnect"),
        "only the original cause may justify the cancel row: {row:?}"
    );
    assert_ne!(row.meta.provider_status, Some(502));
    let log = fs::read_to_string(&log_file).unwrap();
    assert!(log.contains("policy_source="), "{log}");
    assert!(log.contains("original_source="), "{log}");
    assert_eq!(row.meta.provider_status, None);
    assert_eq!(
        row.meta.observed_error.as_ref().unwrap().source,
        V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT
    );
    assert!(log.contains(&format!("policy_source={policy:?}")), "{log}");
    assert!(
        log.contains(&format!("original_source={:?}", Some(Box::new(original)))),
        "{log}"
    );
    let _ = fs::remove_file(&log_file);
}

#[test]
fn transport_disconnect_source_fault_without_original_records_no_row() {
    let (state, log_file) = test_state("transport-disconnect-no-cause");
    let policy = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Error01SourceRaised",
        "err01_source_operator_sdk_failure",
        "synthetic Err01 SDK fault without an original cause",
    );

    record_v3_transport_disconnect_source_result(
        &state,
        "/v1/responses",
        "req-transport-disconnect-no-cause",
        "responses",
        &test_identity(),
        Err(V3RelayErrorOperatorFault {
            policy_failure: Box::new(policy),
            original_source: None,
        }),
    );

    assert!(
        state.webui_observability.rows().unwrap().is_empty(),
        "a fault without an original cause must not invent a disconnect row"
    );
    let log = fs::read_to_string(&log_file).unwrap();
    assert!(log.contains("policy_source="), "{log}");
    assert!(log.contains("original_source=None"), "{log}");
    let _ = fs::remove_file(&log_file);
}
