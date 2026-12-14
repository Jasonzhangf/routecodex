//! Pure zero-IO FSM operator for upstream SSE stream terminal transitions and
//! deliverability classification across OpenAI Chat, Responses, and Anthropic.
//!
//! Single source of truth for:
//! - Stream lifecycle phase (`AwaitingStart -> Streaming -> Terminal`)
//! - Operation enablement (`enabled_upstream_sse_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_upstream_sse_transition`)
//! - Deterministic state folding (`apply_upstream_sse_transition`).

use routecodex_v3_config::table_fsm::{self, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3UpstreamSseProtocol {
    OpenAiChat,
    Responses,
    Anthropic,
}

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

pub type V3UpstreamSseEnabledOp = TableFsmEnabledOp<V3UpstreamSseStreamOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3UpstreamSseOpContext {
    pub protocol: V3UpstreamSseProtocol,
    pub observed_terminal: Option<V3UpstreamSseTerminalKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3UpstreamSseTransitionPlan {
    EnterStreaming,
    StayInPhase { phase: V3UpstreamSseStreamPhase },
    ReachTerminal { kind: V3UpstreamSseTerminalKind },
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

/// Canonical OpenAI Chat `finish_reason` normalization and terminal mapping.
pub fn normalize_openai_chat_finish_reason(raw: &str) -> (String, V3UpstreamSseTerminalKind) {
    resolve_chat_finish_reason(raw, CHAT_FINISH)
        .expect("unique and complete Chat finish_reason table")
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
    table_fsm::select(TERMINALS, |(key, _)| *key == event_type).map(|(_, kind)| *kind)
}

fn reject_anthropic_post_terminal(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Result<(), String> {
    if phase.is_terminal() && matches!(ctx.protocol, V3UpstreamSseProtocol::Anthropic) {
        Err("event received after Anthropic message_stop".into())
    } else {
        Ok(())
    }
}

const UPSTREAM_SSE_FSM: TableFsmSpec<
    V3UpstreamSseStreamPhase,
    V3UpstreamSseStreamOp,
    V3UpstreamSseOpContext,
    V3UpstreamSseTransitionPlan,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3UpstreamSseStreamOp::ReceiveStart,
            guard: reject_anthropic_post_terminal,
            plan: |_, _| V3UpstreamSseTransitionPlan::EnterStreaming,
        },
        TableFsmOpRule {
            op: V3UpstreamSseStreamOp::ReceiveDelta,
            guard: |p, c| {
                reject_anthropic_post_terminal(p, c)?;
                if matches!(
                    (c.protocol, p),
                    (
                        V3UpstreamSseProtocol::Anthropic,
                        V3UpstreamSseStreamPhase::AwaitingStart
                    )
                ) {
                    Err("Anthropic stream requires message_start before deltas".into())
                } else {
                    Ok(())
                }
            },
            plan: |p, _| match p {
                V3UpstreamSseStreamPhase::AwaitingStart => {
                    V3UpstreamSseTransitionPlan::EnterStreaming
                }
                other => V3UpstreamSseTransitionPlan::StayInPhase { phase: other },
            },
        },
        TableFsmOpRule {
            op: V3UpstreamSseStreamOp::ReceivePing,
            guard: |_, _| Ok(()),
            plan: |p, _| V3UpstreamSseTransitionPlan::StayInPhase { phase: p },
        },
        TableFsmOpRule {
            op: V3UpstreamSseStreamOp::ObserveTerminal,
            guard: |p, c| {
                reject_anthropic_post_terminal(p, c)?;
                match (c.protocol, p, c.observed_terminal) {
                    (_, _, None) => {
                        Err("terminal transition requires a classified terminal kind".into())
                    }
                    (
                        V3UpstreamSseProtocol::Anthropic,
                        V3UpstreamSseStreamPhase::AwaitingStart,
                        Some(V3UpstreamSseTerminalKind::Completed),
                    ) => Err("Anthropic message_stop requires message_start first".into()),
                    _ => Ok(()),
                }
            },
            plan: |_, c| V3UpstreamSseTransitionPlan::ReachTerminal {
                kind: c.observed_terminal.expect("guarded"),
            },
        },
    ],
    apply: |_, plan| match *plan {
        V3UpstreamSseTransitionPlan::EnterStreaming => V3UpstreamSseStreamPhase::Streaming,
        V3UpstreamSseTransitionPlan::StayInPhase { phase } => phase,
        V3UpstreamSseTransitionPlan::ReachTerminal { kind } => {
            V3UpstreamSseStreamPhase::Terminal { kind }
        }
    },
};

pub fn enabled_upstream_sse_operations(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Vec<V3UpstreamSseEnabledOp> {
    UPSTREAM_SSE_FSM.enabled_operations(phase, ctx)
}

pub fn evaluate_upstream_sse_transition(
    phase: V3UpstreamSseStreamPhase,
    op: V3UpstreamSseStreamOp,
    ctx: &V3UpstreamSseOpContext,
) -> Result<V3UpstreamSseTransitionPlan, String> {
    UPSTREAM_SSE_FSM.evaluate(phase, op, ctx)
}

pub fn apply_upstream_sse_transition(
    phase: V3UpstreamSseStreamPhase,
    plan: &V3UpstreamSseTransitionPlan,
) -> V3UpstreamSseStreamPhase {
    UPSTREAM_SSE_FSM.apply(phase, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_requires_message_start_and_forbids_non_ping_after_stop() {
        let stop_ctx = V3UpstreamSseOpContext {
            protocol: V3UpstreamSseProtocol::Anthropic,
            observed_terminal: Some(V3UpstreamSseTerminalKind::Completed),
        };
        assert!(evaluate_upstream_sse_transition(
            V3UpstreamSseStreamPhase::AwaitingStart,
            V3UpstreamSseStreamOp::ObserveTerminal,
            &stop_ctx,
        )
        .is_err());

        let start = evaluate_upstream_sse_transition(
            V3UpstreamSseStreamPhase::AwaitingStart,
            V3UpstreamSseStreamOp::ReceiveStart,
            &stop_ctx,
        )
        .unwrap();
        let phase = apply_upstream_sse_transition(V3UpstreamSseStreamPhase::AwaitingStart, &start);
        assert_eq!(phase, V3UpstreamSseStreamPhase::Streaming);

        let stop = evaluate_upstream_sse_transition(
            phase,
            V3UpstreamSseStreamOp::ObserveTerminal,
            &stop_ctx,
        )
        .unwrap();
        let terminal = apply_upstream_sse_transition(phase, &stop);
        assert!(terminal.is_terminal());

        // Ping remains allowed after message_stop, deltas are denied.
        assert!(evaluate_upstream_sse_transition(
            terminal,
            V3UpstreamSseStreamOp::ReceivePing,
            &stop_ctx,
        )
        .is_ok());
        assert!(evaluate_upstream_sse_transition(
            terminal,
            V3UpstreamSseStreamOp::ReceiveDelta,
            &stop_ctx,
        )
        .is_err());
    }

    #[test]
    fn openai_chat_finish_reason_normalization_maps_aliases_consistently() {
        assert_eq!(
            normalize_openai_chat_finish_reason("max_output_tokens"),
            ("length".to_string(), V3UpstreamSseTerminalKind::Length)
        );
        assert_eq!(
            normalize_openai_chat_finish_reason("content_filter"),
            (
                "content_filter".to_string(),
                V3UpstreamSseTerminalKind::ContentFilter
            )
        );
    }
}
