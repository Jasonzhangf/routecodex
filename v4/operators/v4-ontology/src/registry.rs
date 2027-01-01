// @chip:circuit-pure
//! Canonical RouteCodex V4 object, relation, and chip registries, plus the
//! `routecodex.v4.ontology.verify` composite verification circuit.

use crate::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use crate::sealed::SealedState;
use crate::states::{
    ConfigManifestAction, ConfigManifestEvent, ConfigManifestState, CONFIG_MANIFEST_TRANSITIONS,
};
use pipeline_runtime::ontology::{
    Chip, CompositeChip, Effect, ObjectRule, Ontology, RelationRule, StaticChain,
};
use pipeline_runtime::operators::{
    cmp,
    flag_lut::{FlagRow, Tagged, IS},
    fsm::TransitionRow,
    mux,
};
use serde_json::{json, Value};

// @table:objects id=v4.objects module=routecodex-v4
pub const OBJECTS: &[ObjectRule] = &[
    ObjectRule::new("ConfigManifest", "manifest_id", "config-store", "registry-view", "v4-config", true),
    ObjectRule::new("ServerSupervisor", "server_id", "supervisor-store", "status-view", "v4-lifecycle", true),
    ObjectRule::new("HandoffLease", "lease_id", "lease-store", "handoff-view", "v4-lifecycle", true),
    ObjectRule::new("WsSession", "session_id", "ws-session-store", "session-view", "v4-transport", true),
    ObjectRule::new("ProviderHealth", "provider_id", "health-store", "health-view", "v4-router", true),
    ObjectRule::new("ActiveKeySlot", "slot_id", "key-slot-store", "quota-view", "v4-router", true),
    ObjectRule::new("RequestExecution", "request_id", "execution-store", "trace-view", "v4-runtime", true),
    ObjectRule::new("ProviderAttempt", "attempt_id", "attempt-store", "attempt-view", "v4-transport", true),
    ObjectRule::new("ResponseDelivery", "delivery_id", "delivery-store", "stream-view", "v4-protocol", true),
    ObjectRule::new("ErrorSettlement", "error_id", "error-store", "error-view", "v4-error", true),
];

// @table:relations id=v4.relations module=routecodex-v4
pub const RELATIONS: &[RelationRule] = &[
    RelationRule { from: "ConfigManifest", relation: "provisions", to: "ServerSupervisor", cardinality: "1..*", direction: "downward" },
    RelationRule { from: "ConfigManifest", relation: "configures", to: "ProviderHealth", cardinality: "0..*", direction: "downward" },
    RelationRule { from: "ServerSupervisor", relation: "owns", to: "HandoffLease", cardinality: "0..1", direction: "downward" },
    RelationRule { from: "ServerSupervisor", relation: "hosts", to: "WsSession", cardinality: "0..*", direction: "downward" },
    RelationRule { from: "ServerSupervisor", relation: "admits", to: "RequestExecution", cardinality: "0..*", direction: "downward" },
    RelationRule { from: "WsSession", relation: "drives", to: "RequestExecution", cardinality: "0..*", direction: "downward" },
    RelationRule { from: "ProviderHealth", relation: "guards", to: "ActiveKeySlot", cardinality: "0..*", direction: "downward" },
    RelationRule { from: "RequestExecution", relation: "dispatches", to: "ProviderAttempt", cardinality: "0..*", direction: "downward" },
    RelationRule { from: "ActiveKeySlot", relation: "authorizes", to: "ProviderAttempt", cardinality: "0..1", direction: "downward" },
    RelationRule { from: "ProviderAttempt", relation: "produces", to: "ResponseDelivery", cardinality: "0..1", direction: "downward" },
    RelationRule { from: "ProviderAttempt", relation: "raises", to: "ErrorSettlement", cardinality: "0..1", direction: "downward" },
    RelationRule { from: "ErrorSettlement", relation: "recovers", to: "RequestExecution", cardinality: "0..1", direction: "upward" },
    RelationRule { from: "ResponseDelivery", relation: "settles", to: "RequestExecution", cardinality: "0..1", direction: "upward" },
];

/// Canonical registry entry for a RouteCodex V4 chip or composite circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipRegistryRow {
    pub chip_id: &'static str,
    pub tier: &'static str,
    pub cold_policy: &'static str,
    pub in_port: &'static str,
    pub out_port: &'static str,
    pub effect: &'static str,
    pub owner: &'static str,
    pub sealed_ref: &'static str,
}

impl ChipRegistryRow {
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        chip_id: &'static str, tier: &'static str, cold_policy: &'static str,
        in_port: &'static str, out_port: &'static str, effect: &'static str,
        owner: &'static str, sealed_ref: &'static str,
    ) -> Self {
        Self { chip_id, tier, cold_policy, in_port, out_port, effect, owner, sealed_ref }
    }
}

// @table:chips id=v4.chips module=routecodex-v4
pub const CHIP_REGISTRY: &[ChipRegistryRow] = &[
    ChipRegistryRow::new("routecodex.v4.l0.fsm_transition", "L0", "V4L0FsmTransitionPolicy", "fsm-state-event-port", "fsm-transition-out-port", "Pure", "v4-ontology", ""),
    ChipRegistryRow::new("routecodex.v4.l0.decide_flag_pla", "L0", "V4L0FlagPlaPolicy", "flag-vector-port", "flag-decision-port", "Pure", "v4-ontology", ""),
    ChipRegistryRow::new("routecodex.v4.ontology.verify", "L1", "V4OntologyVerifyColdPolicy", "ontology-verify-input", "ontology-verify-summary", "Pure", "v4-ontology", ""),
    ChipRegistryRow::new("routecodex.v4.config.publish", "L1", "V4ConfigPublishColdPolicy", "config-raw-source", "config-manifest-result", "Pure", "v4-config", ""),
    ChipRegistryRow::new("routecodex.v4.config.auth_adjudicate", "L1", "V4ConfigAuthColdPolicy", "auth-entry-facts", "auth-admission-verdict", "Pure", "v4-config", ""),
    ChipRegistryRow::new("routecodex.v4.router.select_target", "L1", "V4RouterSelectColdPolicy", "route-select-input", "route-select-outcome", "Pure", "v4-router", ""),
    ChipRegistryRow::new("routecodex.v4.error.adjudicate", "L1", "V4ErrorAdjudicateColdPolicy", "error-source-facts", "error-settlement-outcome", "Pure", "v4-error", ""),
    ChipRegistryRow::new("routecodex.v4.protocol.settle_response", "L1", "V4ProtocolSettleColdPolicy", "raw-response-input", "delivery-settlement-outcome", "Pure", "v4-protocol", ""),
    ChipRegistryRow::new("routecodex.v4.protocol.project_request", "L1", "V4ProtocolProjectColdPolicy", "request-project-input", "request-project-output", "Pure", "v4-protocol", ""),
    ChipRegistryRow::new("routecodex.v4.protocol.harvest_tools", "L1", "V4ProtocolHarvestColdPolicy", "tool-harvest-input", "tool-harvest-output", "Pure", "v4-protocol", ""),
    ChipRegistryRow::new("routecodex.v4.compat.apply", "L1", "V4CompatApplyColdPolicy", "compat-apply-input", "compat-apply-output", "Pure", "v4-compat", ""),
    ChipRegistryRow::new("routecodex.v4.lifecycle.step", "L1", "V4LifecycleStepColdPolicy", "lifecycle-step-input", "lifecycle-step-output", "Pure", "v4-lifecycle", ""),
    ChipRegistryRow::new("routecodex.v4.config.synthesize_default_pool", "L1", "V4DefaultPoolSynthColdPolicy", "route-pools-facts", "default-pool-verdict", "Pure", "v4-config", ""),
    ChipRegistryRow::new("routecodex.v4.router.classify_route", "L1", "V4RouteClassifyColdPolicy", "route-classify-input", "route-classify-output", "Pure", "v4-router", ""),
    ChipRegistryRow::new("routecodex.v4.protocol.continuation_bind", "L1", "V4ContinuationBindColdPolicy", "continuation-bind-input", "continuation-bind-outcome", "Pure", "v4-protocol", ""),
    ChipRegistryRow::new("routecodex.v4.router.concurrency_admit", "L1", "V4ConcurrencyAdmitColdPolicy", "concurrency-admit-input", "concurrency-admit-outcome", "Pure", "v4-router", ""),
    ChipRegistryRow::new("routecodex.v4.router.turn_window_filter", "L1", "V4TurnWindowColdPolicy", "turn-window-input", "turn-window-outcome", "Pure", "v4-router", ""),
];

// @table:decisions id=v4.decisions.ontology_non_empty object=ConfigManifest
pub const ONTOLOGY_NON_EMPTY_PLA: &[FlagRow<bool, 3>] = &[FlagRow {
    when: [IS, IS, IS],
    out: true,
}];

/// Typed cold policy for `routecodex.v4.ontology.verify`.
#[derive(Debug, Clone, Copy)]
pub struct V4OntologyVerifyColdPolicy {
    pub pla_rows: &'static [FlagRow<bool, 3>],
    pub transitions: &'static [TransitionRow<
        ConfigManifestState,
        ConfigManifestEvent,
        ConfigManifestAction,
    >],
}

pub const DEFAULT_ONTOLOGY_VERIFY_POLICY: V4OntologyVerifyColdPolicy = V4OntologyVerifyColdPolicy {
    pla_rows: ONTOLOGY_NON_EMPTY_PLA,
    transitions: CONFIG_MANIFEST_TRANSITIONS,
};

impl V4L0FlagPlaPolicy<3> for V4OntologyVerifyColdPolicy {
    type Decision = bool;

    fn pla_rows(&self) -> &'static [FlagRow<bool, 3>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ConfigManifestState, ConfigManifestEvent, ConfigManifestAction>
    for V4OntologyVerifyColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ConfigManifestState, ConfigManifestEvent, ConfigManifestAction>]
    {
        self.transitions
    }
}

/// Input facts fed into `routecodex.v4.ontology.verify`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OntologyVerifyInput {
    pub object_count: usize,
    pub relation_count: usize,
    pub chip_count: usize,
}

impl OntologyVerifyInput {
    pub const fn from_registry() -> Self {
        Self {
            object_count: OBJECTS.len(),
            relation_count: RELATIONS.len(),
            chip_count: CHIP_REGISTRY.len(),
        }
    }
}

fn step_check_ontology_flags(
    cold: &V4OntologyVerifyColdPolicy,
    input: OntologyVerifyInput,
) -> Result<(SealedState<ConfigManifestState>, OntologyVerifyInput), String> {
    let flags = [
        cmp::gt(input.object_count, 0),
        cmp::gt(input.relation_count, 0),
        cmp::gt(input.chip_count, 0),
    ];
    let verdict = l0_decide_flag_pla(
        cold,
        Tagged {
            value: flags,
            payload: input,
        },
    )?;
    mux::require(verdict.value, "ONTOLOGY_EMPTY_REGISTRY").map_err(str::to_owned)?;
    Ok((SealedState::init(), verdict.payload))
}

fn step_advance_manifest_probe(
    cold: &V4OntologyVerifyColdPolicy,
    input: (SealedState<ConfigManifestState>, OntologyVerifyInput),
) -> Result<(SealedState<ConfigManifestState>, OntologyVerifyInput), String> {
    let (state, counts) = input;
    let (next_state, _action) = l0_fsm_transition(cold, state, ConfigManifestEvent::ParseOk)?;
    Ok((next_state, counts))
}

fn step_emit_ontology_summary(
    _cold: &V4OntologyVerifyColdPolicy,
    input: (SealedState<ConfigManifestState>, OntologyVerifyInput),
) -> Result<Value, String> {
    let (state, counts) = input;
    Ontology::load(OBJECTS, RELATIONS).map_err(str::to_owned)?;
    mux::require(
        cmp::eq(state.state(), ConfigManifestState::Parsed),
        "ONTOLOGY_PROBE_STATE_MISMATCH",
    )
    .map_err(str::to_owned)?;
    Ok(json!({
        "status": "ok",
        "object_count": counts.object_count,
        "relation_count": counts.relation_count,
        "chip_count": counts.chip_count,
    }))
}

/// Acyclic SESE verification circuit over the V4 ontology and chip registry.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_ontology_verify_circuit(
) -> impl CompositeChip<V4OntologyVerifyColdPolicy, OntologyVerifyInput, Value> {
    StaticChain::bind_chips(
        "routecodex.v4.ontology.verify",
        "ontology-verify-input",
        "ontology-verify-summary",
        [
            Chip::new("routecodex.v4.l0.decide_flag_pla", "ontology-verify-input", "ontology-flags-ok", Effect::Pure, step_check_ontology_flags),
            Chip::new("routecodex.v4.l0.fsm_transition", "ontology-flags-ok", "ontology-fsm-parsed", Effect::Pure, step_advance_manifest_probe),
            Chip::new("routecodex.v4.ontology.emit_summary", "ontology-fsm-parsed", "ontology-verify-summary", Effect::Pure, step_emit_ontology_summary),
        ],
    )
}

/// Serialized summary of registered V4 ontology objects, relations, and chips.
pub fn inspect_ontology_json() -> Value {
    let objects: Vec<&'static str> = OBJECTS.iter().map(|row| row.object).collect();
    let chips: Vec<&'static str> = CHIP_REGISTRY.iter().map(|row| row.chip_id).collect();
    json!({
        "status": "ok",
        "object_count": OBJECTS.len(),
        "objects": objects,
        "relation_count": RELATIONS.len(),
        "chip_count": CHIP_REGISTRY.len(),
        "chips": chips,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sealed::{issue_dispatch_auth, AttemptId, ProviderId, RequestId, ServerId};
    use crate::states::{
        ActiveKeySlotEvent, ActiveKeySlotState, ProviderHealthEvent, ProviderHealthState,
        RequestExecutionEvent, RequestExecutionState, ResponseDeliveryEvent,
        ResponseDeliveryState, ServerSupervisorEvent, ServerSupervisorState,
        ACTIVE_KEY_SLOT_TRANSITIONS, PROVIDER_HEALTH_TRANSITIONS, REQUEST_EXECUTION_TRANSITIONS,
        RESPONSE_DELIVERY_TRANSITIONS, SERVER_SUPERVISOR_TRANSITIONS,
    };

    #[test]
    fn ontology_load_and_verify_circuit_pass() {
        let ontology = Ontology::load(OBJECTS, RELATIONS).expect("ontology loads");
        assert!(ontology.object("ConfigManifest").is_ok());
        assert!(ontology.relation("ConfigManifest", "provisions", "ServerSupervisor").is_ok());

        let summary = v4_ontology_verify_circuit()
            .run(&DEFAULT_ONTOLOGY_VERIFY_POLICY, OntologyVerifyInput::from_registry())
            .expect("verify circuit passes");
        assert_eq!(summary["status"], "ok");
        assert_eq!(summary["object_count"], 10);
        assert_eq!(summary["chip_count"], 17);
        assert_eq!(summary["relation_count"], RELATIONS.len());

        let inspected = inspect_ontology_json();
        assert_eq!(inspected["object_count"], 10);
        assert_eq!(inspected["chip_count"], 17);
    }

    #[test]
    fn verify_circuit_fails_closed_on_empty_counts() {
        let err = v4_ontology_verify_circuit()
            .run(
                &DEFAULT_ONTOLOGY_VERIFY_POLICY,
                OntologyVerifyInput {
                    object_count: 0,
                    relation_count: 13,
                    chip_count: 15,
                },
            )
            .expect_err("zero object count must fail closed");
        assert_eq!(err, "FLAG_ROW_NO_MATCH");
    }

    #[test]
    fn cyclic_transitions_and_illegal_guards() {
        let h = SealedState::<ProviderHealthState>::init();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::RecordTransientError).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::TripCooldown).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::ProbeElapsed).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::ProbeFail).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::TripCooldown).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::ProbeElapsed).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::TripCooldown).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::ProbeElapsed).unwrap();
        let (h, _) = h.advance(PROVIDER_HEALTH_TRANSITIONS, ProviderHealthEvent::ProbeSuccess).unwrap();
        assert_eq!(h.state(), ProviderHealthState::Healthy);

        let s = SealedState::<ServerSupervisorState>::init();
        let (s, _) = s.advance(SERVER_SUPERVISOR_TRANSITIONS, ServerSupervisorEvent::Start).unwrap();
        let (s, _) = s.advance(SERVER_SUPERVISOR_TRANSITIONS, ServerSupervisorEvent::Ready).unwrap();
        let (s, _) = s.advance(SERVER_SUPERVISOR_TRANSITIONS, ServerSupervisorEvent::RequestRestart).unwrap();
        let (s, _) = s.advance(SERVER_SUPERVISOR_TRANSITIONS, ServerSupervisorEvent::BeginDrain).unwrap();
        let (s, _) = s.advance(SERVER_SUPERVISOR_TRANSITIONS, ServerSupervisorEvent::DrainComplete).unwrap();
        assert_eq!(s.state(), ServerSupervisorState::Serving);

        let r = SealedState::<RequestExecutionState>::init();
        let (r, _) = r.advance(REQUEST_EXECUTION_TRANSITIONS, RequestExecutionEvent::Normalize).unwrap();
        let (r, _) = r.advance(REQUEST_EXECUTION_TRANSITIONS, RequestExecutionEvent::Route).unwrap();
        let (r, _) = r.advance(REQUEST_EXECUTION_TRANSITIONS, RequestExecutionEvent::Dispatch).unwrap();
        let (r, _) = r.advance(REQUEST_EXECUTION_TRANSITIONS, RequestExecutionEvent::Recover).unwrap();
        let (r, _) = r.advance(REQUEST_EXECUTION_TRANSITIONS, RequestExecutionEvent::RetryRoute).unwrap();
        assert_eq!(r.state(), RequestExecutionState::Routed);

        let d = SealedState::<ResponseDeliveryState>::init();
        let (d, _) = d.advance(RESPONSE_DELIVERY_TRANSITIONS, ResponseDeliveryEvent::ApplyCompat).unwrap();
        let (d, _) = d.advance(RESPONSE_DELIVERY_TRANSITIONS, ResponseDeliveryEvent::Normalize).unwrap();
        let (d, _) = d.advance(RESPONSE_DELIVERY_TRANSITIONS, ResponseDeliveryEvent::HarvestTools).unwrap();
        let (d, _) = d.advance(RESPONSE_DELIVERY_TRANSITIONS, ResponseDeliveryEvent::MarkDeliverable).unwrap();
        let (d, _) = d.advance(RESPONSE_DELIVERY_TRANSITIONS, ResponseDeliveryEvent::StartStream).unwrap();
        let (d, _) = d.advance(RESPONSE_DELIVERY_TRANSITIONS, ResponseDeliveryEvent::EmitChunk).unwrap();
        assert_eq!(d.state(), ResponseDeliveryState::Streaming);

        let illegal = SealedState::<ConfigManifestState>::init()
            .advance(CONFIG_MANIFEST_TRANSITIONS, ConfigManifestEvent::Publish)
            .expect_err("cannot publish directly from RawSource");
        assert_eq!(illegal, "FSM_TRANSITION_NO_MATCH");
    }

    #[test]
    fn identifiers_and_dispatch_auth_fail_closed() {
        for bad in ["", " ", "a b", "../etc/passwd", "/abs/path", "a\\b", "a\0b", "."] {
            assert!(ProviderId::parse(bad).is_err(), "expected reject for {bad:?}");
            assert!(ServerId::parse(bad).is_err(), "expected reject for {bad:?}");
            assert!(RequestId::parse(bad).is_err(), "expected reject for {bad:?}");
            assert!(AttemptId::parse(bad).is_err(), "expected reject for {bad:?}");
        }

        let provider = ProviderId::parse("openai-primary").unwrap();
        let attempt = AttemptId::parse("att-001").unwrap();
        let idle = SealedState::<ActiveKeySlotState>::init();
        assert_eq!(
            issue_dispatch_auth(&idle, provider.clone(), attempt.clone()).unwrap_err(),
            "DISPATCH_AUTH_SLOT_NOT_LEASED"
        );

        let (leased, _) = idle
            .advance(ACTIVE_KEY_SLOT_TRANSITIONS, ActiveKeySlotEvent::Lease)
            .unwrap();
        let auth = issue_dispatch_auth(&leased, provider.clone(), attempt.clone()).unwrap();
        assert_eq!(auth.provider_id(), &provider);
        assert_eq!(auth.attempt_id(), &attempt);
        let (p_out, a_out) = auth.consume();
        assert_eq!(p_out.as_str(), "openai-primary");
        assert_eq!(a_out.as_str(), "att-001");
    }
}
