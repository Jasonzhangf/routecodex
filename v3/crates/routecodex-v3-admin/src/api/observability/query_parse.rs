use super::dto::{QueryRow, RecordQuery};
use super::row_projection::{
    attempt_status_code, row_error_origin_opt, row_status_code,
};
use super::provider_usage::{CalendarPeriod, ProviderUsageQuery, ProviderUsageSourceFilters};
use super::super::timeseries::local_day_start;
use axum::extract::RawQuery;
use serde_json::Value;
use std::collections::HashMap;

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
            match key.as_str() {
                "page" => {
                    query.page = value
                        .parse()
                        .map_err(|_| format!("invalid page: {value}"))?
                }
                "page_size" => {
                    query.page_size = value
                        .parse()
                        .map_err(|_| format!("invalid page_size: {value}"))?
                }
                "range" => {
                    if !matches!(value, "today" | "week" | "month" | "all") {
                        return Err(format!("invalid range: {value}"));
                    }
                    query.range = value.to_string();
                }
                "sort_by" => {
                    if !matches!(
                        value,
                        "started_epoch_ms"
                            | "updated_epoch_ms"
                            | "finished_epoch_ms"
                            | "duration_ms"
                            | "attempts"
                            | "failed_attempts"
                            | "switches"
                            | "usage_input_tokens"
                            | "usage_output_tokens"
                            | "usage_total_tokens"
                            | "usage_cached_tokens"
                            | "result"
                            | "scope.port"
                            | "meta.entry_protocol"
                            | "meta.endpoint"
                            | "meta.route_reason"
                            | "meta.provider"
                            | "meta.finish_reason"
                            | "timing_internal_ms"
                    ) {
                        return Err(format!("invalid sort field: {value}"));
                    }
                    query.sort_by = value.to_string();
                }
                "sort_order" => {
                    query.sort_desc = match value {
                        "asc" => false,
                        "desc" => true,
                        _ => return Err(format!("invalid sort order: {value}")),
                    }
                }
                "time_from_ms" => {
                    query.time_from_ms = Some(
                        value
                            .parse()
                            .map_err(|_| format!("invalid time_from_ms: {value}"))?,
                    )
                }
                "time_to_ms" => {
                    query.time_to_ms = Some(
                        value
                            .parse()
                            .map_err(|_| format!("invalid time_to_ms: {value}"))?,
                    )
                }
                "port" => {
                    query.port = Some(
                        value
                            .parse()
                            .map_err(|_| format!("invalid port: {value}"))?,
                    )
                }
                "provider" => query.provider = Some(value.to_string()),
                "provider_id" => query.provider_id = Some(value.to_string()),
                "ports" => {
                    query.ports = serde_json::from_str::<Vec<u16>>(value)
                        .map_err(|_| format!("invalid ports: {value}"))?
                }
                "provider_ids" => {
                    query.provider_ids = parse_json_string_array(value, "provider_ids")?
                }
                "include_provider_usage" => {
                    query.skip_provider_usage = !value
                        .parse::<bool>()
                        .map_err(|_| format!("invalid include_provider_usage: {value}"))?;
                }
                "model" => query.model = Some(value.to_string()),
                "endpoint" => query.endpoint = Some(value.to_string()),
                "route" => query.route = Some(value.to_string()),
                "entry_protocol" => query.entry_protocol = Some(value.to_string()),
                "execution_mode" => query.execution_mode = Some(value.to_string()),
                "transport" => query.transport = Some(value.to_string()),
                "status" => query.status = Some(value.to_string()),
                "response_type" => query.response_type = Some(value.to_string()),
                "error_category" => query.error_category = Some(value.to_string()),
                "error_status_code" => {
                    if !matches!(value, "unknown" | "network") && value.parse::<u16>().is_err() {
                        return Err(format!("invalid error_status_code: {value}"));
                    }
                    query.error_status_code = Some(value.to_string());
                }
                "error_origin" => {
                    if !matches!(value, "upstream" | "local" | "unknown") {
                        return Err(format!("invalid error_origin: {value}"));
                    }
                    query.error_origin = Some(value.to_string());
                }
                "session" => query.session = Some(value.to_string()),
                "search" => query.search = Some(value.to_string()),
                "timezone_offset_minutes" => {
                    query.timezone_offset_minutes = value
                        .parse()
                        .map_err(|_| format!("invalid timezone_offset_minutes: {value}"))?
                }
                "from" => query.time_from_ms = Some(parse_unix_ms(value, "from")?),
                "to" => query.time_to_ms = Some(parse_unix_ms(value, "to")?),
                _ => {}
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
        if matches!(query.range.as_str(), "today" | "week" | "month") {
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
            && !self.port.is_some_and(|port| row.scope.port == port)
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
            && !self
                .provider_id
                .as_deref()
                .is_some_and(|value| meta_value("provider_id") == Some(value))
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
                if !matches!(
                    row.result.as_deref(),
                    Some("error") | Some("failed-attempt")
                ) {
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
        let usage_number = |field: &str| -> u64 {
            row.usage
                .as_ref()
                .and_then(|usage| usage.get(field))
                .and_then(Value::as_u64)
                .unwrap_or(0)
        };
        let meta_text = |name: &str| -> String {
            row.meta
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let numeric = |value: u64| -> String { format!("{value:020}") };
        let primary = match self.sort_by.as_str() {
            "result" => row.result.clone().unwrap_or_default(),
            "scope.port" => numeric(row.scope.port as u64),
            "meta.entry_protocol" => meta_text("entry_protocol"),
            "meta.endpoint" => meta_text("endpoint"),
            "meta.route_reason" => meta_text("route_reason"),
            "meta.provider" => meta_text("provider"),
            "meta.finish_reason" => meta_text("finish_reason"),
            "updated_epoch_ms" => numeric(row.updated_epoch_ms),
            "finished_epoch_ms" => numeric(row.finished_epoch_ms.unwrap_or(u64::MAX)),
            "duration_ms" => numeric(row.duration_ms.unwrap_or(u64::MAX)),
            "timing_internal_ms" => numeric(row.timing_internal_ms.unwrap_or(0)),
            "attempts" => numeric(row.attempts),
            "failed_attempts" => numeric(row.failed_attempts),
            "switches" => numeric(row.switches),
            "usage_input_tokens" => numeric(usage_number("input_tokens")),
            "usage_output_tokens" => numeric(usage_number("output_tokens")),
            "usage_total_tokens" => numeric(usage_number("total_tokens")),
            "usage_cached_tokens" => numeric(usage_number("cached_tokens")),
            _ => numeric(row.started_epoch_ms),
        };
        (primary, row.updated_epoch_ms)
    }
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
        .map(|part| match part.split_once('=') {
            Some((key, value)) => (urldecode_component(key), urldecode_component(value)),
            None => (urldecode_component(part), String::new()),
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
