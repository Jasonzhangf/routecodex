use super::provider_usage::{ProviderUsageQuery, ProviderUsageResponse};
use super::super::timeseries::TimeseriesBucket;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub(crate) struct SourceScope {
    pub port: u16,
    #[serde(default)]
    pub workdir: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub(crate) struct SourceRow {
    pub request_key: String,
    pub event_type: String,
    pub started_epoch_ms: u64,
    pub updated_epoch_ms: u64,
    #[serde(default)]
    pub finished_epoch_ms: Option<u64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    pub meta: serde_json::Value,
    pub scope: SourceScope,
    #[serde(default)]
    pub result: Option<String>,
    pub attempts: u64,
    #[serde(default)]
    pub failed_attempts: u64,
    pub switches: u64,
    #[serde(default)]
    pub usage: Option<serde_json::Value>,
    #[serde(default)]
    pub timing_internal_ms: Option<u64>,
    #[serde(default)]
    pub timing_external_ms: Option<u64>,
    #[serde(default)]
    pub servertool: bool,
    #[serde(default)]
    pub tokens_output: Option<u64>,
    #[serde(default)]
    pub raw_artifact_ref: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RecordQuery {
    pub(crate) page: u64,
    pub(crate) page_size: u64,
    pub(crate) sort_by: String,
    pub(crate) sort_desc: bool,
    pub(crate) time_from_ms: Option<u64>,
    pub(crate) time_to_ms: Option<u64>,
    pub(crate) port: Option<u16>,
    pub(crate) provider: Option<String>,
    pub(crate) provider_id: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) endpoint: Option<String>,
    pub(crate) route: Option<String>,
    pub(crate) entry_protocol: Option<String>,
    pub(crate) execution_mode: Option<String>,
    pub(crate) transport: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) response_type: Option<String>,
    pub(crate) error_category: Option<String>,
    pub(crate) error_status_code: Option<String>,
    pub(crate) error_origin: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) search: Option<String>,
    pub(crate) range: String,
    pub(crate) timezone_offset_minutes: i32,
    pub(crate) ports: Vec<u16>,
    pub(crate) provider_ids: Vec<String>,
    pub(crate) usage: Option<ProviderUsageQuery>,
    pub(crate) skip_provider_usage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct QueryRow {
    pub(crate) request_key: String,
    pub(crate) event_type: String,
    pub(crate) started_epoch_ms: u64,
    pub(crate) updated_epoch_ms: u64,
    pub(crate) finished_epoch_ms: Option<u64>,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) meta: serde_json::Value,
    pub(crate) scope: SourceScope,
    pub(crate) result: Option<String>,
    /// Projection of this row's own `error_category`, filled by
    /// `project_query_rows`; `null` for rows that carry no error result.
    #[serde(default)]
    pub(crate) error_origin: Option<String>,
    pub(crate) attempts: u64,
    pub(crate) failed_attempts: u64,
    pub(crate) switches: u64,
    pub(crate) usage: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) usage_normalized: Option<serde_json::Value>,
    pub(crate) timing_internal_ms: Option<u64>,
    pub(crate) timing_external_ms: Option<u64>,
    #[serde(default)]
    pub(crate) servertool: bool,
    pub(crate) raw_artifact_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RecordsResponse {
    pub(crate) records: Vec<QueryRow>,
    pub(crate) total: u64,
    pub(crate) page: u64,
    pub(crate) page_size: u64,
    pub(crate) listener_ports: Vec<u16>,
    pub(crate) stats: serde_json::Value,
    pub(crate) facets: BTreeMap<String, serde_json::Value>,
    pub(crate) timeseries: Vec<TimeseriesBucket>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) provider_usage: Option<ProviderUsageResponse>,
}
