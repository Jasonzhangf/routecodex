//! Capacity-bounded, TTL-evicting map with deterministic LRU eviction.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct Entry<V> {
    value: V,
    expires_at: Instant,
    touched: u64,
}

#[derive(Debug)]
pub struct BoundedTtlMap<K, V> {
    entries: BTreeMap<K, Entry<V>>,
    max_entries: usize,
    ttl: Duration,
    clock: u64,
}

impl<K: Ord + Clone, V> BoundedTtlMap<K, V> {
    pub fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: BTreeMap::new(),
            max_entries: max_entries.max(1),
            ttl,
            clock: 0,
        }
    }

    pub fn insert(&mut self, key: K, value: V) {
        self.insert_at(key, value, Instant::now());
    }

    pub fn insert_at(&mut self, key: K, value: V, now: Instant) {
        self.prune_expired_at(now);
        if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(entry_key, _)| entry_key.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.clock = self.clock.saturating_add(1);
        self.entries.insert(
            key,
            Entry {
                value,
                expires_at: now + self.ttl,
                touched: self.clock,
            },
        );
    }

    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.get_at(key, Instant::now())
    }

    pub fn get_at(&mut self, key: &K, now: Instant) -> Option<&V> {
        self.prune_expired_at(now);
        self.clock = self.clock.saturating_add(1);
        let touched = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.touched = touched;
        Some(&entry.value)
    }

    pub fn get_mut_at(&mut self, key: &K, now: Instant) -> Option<&mut V> {
        self.prune_expired_at(now);
        self.clock = self.clock.saturating_add(1);
        let touched = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.touched = touched;
        Some(&mut entry.value)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.entries.remove(key).map(|entry| entry.value)
    }

    pub fn retain<F>(&mut self, mut predicate: F)
    where
        F: FnMut(&K, &mut V) -> bool,
    {
        self.entries
            .retain(|key, entry| predicate(key, &mut entry.value));
    }

    pub fn prune_expired_at(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, entry| entry.expires_at > now);
        before.saturating_sub(self.entries.len())
    }

    pub fn len(&mut self) -> usize {
        self.prune_expired_at(Instant::now());
        self.entries.len()
    }

    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::BoundedTtlMap;
    use std::time::{Duration, Instant};

    #[test]
    fn evicts_lru_at_capacity_and_expires_by_ttl() {
        let now = Instant::now();
        let mut map = BoundedTtlMap::new(2, Duration::from_secs(60));
        map.insert_at("a", 1, now);
        map.insert_at("b", 2, now + Duration::from_secs(1));
        assert_eq!(map.get_at(&"a", now + Duration::from_secs(2)), Some(&1));
        map.insert_at("c", 3, now + Duration::from_secs(3));
        assert_eq!(map.get_at(&"b", now + Duration::from_secs(3)), None);
        assert_eq!(map.get_at(&"a", now + Duration::from_secs(3)), Some(&1));
        assert_eq!(map.get_at(&"c", now + Duration::from_secs(3)), Some(&3));

        assert_eq!(map.prune_expired_at(now + Duration::from_secs(64)), 2);
        assert!(map.is_empty());
    }
}
