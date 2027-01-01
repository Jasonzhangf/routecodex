//! Thin RAII provider concurrency slot store shell driving `concurrency_admit` circuit.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipeline_runtime::ontology::CompositeChip;
use tokio::sync::Notify;
use v4_config::CompiledProvider;
use v4_ontology::sealed::ProviderId;
use v4_router::{
    v4_router_concurrency_admit_circuit, ConcurrencyAdmitInput, ConcurrencyAdmitOutcome,
    DEFAULT_CONCURRENCY_ADMIT_POLICY,
};

#[derive(Default)]
struct SlotInner {
    leases: HashMap<ProviderId, Vec<(u64, Instant)>>,
    notifiers: HashMap<ProviderId, Arc<Notify>>,
}

/// Shared per-provider in-flight lease counter with stale-lease reclamation and wakeups.
#[derive(Default)]
pub struct SlotStore {
    inner: Arc<Mutex<SlotInner>>,
    next_lease_id: AtomicU64,
}

/// RAII lease guard releasing a provider concurrency slot and waking queued waiters on drop.
pub struct SlotLeaseGuard {
    inner: Arc<Mutex<SlotInner>>,
    provider_id: ProviderId,
    lease_id: u64,
}

impl Drop for SlotLeaseGuard {
    fn drop(&mut self) {
        let notify = if let Ok(mut guard) = self.inner.lock() {
            if let Some(list) = guard.leases.get_mut(&self.provider_id) {
                list.retain(|(id, _)| *id != self.lease_id);
            }
            guard.notifiers.get(&self.provider_id).cloned()
        } else {
            None
        };
        if let Some(n) = notify {
            n.notify_waiters();
        }
    }
}

fn reclaim_stale(list: &mut Vec<(u64, Instant)>, stale_lease_ms: u64, now: Instant) {
    if stale_lease_ms == 0 {
        return;
    }
    let max_age = Duration::from_millis(stale_lease_ms);
    list.retain(|(_, leased_at)| now.saturating_duration_since(*leased_at) < max_age);
}

impl SlotStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_count(&self, pid: &ProviderId, stale_lease_ms: u64) -> usize {
        let now = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        if let Some(list) = guard.leases.get_mut(pid) {
            reclaim_stale(list, stale_lease_ms, now);
            list.len()
        } else {
            0
        }
    }

    pub fn try_acquire(
        &self,
        pid: &ProviderId,
        max_in_flight: u32,
        stale_lease_ms: u64,
    ) -> Option<SlotLeaseGuard> {
        let now = Instant::now();
        let mut guard = self.inner.lock().ok()?;
        let list = guard.leases.entry(pid.clone()).or_default();
        reclaim_stale(list, stale_lease_ms, now);
        if list.len() >= max_in_flight as usize {
            return None;
        }
        let lease_id = self.next_lease_id.fetch_add(1, Ordering::Relaxed) + 1;
        list.push((lease_id, now));
        Some(SlotLeaseGuard {
            inner: Arc::clone(&self.inner),
            provider_id: pid.clone(),
            lease_id,
        })
    }

    pub fn notify_for(&self, pid: &ProviderId) -> Arc<Notify> {
        let Ok(mut guard) = self.inner.lock() else {
            return Arc::new(Notify::new());
        };
        guard
            .notifiers
            .entry(pid.clone())
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone()
    }

    /// Snapshot active in-flight lease counts per provider (used by monitoring/WebUI).
    pub fn in_flight_snapshot(&self, stale_lease_ms: u64) -> Vec<(String, usize)> {
        let now = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        let mut out: Vec<(String, usize)> = guard
            .leases
            .iter_mut()
            .filter_map(|(pid, list)| {
                reclaim_stale(list, stale_lease_ms, now);
                (!list.is_empty()).then(|| (pid.as_str().to_owned(), list.len()))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// Acquire a provider slot following its compiled `concurrency` policy and admission circuit.
pub async fn acquire_provider_slot(
    store: &SlotStore,
    provider_cfg: &CompiledProvider,
    provider_id: &ProviderId,
) -> Result<Option<SlotLeaseGuard>, &'static str> {
    let policy = provider_cfg.concurrency();
    let Some(max_in_flight) = policy.max_in_flight() else {
        return Ok(None);
    };
    let stale_ms = policy.stale_lease_ms();
    let acquire_timeout_ms = policy.acquire_timeout_ms();
    let wait_until_slot = policy.wait_until_slot();
    let ladder = policy.backoff_ladder_ms().to_vec();
    let started = Instant::now();
    let mut wait_attempt: usize = 0;
    let circuit = v4_router_concurrency_admit_circuit();
    let notify = store.notify_for(provider_id);

    loop {
        let active = store.active_count(provider_id, stale_ms);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let decision = circuit
            .run(
                &DEFAULT_CONCURRENCY_ADMIT_POLICY,
                ConcurrencyAdmitInput {
                    max_in_flight: Some(max_in_flight),
                    active_in_flight: active,
                    wait_until_slot,
                    elapsed_wait_ms: elapsed_ms,
                    acquire_timeout_ms,
                    wait_attempt,
                    backoff_ladder_ms: ladder.clone(),
                },
            )
            .map_err(|_| "CONCURRENCY_SLOT_BUSY")?;

        match decision {
            ConcurrencyAdmitOutcome::AcquireImmediate => {
                if let Some(guard) = store.try_acquire(provider_id, max_in_flight, stale_ms) {
                    return Ok(Some(guard));
                }
            }
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms } => {
                wait_attempt = wait_attempt.saturating_add(1);
                tokio::select! {
                    _ = notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                }
            }
            ConcurrencyAdmitOutcome::RejectBusyFailover => {
                return Err("CONCURRENCY_SLOT_BUSY");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_store_enforces_cap_releases_on_drop_and_reclaims_stale() {
        let store = SlotStore::new();
        let pid = ProviderId::parse("omlx").expect("valid provider id");
        let g1 = store.try_acquire(&pid, 2, 60_000).expect("slot 1");
        let g2 = store.try_acquire(&pid, 2, 60_000).expect("slot 2");
        assert!(store.try_acquire(&pid, 2, 60_000).is_none(), "capped at 2");
        assert_eq!(store.active_count(&pid, 60_000), 2);
        assert_eq!(store.in_flight_snapshot(60_000), vec![("omlx".to_owned(), 2)]);
        drop(g1);
        assert_eq!(store.active_count(&pid, 60_000), 1);
        let g3 = store.try_acquire(&pid, 2, 60_000).expect("slot freed on drop");
        drop(g2);
        drop(g3);
        assert_eq!(store.active_count(&pid, 60_000), 0);

        let _stale = store.try_acquire(&pid, 1, 1).expect("stale slot");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(store.active_count(&pid, 1), 0, "stale lease reclaimed");
        assert!(store.try_acquire(&pid, 1, 1).is_some());
    }
}
