use routecodex_v3_protocol_ir::sse_trees::{
    sse_terminal_fsm::V3UpstreamSseTerminalKind as Kind, V3ResponsesSseReducerState,
};
use serde_json::json;

#[test]
fn conflicting_event_rows_do_not_authorize_the_first_operation() {
    use routecodex_v3_protocol_ir::sse_trees::sse_table_engine::{
        lookup_sse_event_row, SseEventTableRow,
    };
    use routecodex_v3_protocol_ir::sse_trees::sse_terminal_fsm::V3UpstreamSseStreamOp as Op;
    const EVENTS: &[SseEventTableRow<&str>] = &[
        SseEventTableRow {
            event_type: "item",
            fsm_op: Op::ReceiveDelta,
            terminal_kind: None,
            action: "append",
        },
        SseEventTableRow {
            event_type: "item",
            fsm_op: Op::ObserveTerminal,
            terminal_kind: Some(Kind::Failed),
            action: "close",
        },
    ];
    assert_eq!(
        lookup_sse_event_row(&EVENTS[..1], "item").unwrap().action,
        "append"
    );
    assert!(lookup_sse_event_row(EVENTS, "item").is_none());
}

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
