//! Lightweight RAII in-flight counter for provider request observation.
//! Zero queueing, zero blocking, zero `Notify`, zero probe slots.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Default)]
pub struct V3InFlightTracker {
    counts: Mutex<BTreeMap<String, Arc<AtomicUsize>>>,
}

#[derive(Debug)]
pub struct V3InFlightGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for V3InFlightGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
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
        V3InFlightGuard { counter }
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
}
