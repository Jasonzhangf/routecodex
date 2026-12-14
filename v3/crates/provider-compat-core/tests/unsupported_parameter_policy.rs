use provider_compat_core::{recognize_unsupported_parameter, CompatPath, LearnedCompatDenylist};
use serde_json::json;

#[test]
fn learned_optional_removal_preserves_continuation() {
    let mut payload = json!({"previous_response_id":"protected","optional_extension":true});
    let cache = LearnedCompatDenylist::default();
    let protected = CompatPath::new("/previous_response_id".to_owned()).unwrap();
    assert!(!cache.learn("p", "m", &protected, &payload));
    assert!(cache.is_empty());
    let error = |field: &str| json!({"error":{"message":format!("Unknown parameter: '{field}'")}});
    assert!(
        recognize_unsupported_parameter(400, &error("previous_response_id"), &payload).is_none()
    );
    let optional =
        recognize_unsupported_parameter(400, &error("optional_extension"), &payload).unwrap();
    assert!(cache.learn("p", "m", &optional, &payload));
    assert_eq!(cache.apply("p", "m", &mut payload), 1);
    assert_eq!(payload, json!({"previous_response_id":"protected"}));
}
