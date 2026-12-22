// @chip:circuit-pure
//! Pure zero-branch WebSocket classification circuit
//! (`routecodex.v3.server.websocket_classify`) driven by `@table:decisions`
//! rows and AppSDK combinational operators (`cmp`, `logic`, `mux`).
//!
//! The circuit owns only the discrete WebSocket policy: inbound client event
//! type classification, outbound frame body default-error projection, and
//! provider terminal disposition classification. Socket writes, JSON parsing
//! and transport errors stay in the thin IO shell in `websocket.rs`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm::{decide_one, select};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3WsClientEventClass {
    AcceptedCreate,
    UnsupportedType,
    MissingType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3WsFrameBodyTag {
    DirectJson,
    DirectBytes,
    DirectSse,
    DirectCommittedSse,
    RelayJson,
    RelaySse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3WsTerminalClass {
    ProjectWitness,
    SilentExternal,
    SilentNoResponse,
}

/// One inbound client event row: `(present, create_name, class)`.
pub(crate) type V3WsClientEventRow = (bool, bool, V3WsClientEventClass);

/// One outbound body row: `(tag, default_error_text)`.
pub(crate) type V3WsBodyErrorRow = (V3WsFrameBodyTag, &'static str);

/// One terminal disposition row: `(class, project_witness, silent)`.
pub(crate) type V3WsTerminalRow = (V3WsTerminalClass, bool, bool);

// @table:decisions object=WebSocketClientEventClass module=server
pub(crate) const DEFAULT_WS_CLIENT_EVENT_ROWS: &[V3WsClientEventRow] = &[
    (true, true, V3WsClientEventClass::AcceptedCreate),
    (true, false, V3WsClientEventClass::UnsupportedType),
    (false, false, V3WsClientEventClass::MissingType),
];

// @table:decisions object=WebSocketFrameBodyError module=server
pub(crate) const DEFAULT_WS_BODY_ERROR_ROWS: &[V3WsBodyErrorRow] = &[
    (V3WsFrameBodyTag::DirectJson, "V3 Responses runtime error"),
    (V3WsFrameBodyTag::DirectBytes, "V3 Responses runtime error"),
    (
        V3WsFrameBodyTag::DirectSse,
        "V3 Responses runtime stream error",
    ),
    (
        V3WsFrameBodyTag::DirectCommittedSse,
        "V3 Responses runtime stream error",
    ),
    (
        V3WsFrameBodyTag::RelayJson,
        "V3 Responses Relay runtime error",
    ),
    (
        V3WsFrameBodyTag::RelaySse,
        "V3 Responses Relay runtime stream error",
    ),
];

// @table:decisions object=WebSocketTerminalDisposition module=server
pub(crate) const DEFAULT_WS_TERMINAL_ROWS: &[V3WsTerminalRow] = &[
    (V3WsTerminalClass::ProjectWitness, true, false),
    (V3WsTerminalClass::SilentExternal, false, true),
    (V3WsTerminalClass::SilentNoResponse, false, true),
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3WsClassifyColdPolicy {
    pub client_event_rows: &'static [V3WsClientEventRow],
    pub body_error_rows: &'static [V3WsBodyErrorRow],
    pub terminal_rows: &'static [V3WsTerminalRow],
}

pub(crate) const DEFAULT_WS_CLASSIFY_COLD_POLICY: V3WsClassifyColdPolicy = V3WsClassifyColdPolicy {
    client_event_rows: DEFAULT_WS_CLIENT_EVENT_ROWS,
    body_error_rows: DEFAULT_WS_BODY_ERROR_ROWS,
    terminal_rows: DEFAULT_WS_TERMINAL_ROWS,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct V3WsClassifyFacts {
    pub event_type: Option<String>,
    pub body_tag: Option<V3WsFrameBodyTag>,
    pub terminal: Option<V3WsTerminalClass>,
}

#[derive(Debug, Clone)]
pub(crate) struct V3WsEventPort {
    event_class: V3WsClientEventClass,
    facts: V3WsClassifyFacts,
}

#[derive(Debug, Clone)]
pub(crate) struct V3WsBodyPort {
    event_class: V3WsClientEventClass,
    body_error_text: &'static str,
    facts: V3WsClassifyFacts,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3WsClassifyOutput {
    pub event_class: V3WsClientEventClass,
    pub body_error_text: &'static str,
    pub project_witness: bool,
}

const _: () = assert!(std::mem::size_of::<V3WsClassifyFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<V3WsEventPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3WsBodyPort>() <= 128);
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

fn chip_ws_project_body_error(
    cold: &V3WsClassifyColdPolicy,
    port: V3WsEventPort,
) -> Result<V3WsBodyPort, String> {
    let body_error_text = port
        .facts
        .body_tag
        .and_then(|tag| {
            select(cold.body_error_rows, |(row_tag, _)| cmp::eq(*row_tag, tag))
                .map(|(_, text)| *text)
        })
        .unwrap_or("V3 Responses runtime error");
    Ok(V3WsBodyPort {
        event_class: port.event_class,
        body_error_text,
        facts: port.facts,
    })
}

fn chip_ws_project_terminal(
    cold: &V3WsClassifyColdPolicy,
    port: V3WsBodyPort,
) -> Result<V3WsClassifyOutput, String> {
    let terminal = port
        .facts
        .terminal
        .unwrap_or(V3WsTerminalClass::SilentNoResponse);
    let project_witness = decide_one(
        cold.terminal_rows,
        |(class, _, _)| cmp::eq(*class, terminal),
        |(_, project, _)| *project,
    )
    .map_err(|_| "WebSocket terminal disposition table ambiguous or incomplete".to_string())?;
    Ok(V3WsClassifyOutput {
        event_class: port.event_class,
        body_error_text: port.body_error_text,
        project_witness,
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
                "project_body_error",
                "ws-event-port",
                "ws-body-port",
                Effect::Pure,
                chip_ws_project_body_error,
            ),
            Chip::new(
                "project_terminal",
                "ws-body-port",
                "ws-classify-output",
                Effect::Pure,
                chip_ws_project_terminal,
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
            .expect("WebSocket classify circuit must resolve")
    }

    #[test]
    fn classifies_response_create_and_rejects_other_event_types() {
        let accepted = run(V3WsClassifyFacts {
            event_type: Some("response.create".to_string()),
            body_tag: Some(V3WsFrameBodyTag::DirectJson),
            terminal: None,
        });
        assert_eq!(accepted.event_class, V3WsClientEventClass::AcceptedCreate);

        let other = run(V3WsClassifyFacts {
            event_type: Some("response.cancel".to_string()),
            body_tag: None,
            terminal: None,
        });
        assert_eq!(other.event_class, V3WsClientEventClass::UnsupportedType);

        let missing = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: None,
            terminal: None,
        });
        assert_eq!(missing.event_class, V3WsClientEventClass::MissingType);
    }

    #[test]
    fn projects_body_default_error_text_by_tag() {
        let json = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: Some(V3WsFrameBodyTag::DirectJson),
            terminal: None,
        });
        assert_eq!(json.body_error_text, "V3 Responses runtime error");

        let sse = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: Some(V3WsFrameBodyTag::DirectSse),
            terminal: None,
        });
        assert_eq!(sse.body_error_text, "V3 Responses runtime stream error");

        let relay_sse = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: Some(V3WsFrameBodyTag::RelaySse),
            terminal: None,
        });
        assert_eq!(
            relay_sse.body_error_text,
            "V3 Responses Relay runtime stream error"
        );
    }

    #[test]
    fn projects_terminal_disposition_project_or_silent() {
        let witness = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: None,
            terminal: Some(V3WsTerminalClass::ProjectWitness),
        });
        assert!(witness.project_witness);

        let external = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: None,
            terminal: Some(V3WsTerminalClass::SilentExternal),
        });
        assert!(!external.project_witness);

        let none = run(V3WsClassifyFacts {
            event_type: None,
            body_tag: None,
            terminal: None,
        });
        assert!(!none.project_witness);
    }
}
