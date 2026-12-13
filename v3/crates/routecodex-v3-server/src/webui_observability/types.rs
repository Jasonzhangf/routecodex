use serde::{Deserialize, Serialize};

/// Event kinds per the observability contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) enum V3ObsEventType {
    Started,
    RouteSelected,
    #[cfg_attr(not(test), allow(dead_code))]
    ProviderAttemptStarted,
    ProviderAttemptFailed,
    ProviderSwitched,
    Completed,
    Failed,
    Cancelled,
}

impl V3ObsEventType {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Started => "request.started",
            Self::RouteSelected => "request.route_selected",
            Self::ProviderAttemptStarted => "request.provider_attempt_started",
            Self::ProviderAttemptFailed => "request.provider_attempt_failed",
            Self::ProviderSwitched => "request.provider_switched",
            Self::Completed => "request.completed",
            Self::Failed => "request.failed",
            Self::Cancelled => "request.cancelled",
        }
    }
}

/// scope carried on every event for grouping/filtering.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsScope {
    pub port: u16,
    pub workdir: Option<String>,
    pub session: Option<String>,
}

/// Request identity fields shown in the main table + collapsible identity detail.
///
/// `observed_error` is an **observed-at-attempt diagnostic snapshot**. It records
/// what the runtime typed Error chain / provider-failure observation produced for
/// this request at the moment it was projected. It is NOT control state: the live
/// cooldown pool and the current provider health are owned by the typed cooldown
/// resource (`/_routecodex/health/cooldown-pool`), and readers must never treat
/// `observed_error.health_action` / `cooldown_until_ms` as "the provider is
/// currently cooled/healthy".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsRequestMeta {
    pub request_id: String,
    pub endpoint: String,
    pub model: Option<String>,
    pub route: Option<String>,
    pub route_reason: Option<String>,
    pub routing_group: Option<String>,
    pub pool: Option<String>,
    pub provider_id: Option<String>,
    pub auth_alias: Option<String>,
    pub provider_type: Option<String>,
    pub wire_model: Option<String>,
    pub provider: Option<String>,
    pub entry_protocol: Option<String>,
    pub execution_mode: Option<String>,
    pub transport: Option<String>,
    pub provider_status: Option<u16>,
    /// Internal merge control, never persisted or rendered: `true` only on a
    /// row update from the typed Error06 projection whose terminal explicitly
    /// has no provider HTTP status (`provider_status: None`). It clears a
    /// previously inherited provider status instead of falling back to it.
    #[serde(skip)]
    pub terminal_typed_status_cleared: bool,
    pub response_status: Option<String>,
    pub finish_reason: Option<String>,
    pub error_category: Option<String>,
    pub error_detail: Option<String>,
    /// Observed-at-attempt typed error truth (diagnostic only, never control state).
    pub observed_error: Option<V3ObsErrorTruth>,
}

/// Typed error truth observed at attempt/projection time.
///
/// Every field is optional: `None` means the lane that produced this row did not
/// expose that fact, which is distinct from an observed empty value. The
/// projection forwards what the runtime Error chain already computed and never
/// re-classifies or re-derives an error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsErrorTruth {
    /// Origin of the snapshot: `provider_attempt_failure` |
    /// `error06_projection` | `error06_projection_not_exposed` |
    /// `error01_client_disconnect`. The transport-cancel value records the
    /// typed Error01 `ClientDisconnect` fact the lane actually holds; the
    /// not-exposed value says only that no typed Error06 truth is available.
    pub source: String,
    /// `V3Error02Classified.class` as projected by `V3Error06ClientProjected`.
    pub error_class: Option<String>,
    /// Ordered `V3Error01..V3Error06` chain nodes; never flattened into one string.
    pub chain: Vec<V3ObsErrorChainNode>,
    /// `V3Error01SourceRaised.internal_error.internal_code`, when the lane exposed it.
    pub internal_code: Option<String>,
    pub external_error_kind: Option<String>,
    pub external_error_code: Option<String>,
    pub external_error_status: Option<u16>,
    /// Upstream provider request id captured from the provider response headers.
    pub upstream_request_id: Option<String>,
    /// `V3Error06ClientProjected.health_action` (typed `V3ErrorActionPlan`).
    pub health_action: Option<V3ObsHealthAction>,
    /// Provider health record state observed at attempt time.
    pub health_state: Option<String>,
    /// Provider-failure runtime action label observed at attempt time.
    pub action: Option<String>,
    pub failure_count: Option<u32>,
    pub cooldown_until_ms: Option<u64>,
    pub next_provider_key: Option<String>,
    pub wait_ms: Option<u64>,
    /// 1-based index of the provider attempt this snapshot belongs to.
    ///
    /// Definition (a chosen convention, not a spec found in the code): the row's
    /// attempt counter (`row.attempts.max(1)`) at the moment the
    /// `ProviderAttemptFailed` event lands, and only when an observed snapshot
    /// exists on that event. Attempts that never produced an observation carry
    /// `None` rather than a guessed ordinal.
    pub attempt_index: Option<u64>,
}

/// One node of the typed Error01..Error06 chain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsErrorChainNode {
    pub node: String,
    /// Canonical state of that chain node. The chain is only attached to a
    /// projection after the typed chain reached it, so the state is the node's
    /// typed state rather than a guess.
    pub state: String,
    /// Node output code where the projection exposes one, else `None`.
    pub code: Option<String>,
}

/// `V3ErrorActionPlan` projected as typed side-channel diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsHealthAction {
    /// `none` | `provider_instance` | `auth_key` | `canonical_model`.
    pub scope: String,
    /// Identity the action applies to (`provider` / `provider:auth` / `provider:model`).
    pub scope_target: Option<String>,
    pub reason: String,
    pub duration_ms: Option<u64>,
    pub retry_eligible: bool,
    pub health_affecting: bool,
    pub exhaustion_effect: String,
}

/// Typed Error06 truth forwarded by the projection caller. `None`/empty means the
/// caller's lane did not expose that fact; the projection never re-derives it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct V3ObsErrorProjection<'a> {
    pub execution_mode: Option<&'a str>,
    /// `true` when the caller's lane holds the typed `V3Error06ClientProjected`.
    /// `false` records an explicit "not exposed on this lane" marker instead of
    /// silently writing an empty chain.
    pub exposed: bool,
    pub error_class: Option<&'a str>,
    /// Explicit `observed_error.source` for a typed terminal whose source fact
    /// is neither a real Error06 projection nor merely its absence.
    pub observed_source: Option<&'a str>,
    pub error_chain: &'a [&'static str],
    pub health_action: Option<&'a routecodex_v3_error::V3ErrorActionPlan>,
    pub upstream_request_id: Option<&'a str>,
    /// Typed Error01 source raised at the terminal, when the lane exposes it.
    pub diagnostic_source: Option<&'a routecodex_v3_error::V3Error01SourceRaised>,
    /// Typed provider terminal disposition, when the lane exposes it.
    pub terminal_disposition: Option<&'a routecodex_v3_error::V3ProviderTerminalDisposition>,
    /// Upstream HTTP status the current terminal attempt itself observed. It
    /// confirms ownership of a terminal witness whose typed external link
    /// carries no status; it is not a client-facing field.
    pub terminal_attempt_provider_status: Option<u16>,
    /// `true` when the caller's lane explicitly reports that its typed terminal
    /// has no provider HTTP status. The row merge must not inherit an earlier
    /// provider attempt's status onto this terminal.
    pub terminal_typed_status_cleared: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsRequestRow {
    pub request_key: String,
    pub event_type: String,
    pub started_epoch_ms: u64,
    pub updated_epoch_ms: u64,
    pub finished_epoch_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub meta: V3ObsRequestMeta,
    pub scope: V3ObsScope,
    pub result: Option<String>,
    pub attempts: u64,
    pub failed_attempts: u64,
    pub switches: u64,
    pub usage: Option<V3ObsUsageSummary>,
    pub timing_internal_ms: Option<u64>,
    pub timing_external_ms: Option<u64>,
    pub servertool: bool,
    #[serde(default)]
    pub stopless: bool,
    // rawArtifactRef is a controlled reference only; never the full body.
    pub raw_artifact_ref: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct V3ObsUsageSummary {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    /// Anthropic/MiniMax/glm-5.3 cache read (prompt-cache hit). Stored
    /// alongside `cached_tokens` so the Admin/WebUI hit-rate denominator
    /// does not collapse Anthropic read+creation into one number.
    pub cache_read_input_tokens: Option<u64>,
    /// Anthropic cache write (creation). Tracked separately and excluded
    /// from the hit-rate denominator.
    pub cache_creation_input_tokens: Option<u64>,
}
