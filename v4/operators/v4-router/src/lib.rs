// @chip:circuit-pure
//! RouteCodex V4 routing, health tracking, and active key slot owner crate.
//!
//! Re-exports cyclic `ProviderHealth` / `ActiveKeySlot` state machines, the
//! allowlisted `HealthStore` shell, the `routecodex.v4.router.classify_route`
//! classification circuit, and the `routecodex.v4.router.select_target` SESE
//! circuit that mints linear `DispatchAuth` capability tokens.

pub mod classify_circuit;
pub mod concurrency_circuit;
pub mod health_store;
pub mod rotation_circuit;
pub mod select_circuit;

pub use classify_circuit::{
    v4_router_classify_route_circuit, RouteClassifyInput, RouteClassifyOutput, RoutePoolClass,
    V4RouteClassifyColdPolicy, DEFAULT_ROUTE_CLASSIFY_POLICY, POOL_FALLBACK_CHAINS,
    ROUTE_POOL_CLASSIFY_PLA,
};
pub use concurrency_circuit::{
    v4_router_concurrency_admit_circuit, AdmitDecision, ConcurrencyAdmitInput,
    ConcurrencyAdmitOutcome, V4ConcurrencyAdmitColdPolicy, CONCURRENCY_ADMIT_PLA,
    DEFAULT_CONCURRENCY_ADMIT_POLICY,
};
pub use rotation_circuit::{
    estimate_request_turns, v4_router_turn_window_circuit, TurnWindowDecision, TurnWindowInput,
    TurnWindowOutcome, V4TurnWindowColdPolicy, DEFAULT_TURN_WINDOW_POLICY, TURN_WINDOW_FILTER_PLA,
};
pub use health_store::{HealthStore, DEFAULT_COOLDOWN_MS};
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
    use serde_json::json;
    use std::time::Duration;

    fn pid(raw: &str) -> ProviderId {
        ProviderId::parse(raw).expect("valid provider id")
    }

    fn aid(raw: &str) -> AttemptId {
        AttemptId::parse(raw).expect("valid attempt id")
    }

    fn pools(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    fn classify(body: serde_json::Value, available: &[&str]) -> RouteClassifyOutput {
        v4_router_classify_route_circuit()
            .run(
                &DEFAULT_ROUTE_CLASSIFY_POLICY,
                RouteClassifyInput {
                    entry_protocol: "openai-chat",
                    body,
                    available_pools: pools(available),
                },
            )
            .expect("classify circuit succeeds")
    }

    fn select_dispatch(input: RouteSelectInput) -> SelectedDispatch {
        match v4_router_select_circuit()
            .run(&DEFAULT_ROUTER_SELECT_POLICY, input)
            .expect("select circuit succeeds")
        {
            RouteSelectOutcome::Selected(dispatch) => dispatch,
            RouteSelectOutcome::Exhausted => panic!("expected Selected"),
        }
    }

    #[test]
    fn skips_excluded_provider_and_mints_dispatch_auth() {
        let dispatch = select_dispatch(RouteSelectInput::new(
            vec![
                CandidateSpec::new(pid("p-excluded"), "m1".into(), "k1".into(), ProviderHealthState::Healthy),
                CandidateSpec::new(pid("p-active"), "m2".into(), "k2".into(), ProviderHealthState::Degraded),
            ],
            vec![pid("p-excluded")],
            aid("att-10"),
        ));
        assert_eq!(dispatch.provider_id.as_str(), "p-active");
        assert_eq!(dispatch.model, "m2");
        assert_eq!(dispatch.key_alias, "k2");
        let (auth_p, auth_a) = dispatch.auth.consume();
        assert_eq!(auth_p.as_str(), "p-active");
        assert_eq!(auth_a.as_str(), "att-10");
    }

    #[test]
    fn skips_cooling_down_and_disabled_selects_half_open_probe() {
        let dispatch = select_dispatch(RouteSelectInput::new(
            vec![
                CandidateSpec::new(pid("p-cool"), "m1".into(), "k1".into(), ProviderHealthState::CoolingDown),
                CandidateSpec::new(pid("p-off"), "m2".into(), "k2".into(), ProviderHealthState::Disabled),
                CandidateSpec::new(pid("p-probe"), "m3".into(), "k3".into(), ProviderHealthState::HalfOpenProbe),
            ],
            vec![],
            aid("att-20"),
        ));
        assert_eq!(dispatch.provider_id.as_str(), "p-probe");
        assert_eq!(dispatch.auth.attempt_id().as_str(), "att-20");
    }

    #[test]
    fn returns_exhausted_when_all_excluded_or_unhealthy() {
        let outcome = v4_router_select_circuit()
            .run(
                &DEFAULT_ROUTER_SELECT_POLICY,
                RouteSelectInput::new(
                    vec![
                        CandidateSpec::new(pid("p-1"), "m1".into(), "k1".into(), ProviderHealthState::Healthy),
                        CandidateSpec::new(pid("p-2"), "m2".into(), "k2".into(), ProviderHealthState::CoolingDown),
                        CandidateSpec::new(pid("p-3"), "m3".into(), "k3".into(), ProviderHealthState::Disabled),
                    ],
                    vec![pid("p-1")],
                    aid("att-30"),
                ),
            )
            .expect("circuit succeeds");
        assert_eq!(outcome, RouteSelectOutcome::Exhausted);
    }

    #[test]
    fn flag_row_override_changes_selection_outcome() {
        const BLOCK_ALL_PLA: &[FlagRow<bool, 3>] = &[FlagRow { when: [ANY, ANY, ANY], out: false }];
        let block_policy = V4RouterSelectColdPolicy {
            pla_rows: BLOCK_ALL_PLA,
            slot_transitions: ACTIVE_KEY_SLOT_TRANSITIONS,
        };
        let input = RouteSelectInput::new(
            vec![CandidateSpec::new(pid("p-ok"), "m1".into(), "k1".into(), ProviderHealthState::Healthy)],
            vec![],
            aid("att-40"),
        );
        assert_eq!(
            v4_router_select_circuit().run(&block_policy, input).expect("circuit succeeds"),
            RouteSelectOutcome::Exhausted
        );

        const ALLOW_EXCLUDED_PLA: &[FlagRow<bool, 3>] = &[FlagRow { when: [IS, ANY, ANY], out: true }];
        let allow_policy = V4RouterSelectColdPolicy {
            pla_rows: ALLOW_EXCLUDED_PLA,
            slot_transitions: ACTIVE_KEY_SLOT_TRANSITIONS,
        };
        let input2 = RouteSelectInput::new(
            vec![CandidateSpec::new(pid("p-ex"), "m1".into(), "k1".into(), ProviderHealthState::Healthy)],
            vec![pid("p-ex")],
            aid("att-41"),
        );
        assert!(matches!(
            v4_router_select_circuit().run(&allow_policy, input2).expect("circuit succeeds"),
            RouteSelectOutcome::Selected(_)
        ));
    }

    #[test]
    fn health_store_cycles_healthy_cooldown_probe_healthy() {
        let store = HealthStore::new();
        let p = pid("openai-main");
        assert_eq!(store.state(&p), ProviderHealthState::Healthy);
        assert_eq!(store.apply_event(&p, ProviderHealthEvent::TripCooldown), Ok(ProviderHealthState::CoolingDown));
        assert_eq!(store.state(&p), ProviderHealthState::CoolingDown);
        assert_eq!(store.apply_event(&p, ProviderHealthEvent::ProbeElapsed), Ok(ProviderHealthState::HalfOpenProbe));
        assert_eq!(store.apply_event(&p, ProviderHealthEvent::ProbeSuccess), Ok(ProviderHealthState::Healthy));
        assert_eq!(store.snapshot(), vec![("openai-main".into(), ProviderHealthState::Healthy)]);
    }

    #[test]
    fn health_store_cooldown_expiry_transitions_to_half_open_probe() {
        let store = HealthStore::with_cooldown_ms(15);
        let p = pid("p-expiry");
        assert_eq!(store.apply_event(&p, ProviderHealthEvent::TripCooldown), Ok(ProviderHealthState::CoolingDown));
        assert_eq!(store.state(&p), ProviderHealthState::CoolingDown);
        std::thread::sleep(Duration::from_millis(25));
        assert_eq!(store.state(&p), ProviderHealthState::HalfOpenProbe);
        assert_eq!(store.apply_event(&p, ProviderHealthEvent::ProbeSuccess), Ok(ProviderHealthState::Healthy));
        assert_eq!(store.state(&p), ProviderHealthState::Healthy);
    }

    #[test]
    fn health_store_escalates_cooldown_and_recools_from_half_open_probe() {
        let store = HealthStore::with_cooldown_ms(15);
        let p = pid("p-escalate");
        assert_eq!(store.apply_failure_cooldown(&p, 0), Ok((ProviderHealthState::CoolingDown, 30_000)));
        assert!(store.cooldown_remaining_ms(&p) > 0);
        assert_eq!(store.apply_failure_cooldown(&p, 0), Ok((ProviderHealthState::CoolingDown, 60_000)));
        assert_eq!(store.apply_failure_cooldown(&p, 1_800_000), Ok((ProviderHealthState::CoolingDown, 1_800_000)));

        // Force HalfOpenProbe via direct apply_event then verify TripCooldown works too.
        let p2 = pid("p-probe-recool");
        assert_eq!(store.apply_event(&p2, ProviderHealthEvent::TripCooldown), Ok(ProviderHealthState::CoolingDown));
        std::thread::sleep(Duration::from_millis(25));
        assert_eq!(store.state(&p2), ProviderHealthState::HalfOpenProbe);
        assert_eq!(store.apply_failure_cooldown(&p2, 60_000), Ok((ProviderHealthState::CoolingDown, 60_000)));
        assert_eq!(store.state(&p2), ProviderHealthState::CoolingDown);
        assert_eq!(store.apply_event(&p2, ProviderHealthEvent::Disable), Ok(ProviderHealthState::Disabled));
        assert!(store.apply_failure_cooldown(&p2, 60_000).is_err());
    }

    #[test]
    fn key_cooldown_isolates_siblings_and_expires_cleanly() {
        let store = HealthStore::new();
        let p = pid("p-multi-key");
        let other = pid("p-other");

        store.mark_key_cooldown(&p, "key2", 30);
        assert!(store.is_key_cooling_down(&p, "key2"));
        assert!(!store.is_key_cooling_down(&p, "key1"));
        assert!(!store.is_key_cooling_down(&other, "key2"));

        let eligible: Vec<CandidateSpec> = [
            CandidateSpec::new(p.clone(), "m1".into(), "key1".into(), ProviderHealthState::Healthy),
            CandidateSpec::new(p.clone(), "m1".into(), "key2".into(), ProviderHealthState::Healthy),
        ]
        .into_iter()
        .filter(|c| !store.is_key_cooling_down(&c.provider_id, &c.key_alias))
        .collect();
        let dispatch = select_dispatch(RouteSelectInput::new(eligible, vec![], aid("att-key-iso")));
        assert_eq!((dispatch.provider_id.as_str(), dispatch.key_alias.as_str()), ("p-multi-key", "key1"));

        store.mark_key_cooldown(&p, "key3", 60_000);
        assert!(store.is_key_cooling_down(&p, "key3"));
        store.mark_key_cooldown(&p, "key3", 0);
        assert!(!store.is_key_cooling_down(&p, "key3"));

        std::thread::sleep(Duration::from_millis(40));
        assert!(!store.is_key_cooling_down(&p, "key2"));
    }

    #[test]
    fn model_unavailable_cooldown_isolates_models_and_expires_cleanly() {
        let store = HealthStore::new();
        let p = pid("p-model-404");
        let other = pid("p-other-provider");

        store.mark_model_unavailable(&p, "missing-model", 30);
        assert!(store.is_model_unavailable(&p, "missing-model"));
        assert!(!store.is_model_unavailable(&p, "healthy-model"));
        assert!(!store.is_model_unavailable(&other, "missing-model"));

        store.mark_model_unavailable(&p, "temp-404", 60_000);
        assert!(store.is_model_unavailable(&p, "temp-404"));
        store.mark_model_unavailable(&p, "temp-404", 0);
        assert!(!store.is_model_unavailable(&p, "temp-404"));

        std::thread::sleep(Duration::from_millis(40));
        assert!(!store.is_model_unavailable(&p, "missing-model"));
    }

    #[test]
    fn session_affinity_pin_and_failover_clear() {
        let store = HealthStore::new();
        assert_eq!(store.pinned_route("sess-42"), None);
        store.pin_route("sess-42", pid("p2"), "m2".into(), "k2".into());
        let (pin_p, pin_m, pin_k) = store.pinned_route("sess-42").expect("pin present");
        assert_eq!((pin_p.as_str(), pin_m.as_str(), pin_k.as_str()), ("p2", "m2", "k2"));

        let dispatch = select_dispatch(
            RouteSelectInput::new(
                vec![
                    CandidateSpec::new(pid("p1"), "m1".into(), "k1".into(), ProviderHealthState::Healthy),
                    CandidateSpec::new(pid("p2"), "m2".into(), "k1".into(), ProviderHealthState::Healthy),
                    CandidateSpec::new(pid("p2"), "m2".into(), "k2".into(), ProviderHealthState::Healthy),
                ],
                vec![],
                aid("att-aff-1"),
            )
            .with_affinity(pin_p, Some(pin_k))
            .with_rotation(0),
        );
        assert_eq!((dispatch.provider_id.as_str(), dispatch.key_alias.as_str()), ("p2", "k2"));

        store.clear_pin("sess-42");
        assert_eq!(store.pinned_route("sess-42"), None);
    }

    #[test]
    fn multi_key_rotation_cycles_across_k1_and_k2() {
        let store = HealthStore::new();
        let candidates = vec![
            CandidateSpec::new(pid("p1"), "m1".into(), "k1".into(), ProviderHealthState::Healthy),
            CandidateSpec::new(pid("p1"), "m1".into(), "k2".into(), ProviderHealthState::Healthy),
        ];
        let c0 = store.next_rotation_index("main");
        let c1 = store.next_rotation_index("main");
        let c2 = store.next_rotation_index("main");
        assert_eq!((c0, c1, c2), (0, 1, 2));
        assert_eq!(store.next_rotation_index("other"), 0);

        let keys: Vec<String> = [c0, c1, c2]
            .into_iter()
            .map(|cursor| {
                select_dispatch(
                    RouteSelectInput::new(candidates.clone(), vec![], aid(&format!("att-rot-{cursor}")))
                        .with_rotation(cursor),
                )
                .key_alias
            })
            .collect();
        assert_eq!(keys, vec!["k1", "k2", "k1"]);
    }

    #[test]
    fn vision_filtering_skips_non_vision_candidates() {
        let input = RouteSelectInput::new(
            vec![
                CandidateSpec::new(pid("p-text"), "m1".into(), "k1".into(), ProviderHealthState::Healthy).with_vision(false),
                CandidateSpec::new(pid("p-img"), "m-v".into(), "k1".into(), ProviderHealthState::Healthy).with_vision(true),
            ],
            vec![],
            aid("att-vis-1"),
        )
        .with_vision_required(true);
        assert_eq!(select_dispatch(input).provider_id.as_str(), "p-img");

        let no_vision = v4_router_select_circuit()
            .run(
                &DEFAULT_ROUTER_SELECT_POLICY,
                RouteSelectInput::new(
                    vec![CandidateSpec::new(pid("p-text"), "m1".into(), "k1".into(), ProviderHealthState::Healthy).with_vision(false)],
                    vec![],
                    aid("att-vis-2"),
                )
                .with_vision_required(true),
            )
            .expect("circuit succeeds");
        assert_eq!(no_vision, RouteSelectOutcome::Exhausted);
    }

    #[test]
    fn classify_detects_all_route_pool_classes_and_priority() {
        let avail = &["image", "longcontext", "thinking", "coding", "web_search", "main", "default", "sub"];

        let img_cases = [
            json!({"messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,abc"}}]}]}),
            json!({"input": [{"content": [{"type": "input_image", "input_image": "x"}]}]}),
            json!({"contents": [{"parts": [{"inlineData": {"mimeType": "image/png", "data": "x"}}]}]}),
            json!({"contents": [{"parts": [{"inline_data": {"mime_type": "image/png", "data": "x"}}]}]}),
            json!({"messages": [{"role": "user", "content": [{"type": "image"}]}]}),
        ];
        for body in img_cases {
            let out = classify(body, avail);
            assert!(out.requires_vision);
            assert_eq!(out.primary_pool, "image");
            assert_eq!(out.fallback_pools, pools(&["default", "main", "sub"]));
        }

        // Plain string mentioning image_url must NOT trigger vision.
        let plain = classify(json!({"messages": [{"role": "user", "content": "explain image_url"}]}), avail);
        assert!(!plain.requires_vision);
        assert_eq!(plain.primary_pool, "default");

        // Long context (>= 100_000 estimated tokens).
        let huge = json!({"messages": [{"role": "user", "content": "a".repeat(400_020)}]});
        let long_out = classify(huge, avail);
        assert!(long_out.estimated_tokens >= 100_000);
        assert_eq!(long_out.primary_pool, "longcontext");

        // Thinking hints (ignoring null).
        for key in ["thinking", "reasoning", "reasoning_effort"] {
            let out = classify(json!({key: "high", "messages": []}), avail);
            assert_eq!(out.primary_pool, "thinking");
        }
        let null_think = classify(json!({"reasoning": null, "messages": []}), avail);
        assert_eq!(null_think.primary_pool, "default");

        // Coding tools vs web_search-only vs mixed tools.
        let coding = classify(json!({"tools": [{"type": "function", "function": {"name": "read_file"}}]}), avail);
        assert_eq!(coding.primary_pool, "coding");
        let mixed = classify(json!({"tools": [{"type": "web_search"}, {"type": "function", "function": {"name": "exec"}}]}), avail);
        assert_eq!(mixed.primary_pool, "coding");

        for tool in [json!({"type": "web_search"}), json!({"type": "web_search_preview"}), json!({"googleSearch": {}})] {
            let out = classify(json!({"tools": [tool]}), avail);
            assert_eq!(out.primary_pool, "web_search");
        }
        assert_eq!(classify(json!({"tools": []}), avail).primary_pool, "default");

        // Priority: image beats long_context, thinking, coding, and web_search.
        let prio = classify(
            json!({
                "thinking": {"type": "enabled"},
                "tools": [{"type": "function"}],
                "messages": [{"role": "user", "content": [{"type": "image"}, {"type": "text", "text": "a".repeat(400_020)}]}]
            }),
            avail,
        );
        assert!(prio.requires_vision);
        assert_eq!(prio.primary_pool, "image");
    }

    #[test]
    fn concurrency_admit_circuit_covers_all_five_pla_paths_and_ladder() {
        let circuit = v4_router_concurrency_admit_circuit();
        let run = |inp: ConcurrencyAdmitInput| {
            circuit
                .run(&DEFAULT_CONCURRENCY_ADMIT_POLICY, inp)
                .expect("concurrency circuit succeeds")
        };

        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: None,
                active_in_flight: 99,
                wait_until_slot: false,
                elapsed_wait_ms: 0,
                acquire_timeout_ms: 60_000,
                wait_attempt: 0,
                backoff_ladder_ms: vec![],
            }),
            ConcurrencyAdmitOutcome::AcquireImmediate
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(4),
                active_in_flight: 3,
                wait_until_slot: true,
                elapsed_wait_ms: 0,
                acquire_timeout_ms: 60_000,
                wait_attempt: 0,
                backoff_ladder_ms: vec![15_000, 35_000],
            }),
            ConcurrencyAdmitOutcome::AcquireImmediate
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(4),
                active_in_flight: 4,
                wait_until_slot: true,
                elapsed_wait_ms: 0,
                acquire_timeout_ms: 60_000,
                wait_attempt: 0,
                backoff_ladder_ms: vec![15_000, 35_000],
            }),
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms: 15_000 }
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(4),
                active_in_flight: 4,
                wait_until_slot: true,
                elapsed_wait_ms: 50_000,
                acquire_timeout_ms: 60_000,
                wait_attempt: 5,
                backoff_ladder_ms: vec![15_000, 35_000],
            }),
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms: 35_000 }
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(4),
                active_in_flight: 4,
                wait_until_slot: true,
                elapsed_wait_ms: 60_000,
                acquire_timeout_ms: 60_000,
                wait_attempt: 2,
                backoff_ladder_ms: vec![15_000],
            }),
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms: 15_000 }
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(4),
                active_in_flight: 4,
                wait_until_slot: false,
                elapsed_wait_ms: 0,
                acquire_timeout_ms: 60_000,
                wait_attempt: 0,
                backoff_ladder_ms: vec![250],
            }),
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms: 250 }
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(4),
                active_in_flight: 4,
                wait_until_slot: false,
                elapsed_wait_ms: 60_000,
                acquire_timeout_ms: 60_000,
                wait_attempt: 0,
                backoff_ladder_ms: vec![15_000],
            }),
            ConcurrencyAdmitOutcome::RejectBusyFailover
        );
        assert_eq!(
            run(ConcurrencyAdmitInput {
                max_in_flight: Some(1),
                active_in_flight: 1,
                wait_until_slot: true,
                elapsed_wait_ms: 0,
                acquire_timeout_ms: 1_000,
                wait_attempt: 0,
                backoff_ladder_ms: vec![],
            }),
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms: 250 }
        );
    }

    #[test]
    fn turn_window_circuit_covers_exclusion_wrapping_window_and_turn_estimator() {
        let circuit = v4_router_turn_window_circuit();
        let run = |inp: TurnWindowInput| {
            circuit
                .run(&DEFAULT_TURN_WINDOW_POLICY, inp)
                .expect("turn window circuit succeeds")
        };

        assert_eq!(
            run(TurnWindowInput {
                estimated_turns: 95,
                turn_limit: Some(95),
                rotation_members: vec!["k1".into(), "k2".into()],
                period_ms: 1_000,
                active_size: 1,
                now_ms: 0,
            }),
            TurnWindowOutcome {
                decision: TurnWindowDecision::ExcludeOverTurnLimit,
                active_members: vec![],
            }
        );
        assert_eq!(
            run(TurnWindowInput {
                estimated_turns: 10,
                turn_limit: None,
                rotation_members: vec![],
                period_ms: 1_000,
                active_size: 1,
                now_ms: 0,
            }),
            TurnWindowOutcome {
                decision: TurnWindowDecision::AllowAllKeys,
                active_members: vec![],
            }
        );
        assert_eq!(
            run(TurnWindowInput {
                estimated_turns: 10,
                turn_limit: Some(95),
                rotation_members: vec![],
                period_ms: 1_000,
                active_size: 0,
                now_ms: 0,
            }),
            TurnWindowOutcome {
                decision: TurnWindowDecision::AllowAllKeys,
                active_members: vec![],
            }
        );
        assert_eq!(
            run(TurnWindowInput {
                estimated_turns: 10,
                turn_limit: Some(95),
                rotation_members: vec!["k1".into(), "k2".into(), "k3".into()],
                period_ms: 1_000,
                active_size: 2,
                now_ms: 2_500,
            }),
            TurnWindowOutcome {
                decision: TurnWindowDecision::AllowActiveWindow,
                active_members: vec!["k2".into(), "k3".into()],
            }
        );
        assert_eq!(
            run(TurnWindowInput {
                estimated_turns: 10,
                turn_limit: None,
                rotation_members: vec!["k1".into(), "k2".into(), "k3".into()],
                period_ms: 1_000,
                active_size: 2,
                now_ms: 1_100,
            }),
            TurnWindowOutcome {
                decision: TurnWindowDecision::AllowActiveWindow,
                active_members: vec!["k3".into(), "k1".into()],
            }
        );

        let members_27: Vec<String> = (0..27).map(|i| format!("xc{i}")).collect();
        let w0 = run(TurnWindowInput {
            estimated_turns: 0,
            turn_limit: None,
            rotation_members: members_27.clone(),
            period_ms: 14_400_000,
            active_size: 10,
            now_ms: 0,
        });
        let w1 = run(TurnWindowInput {
            estimated_turns: 0,
            turn_limit: None,
            rotation_members: members_27.clone(),
            period_ms: 14_400_000,
            active_size: 10,
            now_ms: 14_400_000,
        });
        let w2 = run(TurnWindowInput {
            estimated_turns: 0,
            turn_limit: None,
            rotation_members: members_27,
            period_ms: 14_400_000,
            active_size: 10,
            now_ms: 28_800_000,
        });
        assert_eq!(w0.active_members[0], "xc0");
        assert_eq!(w0.active_members.len(), 10);
        assert_eq!(w1.active_members[0], "xc10");
        assert!(w0.active_members.iter().all(|m| !w1.active_members.contains(m)));
        assert_eq!(w2.active_members[0], "xc20");
        assert_eq!(w2.active_members[9], "xc2");

        assert_eq!(
            estimate_request_turns(
                "openai-chat",
                &json!({"messages": [{"role": "user"}, {"role": "assistant"}, {"role": "user"}]})
            ),
            2
        );
        assert_eq!(
            estimate_request_turns(
                "openai-responses",
                &json!({"input": [{"type": "function_call"}, {"type": "function_call"}, {"role": "user"}]})
            ),
            2
        );
        assert_eq!(
            estimate_request_turns(
                "gemini-chat",
                &json!({"contents": [{"role": "user"}, {"role": "model"}]})
            ),
            1
        );
    }
}
