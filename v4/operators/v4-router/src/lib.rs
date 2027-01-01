// @chip:circuit-pure
//! RouteCodex V4 routing, health tracking, and active key slot owner crate.
//!
//! Re-exports cyclic `ProviderHealth` / `ActiveKeySlot` state machines, the
//! allowlisted `HealthStore` shell, and the `routecodex.v4.router.select_target`
//! SESE circuit that mints linear `DispatchAuth` capability tokens.

pub mod health_store;
pub mod select_circuit;

pub use health_store::HealthStore;
pub use select_circuit::{
    v4_router_select_circuit, CandidateSpec, RouteSelectInput, RouteSelectOutcome,
    SelectedDispatch, V4RouterSelectColdPolicy, CANDIDATE_ELIGIBILITY_PLA,
    DEFAULT_ROUTER_SELECT_POLICY,
};
pub use v4_ontology::sealed::{issue_dispatch_auth, AttemptId, DispatchAuth, ProviderId};
pub use v4_ontology::states::{
    ActiveKeySlotAction, ActiveKeySlotEvent, ActiveKeySlotState, ProviderHealthAction,
    ProviderHealthEvent, ProviderHealthState, ACTIVE_KEY_SLOT_TRANSITIONS,
    PROVIDER_HEALTH_TRANSITIONS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use pipeline_runtime::operators::flag_lut::{FlagRow, ANY, IS};

    fn pid(raw: &str) -> ProviderId {
        ProviderId::parse(raw).expect("valid provider id")
    }

    fn aid(raw: &str) -> AttemptId {
        AttemptId::parse(raw).expect("valid attempt id")
    }

    #[test]
    fn skips_excluded_provider_and_mints_dispatch_auth() {
        let input = RouteSelectInput {
            candidates: vec![
                CandidateSpec::new(
                    pid("p-excluded"),
                    "m1".into(),
                    "k1".into(),
                    ProviderHealthState::Healthy,
                ),
                CandidateSpec::new(
                    pid("p-active"),
                    "m2".into(),
                    "k2".into(),
                    ProviderHealthState::Degraded,
                ),
            ],
            excluded_providers: vec![pid("p-excluded")],
            attempt_id: aid("att-10"),
        };

        let outcome = v4_router_select_circuit()
            .run(&DEFAULT_ROUTER_SELECT_POLICY, input)
            .expect("circuit succeeds");
        match outcome {
            RouteSelectOutcome::Selected(dispatch) => {
                assert_eq!(dispatch.provider_id.as_str(), "p-active");
                assert_eq!(dispatch.model, "m2");
                assert_eq!(dispatch.key_alias, "k2");
                let (auth_p, auth_a) = dispatch.auth.consume();
                assert_eq!(auth_p.as_str(), "p-active");
                assert_eq!(auth_a.as_str(), "att-10");
            }
            RouteSelectOutcome::Exhausted => panic!("expected Selected"),
        }
    }

    #[test]
    fn skips_cooling_down_and_disabled_selects_half_open_probe() {
        let input = RouteSelectInput {
            candidates: vec![
                CandidateSpec::new(
                    pid("p-cool"),
                    "m1".into(),
                    "k1".into(),
                    ProviderHealthState::CoolingDown,
                ),
                CandidateSpec::new(
                    pid("p-off"),
                    "m2".into(),
                    "k2".into(),
                    ProviderHealthState::Disabled,
                ),
                CandidateSpec::new(
                    pid("p-probe"),
                    "m3".into(),
                    "k3".into(),
                    ProviderHealthState::HalfOpenProbe,
                ),
            ],
            excluded_providers: vec![],
            attempt_id: aid("att-20"),
        };

        let outcome = v4_router_select_circuit()
            .run(&DEFAULT_ROUTER_SELECT_POLICY, input)
            .expect("circuit succeeds");
        match outcome {
            RouteSelectOutcome::Selected(dispatch) => {
                assert_eq!(dispatch.provider_id.as_str(), "p-probe");
                assert_eq!(dispatch.auth.attempt_id().as_str(), "att-20");
            }
            RouteSelectOutcome::Exhausted => panic!("expected HalfOpenProbe selection"),
        }
    }

    #[test]
    fn returns_exhausted_when_all_excluded_or_unhealthy() {
        let input = RouteSelectInput {
            candidates: vec![
                CandidateSpec::new(
                    pid("p-1"),
                    "m1".into(),
                    "k1".into(),
                    ProviderHealthState::Healthy,
                ),
                CandidateSpec::new(
                    pid("p-2"),
                    "m2".into(),
                    "k2".into(),
                    ProviderHealthState::CoolingDown,
                ),
                CandidateSpec::new(
                    pid("p-3"),
                    "m3".into(),
                    "k3".into(),
                    ProviderHealthState::Disabled,
                ),
            ],
            excluded_providers: vec![pid("p-1")],
            attempt_id: aid("att-30"),
        };

        let outcome = v4_router_select_circuit()
            .run(&DEFAULT_ROUTER_SELECT_POLICY, input)
            .expect("circuit succeeds");
        assert_eq!(outcome, RouteSelectOutcome::Exhausted);
    }

    #[test]
    fn flag_row_override_changes_selection_outcome() {
        const BLOCK_ALL_PLA: &[FlagRow<bool, 3>] = &[FlagRow {
            when: [ANY, ANY, ANY],
            out: false,
        }];
        let policy = V4RouterSelectColdPolicy {
            pla_rows: BLOCK_ALL_PLA,
            slot_transitions: ACTIVE_KEY_SLOT_TRANSITIONS,
        };
        let input = RouteSelectInput {
            candidates: vec![CandidateSpec::new(
                pid("p-ok"),
                "m1".into(),
                "k1".into(),
                ProviderHealthState::Healthy,
            )],
            excluded_providers: vec![],
            attempt_id: aid("att-40"),
        };
        let outcome = v4_router_select_circuit()
            .run(&policy, input)
            .expect("circuit succeeds");
        assert_eq!(outcome, RouteSelectOutcome::Exhausted);

        const ALLOW_EXCLUDED_PLA: &[FlagRow<bool, 3>] = &[FlagRow {
            when: [IS, ANY, ANY],
            out: true,
        }];
        let allow_policy = V4RouterSelectColdPolicy {
            pla_rows: ALLOW_EXCLUDED_PLA,
            slot_transitions: ACTIVE_KEY_SLOT_TRANSITIONS,
        };
        let input2 = RouteSelectInput {
            candidates: vec![CandidateSpec::new(
                pid("p-ex"),
                "m1".into(),
                "k1".into(),
                ProviderHealthState::Healthy,
            )],
            excluded_providers: vec![pid("p-ex")],
            attempt_id: aid("att-41"),
        };
        let outcome2 = v4_router_select_circuit()
            .run(&allow_policy, input2)
            .expect("circuit succeeds");
        assert!(matches!(outcome2, RouteSelectOutcome::Selected(_)));
    }

    #[test]
    fn health_store_cycles_healthy_cooldown_probe_healthy() {
        let store = HealthStore::new();
        let p = pid("openai-main");
        assert_eq!(store.state(&p), ProviderHealthState::Healthy);

        assert_eq!(
            store.apply_event(&p, ProviderHealthEvent::TripCooldown),
            Ok(ProviderHealthState::CoolingDown)
        );
        assert_eq!(store.state(&p), ProviderHealthState::CoolingDown);

        assert_eq!(
            store.apply_event(&p, ProviderHealthEvent::ProbeElapsed),
            Ok(ProviderHealthState::HalfOpenProbe)
        );
        assert_eq!(
            store.apply_event(&p, ProviderHealthEvent::ProbeSuccess),
            Ok(ProviderHealthState::Healthy)
        );

        let snap = store.snapshot();
        assert_eq!(snap, vec![("openai-main".into(), ProviderHealthState::Healthy)]);
    }
}
