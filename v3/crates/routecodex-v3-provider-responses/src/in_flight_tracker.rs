//! Lightweight RAII in-flight counter for provider request observation.
//! Emits slot-release notifications when an in-flight guard drops so
//! saturated pools can wait on `V3InFlightTracker` slot release, and
//! provides a strict FIFO waiter queue plus escalating overload backoff
//! state for declared `local = true` providers configured with
//! `wait_until_slot = true`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

std::thread_local! {
    static ACTIVE_FIFO_TICKET: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[derive(Debug, Default)]
struct V3LocalOverloadState {
    consecutive_failures: u32,
    backoff_until: Option<tokio::time::Instant>,
}

#[derive(Debug, Default)]
pub struct V3InFlightTracker {
    counts: Mutex<BTreeMap<String, Arc<AtomicUsize>>>,
    slot_released: Arc<Notify>,
    fifo_queues: Arc<Mutex<BTreeMap<String, VecDeque<u64>>>>,
    fifo_changed: Arc<Notify>,
    next_ticket_id: AtomicU64,
    local_overload: Mutex<BTreeMap<String, V3LocalOverloadState>>,
}

#[derive(Debug)]
pub struct V3InFlightGuard {
    counter: Arc<AtomicUsize>,
    slot_released: Arc<Notify>,
}

impl Drop for V3InFlightGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Release);
        self.slot_released.notify_waiters();
    }
}

/// RAII ticket for strict FIFO waiting on a saturated local provider key.
/// Dropping the ticket (including on client disconnect or cancellation)
/// removes it from the queue and immediately wakes the next waiter.
#[derive(Debug)]
pub struct V3FifoWaiterTicket {
    queue_key: String,
    ticket_id: u64,
    queues: Arc<Mutex<BTreeMap<String, VecDeque<u64>>>>,
    fifo_changed: Arc<Notify>,
}

impl V3FifoWaiterTicket {
    pub fn queue_key(&self) -> &str {
        &self.queue_key
    }

    pub fn ticket_id(&self) -> u64 {
        self.ticket_id
    }
}

impl Drop for V3FifoWaiterTicket {
    fn drop(&mut self) {
        let mut guard = self.queues.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queue) = guard.get_mut(&self.queue_key) {
            queue.retain(|id| *id != self.ticket_id);
            if queue.is_empty() {
                guard.remove(&self.queue_key);
            }
        }
        drop(guard);
        self.fifo_changed.notify_waiters();
    }
}

impl V3InFlightTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn process_shared() -> &'static Self {
        static SHARED: OnceLock<V3InFlightTracker> = OnceLock::new();
        SHARED.get_or_init(Self::default)
    }

    /// Record one active in-flight request without blocking or admission gating.
    pub fn enter(&self, key: &str) -> V3InFlightGuard {
        let counter = {
            let mut guard = self.counts.lock().expect("in-flight tracker mutex");
            Arc::clone(
                guard
                    .entry(key.to_owned())
                    .or_insert_with(|| Arc::new(AtomicUsize::new(0))),
            )
        };
        counter.fetch_add(1, Ordering::Relaxed);
        V3InFlightGuard {
            counter,
            slot_released: Arc::clone(&self.slot_released),
        }
    }

    pub fn slot_released_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.slot_released.notified()
    }

    pub fn fifo_changed_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.fifo_changed.notified()
    }

    /// Enqueue a caller at the tail of the strict FIFO queue for `queue_key`.
    pub fn enqueue_fifo_waiter(&self, queue_key: &str) -> V3FifoWaiterTicket {
        let ticket_id = self.next_ticket_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut guard = self.fifo_queues.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(queue_key.to_owned())
            .or_default()
            .push_back(ticket_id);
        drop(guard);
        V3FifoWaiterTicket {
            queue_key: queue_key.to_owned(),
            ticket_id,
            queues: Arc::clone(&self.fifo_queues),
            fifo_changed: Arc::clone(&self.fifo_changed),
        }
    }

    /// Returns true if `ticket` is currently at the head of its FIFO queue.
    pub fn is_fifo_head(&self, ticket: &V3FifoWaiterTicket) -> bool {
        let guard = self.fifo_queues.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(&ticket.queue_key)
            .and_then(VecDeque::front)
            .copied()
            == Some(ticket.ticket_id)
    }

    /// Returns true if another waiter is currently queued ahead of `ticket_id`
    /// (or if any waiter is queued when `ticket_id` is `None`).
    pub fn has_fifo_waiter_ahead(&self, queue_key: &str, ticket_id: Option<u64>) -> bool {
        let guard = self.fifo_queues.lock().unwrap_or_else(|e| e.into_inner());
        match guard.get(queue_key).and_then(VecDeque::front).copied() {
            None => false,
            Some(front) => Some(front) != ticket_id,
        }
    }

    /// Wait until `ticket` becomes the head of its FIFO queue.
    pub async fn wait_until_fifo_head(&self, ticket: &V3FifoWaiterTicket) {
        loop {
            let notified = self.fifo_changed.notified();
            tokio::pin!(notified);
            if self.is_fifo_head(ticket) {
                return;
            }
            notified.await;
        }
    }

    /// Wait until either a slot is released or the FIFO queue changes.
    pub async fn wait_slot_or_deadline(
        &self,
        deadline: Option<tokio::time::Instant>,
    ) -> bool {
        let slot_notified = self.slot_released.notified();
        let fifo_notified = self.fifo_changed.notified();
        tokio::pin!(slot_notified);
        tokio::pin!(fifo_notified);
        let wait_fut = async {
            tokio::select! {
                _ = slot_notified => {},
                _ = fifo_notified => {},
            }
        };
        match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, wait_fut).await.is_ok(),
            None => {
                wait_fut.await;
                true
            }
        }
    }

    /// Record a retryable overload failure on a local `wait_until_slot` provider.
    /// Increments the consecutive failure ordinal, computes the next delay via
    /// `resolve_delay_ms(ordinal, custom_ladder)`, and stores `backoff_until`.
    pub fn record_local_overload<F>(
        &self,
        key: &str,
        custom_ladder: Option<&[u64]>,
        resolve_delay_ms: F,
    ) -> (u32, Duration)
    where
        F: FnOnce(u32, Option<&[u64]>) -> u64,
    {
        let mut guard = self
            .local_overload
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(key.to_owned()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        let ordinal = entry.consecutive_failures;
        let delay = Duration::from_millis(resolve_delay_ms(ordinal, custom_ladder));
        let candidate_until = tokio::time::Instant::now() + delay;
        entry.backoff_until = Some(match entry.backoff_until {
            Some(existing) if existing > candidate_until => existing,
            _ => candidate_until,
        });
        (ordinal, delay)
    }

    /// Reset local overload backoff state after a complete business success.
    pub fn record_local_success(&self, key: &str) {
        let mut guard = self
            .local_overload
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.remove(key);
    }

    /// Return the active local overload backoff deadline, if still in the future.
    pub fn local_backoff_until(&self, key: &str) -> Option<tokio::time::Instant> {
        let guard = self
            .local_overload
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(key)
            .and_then(|state| state.backoff_until)
            .filter(|until| *until > tokio::time::Instant::now())
    }

    /// Return the active synchronous FIFO waiter ticket ID on the current thread.
    pub fn active_fifo_ticket_id(&self) -> Option<u64> {
        ACTIVE_FIFO_TICKET.with(std::cell::Cell::get)
    }

    /// Execute a synchronous selection closure with `ticket` active on the current
    /// thread so anti-barging checks inside `TARGET_SELECTION_GATE` allow the FIFO
    /// head to acquire a slot while blocking non-head callers and new arrivals.
    pub fn with_active_fifo_ticket<R>(
        &self,
        ticket: Option<&V3FifoWaiterTicket>,
        f: impl FnOnce() -> R,
    ) -> R {
        struct ResetGuard(Option<u64>);
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                ACTIVE_FIFO_TICKET.with(|cell| cell.set(self.0));
            }
        }
        let prev = ACTIVE_FIFO_TICKET.with(|cell| {
            let prev = cell.get();
            cell.set(ticket.map(V3FifoWaiterTicket::ticket_id));
            prev
        });
        let _guard = ResetGuard(prev);
        f()
    }

    /// Returns true if `key` is currently blocked by another waiter ahead in the
    /// FIFO queue or by an active local overload backoff window.
    pub fn is_blocked_by_local_fifo_or_backoff(&self, key: &str) -> bool {
        self.has_fifo_waiter_ahead(key, self.active_fifo_ticket_id())
            || self.local_backoff_until(key).is_some()
    }

    pub fn in_flight(&self, key: &str) -> usize {
        let guard = self.counts.lock().expect("in-flight tracker mutex");
        guard
            .get(key)
            .map(|counter| counter.load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    pub fn total_in_flight(&self) -> usize {
        let guard = self.counts.lock().expect("in-flight tracker mutex");
        guard
            .values()
            .map(|counter| counter.load(Ordering::Relaxed))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raii_guard_tracks_and_releases_in_flight_counts() {
        let tracker = V3InFlightTracker::new();
        assert_eq!(tracker.in_flight("p:k"), 0);
        let g1 = tracker.enter("p:k");
        let g2 = tracker.enter("p:k");
        assert_eq!(tracker.in_flight("p:k"), 2);
        assert_eq!(tracker.total_in_flight(), 2);
        drop(g1);
        assert_eq!(tracker.in_flight("p:k"), 1);
        drop(g2);
        assert_eq!(tracker.in_flight("p:k"), 0);
    }

    #[tokio::test]
    async fn p5_ws2_inflight_lease_released_on_all_exits() {
        let tracker = Arc::new(V3InFlightTracker::new());
        for succeeds in [true, false] {
            let result = async {
                let _lease = tracker.enter("identity");
                assert_eq!(tracker.in_flight("identity"), 1);
                if succeeds {
                    Ok(())
                } else {
                    Err(())
                }
            }
            .await;
            assert_eq!(result.is_ok(), succeeds);
            assert_eq!(tracker.total_in_flight(), 0);
        }
        let timed_out = tokio::time::timeout(std::time::Duration::ZERO, async {
            let _lease = tracker.enter("identity");
            std::future::pending::<()>().await;
        })
        .await;
        assert!(timed_out.is_err());
        assert_eq!(tracker.total_in_flight(), 0);

        let (entered, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn({
            let tracker = Arc::clone(&tracker);
            async move {
                let _lease = tracker.enter("identity");
                entered.send(()).unwrap();
                std::future::pending::<()>().await;
            }
        });
        ready.await.unwrap();
        assert_eq!(tracker.total_in_flight(), 1);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(tracker.total_in_flight(), 0);
        let lease = tracker.enter("identity");
        drop(lease);
        assert_eq!(tracker.total_in_flight(), 0);
    }

    #[tokio::test]
    async fn slot_release_notifies_waiter_when_guard_drops() {
        let tracker = Arc::new(V3InFlightTracker::new());
        let guard = tracker.enter("p:k");
        let notified = tracker.slot_released_notified();
        tokio::pin!(notified);
        let dropper = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            drop(guard);
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), notified)
            .await
            .expect("slot release must notify waiter");
        dropper.await.unwrap();
        assert_eq!(tracker.in_flight("p:k"), 0);
    }

    #[tokio::test]
    async fn fifo_waiter_queue_enforces_strict_order_and_head_drop_promotion() {
        let tracker = Arc::new(V3InFlightTracker::new());
        let t1 = tracker.enqueue_fifo_waiter("omlx:key1");
        let t2 = tracker.enqueue_fifo_waiter("omlx:key1");
        let t3 = tracker.enqueue_fifo_waiter("omlx:key1");

        assert!(tracker.is_fifo_head(&t1));
        assert!(!tracker.is_fifo_head(&t2));
        assert!(!tracker.is_fifo_head(&t3));
        assert!(tracker.has_fifo_waiter_ahead("omlx:key1", None));
        assert!(!tracker.has_fifo_waiter_ahead("omlx:key1", Some(t1.ticket_id())));
        assert!(tracker.has_fifo_waiter_ahead("omlx:key1", Some(t2.ticket_id())));

        // Cancel/drop middle waiter t2 while t1 holds the head.
        drop(t2);
        assert!(tracker.is_fifo_head(&t1));
        assert!(!tracker.is_fifo_head(&t3));

        // Dropping head t1 immediately promotes and wakes t3.
        let waiter = tokio::spawn({
            let tracker = Arc::clone(&tracker);
            async move {
                tracker.wait_until_fifo_head(&t3).await;
                assert!(tracker.is_fifo_head(&t3));
            }
        });
        tokio::time::sleep(Duration::from_millis(15)).await;
        drop(t1);
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("dropping head ticket must promote next waiter")
            .unwrap();
        assert!(!tracker.has_fifo_waiter_ahead("omlx:key1", None));
    }

    #[test]
    fn local_overload_state_escalates_and_resets_on_success() {
        let tracker = V3InFlightTracker::new();
        let resolve = |ord: u32, ladder: Option<&[u64]>| {
            let l = ladder.unwrap_or(&[15_000, 35_000, 69_000]);
            l[(ord.saturating_sub(1) as usize).min(l.len() - 1)]
        };
        let (o1, d1) = tracker.record_local_overload("omlx:key1", None, resolve);
        let (o2, d2) = tracker.record_local_overload("omlx:key1", None, resolve);
        let (o3, d3) = tracker.record_local_overload("omlx:key1", None, resolve);
        assert_eq!((o1, d1), (1, Duration::from_millis(15_000)));
        assert_eq!((o2, d2), (2, Duration::from_millis(35_000)));
        assert_eq!((o3, d3), (3, Duration::from_millis(69_000)));
        assert!(tracker.local_backoff_until("omlx:key1").is_some());

        tracker.record_local_success("omlx:key1");
        assert!(tracker.local_backoff_until("omlx:key1").is_none());
        let (o_reset, d_reset) = tracker.record_local_overload("omlx:key1", Some(&[50, 100]), resolve);
        assert_eq!((o_reset, d_reset), (1, Duration::from_millis(50)));
    }

    #[tokio::test]
    async fn active_fifo_ticket_scope_unblocks_only_head_after_backoff_expires() {
        let tracker = V3InFlightTracker::new();
        let t1 = tracker.enqueue_fifo_waiter("omlx:key1");
        let t2 = tracker.enqueue_fifo_waiter("omlx:key1");

        // No active ticket (new arrival) and non-head t2 are blocked.
        assert!(tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1"));
        assert!(tracker.with_active_fifo_ticket(Some(&t2), || {
            tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1")
        }));
        // Head t1 is unblocked when no backoff is active.
        assert!(!tracker.with_active_fifo_ticket(Some(&t1), || {
            tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1")
        }));
        // Scope restores cleanly after closure.
        assert_eq!(tracker.active_fifo_ticket_id(), None);

        // Active backoff blocks even the FIFO head until it expires.
        let _ = tracker.record_local_overload("omlx:key1", Some(&[25]), |_, l| l.unwrap()[0]);
        assert!(tracker.with_active_fifo_ticket(Some(&t1), || {
            tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1")
        }));
        tokio::time::sleep(Duration::from_millis(35)).await;
        assert!(!tracker.with_active_fifo_ticket(Some(&t1), || {
            tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1")
        }));
        assert!(tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1"));

        drop(t1);
        drop(t2);
        assert!(!tracker.is_blocked_by_local_fifo_or_backoff("omlx:key1"));
    }
}
