use super::artifacts::resolve_v3_obs_sample_dir;
use super::dto::{QueryRow, SourceRow};
use routecodex_v3_config::table_fsm::select;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const V3_OBS_ERROR_CHAIN_NODES: [&str; 6] = [
    "V3Error01SourceRaised",
    "V3Error02Classified",
    "V3Error03TargetLocalAction",
    "V3Error04TargetExhaustionDecision",
    "V3Error05ExecutionDecision",
    "V3Error06ClientProjected",
];

pub(crate) fn facet_add(
    facets: &mut BTreeMap<String, BTreeMap<String, u64>>,
    name: &str,
    value: Option<&str>,
) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        *facets
            .entry(name.to_string())
            .or_default()
            .entry(value.to_string())
            .or_default() += 1;
    }
}

pub(crate) fn status_code_label(value: Option<&Value>) -> String {
    value
        .and_then(|value| {
            value
                .as_u64()
                .and_then(|number| u16::try_from(number).ok())
                .map(|number| number.to_string())
                .or_else(|| {
                    value
                        .as_str()?
                        .parse::<u16>()
                        .ok()
                        .map(|number| number.to_string())
                })
        })
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn projected_error06_status_code(row: &QueryRow) -> Option<String> {
    row.meta
        .get("observed_error")?
        .get("chain")?
        .as_array()?
        .iter()
        .find(|node| {
            node.get("node").and_then(Value::as_str) == Some("V3Error06ClientProjected")
                && node.get("state").and_then(Value::as_str) == Some("projected")
        })?
        .get("code")
        .and_then(|code| {
            code.as_str()
                .and_then(|code| code.parse::<u16>().ok())
                .or_else(|| code.as_u64().and_then(|code| u16::try_from(code).ok()))
        })
        .filter(|code| (400..=599).contains(code))
        .map(|code| code.to_string())
}

// @table:decisions object=ErrorCategoryStatusCode module=observability
const ERROR_CATEGORY_STATUS_TABLE: &[(&str, &str)] = &[
    ("malformed_json", "400"),
    ("content_type_required", "400"),
    ("content_type_unsupported", "400"),
    ("provider_transport_error", "network"),
    ("provider_runtime_error", "network"),
    ("provider_response_header_timeout", "network"),
    ("provider_websocket_protocol_error", "network"),
    ("provider_websocket_event_error", "network"),
    ("internal_request_lane", "598"),
    ("v3_debug_failure", "598"),
    ("debug_sink", "598"),
    ("internal_response_lane", "599"),
    ("provider_response_sse_event_invalid", "599"),
    ("provider_response_body_error", "599"),
    ("provider_stream_handoff_runtime_failed", "599"),
];

pub(crate) fn error_category_status_code(category: Option<&str>) -> Option<String> {
    let category = category?.trim();
    if let Some(code) = category.strip_prefix("provider_http_") {
        if code
            .parse::<u16>()
            .is_ok_and(|code| (400..=599).contains(&code))
        {
            return Some(code.to_string());
        }
    }
    // A provider failure that received no upstream HTTP response has no
    // numeric HTTP status. Render it as a distinct `network` label instead of
    // falling through to the 599 internal-response-lane default.
    // `provider_runtime_error` is the pre-typed-code relay category; it stays
    // listed so rows persisted before the typed category still render.
    select(ERROR_CATEGORY_STATUS_TABLE, |row| row.0 == category)
        .map(|row| row.1.to_string())
}

pub(crate) fn is_provider_attempt_failure(row: &SourceRow) -> bool {
    row.event_type == "request.provider_attempt_failed"
}

pub(crate) fn attempt_status_code(row: &QueryRow) -> Option<String> {
    if row.result.as_deref() != Some("failed-attempt")
        || row.event_type != "request.provider_attempt_failed"
    {
        return None;
    }
    // Use the same projection as the `error_status_codes` facet so filtering by
    // that label matches the facet, including the `network` label for a
    // response-less provider failure.
    Some(row_status_code(row))
}

/// Projects the raw lifecycle stream into the WebUI query surface.
///
/// The latest row per request remains the terminal request row. Every
/// `provider_attempt_failed` row is additionally kept as a separate
/// `failed-attempt` query row with its original status/category/detail, so a
/// retry that eventually succeeds does not hide the non-normal attempt.
pub(crate) fn project_query_rows<'a>(
    rows: impl IntoIterator<Item = &'a SourceRow>,
) -> Vec<QueryRow> {
    let mut latest: BTreeMap<(u16, &str), &'a SourceRow> = BTreeMap::new();
    let mut attempt_rows: Vec<&'a SourceRow> = Vec::new();
    for row in rows {
        if is_provider_attempt_failure(row) {
            attempt_rows.push(row);
        } else {
            latest.insert((row.scope.port, row.request_key.as_str()), row);
        }
    }

    let mut query_rows = Vec::with_capacity(latest.len() + attempt_rows.len());
    for row in latest.into_values() {
        query_rows.push(to_query_row(row));
    }
    query_rows.extend(attempt_rows.into_iter().map(to_attempt_query_row));
    for row in query_rows.iter_mut() {
        row.error_origin = row_error_origin_opt(row).map(str::to_string);
    }
    query_rows
}

/// Projects a stored row into its query shape.
///
/// `QueryRow` is `SourceRow` without `tokens_output` plus `error_origin`, so the
/// projection is a direct field mapping. It previously round-tripped the row
/// through `serde_json::to_value` + `from_value`, which serialized and reparsed
/// every row of the whole history on every projection rebuild.
pub(crate) fn to_query_row(row: &SourceRow) -> QueryRow {
    QueryRow {
        request_key: row.request_key.clone(),
        event_type: row.event_type.clone(),
        started_epoch_ms: row.started_epoch_ms,
        updated_epoch_ms: row.updated_epoch_ms,
        finished_epoch_ms: row.finished_epoch_ms,
        duration_ms: row.duration_ms,
        meta: row.meta.clone(),
        scope: row.scope.clone(),
        result: row.result.clone(),
        error_origin: None,
        attempts: row.attempts,
        failed_attempts: row.failed_attempts,
        switches: row.switches,
        usage: row.usage.clone(),
        usage_normalized: None,
        timing_internal_ms: row.timing_internal_ms,
        timing_external_ms: row.timing_external_ms,
        servertool: row.servertool,
        raw_artifact_ref: row.raw_artifact_ref.clone(),
    }
}

pub(crate) fn to_attempt_query_row(row: &SourceRow) -> QueryRow {
    QueryRow {
        request_key: row.request_key.clone(),
        event_type: row.event_type.clone(),
        started_epoch_ms: row.started_epoch_ms,
        updated_epoch_ms: row.updated_epoch_ms,
        finished_epoch_ms: row.finished_epoch_ms,
        duration_ms: row.duration_ms,
        meta: row.meta.clone(),
        scope: row.scope.clone(),
        result: Some("failed-attempt".to_string()),
        error_origin: None,
        attempts: row.attempts,
        failed_attempts: row.failed_attempts,
        switches: row.switches,
        usage: row.usage.clone(),
        usage_normalized: None,
        timing_internal_ms: row.timing_internal_ms,
        timing_external_ms: row.timing_external_ms,
        servertool: row.servertool,
        raw_artifact_ref: row.raw_artifact_ref.clone(),
    }
}

/// Classifies a failure row from the typed `error_category`, never from the
/// status: `provider_status` is the *projected client* status, so a network
/// failure also shows up as `502` there, while `error_category` is the only field
/// that separates "the provider rejected us" from "we failed to get an answer".
///
/// The rule is deliberately **positive for `upstream` and open for `local`**: the
/// category set is open-ended, so a closed allowlist of local categories would
/// silently misclassify every category added later. `provider_http_<code>` with a
/// non-numeric `<code>` is therefore `local`, not `upstream`.
pub(crate) fn row_error_origin(row: &QueryRow) -> &'static str {
    let Some(category) = row.meta.get("error_category").and_then(Value::as_str) else {
        return "unknown";
    };
    let category = category.trim();
    if category.is_empty() {
        return "unknown";
    }
    match category.strip_prefix("provider_http_") {
        Some(code) if code.parse::<u16>().is_ok() => "upstream",
        _ => "local",
    }
}

/// Origin-bearing rows are exactly the rows that carry an error result. A
/// success, active, or cancelled row has no origin: its serialized
/// `error_origin` is `null` and no `error_origin` filter selects it.
pub(crate) fn row_error_origin_opt(row: &QueryRow) -> Option<&'static str> {
    match row.result.as_deref() {
        Some("error") | Some("failed-attempt") => Some(row_error_origin(row)),
        _ => None,
    }
}

pub(crate) fn row_status_code(row: &QueryRow) -> String {
    let is_error = matches!(
        row.result.as_deref(),
        Some("error") | Some("failed-attempt")
    );
    if is_error {
        if let Some(code) = projected_error06_status_code(row) {
            return code;
        }
    }
    let category_status =
        error_category_status_code(row.meta.get("error_category").and_then(Value::as_str));
    if is_error {
        if let Some(code) = category_status
            .as_deref()
            .filter(|code| code.chars().all(|character| character.is_ascii_digit()))
        {
            return code.to_string();
        }
    }
    let provider_status = status_code_label(row.meta.get("provider_status"));
    if !is_error {
        if provider_status != "unknown" {
            return provider_status;
        }
        return error_category_status_code(row.meta.get("error_category").and_then(Value::as_str))
            .unwrap_or_else(|| "599".to_string());
    }
    if provider_status
        .parse::<u16>()
        .is_ok_and(|code| (400..=599).contains(&code))
    {
        return provider_status;
    }
    if category_status.as_deref() == Some("network") {
        return "network".to_string();
    }
    "unknown".to_string()
}

pub(crate) fn facet_add_status_code_label(
    facets: &mut BTreeMap<String, BTreeMap<String, u64>>,
    name: &str,
    label: String,
) {
    *facets
        .entry(name.to_string())
        .or_default()
        .entry(label)
        .or_default() += 1;
}

/// Splits one `error_status_codes` bucket by origin; fed from the same places, so
/// the three origin counts sum to `error_status_codes[s]` for every status `s`.
pub(crate) fn facet_add_status_origin(
    status_origins: &mut BTreeMap<String, BTreeMap<String, u64>>,
    label: String,
    origin: &'static str,
) {
    *status_origins
        .entry(label)
        .or_default()
        .entry(origin.to_string())
        .or_default() += 1;
}

pub(crate) fn usage_value(row: &QueryRow, key: &str) -> u64 {
    row.usage
        .as_ref()
        .and_then(|value| value.get(key))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

pub(crate) fn usage_value_opt(row: &QueryRow, key: &str) -> Option<u64> {
    row.usage
        .as_ref()
        .and_then(|value| value.get(key))
        .and_then(Value::as_u64)
}

pub(crate) fn row_input_value(row: &QueryRow) -> u64 {
    usage_value(row, "input_tokens")
}

pub(crate) fn row_output_value(row: &QueryRow) -> u64 {
    usage_value(row, "output_tokens")
}

pub(crate) fn row_cached_value(row: &QueryRow) -> Option<u64> {
    usage_value_opt(row, "cached_tokens")
}

pub(crate) fn row_cache_read_value(row: &QueryRow) -> Option<u64> {
    usage_value_opt(row, "cache_read_input_tokens")
}

pub(crate) fn row_cache_creation_value(row: &QueryRow) -> Option<u64> {
    usage_value_opt(row, "cache_creation_input_tokens")
}

pub(crate) fn row_total_value(row: &QueryRow) -> u64 {
    usage_value(row, "total_tokens")
}

pub(crate) fn build_v3_obs_error_chain(observed_error: Option<&Value>) -> Vec<Value> {
    let stored = observed_error
        .and_then(|value| value.get("chain"))
        .and_then(Value::as_array);
    V3_OBS_ERROR_CHAIN_NODES
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let entry = stored.and_then(|chain| {
                chain
                    .iter()
                    .find(|entry| entry.get("node").and_then(Value::as_str) == Some(*node))
            });
            let state = match entry {
                Some(_) if index == 0 => "raised",
                Some(_) => "observed",
                None => "not_reached",
            };
            let code = entry
                .and_then(|entry| entry.get("code"))
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or(Value::Null);
            json!({ "node": node, "state": state, "code": code })
        })
        .collect()
}

/// Read-time artifact reference for one listed row.
///
/// `raw_artifact_ref` is recorded by the listener, but the debug sample writer
/// persists asynchronously, so that value can be `None` for a request whose
/// artifacts exist a moment later. Re-resolving against the filesystem keeps the
/// list consistent with the detail endpoint. A missing directory stays `None`;
/// no path is invented. A resolution failure (no `HOME`, unreadable root) is
/// reported as "no artifact reference", never as an error, because the list is
/// a catalog view and one unavailable samples root must not fail it.
pub(crate) fn resolve_v3_obs_row_artifact_ref(row: &QueryRow) -> Option<String> {
    let request_id = row.meta.get("request_id").and_then(Value::as_str)?;
    if request_id.trim().is_empty() {
        return None;
    }
    resolve_v3_obs_sample_dir(row.scope.port, request_id)
        .ok()
        .flatten()
        .map(|dir| dir.display().to_string())
}
