// feature_id: v3.admin_api
// Sanitized Flight Record lookup and export for the authenticated Admin API.

use super::observability::resolve_v3_obs_sample_dirs;
use crate::AppState;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde_json::{json, Map, Value};
use std::path::Path;

pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new().route(
        "/api/debug/flight-records/:request_id",
        axum::routing::get(flight_record),
    )
}

fn valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
}

fn error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

async fn flight_record(
    State(_state): State<AppState>,
    AxumPath(request_id): AxumPath<String>,
    raw_query: RawQuery,
) -> Response {
    if !valid_request_id(&request_id) {
        return error(StatusCode::BAD_REQUEST, "invalid_request_id");
    }
    let params = super::observability::query_params(&raw_query);
    let export = match params.get("export").map(String::as_str) {
        None | Some("0") => false,
        Some("1") => true,
        Some(_) => return error(StatusCode::BAD_REQUEST, "invalid_export"),
    };
    let listener = params.get("listener").map(String::as_str);
    let port = match params.get("port") {
        Some(value) => match value.parse::<u16>() {
            Ok(port) => Some(port),
            Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_port"),
        },
        None => None,
    };
    if listener.is_some_and(|value| value.is_empty()) {
        return error(StatusCode::BAD_REQUEST, "invalid_listener");
    }
    if listener.is_some_and(|value| {
        value.len() > 128
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    }) {
        return error(StatusCode::BAD_REQUEST, "invalid_listener");
    }

    let dirs = match resolve_v3_obs_sample_dirs(&request_id) {
        Ok(dirs) => dirs,
        Err(_) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "flight_record_lookup_failed",
            )
        }
    };
    if dirs.is_empty() {
        return error(StatusCode::NOT_FOUND, "flight_record_not_found");
    }

    let mut matches = Vec::new();
    for dir in dirs {
        let read = match routecodex_v3_debug::FlightRecordStore::read(&dir) {
            Ok(read) => read,
            Err(reason) if missing_record_component(&dir, &reason) => continue,
            Err(_) => {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "flight_record_read_failed",
                )
            }
        };
        let record_listener = read.manifest.record["capture"]["listener"].as_str();
        let record_port = read.manifest.record["capture"]["port"].as_u64();
        if read.manifest.record["capture"]["request_id"].as_str() != Some(request_id.as_str()) {
            continue;
        }
        if listener.is_some_and(|wanted| record_listener != Some(wanted))
            || port.is_some_and(|wanted| record_port != Some(u64::from(wanted)))
        {
            continue;
        }
        matches.push((dir, read));
    }
    match matches.len() {
        0 => return error(StatusCode::NOT_FOUND, "flight_record_not_found"),
        1 => {}
        _ => return error(StatusCode::BAD_REQUEST, "ambiguous_request_id"),
    }
    let (_dir, read) = matches.pop().expect("one match");
    if export {
        export_package(read).unwrap_or_else(|| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "flight_record_export_failed",
            )
        })
    } else {
        let export_url = format!("/api/debug/flight-records/{request_id}?export=1");
        let artifacts: Vec<Value> = read
            .artifacts
            .iter()
            .map(|(name, bytes)| json!({ "file": name, "size_bytes": bytes.len(), "export_url": export_url }))
            .collect();
        let manifest = match serde_json::to_value(read.manifest) {
            Ok(manifest) => manifest,
            Err(_) => {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "flight_record_read_failed",
                )
            }
        };
        json_response(
            json!({ "manifest": manifest, "artifacts": artifacts, "export_url": export_url }),
        )
    }
}

fn missing_record_component(directory: &Path, reason: &str) -> bool {
    reason == "cannot read manifest" && !directory.join("manifest.json").exists()
}

fn export_package(read: routecodex_v3_debug::FlightRecordRead) -> Option<Response> {
    let mut artifacts = Map::new();
    for (name, bytes) in read.artifacts {
        let content = String::from_utf8(bytes).ok()?;
        artifacts.insert(name, Value::String(content));
    }
    let manifest = serde_json::to_value(read.manifest).ok()?;
    Some(json_response(
        json!({ "manifest": manifest, "artifacts": artifacts }),
    ))
}

fn json_response(value: Value) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::from(value.to_string()))
        .expect("flight record JSON response builds")
}
