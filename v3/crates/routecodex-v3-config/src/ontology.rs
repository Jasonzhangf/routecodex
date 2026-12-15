//! Canonical code-state Ontology for RouteCodex V3 control-plane objects,
//! authority stores, and write-time cardinality invariants (`pipeline_runtime 0.4.0`).

use pipeline_runtime::ontology::{
    bind_chips, BoundRelation, Chip, CompiledChain, Effect, ObjectRule, Ontology, RelationRule,
};
use serde_json::{json, Value};
use std::ops::ControlFlow::{self, Break, Continue};
use std::sync::OnceLock;

// @table:objects module=routecodex-v3
pub const OBJECTS: &[ObjectRule] = &[
    ObjectRule::new(
        "Listener",
        "server_id",
        "routecodex-v3-server::V3ServerAggregateHandle",
        "/api/routes/active-keys",
        "routecodex-v3-server",
        true,
    ),
    ObjectRule::new(
        "RoutingGroup",
        "routing_group",
        "V3Config05ManifestPublished::route_groups",
        "/v1/models",
        "routecodex-v3-config",
        false,
    ),
    ObjectRule::new(
        "RoutePool",
        "pool_id",
        "V3RouteGroupManifest::pools",
        "V3VirtualRouter::resolve_route_pool_plan",
        "routecodex-v3-virtual-router",
        false,
    ),
    ObjectRule::new(
        "Provider",
        "provider_id",
        "V3Config05ManifestPublished::providers",
        "V3Target09CandidateSetExpanded",
        "routecodex-v3-config",
        false,
    ),
    ObjectRule::new(
        "HealthIdentity",
        "complete_health_key",
        "V3ProviderHealthStore::adaptive_history",
        "V3ProviderSchedulingReader",
        "routecodex-v3-provider-responses",
        true,
    ),
    ObjectRule::new(
        "CooldownEpisode",
        "cooldown_probe_key",
        "V3ProviderHealthStore::provider_cooldown_probes",
        "V3ProviderAvailabilityReader",
        "routecodex-v3-provider-responses",
        true,
    ),
    ObjectRule::new(
        "RecoveryTrialPermit",
        "acquisition_id",
        "V3ProviderCooldownProbeState::active_probe",
        "V3ProviderHealthProbePermit",
        "routecodex-v3-provider-responses",
        true,
    ),
    ObjectRule::new(
        "ActiveKeyPool",
        "active_pool_key",
        "V3ActiveKeySelectionState",
        "/_routecodex/selection/active-keys",
        "routecodex-v3-target",
        true,
    ),
    ObjectRule::new(
        "RequestExecution",
        "request_id",
        "V3MetadataCenterControl",
        "V3RequestExecutionDriver",
        "routecodex-v3-runtime",
        true,
    ),
    ObjectRule::new(
        "ProviderAttempt",
        "attempt_id",
        "V3MetadataCenterControl::attempt_id",
        "V3RuntimeProviderFailureObservation",
        "routecodex-v3-runtime",
        true,
    ),
    ObjectRule::new(
        "RefillBudget",
        "refill_request_id",
        "V3RefillChainState",
        "V3RefillOpContext",
        "routecodex-v3-runtime",
        true,
    ),
    ObjectRule::new(
        "ErrorSettlement",
        "execution_id",
        "v3.error.settle",
        "V3Error06ClientProjected",
        "routecodex-v3-runtime",
        true,
    ),
];

// @table:relations module=routecodex-v3
pub const RELATIONS: &[RelationRule] = &[
    RelationRule {
        from: "Listener",
        relation: "binds_group",
        to: "RoutingGroup",
        cardinality: "1..1",
        direction: "forward",
    },
    RelationRule {
        from: "RoutingGroup",
        relation: "contains_pool",
        to: "RoutePool",
        cardinality: "1..*",
        direction: "downward",
    },
    RelationRule {
        from: "RoutePool",
        relation: "targets_provider",
        to: "Provider",
        cardinality: "0..*",
        direction: "forward",
    },
    RelationRule {
        from: "Listener",
        relation: "scopes_health",
        to: "HealthIdentity",
        cardinality: "0..*",
        direction: "downward",
    },
    RelationRule {
        from: "Listener",
        relation: "scopes_active_pool",
        to: "ActiveKeyPool",
        cardinality: "0..*",
        direction: "downward",
    },
    RelationRule {
        from: "HealthIdentity",
        relation: "enters_cooldown",
        to: "CooldownEpisode",
        cardinality: "0..1",
        direction: "downward",
    },
    RelationRule {
        from: "CooldownEpisode",
        relation: "allows_trial",
        to: "RecoveryTrialPermit",
        cardinality: "0..1",
        direction: "downward",
    },
    RelationRule {
        from: "RequestExecution",
        relation: "runs_attempt",
        to: "ProviderAttempt",
        cardinality: "0..*",
        direction: "downward",
    },
    RelationRule {
        from: "RequestExecution",
        relation: "active_attempt",
        to: "ProviderAttempt",
        cardinality: "0..1",
        direction: "downward",
    },
    RelationRule {
        from: "RequestExecution",
        relation: "excludes_provider",
        to: "Provider",
        cardinality: "0..*",
        direction: "downward",
    },
    RelationRule {
        from: "RequestExecution",
        relation: "consumes_refill",
        to: "RefillBudget",
        cardinality: "0..1",
        direction: "downward",
    },
    RelationRule {
        from: "ProviderAttempt",
        relation: "settles_error",
        to: "ErrorSettlement",
        cardinality: "0..1",
        direction: "downward",
    },
];

pub fn v3_ontology() -> Result<&'static Ontology<'static>, &'static str> {
    static MODEL: OnceLock<Result<Ontology<'static>, &'static str>> = OnceLock::new();
    MODEL
        .get_or_init(|| Ontology::load(OBJECTS, RELATIONS))
        .as_ref()
        .map_err(|error| *error)
}

pub fn bind_v3_relation(
    from: &'static str,
    relation: &'static str,
    to: &'static str,
    direction: &'static str,
) -> Result<BoundRelation<'static>, &'static str> {
    v3_ontology()?.relation(from, relation, to)?.bind(direction)
}

pub fn check_cooldown_trial_permit_count(post_count: usize) -> Result<(), &'static str> {
    bind_v3_relation(
        "CooldownEpisode",
        "allows_trial",
        "RecoveryTrialPermit",
        "downward",
    )?
    .check_count(post_count)
}

pub fn check_health_cooldown_episode_count(post_count: usize) -> Result<(), &'static str> {
    bind_v3_relation(
        "HealthIdentity",
        "enters_cooldown",
        "CooldownEpisode",
        "downward",
    )?
    .check_count(post_count)
}

pub fn check_request_active_attempt_count(post_count: usize) -> Result<(), &'static str> {
    bind_v3_relation(
        "RequestExecution",
        "active_attempt",
        "ProviderAttempt",
        "downward",
    )?
    .check_count(post_count)
}

pub fn check_request_refill_budget_count(post_count: usize) -> Result<(), &'static str> {
    bind_v3_relation(
        "RequestExecution",
        "consumes_refill",
        "RefillBudget",
        "downward",
    )?
    .check_count(post_count)
}

pub fn check_request_excluded_provider_count(post_count: usize) -> Result<(), &'static str> {
    bind_v3_relation(
        "RequestExecution",
        "excludes_provider",
        "Provider",
        "downward",
    )?
    .check_count(post_count)
}

pub fn check_attempt_error_settlement_count(post_count: usize) -> Result<(), &'static str> {
    bind_v3_relation(
        "ProviderAttempt",
        "settles_error",
        "ErrorSettlement",
        "downward",
    )?
    .check_count(post_count)
}

pub enum OntologyVerifyState {
    Request,
    Loaded(&'static Ontology<'static>),
    RelationsVerified { objects: usize, relations: usize },
}

type OntologyVerifyChain = CompiledChain<(), OntologyVerifyState, Value, 3>;

fn chip_load_ontology(
    _: &(),
    state: OntologyVerifyState,
) -> Result<ControlFlow<Value, OntologyVerifyState>, String> {
    let OntologyVerifyState::Request = state else {
        return Err("ONTOLOGY_VERIFY_INVALID_STEP_ORDER".into());
    };
    let model = v3_ontology().map_err(str::to_owned)?;
    Ok(Continue(OntologyVerifyState::Loaded(model)))
}

fn chip_verify_critical_relations(
    _: &(),
    state: OntologyVerifyState,
) -> Result<ControlFlow<Value, OntologyVerifyState>, String> {
    let OntologyVerifyState::Loaded(model) = state else {
        return Err("ONTOLOGY_VERIFY_INVALID_STEP_ORDER".into());
    };
    for rule in OBJECTS {
        model.object(rule.object).map_err(str::to_owned)?;
    }
    for rel in RELATIONS {
        model
            .relation(rel.from, rel.relation, rel.to)
            .map_err(str::to_owned)?
            .bind(rel.direction)
            .map_err(str::to_owned)?;
    }
    check_cooldown_trial_permit_count(1).map_err(str::to_owned)?;
    check_health_cooldown_episode_count(1).map_err(str::to_owned)?;
    check_request_active_attempt_count(1).map_err(str::to_owned)?;
    check_request_refill_budget_count(1).map_err(str::to_owned)?;
    check_request_excluded_provider_count(2).map_err(str::to_owned)?;
    check_attempt_error_settlement_count(1).map_err(str::to_owned)?;
    Ok(Continue(OntologyVerifyState::RelationsVerified {
        objects: OBJECTS.len(),
        relations: RELATIONS.len(),
    }))
}

fn chip_emit_ontology_summary(
    _: &(),
    state: OntologyVerifyState,
) -> Result<ControlFlow<Value, OntologyVerifyState>, String> {
    let OntologyVerifyState::RelationsVerified { objects, relations } = state else {
        return Err("ONTOLOGY_VERIFY_INVALID_STEP_ORDER".into());
    };
    Ok(Break(json!({
        "status": "ok",
        "graph_id": "routecodex.v3.ontology.verify",
        "objects": objects,
        "relations": relations,
    })))
}

pub fn v3_ontology_verify_chain() -> Result<&'static OntologyVerifyChain, String> {
    static CHAIN: OnceLock<Result<OntologyVerifyChain, String>> = OnceLock::new();
    CHAIN
        .get_or_init(|| {
            bind_chips(
                "routecodex.v3.ontology.verify",
                "verify-request",
                "verify-receipt",
                [
                    Chip::new(
                        "load_ontology_tables",
                        "verify-request",
                        "ontology-loaded",
                        Effect::Pure,
                        chip_load_ontology,
                    ),
                    Chip::new(
                        "verify_critical_relations",
                        "ontology-loaded",
                        "relations-verified",
                        Effect::Pure,
                        chip_verify_critical_relations,
                    ),
                    Chip::new(
                        "emit_ontology_summary",
                        "relations-verified",
                        "verify-receipt",
                        Effect::Pure,
                        chip_emit_ontology_summary,
                    ),
                ],
            )
            .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub fn run_v3_ontology_verify() -> Result<Value, String> {
    v3_ontology_verify_chain()?.run(&(), OntologyVerifyState::Request)
}

pub fn v3_ontology_inspect_snapshot() -> Result<Value, String> {
    let chain = v3_ontology_verify_chain()?;
    let receipt = chain.run(&(), OntologyVerifyState::Request)?;
    let chip_effects: Vec<Value> = chain
        .graph()
        .nodes
        .iter()
        .map(|node| {
            json!({
                "id": node.id,
                "effect": format!("{:?}", chain.effect(&node.id).unwrap_or(Effect::Pure)),
            })
        })
        .collect();
    Ok(json!({
        "receipt": receipt,
        "objects": OBJECTS.iter().map(|o| json!({
            "object": o.object,
            "id_field": o.id_field,
            "authority_store": o.authority_store,
            "derived_views": o.derived_views,
            "owner": o.owner,
            "stateful": o.stateful,
        })).collect::<Vec<_>>(),
        "relations": RELATIONS.iter().map(|r| json!({
            "from": r.from,
            "relation": r.relation,
            "to": r.to,
            "cardinality": r.cardinality,
            "direction": r.direction,
        })).collect::<Vec<_>>(),
        "write_guards": [
            {
                "guard": "check_cooldown_trial_permit_count",
                "relation": "CooldownEpisode -allows_trial-> RecoveryTrialPermit",
                "cardinality": "0..1",
                "authority": "routecodex-v3-provider-responses::health::probe_schedule",
            },
            {
                "guard": "check_health_cooldown_episode_count",
                "relation": "HealthIdentity -enters_cooldown-> CooldownEpisode",
                "cardinality": "0..1",
                "authority": "routecodex-v3-provider-responses::health::record_provider_failure_action_impl",
            },
            {
                "guard": "check_request_active_attempt_count",
                "relation": "RequestExecution -active_attempt-> ProviderAttempt",
                "cardinality": "0..1",
                "authority": "routecodex-v3-runtime::operation_runner::V3MetadataCenterControl::begin_attempt",
            },
            {
                "guard": "check_attempt_error_settlement_count",
                "relation": "ProviderAttempt -settles_error-> ErrorSettlement",
                "cardinality": "0..1",
                "authority": "routecodex-v3-runtime::operation_runner::V3MetadataCenterControl::settle_attempt_error",
            },
            {
                "guard": "check_request_refill_budget_count",
                "relation": "RequestExecution -consumes_refill-> RefillBudget",
                "cardinality": "0..1",
                "authority": "routecodex-v3-runtime::operation_runner::refill_fsm::evaluate_refill_round",
            },
            {
                "guard": "check_request_excluded_provider_count",
                "relation": "RequestExecution -excludes_provider-> Provider",
                "cardinality": "0..*",
                "authority": "routecodex-v3-runtime::execution_control::V3RequestExecutionControl::record_dispatched_provider_failure",
            },
        ],
        "verify_graph": {
            "id": chain.graph().id,
            "version": chain.graph().version,
            "chips": chip_effects,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_ontology_loads_all_declared_objects_and_enforces_single_flight_cardinalities() {
        let receipt = run_v3_ontology_verify().expect("canonical V3 ontology must verify");
        assert_eq!(receipt["status"], "ok");
        assert_eq!(receipt["objects"], OBJECTS.len());
        assert_eq!(receipt["relations"], RELATIONS.len());

        assert_eq!(check_cooldown_trial_permit_count(0), Ok(()));
        assert_eq!(check_cooldown_trial_permit_count(1), Ok(()));
        assert_eq!(
            check_cooldown_trial_permit_count(2),
            Err("ONTOLOGY_CARDINALITY_MISMATCH")
        );

        assert_eq!(check_health_cooldown_episode_count(0), Ok(()));
        assert_eq!(check_health_cooldown_episode_count(1), Ok(()));
        assert_eq!(
            check_health_cooldown_episode_count(2),
            Err("ONTOLOGY_CARDINALITY_MISMATCH")
        );

        assert_eq!(check_request_active_attempt_count(0), Ok(()));
        assert_eq!(check_request_active_attempt_count(1), Ok(()));
        assert_eq!(
            check_request_active_attempt_count(2),
            Err("ONTOLOGY_CARDINALITY_MISMATCH")
        );

        assert_eq!(check_request_refill_budget_count(0), Ok(()));
        assert_eq!(check_request_refill_budget_count(1), Ok(()));
        assert_eq!(
            check_request_refill_budget_count(2),
            Err("ONTOLOGY_CARDINALITY_MISMATCH")
        );

        assert_eq!(check_attempt_error_settlement_count(0), Ok(()));
        assert_eq!(check_attempt_error_settlement_count(1), Ok(()));
        assert_eq!(
            check_attempt_error_settlement_count(2),
            Err("ONTOLOGY_CARDINALITY_MISMATCH")
        );

        for excluded in 0..=4 {
            assert_eq!(check_request_excluded_provider_count(excluded), Ok(()));
        }
    }

    #[test]
    fn ontology_rejects_duplicate_object_declarations() {
        let duplicate = [
            ObjectRule::new(
                "Provider",
                "provider_id",
                "store-a",
                "-",
                "routecodex-v3-config",
                false,
            ),
            ObjectRule::new(
                "Provider",
                "provider_id",
                "store-b",
                "-",
                "routecodex-v3-config",
                false,
            ),
        ];
        assert_eq!(
            Ontology::load(&duplicate, &[]).err(),
            Some("TABLE_RULE_AMBIGUOUS")
        );
    }
}
