//! Canonical four-layer routing topology projection for Server, Admin, and WebUI.

use crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth;
use routecodex_v3_config::{V3Config05ManifestPublished, V3RouteTargetKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3RoutingTopologyProjection {
    pub server_id: String,
    pub port: u16,
    pub routing_group: String,
    pub now_ms: u64,
    pub overflow_tiers: Vec<String>,
    pub pools: Vec<V3RoutingPoolSummary>,
    pub cooldown_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3RoutingPoolSummary {
    pub pool_id: String,
    pub tier: String,
    pub targets: Vec<V3RoutingTargetNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3RoutingTargetNode {
    pub provider_id: String,
    pub interface_id: String,
    pub model_id: String,
    pub key_alias: String,
    pub priority: i32,
    pub routable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub in_flight: usize,
    pub cooldown_remaining_ms: Option<i64>,
    pub self_healed_paths: Vec<String>,
}

/// Projects the listener's compiled route group, health cooldown pool, in-flight
/// tracker, and learned compatibility self-heal cache into one canonical topology.
pub fn project_v3_routing_topology(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    health: &V3ProviderFailureRuntimeHealth,
    now_ms: u64,
) -> Option<V3RoutingTopologyProjection> {
    project_v3_routing_topology_with_active_keys(manifest, server_id, health, None, now_ms)
}

pub fn project_v3_routing_topology_with_active_keys(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    health: &V3ProviderFailureRuntimeHealth,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    now_ms: u64,
) -> Option<V3RoutingTopologyProjection> {
    let server = manifest.servers.get(server_id)?;
    let group = manifest.route_groups.get(&server.routing_group)?;

    let mut cooldown_by_identity: BTreeMap<(String, String, Option<String>, String), i64> =
        BTreeMap::new();
    for entry in health.store().cooldown_entries(now_ms) {
        let key = (
            entry.provider_id,
            entry.interface_id,
            entry.model_id,
            entry.auth_alias.unwrap_or_default(),
        );
        if let Some(remaining) = entry.remaining_ms {
            cooldown_by_identity
                .entry(key)
                .and_modify(|existing| *existing = (*existing).max(remaining))
                .or_insert(remaining);
        }
    }

    let learned_by_model = collect_learned_paths_for_server(health, server_id);

    let mut pools = Vec::new();
    let mut cooldown_count = 0usize;
    for (pool_id, pool) in &group.pools {
        let tier = if pool_id == "default" {
            "default".to_string()
        } else {
            "classification".to_string()
        };
        let mut targets = Vec::new();
        for target in &pool.targets {
            if target.kind != V3RouteTargetKind::ProviderModel {
                continue;
            }
            let provider_id = target.provider.clone().unwrap_or_default();
            let model_id = target.model.clone().unwrap_or_default();
            let key_alias = target.key.clone().unwrap_or_else(|| {
                manifest
                    .providers
                    .get(&provider_id)
                    .and_then(|p| p.auth.entries.first())
                    .map(|entry| entry.alias.clone())
                    .unwrap_or_default()
            });
            let interface_id = target
                .interface
                .clone()
                .unwrap_or_else(|| "default".to_string());
            let cooldown_remaining_ms = cooldown_by_identity
                .get(&(
                    provider_id.clone(),
                    interface_id.clone(),
                    Some(model_id.clone()),
                    key_alias.clone(),
                ))
                .or_else(|| {
                    cooldown_by_identity.get(&(
                        provider_id.clone(),
                        interface_id.clone(),
                        None,
                        key_alias.clone(),
                    ))
                })
                .copied();
            let (facts, verdict) = routecodex_v3_target::collect_v3_topology_target_live_facts(
                routecodex_v3_target::V3TopologyTargetFactInput {
                    manifest,
                    listener_id: server_id,
                    routing_group_id: &server.routing_group,
                    pool_id,
                    pool_has_active_keys: pool.active_keys.is_some(),
                    target,
                },
                health,
                active_keys,
                now_ms,
            );
            let in_flight = facts.in_flight;
            let routable = verdict == routecodex_v3_target::V3CandidateEligibilityVerdict::Eligible;
            let blocked_reason = match verdict {
                routecodex_v3_target::V3CandidateEligibilityVerdict::Eligible => None,
                routecodex_v3_target::V3CandidateEligibilityVerdict::ProviderDisabled => {
                    Some("provider_disabled".to_string())
                }
                routecodex_v3_target::V3CandidateEligibilityVerdict::AccountRotationNotCurrent => {
                    Some("account_rotation_not_current".to_string())
                }
                routecodex_v3_target::V3CandidateEligibilityVerdict::ActivePoolUnselectable => {
                    Some("active_pool_unselectable".to_string())
                }
                routecodex_v3_target::V3CandidateEligibilityVerdict::AvailabilityInactive => {
                    Some("availability_inactive".to_string())
                }
                routecodex_v3_target::V3CandidateEligibilityVerdict::ConcurrencySaturated => {
                    Some("concurrency_saturated".to_string())
                }
                routecodex_v3_target::V3CandidateEligibilityVerdict::HealthBlocked => {
                    Some("health_blocked".to_string())
                }
                other => Some(format!("{other:?}")),
            };
            if cooldown_remaining_ms.is_some() {
                cooldown_count = cooldown_count.saturating_add(1);
            }
            let self_healed_paths = learned_by_model
                .get(&(provider_id.clone(), model_id.clone()))
                .map(|paths| paths.iter().cloned().collect())
                .unwrap_or_default();
            targets.push(V3RoutingTargetNode {
                provider_id,
                interface_id,
                model_id,
                key_alias,
                priority: target.priority.unwrap_or(0),
                routable,
                blocked_reason,
                in_flight,
                cooldown_remaining_ms,
                self_healed_paths,
            });
        }
        pools.push(V3RoutingPoolSummary {
            pool_id: pool_id.clone(),
            tier,
            targets,
        });
    }

    Some(V3RoutingTopologyProjection {
        server_id: server_id.to_string(),
        port: server.port,
        routing_group: server.routing_group.clone(),
        now_ms,
        overflow_tiers: vec![
            "classification".to_string(),
            "default".to_string(),
            "cooldown".to_string(),
        ],
        pools,
        cooldown_count,
    })
}

fn collect_learned_paths_for_server(
    health: &V3ProviderFailureRuntimeHealth,
    server_id: &str,
) -> BTreeMap<(String, String), BTreeSet<String>> {
    let mut out: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let Ok(map) = health.learned_compat.lock() else {
        return out;
    };
    let prefix = format!("{server_id}:");
    for (listener_key, denylist) in map.iter() {
        if listener_key != server_id && !listener_key.starts_with(&prefix) {
            continue;
        }
        for ((provider, model), paths) in denylist_snapshot(denylist) {
            out.entry((provider, model)).or_default().extend(paths);
        }
    }
    out
}

fn denylist_snapshot(
    denylist: &provider_compat_core::LearnedCompatDenylist,
) -> Vec<((String, String), Vec<String>)> {
    denylist.snapshot_paths()
}

#[cfg(test)]
mod tests {
    use super::project_v3_routing_topology;
    use crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth;
    use provider_compat_core::{CompatPath, LearnedCompatDenylist};
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn projects_classification_default_and_self_heal_badges() {
        let toml = r#"
version = 3
[servers.main]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
endpoints = ["responses"]
[providers.alpha]
type = "responses"
base_url = "http://127.0.0.1:9001/v1"
default_model = "m1"
auth = { type = "api_key", entries = [{ alias = "k1", env = "TEST_KEY" }] }
[providers.alpha.models.m1]
wire_name = "m1"
[route_groups.default.pools.thinking]
match = { precedence = 1, models = ["m1"] }
targets = [{ kind = "provider_model", provider = "alpha", model = "m1", key = "k1", priority = 1 }]
[route_groups.default.pools.default]
targets = [{ kind = "provider_model", provider = "alpha", model = "m1", key = "k1", priority = 2 }]
"#;
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(toml).unwrap()).unwrap();
        let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
        let denylist = Arc::new(LearnedCompatDenylist::default());
        denylist.learn(
            "alpha",
            "m1",
            &CompatPath::new("/metadata/optional").unwrap(),
            &json!({"metadata":{"optional":true}}),
        );
        health
            .learned_compat
            .lock()
            .unwrap()
            .insert("main:Some((4444, 1))".to_string(), denylist);

        let projection = project_v3_routing_topology(&manifest, "main", &health, 1_000).unwrap();
        assert_eq!(
            projection.overflow_tiers,
            vec!["classification", "default", "cooldown"]
        );
        assert_eq!(projection.pools.len(), 2);
        assert_eq!(
            projection.pools[0].targets[0].self_healed_paths,
            vec!["/metadata/optional"]
        );
    }
}
