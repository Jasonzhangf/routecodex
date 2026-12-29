// @chip:circuit-pure
//! Pure zero-branch WebSocket classification circuit
//! (`routecodex.v3.server.websocket_classify`) driven by `@table:decisions`
//! rows and AppSDK combinational operators (`cmp`, `logic`).
//!
//! The circuit owns only inbound client event type classification. Outbound
//! frame errors and provider terminal dispositions are never projected onto a
//! client: the thin IO shell in `websocket.rs` ends the transport instead.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm::decide_one;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3WsClientEventClass {
    AcceptedCreate,
    UnsupportedType,
    MissingType,
}

/// One inbound client event row: `(present, create_name, class)`.
pub(crate) type V3WsClientEventRow = (bool, bool, V3WsClientEventClass);

// @table:decisions object=WebSocketClientEventClass module=server
pub(crate) const DEFAULT_WS_CLIENT_EVENT_ROWS: &[V3WsClientEventRow] = &[
    (true, true, V3WsClientEventClass::AcceptedCreate),
    (true, false, V3WsClientEventClass::UnsupportedType),
    (false, false, V3WsClientEventClass::MissingType),
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3WsClassifyColdPolicy {
    pub client_event_rows: &'static [V3WsClientEventRow],
}

pub(crate) const DEFAULT_WS_CLASSIFY_COLD_POLICY: V3WsClassifyColdPolicy = V3WsClassifyColdPolicy {
    client_event_rows: DEFAULT_WS_CLIENT_EVENT_ROWS,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct V3WsClassifyFacts {
    pub event_type: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct V3WsEventPort {
    event_class: V3WsClientEventClass,
    facts: V3WsClassifyFacts,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3WsClassifyOutput {
    pub event_class: V3WsClientEventClass,
}

const _: () = assert!(std::mem::size_of::<V3WsClassifyFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<V3WsEventPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3WsClassifyOutput>() <= 128);

fn chip_ws_classify_client_event(
    cold: &V3WsClassifyColdPolicy,
    facts: V3WsClassifyFacts,
) -> Result<V3WsEventPort, String> {
    let event_type = facts.event_type.as_deref();
    let is_present = event_type.is_some();
    let is_create = cmp::eq(event_type, Some("response.create"));
    let event_class = decide_one(
        cold.client_event_rows,
        |(present, create, _)| {
            logic::and(cmp::eq(*present, is_present), cmp::eq(*create, is_create))
        },
        |(_, _, class)| *class,
    )
    .map_err(|_| "WebSocket client event class table ambiguous or incomplete".to_string())?;
    Ok(V3WsEventPort { event_class, facts })
}

fn chip_ws_project_output(
    _cold: &V3WsClassifyColdPolicy,
    port: V3WsEventPort,
) -> Result<V3WsClassifyOutput, String> {
    let _ = port.facts;
    Ok(V3WsClassifyOutput {
        event_class: port.event_class,
    })
}

#[compile_chips(typed)]
pub(crate) fn v3_server_websocket_classify_circuit(
) -> impl CompositeChip<V3WsClassifyColdPolicy, V3WsClassifyFacts, V3WsClassifyOutput> {
    StaticChain::bind_chips(
        "routecodex.v3.server.websocket_classify",
        "ws-classify-facts",
        "ws-classify-output",
        [
            Chip::new(
                "classify_client_event",
                "ws-classify-facts",
                "ws-event-port",
                Effect::Pure,
                chip_ws_classify_client_event,
            ),
            Chip::new(
                "project_output",
                "ws-event-port",
                "ws-classify-output",
                Effect::Pure,
                chip_ws_project_output,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(facts: V3WsClassifyFacts) -> V3WsClassifyOutput {
        v3_server_websocket_classify_circuit()
            .run(&DEFAULT_WS_CLASSIFY_COLD_POLICY, facts)
            .expect("WebSocket classification table must resolve")
    }

    #[test]
    fn classifies_client_event_types_without_branches() {
        let create = run(V3WsClassifyFacts {
            event_type: Some("response.create".to_string()),
        });
        assert_eq!(create.event_class, V3WsClientEventClass::AcceptedCreate);

        let other = run(V3WsClassifyFacts {
            event_type: Some("response.cancel".to_string()),
        });
        assert_eq!(other.event_class, V3WsClientEventClass::UnsupportedType);

        let missing = run(V3WsClassifyFacts { event_type: None });
        assert_eq!(missing.event_class, V3WsClientEventClass::MissingType);
    }
}
