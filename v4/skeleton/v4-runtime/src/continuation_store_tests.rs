// @chip:circuit-pure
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
