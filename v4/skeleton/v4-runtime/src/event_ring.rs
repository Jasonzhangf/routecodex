//! Bounded in-memory ring buffer storing sanitized proxy lifecycle metadata for WebUI.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{json, Value};

pub const DEFAULT_EVENT_RING_CAPACITY: usize = 200;

/// Metadata-only proxy lifecycle event safe for read-only WebUI display (no secrets or bodies).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentEvent {
    pub ts: u64,
    pub event: String,
    pub req_seq: u64,
    pub server_id: String,
    pub port: u16,
    pub entry_protocol: String,
    pub route_pool: String,
    pub endpoint: String,
    pub project: Option<String>,
    pub target_provider: String,
    pub target_model: String,
    pub key_alias: String,
    pub stream: bool,
    pub status: u16,
    pub latency_ms: u64,
    pub finish_reason: Option<String>,
    pub usage_in: Option<u64>,
    pub usage_out: Option<u64>,
    pub usage_cached: Option<u64>,
    pub usage_total: Option<u64>,
    pub error_hint: Option<String>,
}

impl RecentEvent {
    pub fn to_json(&self) -> Value {
        json!({
            "ts": self.ts,
            "event": self.event,
            "req_seq": self.req_seq,
            "server_id": self.server_id,
            "port": self.port,
            "entry_protocol": self.entry_protocol,
            "route_pool": self.route_pool,
            "endpoint": self.endpoint,
            "project": self.project,
            "target_provider": self.target_provider,
            "target_model": self.target_model,
            "key_alias": self.key_alias,
            "stream": self.stream,
            "status": self.status,
            "latency_ms": self.latency_ms,
            "finish_reason": self.finish_reason,
            "usage_in": self.usage_in,
            "usage_out": self.usage_out,
            "usage_cached": self.usage_cached,
            "usage_total": self.usage_total,
            "error_hint": self.error_hint,
        })
    }
}

/// Thread-safe bounded ring holding the latest `capacity` sanitized [`RecentEvent`] items.
pub struct EventRing {
    capacity: usize,
    started_at: Instant,
    events: Mutex<VecDeque<RecentEvent>>,
}

impl Default for EventRing {
    fn default() -> Self {
        Self::new(DEFAULT_EVENT_RING_CAPACITY)
    }
}

impl EventRing {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            started_at: Instant::now(),
            events: Mutex::new(VecDeque::with_capacity(capacity.max(1))),
        }
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    pub fn push(&self, event: RecentEvent) {
        let Ok(mut guard) = self.events.lock() else {
            return;
        };
        if guard.len() >= self.capacity {
            guard.pop_front();
        }
        guard.push_back(event);
    }

    /// Return recent events newest-first.
    pub fn snapshot_newest_first(&self) -> Vec<RecentEvent> {
        let Ok(guard) = self.events.lock() else {
            return Vec::new();
        };
        guard.iter().rev().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.events.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(seq: u64) -> RecentEvent {
        RecentEvent {
            ts: crate::access_log::unix_ts_ms(),
            event: "completed".to_owned(),
            req_seq: seq,
            server_id: "s1".to_owned(),
            port: 4444,
            entry_protocol: "openai-chat".to_owned(),
            route_pool: "default".to_owned(),
            endpoint: "/v1/chat/completions".to_owned(),
            project: Some("repo".to_owned()),
            target_provider: "p1".to_owned(),
            target_model: "m1".to_owned(),
            key_alias: "k1".to_owned(),
            stream: false,
            status: 200,
            latency_ms: 42,
            finish_reason: Some("stop".to_owned()),
            usage_in: Some(10),
            usage_out: Some(5),
            usage_cached: None,
            usage_total: Some(15),
            error_hint: None,
        }
    }

    #[test]
    fn event_ring_caps_capacity_and_returns_newest_first() {
        let ring = EventRing::new(2);
        ring.push(sample(1));
        ring.push(sample(2));
        ring.push(sample(3));
        assert_eq!(ring.len(), 2);
        let snap = ring.snapshot_newest_first();
        assert_eq!(snap[0].req_seq, 3);
        assert_eq!(snap[1].req_seq, 2);
    }
}
