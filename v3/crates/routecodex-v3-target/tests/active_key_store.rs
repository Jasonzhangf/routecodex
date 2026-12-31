use routecodex_v3_config::{
    V3ActiveKeyFailureAction, V3ActiveKeyMember, V3ActiveKeyPolicy, V3SelectionStrategy,
};
use routecodex_v3_target::*;
use std::collections::BTreeSet;
use std::sync::Arc;

fn identity(alias: &str) -> V3ActiveKeyIdentity {
    V3ActiveKeyIdentity::new("provider", "responses", "model", alias)
}
fn scope() -> V3ActiveKeyScope {
    V3ActiveKeyScope::new("listener", "group", "default")
}
fn configure(
    state: &V3ActiveKeySelectionState,
    strategy: V3SelectionStrategy,
    action: V3ActiveKeyFailureAction,
) {
    state
        .configure(
            scope(),
            V3ActiveKeyPolicy {
                members: ["a", "b", "c"]
                    .map(|alias| V3ActiveKeyMember {
                        provider: "provider".into(),
                        alias: alias.into(),
                    })
                    .to_vec(),
                retries: 3,
                on_failure: action,
            },
            strategy,
            &[
                identity("c"),
                identity("a"),
                identity("inactive"),
                identity("b"),
            ],
        )
        .unwrap();
}
fn choose(
    state: &V3ActiveKeySelectionState,
    excluded: &BTreeSet<V3ActiveKeyIdentity>,
    session: Option<&str>,
) -> V3ActiveKeySelection {
    state
        .choose(
            &scope(),
            &[
                identity("a"),
                identity("b"),
                identity("c"),
                identity("inactive"),
            ]
            .into(),
            excluded,
            session,
        )
        .unwrap()
        .unwrap()
}

fn fail_four(state: &V3ActiveKeySelectionState, episode: &mut V3ActiveKeyEpisode) {
    for count in 1..=4 {
        episode.begin_attempt().unwrap();
        let feedback = state.record_delivery_failure(episode).unwrap();
        assert!(feedback.applied);
        assert_eq!(feedback.consecutive_failures, count);
        assert_eq!(feedback.transitioned, count == 4);
    }
}

#[test]
fn rejected_selection_leaves_the_complete_preview_unchanged() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::Sticky,
        V3ActiveKeyFailureAction::Hold,
    );
    let eligible = BTreeSet::from([identity("a"), identity("b")]);
    let preview = || {
        state
            .preview_choose(&scope(), &eligible, &BTreeSet::new(), Some("s"))
            .unwrap()
            .unwrap()
    };
    let before = preview();
    assert!(state
        .choose(&scope(), &eligible, &eligible, Some("s"))
        .unwrap()
        .is_none());
    assert_eq!(preview(), before);
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("s")).identity,
        before.identity
    );
    assert_eq!(preview().identity, identity("b"));
}

#[test]
fn early_episode_closure_does_not_requeue_or_hold_the_key() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    episode.begin_attempt().unwrap();
    assert!(state.close_failure(&mut episode).unwrap());
    assert!(
        state.snapshot(&scope()).unwrap().held.is_empty(),
        "closing a single nonretryable failure is not the fourth-failure transition"
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("a")
    );
}

#[test]
fn manual_release_joins_the_tail_behind_remaining_fresh_assignments() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::RoundRobin,
        V3ActiveKeyFailureAction::Hold,
    );
    let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    fail_four(&state, &mut episode);
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("b")
    );
    state.release(&scope(), &identity("a")).unwrap();
    for alias in ["c", "b", "a"] {
        assert_eq!(
            choose(&state, &BTreeSet::new(), None).identity,
            identity(alias)
        );
    }
}

#[test]
fn tail_transition_respects_the_current_round_robin_queue_position() {
    for advance in 1..=2 {
        let state = V3ActiveKeySelectionState::default();
        configure(
            &state,
            V3SelectionStrategy::RoundRobin,
            V3ActiveKeyFailureAction::Tail,
        );
        let mut failed = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
        for _ in 0..advance {
            choose(&state, &BTreeSet::new(), None);
        }
        fail_four(&state, &mut failed);
        let expected = if advance == 1 {
            ["c", "b", "a"]
        } else {
            ["b", "c", "a"]
        };
        for alias in expected {
            assert_eq!(
                choose(&state, &BTreeSet::new(), None).identity,
                identity(alias),
                "failed A must rejoin behind the remaining logical queue"
            );
        }
    }
}

#[test]
fn concurrent_fourth_failure_requeues_once_and_invalidates_unsent_old_retries() {
    let state = Arc::new(V3ActiveKeySelectionState::default());
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Tail,
    );
    let old = choose(&state, &BTreeSet::new(), None);
    let episodes = (0..4)
        .map(|_| {
            let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
            episode.begin_attempt().unwrap();
            episode
        })
        .collect::<Vec<_>>();
    let threads = episodes
        .into_iter()
        .map(|mut episode| {
            let state = state.clone();
            std::thread::spawn(move || state.record_delivery_failure(&mut episode).unwrap())
        })
        .collect::<Vec<_>>();
    let feedback = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        feedback
            .iter()
            .filter(|outcome| outcome.transitioned)
            .count(),
        1
    );
    assert_eq!(
        state.snapshot(&scope()).unwrap().order,
        [identity("b"), identity("c"), identity("a")]
    );
    assert!(
        state.selectable(&scope(), &identity("a")),
        "new requests may eventually reach the tail"
    );
    assert!(
        !state.selection_current(&old),
        "old retry episodes lost their generation"
    );
}

#[test]
fn fourth_failure_accumulates_across_requests_without_duplicate_outcomes() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Tail,
    );
    let mut policy = state.snapshot(&scope()).unwrap().policy;
    policy.retries = 0;
    state
        .configure(
            scope(),
            policy,
            V3SelectionStrategy::ActiveQueue,
            &[identity("a"), identity("b"), identity("c")],
        )
        .unwrap();
    for count in 1..=4 {
        let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
        episode.begin_attempt().unwrap();
        assert!(!episode.can_retry(true));
        let feedback = state.record_delivery_failure(&mut episode).unwrap();
        assert_eq!(feedback.consecutive_failures, count);
        assert_eq!(feedback.transitioned, count == 4);
        assert!(!state.record_delivery_failure(&mut episode).unwrap().applied);
        state.close_failure(&mut episode).unwrap();
        assert_eq!(
            state.snapshot(&scope()).unwrap().order[0],
            identity(if count == 4 { "b" } else { "a" })
        );
    }
}

#[test]
fn third_failure_preserves_affinity_and_fourth_tail_invalidates_all_sessions() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::Sticky,
        V3ActiveKeyFailureAction::Tail,
    );
    let only_a = [identity("b"), identity("c")].into();
    for session in ["s1", "s2"] {
        let mut success = V3ActiveKeyEpisode::new(choose(&state, &only_a, Some(session)));
        success.begin_attempt().unwrap();
        state.accepted_success(&mut success).unwrap();
    }
    for count in 1..=4 {
        let mut episode = V3ActiveKeyEpisode::new(choose(&state, &only_a, None));
        episode.begin_attempt().unwrap();
        let feedback = state.record_delivery_failure(&mut episode).unwrap();
        assert_eq!(feedback.consecutive_failures, count);
        state.close_failure(&mut episode).unwrap();
        if count == 3 {
            assert_eq!(
                choose(&state, &BTreeSet::new(), Some("s1")).identity,
                identity("a")
            );
            assert_eq!(
                choose(&state, &BTreeSet::new(), Some("s2")).identity,
                identity("a")
            );
        }
    }
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("s1")).identity,
        identity("b")
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("s2")).identity,
        identity("c")
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("new")).identity,
        identity("a")
    );
}

#[test]
fn accepted_success_resets_streak_but_neutral_cancellation_does_not() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    for count in 1..=3 {
        episode.begin_attempt().unwrap();
        assert_eq!(
            state
                .record_delivery_failure(&mut episode)
                .unwrap()
                .consecutive_failures,
            count
        );
    }
    episode.begin_attempt().unwrap();
    assert!(state.accepted_success(&mut episode).unwrap());
    assert!(state.snapshot(&scope()).unwrap().held.is_empty());
    for count in 1..=3 {
        let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
        episode.begin_attempt().unwrap();
        assert_eq!(
            state
                .record_delivery_failure(&mut episode)
                .unwrap()
                .consecutive_failures,
            count
        );
        state.close_failure(&mut episode).unwrap();
    }
    let mut cancelled = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    cancelled.begin_attempt().unwrap();
    cancelled.cancel();
    assert!(
        !state
            .record_delivery_failure(&mut cancelled)
            .unwrap()
            .applied
    );
    let mut fourth = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    fourth.begin_attempt().unwrap();
    assert!(
        state
            .record_delivery_failure(&mut fourth)
            .unwrap()
            .transitioned
    );
}

#[test]
fn a_newer_failed_selection_cannot_suppress_an_accepted_old_success() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::Sticky,
        V3ActiveKeyFailureAction::Tail,
    );
    let mut old = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), Some("session")));
    old.begin_attempt().unwrap();
    let mut newer_failed =
        V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), Some("session")));
    newer_failed.begin_attempt().unwrap();
    state.record_delivery_failure(&mut newer_failed).unwrap();
    state.close_failure(&mut newer_failed).unwrap();
    assert!(state.accepted_success(&mut old).unwrap());
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("session")).identity,
        identity("a"),
        "only a newer successful replacement can supersede an accepted result"
    );
}

#[test]
fn late_old_session_success_cannot_replace_a_newer_successful_binding() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::Sticky,
        V3ActiveKeyFailureAction::Tail,
    );
    let mut old = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), Some("session")));
    old.begin_attempt().unwrap();
    let mut new = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), Some("session")));
    assert_eq!(new.selection.identity, identity("b"));
    new.begin_attempt().unwrap();
    assert!(state.accepted_success(&mut new).unwrap());
    assert!(state.accepted_success(&mut old).unwrap());
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("session")).identity,
        identity("b")
    );
}

#[test]
fn queue_success_retains_head_and_retries_count_only_sends() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    for _ in 0..3 {
        let selected = choose(&state, &BTreeSet::new(), None);
        assert_eq!(selected.identity, identity("a"));
        let mut episode = V3ActiveKeyEpisode::new(selected);
        assert!(!episode.can_retry(true));
        for send in 1..=4 {
            episode.begin_attempt().unwrap();
            assert_eq!(episode.can_retry(true), send < 4);
            assert!(!episode.can_retry(false));
        }
        assert!(episode.begin_attempt().is_none());
        assert!(state.accepted_success(&mut episode).unwrap());
        assert!(!state.close_failure(&mut episode).unwrap());
    }
}

#[test]
fn hold_release_and_stale_concurrent_outcomes_are_once_only() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    let selected = choose(&state, &BTreeSet::new(), Some("session"));
    let mut first = V3ActiveKeyEpisode::new(selected.clone());
    let mut concurrent = V3ActiveKeyEpisode::new(selected.clone());
    let mut late_success = V3ActiveKeyEpisode::new(selected);
    concurrent.begin_attempt();
    late_success.begin_attempt();
    fail_four(&state, &mut first);
    let preview = || {
        state
            .preview_choose(
                &scope(),
                &BTreeSet::from([identity("b")]),
                &BTreeSet::new(),
                Some("session"),
            )
            .unwrap()
            .unwrap()
    };
    let before_stale = preview();
    assert!(!state.accepted_success(&mut late_success).unwrap());
    assert_eq!(
        before_stale,
        preview(),
        "stale success advanced the live revision"
    );
    assert!(!late_success.can_begin_attempt());
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("b")
    );
    assert!(state.release(&scope(), &identity("a")).unwrap());
    assert!(
        state
            .record_delivery_failure(&mut concurrent)
            .unwrap()
            .stale
    );
    let snapshot = state.snapshot(&scope()).unwrap();
    assert!(snapshot.held.is_empty());
    assert_eq!(
        snapshot.order,
        vec![identity("b"), identity("c"), identity("a")]
    );
    assert!(!state.release(&scope(), &identity("a")).unwrap());
    assert_eq!(snapshot.order, state.snapshot(&scope()).unwrap().order);
    assert!(state.release(&scope(), &identity("inactive")).is_err());
}

#[test]
fn tail_cannot_cycle_in_same_request_and_cancel_has_no_disposition() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Tail,
    );
    let mut excluded = BTreeSet::new();
    for alias in ["a", "b", "c"] {
        let selection = choose(&state, &excluded, None);
        assert_eq!(selection.identity, identity(alias));
        excluded.insert(selection.identity.clone());
        let mut episode = V3ActiveKeyEpisode::new(selection);
        fail_four(&state, &mut episode);
        assert!(!state.close_failure(&mut episode).unwrap());
    }
    assert!(state
        .choose(&scope(), &excluded, &excluded, None)
        .unwrap()
        .is_none());
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("a")
    );
    let mut cancelled = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    cancelled.begin_attempt();
    cancelled.cancel();
    assert!(!state.close_failure(&mut cancelled).unwrap());
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("a")
    );
}

#[test]
fn p5_ws2_active_key_session_affinity_remains_explicit() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::Sticky,
        V3ActiveKeyFailureAction::Hold,
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("s")).identity,
        identity("a")
    );
    let b = choose(&state, &BTreeSet::new(), Some("s"));
    assert_eq!(
        b.identity,
        identity("b"),
        "provisional selection is not a binding"
    );
    let mut episode = V3ActiveKeyEpisode::new(b);
    episode.begin_attempt();
    assert!(state.accepted_success(&mut episode).unwrap());
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("s")).identity,
        identity("b")
    );
    let excluded = [identity("b")].into();
    assert_eq!(choose(&state, &excluded, Some("s")).identity, identity("c"));
    assert_eq!(
        choose(&state, &BTreeSet::new(), Some("s")).identity,
        identity("b")
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("a")
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("b")
    );
}

#[test]
fn concurrent_fresh_sessions_rotate_atomically() {
    let state = Arc::new(V3ActiveKeySelectionState::default());
    configure(
        &state,
        V3SelectionStrategy::RoundRobin,
        V3ActiveKeyFailureAction::Hold,
    );
    let threads = (0..30)
        .map(|index| {
            let state = state.clone();
            std::thread::spawn(move || {
                choose(&state, &BTreeSet::new(), Some(&index.to_string())).identity
            })
        })
        .collect::<Vec<_>>();
    let choices = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    for alias in ["a", "b", "c"] {
        assert_eq!(
            choices
                .iter()
                .filter(|chosen| **chosen == identity(alias))
                .count(),
            10
        );
    }
}

#[test]
fn persistent_holds_survive_reconstruction_release_and_scope_isolation() {
    let root = std::env::temp_dir().join(format!("routecodex-active-store-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("state.json");
    let state = V3ActiveKeySelectionState::from_file(&path).unwrap();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    fail_four(&state, &mut episode);
    drop(state);
    let state = V3ActiveKeySelectionState::from_file(&path).unwrap();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("b")
    );
    let other = V3ActiveKeyScope::new("other", "group", "default");
    let snapshot = state.snapshot(&scope()).unwrap();
    state
        .configure(
            other.clone(),
            snapshot.policy,
            snapshot.strategy,
            &snapshot.order,
        )
        .unwrap();
    assert!(state.selectable(&other, &identity("a")));
    state.release(&scope(), &identity("a")).unwrap();
    drop(state);
    let state = V3ActiveKeySelectionState::from_file(&path).unwrap();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    assert!(state.snapshot(&scope()).unwrap().held.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn persistence_error_is_explicit_and_keeps_safe_hold() {
    let root = std::env::temp_dir().join(format!(
        "routecodex-active-store-error-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let state_dir = root.join("state");
    let state_path = state_dir.join("state.json");
    let state = V3ActiveKeySelectionState::from_file(&state_path).unwrap();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    std::fs::create_dir_all(&state_path).unwrap();
    let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    for _ in 0..3 {
        episode.begin_attempt().unwrap();
        state.record_delivery_failure(&mut episode).unwrap();
    }
    episode.begin_attempt().unwrap();
    let feedback = state.record_delivery_failure(&mut episode).unwrap();
    assert!(feedback.applied);
    assert!(feedback.transitioned);
    assert!(feedback.durability_error.is_some());
    let snapshot = state.snapshot(&scope()).unwrap();
    assert!(snapshot.held.contains(&identity("a")));
    assert!(snapshot.persistence_error.is_some());
    assert_eq!(
        choose(&state, &BTreeSet::new(), None).identity,
        identity("b")
    );
    std::fs::remove_dir_all(&state_path).unwrap();
    state.release(&scope(), &identity("a")).unwrap();
    assert!(state
        .snapshot(&scope())
        .unwrap()
        .persistence_error
        .is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn tail_transition_does_not_persist_an_unchanged_held_set() {
    let root = std::env::temp_dir().join(format!(
        "routecodex-active-store-tail-error-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let state_dir = root.join("state");
    let state_path = state_dir.join("state.json");
    let state = V3ActiveKeySelectionState::from_file(&state_path).unwrap();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Tail,
    );
    std::fs::create_dir_all(&state_path).unwrap();
    let mut episode = V3ActiveKeyEpisode::new(choose(&state, &BTreeSet::new(), None));
    for _ in 0..3 {
        episode.begin_attempt().unwrap();
        state.record_delivery_failure(&mut episode).unwrap();
    }
    episode.begin_attempt().unwrap();
    let feedback = state.record_delivery_failure(&mut episode).unwrap();
    assert!(feedback.applied);
    assert!(feedback.transitioned);
    assert!(feedback.durability_error.is_none());
    assert!(state
        .snapshot(&scope())
        .unwrap()
        .persistence_error
        .is_none());
    std::fs::remove_dir_all(state_path).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn full_identity_and_each_scope_component_is_independent() {
    let state = V3ActiveKeySelectionState::default();
    configure(
        &state,
        V3SelectionStrategy::ActiveQueue,
        V3ActiveKeyFailureAction::Hold,
    );
    let selected = choose(&state, &BTreeSet::new(), None);
    let mut episode = V3ActiveKeyEpisode::new(selected);
    fail_four(&state, &mut episode);
    for component in 0..3 {
        let other = match component {
            0 => V3ActiveKeyScope::new("listener2", "group", "default"),
            1 => V3ActiveKeyScope::new("listener", "group2", "default"),
            _ => V3ActiveKeyScope::new("listener", "group", "default2"),
        };
        let snapshot = state.snapshot(&scope()).unwrap();
        state
            .configure(
                other.clone(),
                snapshot.policy,
                snapshot.strategy,
                &snapshot.order,
            )
            .unwrap();
        assert!(state.selectable(&other, &identity("a")));
    }
    let snapshot = state.snapshot(&scope()).unwrap();
    let interface = V3ActiveKeyIdentity::new("provider", "chat", "model", "a");
    let model = V3ActiveKeyIdentity::new("provider", "responses", "other-model", "a");
    let mut universe = snapshot.order;
    universe.extend([interface.clone(), model.clone()]);
    state
        .configure(scope(), snapshot.policy, snapshot.strategy, &universe)
        .unwrap();
    assert!(!state.selectable(&scope(), &identity("a")));
    assert!(state.selectable(&scope(), &interface));
    assert!(state.selectable(&scope(), &model));
}

fn rotation_providers(
    active_size: usize,
    members: &[&str],
) -> std::collections::BTreeMap<String, routecodex_v3_config::V3ProviderManifest> {
    let entries = members
        .iter()
        .map(|a| format!(r#"{{ alias = "{a}", api_key = "k-{a}" }}"#))
        .collect::<Vec<_>>()
        .join(", ");
    let member_list = members
        .iter()
        .map(|a| format!(r#""{a}""#))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!(
        r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.rot]
type = "responses"
base_url = "http://rot.invalid/v1"
default_model = "m"
account_rotation = {{ members = [{member_list}], active_size = {active_size} }}
auth = {{ type = "api_key", entries = [{entries}] }}
[providers.rot.models.m]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "rot", model = "m", priority = 1 }}]
"#
    );
    let manifest = routecodex_v3_config::compile_v3_config_05_manifest(
        routecodex_v3_config::parse_v3_config_02_authoring(&source).unwrap(),
    )
    .unwrap();
    manifest.providers.clone()
}

fn temp_rotation_path(label: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rcc-rotation-persist-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    root.join("account-rotation-0.0.0.0_4444.json")
}

#[test]
fn account_rotation_order_persists_evictions_and_reconciles_patrol_config_changes() {
    let path = temp_rotation_path("evict");
    let pid = String::from("rot");
    let now = std::time::Instant::now();

    let state = V3ActiveKeySelectionState::from_file(&path).unwrap();
    let providers = rotation_providers(2, &["d1", "d2", "g1", "g2"]);
    state.configure_provider_accounts(&providers);
    assert!(state.evict_provider_account_to_tail("rot", "d1"));
    assert!(state.evict_provider_account_to_tail("rot", "d2"));
    assert_eq!(
        state.preview_provider_accounts(std::iter::once(&pid), now)["rot"].active_aliases(),
        &["g1", "g2"]
    );
    assert!(path.exists());

    // Reload with identical config: evicted accounts remain at the tail.
    let reloaded = V3ActiveKeySelectionState::from_file(&path).unwrap();
    reloaded.configure_provider_accounts(&providers);
    assert_eq!(
        reloaded.preview_provider_accounts(std::iter::once(&pid), now)["rot"].active_aliases(),
        &["g1", "g2"]
    );

    // Reload with patrol changes: removed d1, kept d2/g1/g2, added brand-new n1.
    let patrol_providers = rotation_providers(2, &["d2", "g1", "g2", "n1"]);
    let patrol_reloaded = V3ActiveKeySelectionState::from_file(&path).unwrap();
    patrol_reloaded.configure_provider_accounts(&patrol_providers);
    assert_eq!(
        patrol_reloaded.preview_provider_accounts(std::iter::once(&pid), now)["rot"]
            .active_aliases(),
        &["n1", "g1"]
    );
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(raw["account_rotations"]["rot"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "d1"));

    // Corrupt state file fails closed.
    std::fs::write(&path, b"{not-json").unwrap();
    assert!(matches!(
        V3ActiveKeySelectionState::from_file(&path),
        Err(V3ActiveKeyStateError::Persistence(_))
    ));

    // Legacy {"holds": []} without account_rotations loads cleanly.
    std::fs::write(&path, br#"{"holds":[]}"#).unwrap();
    let legacy = V3ActiveKeySelectionState::from_file(&path).unwrap();
    legacy.configure_provider_accounts(&providers);
    assert_eq!(
        legacy.preview_provider_accounts(std::iter::once(&pid), now)["rot"].active_aliases(),
        &["d1", "d2"]
    );

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn single_slot_failure_rotation_persists_across_restart() {
    let path = temp_rotation_path("single-slot");
    let pid = String::from("rot");
    let now = std::time::Instant::now();
    let providers = rotation_providers(1, &["a", "b", "c"]);

    let state = V3ActiveKeySelectionState::from_file(&path).unwrap();
    state.configure_provider_accounts(&providers);
    let sel = state.preview_provider_accounts(std::iter::once(&pid), now)["rot"].clone();
    assert_eq!(sel.alias(), "a");
    assert!(state.begin_provider_account_dispatch(&sel, now));
    state.advance_provider_account_after_failure(&sel);

    let reloaded = V3ActiveKeySelectionState::from_file(&path).unwrap();
    reloaded.configure_provider_accounts(&providers);
    assert_eq!(
        reloaded.preview_provider_accounts(std::iter::once(&pid), now)["rot"].alias(),
        "b"
    );

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn model_failovers_persist_reload_and_load_legacy_files() {
    let path = temp_rotation_path("model-failover");
    let state = V3ActiveKeySelectionState::from_file(&path).unwrap();
    state.with_model_failovers(true, |rings, retained| {
        rings.insert(
            "xc".into(),
            routecodex_v3_target::V3ProviderModelFailoverRing {
                models: vec!["gpt-6.3-astra".into(), "gpt-6.1-sol".into()],
                active_index: 1,
                failed_in_cycle: 1,
                exhausted: false,
            },
        );
        retained.insert("xc".into(), "gpt-6.1-sol".into());
        ((), true)
    });
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["model_failovers"]["xc"], "gpt-6.1-sol");

    let reloaded = V3ActiveKeySelectionState::from_file(&path).unwrap();
    let saved = reloaded.with_model_failovers(false, |_, retained| (retained.clone(), false));
    assert_eq!(saved.get("xc").map(String::as_str), Some("gpt-6.1-sol"));

    // Legacy file without model_failovers loads cleanly.
    std::fs::write(&path, br#"{"holds":[]}"#).unwrap();
    let legacy = V3ActiveKeySelectionState::from_file(&path).unwrap();
    let empty = legacy.with_model_failovers(false, |_, retained| (retained.clone(), false));
    assert!(empty.is_empty());

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn identity_and_scope_require_non_empty_fields() {
    for (provider, interface, model, alias, field) in [
        ("", "responses", "model", "a", "provider_id"),
        ("provider", " ", "model", "a", "interface_id"),
        ("provider", "responses", "\t", "a", "model_id"),
        ("provider", "responses", "model", "  ", "auth_alias"),
    ] {
        assert_eq!(
            V3ActiveKeyIdentity::try_new(provider, interface, model, alias),
            Err(V3ActiveKeyIdentityError::EmptyField(field))
        );
    }
    for (listener, group, pool, field) in [
        ("", "group", "default", "listener_id"),
        ("listener", " ", "default", "routing_group_id"),
        ("listener", "group", "\t", "pool_id"),
    ] {
        assert_eq!(
            V3ActiveKeyScope::try_new(listener, group, pool),
            Err(V3ActiveKeyScopeError::EmptyField(field))
        );
    }
}

#[test]
fn identity_and_scope_deserialization_fails_fast_on_empty_fields() {
    let decoded: V3ActiveKeyIdentity = serde_json::from_str(
        r#"{"provider_id":"p","interface_id":"responses","model_id":"m","auth_alias":"a"}"#,
    )
    .unwrap();
    assert_eq!(
        decoded,
        V3ActiveKeyIdentity::new("p", "responses", "m", "a")
    );
    assert!(serde_json::from_str::<V3ActiveKeyIdentity>(
        r#"{"provider_id":"","interface_id":"responses","model_id":"m","auth_alias":"a"}"#
    )
    .is_err());
    assert!(serde_json::from_str::<V3ActiveKeyScope>(
        r#"{"listener_id":"listener","routing_group_id":"group","pool_id":" "}"#
    )
    .is_err());
}

#[test]
fn persisted_state_rejects_empty_identity_and_scope_fields() {
    let path = temp_rotation_path("sealed-open-fields");
    std::fs::write(
        &path,
        br#"{"holds":[{"scope":{"listener_id":"listener","routing_group_id":"group","pool_id":"default"},"held":[{"provider_id":"provider","interface_id":"responses","model_id":"model","auth_alias":""}]}]}"#,
    )
    .unwrap();
    let error = V3ActiveKeySelectionState::from_file(&path).unwrap_err();
    assert!(
        matches!(&error, V3ActiveKeyStateError::Persistence(message) if message.contains("auth_alias")),
        "unexpected error: {error:?}"
    );
    std::fs::write(
        &path,
        br#"{"holds":[{"scope":{"listener_id":"","routing_group_id":"group","pool_id":"default"},"held":[]}]}"#,
    )
    .unwrap();
    let error = V3ActiveKeySelectionState::from_file(&path).unwrap_err();
    assert!(
        matches!(&error, V3ActiveKeyStateError::Persistence(message) if message.contains("listener_id")),
        "unexpected error: {error:?}"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
