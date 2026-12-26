// feature_id: v3.admin_api
//! Single-source metadata for provider probe stages and patrol bounds.

use serde::Serialize;

pub const STAGE_L1: &str = "l1_contract";
pub const STAGE_L2: &str = "l2_reachability_auth";
pub const STAGE_L3: &str = "l3_semantic";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PatrolMetadata {
    pub min_tick_ms: u64,
    pub max_tick_ms: u64,
    pub idle_tick_ms: u64,
    pub default_interval_secs: u64,
    pub min_interval_secs: u64,
    pub max_interval_secs: u64,
    pub default_result_limit: usize,
    pub max_result_limit: usize,
}

// @table:decisions object=ProviderProbeStage module=provider-probe
pub const PROBE_STAGES: &[(&str, &str, bool)] = &[
    (STAGE_L1, "L1 contract (offline candidate validation)", true),
    (STAGE_L2, "L2 reachability + auth", true),
    (STAGE_L3, "L3 runtime HTTP 2xx", true),
];

pub fn probe_metadata_json() -> serde_json::Value {
    let stages: Vec<_> = PROBE_STAGES
        .iter()
        .map(|(id, label, default_selected)| {
            serde_json::json!({ "id": id, "label": label, "default_selected": default_selected })
        })
        .collect();
    serde_json::json!({ "stages": stages })
}

pub const PATROL_METADATA: PatrolMetadata = PatrolMetadata {
    min_tick_ms: 1_000,
    max_tick_ms: 30_000,
    idle_tick_ms: 15_000,
    default_interval_secs: 300,
    min_interval_secs: 30,
    max_interval_secs: 86_400,
    default_result_limit: 50,
    max_result_limit: 500,
};
