use routecodex_v3_config::V3ProviderAccountRotation;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct V3ProviderAccountSelection {
    provider_id: String,
    alias: String,
    generation: u64,
}

impl V3ProviderAccountSelection {
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }
}

#[derive(Debug)]
pub(super) struct ProviderAccount {
    policy: V3ProviderAccountRotation,
    index: usize,
    generation: u64,
    started: Option<Instant>,
}

impl ProviderAccount {
    pub(super) fn new(policy: V3ProviderAccountRotation) -> Self {
        Self {
            policy,
            index: 0,
            generation: 0,
            started: None,
        }
    }

    pub(super) fn preview(&self, provider_id: &str, now: Instant) -> V3ProviderAccountSelection {
        let expires = self.policy.members.len() > 1
            && self
                .started
                .zip(self.policy.period_ms)
                .is_some_and(|(started, period)| {
                    now.saturating_duration_since(started) >= Duration::from_millis(period)
                });
        V3ProviderAccountSelection {
            provider_id: provider_id.to_string(),
            alias: self.policy.members[if expires {
                self.next_index()
            } else {
                self.index
            }]
            .clone(),
            generation: self.generation.wrapping_add(u64::from(expires)),
        }
    }

    pub(super) fn begin(&mut self, selection: &V3ProviderAccountSelection, now: Instant) -> bool {
        if self.preview(selection.provider_id(), now) != *selection {
            return false;
        }
        if self.generation != selection.generation {
            self.index = self.next_index();
            self.generation = selection.generation;
            self.started = None;
        }
        self.started.get_or_insert(now);
        true
    }

    pub(super) fn fail(&mut self, selection: &V3ProviderAccountSelection) {
        if self.generation == selection.generation
            && self.policy.members[self.index] == selection.alias
            && self.policy.members.len() > 1
        {
            self.index = self.next_index();
            self.generation = self.generation.wrapping_add(1);
            self.started = None;
        }
    }

    fn next_index(&self) -> usize {
        (self.index + 1) % self.policy.members.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_accounts_get_full_four_hour_windows_even_after_idle_time() {
        let period = Duration::from_secs(4 * 60 * 60);
        let mut account = ProviderAccount::new(V3ProviderAccountRotation {
            members: ["a", "b", "c", "d", "e", "f"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
        });
        let mut now = Instant::now();
        for alias in ["a", "b", "c", "d", "e", "f", "a"] {
            let choice = account.preview("provider", now);
            assert_eq!(choice.alias(), alias);
            assert!(account.begin(&choice, now));
            let before_expiry = now + period - Duration::from_millis(1);
            assert_eq!(account.preview("provider", before_expiry), choice);
            now += period * 2;
            assert!(!account.begin(&choice, now));
        }
    }

    #[test]
    fn current_failure_advances_once_and_starts_a_full_new_window() {
        let period = Duration::from_secs(4 * 60 * 60);
        let start = Instant::now();
        let mut account = ProviderAccount::new(V3ProviderAccountRotation {
            members: ["a", "b", "c"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
        });
        let a = account.preview("provider", start);
        assert!(account.begin(&a, start));
        account.fail(&a);
        account.fail(&a);
        let later = start + Duration::from_secs(60);
        let b = account.preview("provider", later);
        assert_eq!(b.alias(), "b");
        assert!(account.begin(&b, later));
        assert!(!account.begin(&a, later));
        assert_eq!(account.preview("provider", start + period), b);
        assert_eq!(account.preview("provider", later + period).alias(), "c");
    }
}
