// feature_id: v3.webui_request_observability
// Aggregates per-listener persisted JSONL projections for the single WebUI.
//
// This module keeps the shared record/store core: the typed query projection and
// its row helpers, the record list and record detail handlers, and their unit
// tests. The cooldown passthrough, the whitelisted artifact drill-down and the
// SSE live tail live in the `observability` submodules. Every route they serve
// is still declared in the single route table below, which `api/mod.rs` merges
// behind the router-wide admin token layer.

mod artifacts;
mod cooldown;
mod provider_usage;
mod store_cache;
mod stream;

pub(crate) use self::artifacts::resolve_v3_obs_sample_dirs;
use self::artifacts::{
    artifact_content, artifacts, list_v3_obs_artifacts, resolve_v3_obs_sample_dir,
};
use self::cooldown::{add_cooldown, cooldown_pool, probe_cooldown, remove_cooldown};
use self::provider_usage::{build_provider_usage, normalize_retained_usage, UsageView};
pub(crate) use self::store_cache::visit_v3_obs_stores;
use self::store_cache::{
    read_provider_usage_facts, read_v3_obs_projection, read_v3_obs_rows_for_request_key,
};
use self::stream::stream;
use crate::AppState;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use routecodex_v3_runtime::hub_v1::usage_normalization::split_v3_canonical_usage_cache;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

// @table:decisions object=ObservabilityErrorResultKinds module=admin-observability
const OBSERVABILITY_ERROR_RESULT_KINDS: &[(&str, bool)] =
    &[("error", true), ("failed-attempt", true)];

pub(super) fn is_observability_error_result(result: Option<&str>) -> bool {
    result.is_some_and(|result| {
        routecodex_v3_config::table_fsm::select(OBSERVABILITY_ERROR_RESULT_KINDS, |&(row, _)| {
            row == result
        })
        .is_some()
    })
}

pub(crate) fn routes() -> axum::Router<crate::AppState> {
    axum::Router::new()
        .route("/api/observability/records", axum::routing::get(records))
        .route(
            "/api/observability/records/:request_key",
            axum::routing::get(record_detail),
        )
        .route(
            "/api/observability/artifacts",
            axum::routing::get(artifacts),
        )
        .route(
            "/api/observability/artifacts/content",
            axum::routing::get(artifact_content),
        )
        .route("/api/observability/stream", axum::routing::get(stream))
        .route(
            "/api/observability/cooldown-pool",
            axum::routing::get(cooldown_pool).post(remove_cooldown),
        )
        .route(
            "/api/observability/cooldown-pool/add",
            axum::routing::post(add_cooldown),
        )
        .route(
            "/api/observability/cooldown-pool/probe",
            axum::routing::post(probe_cooldown),
        )
}

mod dto;
mod query_parse;
mod row_projection;

pub(crate) use self::dto::*;
pub(crate) use self::query_parse::query_params;
use self::query_parse::*;
use self::row_projection::*;
use super::timeseries::{system_epoch_ms, usage_is_countable};

async fn records(
    axum::extract::State(state): axum::extract::State<AppState>,
    raw_query: RawQuery,
) -> Response {
    let params: std::collections::HashMap<String, String> = raw_query
        .0
        .map(|query| parse_query_params(&query))
        .unwrap_or_default();
    let timezone_offset_minutes = params
        .get("timezone_offset_minutes")
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(0);
    let now_ms = match system_epoch_ms() {
        Ok(now_ms) => now_ms,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error })),
            )
                .into_response()
        }
    };
    let query = match RecordQuery::from_params(&params, timezone_offset_minutes, now_ms) {
        Ok(query) => query,
        Err(error) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))).into_response()
        }
    };
    // The cache lock spans metadata reads, decoding and the fold, so the read
    // runs on the blocking pool instead of stalling a runtime worker.
    let projection_state = state.clone();
    // Calendar bounds and detail view are still owned by query.usage. Only
    // the extra facts read and provider aggregation depend on this opt-out.
    let usage = query.usage.as_ref().filter(|_| !query.skip_provider_usage);
    let source_filters = query.provider_usage_source_filters();
    let needs_facts = usage.is_some() && !source_filters.uses_retained_scope();
    let facts_state = state.clone();
    let selected_ports = source_filters.selected_ports().cloned();
    let projection_task =
        tokio::task::spawn_blocking(move || read_v3_obs_projection(&projection_state));
    let facts_task = needs_facts.then(|| {
        tokio::task::spawn_blocking(move || {
            read_provider_usage_facts(&facts_state, selected_ports.as_ref())
        })
    });
    let projection = match projection_task.await {
        Ok(Ok(projection)) => projection,
        Ok(Err((status, body))) => return (status, Json(body)).into_response(),
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": format!("observability records read task failed: {error}")
                })),
            )
                .into_response()
        }
    };
    let facts = match facts_task {
        Some(task) => match task.await {
            Ok(Ok(facts)) => facts,
            Ok(Err((status, body))) => return (status, Json(body)).into_response(),
            Err(error) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": format!("provider usage facts read task failed: {error}")
                    })),
                )
                    .into_response()
            }
        },
        None => routecodex_v3_debug::V3ProviderUsageRead::default(),
    };
    // The matched rows are materialised as an owned, contiguous Vec: the stats,
    // facet and by-port passes below all walk it after the page sort, and
    // iterating owned rows there is measurably cheaper than chasing sorted
    // references back into the shared projection.
    let mut filtered: Vec<QueryRow> = projection
        .rows
        .iter()
        .filter(|row| query.matches(row))
        .cloned()
        .collect();
    let matching_detail_from_ms = if usage.is_some() {
        projection
            .rows
            .iter()
            .filter(|row| query.matches_dimensions(row))
            .map(|row| row.started_epoch_ms)
            .min()
    } else {
        None
    };
    let usage_rows = usage.map(|_| filtered.clone()).unwrap_or_default();
    let timeseries_rows: Vec<super::timeseries::TimeseriesRow<'_>> = filtered
        .iter()
        .map(|row| super::timeseries::TimeseriesRow {
            started_epoch_ms: row.started_epoch_ms,
            usage: row.usage.as_ref(),
            result: row.result.as_deref(),
        })
        .collect();
    let (timeseries_from_ms, timeseries_to_ms) = query.resolved_time_bounds();
    let timeseries_to_ms = if query.usage.is_none() {
        // Legacy `time_to_ms` is inclusive; the usage calendar contract is
        // half-open. Adapt only the legacy value for the existing projection.
        timeseries_to_ms.map(|to| to.saturating_add(1))
    } else {
        timeseries_to_ms
    };
    let timeseries = match super::timeseries::build_timeseries(
        &timeseries_rows,
        &query.range,
        query.timezone_offset_minutes,
        (timeseries_from_ms, timeseries_to_ms),
    ) {
        Ok(timeseries) => timeseries,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error })),
            )
                .into_response()
        }
    };
    filtered.sort_by_cached_key(|row| {
        let key = query.sort_key(row);
        std::cmp::Reverse(key)
    });
    let details: Vec<QueryRow> = match query
        .usage
        .as_ref()
        .map(|usage| usage.view)
        .unwrap_or(UsageView::All)
    {
        UsageView::Requests => filtered
            .iter()
            .filter(|row| row.result.as_deref() != Some("failed-attempt"))
            .cloned()
            .collect::<Vec<_>>(),
        UsageView::Attempts => filtered
            .iter()
            .filter(|row| row.result.as_deref() == Some("failed-attempt"))
            .cloned()
            .collect::<Vec<_>>(),
        UsageView::All => filtered.clone(),
    };
    let total = details.len() as u64;
    let offset = ((query.page - 1) * query.page_size) as usize;
    let end = (offset + query.page_size as usize).min(details.len());
    let mut page_rows: Vec<QueryRow> = if offset < details.len() {
        details[offset..end].to_vec()
    } else {
        Vec::new()
    };
    // Same read-time resolution as the detail endpoint: the listener records
    // `raw_artifact_ref` before the asynchronous sample writer has created the
    // directory, so a listed row re-checks the filesystem instead of reporting
    // a permanent null for a request that really did capture artifacts.
    for row in page_rows.iter_mut() {
        if row.raw_artifact_ref.is_none() {
            row.raw_artifact_ref = resolve_v3_obs_row_artifact_ref(row);
        }
    }
    for row in page_rows.iter_mut() {
        let mut normalized = normalize_retained_usage(row.usage.as_ref().unwrap_or(&Value::Null));
        normalized["cache_hit_rate_percent"] = json!(null);
        row.usage_normalized = row.usage.as_ref().map(|_| normalized);
    }
    let mut stats = json!({
        "count":0u64,
        "success_count":0u64,
        "error_count":0u64,
        "cancelled_count":0u64,
        "active_count":0u64,
        "switch_count":0u64,
        "input_tokens":0u64,
        "output_tokens":0u64,
        "cached_tokens":0u64,
        "cache_read_input_tokens":0u64,
        "cache_creation_input_tokens":0u64,
        "total_tokens":0u64,
        "cache_hit_rate_percent":0f64,
        "avg_duration_ms":0f64,
        "provider_failure_count":0u64,
        "by_provider": {}
    });
    let mut facets: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    // `error_status_origins` splits each `error_status_codes` bucket by origin and
    // `error_origins` is its rollup over error rows; both are seeded so a fixture
    // with no failure row still reports explicit zero counts.
    let mut status_origins: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    facets.insert(
        "error_origins".to_string(),
        ["upstream", "local", "unknown"]
            .into_iter()
            .map(|origin| (origin.to_string(), 0u64))
            .collect(),
    );
    // `view` scopes the paginated detail list only. Stats and facets keep their
    // legacy meaning over every row matched by the request filters, including
    // provider-attempt failures that are not request-view detail rows.
    let count = filtered.len() as f64;
    let mut input = 0;
    let mut output = 0;
    let mut cached = 0;
    let mut stats_cache_read = 0;
    let mut stats_cache_creation = 0;
    let mut durations = 0u64;
    let mut with_duration = 0u64;
    let mut total_token_count = 0;
    let mut hit_against_effective = 0u64;
    let mut effective_input_total = 0u64;
    let mut attempt_keys = HashSet::new();
    for row in &filtered {
        if row.result.as_deref() == Some("failed-attempt") {
            attempt_keys.insert(row.request_key.clone());
        }
    }
    for row in &filtered {
        // Only successful terminal responses contribute usage, cache, and duration.
        // Failed, cancelled, and still-running rows remain visible in counts/facets.
        let is_success = usage_is_countable(row.result.as_deref());
        if is_success {
            let row_input = row_input_value(row);
            let row_output = row_output_value(row);
            let row_cached = row_cached_value(row).unwrap_or(0);
            input += row_input;
            output += row_output;
            cached += row_cached;
            stats_cache_read += row_cache_read_value(row).unwrap_or(0);
            stats_cache_creation += row_cache_creation_value(row).unwrap_or(0);
            total_token_count += row_total_value(row);
            let cache = split_v3_canonical_usage_cache(
                Some(row_input_value(row)),
                row_cached_value(row),
                row_cache_read_value(row),
                row_cache_creation_value(row),
            );
            hit_against_effective += cache
                .cached_tokens
                .unwrap_or(0)
                .min(cache.effective_input_tokens);
            effective_input_total += cache.effective_input_tokens;
            if let Some(duration) = row.duration_ms {
                durations += duration;
                with_duration += 1;
            }
        }
        if row.result.as_deref() == Some("failed-attempt") {
            facet_add_status_code_label(&mut facets, "error_status_codes", row_status_code(row));
            facet_add_status_origin(
                &mut status_origins,
                row_status_code(row),
                row_error_origin(row),
            );
            facet_add(&mut facets, "error_origins", Some(row_error_origin(row)));
        }
        if is_observability_error_result(row.result.as_deref()) {
            let category = row
                .meta
                .get("error_category")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            facet_add(&mut facets, "error_categories", Some(category));
        }
        match row.result.as_deref() {
            Some("success") => {
                stats["success_count"] = json!(stats["success_count"].as_u64().unwrap_or(0) + 1);
            }
            Some("error") => {
                stats["error_count"] = json!(stats["error_count"].as_u64().unwrap_or(0) + 1);
                if !attempt_keys.contains(&row.request_key) && row.failed_attempts > 0 {
                    stats["provider_failure_count"] =
                        json!(stats["provider_failure_count"].as_u64().unwrap_or(0) + 1);
                }
            }
            Some("cancelled") => {
                stats["cancelled_count"] =
                    json!(stats["cancelled_count"].as_u64().unwrap_or(0) + 1);
            }
            Some("failed-attempt") => {
                stats["error_count"] = json!(stats["error_count"].as_u64().unwrap_or(0) + 1);
                stats["provider_failure_count"] =
                    json!(stats["provider_failure_count"].as_u64().unwrap_or(0) + 1);
            }
            _ => {
                stats["active_count"] = json!(stats["active_count"].as_u64().unwrap_or(0) + 1);
            }
        }
        stats["switch_count"] = json!(stats["switch_count"].as_u64().unwrap_or(0) + row.switches);
        facet_add(&mut facets, "ports", Some(&row.scope.port.to_string()));
        facet_add(
            &mut facets,
            "providers",
            row.meta.get("provider").and_then(Value::as_str),
        );
        facet_add(
            &mut facets,
            "provider_ids",
            row.meta.get("provider_id").and_then(Value::as_str),
        );
        facet_add(
            &mut facets,
            "models",
            row.meta.get("model").and_then(Value::as_str),
        );
        facet_add(
            &mut facets,
            "endpoints",
            row.meta.get("endpoint").and_then(Value::as_str),
        );
        facet_add(
            &mut facets,
            "routes",
            row.meta.get("route").and_then(Value::as_str),
        );
        facet_add(&mut facets, "sessions", row.scope.session.as_deref());
        facet_add(
            &mut facets,
            "response_types",
            row.meta.get("response_status").and_then(Value::as_str),
        );
        // Entry protocol facet: the UI protocol filter must be populated from the
        // same field the `entry_protocol` query parameter filters on.
        facet_add(
            &mut facets,
            "entry_protocols",
            row.meta.get("entry_protocol").and_then(Value::as_str),
        );
        if row.result.as_deref() == Some("error") {
            facet_add_status_code_label(&mut facets, "error_status_codes", row_status_code(row));
            facet_add_status_origin(
                &mut status_origins,
                row_status_code(row),
                row_error_origin(row),
            );
            facet_add(&mut facets, "error_origins", Some(row_error_origin(row)));
        } else if row.result.as_deref() == Some("cancelled") {
            facet_add_status_code_label(&mut facets, "error_status_codes", "499".to_string());
            // Mirrors the pre-existing 499 bucket so `error_status_origins` stays a
            // strict refinement of `error_status_codes`. A cancellation carries no
            // category, so it lands in `unknown` — but it is NOT counted in
            // `error_origins`, which must not report a cancellation as an error.
            facet_add_status_origin(
                &mut status_origins,
                "499".to_string(),
                row_error_origin(row),
            );
        }
    }
    stats["count"] = json!(count as u64);
    let mut by_port: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for row in &filtered {
        let port = row.scope.port.to_string();
        let item = by_port.entry(port).or_insert_with(|| {
            json!({
                "total": 0u64,
                "active": 0u64,
                "success": 0u64,
                "error": 0u64,
                "provider_failures": 0u64,
                "cancelled": 0u64
            })
        });
        item["total"] = json!(item["total"].as_u64().unwrap_or(0) + 1);
        match row.result.as_deref() {
            Some("success") => {
                item["success"] = json!(item["success"].as_u64().unwrap_or(0) + 1);
            }
            Some("error") => {
                item["error"] = json!(item["error"].as_u64().unwrap_or(0) + 1);
            }
            Some("cancelled") => {
                item["cancelled"] = json!(item["cancelled"].as_u64().unwrap_or(0) + 1);
            }
            Some("failed-attempt") => {
                item["error"] = json!(item["error"].as_u64().unwrap_or(0) + 1);
                item["provider_failures"] =
                    json!(item["provider_failures"].as_u64().unwrap_or(0) + 1);
            }
            _ => {
                item["active"] = json!(item["active"].as_u64().unwrap_or(0) + 1);
            }
        }
    }
    stats["by_port"] = json!(by_port);
    let mut by_provider: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for row in &filtered {
        let is_success = usage_is_countable(row.result.as_deref());
        let provider_key = row
            .meta
            .get("provider_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| {
                row.meta
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "unknown".to_string());
        let item = by_provider.entry(provider_key).or_insert_with(|| {
            json!({
                "total": 0u64,
                "active": 0u64,
                "success": 0u64,
                "error": 0u64,
                "provider_failures": 0u64,
                "cancelled": 0u64,
                "input_tokens": 0u64,
                "output_tokens": 0u64,
                "total_tokens": 0u64
            })
        });
        item["total"] = json!(item["total"].as_u64().unwrap_or(0) + 1);
        if is_success {
            item["input_tokens"] =
                json!(item["input_tokens"].as_u64().unwrap_or(0) + row_input_value(row));
            item["output_tokens"] =
                json!(item["output_tokens"].as_u64().unwrap_or(0) + row_output_value(row));
            item["total_tokens"] =
                json!(item["total_tokens"].as_u64().unwrap_or(0) + row_total_value(row));
        }
        match row.result.as_deref() {
            Some("success") => {
                item["success"] = json!(item["success"].as_u64().unwrap_or(0) + 1);
            }
            Some("error") => {
                item["error"] = json!(item["error"].as_u64().unwrap_or(0) + 1);
                if !attempt_keys.contains(&row.request_key) && row.failed_attempts > 0 {
                    item["provider_failures"] =
                        json!(item["provider_failures"].as_u64().unwrap_or(0) + 1);
                }
            }
            Some("cancelled") => {
                item["cancelled"] = json!(item["cancelled"].as_u64().unwrap_or(0) + 1);
            }
            Some("failed-attempt") => {
                item["error"] = json!(item["error"].as_u64().unwrap_or(0) + 1);
                item["provider_failures"] =
                    json!(item["provider_failures"].as_u64().unwrap_or(0) + 1);
            }
            _ => {
                item["active"] = json!(item["active"].as_u64().unwrap_or(0) + 1);
            }
        }
    }
    stats["by_provider"] = json!(by_provider);
    stats["input_tokens"] = json!(input);
    stats["output_tokens"] = json!(output);
    stats["cached_tokens"] = json!(cached);
    stats["cache_read_input_tokens"] = json!(stats_cache_read);
    stats["cache_creation_input_tokens"] = json!(stats_cache_creation);
    stats["total_tokens"] = json!(total_token_count);
    if effective_input_total > 0 {
        stats["cache_hit_rate_percent"] =
            json!((hit_against_effective as f64 / effective_input_total as f64) * 100f64);
    }
    if with_duration > 0 {
        stats["avg_duration_ms"] = json!(durations as f64 / with_duration as f64);
    }
    let mut facets: BTreeMap<String, serde_json::Value> = facets
        .into_iter()
        .map(|(name, counts)| (name, json!(counts)))
        .collect();
    facets.insert("error_status_origins".to_string(), json!(status_origins));
    let provider_usage = match usage {
        Some(usage) => {
            match build_provider_usage(
                usage,
                &source_filters,
                &facts,
                &usage_rows,
                matching_detail_from_ms,
                now_ms,
            ) {
                Ok(value) => Some(value),
                Err(error) => {
                    return (StatusCode::BAD_REQUEST, Json(json!({ "error": error })))
                        .into_response()
                }
            }
        }
        None => None,
    };
    Json(RecordsResponse {
        records: page_rows.to_vec(),
        total,
        page: query.page,
        page_size: query.page_size,
        listener_ports: projection.listener_ports,
        stats,
        facets,
        timeseries,
        provider_usage,
    })
    .into_response()
}

/// Per-request detail: the current row, every provider attempt row, the typed
/// Error01..Error06 chain, the typed health action, and the debug artifact list.
async fn record_detail(
    State(state): State<AppState>,
    AxumPath(request_key): AxumPath<String>,
) -> Response {
    let detail_state = state.clone();
    let detail_key = request_key.clone();
    let mut matching: Vec<SourceRow> = match tokio::task::spawn_blocking(move || {
        read_v3_obs_rows_for_request_key(&detail_state, &detail_key)
    })
    .await
    {
        Ok(Ok(rows)) => rows,
        Ok(Err((status, body))) => return (status, Json(body)).into_response(),
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": format!("observability record detail read task failed: {error}")
                })),
            )
                .into_response()
        }
    };
    if matching.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "request_not_found" })),
        )
            .into_response();
    }
    matching.sort_by_key(|row| row.updated_epoch_ms);
    let port = matching[0].scope.port;
    let request_id = matching
        .iter()
        .rev()
        .find_map(|row| row.meta.get("request_id").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    let attempts: Vec<QueryRow> = matching
        .iter()
        .filter(|row| is_provider_attempt_failure(row))
        .map(to_attempt_query_row)
        .collect();
    let mut row = matching
        .iter()
        .rev()
        .find(|row| !is_provider_attempt_failure(row))
        .map(to_query_row)
        .unwrap_or_else(|| {
            to_attempt_query_row(matching.last().expect("matching rows are non-empty"))
        });
    let observed_error = row
        .meta
        .get("observed_error")
        .filter(|value| !value.is_null())
        .cloned();
    let error_chain = build_v3_obs_error_chain(observed_error.as_ref());
    let health_action = observed_error
        .as_ref()
        .and_then(|value| value.get("health_action"))
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(Value::Null);
    let observed_error_source = observed_error
        .as_ref()
        .and_then(|value| value.get("source"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let sample_dir = if request_id.is_empty() {
        None
    } else {
        match resolve_v3_obs_sample_dir(port, &request_id) {
            Ok(dir) => dir,
            Err(error) => {
                return (StatusCode::BAD_GATEWAY, Json(json!({ "error": error }))).into_response()
            }
        }
    };
    let artifacts = match sample_dir.as_deref() {
        Some(dir) => list_v3_obs_artifacts(dir),
        None => Vec::new(),
    };
    // The listener writes `raw_artifact_ref` when it records the row, but the
    // debug sample writer persists asynchronously, so that write can lose the
    // race with the files on disk. The filesystem is the truth here: resolve at
    // read time, and keep `None` when no directory exists rather than
    // fabricating a path.
    if row.raw_artifact_ref.is_none() {
        row.raw_artifact_ref = sample_dir.as_ref().map(|dir| dir.display().to_string());
    }
    Json(json!({
        "row": row,
        "attempts": attempts,
        "error_chain": error_chain,
        "health_action": health_action,
        "artifacts": artifacts,
        "observed_error_source": observed_error_source,
    }))
    .into_response()
}

#[cfg(test)]
#[path = "observability_tests.rs"]
mod tests;
