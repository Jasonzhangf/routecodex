//! provider 级冷却的复活探针状态（provider-responses crate 内部）。
//!
//! 冷却到期后后台 probe 循环消费 `V3ProviderHealthStore` 的 probe API；
//! 类型与 key 构造保持独立模块，避免 health.rs 超过文件尺寸门限。

use std::collections::BTreeMap;

/// 首次复活探针间隔（probe backoff ladder 第 0 档：5s）。
/// 重启只重置 probe 历史，下一次冷却仍从 5s 档开始。
pub const V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS: u64 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct V3ProviderCooldownProbeKey {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
}

#[derive(Debug, Clone)]
#[cfg_attr(any(test, feature = "test-health-observer"), derive(PartialEq, Eq))]
pub struct V3ProviderCooldownProbeState {
    /// Cause of this cooldown, independent of subsequent failure history. A
    /// `RateLimit` cause marks a bounded 429 hold: the identity auto-releases
    /// when `blocked_until_ms` passes and is released early by real success.
    pub cooldown_cause: Option<crate::global_cooldown::V3ProviderCooldownFailureClass>,
    pub blocked_until_ms: Option<u64>,
    pub next_probe_at_ms: Option<u64>,
    pub probe_interval_ms: u64,
    /// Configured maximum cadence. `None` uses the bounded ladder.
    pub max_probe_interval_ms: Option<u64>,
    pub probe_failure_count: u8,
    /// Long cadence is reserved for repeated 401/402/403/503 style failures.
    pub long_probe_backoff: bool,
    pub observed_attempts: u32,
    pub observed_failures: u32,
    pub recovery_ewma_ms: Option<u64>,
    pub cooldown_started_at_ms: u64,
    pub(crate) active_probe: Option<crate::key_health::V3ProbeAcquisitionId>,
    pub probe_model_id: Option<String>,
    /// Advisory recovery probe (per-provider `health.advisory_probe`). A
    /// scheduled or in-flight probe is never an availability decision: only the
    /// real `blocked_until_ms` window may exclude the identity, and probe
    /// failures never advance the ladder.
    pub advisory_probe: bool,
    /// True when added via manual operator/admin cooldown hold (`cooldown-pool/add`),
    /// which must not be bypassed by automatic cooldown revival.
    pub manual_hold: bool,
    /// True when recovery requires an exclusive business trial (Stage 2 / manual);
    /// false when timer-only expiry restores routing directly (Stage 1 30m / 15s 429).
    pub requires_business_trial: bool,
}

pub fn provider_cooldown_probe_key_for_interface(
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> V3ProviderCooldownProbeKey {
    V3ProviderCooldownProbeKey {
        provider_id: provider_id.to_string(),
        interface_id: interface_id.to_string(),
        auth_alias: auth_alias.map(str::to_string),
        model_id: model_id.map(str::to_string),
    }
}

pub(crate) fn resolve_provider_cooldown_probe_key_for_interface(
    probes: &BTreeMap<V3ProviderCooldownProbeKey, V3ProviderCooldownProbeState>,
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> V3ProviderCooldownProbeKey {
    let exact =
        provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, model_id);
    if probes.contains_key(&exact) {
        return exact;
    }
    if model_id.is_some() {
        let auth_key =
            provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, None);
        if probes.contains_key(&auth_key) {
            return auth_key;
        }
    }
    exact
}
