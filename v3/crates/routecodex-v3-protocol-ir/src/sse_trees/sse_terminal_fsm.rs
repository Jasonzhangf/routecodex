//! Pure zero-IO terminal classification and stream-phase transition operator for
//! upstream SSE streams across OpenAI Chat and Responses.
//!
//! Single source of truth for:
//! - Stream lifecycle phase (`AwaitingStart -> Streaming -> Terminal`)
//! - Deliverability terminal kind classification.

use routecodex_v3_config::table_fsm::{self, select};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3UpstreamSseTerminalKind {
    Completed,
    ToolCalls,
    Length,
    ContentFilter,
    FunctionCall,
    Opaque,
    Incomplete,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3UpstreamSseStreamPhase {
    #[default]
    AwaitingStart,
    Streaming,
    Terminal {
        kind: V3UpstreamSseTerminalKind,
    },
}

impl V3UpstreamSseStreamPhase {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal { .. })
    }

    pub fn terminal_kind(self) -> Option<V3UpstreamSseTerminalKind> {
        match self {
            Self::Terminal { kind } => Some(kind),
            Self::AwaitingStart | Self::Streaming => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3UpstreamSseStreamOp {
    ReceiveStart,
    ReceiveDelta,
    ReceivePing,
    ObserveTerminal,
}

use V3UpstreamSseTerminalKind::{
    self as Kind, Completed, ContentFilter, FunctionCall, Length, Opaque, ToolCalls,
};
pub(super) type ChatFinishRule = (Option<&'static str>, i32, (Option<&'static str>, Kind));

// @table:decisions object=OpenAiChatFinishReason module=sse
// Exact token or wildcard, precedence (lowest wins), replacement spelling and terminal kind.
pub(super) const CHAT_FINISH: &[ChatFinishRule] = &[
    (Some("stop"), 0, (None, Completed)),
    (Some("length"), 0, (None, Length)),
    (Some("max_tokens"), 0, (Some("length"), Length)),
    (Some("max-tokens"), 0, (Some("length"), Length)),
    (Some("max_output_tokens"), 0, (Some("length"), Length)),
    (Some("max-output-tokens"), 0, (Some("length"), Length)),
    (Some("tool_calls"), 0, (None, ToolCalls)),
    (Some("content_filter"), 0, (None, ContentFilter)),
    (Some("function_call"), 0, (None, FunctionCall)),
    (None, 1, (None, Opaque)),
];

pub(super) fn resolve_chat_finish_reason(
    raw: &str,
    rules: &[ChatFinishRule],
) -> Result<(String, Kind), &'static str> {
    let (_, _, (alias, kind)) = table_fsm::precedence(rules, |(key, priority, _)| {
        key.is_none_or(|token| raw.eq_ignore_ascii_case(token))
            .then_some(*priority)
    })
    .map_err(|_| "ambiguous Chat finish_reason declaration")?
    .ok_or("missing Chat finish_reason declaration")?;
    Ok((alias.unwrap_or(raw).to_owned(), *kind))
}

/// Canonical Responses SSE terminal event mapping.
pub fn classify_responses_sse_terminal_event(
    event_type: &str,
) -> Option<V3UpstreamSseTerminalKind> {
    const TERMINALS: &[(&str, Kind)] = &[
        ("response.completed", Kind::Completed),
        ("response.incomplete", Kind::Incomplete),
        ("response.failed", Kind::Failed),
        ("response.cancelled", Kind::Cancelled),
        ("response.canceled", Kind::Cancelled),
    ];
    select(TERMINALS, |(key, _)| *key == event_type).map(|(_, kind)| *kind)
}

/// Advance the stream phase in place for one observed operation.
///
/// Terminal observation requires a classified terminal kind; every other
/// operation is always admitted. Semantics match the declarative transition
/// table: a start frame enters streaming, a delta before the first frame
/// enters streaming, later deltas and pings keep the current phase, and a
/// terminal observation reaches the terminal phase.
pub fn step_upstream_sse_phase(
    phase: &mut V3UpstreamSseStreamPhase,
    op: V3UpstreamSseStreamOp,
    observed_terminal: Option<V3UpstreamSseTerminalKind>,
) -> Result<(), ()> {
    let next = match op {
        V3UpstreamSseStreamOp::ObserveTerminal => observed_terminal
            .map(|kind| V3UpstreamSseStreamPhase::Terminal { kind })
            .ok_or(())?,
        V3UpstreamSseStreamOp::ReceiveStart => V3UpstreamSseStreamPhase::Streaming,
        V3UpstreamSseStreamOp::ReceiveDelta => match *phase {
            V3UpstreamSseStreamPhase::AwaitingStart => V3UpstreamSseStreamPhase::Streaming,
            other => other,
        },
        V3UpstreamSseStreamOp::ReceivePing => *phase,
    };
    *phase = next;
    Ok(())
}
