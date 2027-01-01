//! Thin RAII per-(provider, key) concurrency slot store shell with strict FIFO
//! waiter queue, local overload backoff state, and `concurrency_admit` circuit.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipeline_runtime::ontology::CompositeChip;
use tokio::sync::Notify;
use v4_config::{CompiledProvider, ConfigManifest};
use v4_error::resolve_local_overload_backoff_ms;
use v4_ontology::sealed::ProviderId;
use v4_router::{
    v4_router_concurrency_admit_circuit, ConcurrencyAdmitInput, ConcurrencyAdmitOutcome,
    DEFAULT_CONCURRENCY_ADMIT_POLICY,
};

pub type SlotKey = (ProviderId, String);

#[derive(Default)]
struct LocalOverloadState {
    consecutive_failures: u32,
    backoff_until: Option<tokio::time::Instant>,
}

#[derive(Default)]
struct SlotInner {
    leases: HashMap<SlotKey, Vec<(u64, Instant)>>,
    fifo_queues: HashMap<SlotKey, VecDeque<u64>>,
    local_overload: HashMap<SlotKey, LocalOverloadState>,
}

/// Shared per-(provider, key) in-flight lease store with FIFO waiting,
/// stale-lease reclamation, local overload backoff, and release wakeups.
pub struct SlotStore {
    inner: Arc<Mutex<SlotInner>>,
    slot_released: Arc<Notify>,
    fifo_changed: Arc<Notify>,
    next_lease_id: AtomicU64,
    next_ticket_id: AtomicU64,
}

impl Default for SlotStore {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SlotInner::default())),
            slot_released: Arc::new(Notify::new()),
            fifo_changed: Arc::new(Notify::new()),
            next_lease_id: AtomicU64::new(0),
            next_ticket_id: AtomicU64::new(0),
        }
    }
}

/// RAII lease guard releasing a `(provider, key)` concurrency slot and waking waiters on drop.
pub struct SlotLeaseGuard {
    inner: Arc<Mutex<SlotInner>>,
    slot_released: Arc<Notify>,
    key: SlotKey,
    lease_id: u64,
}

impl Drop for SlotLeaseGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(list) = guard.leases.get_mut(&self.key) {
                list.retain(|(id, _)| *id != self.lease_id);
                if list.is_empty() {
                    guard.leases.remove(&self.key);
                }
            }
        }
        self.slot_released.notify_waiters();
    }
}

/// RAII strict FIFO waiter ticket; dropping (including on cancellation) promotes the next waiter.
pub struct FifoWaiterTicket {
    inner: Arc<Mutex<SlotInner>>,
    fifo_changed: Arc<Notify>,
    key: SlotKey,
    ticket_id: u64,
}

impl Drop for FifoWaiterTicket {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(queue) = guard.fifo_queues.get_mut(&self.key) {
                queue.retain(|id| *id != self.ticket_id);
                if queue.is_empty() {
                    guard.fifo_queues.remove(&self.key);
                }
            }
        }
        self.fifo_changed.notify_waiters();
    }
}

fn reclaim_stale(list: &mut Vec<(u64, Instant)>, stale_lease_ms: u64, now: Instant) {
    if stale_lease_ms == 0 {
        return;
    }
    let max_age = Duration::from_millis(stale_lease_ms);
    list.retain(|(_, leased_at)| now.saturating_duration_since(*leased_at) < max_age);
}

fn slot_key(pid: &ProviderId, key_alias: &str) -> SlotKey {
    (pid.clone(), key_alias.to_owned())
}

impl SlotStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn slot_released_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.slot_released.notified()
    }

    /// Wait until any concurrency slot releases or `max_wait` (capped at 500ms) elapses.
    pub async fn wait_for_any_slot_release(&self, max_wait: Duration) {
        let wait = max_wait.min(Duration::from_millis(500));
        if wait.is_zero() {
            return;
        }
        let notified = self.slot_released.notified();
        tokio::pin!(notified);
        let _ = tokio::time::timeout(wait, notified).await;
    }

    /// Total active leases across all keys of `pid` (used by monitoring/WebUI).
    pub fn active_count(&self, pid: &ProviderId, stale_lease_ms: u64) -> usize {
        let now = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        let mut total = 0usize;
        for ((p, _), list) in guard.leases.iter_mut() {
            if p == pid {
                reclaim_stale(list, stale_lease_ms, now);
                total += list.len();
            }
        }
        total
    }

    pub fn active_count_for_key(
        &self,
        pid: &ProviderId,
        key_alias: &str,
        stale_lease_ms: u64,
    ) -> usize {
        let now = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        if let Some(list) = guard.leases.get_mut(&slot_key(pid, key_alias)) {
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
        self.try_acquire_key(pid, "", max_in_flight, stale_lease_ms)
    }

    pub fn try_acquire_key(
        &self,
        pid: &ProviderId,
        key_alias: &str,
        max_in_flight: u32,
        stale_lease_ms: u64,
    ) -> Option<SlotLeaseGuard> {
        let now = Instant::now();
        let key = slot_key(pid, key_alias);
        let mut guard = self.inner.lock().ok()?;
        let list = guard.leases.entry(key.clone()).or_default();
        reclaim_stale(list, stale_lease_ms, now);
        if list.len() >= max_in_flight as usize {
            return None;
        }
        let lease_id = self.next_lease_id.fetch_add(1, Ordering::Relaxed) + 1;
        list.push((lease_id, now));
        Some(SlotLeaseGuard {
            inner: Arc::clone(&self.inner),
            slot_released: Arc::clone(&self.slot_released),
            key,
            lease_id,
        })
    }

    pub fn enqueue_fifo_waiter(&self, pid: &ProviderId, key_alias: &str) -> FifoWaiterTicket {
        let key = slot_key(pid, key_alias);
        let ticket_id = self.next_ticket_id.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut guard) = self.inner.lock() {
            guard
                .fifo_queues
                .entry(key.clone())
                .or_default()
                .push_back(ticket_id);
        }
        FifoWaiterTicket {
            inner: Arc::clone(&self.inner),
            fifo_changed: Arc::clone(&self.fifo_changed),
            key,
            ticket_id,
        }
    }

    pub fn is_fifo_head(&self, ticket: &FifoWaiterTicket) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return true;
        };
        guard
            .fifo_queues
            .get(&ticket.key)
            .and_then(VecDeque::front)
            .copied()
            == Some(ticket.ticket_id)
    }

    pub async fn wait_until_fifo_head(&self, ticket: &FifoWaiterTicket) {
        loop {
            let notified = self.fifo_changed.notified();
            tokio::pin!(notified);
            if self.is_fifo_head(ticket) {
                return;
            }
            notified.await;
        }
    }

    /// Record a retryable overload failure for a local `wait_until_slot` provider key.
    pub fn record_local_overload(
        &self,
        pid: &ProviderId,
        key_alias: &str,
        custom_ladder: &[u64],
    ) -> (u32, Duration) {
        let key = slot_key(pid, key_alias);
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = guard.local_overload.entry(key).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        let ord = entry.consecutive_failures;
        let wait_ms = resolve_local_overload_backoff_ms(ord, custom_ladder);
        let delay = Duration::from_millis(wait_ms);
        entry.backoff_until = Some(tokio::time::Instant::now() + delay);
        (ord, delay)
    }

    pub fn record_local_success(&self, pid: &ProviderId, key_alias: &str) {
        let key = slot_key(pid, key_alias);
        if let Ok(mut guard) = self.inner.lock() {
            guard.local_overload.remove(&key);
        }
    }

    pub fn local_backoff_until(
        &self,
        pid: &ProviderId,
        key_alias: &str,
    ) -> Option<tokio::time::Instant> {
        let key = slot_key(pid, key_alias);
        let now = tokio::time::Instant::now();
        let mut guard = self.inner.lock().ok()?;
        let until = guard.local_overload.get(&key)?.backoff_until?;
        if until > now {
            Some(until)
        } else {
            if let Some(entry) = guard.local_overload.get_mut(&key) {
                entry.backoff_until = None;
            }
            None
        }
    }

    pub fn is_blocked_for_selection(
        &self,
        pid: &ProviderId,
        key_alias: &str,
        max_in_flight: Option<u32>,
        stale_lease_ms: u64,
    ) -> bool {
        let Some(limit) = max_in_flight else {
            return false;
        };
        if self.local_backoff_until(pid, key_alias).is_some() {
            return true;
        }
        let key = slot_key(pid, key_alias);
        let now = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        if guard
            .fifo_queues
            .get(&key)
            .is_some_and(|q| !q.is_empty())
        {
            return true;
        }
        if let Some(list) = guard.leases.get_mut(&key) {
            reclaim_stale(list, stale_lease_ms, now);
            return list.len() >= limit as usize;
        }
        false
    }

    /// Snapshot all currently saturated or FIFO/backoff-blocked `(provider_id, key_alias)` pairs.
    pub fn saturated_keys_for_manifest(&self, manifest: &ConfigManifest) -> HashSet<SlotKey> {
        let mut out = HashSet::new();
        for p in manifest.providers() {
            let policy = p.concurrency();
            let Some(limit) = policy.max_in_flight() else {
                continue;
            };
            let stale_ms = policy.stale_lease_ms();
            let pid = p.id();
            let entries = p.auth_entries();
            if entries.is_empty() {
                if self.is_blocked_for_selection(pid, "", Some(limit), stale_ms) {
                    out.insert(slot_key(pid, ""));
                }
            } else {
                for entry in entries {
                    if self.is_blocked_for_selection(pid, entry.alias(), Some(limit), stale_ms) {
                        out.insert(slot_key(pid, entry.alias()));
                    }
                }
            }
        }
        out
    }

    /// Snapshot active in-flight lease counts summed per provider (used by monitoring/WebUI).
    pub fn in_flight_snapshot(&self, stale_lease_ms: u64) -> Vec<(String, usize)> {
        let now = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        let mut summed: HashMap<String, usize> = HashMap::new();
        for ((pid, _), list) in guard.leases.iter_mut() {
            reclaim_stale(list, stale_lease_ms, now);
            if !list.is_empty() {
                *summed.entry(pid.as_str().to_owned()).or_insert(0) += list.len();
            }
        }
        let mut out: Vec<(String, usize)> = summed.into_iter().collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// Acquire a `(provider, key)` slot honoring `wait_until_slot` FIFO queues,
/// local overload backoff, and optional bounded waiting for remote providers.
pub async fn acquire_provider_slot_for_key(
    store: &SlotStore,
    provider_cfg: &CompiledProvider,
    provider_id: &ProviderId,
    key_alias: &str,
    allow_bounded_wait: bool,
    residence_deadline: Option<tokio::time::Instant>,
) -> Result<Option<SlotLeaseGuard>, &'static str> {
    let policy = provider_cfg.concurrency();
    let Some(max_in_flight) = policy.max_in_flight() else {
        return Ok(None);
    };
    let stale_ms = policy.stale_lease_ms();
    let wait_until_slot = policy.wait_until_slot();
    let ladder = policy.backoff_ladder_ms().to_vec();
    let effective_timeout_ms = match residence_deadline {
        Some(cap) => {
            let rem = cap
                .saturating_duration_since(tokio::time::Instant::now())
                .as_millis() as u64;
            policy.acquire_timeout_ms().min(rem)
        }
        None => policy.acquire_timeout_ms(),
    };

    if !wait_until_slot && !allow_bounded_wait {
        return match store.try_acquire_key(provider_id, key_alias, max_in_flight, stale_ms) {
            Some(guard) => Ok(Some(guard)),
            None => Err("CONCURRENCY_SLOT_BUSY_FAST"),
        };
    }

    let _ticket = wait_until_slot.then(|| store.enqueue_fifo_waiter(provider_id, key_alias));
    let started = Instant::now();
    let mut wait_attempt: usize = 0;
    let circuit = v4_router_concurrency_admit_circuit();

    loop {
        if let Some(ref ticket) = _ticket {
            store.wait_until_fifo_head(ticket).await;
            while let Some(until) = store.local_backoff_until(provider_id, key_alias) {
                tokio::time::sleep_until(until).await;
            }
        }

        let slot_notified = store.slot_released_notified();
        tokio::pin!(slot_notified);
        if let Some(guard) = store.try_acquire_key(provider_id, key_alias, max_in_flight, stale_ms)
        {
            return Ok(Some(guard));
        }

        let active = store.active_count_for_key(provider_id, key_alias, stale_ms);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let decision = circuit
            .run(
                &DEFAULT_CONCURRENCY_ADMIT_POLICY,
                ConcurrencyAdmitInput {
                    max_in_flight: Some(max_in_flight),
                    active_in_flight: active,
                    wait_until_slot,
                    elapsed_wait_ms: elapsed_ms,
                    acquire_timeout_ms: effective_timeout_ms,
                    wait_attempt,
                    backoff_ladder_ms: ladder.clone(),
                },
            )
            .map_err(|_| "CONCURRENCY_SLOT_BUSY")?;

        match decision {
            ConcurrencyAdmitOutcome::AcquireImmediate => continue,
            ConcurrencyAdmitOutcome::WaitBackoff { wait_ms } => {
                wait_attempt = wait_attempt.saturating_add(1);
                tokio::select! {
                    _ = slot_notified => {}
                    _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                }
            }
            ConcurrencyAdmitOutcome::RejectBusyFailover => {
                return Err("CONCURRENCY_SLOT_BUSY");
            }
        }
    }
}

/// Backward-compatible wrapper acquiring on the default empty key alias with bounded wait.
pub async fn acquire_provider_slot(
    store: &SlotStore,
    provider_cfg: &CompiledProvider,
    provider_id: &ProviderId,
) -> Result<Option<SlotLeaseGuard>, &'static str> {
    acquire_provider_slot_for_key(store, provider_cfg, provider_id, "", true, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_store_enforces_per_key_cap_releases_on_drop_and_reclaims_stale() {
        let store = SlotStore::new();
        let pid = ProviderId::parse("omlx").expect("valid provider id");
        let g1 = store.try_acquire_key(&pid, "k1", 2, 60_000).expect("slot 1");
        let g2 = store.try_acquire_key(&pid, "k1", 2, 60_000).expect("slot 2");
        let gk2 = store.try_acquire_key(&pid, "k2", 1, 60_000).expect("k2 isolated");
        assert!(store.try_acquire_key(&pid, "k1", 2, 60_000).is_none());
        assert_eq!(store.active_count_for_key(&pid, "k1", 60_000), 2);
        assert_eq!(store.active_count(&pid, 60_000), 3);
        assert_eq!(store.in_flight_snapshot(60_000), vec![("omlx".to_owned(), 3)]);
        drop(g1);
        drop(gk2);
        assert_eq!(store.active_count_for_key(&pid, "k1", 60_000), 1);
        assert_eq!(store.active_count(&pid, 60_000), 1);
        drop(g2);

        let _stale = store.try_acquire_key(&pid, "k1", 1, 1).expect("stale slot");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(store.active_count_for_key(&pid, "k1", 1), 0);
        assert!(store.try_acquire_key(&pid, "k1", 1, 1).is_some());
    }

    #[tokio::test]
    async fn fifo_queue_promotes_on_drop_and_local_overload_escalates() {
        let store = Arc::new(SlotStore::new());
        let pid = ProviderId::parse("omlx").expect("valid provider id");
        let t1 = store.enqueue_fifo_waiter(&pid, "default");
        let t2 = store.enqueue_fifo_waiter(&pid, "default");
        assert!(store.is_fifo_head(&t1));
        assert!(!store.is_fifo_head(&t2));
        assert!(store.is_blocked_for_selection(&pid, "default", Some(4), 60_000));

        let waiter = tokio::spawn({
            let s = Arc::clone(&store);
            let p = pid.clone();
            async move {
                s.wait_until_fifo_head(&t2).await;
                assert!(s.is_fifo_head(&t2));
                p
            }
        });
        tokio::time::sleep(Duration::from_millis(15)).await;
        drop(t1);
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("head drop promotes t2")
            .unwrap();

        let (o1, d1) = store.record_local_overload(&pid, "default", &[25, 50]);
        let (o2, d2) = store.record_local_overload(&pid, "default", &[25, 50]);
        assert_eq!((o1, d1), (1, Duration::from_millis(25)));
        assert_eq!((o2, d2), (2, Duration::from_millis(50)));
        assert!(store.local_backoff_until(&pid, "default").is_some());
        store.record_local_success(&pid, "default");
        assert!(store.local_backoff_until(&pid, "default").is_none());
    }
}
