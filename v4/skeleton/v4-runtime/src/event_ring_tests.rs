// @chip:circuit-pure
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
