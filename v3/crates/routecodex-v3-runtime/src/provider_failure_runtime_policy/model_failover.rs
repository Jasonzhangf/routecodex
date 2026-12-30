use routecodex_v3_config::table_fsm::decide_one;
use routecodex_v3_config::{V3Config05ManifestPublished, V3ProviderManifest};
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderResp14Raw};
use routecodex_v3_target::{
    V3ActiveKeyIdentity, V3ActiveKeySelectionState, V3ProviderModelFailoverRing,
    V3Target09CandidateSetExpanded, V3Target10ConcreteProviderSelected, V3TargetCandidate,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failover404Action {
    Noop,
    FlipNext,
    MarkExhausted,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct Failover404Rule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    already_exhausted: bool,
    model_matches_active: bool,
    next_cycle_exhausts_ring: bool,
    action: Failover404Action,
}

// @table:decisions object=ProviderModelFailover404 module=runtime
#[rustfmt::skip]
const PROVIDER_MODEL_FAILOVER_404_RULES: &[Failover404Rule] = &[
    Failover404Rule { state: "Exhausted", fact: "already_exhausted_mismatch_below", op: "Noop", already_exhausted: true, model_matches_active: false, next_cycle_exhausts_ring: false, action: Failover404Action::Noop },
    Failover404Rule { state: "Exhausted", fact: "already_exhausted_mismatch_limit", op: "Noop", already_exhausted: true, model_matches_active: false, next_cycle_exhausts_ring: true, action: Failover404Action::Noop },
    Failover404Rule { state: "Exhausted", fact: "already_exhausted_match_below", op: "Noop", already_exhausted: true, model_matches_active: true, next_cycle_exhausts_ring: false, action: Failover404Action::Noop },
    Failover404Rule { state: "Exhausted", fact: "already_exhausted_match_limit", op: "Noop", already_exhausted: true, model_matches_active: true, next_cycle_exhausts_ring: true, action: Failover404Action::Noop },
    Failover404Rule { state: "Active", fact: "stale_model_mismatch_below", op: "Noop", already_exhausted: false, model_matches_active: false, next_cycle_exhausts_ring: false, action: Failover404Action::Noop },
    Failover404Rule { state: "Active", fact: "stale_model_mismatch_limit", op: "Noop", already_exhausted: false, model_matches_active: false, next_cycle_exhausts_ring: true, action: Failover404Action::Noop },
    Failover404Rule { state: "Active", fact: "active_model_404_advance", op: "FlipNext", already_exhausted: false, model_matches_active: true, next_cycle_exhausts_ring: false, action: Failover404Action::FlipNext },
    Failover404Rule { state: "Active", fact: "active_model_404_exhaust_ring", op: "MarkExhausted", already_exhausted: false, model_matches_active: true, next_cycle_exhausts_ring: true, action: Failover404Action::MarkExhausted },
];

fn decide_failover_404(
    already_exhausted: bool,
    model_matches_active: bool,
    next_cycle_exhausts_ring: bool,
) -> Failover404Action {
    decide_one(
        PROVIDER_MODEL_FAILOVER_404_RULES,
        |rule| {
            rule.already_exhausted == already_exhausted
                && rule.model_matches_active == model_matches_active
                && rule.next_cycle_exhausts_ring == next_cycle_exhausts_ring
        },
        |rule| rule.action,
    )
    .expect("ProviderModelFailover404 table must cover all boolean combinations")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum V3ProviderModelFailoverState {
    Active(String),
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum V3ProviderModelFailoverOutcome {
    UnmanagedOrStale,
    Flipped {
        from: String,
        to: String,
        failed_in_cycle: usize,
        total: usize,
    },
    Exhausted {
        failed: String,
        total: usize,
    },
}

pub fn configure_v3_provider_model_failovers(
    keys: &V3ActiveKeySelectionState,
    providers: &BTreeMap<String, V3ProviderManifest>,
) {
    keys.with_model_failovers(false, |rings, retained| {
        *rings = providers
            .iter()
            .filter(|(_, provider)| provider.enabled)
            .filter_map(|(id, provider)| {
                let models = provider.model_failover.as_ref()?.models.clone();
                let active_index = retained
                    .get(id)
                    .and_then(|saved| models.iter().position(|model| model == saved))
                    .unwrap_or(0);
                Some((
                    id.clone(),
                    V3ProviderModelFailoverRing {
                        models,
                        active_index,
                        failed_in_cycle: 0,
                        exhausted: false,
                    },
                ))
            })
            .collect();
        ((), false)
    });
}

pub(crate) fn provider_model_failover_state(
    keys: &V3ActiveKeySelectionState,
    provider_id: &str,
    model_id: &str,
) -> Option<V3ProviderModelFailoverState> {
    keys.with_model_failovers(false, |rings, _| {
        let state = rings.get(provider_id).and_then(|ring| {
            ring.models.iter().any(|model| model == model_id).then(|| {
                if ring.exhausted {
                    V3ProviderModelFailoverState::Exhausted
                } else {
                    V3ProviderModelFailoverState::Active(ring.models[ring.active_index].clone())
                }
            })
        });
        (state, false)
    })
}

pub(crate) fn record_provider_model_404(
    keys: &V3ActiveKeySelectionState,
    provider_id: &str,
    failed_model_id: &str,
) -> V3ProviderModelFailoverOutcome {
    keys.with_model_failovers(true, |rings, retained| {
        let Some(ring) = rings.get_mut(provider_id) else {
            return (V3ProviderModelFailoverOutcome::UnmanagedOrStale, false);
        };
        let total = ring.models.len();
        let model_matches_active = ring
            .models
            .get(ring.active_index)
            .is_some_and(|model| model == failed_model_id);
        let next_cycle_exhausts_ring = ring.failed_in_cycle.saturating_add(1) >= total;
        match decide_failover_404(
            ring.exhausted,
            model_matches_active,
            next_cycle_exhausts_ring,
        ) {
            Failover404Action::Noop => (V3ProviderModelFailoverOutcome::UnmanagedOrStale, false),
            Failover404Action::MarkExhausted => {
                ring.failed_in_cycle = ring.failed_in_cycle.saturating_add(1);
                ring.exhausted = true;
                (
                    V3ProviderModelFailoverOutcome::Exhausted {
                        failed: failed_model_id.to_owned(),
                        total,
                    },
                    false,
                )
            }
            Failover404Action::FlipNext => {
                let from = ring.models[ring.active_index].clone();
                ring.failed_in_cycle = ring.failed_in_cycle.saturating_add(1);
                ring.active_index = (ring.active_index + 1) % total;
                let to = ring.models[ring.active_index].clone();
                let failed_in_cycle = ring.failed_in_cycle;
                retained.insert(provider_id.to_owned(), to.clone());
                (
                    V3ProviderModelFailoverOutcome::Flipped {
                        from,
                        to,
                        failed_in_cycle,
                        total,
                    },
                    true,
                )
            }
        }
    })
}

pub(crate) fn record_provider_model_success(
    keys: &V3ActiveKeySelectionState,
    provider_id: &str,
    model_id: &str,
) {
    keys.with_model_failovers(false, |rings, _| {
        if let Some(ring) = rings.get_mut(provider_id) {
            if !ring.exhausted
                && ring.failed_in_cycle > 0
                && ring
                    .models
                    .get(ring.active_index)
                    .is_some_and(|model| model == model_id)
            {
                ring.failed_in_cycle = 0;
            }
        }
        ((), false)
    });
}

fn remap_candidate_slice(
    manifest: &V3Config05ManifestPublished,
    keys: &V3ActiveKeySelectionState,
    candidates: Vec<V3TargetCandidate>,
) -> Vec<V3TargetCandidate> {
    candidates
        .into_iter()
        .filter_map(|mut candidate| {
            match provider_model_failover_state(keys, &candidate.provider_id, &candidate.model_id) {
                None => Some(candidate),
                Some(V3ProviderModelFailoverState::Exhausted) => None,
                Some(V3ProviderModelFailoverState::Active(active_model_id)) => {
                    if candidate.model_id != active_model_id {
                        let model = manifest
                            .providers
                            .get(&candidate.provider_id)?
                            .models
                            .get(&active_model_id)?;
                        candidate.model_id = model.id.clone();
                        candidate.wire_model = model.wire_name.clone();
                        candidate.max_context_tokens = model.max_context_tokens;
                        candidate.max_tokens = model.max_tokens;
                        candidate.model_capabilities = model.capabilities.clone();
                        candidate.model_availability = model.availability.clone();
                        candidate.web_search_execution_mode = model.web_search_execution_mode;
                        candidate.context_token_estimate_scale_bps =
                            model.context_token_estimate_scale_bps;
                    }
                    Some(candidate)
                }
            }
        })
        .collect()
}

fn dedupe_candidates(candidates: Vec<V3TargetCandidate>) -> Vec<V3TargetCandidate> {
    let mut index_by_identity: BTreeMap<V3ActiveKeyIdentity, usize> = BTreeMap::new();
    let mut out: Vec<V3TargetCandidate> = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let identity = candidate.active_key_identity();
        if let Some(&idx) = index_by_identity.get(&identity) {
            let existing = &mut out[idx];
            existing.default_pool_member |= candidate.default_pool_member;
            for occ in candidate.occurrences {
                if !existing.occurrences.contains(&occ) {
                    existing.occurrences.push(occ);
                }
            }
            for pool_id in candidate.pool_ids {
                if !existing.pool_ids.contains(&pool_id) {
                    existing.pool_ids.push(pool_id);
                }
            }
        } else {
            index_by_identity.insert(identity, out.len());
            out.push(candidate);
        }
    }
    out
}

pub(crate) fn apply_provider_model_failovers(
    manifest: &V3Config05ManifestPublished,
    keys: Option<&V3ActiveKeySelectionState>,
    expanded: &mut V3Target09CandidateSetExpanded,
) {
    let Some(keys) = keys else {
        return;
    };
    let remapped = remap_candidate_slice(manifest, keys, std::mem::take(&mut expanded.candidates));
    expanded.candidates = dedupe_candidates(remapped);
    expanded.occurrence_candidates = remap_candidate_slice(
        manifest,
        keys,
        std::mem::take(&mut expanded.occurrence_candidates),
    );
}

pub(crate) fn selection_model_current(
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&V3ActiveKeySelectionState>,
) -> bool {
    let Some(keys) = keys else {
        return true;
    };
    match provider_model_failover_state(
        keys,
        &selected.candidate.provider_id,
        &selected.candidate.model_id,
    ) {
        None => true,
        Some(V3ProviderModelFailoverState::Active(active)) => active == selected.candidate.model_id,
        Some(V3ProviderModelFailoverState::Exhausted) => false,
    }
}

pub(crate) fn observe_dispatch_result(
    result: &Result<V3ProviderResp14Raw, V3ProviderError>,
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&V3ActiveKeySelectionState>,
) {
    let Some(keys) = keys else {
        return;
    };
    let provider_id = &selected.candidate.provider_id;
    let model_id = &selected.candidate.model_id;
    match result {
        Ok(raw) if (200..300).contains(&raw.status()) => {
            record_provider_model_success(keys, provider_id, model_id);
        }
        Err(error) => {
            if super::account_rotation::provider_error_http_status(error) == Some(404) {
                match record_provider_model_404(keys, provider_id, model_id) {
                    V3ProviderModelFailoverOutcome::UnmanagedOrStale => {}
                    V3ProviderModelFailoverOutcome::Flipped {
                        from,
                        to,
                        failed_in_cycle,
                        total,
                    } => {
                        eprintln!(
                            "[model-failover] provider={provider_id} 404 on {from}; flipped active model to {to} ({failed_in_cycle}/{total} failed in cycle)"
                        );
                    }
                    V3ProviderModelFailoverOutcome::Exhausted { failed, total } => {
                        eprintln!(
                            "[model-failover] provider={provider_id} 404 on {failed}; all {total} models exhausted in cycle, skipping provider until restart"
                        );
                    }
                }
            }
        }
        Ok(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    use routecodex_v3_provider_responses::V3ProviderHttpFailure;
    use routecodex_v3_target::{V3TargetInterpreter, V3TargetOccurrence};
    use std::path::PathBuf;

    fn temp_state_path(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "routecodex-v3-model-failover-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("account-rotation-0.0.0.0_4444.json")
    }

    fn fixture_manifest_and_expanded(
    ) -> (V3Config05ManifestPublished, V3Target09CandidateSetExpanded) {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.main]
bind = "127.0.0.1"
port = 4444
routing_group = "main"
endpoints = ["responses"]
[servers.main.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.xc]
type = "responses"
base_url = "https://example.invalid/v1"
default_model = "gpt-6.3-astra"
model_failover = { models = ["gpt-6.3-astra", "gpt-6.1-sol"] }
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "secret" }] }
[providers.xc.models."gpt-6.3-astra"]
wire_name = "gpt-6.3-astra"
max_context_tokens = 200000
[providers.xc.models."gpt-6.1-sol"]
wire_name = "gpt-6.1-sol-wire"
max_context_tokens = 128000
[route_groups.main.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "xc", model = "gpt-6.3-astra", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap();
        let hit = crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
            &manifest,
            "main",
            "responses",
            "/v1/responses",
            &serde_json::json!({"model": "gpt-6.3-astra", "input": "hi"}),
            0,
        )
        .unwrap();
        let interp = V3TargetInterpreter::default();
        let expanded = interp
            .expand_candidates(&manifest, interp.classify_kind(hit), 0)
            .unwrap();
        (manifest, expanded)
    }

    fn selected_from(
        expanded: &V3Target09CandidateSetExpanded,
    ) -> V3Target10ConcreteProviderSelected {
        let candidate = expanded.candidates[0].clone();
        V3Target10ConcreteProviderSelected {
            occurrence: V3TargetOccurrence {
                pool_id: "default".into(),
                tier_index: 0,
                plan_index: 0,
            },
            route: expanded.route.clone(),
            candidate,
            candidate_count: expanded.candidates.len(),
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
            active_selection: None,
            account_rotation: None,
            selected_via_auto_cooldown_revival: false,
        }
    }

    fn http_err(status: u16) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Err(V3ProviderError::HttpStatus {
            response: Box::new(V3ProviderHttpFailure {
                request_id: "req-1".into(),
                provider_id: "xc".into(),
                status,
                headers: Vec::new(),
                body: br#"{"error":{"message":"err"}}"#.to_vec(),
                body_read_failure: None,
            }),
        })
    }

    #[test]
    fn failover_404_table_covers_all_boolean_combinations() {
        for exhausted in [false, true] {
            for matches in [false, true] {
                for next_exhausts in [false, true] {
                    let expected = if exhausted || !matches {
                        Failover404Action::Noop
                    } else if next_exhausts {
                        Failover404Action::MarkExhausted
                    } else {
                        Failover404Action::FlipNext
                    };
                    assert_eq!(
                        decide_failover_404(exhausted, matches, next_exhausts),
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn one_strike_404_flips_persists_dedupes_resets_on_2xx_and_exhausts_on_full_cycle() {
        let path = temp_state_path("lifecycle");
        let (manifest, expanded) = fixture_manifest_and_expanded();
        let keys = V3ActiveKeySelectionState::from_file(&path).unwrap();
        configure_v3_provider_model_failovers(&keys, &manifest.providers);

        assert_eq!(
            provider_model_failover_state(&keys, "xc", "gpt-6.3-astra"),
            Some(V3ProviderModelFailoverState::Active("gpt-6.3-astra".into()))
        );

        // Non-404 errors never flip.
        let sel_a = selected_from(&expanded);
        for status in [401, 403, 429, 500, 502, 503] {
            observe_dispatch_result(&http_err(status), &sel_a, Some(&keys));
        }
        assert_eq!(
            provider_model_failover_state(&keys, "xc", "gpt-6.3-astra"),
            Some(V3ProviderModelFailoverState::Active("gpt-6.3-astra".into()))
        );

        // 1-strike 404 flips to gpt-6.1-sol and persists.
        assert_eq!(
            record_provider_model_404(&keys, "xc", "gpt-6.3-astra"),
            V3ProviderModelFailoverOutcome::Flipped {
                from: "gpt-6.3-astra".into(),
                to: "gpt-6.1-sol".into(),
                failed_in_cycle: 1,
                total: 2,
            }
        );
        // Stale preplanned selection for gpt-6.3-astra is invalidated.
        assert!(!selection_model_current(&sel_a, Some(&keys)));
        // Duplicate concurrent 404 on gpt-6.3-astra is a strict no-op.
        assert_eq!(
            record_provider_model_404(&keys, "xc", "gpt-6.3-astra"),
            V3ProviderModelFailoverOutcome::UnmanagedOrStale
        );

        // Remap rewrites model_id, wire_model, and max_context_tokens.
        let mut remapped = expanded.clone();
        apply_provider_model_failovers(&manifest, Some(&keys), &mut remapped);
        assert_eq!(remapped.candidates.len(), 1);
        assert_eq!(remapped.candidates[0].model_id, "gpt-6.1-sol");
        assert_eq!(remapped.candidates[0].wire_model, "gpt-6.1-sol-wire");
        assert_eq!(remapped.candidates[0].max_context_tokens, Some(128000));
        assert_eq!(remapped.occurrence_candidates[0].model_id, "gpt-6.1-sol");
        let sel_b = selected_from(&remapped);
        assert!(selection_model_current(&sel_b, Some(&keys)));

        // Reloading from disk restores gpt-6.1-sol with failed_in_cycle = 0.
        let reloaded = V3ActiveKeySelectionState::from_file(&path).unwrap();
        configure_v3_provider_model_failovers(&reloaded, &manifest.providers);
        assert_eq!(
            provider_model_failover_state(&reloaded, "xc", "gpt-6.3-astra"),
            Some(V3ProviderModelFailoverState::Active("gpt-6.1-sol".into()))
        );

        // 2xx on active model resets cycle so 404 flips back instead of exhausting.
        let ok_raw = V3ProviderResp14Raw::from_json("req-ok", "xc", 200, Vec::new(), "{}");
        observe_dispatch_result(&Ok(ok_raw), &sel_b, Some(&keys));
        assert_eq!(
            record_provider_model_404(&keys, "xc", "gpt-6.1-sol"),
            V3ProviderModelFailoverOutcome::Flipped {
                from: "gpt-6.1-sol".into(),
                to: "gpt-6.3-astra".into(),
                failed_in_cycle: 1,
                total: 2,
            }
        );

        // Consecutive 404 on the remaining model with no 2xx marks ring exhausted.
        assert_eq!(
            record_provider_model_404(&keys, "xc", "gpt-6.3-astra"),
            V3ProviderModelFailoverOutcome::Exhausted {
                failed: "gpt-6.3-astra".into(),
                total: 2,
            }
        );
        let mut dropped = expanded;
        apply_provider_model_failovers(&manifest, Some(&keys), &mut dropped);
        assert!(dropped.candidates.is_empty());
        assert!(dropped.occurrence_candidates.is_empty());
        assert!(!selection_model_current(&sel_a, Some(&keys)));

        // Restart clears exhausted flag in memory while keeping persisted active model.
        let after_restart = V3ActiveKeySelectionState::from_file(&path).unwrap();
        configure_v3_provider_model_failovers(&after_restart, &manifest.providers);
        assert_eq!(
            provider_model_failover_state(&after_restart, "xc", "gpt-6.3-astra"),
            Some(V3ProviderModelFailoverState::Active("gpt-6.3-astra".into()))
        );

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
