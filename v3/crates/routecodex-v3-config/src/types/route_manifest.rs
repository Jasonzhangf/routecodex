use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RouteGroupManifest {
    pub id: String,
    pub pools: BTreeMap<String, V3RoutePoolManifest>,
    pub compact_route_object: Option<String>,
    pub route_policies: Vec<V3RoutePolicyManifest>,
    pub features: BTreeMap<String, bool>,
}

/// Route policy/condition/action manifests share the authoring shape; the
/// compiler validates and normalizes them in place.
pub type V3RoutePolicyManifest = V3RoutePolicyAuthoringConfig;
pub type V3RouteConditionManifest = V3RouteConditionAuthoringConfig;
pub type V3RouteActionManifest = V3RouteActionAuthoringConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RoutePoolManifest {
    pub id: String,
    pub selection: V3SelectionPolicy,
    pub active_keys: Option<crate::V3ActiveKeyPolicy>,
    pub route_object: Option<String>,
    pub match_rule: Option<V3RoutePoolMatchManifest>,
    pub targets: Vec<V3RoutePoolTargetManifest>,
    pub features: BTreeMap<String, bool>,
}

impl V3RouteGroupManifest {
    pub fn route_pool_for_object(&self, route_object: &str) -> Option<&str> {
        self.pools.values().find_map(|pool| {
            (pool.route_object.as_deref() == Some(route_object)).then_some(pool.id.as_str())
        })
    }

    pub fn compact_route_pool(&self) -> Option<&str> {
        self.compact_route_object
            .as_deref()
            .and_then(|route_object| self.route_pool_for_object(route_object))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RoutePoolMatchManifest {
    pub precedence: i32,
    pub entry_protocol: Option<String>,
    pub models: Vec<String>,
    pub required_capabilities: Vec<String>,
    pub min_input_tokens: Option<u64>,
    pub max_input_tokens: Option<u64>,
}

pub type V3RoutePoolTargetManifest = V3RoutePoolTargetAuthoringConfig;
