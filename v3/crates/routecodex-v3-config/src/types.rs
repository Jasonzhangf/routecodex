use crate::attempt_store::{V3AttemptStorePolicyAuthoringConfig, V3AttemptStorePolicyManifest};
use crate::memory_raw_capture::{V3MemoryRawCaptureAuthoringConfig, V3MemoryRawCaptureManifest};
use crate::provider_priority_schedule::V3ProviderPriorityScheduleAuthoringConfig;
use crate::runtime_config::{V3RuntimeAuthoringConfig, V3RuntimeManifest};
use crate::V3ReasoningEffort;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use crate::auth_types::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Config01FileSource {
    pub path: std::path::PathBuf,
    pub raw_toml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3Config02AuthoringParsed {
    pub version: u16,
    #[serde(default)]
    pub pipelines: V3PipelinesAuthoringConfig,
    #[serde(default)]
    pub servers: BTreeMap<String, V3ServerAuthoringConfig>,
    #[serde(default)]
    pub providers: BTreeMap<String, V3ProviderAuthoringConfig>,
    #[serde(default)]
    pub forwarders: BTreeMap<String, V3ForwarderAuthoringConfig>,
    pub route_groups: BTreeMap<String, V3RouteGroupAuthoringConfig>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    #[serde(default)]
    pub debug: V3DebugAuthoringConfig,
    #[serde(default)]
    pub error: V3ErrorAuthoringConfig,
    #[serde(default)]
    pub admin_webui: V3AdminWebuiAuthoringConfig,
    #[serde(default)]
    pub memory_raw_capture: V3MemoryRawCaptureAuthoringConfig,
    #[serde(default, skip_serializing_if = "V3RuntimeAuthoringConfig::is_default")]
    pub runtime: V3RuntimeAuthoringConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3PipelinesAuthoringConfig {
    #[serde(default)]
    pub hub_v1: Option<V3HubV1AuthoringConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3HubV1AuthoringConfig {
    #[serde(default = "default_hub_v1_skeleton")]
    pub skeleton: String,
    #[serde(default)]
    pub entry_protocols: Vec<String>,
    #[serde(default)]
    pub hook_set_id: String,
    #[serde(default)]
    pub entry_protocol_bindings: Vec<V3EntryProtocolBindingAuthoringConfig>,
    #[serde(default)]
    pub resources: BTreeMap<String, V3HubResourceAuthoringConfig>,
    #[serde(default)]
    pub hooks: Vec<V3HubHookAuthoringConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3EntryProtocolBindingAuthoringConfig {
    pub entry_protocol: String,
    pub endpoint_patterns: Vec<String>,
    pub execution_mode: V3EntryProtocolExecutionMode,
    pub protocol_profile_owner: String,
    pub implemented: bool,
    pub forbidden_reentry_behavior: String,
    #[serde(default)]
    pub runtime_owner_symbol: Option<String>,
    #[serde(default)]
    pub runtime_owner_path: Option<String>,
    #[serde(default)]
    pub pending_owner_symbol: Option<String>,
    #[serde(default)]
    pub pending_owner_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3EntryProtocolExecutionMode {
    Direct,
    Relay,
    PendingNotImplemented,
}

impl V3EntryProtocolExecutionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Relay => "relay",
            Self::PendingNotImplemented => "pending_not_implemented",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3HubResourceAuthoringConfig {
    pub kind: V3HubResourceKind,
    pub scope: V3HubResourceScope,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3HubHookAuthoringConfig {
    pub hook_id: String,
    pub node: V3HubFixedNode,
    pub phase: V3HubHookPhase,
    pub requirement: V3HubHookRequirement,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub priority: i32,
    pub order: u32,
    pub allowed_resources: Vec<String>,
    pub forbidden_resources: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum V3HubFixedNode {
    V3HubReqInbound01ClientRaw,
    V3HubReqInbound02Normalized,
    V3HubReqChatProcess04Governed,
    V3HubReqExecution05Planned,
    V3HubReqTarget06Resolved,
    V3HubReqOutbound07ProviderSemantic,
    ProviderReqCompat06ProviderCompat,
    V3ProviderReqOutbound08WirePayload,
    V3ProviderReqOutbound09TransportRequest,
    V3ProviderRespInbound01Raw,
    ProviderRespCompat02ProviderCompat,
    V3HubRespInbound02Normalized,
    V3HubRespChatProcess03Governed,
    V3HubRespOutbound05ClientSemantic,
    V3ServerRespOutbound06ClientFrame,
}

impl V3HubFixedNode {
    pub const ALL: [Self; 15] = [
        Self::V3HubReqInbound01ClientRaw,
        Self::V3HubReqInbound02Normalized,
        Self::V3HubReqChatProcess04Governed,
        Self::V3HubReqExecution05Planned,
        Self::V3HubReqTarget06Resolved,
        Self::V3HubReqOutbound07ProviderSemantic,
        Self::ProviderReqCompat06ProviderCompat,
        Self::V3ProviderReqOutbound08WirePayload,
        Self::V3ProviderReqOutbound09TransportRequest,
        Self::V3ProviderRespInbound01Raw,
        Self::ProviderRespCompat02ProviderCompat,
        Self::V3HubRespInbound02Normalized,
        Self::V3HubRespChatProcess03Governed,
        Self::V3HubRespOutbound05ClientSemantic,
        Self::V3ServerRespOutbound06ClientFrame,
    ];

    pub const fn node_id(self) -> &'static str {
        match self {
            Self::V3HubReqInbound01ClientRaw => "V3HubReqInbound01ClientRaw",
            Self::V3HubReqInbound02Normalized => "V3HubReqInbound02Normalized",
            Self::V3HubReqChatProcess04Governed => "V3HubReqChatProcess04Governed",
            Self::V3HubReqExecution05Planned => "V3HubReqExecution05Planned",
            Self::V3HubReqTarget06Resolved => "V3HubReqTarget06Resolved",
            Self::V3HubReqOutbound07ProviderSemantic => "V3HubReqOutbound07ProviderSemantic",
            Self::ProviderReqCompat06ProviderCompat => "ProviderReqCompat06ProviderCompat",
            Self::V3ProviderReqOutbound08WirePayload => "V3ProviderReqOutbound08WirePayload",
            Self::V3ProviderReqOutbound09TransportRequest => {
                "V3ProviderReqOutbound09TransportRequest"
            }
            Self::V3ProviderRespInbound01Raw => "V3ProviderRespInbound01Raw",
            Self::ProviderRespCompat02ProviderCompat => "ProviderRespCompat02ProviderCompat",
            Self::V3HubRespInbound02Normalized => "V3HubRespInbound02Normalized",
            Self::V3HubRespChatProcess03Governed => "V3HubRespChatProcess03Governed",
            Self::V3HubRespOutbound05ClientSemantic => "V3HubRespOutbound05ClientSemantic",
            Self::V3ServerRespOutbound06ClientFrame => "V3ServerRespOutbound06ClientFrame",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum V3HubHookPhase {
    Entry,
    Exit,
}

impl V3HubHookPhase {
    pub const ALL: [Self; 2] = [Self::Entry, Self::Exit];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Entry => "entry",
            Self::Exit => "exit",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3HubHookRequirement {
    Required,
    Optional,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3HubResourceKind {
    Control,
    Debug,
    Error,
    Snapshot,
    ProviderHealth,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3HubResourceScope {
    Server,
    Listener,
    RoutingGroup,
    Session,
    Request,
    Provider,
    Hook,
    Debug,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3DebugAuthoringConfig {
    #[serde(default)]
    pub log_console: bool,
    #[serde(default)]
    pub log_file: Option<String>,
    /// 独立的 stage-3 出站投影丢弃日志（append-only JSONL）。刻意与
    /// `log_file` 分离：丢弃证据不得混入 debug 日志。未配置时默认落在
    /// `log_file` 同目录的 `projection-drops.jsonl`。
    #[serde(default)]
    pub projection_drop_log_file: Option<String>,
    #[serde(default)]
    pub snapshots: bool,
    #[serde(default)]
    pub snapshot_stages: Option<String>,
    #[serde(default)]
    pub snapshot_direct: Option<bool>,
    #[serde(default)]
    pub codex_samples: Option<bool>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub retention: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ErrorAuthoringConfig {
    #[serde(default)]
    pub policies: BTreeMap<String, V3ErrorPolicyAuthoringConfig>,
    #[serde(default)]
    pub provider_error_action_policy: Vec<V3ProviderErrorActionPolicyAuthoringConfig>,
    #[serde(default)]
    pub provider_error_default_path: Option<Vec<V3ProviderDispositionStepAuthoringConfig>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3AdminWebuiAuthoringConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_admin_bind")]
    pub bind: String,
    #[serde(default = "default_admin_port")]
    pub port: u16,
}

fn default_admin_bind() -> String {
    "127.0.0.1".to_string()
}

fn default_admin_port() -> u16 {
    8777
}

impl Default for V3AdminWebuiAuthoringConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: default_admin_bind(),
            port: default_admin_port(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ErrorPolicyAuthoringConfig {
    pub action: String,
    #[serde(default)]
    pub cooldown_ms: Option<u64>,
    #[serde(default)]
    pub max_attempts: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderErrorActionPolicyAuthoringConfig {
    pub policy_id: String,
    #[serde(default)]
    pub scope: V3ProviderErrorPolicyScopeAuthoringConfig,
    #[serde(rename = "match")]
    pub matcher: V3ProviderErrorMatcherAuthoringConfig,
    #[serde(default)]
    pub path: Option<Vec<V3ProviderDispositionStepAuthoringConfig>>,
    #[serde(default)]
    pub action: Option<V3ProviderErrorActionAuthoringConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum V3ProviderDispositionStepAuthoringConfig {
    WaitRetry {
        retry_mode: V3ProviderErrorRetryMode,
        max_attempts: u32,
        backoff_ms: u64,
        #[serde(default)]
        backoff_multiplier: Option<u64>,
    },
    Cooldown {
        scope: V3ProviderErrorActionScope,
        #[serde(default)]
        duration_ms: Option<u64>,
        #[serde(default)]
        until_restart: Option<bool>,
        #[serde(default)]
        provider_global_failure: bool,
        #[serde(default)]
        failure_threshold: Option<u32>,
    },
    Project {
        reason_code: String,
        #[serde(default)]
        public_code: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderSemanticErrorPolicyAuthoringConfig {
    pub policy_id: String,
    #[serde(rename = "match")]
    pub matcher: V3ProviderErrorMatcherAuthoringConfig,
    #[serde(default)]
    pub path: Option<Vec<V3ProviderDispositionStepAuthoringConfig>>,
    #[serde(default)]
    pub action: Option<V3ProviderErrorActionAuthoringConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderErrorPolicyScopeAuthoringConfig {
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_type: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub routing_group: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderErrorMatcherAuthoringConfig {
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub provider_code: Option<String>,
    #[serde(default)]
    pub provider_type_code: Option<String>,
    #[serde(default)]
    pub terminal_status: Option<String>,
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(default)]
    pub usage_total_tokens: Option<u64>,
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub choices_count: Option<usize>,
    #[serde(default)]
    pub has_valid_model_output: Option<bool>,
    #[serde(default)]
    pub content_contains_any: Vec<String>,
    #[serde(default)]
    pub sse: Option<V3ProviderErrorSseMatcherAuthoringConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderErrorSseMatcherAuthoringConfig {
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(default)]
    pub usage_total_tokens: Option<u64>,
    #[serde(default)]
    pub content_contains_any: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderErrorActionAuthoringConfig {
    pub kind: V3ProviderErrorActionClass,
    pub reason_code: String,
    pub retry_mode: V3ProviderErrorRetryMode,
    #[serde(default)]
    pub cooldown_ms: Option<u64>,
    #[serde(default)]
    pub disable_scope: V3ProviderErrorActionScope,
    #[serde(default)]
    pub provider_global_failure: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3ProviderErrorActionScope {
    ProviderInstance,
    AuthKey,
    #[default]
    ProviderModel,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3ProviderErrorActionClass {
    RecoverableNoPenalty,
    DisableUntilRestart,
    PeriodicRecovery,
}

impl V3ProviderErrorActionClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RecoverableNoPenalty => "recoverable_no_penalty",
            Self::DisableUntilRestart => "disable_until_restart",
            Self::PeriodicRecovery => "periodic_recovery",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3ProviderErrorRetryMode {
    None,
    RetrySame,
    ReselectBeforeClientProjection,
    ProjectTerminal,
}

#[derive(Debug, Clone)]
pub struct V3Config03SchemaValidated {
    pub authoring: V3Config02AuthoringParsed,
}

pub const DEFAULT_STICKY_LONG_CONTEXT_TOKENS: u64 = 24_000;
pub const DEFAULT_STICKY_SLOT_WAIT_MS: u64 = 4_000;

pub(crate) fn default_sticky_long_context_tokens() -> u64 {
    DEFAULT_STICKY_LONG_CONTEXT_TOKENS
}

pub(crate) fn default_sticky_slot_wait_ms() -> u64 {
    DEFAULT_STICKY_SLOT_WAIT_MS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum V3ProviderSupplyKind {
    PayPerToken,
    #[default]
    QuotaPool,
    Local,
}

impl V3ProviderSupplyKind {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::QuotaPool)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum V3ServerStickyPolicy {
    CacheLock,
    #[default]
    QuotaSticky,
    LocalFifo,
}

impl V3ServerStickyPolicy {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::QuotaSticky)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ServerRoutingPolicyManifest {
    pub turn_route_split: bool,
    pub sticky_policy: V3ServerStickyPolicy,
    pub sticky_long_context_tokens: u64,
    pub sticky_slot_wait_ms: u64,
}

impl Default for V3ServerRoutingPolicyManifest {
    fn default() -> Self {
        Self {
            turn_route_split: false,
            sticky_policy: V3ServerStickyPolicy::QuotaSticky,
            sticky_long_context_tokens: DEFAULT_STICKY_LONG_CONTEXT_TOKENS,
            sticky_slot_wait_ms: DEFAULT_STICKY_SLOT_WAIT_MS,
        }
    }
}

impl V3ServerRoutingPolicyManifest {
    pub fn with_turn_route_split(mut self, enabled: bool) -> Self {
        self.turn_route_split = enabled;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3StickySlotWaitHint {
    pub queue_key: String,
    pub wait_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3StickyOverrideAction {
    KeepBound,
    WaitForBoundSlot,
    NormalTierSelect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3StickyOverrideFacts {
    pub policy: V3ServerStickyPolicy,
    pub has_live_bound: bool,
    pub bound_cache_stable: bool,
    pub is_long_context: bool,
    pub bound_eligible: bool,
    pub bound_saturated_waitable: bool,
}

type StickyOverrideRule = (
    V3ServerStickyPolicy,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3StickyOverrideAction,
);

// @table:decisions object=StickyOverrideAction module=virtual-router-target
const STICKY_OVERRIDE_RULES: &[StickyOverrideRule] = &[
    // cache_lock: pin live cache-stable target regardless of context length.
    (
        V3ServerStickyPolicy::CacheLock,
        Some(true),
        Some(true),
        None,
        Some(true),
        None,
        V3StickyOverrideAction::KeepBound,
    ),
    (
        V3ServerStickyPolicy::CacheLock,
        Some(true),
        Some(true),
        None,
        Some(false),
        Some(true),
        V3StickyOverrideAction::WaitForBoundSlot,
    ),
    (
        V3ServerStickyPolicy::CacheLock,
        None,
        None,
        None,
        None,
        None,
        V3StickyOverrideAction::NormalTierSelect,
    ),
    // quota_sticky: keep live cache-stable target on long context; short context / compaction / unstable fail back normally.
    (
        V3ServerStickyPolicy::QuotaSticky,
        Some(true),
        Some(true),
        Some(true),
        Some(true),
        None,
        V3StickyOverrideAction::KeepBound,
    ),
    (
        V3ServerStickyPolicy::QuotaSticky,
        Some(true),
        Some(true),
        Some(true),
        Some(false),
        Some(true),
        V3StickyOverrideAction::WaitForBoundSlot,
    ),
    (
        V3ServerStickyPolicy::QuotaSticky,
        None,
        None,
        None,
        None,
        None,
        V3StickyOverrideAction::NormalTierSelect,
    ),
    // local_fifo: rely on normal tier priority + local FIFO queue.
    (
        V3ServerStickyPolicy::LocalFifo,
        None,
        None,
        None,
        None,
        None,
        V3StickyOverrideAction::NormalTierSelect,
    ),
];

fn opt_bool_matches(rule: Option<bool>, actual: bool) -> bool {
    rule.is_none_or(|expected| expected == actual)
}

pub fn resolve_sticky_override_action(facts: &V3StickyOverrideFacts) -> V3StickyOverrideAction {
    crate::table_fsm::ordered(STICKY_OVERRIDE_RULES, |row| {
        row.0 == facts.policy
            && opt_bool_matches(row.1, facts.has_live_bound)
            && opt_bool_matches(row.2, facts.bound_cache_stable)
            && opt_bool_matches(row.3, facts.is_long_context)
            && opt_bool_matches(row.4, facts.bound_eligible)
            && opt_bool_matches(row.5, facts.bound_saturated_waitable)
    })
    .map(|row| row.6)
    .expect("sticky override table covers every policy and state")
}

type AccountRotationSoftDrainRule = (
    V3ServerStickyPolicy,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    bool,
);

// @table:decisions object=AccountRotationSoftDrain module=virtual-router-target
const ACCOUNT_ROTATION_SOFT_DRAIN_RULES: &[AccountRotationSoftDrainRule] = &[
    (
        V3ServerStickyPolicy::CacheLock,
        Some(true),
        Some(true),
        None,
        true,
    ),
    (
        V3ServerStickyPolicy::QuotaSticky,
        Some(true),
        Some(true),
        Some(true),
        true,
    ),
    (V3ServerStickyPolicy::CacheLock, None, None, None, false),
    (V3ServerStickyPolicy::QuotaSticky, None, None, None, false),
    (V3ServerStickyPolicy::LocalFifo, None, None, None, false),
];

pub fn allow_account_rotation_soft_drain(
    policy: V3ServerStickyPolicy,
    is_long_context: bool,
    cache_stable: bool,
    matches_live_bound: bool,
) -> bool {
    crate::table_fsm::ordered(ACCOUNT_ROTATION_SOFT_DRAIN_RULES, |row| {
        row.0 == policy
            && opt_bool_matches(row.1, matches_live_bound)
            && opt_bool_matches(row.2, cache_stable)
            && opt_bool_matches(row.3, is_long_context)
    })
    .map(|row| row.4)
    .expect("account rotation soft drain table covers every policy and state")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct V3ServerAuthoringConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub routing_group: String,
    #[serde(default = "default_all_entry_protocols")]
    pub endpoints: Vec<String>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    #[serde(default)]
    pub execution: Option<V3ServerExecutionAuthoringConfig>,
    /// 对外 /v1/models 暴露白名单（visible_id）；空 = 全量暴露（兼容现有）。
    #[serde(default)]
    pub expose_models: Vec<String>,
    #[serde(default = "default_true", alias = "backup_to_default")]
    pub direct_model_backup_to_default: bool,
    #[serde(
        default,
        skip_serializing_if = "V3ProviderPriorityScheduleAuthoringConfig::is_default"
    )]
    pub provider_priority_schedule: V3ProviderPriorityScheduleAuthoringConfig,
    #[serde(default = "default_true")]
    pub turn_route_split: bool,
    #[serde(default, skip_serializing_if = "V3ServerStickyPolicy::is_default")]
    pub sticky_policy: V3ServerStickyPolicy,
    #[serde(default = "default_sticky_long_context_tokens")]
    pub sticky_long_context_tokens: u64,
    #[serde(default = "default_sticky_slot_wait_ms")]
    pub sticky_slot_wait_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct V3ServerExecutionAuthoringConfig {
    pub allowed_modes: Vec<String>,
    pub allowed_invocation_sources: Vec<String>,
    pub allowed_transports: Vec<String>,
    #[serde(default)]
    pub attempt_store: V3AttemptStorePolicyAuthoringConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderAuthoringConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(rename = "type")]
    #[serde(default)]
    pub legacy_provider_type: String,
    #[serde(default)]
    pub base_url: String,
    /// Per-interface protocol/endpoint/transport authoring. When non-empty,
    /// this is the single source for candidate expansion; legacy scalar
    /// `type`/`baseURL`/`responses` must not be declared alongside it.
    #[serde(default)]
    pub interfaces: BTreeMap<String, V3ProviderInterfaceAuthoringConfig>,
    pub default_model: String,
    pub auth: V3ProviderAuthAuthoringConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_rotation: Option<V3ProviderAccountRotation>,
    pub models: BTreeMap<String, V3ProviderModelAuthoringConfig>,
    #[serde(default)]
    pub responses: Option<V3ProviderResponsesAuthoringConfig>,
    #[serde(default)]
    pub concurrency: Option<V3ProviderConcurrencyAuthoringConfig>,
    #[serde(default)]
    pub health: Option<V3ProviderHealthAuthoringConfig>,
    #[serde(
        default,
        rename = "response_error_policy",
        alias = "semantic_error_policy"
    )]
    pub semantic_error_policy: Vec<V3ProviderSemanticErrorPolicyAuthoringConfig>,
    #[serde(default)]
    pub provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig,
    #[serde(default)]
    pub reasoning_effort: Option<V3ReasoningEffort>,
    #[serde(default, alias = "compatibilityProfile")]
    pub compatibility_profile: Option<String>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    /// Declares a provider that serves on this machine (for example a local
    /// model runtime). Only a declared local provider may exceed the remote
    /// first-byte budget below.
    #[serde(default)]
    pub local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_kind: Option<V3ProviderSupplyKind>,
    #[serde(default = "default_true")]
    pub cache_stable: bool,
    /// 请求建立及非流式 body 的超时（毫秒）；默认 60_000（60s）。
    /// SSE 收到上游帧后使用独立的帧间空闲超时。
    #[serde(default = "default_provider_request_timeout_ms")]
    pub request_timeout_ms: u64,
    /// provider SSE 首帧/帧间隔超时（毫秒）；默认 30_000（30s）。
    /// Remote providers are capped at 60_000 by compile-time validation.
    /// A declared local provider may raise it (for example a local runtime with
    /// minutes of cold-start latency); most providers need no configuration.
    #[serde(default, alias = "sseFirstFrameTimeoutMs")]
    pub sse_first_frame_timeout_ms: Option<u64>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderAccountRotation {
    pub members: Vec<String>,
    pub period_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_size: Option<usize>,
}

/// Provider 请求建立和非流式 body 的默认超时（毫秒）。
pub fn default_provider_request_timeout_ms() -> u64 {
    60_000
}

/// Upper bound for any remote provider's pre-first-byte wait, expressed through
/// the SSE first-frame timeout. A remote provider that produces no first frame
/// within this budget is a failed candidate, not a request to keep waiting.
/// Only a provider declared `local = true` may exceed it.
/// `request_timeout_ms` bounds setup and non-streaming bodies independently.
/// A progressing SSE body uses its rolling idle timeout.
pub const V3_PROVIDER_REMOTE_FIRST_BYTE_TIMEOUT_MAX_MS: u64 = 60_000;

/// provider SSE 首帧/帧间隔超时默认值（毫秒）：30s。
pub fn default_provider_sse_first_frame_timeout_ms() -> u64 {
    30_000
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderRequestCleanupAuthoringConfig {
    #[serde(default)]
    pub historical_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderHealthAuthoringConfig {
    pub enabled: bool,
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
    /// Optional maximum recovery-probe cadence. Probes may run sooner on the
    /// bounded ladder, but never wait longer than this configured interval.
    #[serde(default)]
    pub probe_interval_ms: Option<u64>,
    /// When true the recovery probe is advisory: probe success or failure only
    /// updates the probe's own cadence. A scheduled, in-flight or failed probe
    /// never removes the identity from formal candidate selection and never
    /// advances the health ladder, so a probe failure cannot keep a provider
    /// locked out while the upstream is down. Availability stays decided by the
    /// real business failure hold window and by real business results. Defaults
    /// to false, preserving cooling behavior.
    #[serde(default)]
    pub advisory_probe: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderModelAuthoringConfig {
    #[serde(default)]
    pub wire_name: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub web_search_execution_mode: V3WebSearchExecutionMode,
    /// Retired legacy authoring token. Local search backends are no longer
    /// supported; the field is parsed only so that config compilation can
    /// reject it with an explicit `V3ConfigError::Validation` instead of
    /// silently ignoring it.
    #[serde(default)]
    pub web_search_backend: Option<String>,
    #[serde(default)]
    pub supports_streaming: bool,
    #[serde(default)]
    pub supports_thinking: bool,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub max_context_tokens: Option<u64>,
    #[serde(default = "default_context_token_estimate_scale_bps")]
    pub context_token_estimate_scale_bps: u64,
    /// Exclude this model when the observable history estimate reaches this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_at_estimated_turns: Option<std::num::NonZeroU64>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    #[serde(default)]
    pub availability: Option<crate::V3ProviderModelAvailabilityAuthoringConfig>,
}

fn default_context_token_estimate_scale_bps() -> u64 {
    10_000
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3WebSearchExecutionMode {
    #[default]
    None,
    NativeRemoteSearchToolMix,
    NativeRemoteSearchSearchOnly,
    /// Retired legacy parse token. RCC-owned local search is no longer
    /// supported; config compilation rejects this value with an explicit
    /// `V3ConfigError::Validation`.
    MetadataCenterLocalSearch,
    /// Retired legacy parse token (alias of `MetadataCenterLocalSearch`);
    /// config compilation rejects this value explicitly.
    ServertoolSearchBackend,
}

impl V3WebSearchExecutionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::NativeRemoteSearchToolMix => "native_remote_search_tool_mix",
            Self::NativeRemoteSearchSearchOnly => "native_remote_search_search_only",
            Self::MetadataCenterLocalSearch => "metadata_center_local_search",
            Self::ServertoolSearchBackend => "servertool_search_backend",
        }
    }

    /// Retired local-search modes; config compilation rejects them.
    pub const fn is_metadata_center_local_search(self) -> bool {
        matches!(
            self,
            Self::MetadataCenterLocalSearch | Self::ServertoolSearchBackend
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderResponsesAuthoringConfig {
    pub process: String,
    pub streaming: V3StreamingPolicy,
    #[serde(default)]
    pub transport: V3ResponsesTransportKind,
    #[serde(default, alias = "websocketV2URL", alias = "websocketV2Url")]
    pub websocket_v2_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderInterfaceAuthoringConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(rename = "type")]
    pub interface_type: String,
    #[serde(alias = "baseURL", alias = "baseUrl")]
    pub base_url: String,
    #[serde(default)]
    pub responses: Option<V3ProviderResponsesAuthoringConfig>,
    #[serde(default, alias = "compatibilityProfile")]
    pub compatibility_profile: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3ResponsesTransportKind {
    #[default]
    Http,
    WebsocketV2,
}

impl V3ResponsesTransportKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::WebsocketV2 => "websocket_v2",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3StreamingPolicy {
    Always,
    Client,
    Never,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ProviderConcurrencyAuthoringConfig {
    pub max_in_flight: u32,
    /// Runtime recovery waits for temporary capacity/cooldown exhaustion within
    /// this budget. A single synchronous admission remains nonblocking.
    pub acquire_timeout_ms: u64,
    pub stale_lease_ms: u64,
    /// Local-only (`local = true`): wait indefinitely in a strict FIFO queue
    /// until a concurrency slot opens instead of exhausting at `acquire_timeout_ms`
    /// or `residence_timeout_ms`.
    #[serde(default, alias = "waitUntilSlot")]
    pub wait_until_slot: bool,
    /// Local-only (`local = true`): escalating overload backoff ladder in
    /// milliseconds applied on consecutive retryable failures (defaults to
    /// `[15000, 35000, 69000]` when `wait_until_slot = true`).
    #[serde(
        default,
        alias = "backoffLadderMs",
        skip_serializing_if = "Option::is_none"
    )]
    pub backoff_ladder_ms: Option<Vec<u64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3ForwarderAuthoringConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub model: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub selection: V3SelectionPolicy,
    pub targets: Vec<V3ForwarderTargetAuthoringConfig>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
}

/// Forwarder targets share the route-pool target shape.
pub type V3ForwarderTargetAuthoringConfig = V3RoutePoolTargetAuthoringConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3RouteGroupAuthoringConfig {
    pub pools: BTreeMap<String, V3RoutePoolAuthoringConfig>,
    #[serde(default)]
    pub compact_route_object: Option<String>,
    #[serde(default)]
    pub route_policies: Vec<V3RoutePolicyAuthoringConfig>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3RoutePolicyAuthoringConfig {
    pub id: String,
    pub precedence: i32,
    pub condition: V3RouteConditionAuthoringConfig,
    pub action: V3RouteActionAuthoringConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum V3RouteConditionAuthoringConfig {
    CurrentCompaction,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3RouteActionAuthoringConfig {
    pub select_route_pool: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3RoutePoolAuthoringConfig {
    #[serde(default)]
    pub selection: V3SelectionPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_keys: Option<V3ActiveKeyPolicy>,
    #[serde(default)]
    pub route_object: Option<String>,
    #[serde(default, rename = "match")]
    pub match_rule: Option<V3RoutePoolMatchAuthoringConfig>,
    pub targets: Vec<V3RoutePoolTargetAuthoringConfig>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3RoutePoolMatchAuthoringConfig {
    #[serde(default)]
    pub precedence: Option<i32>,
    #[serde(default)]
    pub entry_protocol: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    #[serde(default)]
    pub min_input_tokens: Option<u64>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3RoutePoolTargetAuthoringConfig {
    #[serde(default)]
    pub kind: V3RouteTargetKind,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub interface: Option<String>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub weight: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3RouteTargetKind {
    #[default]
    ProviderModel,
    Forwarder,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3SelectionPolicy {
    pub strategy: V3SelectionStrategy,
}

impl V3SelectionPolicy {
    pub fn is_default(&self) -> bool {
        self.strategy == V3SelectionStrategy::Priority
    }
}

impl Default for V3SelectionPolicy {
    fn default() -> Self {
        Self {
            strategy: V3SelectionStrategy::Priority,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3SelectionStrategy {
    ActiveQueue,
    Priority,
    Weighted,
    RoundRobin,
    Sticky,
}

/// Target-owned active identity reference. Credentials stay in provider auth
/// declarations; this policy carries only the provider/alias selector.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct V3ActiveKeyMember {
    pub provider: String,
    pub alias: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3ActiveKeyFailureAction {
    #[default]
    Hold,
    Tail,
}

fn default_active_key_retries() -> u32 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3ActiveKeyPolicy {
    pub members: Vec<V3ActiveKeyMember>,
    #[serde(
        default = "default_active_key_retries",
        skip_serializing_if = "is_default_active_key_retries"
    )]
    pub retries: u32,
    #[serde(default, skip_serializing_if = "is_default_active_key_failure_action")]
    pub on_failure: V3ActiveKeyFailureAction,
}

fn is_default_active_key_retries(value: &u32) -> bool {
    *value == 3
}

fn is_default_active_key_failure_action(value: &V3ActiveKeyFailureAction) -> bool {
    *value == V3ActiveKeyFailureAction::Hold
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Config04ResourceRegistryBuilt {
    pub version: u16,
    pub hub_v1: Option<V3HubV1Manifest>,
    pub servers: BTreeMap<String, V3ServerManifest>,
    pub providers: BTreeMap<String, V3ProviderManifest>,
    pub forwarders: BTreeMap<String, V3ForwarderManifest>,
    pub route_groups: BTreeMap<String, V3RouteGroupManifest>,
    pub features: BTreeMap<String, bool>,
    pub debug: V3DebugManifest,
    pub error: V3ErrorManifest,
    pub admin_webui: Option<V3AdminWebuiManifest>,
    pub memory_raw_capture: V3MemoryRawCaptureManifest,
    pub runtime: V3RuntimeManifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Config05ManifestPublished {
    pub version: u16,
    pub hub_v1: Option<V3HubV1Manifest>,
    pub servers: BTreeMap<String, V3ServerManifest>,
    pub providers: BTreeMap<String, V3ProviderManifest>,
    pub forwarders: BTreeMap<String, V3ForwarderManifest>,
    pub route_groups: BTreeMap<String, V3RouteGroupManifest>,
    pub features: BTreeMap<String, bool>,
    pub debug: V3DebugManifest,
    pub error: V3ErrorManifest,
    pub memory_raw_capture: V3MemoryRawCaptureManifest,
    pub scope_fingerprint: String,
    pub provider_scope_fingerprint: String,
    pub listener_scope_fingerprints: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3HubV1Manifest {
    pub skeleton: String,
    pub entry_protocols: Vec<String>,
    pub hook_set_id: String,
    pub entry_protocol_bindings: Vec<V3EntryProtocolBindingManifest>,
    pub resources: BTreeMap<String, V3HubResourceManifest>,
    pub hooks: Vec<V3HubHookManifest>,
}

impl V3HubV1Manifest {
    pub fn entry_protocol_binding_for_endpoint(
        &self,
        endpoint_path: &str,
    ) -> Option<&V3EntryProtocolBindingManifest> {
        crate::table_fsm::ordered(&self.entry_protocol_bindings, |binding| {
            crate::table_fsm::ordered(&binding.endpoint_patterns, |pattern| {
                entry_protocol_endpoint_pattern_matches(pattern, endpoint_path)
            })
            .is_some()
        })
    }
}

/// Result of resolving a client model string as a `provider.model` direct
/// route. Declared here so the Virtual Router can consume the resolution
/// without interpreting provider internals itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3DirectModelResolution {
    /// Not a direct route: no dot, the segment before the first dot is not an
    /// enabled provider id, or the provider declares no such model or alias.
    /// The request falls back to normal classification — the same path the
    /// `auto` and virtual entry names take.
    NotDirect,
    /// Resolved to an enabled provider and canonical model id.
    Resolved {
        provider_id: String,
        model_id: String,
        model_capabilities: Vec<String>,
    },
}

impl V3Config05ManifestPublished {
    /// Splits `requested` on its first `.` and resolves the leading segment
    /// against enabled providers, mapping model aliases to the canonical id.
    /// An enabled provider that declares no such model is `NotDirect`: an
    /// unlisted model name must fall back to normal classification, never fail
    /// the request.
    pub fn resolve_direct_provider_model(&self, requested: &str) -> V3DirectModelResolution {
        let requested = requested.trim();
        let Some((provider_id, model_part)) = requested.split_once('.') else {
            return V3DirectModelResolution::NotDirect;
        };
        if provider_id.is_empty() || model_part.is_empty() {
            return V3DirectModelResolution::NotDirect;
        }
        let Some(provider) = self
            .providers
            .get(provider_id)
            .filter(|provider| provider.enabled)
        else {
            return V3DirectModelResolution::NotDirect;
        };
        match provider.models.values().find(|model| {
            model.id == model_part || model.aliases.iter().any(|alias| alias == model_part)
        }) {
            Some(model) => V3DirectModelResolution::Resolved {
                provider_id: provider_id.to_string(),
                model_id: model.id.clone(),
                model_capabilities: model.capabilities.clone(),
            },
            None => V3DirectModelResolution::NotDirect,
        }
    }
}

fn entry_protocol_endpoint_pattern_matches(pattern: &str, endpoint_path: &str) -> bool {
    if pattern == endpoint_path {
        return true;
    }
    pattern == "/v1beta/models/:model/generateContent"
        && endpoint_path
            .strip_prefix("/v1beta/models/")
            .is_some_and(|tail| {
                [
                    "/generateContent",
                    ":generateContent",
                    ":streamGenerateContent",
                ]
                .iter()
                .any(|action| {
                    tail.strip_suffix(action).is_some_and(|model| {
                        !model.is_empty() && !model.contains('/') && !model.contains(':')
                    })
                })
            })
}

/// Manifest projection shares the authoring shape; the compiler validates and
/// normalizes it in place instead of mirroring every field.
pub type V3EntryProtocolBindingManifest = V3EntryProtocolBindingAuthoringConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3HubResourceManifest {
    pub resource_id: String,
    pub kind: V3HubResourceKind,
    pub scope: V3HubResourceScope,
    pub may_enter_provider_body: bool,
    pub may_enter_client_body: bool,
}

pub type V3HubHookManifest = V3HubHookAuthoringConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ServerManifest {
    pub id: String,
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub routing_group: String,
    pub endpoints: Vec<String>,
    pub features: BTreeMap<String, bool>,
    pub execution: Option<V3ServerExecutionManifest>,
    pub http_sse_keepalive_ms: u64,
    /// 对外 /v1/models 暴露白名单（visible_id）；空 = 全量暴露。
    pub expose_models: Vec<String>,
    pub direct_model_backup_to_default: bool,
    pub provider_priority_schedule: V3ProviderPriorityScheduleAuthoringConfig,
    pub routing_policy: V3ServerRoutingPolicyManifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ServerExecutionManifest {
    pub allowed_modes: Vec<String>,
    pub allowed_invocation_sources: Vec<String>,
    pub allowed_transports: Vec<String>,
    pub attempt_store: V3AttemptStorePolicyManifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderManifest {
    pub id: String,
    pub enabled: bool,
    /// Derived projection of the selected default interface for legacy
    /// scalar consumers. Multi-interface providers populate `interfaces`;
    /// this scalar is not a second source of truth.
    pub provider_type: String,
    /// Derived projection of the selected default interface for legacy
    /// scalar consumers.
    pub base_url: String,
    /// Canonical per-interface protocol/endpoint/transport manifest.
    pub interfaces: BTreeMap<String, V3ProviderInterfaceManifest>,
    /// Derived projection of the selected default interface for legacy
    /// scalar consumers.
    pub responses: Option<V3ProviderResponsesAuthoringConfig>,
    pub default_model: String,
    pub auth: V3ProviderAuthManifest,
    pub account_rotation: Option<V3ProviderAccountRotation>,
    pub models: BTreeMap<String, V3ProviderModelManifest>,
    pub concurrency: Option<V3ProviderConcurrencyAuthoringConfig>,
    pub health: Option<V3ProviderHealthAuthoringConfig>,
    pub provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig,
    pub reasoning_effort: Option<V3ReasoningEffort>,
    pub compatibility_profile: Option<String>,
    pub features: BTreeMap<String, bool>,
    /// Declares a provider served on this machine. Only such a provider may
    /// exceed the remote first-byte budget.
    pub local: bool,
    pub supply_kind: V3ProviderSupplyKind,
    pub cache_stable: bool,
    /// Provider 请求建立和非流式 body 的超时（毫秒）。
    pub request_timeout_ms: u64,
    /// provider SSE 首帧/帧间隔超时（毫秒）；None = 默认 30s。
    pub sse_first_frame_timeout_ms: Option<u64>,
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderInterfaceManifest {
    pub id: String,
    pub enabled: bool,
    pub provider_type: String,
    pub base_url: String,
    pub responses: Option<V3ProviderResponsesAuthoringConfig>,
    pub compatibility_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderModelManifest {
    pub id: String,
    pub wire_name: String,
    pub aliases: Vec<String>,
    pub capabilities: Vec<String>,
    pub web_search_execution_mode: V3WebSearchExecutionMode,
    pub supports_streaming: bool,
    pub supports_thinking: bool,
    pub thinking: Option<String>,
    pub max_tokens: Option<u64>,
    pub max_context_tokens: Option<u64>,
    pub context_token_estimate_scale_bps: u64,
    pub exclude_at_estimated_turns: Option<std::num::NonZeroU64>,
    pub features: BTreeMap<String, bool>,
    pub availability: Option<crate::V3ProviderModelAvailabilityAuthoringConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ForwarderManifest {
    pub id: String,
    pub enabled: bool,
    pub model: String,
    pub aliases: Vec<String>,
    pub selection: V3SelectionPolicy,
    pub targets: Vec<V3ForwarderTargetManifest>,
    pub features: BTreeMap<String, bool>,
}

pub type V3ForwarderTargetManifest = V3ForwarderTargetAuthoringConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3DebugManifest {
    pub log_console: bool,
    pub log_file: Option<String>,
    /// 独立的 stage-3 出站投影丢弃日志路径（append-only JSONL）。
    pub projection_drop_log_file: Option<String>,
    pub snapshots: bool,
    pub codex_samples: bool,
    pub snapshot_stages: Option<String>,
    pub snapshot_direct: bool,
    pub dry_run: bool,
    pub retention: BTreeMap<String, u64>,
    /// 内部运行时授权（非用户配置面）：显式 `--snap`/`--snap-stages` 时置位，
    /// 关闭 internal `[debug_samples] error_samples_only` 的默认只落错误样本策略，
    /// 允许全量样本落盘。仅 lifecycle 在内存中设置，不写回用户 TOML。
    pub full_codex_sampling: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ErrorManifest {
    pub policies: BTreeMap<String, V3ErrorPolicyManifest>,
    pub provider_error_action_policy: Vec<V3ProviderErrorActionPolicyManifest>,
    pub provider_error_default_path: Vec<V3ProviderDispositionStepManifest>,
}

pub type V3AdminWebuiManifest = V3AdminWebuiAuthoringConfig;

pub type V3ErrorPolicyManifest = V3ErrorPolicyAuthoringConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderErrorActionPolicyManifest {
    pub policy_id: String,
    pub scope: V3ProviderErrorPolicyScopeManifest,
    pub matcher: V3ProviderErrorMatcherManifest,
    pub action: V3ProviderErrorActionManifest,
    pub path: Vec<V3ProviderDispositionStepManifest>,
}

/// Manifest step shares the authoring shape; compilation validates in place.
pub type V3ProviderDispositionStepManifest = V3ProviderDispositionStepAuthoringConfig;

pub type V3ProviderErrorPolicyScopeManifest = V3ProviderErrorPolicyScopeAuthoringConfig;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct V3ProviderErrorMatcherManifest {
    pub http_status: Option<u16>,
    pub provider_code: Option<String>,
    pub provider_type_code: Option<String>,
    pub terminal_status: Option<String>,
    pub finish_reason: Option<String>,
    pub usage_total_tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub choices_count: Option<usize>,
    pub has_valid_model_output: Option<bool>,
    pub content_contains_any: Vec<String>,
}

pub type V3ProviderErrorActionManifest = V3ProviderErrorActionAuthoringConfig;

fn default_true() -> bool {
    true
}

fn default_hub_v1_skeleton() -> String {
    "hub_v1".to_string()
}

fn default_all_entry_protocols() -> Vec<String> {
    vec![
        "responses".to_string(),
        "anthropic".to_string(),
        "gemini".to_string(),
        "openai_chat".to_string(),
    ]
}

mod route_manifest;

pub use route_manifest::{
    V3RouteActionManifest, V3RouteConditionManifest, V3RouteGroupManifest, V3RoutePolicyManifest,
    V3RoutePoolManifest, V3RoutePoolMatchManifest, V3RoutePoolTargetManifest,
};
