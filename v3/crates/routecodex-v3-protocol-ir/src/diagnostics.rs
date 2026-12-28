use crate::types::{Direction, NodeKind, ProtocolId};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtocolIrError {
    #[error("invalid wire JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid adapter table schema: {0}")]
    Schema(String),
    #[error("invalid adapter registry: {0}")]
    Registry(String),
    #[error("protocol {protocol} is missing {direction} adapter table")]
    MissingProtocolTable {
        protocol: ProtocolId,
        direction: Direction,
    },
    #[error("adapter table {table_id} is missing node {node} for {direction}")]
    MissingNodeTable {
        table_id: String,
        node: NodeKind,
        direction: Direction,
    },
    #[error("adapter completeness failure for {table_id} {direction}/{node}: {message}")]
    IncompleteNodeTable {
        table_id: String,
        direction: Direction,
        node: NodeKind,
        message: String,
    },
    #[error("duplicate field rule for {table_id} {direction}/{node}.{field}")]
    DuplicateField {
        table_id: String,
        direction: Direction,
        node: NodeKind,
        field: String,
    },
    #[error("unknown IR field {field} for {table_id} {direction}/{node}")]
    UnknownField {
        table_id: String,
        direction: Direction,
        node: NodeKind,
        field: String,
    },
    #[error("unknown hook {hook_id} referenced by {table_id} {direction}/{node}.{field}")]
    UnknownHook {
        table_id: String,
        direction: Direction,
        node: NodeKind,
        field: String,
        hook_id: String,
    },
    #[error("invalid enum mapping for {table_id} {direction}/{node}.{field}: {message}")]
    InvalidEnumMapping {
        table_id: String,
        direction: Direction,
        node: NodeKind,
        field: String,
        message: String,
    },
    #[error("invalid predicate for {table_id} {direction}/{node}.{field}: {message}")]
    InvalidPredicate {
        table_id: String,
        direction: Direction,
        node: NodeKind,
        field: String,
        message: String,
    },
    #[error("missing required field {field} in {protocol} {direction} {node}")]
    MissingRequiredField {
        protocol: ProtocolId,
        direction: Direction,
        node: NodeKind,
        field: String,
    },
    #[error("invalid value for {protocol} {direction}/{node}.{field}: {message}")]
    InvalidFieldValue {
        protocol: ProtocolId,
        direction: Direction,
        node: NodeKind,
        field: String,
        message: String,
    },
    #[error("hook {hook_id} failed during {direction} of {node}.{field}: {message}")]
    HookFailed {
        hook_id: String,
        direction: Direction,
        node: NodeKind,
        field: String,
        message: String,
    },
    #[error("unsupported conversion field {node}.{field}: {reason}")]
    Unsupported {
        node: NodeKind,
        field: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticKind {
    UnsupportedField,
    UnmappedExtension,
    DroppedOnEncode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionDiagnostic {
    pub protocol: ProtocolId,
    pub direction: Direction,
    pub node: NodeKind,
    pub field: String,
    pub kind: DiagnosticKind,
    pub reason: String,
}

impl ConversionDiagnostic {
    pub fn new(
        protocol: ProtocolId,
        direction: Direction,
        node: NodeKind,
        field: impl Into<String>,
        kind: DiagnosticKind,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            protocol,
            direction,
            node,
            field: field.into(),
            kind,
            reason: reason.into(),
        }
    }
}
