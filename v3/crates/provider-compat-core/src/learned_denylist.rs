//! Listener-owned memory only. Store identities, exact paths, times and counters.
use crate::{unsupported_parameter::resolve_optional_path, CompatPath};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};
pub const MAX_LEARNED_ENTRIES: usize = 1024;
pub const MAX_PATHS_PER_ENTRY: usize = 32;
pub const DEFAULT_LEARNED_TTL: Duration = Duration::from_secs(3600);
#[derive(Debug, Clone)]
pub struct LearnedPath {
    pub path: CompatPath,
    pub hits: u64,
    pub expires_at: Instant,
}
#[derive(Debug)]
struct Entry {
    paths: Vec<LearnedPath>,
    touched: u64,
}
#[derive(Debug, Default)]
struct State {
    entries: BTreeMap<(String, String), Entry>,
    clock: u64,
}
#[derive(Debug)]
pub struct LearnedCompatDenylist {
    state: Mutex<State>,
    ttl: Duration,
}
impl Default for LearnedCompatDenylist {
    fn default() -> Self {
        Self::new(DEFAULT_LEARNED_TTL)
    }
}
impl LearnedCompatDenylist {
    pub fn new(ttl: Duration) -> Self {
        Self {
            state: Mutex::new(State::default()),
            ttl,
        }
    }
    pub fn learn(&self, provider: &str, model: &str, path: &CompatPath, payload: &Value) -> bool {
        self.learn_at(provider, model, path, payload, Instant::now())
    }
    pub fn learn_at(
        &self,
        provider: &str,
        model: &str,
        path: &CompatPath,
        payload: &Value,
        now: Instant,
    ) -> bool {
        if provider.len() > 256
            || model.len() > 256
            || resolve_optional_path(payload, path.as_str()).as_ref() != Some(path)
        {
            return false;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut state, now);
        let key = (provider.to_owned(), model.to_owned());
        if !state.entries.contains_key(&key) && state.entries.len() >= MAX_LEARNED_ENTRIES {
            if let Some(oldest) = state
                .entries
                .iter()
                .min_by_key(|(_, e)| e.touched)
                .map(|(k, _)| k.clone())
            {
                state.entries.remove(&oldest);
            }
        }
        state.clock = state.clock.saturating_add(1);
        let touched = state.clock;
        let entry = state.entries.entry(key).or_insert_with(|| Entry {
            paths: Vec::new(),
            touched,
        });
        entry.touched = touched;
        if let Some(existing) = entry.paths.iter_mut().find(|p| p.path == *path) {
            existing.expires_at = now + self.ttl;
        } else {
            if entry.paths.len() == MAX_PATHS_PER_ENTRY {
                return false;
            }
            entry.paths.push(LearnedPath {
                path: path.clone(),
                hits: 0,
                expires_at: now + self.ttl,
            });
        }
        true
    }
    pub fn apply(&self, provider: &str, model: &str, payload: &mut Value) -> usize {
        self.apply_at(provider, model, payload, Instant::now())
    }
    pub fn apply_at(
        &self,
        provider: &str,
        model: &str,
        payload: &mut Value,
        now: Instant,
    ) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut state, now);
        state.clock = state.clock.saturating_add(1);
        let touched = state.clock;
        let Some(entry) = state.entries.get_mut(&(provider.into(), model.into())) else {
            return 0;
        };
        entry.touched = touched;
        let mut count = 0;
        for learned in &mut entry.paths {
            // Recheck the semantic boundary against each current request.
            if resolve_optional_path(payload, learned.path.as_str()).is_some()
                && learned.path.remove(payload)
            {
                learned.hits = learned.hits.saturating_add(1);
                count += 1;
            }
        }
        count
    }
    pub fn paths(&self, provider: &str, model: &str) -> Vec<LearnedPath> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut state, Instant::now());
        state
            .entries
            .get(&(provider.into(), model.into()))
            .map(|e| e.paths.clone())
            .unwrap_or_default()
    }

    /// Fast guard for callers that need to know whether a request body will be
    /// inspected at all, without materializing a replay payload when there is
    /// no learned compatibility patch for this provider/model.
    pub fn has_entry(&self, provider: &str, model: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut state, Instant::now());
        state
            .entries
            .get(&(provider.into(), model.into()))
            .is_some_and(|entry| !entry.paths.is_empty())
    }
    pub fn snapshot_paths(&self) -> Vec<((String, String), Vec<String>)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut state, Instant::now());
        state
            .entries
            .iter()
            .map(|(k, e)| {
                (
                    k.clone(),
                    e.paths.iter().map(|p| p.path.as_str().to_owned()).collect(),
                )
            })
            .collect()
    }
    pub fn len(&self) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut state, Instant::now());
        state.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
fn expire(state: &mut State, now: Instant) {
    state.entries.retain(|_, entry| {
        entry.paths.retain(|p| p.expires_at > now);
        !entry.paths.is_empty()
    });
}
