//! Lightweight RAII in-flight counter for provider request observation.
//! Emits slot-release notifications when an in-flight guard drops so
//! fully saturated pools can wait boundedly without admission leases.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::Notify;

#[derive(Debug, Default)]
pub struct V3InFlightTracker {
    counts: Mutex<BTreeMap<String, Arc<AtomicUsize>>>,
    slot_released: Arc<Notify>,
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
}
