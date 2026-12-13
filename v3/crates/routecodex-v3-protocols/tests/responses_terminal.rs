use routecodex_v3_protocols::sse_trees::{
    sse_terminal_fsm::V3UpstreamSseTerminalKind as Kind, V3ResponsesSseReducerState,
};
use serde_json::json;

#[test]
fn responses_terminal_events_update_the_public_reducer() {
    for (name, expected) in [
        ("response.completed", Some(Kind::Completed)),
        ("response.incomplete", Some(Kind::Incomplete)),
        ("response.failed", Some(Kind::Failed)),
        ("response.cancelled", Some(Kind::Cancelled)),
        ("response.canceled", Some(Kind::Cancelled)),
        ("response.canceled.extra", None),
    ] {
        let mut state = V3ResponsesSseReducerState::default();
        state
            .apply_event(&json!({"type":"response.created"}))
            .unwrap();
        state.apply_event(&json!({"type":name})).unwrap();
        assert_eq!(state.phase.terminal_kind(), expected, "{name}");
    }
}
