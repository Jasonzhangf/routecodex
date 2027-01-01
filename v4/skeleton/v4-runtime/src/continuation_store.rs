//! Bounded in-memory continuation store for `previous_response_id` Relay state.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// Maximum retained response continuation snapshots before oldest FIFO eviction.
pub const DEFAULT_MAX_CONTINUATIONS: usize = 256;

#[derive(Default)]
struct InnerStore {
    order: VecDeque<String>,
    entries: HashMap<String, Vec<Value>>,
}

/// Thread-safe bounded FIFO store keyed by upstream/client `response_id`.
pub struct ContinuationStore {
    max_entries: usize,
    inner: Mutex<InnerStore>,
}

impl Default for ContinuationStore {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CONTINUATIONS)
    }
}

impl ContinuationStore {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            inner: Mutex::new(InnerStore::default()),
        }
    }

    pub fn get(&self, response_id: &str) -> Option<Vec<Value>> {
        self.inner.lock().ok()?.entries.get(response_id).cloned()
    }

    pub fn put(&self, response_id: String, items: Vec<Value>) {
        if response_id.trim().is_empty() {
            return;
        }
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.entries.contains_key(&response_id) {
            inner.order.retain(|id| id != &response_id);
        }
        while inner.order.len() >= self.max_entries {
            if let Some(evicted) = inner.order.pop_front() {
                inner.entries.remove(&evicted);
            } else {
                break;
            }
        }
        inner.order.push_back(response_id.clone());
        inner.entries.insert(response_id, items);
    }

    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.entries.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evicts_oldest_when_bounded_capacity_exceeded() {
        let store = ContinuationStore::new(2);
        store.put("resp_1".to_owned(), vec![json!({"role": "user", "content": "one"})]);
        store.put("resp_2".to_owned(), vec![json!({"role": "user", "content": "two"})]);
        store.put("resp_3".to_owned(), vec![json!({"role": "user", "content": "three"})]);
        assert_eq!(store.len(), 2);
        assert!(store.get("resp_1").is_none());
        assert_eq!(store.get("resp_2").unwrap().len(), 1);
        assert_eq!(store.get("resp_3").unwrap().len(), 1);
    }
}
