//! Protocol adapters for SSE transport, extension fields and typed event rows.
//! All selection and state transitions run through the shared V3 table engine.

use routecodex_v3_config::table_fsm;
use serde_json::{Map, Value};

use super::sse_terminal_fsm::{
    apply_upstream_sse_transition, evaluate_upstream_sse_transition, V3UpstreamSseOpContext,
    V3UpstreamSseProtocol, V3UpstreamSseStreamOp, V3UpstreamSseStreamPhase,
    V3UpstreamSseTerminalKind,
};

/// Shared transport-frame wrapper for protocol SSE trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3SseTransportObject {
    event_name: Option<String>,
    data: Value,
}

impl V3SseTransportObject {
    pub fn new(event_name: Option<String>, data: Value) -> Self {
        Self { event_name, data }
    }

    pub fn event_name(&self) -> Option<&str> {
        self.event_name.as_deref()
    }

    pub fn data(&self) -> &Value {
        &self.data
    }
}

/// Shared opaque extension key/value carried losslessly across SSE trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3SseExtension {
    pub name: String,
    pub value: Value,
}

/// Declarative row mapping a protocol SSE event name to both its
/// `UPSTREAM_SSE_FSM` stream operation and its protocol reducer action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SseEventTableRow<A: Copy + 'static> {
    pub event_type: &'static str,
    pub fsm_op: V3UpstreamSseStreamOp,
    pub terminal_kind: Option<V3UpstreamSseTerminalKind>,
    pub action: A,
}

pub fn lookup_sse_event_row<A: Copy + 'static>(
    table: &'static [SseEventTableRow<A>],
    event_type: &str,
) -> Option<&'static SseEventTableRow<A>> {
    table_fsm::select(table, |row| row.event_type == event_type)
}

pub fn lookup_str_table<T: Copy + 'static>(
    table: &'static [(&'static str, T)],
    key: &str,
) -> Option<T> {
    table_fsm::select(table, |(k, _)| *k == key).map(|(_, v)| *v)
}

pub fn lookup_key_by_val<T: PartialEq + Copy + 'static>(
    table: &'static [(&'static str, T)],
    target: T,
) -> Option<&'static str> {
    table_fsm::select(table, |(_, v)| *v == target).map(|(k, _)| *k)
}

/// Evaluates and applies a single `UPSTREAM_SSE_FSM` transition in-place.
pub fn step_upstream_sse_phase(
    phase: &mut V3UpstreamSseStreamPhase,
    protocol: V3UpstreamSseProtocol,
    op: V3UpstreamSseStreamOp,
    observed_terminal: Option<V3UpstreamSseTerminalKind>,
) -> Result<(), String> {
    let ctx = V3UpstreamSseOpContext {
        protocol,
        observed_terminal,
    };
    let plan = evaluate_upstream_sse_transition(*phase, op, &ctx)?;
    *phase = apply_upstream_sse_transition(*phase, &plan);
    Ok(())
}

pub fn json_str(object: &Map<String, Value>, field: &str) -> Option<String> {
    object.get(field).and_then(Value::as_str).map(str::to_owned)
}

pub fn json_u64(object: &Map<String, Value>, field: &str) -> Option<u64> {
    object.get(field).and_then(Value::as_u64)
}

pub fn json_usize(object: &Map<String, Value>, field: &str) -> Option<usize> {
    object
        .get(field)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
}

pub fn collect_extensions_from_map(
    object: &Map<String, Value>,
    known: &[&str],
) -> Vec<V3SseExtension> {
    object
        .iter()
        .filter(|(name, _)| table_fsm::select(known, |key| *key == name.as_str()).is_none())
        .map(|(name, value)| V3SseExtension {
            name: name.clone(),
            value: value.clone(),
        })
        .collect()
}

pub fn collect_extensions_from_value(value: &Value, known: &[&str]) -> Vec<V3SseExtension> {
    value
        .as_object()
        .map(|object| collect_extensions_from_map(object, known))
        .unwrap_or_default()
}

pub fn insert_opt_str(map: &mut Map<String, Value>, key: &str, value: &Option<String>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), Value::String(value.clone()));
    }
}

pub fn insert_opt_u64(map: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), Value::from(value));
    }
}

pub fn insert_opt_usize(map: &mut Map<String, Value>, key: &str, value: Option<usize>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), Value::from(value));
    }
}

pub fn insert_extensions(map: &mut Map<String, Value>, extensions: &[V3SseExtension]) {
    for extension in extensions {
        map.insert(extension.name.clone(), extension.value.clone());
    }
}
