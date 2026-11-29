use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RuntimeTimingSummary {
    pub runtime_total: Duration,
    pub external: Duration,
    pub internal: Duration,
}

#[derive(Debug, Clone)]
pub struct V3RuntimeObservabilityAccumulator {
    timing: V3RuntimeTimingState,
    attempts: usize,
}

impl V3RuntimeObservabilityAccumulator {
    pub(crate) fn start() -> Self {
        Self {
            timing: V3RuntimeTimingState::start(),
            attempts: 0,
        }
    }

    pub(crate) fn timing(&self) -> V3RuntimeTimingState {
        self.timing.clone()
    }

    pub(crate) fn attempts(&self) -> usize {
        self.attempts
    }

    pub(crate) fn with_additional_attempts(mut self, attempts: usize) -> Self {
        self.attempts = self.attempts.saturating_add(attempts);
        self
    }
}

#[derive(Debug, Clone)]
pub(crate) struct V3RuntimeTimingState {
    inner: Arc<Mutex<V3RuntimeTimingStateInner>>,
}

#[derive(Debug)]
struct V3RuntimeTimingStateInner {
    runtime_started: Instant,
    external_started: Option<Instant>,
    external_total: Duration,
    finished: bool,
}

impl V3RuntimeTimingState {
    pub(crate) fn start() -> Self {
        Self {
            inner: Arc::new(Mutex::new(V3RuntimeTimingStateInner {
                runtime_started: Instant::now(),
                external_started: None,
                external_total: Duration::ZERO,
                finished: false,
            })),
        }
    }

    pub(crate) fn start_external(&self) -> Result<(), String> {
        let mut state = self.lock()?;
        if state.finished {
            return Err("V3 Runtime timing is already terminal".to_string());
        }
        if state.external_started.is_some() {
            return Err("V3 Runtime external timing attempt is already active".to_string());
        }
        state.external_started = Some(Instant::now());
        Ok(())
    }

    pub(crate) fn finish_external(&self) -> Result<(), String> {
        let mut state = self.lock()?;
        if state.finished {
            return Err("V3 Runtime timing is already terminal".to_string());
        }
        let started = state
            .external_started
            .take()
            .ok_or_else(|| "V3 Runtime external timing attempt is not active".to_string())?;
        state.external_total = state
            .external_total
            .checked_add(started.elapsed())
            .ok_or_else(|| "V3 Runtime external timing overflowed".to_string())?;
        Ok(())
    }

    /// Close the current external attempt when one is still owned by a
    /// streaming terminal wrapper.  Direct SSE has two adjacent wrappers:
    /// the protocol observation wrapper may already close the attempt, while
    /// the provider-outcome wrapper owns the final terminal decision.  The
    /// terminal owner must therefore be able to close an outstanding attempt
    /// without turning an already-closed adjacent stage into a runtime error.
    pub(crate) fn finish_external_if_active(&self) -> Result<bool, String> {
        let mut state = self.lock()?;
        if state.finished {
            return Err("V3 Runtime timing is already terminal".to_string());
        }
        let Some(started) = state.external_started.take() else {
            return Ok(false);
        };
        state.external_total = state
            .external_total
            .checked_add(started.elapsed())
            .ok_or_else(|| "V3 Runtime external timing overflowed".to_string())?;
        Ok(true)
    }

    pub(crate) fn finish_runtime(&self) -> Result<V3RuntimeTimingSummary, String> {
        let mut state = self.lock()?;
        if state.finished {
            return Err("V3 Runtime timing is already terminal".to_string());
        }
        if state.external_started.is_some() {
            return Err(
                "V3 Runtime timing cannot finish while an external attempt is active".to_string(),
            );
        }
        let runtime_total = state.runtime_started.elapsed();
        let internal = runtime_total
            .checked_sub(state.external_total)
            .ok_or_else(|| {
                "V3 Runtime external timing exceeds the Runtime total interval".to_string()
            })?;
        state.finished = true;
        Ok(V3RuntimeTimingSummary {
            runtime_total,
            external: state.external_total,
            internal,
        })
    }

    #[cfg(test)]
    pub(crate) fn is_finished(&self) -> Result<bool, String> {
        Ok(self.lock()?.finished)
    }

    pub(crate) fn start_external_nonfatal(&self, request_id: &str, stage: &str) {
        if let Err(error) = self.start_external() {
            eprintln!("[runtime-timing] non-fatal warning req={request_id} stage={stage}: {error}");
        }
    }

    pub(crate) fn finish_external_nonfatal(&self, request_id: &str, stage: &str) {
        if let Err(error) = self.finish_external() {
            eprintln!("[runtime-timing] non-fatal warning req={request_id} stage={stage}: {error}");
        }
    }

    pub(crate) fn finish_external_if_active_nonfatal(&self, request_id: &str, stage: &str) {
        if let Err(error) = self.finish_external_if_active() {
            eprintln!("[runtime-timing] non-fatal warning req={request_id} stage={stage}: {error}");
        }
    }

    pub(crate) fn finish_runtime_nonfatal(
        &self,
        request_id: &str,
        stage: &str,
    ) -> Option<V3RuntimeTimingSummary> {
        match self.finish_runtime() {
            Ok(summary) => Some(summary),
            Err(error) => {
                eprintln!(
                    "[runtime-timing] non-fatal warning req={request_id} stage={stage}: {error}"
                );
                None
            }
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, V3RuntimeTimingStateInner>, String> {
        self.inner
            .lock()
            .map_err(|_| "V3 Runtime timing state lock is poisoned".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_timing_accumulates_external_attempts_and_preserves_identity() {
        let timing = V3RuntimeTimingState::start();
        timing.start_external().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        timing.finish_external().unwrap();
        timing.start_external().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        timing.finish_external().unwrap();

        let summary = timing.finish_runtime().unwrap();

        assert!(summary.external >= Duration::from_millis(4), "{summary:?}");
        assert_eq!(
            summary.internal.checked_add(summary.external),
            Some(summary.runtime_total)
        );
    }

    #[test]
    fn runtime_timing_rejects_premature_or_duplicate_closeout() {
        let timing = V3RuntimeTimingState::start();
        assert!(timing.finish_external().is_err());
        timing.start_external().unwrap();
        assert!(timing.start_external().is_err());
        assert!(timing.finish_runtime().is_err());
        timing.finish_external().unwrap();
        timing.finish_runtime().unwrap();
        assert!(timing.finish_runtime().is_err());
        assert!(timing.start_external().is_err());
    }

    #[test]
    fn runtime_timing_nonfatal_helpers_degrade_without_panicking_or_aborting() {
        let timing = V3RuntimeTimingState::start();
        timing.finish_external_nonfatal("req-1", "premature_finish");
        timing.finish_external_if_active_nonfatal("req-1", "inactive_finish");
        timing.start_external_nonfatal("req-1", "first_start");
        timing.start_external_nonfatal("req-1", "duplicate_start");
        assert!(timing
            .finish_runtime_nonfatal("req-1", "still_external")
            .is_none());
        timing.finish_external_if_active_nonfatal("req-1", "active_finish");
        let summary = timing
            .finish_runtime_nonfatal("req-1", "clean_finish")
            .expect("clean runtime closeout returns summary");
        assert!(summary.runtime_total >= summary.external);
        assert!(timing
            .finish_runtime_nonfatal("req-1", "duplicate_finish")
            .is_none());
    }

    #[test]
    fn observability_accumulator_survives_nested_handoffs_without_reset_or_double_count() {
        let first_leg = V3RuntimeObservabilityAccumulator::start();
        let timing = first_leg.timing();
        timing.start_external().unwrap();
        std::thread::sleep(Duration::from_millis(1));
        timing.finish_external().unwrap();

        let second_leg = first_leg.with_additional_attempts(1);
        assert_eq!(second_leg.attempts(), 1);
        let third_leg = second_leg.with_additional_attempts(1);
        assert_eq!(third_leg.attempts(), 2);

        third_leg.timing().start_external().unwrap();
        std::thread::sleep(Duration::from_millis(1));
        third_leg.timing().finish_external().unwrap();
        let summary = third_leg.timing().finish_runtime().unwrap();
        assert!(summary.external >= Duration::from_millis(2), "{summary:?}");
    }
}
