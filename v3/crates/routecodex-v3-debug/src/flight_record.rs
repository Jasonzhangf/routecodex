//! Request-local evidence. Raw allocations are retained, never reconstructed.
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

pub type SharedWireBytes = Arc<Bytes>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlightRecordTrigger {
    ProviderHttpError,
    AbnormalStreamTermination,
    CompatSelfHeal,
    ExplicitDebug,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FlightRecordOutcome {
    BusinessSuccess,
    ProviderHttpError { status: u16 },
    InternalFailure { code: String },
    TransportFailure,
    ClientCancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompatPatchSummary {
    pub path: String,
    pub action: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlightRecordResponseFormat {
    #[default]
    Json,
    Sse,
    Text,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttemptTraceRecord {
    pub ordinal: u32,
    pub provider: String,
    pub model: String,
    pub interface: String,
    pub key_alias: String,
    pub upstream_status: Option<u16>,
    pub internal_outcome: Option<FlightRecordOutcome>,
    pub elapsed_ms: Option<u64>,
    pub routing_transitions: Vec<String>,
    pub compat_patches: Vec<CompatPatchSummary>,
    pub refresh_replay_outcome: Option<String>,
    pub request_headers: BTreeMap<String, String>,
    pub response_headers: BTreeMap<String, String>,
    #[serde(skip)]
    pub provider_request: Option<SharedWireBytes>,
    /// Handles into the attempt's existing buffer, including preceding stream chunks.
    #[serde(skip)]
    pub provider_response: Vec<SharedWireBytes>,
    pub response_format: FlightRecordResponseFormat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightRecordCapture {
    pub request_id: String,
    pub listener: String,
    pub port: u16,
    pub entry_protocol: String,
    pub method: String,
    pub endpoint: String,
    pub client_headers: BTreeMap<String, String>,
    #[serde(skip)]
    pub client_request: SharedWireBytes,
    pub attempts: Vec<AttemptTraceRecord>,
    pub triggers: BTreeSet<FlightRecordTrigger>,
}

impl FlightRecordCapture {
    pub fn trigger(&mut self, trigger: FlightRecordTrigger) {
        self.triggers.insert(trigger);
    }

    /// Removes the local debug header before the caller forwards these headers.
    /// Only the exact value `1` enables explicit recording.
    pub fn take_debug_header(headers: &mut BTreeMap<String, String>) -> bool {
        let mut enabled = false;
        headers.retain(|name, value| {
            if name.eq_ignore_ascii_case("x-routecodex-debug") {
                enabled |= value == "1";
                false
            } else {
                true
            }
        });
        enabled
    }

    pub fn record_attempt(&mut self, attempt: AttemptTraceRecord) {
        if attempt
            .upstream_status
            .is_some_and(|s| !(200..300).contains(&s))
        {
            self.trigger(FlightRecordTrigger::ProviderHttpError);
        }
        self.attempts.push(attempt);
    }

    /// Consuming finalization gives each request one bundle owner. Ordinary
    /// success drops the shared handles without serializing payloads.
    pub fn finish(mut self, outcome: FlightRecordOutcome) -> Option<FlightRecordBundle> {
        if Self::take_debug_header(&mut self.client_headers) {
            self.trigger(FlightRecordTrigger::ExplicitDebug);
        }
        if matches!(
            outcome,
            FlightRecordOutcome::TransportFailure | FlightRecordOutcome::ClientCancelled
        ) {
            self.trigger(FlightRecordTrigger::AbnormalStreamTermination);
        }
        if self
            .attempts
            .iter()
            .any(|a| a.upstream_status.is_some_and(|s| !(200..300).contains(&s)))
        {
            self.trigger(FlightRecordTrigger::ProviderHttpError);
        }
        (!self.triggers.is_empty()).then_some(FlightRecordBundle {
            capture: self,
            final_outcome: outcome,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightRecordBundle {
    pub capture: FlightRecordCapture,
    pub final_outcome: FlightRecordOutcome,
}

impl FlightRecordBundle {
    pub(crate) fn retained_bytes(&self) -> usize {
        let capture = &self.capture;
        let raw = capture
            .attempts
            .iter()
            .fold(capture.client_request.len(), |n, a| {
                n.saturating_add(a.provider_request.as_ref().map_or(0, |b| b.len()))
                    .saturating_add(a.provider_response.iter().map(|b| b.len()).sum::<usize>())
            });
        // Metadata is small, but must also consume queue capacity.
        raw.saturating_add(serde_json::to_vec(self).map_or(usize::MAX, |v| v.len()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlightRecordFailure {
    QueueRejected,
    DiskQuotaRejected,
    SanitizationFailed,
    WriteFailed,
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct FlightRecordWriteReceipt {
    pub directory: Option<PathBuf>,
    pub replay_complete: bool,
    pub failure: Option<FlightRecordFailure>,
}
