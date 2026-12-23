use super::super::timeseries::local_day_start;
use super::dto::{QueryRow, RecordQuery};
use super::provider_usage::{CalendarPeriod, ProviderUsageQuery, ProviderUsageSourceFilters};
use super::row_projection::{attempt_status_code, row_error_origin_opt, row_status_code};
use axum::extract::RawQuery;
use routecodex_v3_config::table_fsm::select;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordQueryParamKind {
    Page,
    PageSize,
    Range,
    SortBy,
    SortOrder,
    TimeFromMs,
    TimeToMs,
    Port,
    Provider,
    ProviderId,
    Ports,
    ProviderIds,
    IncludeProviderUsage,
    Model,
    Endpoint,
    Route,
    EntryProtocol,
    ExecutionMode,
    Transport,
    Status,
    ResponseType,
    ErrorCategory,
    ErrorStatusCode,
    ErrorOrigin,
    Session,
    Search,
    TimezoneOffsetMinutes,
    From,
    To,
}

// @table:decisions object=RecordQueryParameter module=observability
// @table:decisions object=QueryPresetRanges module=admin-observability-query
const QUERY_PRESET_RANGES: &[(&str, bool)] = &[("today", true), ("week", true), ("month", true)];
// @table:decisions object=QueryAcceptedRanges module=admin-observability-query
const QUERY_ACCEPTED_RANGES: &[(&str, bool)] = &[
    ("today", true),
    ("week", true),
    ("month", true),
    ("all", true),
];
// @table:decisions object=QueryErrorStatusCodeNames module=admin-observability-query
const QUERY_ERROR_STATUS_CODE_NAMES: &[(&str, bool)] = &[("unknown", true), ("network", true)];
// @table:decisions object=QueryErrorOrigins module=admin-observability-query
const QUERY_ERROR_ORIGINS: &[(&str, bool)] =
    &[("upstream", true), ("local", true), ("unknown", true)];

fn query_parse_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    select(table, |&(row, _)| row == value).is_some()
}

const RECORD_QUERY_PARAMETER_TABLE: &[(&str, RecordQueryParamKind)] = &[
    ("page", RecordQueryParamKind::Page),
    ("page_size", RecordQueryParamKind::PageSize),
    ("range", RecordQueryParamKind::Range),
    ("sort_by", RecordQueryParamKind::SortBy),
    ("sort_order", RecordQueryParamKind::SortOrder),
    ("time_from_ms", RecordQueryParamKind::TimeFromMs),
    ("time_to_ms", RecordQueryParamKind::TimeToMs),
    ("port", RecordQueryParamKind::Port),
    ("provider", RecordQueryParamKind::Provider),
    ("provider_id", RecordQueryParamKind::ProviderId),
    ("ports", RecordQueryParamKind::Ports),
    ("provider_ids", RecordQueryParamKind::ProviderIds),
    (
        "include_provider_usage",
        RecordQueryParamKind::IncludeProviderUsage,
    ),
    ("model", RecordQueryParamKind::Model),
    ("endpoint", RecordQueryParamKind::Endpoint),
    ("route", RecordQueryParamKind::Route),
    ("entry_protocol", RecordQueryParamKind::EntryProtocol),
    ("execution_mode", RecordQueryParamKind::ExecutionMode),
    ("transport", RecordQueryParamKind::Transport),
    ("status", RecordQueryParamKind::Status),
    ("response_type", RecordQueryParamKind::ResponseType),
    ("error_category", RecordQueryParamKind::ErrorCategory),
    ("error_status_code", RecordQueryParamKind::ErrorStatusCode),
    ("error_origin", RecordQueryParamKind::ErrorOrigin),
    ("session", RecordQueryParamKind::Session),
    ("search", RecordQueryParamKind::Search),
    (
        "timezone_offset_minutes",
        RecordQueryParamKind::TimezoneOffsetMinutes,
    ),
    ("from", RecordQueryParamKind::From),
    ("to", RecordQueryParamKind::To),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordQuerySortKind {
    Result,
    ScopePort,
    MetaEntryProtocol,
    MetaEndpoint,
    MetaRouteReason,
    MetaProvider,
    MetaFinishReason,
    UpdatedEpochMs,
    FinishedEpochMs,
    DurationMs,
    TimingInternalMs,
    Attempts,
    FailedAttempts,
    Switches,
    UsageInputTokens,
    UsageOutputTokens,
    UsageTotalTokens,
    UsageCachedTokens,
}

// @table:decisions object=RecordQuerySortKey module=observability
const RECORD_QUERY_SORT_KEY_TABLE: &[(&str, RecordQuerySortKind)] = &[
    ("result", RecordQuerySortKind::Result),
    ("scope.port", RecordQuerySortKind::ScopePort),
    (
        "meta.entry_protocol",
        RecordQuerySortKind::MetaEntryProtocol,
    ),
    ("meta.endpoint", RecordQuerySortKind::MetaEndpoint),
    ("meta.route_reason", RecordQuerySortKind::MetaRouteReason),
    ("meta.provider", RecordQuerySortKind::MetaProvider),
    ("meta.finish_reason", RecordQuerySortKind::MetaFinishReason),
    ("updated_epoch_ms", RecordQuerySortKind::UpdatedEpochMs),
    ("finished_epoch_ms", RecordQuerySortKind::FinishedEpochMs),
    ("duration_ms", RecordQuerySortKind::DurationMs),
    ("timing_internal_ms", RecordQuerySortKind::TimingInternalMs),
    ("attempts", RecordQuerySortKind::Attempts),
    ("failed_attempts", RecordQuerySortKind::FailedAttempts),
    ("switches", RecordQuerySortKind::Switches),
    ("usage_input_tokens", RecordQuerySortKind::UsageInputTokens),
    (
        "usage_output_tokens",
        RecordQuerySortKind::UsageOutputTokens,
    ),
    ("usage_total_tokens", RecordQuerySortKind::UsageTotalTokens),
    (
        "usage_cached_tokens",
        RecordQuerySortKind::UsageCachedTokens,
    ),
];

impl RecordQuery {
    pub(crate) fn from_params(
        params: &std::collections::HashMap<String, String>,
        timezone_offset_minutes: i32,
        now_ms: u64,
    ) -> Result<Self, String> {
        let mut query = Self {
            page: 1,
            page_size: 50,
            sort_by: "started_epoch_ms".to_string(),
            sort_desc: true,
            timezone_offset_minutes,
            ..Self::default()
        };
        for (key, value) in params {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            if let Some((_, kind)) =
                select(RECORD_QUERY_PARAMETER_TABLE, |row| row.0 == key.as_str())
            {
                apply_record_query_parameter(*kind, &mut query, value)?;
            }
        }
        query.usage = ProviderUsageQuery::from_params(params)?;
        if let Some(usage) = query.usage.as_mut() {
            if usage.calendar_period == CalendarPeriod::Custom {
                usage.from_ms = query.time_from_ms;
                usage.to_ms = query.time_to_ms;
            }
            usage.resolve_range(now_ms)?;
        }
        if query.page == 0 || query.page_size == 0 || query.page_size > 300 {
            return Err("page and page_size must be between 1..300".to_string());
        }
        if query_parse_table_contains(QUERY_PRESET_RANGES, query.range.as_str()) {
            let today_start = local_day_start(now_ms, query.timezone_offset_minutes);
            query.time_from_ms = Some(match query.range.as_str() {
                "today" => today_start,
                "week" => today_start.saturating_sub(6 * 24 * 60 * 60 * 1000),
                "month" => today_start.saturating_sub(29 * 24 * 60 * 60 * 1000),
                _ => unreachable!("range is restricted to today, week, or month"),
            });
        }
        Ok(query)
    }

    pub(crate) fn matches(&self, row: &QueryRow) -> bool {
        self.matches_dimensions(row) && self.matches_time(row)
    }

    pub(crate) fn matches_dimensions(&self, row: &QueryRow) -> bool {
        if (self.port.is_some() || !self.ports.is_empty())
            && self.port.is_none_or(|port| row.scope.port != port)
            && !self.ports.contains(&row.scope.port)
        {
            return false;
        }
        let meta_value = |name: &str| row.meta.get(name).and_then(serde_json::Value::as_str);
        if self
            .provider
            .as_deref()
            .is_some_and(|value| meta_value("provider") != Some(value))
        {
            return false;
        }
        if (self.provider_id.is_some() || !self.provider_ids.is_empty())
            && self
                .provider_id
                .as_deref()
                .is_none_or(|value| meta_value("provider_id") != Some(value))
            && !self
                .provider_ids
                .iter()
                .any(|value| meta_value("provider_id") == Some(value.as_str()))
        {
            return false;
        }
        if self
            .model
            .as_deref()
            .is_some_and(|value| meta_value("model") != Some(value))
        {
            return false;
        }
        if self
            .endpoint
            .as_deref()
            .is_some_and(|value| meta_value("endpoint") != Some(value))
        {
            return false;
        }
        if self
            .route
            .as_deref()
            .is_some_and(|value| meta_value("route") != Some(value))
        {
            return false;
        }
        if self
            .entry_protocol
            .as_deref()
            .is_some_and(|value| meta_value("entry_protocol") != Some(value))
        {
            return false;
        }
        if self
            .execution_mode
            .as_deref()
            .is_some_and(|value| meta_value("execution_mode") != Some(value))
        {
            return false;
        }
        if self
            .transport
            .as_deref()
            .is_some_and(|value| meta_value("transport") != Some(value))
        {
            return false;
        }
        if self
            .response_type
            .as_deref()
            .is_some_and(|value| meta_value("response_status") != Some(value))
        {
            return false;
        }
        if self
            .error_category
            .as_deref()
            .is_some_and(|value| meta_value("error_category") != Some(value))
        {
            return false;
        }
        if self
            .session
            .as_deref()
            .is_some_and(|value| row.scope.session.as_deref() != Some(value))
        {
            return false;
        }
        true
    }

    pub(crate) fn matches_time(&self, row: &QueryRow) -> bool {
        let (from_ms, to_ms) = self.resolved_time_bounds();
        if from_ms.is_some_and(|from| row.started_epoch_ms < from) {
            return false;
        }
        let to_is_exclusive = self.usage.is_some();
        if to_ms.is_some_and(|to| {
            if to_is_exclusive {
                row.started_epoch_ms >= to
            } else {
                row.started_epoch_ms > to
            }
        }) {
            return false;
        }
        if let Some(status) = &self.status {
            if status == "retrying" {
                if row.result.as_deref() != Some("failed-attempt") {
                    return false;
                }
            } else if status == "active" {
                if row.result.is_some() {
                    return false;
                }
            } else if status == "error" {
                if !super::is_observability_error_result(row.result.as_deref()) {
                    return false;
                }
            } else if row.result.as_deref() != Some(status) {
                return false;
            }
        }
        if let Some(status_code) = self.error_status_code.as_deref() {
            let attempt_matches = row.result.as_deref() == Some("failed-attempt")
                && attempt_status_code(row) == Some(status_code.to_string());
            let terminal_matches =
                row.result.as_deref() == Some("error") && row_status_code(row) == status_code;
            if !attempt_matches && !terminal_matches {
                return false;
            }
        }
        // AND-combines with `error_status_code`. Origin is defined only for rows
        // that carry an error result, so this never selects a row whose own
        // `error_origin` is null (success, active, cancelled).
        if self
            .error_origin
            .as_deref()
            .is_some_and(|origin| row_error_origin_opt(row) != Some(origin))
        {
            return false;
        }
        if let Some(search) = self
            .search
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let search = search.to_lowercase();
            let haystacks = [
                Some(row.request_key.clone()),
                row.meta
                    .get("request_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                row.meta
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                row.meta
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                row.meta
                    .get("error_detail")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                row.scope.workdir.clone(),
                row.scope.session.clone(),
            ];
            if !haystacks
                .iter()
                .flatten()
                .any(|value| value.to_lowercase().contains(&search))
            {
                return false;
            }
        }
        true
    }

    pub(crate) fn resolved_time_bounds(&self) -> (Option<u64>, Option<u64>) {
        match self.usage.as_ref() {
            Some(usage) => (usage.resolved_from_ms, usage.resolved_to_ms),
            None => (self.time_from_ms, self.time_to_ms),
        }
    }

    pub(crate) fn provider_usage_source_filters(&self) -> ProviderUsageSourceFilters {
        ProviderUsageSourceFilters::new(
            self.port,
            &self.ports,
            self.provider.as_deref(),
            self.provider_id.as_deref(),
            &self.provider_ids,
            self.status.is_some()
                || self.error_status_code.is_some()
                || self.error_origin.is_some()
                || self.response_type.is_some()
                || self.error_category.is_some()
                || self.model.is_some()
                || self.endpoint.is_some()
                || self.route.is_some()
                || self.entry_protocol.is_some()
                || self.execution_mode.is_some()
                || self.transport.is_some()
                || self.session.is_some()
                || self.search.is_some(),
        )
    }

    pub(crate) fn sort_key(&self, row: &QueryRow) -> (String, u64) {
        let primary = select(RECORD_QUERY_SORT_KEY_TABLE, |entry| {
            entry.0 == self.sort_by.as_str()
        })
        .map_or_else(
            || numeric_text(row.started_epoch_ms),
            |entry| project_record_query_sort_key(entry.1, row),
        );
        (primary, row.updated_epoch_ms)
    }
}

fn apply_record_query_parameter(
    kind: RecordQueryParamKind,
    query: &mut RecordQuery,
    value: &str,
) -> Result<(), String> {
    match kind {
        RecordQueryParamKind::Page => apply_query_page(query, value),
        RecordQueryParamKind::PageSize => apply_query_page_size(query, value),
        RecordQueryParamKind::Range => apply_query_range(query, value),
        RecordQueryParamKind::SortBy => apply_query_sort_by(query, value),
        RecordQueryParamKind::SortOrder => apply_query_sort_order(query, value),
        RecordQueryParamKind::TimeFromMs => apply_query_time_from_ms(query, value),
        RecordQueryParamKind::TimeToMs => apply_query_time_to_ms(query, value),
        RecordQueryParamKind::Port => apply_query_port(query, value),
        RecordQueryParamKind::Provider => apply_query_provider(query, value),
        RecordQueryParamKind::ProviderId => apply_query_provider_id(query, value),
        RecordQueryParamKind::Ports => apply_query_ports(query, value),
        RecordQueryParamKind::ProviderIds => apply_query_provider_ids(query, value),
        RecordQueryParamKind::IncludeProviderUsage => {
            apply_query_include_provider_usage(query, value)
        }
        RecordQueryParamKind::Model => apply_query_model(query, value),
        RecordQueryParamKind::Endpoint => apply_query_endpoint(query, value),
        RecordQueryParamKind::Route => apply_query_route(query, value),
        RecordQueryParamKind::EntryProtocol => apply_query_entry_protocol(query, value),
        RecordQueryParamKind::ExecutionMode => apply_query_execution_mode(query, value),
        RecordQueryParamKind::Transport => apply_query_transport(query, value),
        RecordQueryParamKind::Status => apply_query_status(query, value),
        RecordQueryParamKind::ResponseType => apply_query_response_type(query, value),
        RecordQueryParamKind::ErrorCategory => apply_query_error_category(query, value),
        RecordQueryParamKind::ErrorStatusCode => apply_query_error_status_code(query, value),
        RecordQueryParamKind::ErrorOrigin => apply_query_error_origin(query, value),
        RecordQueryParamKind::Session => apply_query_session(query, value),
        RecordQueryParamKind::Search => apply_query_search(query, value),
        RecordQueryParamKind::TimezoneOffsetMinutes => {
            apply_query_timezone_offset_minutes(query, value)
        }
        RecordQueryParamKind::From => apply_query_from(query, value),
        RecordQueryParamKind::To => apply_query_to(query, value),
    }
}

fn project_record_query_sort_key(kind: RecordQuerySortKind, row: &QueryRow) -> String {
    match kind {
        RecordQuerySortKind::Result => sort_result(row),
        RecordQuerySortKind::ScopePort => sort_scope_port(row),
        RecordQuerySortKind::MetaEntryProtocol => sort_meta_entry_protocol(row),
        RecordQuerySortKind::MetaEndpoint => sort_meta_endpoint(row),
        RecordQuerySortKind::MetaRouteReason => sort_meta_route_reason(row),
        RecordQuerySortKind::MetaProvider => sort_meta_provider(row),
        RecordQuerySortKind::MetaFinishReason => sort_meta_finish_reason(row),
        RecordQuerySortKind::UpdatedEpochMs => sort_updated_epoch_ms(row),
        RecordQuerySortKind::FinishedEpochMs => sort_finished_epoch_ms(row),
        RecordQuerySortKind::DurationMs => sort_duration_ms(row),
        RecordQuerySortKind::TimingInternalMs => sort_timing_internal_ms(row),
        RecordQuerySortKind::Attempts => sort_attempts(row),
        RecordQuerySortKind::FailedAttempts => sort_failed_attempts(row),
        RecordQuerySortKind::Switches => sort_switches(row),
        RecordQuerySortKind::UsageInputTokens => sort_usage_input_tokens(row),
        RecordQuerySortKind::UsageOutputTokens => sort_usage_output_tokens(row),
        RecordQuerySortKind::UsageTotalTokens => sort_usage_total_tokens(row),
        RecordQuerySortKind::UsageCachedTokens => sort_usage_cached_tokens(row),
    }
}

fn numeric_text(value: u64) -> String {
    format!("{value:020}")
}

fn usage_number(row: &QueryRow, field: &str) -> u64 {
    row.usage
        .as_ref()
        .and_then(|usage| usage.get(field))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn meta_text(row: &QueryRow, name: &str) -> String {
    row.meta
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn sort_result(row: &QueryRow) -> String {
    row.result.clone().unwrap_or_default()
}
fn sort_scope_port(row: &QueryRow) -> String {
    numeric_text(row.scope.port as u64)
}
fn sort_meta_entry_protocol(row: &QueryRow) -> String {
    meta_text(row, "entry_protocol")
}
fn sort_meta_endpoint(row: &QueryRow) -> String {
    meta_text(row, "endpoint")
}
fn sort_meta_route_reason(row: &QueryRow) -> String {
    meta_text(row, "route_reason")
}
fn sort_meta_provider(row: &QueryRow) -> String {
    meta_text(row, "provider")
}
fn sort_meta_finish_reason(row: &QueryRow) -> String {
    meta_text(row, "finish_reason")
}
fn sort_updated_epoch_ms(row: &QueryRow) -> String {
    numeric_text(row.updated_epoch_ms)
}
fn sort_finished_epoch_ms(row: &QueryRow) -> String {
    numeric_text(row.finished_epoch_ms.unwrap_or(u64::MAX))
}
fn sort_duration_ms(row: &QueryRow) -> String {
    numeric_text(row.duration_ms.unwrap_or(u64::MAX))
}
fn sort_timing_internal_ms(row: &QueryRow) -> String {
    numeric_text(row.timing_internal_ms.unwrap_or(0))
}
fn sort_attempts(row: &QueryRow) -> String {
    numeric_text(row.attempts)
}
fn sort_failed_attempts(row: &QueryRow) -> String {
    numeric_text(row.failed_attempts)
}
fn sort_switches(row: &QueryRow) -> String {
    numeric_text(row.switches)
}
fn sort_usage_input_tokens(row: &QueryRow) -> String {
    numeric_text(usage_number(row, "input_tokens"))
}
fn sort_usage_output_tokens(row: &QueryRow) -> String {
    numeric_text(usage_number(row, "output_tokens"))
}
fn sort_usage_total_tokens(row: &QueryRow) -> String {
    numeric_text(usage_number(row, "total_tokens"))
}
fn sort_usage_cached_tokens(row: &QueryRow) -> String {
    numeric_text(usage_number(row, "cached_tokens"))
}

fn parse_query_u64(query_value: &str, field: &str) -> Result<u64, String> {
    query_value
        .parse()
        .map_err(|_| format!("invalid {field}: {query_value}"))
}

fn apply_query_page(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.page = parse_query_u64(value, "page")?;
    Ok(())
}
fn apply_query_page_size(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.page_size = parse_query_u64(value, "page_size")?;
    Ok(())
}
fn apply_query_range(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    if !query_parse_table_contains(QUERY_ACCEPTED_RANGES, value) {
        return Err(format!("invalid range: {value}"));
    }
    query.range = value.to_string();
    Ok(())
}
fn apply_query_sort_by(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    let known = select(RECORD_QUERY_SORT_KEY_TABLE, |entry| entry.0 == value).is_some()
        || value == "started_epoch_ms";
    if !known {
        return Err(format!("invalid sort field: {value}"));
    }
    query.sort_by = value.to_string();
    Ok(())
}
fn apply_query_sort_order(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.sort_desc = match value {
        "asc" => false,
        "desc" => true,
        _ => return Err(format!("invalid sort order: {value}")),
    };
    Ok(())
}
fn apply_query_time_from_ms(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.time_from_ms = Some(parse_query_u64(value, "time_from_ms")?);
    Ok(())
}
fn apply_query_time_to_ms(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.time_to_ms = Some(parse_query_u64(value, "time_to_ms")?);
    Ok(())
}
fn apply_query_port(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.port = Some(
        value
            .parse()
            .map_err(|_| format!("invalid port: {value}"))?,
    );
    Ok(())
}
fn apply_query_provider(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.provider = Some(value.to_string());
    Ok(())
}
fn apply_query_provider_id(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.provider_id = Some(value.to_string());
    Ok(())
}
fn apply_query_ports(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.ports =
        serde_json::from_str::<Vec<u16>>(value).map_err(|_| format!("invalid ports: {value}"))?;
    Ok(())
}
fn apply_query_provider_ids(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.provider_ids = parse_json_string_array(value, "provider_ids")?;
    Ok(())
}
fn apply_query_include_provider_usage(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.skip_provider_usage = !value
        .parse::<bool>()
        .map_err(|_| format!("invalid include_provider_usage: {value}"))?;
    Ok(())
}
fn apply_query_model(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.model = Some(value.to_string());
    Ok(())
}
fn apply_query_endpoint(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.endpoint = Some(value.to_string());
    Ok(())
}
fn apply_query_route(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.route = Some(value.to_string());
    Ok(())
}
fn apply_query_entry_protocol(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.entry_protocol = Some(value.to_string());
    Ok(())
}
fn apply_query_execution_mode(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.execution_mode = Some(value.to_string());
    Ok(())
}
fn apply_query_transport(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.transport = Some(value.to_string());
    Ok(())
}
fn apply_query_status(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.status = Some(value.to_string());
    Ok(())
}
fn apply_query_response_type(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.response_type = Some(value.to_string());
    Ok(())
}
fn apply_query_error_category(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.error_category = Some(value.to_string());
    Ok(())
}
fn apply_query_error_status_code(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    if !query_parse_table_contains(QUERY_ERROR_STATUS_CODE_NAMES, value)
        && value.parse::<u16>().is_err()
    {
        return Err(format!("invalid error_status_code: {value}"));
    }
    query.error_status_code = Some(value.to_string());
    Ok(())
}
fn apply_query_error_origin(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    if !query_parse_table_contains(QUERY_ERROR_ORIGINS, value) {
        return Err(format!("invalid error_origin: {value}"));
    }
    query.error_origin = Some(value.to_string());
    Ok(())
}
fn apply_query_session(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.session = Some(value.to_string());
    Ok(())
}
fn apply_query_search(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.search = Some(value.to_string());
    Ok(())
}
fn apply_query_timezone_offset_minutes(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.timezone_offset_minutes = value
        .parse()
        .map_err(|_| format!("invalid timezone_offset_minutes: {value}"))?;
    Ok(())
}
fn apply_query_from(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.time_from_ms = Some(parse_unix_ms(value, "from")?);
    Ok(())
}
fn apply_query_to(query: &mut RecordQuery, value: &str) -> Result<(), String> {
    query.time_to_ms = Some(parse_unix_ms(value, "to")?);
    Ok(())
}

pub(crate) fn query_params(raw_query: &RawQuery) -> HashMap<String, String> {
    raw_query
        .0
        .as_deref()
        .map(parse_query_params)
        .unwrap_or_default()
}

pub(crate) fn parse_json_string_array(value: &str, name: &str) -> Result<Vec<String>, String> {
    serde_json::from_str::<Vec<String>>(value)
        .map_err(|_| format!("invalid {name}: expected a JSON string array"))
}

pub(crate) fn parse_unix_ms(value: &str, name: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("invalid {name}: {value}"))
}

pub(crate) fn parse_query_params(raw: &str) -> std::collections::HashMap<String, String> {
    raw.split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.split_once('=').map_or_else(
                || (urldecode_component(part), String::new()),
                |(key, value)| (urldecode_component(key), urldecode_component(value)),
            )
        })
        .collect()
}

pub(crate) fn urldecode_component(value: &str) -> String {
    let mut bytes = Vec::new();
    let source = value.as_bytes();
    let mut index = 0;
    while index < source.len() {
        match source[index] {
            b'+' => bytes.push(b' '),
            b'%' if index + 2 < source.len() => {
                if let Ok(byte) = u8::from_str_radix(&value[index + 1..index + 3], 16) {
                    bytes.push(byte);
                    index += 2;
                } else {
                    bytes.push(source[index]);
                }
            }
            byte => bytes.push(byte),
        }
        index += 1;
    }
    String::from_utf8(bytes).unwrap_or_else(|_| value.to_string())
}
