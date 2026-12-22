//! Pure zero-IO FSM operator for upstream SSE stream terminal transitions and
//! deliverability classification across OpenAI Chat, Responses, and Anthropic.
//!
//! Single source of truth for:
//! - Stream lifecycle phase (`AwaitingStart -> Streaming -> Terminal`)
//! - Operation enablement (`enabled_upstream_sse_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_upstream_sse_transition`)
//! - Deterministic state folding (`apply_upstream_sse_transition`).

use routecodex_v3_config::table_fsm::{self, decide_one, select, TableFsmEnabledOp};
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

fn guard_receive_start(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Result<(), String> {
    reject_anthropic_post_terminal(phase, ctx)
}

fn guard_receive_delta(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Result<(), String> {
    reject_anthropic_post_terminal(phase, ctx)?;
    if matches!(
        (ctx.protocol, phase),
        (
            V3UpstreamSseProtocol::Anthropic,
            V3UpstreamSseStreamPhase::AwaitingStart
        )
    ) {
        Err("Anthropic stream requires message_start before deltas".into())
    } else {
        Ok(())
    }
}

fn guard_receive_ping(
    _phase: V3UpstreamSseStreamPhase,
    _ctx: &V3UpstreamSseOpContext,
) -> Result<(), String> {
    Ok(())
}

fn guard_observe_terminal(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Result<(), String> {
    reject_anthropic_post_terminal(phase, ctx)?;
    match (ctx.protocol, phase, ctx.observed_terminal) {
        (_, _, None) => Err("terminal transition requires a classified terminal kind".into()),
        (
            V3UpstreamSseProtocol::Anthropic,
            V3UpstreamSseStreamPhase::AwaitingStart,
            Some(V3UpstreamSseTerminalKind::Completed),
        ) => Err("Anthropic message_stop requires message_start first".into()),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpstreamSseTablePhase {
    AwaitingStart,
    Streaming,
    TerminalObserved,
}

fn upstream_sse_to_table_phase(phase: V3UpstreamSseStreamPhase) -> UpstreamSseTablePhase {
    match phase {
        V3UpstreamSseStreamPhase::AwaitingStart => UpstreamSseTablePhase::AwaitingStart,
        V3UpstreamSseStreamPhase::Streaming => UpstreamSseTablePhase::Streaming,
        V3UpstreamSseStreamPhase::Terminal { .. } => UpstreamSseTablePhase::TerminalObserved,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpstreamSseGuard {
    ReceiveStart,
    ReceiveDelta,
    ReceivePing,
    ObserveTerminal,
}

fn upstream_sse_guard(
    guard: UpstreamSseGuard,
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Result<(), String> {
    match guard {
        UpstreamSseGuard::ReceiveStart => guard_receive_start(phase, ctx),
        UpstreamSseGuard::ReceiveDelta => guard_receive_delta(phase, ctx),
        UpstreamSseGuard::ReceivePing => guard_receive_ping(phase, ctx),
        UpstreamSseGuard::ObserveTerminal => guard_observe_terminal(phase, ctx),
    }
}

#[derive(Debug, Clone, Copy)]
struct UpstreamSseTransition {
    from: UpstreamSseTablePhase,
    op: V3UpstreamSseStreamOp,
    guard: UpstreamSseGuard,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    to: UpstreamSseTablePhase,
    emit: &'static str,
}

// @table:transitions object=UpstreamSseStream module=protocols initial=AwaitingStart
const UPSTREAM_SSE_TRANSITIONS: &[UpstreamSseTransition] = &[
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::AwaitingStart,
        op: V3UpstreamSseStreamOp::ReceiveStart,
        guard: UpstreamSseGuard::ReceiveStart,
        to: UpstreamSseTablePhase::Streaming,
        emit: "sse.upstream.enter_streaming",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::AwaitingStart,
        op: V3UpstreamSseStreamOp::ReceiveDelta,
        guard: UpstreamSseGuard::ReceiveDelta,
        to: UpstreamSseTablePhase::Streaming,
        emit: "sse.upstream.enter_streaming",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::AwaitingStart,
        op: V3UpstreamSseStreamOp::ReceivePing,
        guard: UpstreamSseGuard::ReceivePing,
        to: UpstreamSseTablePhase::AwaitingStart,
        emit: "sse.upstream.stay_in_phase",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::AwaitingStart,
        op: V3UpstreamSseStreamOp::ObserveTerminal,
        guard: UpstreamSseGuard::ObserveTerminal,
        to: UpstreamSseTablePhase::TerminalObserved,
        emit: "sse.upstream.reach_terminal",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::Streaming,
        op: V3UpstreamSseStreamOp::ReceiveStart,
        guard: UpstreamSseGuard::ReceiveStart,
        to: UpstreamSseTablePhase::Streaming,
        emit: "sse.upstream.enter_streaming",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::Streaming,
        op: V3UpstreamSseStreamOp::ReceiveDelta,
        guard: UpstreamSseGuard::ReceiveDelta,
        to: UpstreamSseTablePhase::Streaming,
        emit: "sse.upstream.stay_in_phase",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::Streaming,
        op: V3UpstreamSseStreamOp::ReceivePing,
        guard: UpstreamSseGuard::ReceivePing,
        to: UpstreamSseTablePhase::Streaming,
        emit: "sse.upstream.stay_in_phase",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::Streaming,
        op: V3UpstreamSseStreamOp::ObserveTerminal,
        guard: UpstreamSseGuard::ObserveTerminal,
        to: UpstreamSseTablePhase::TerminalObserved,
        emit: "sse.upstream.reach_terminal",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::TerminalObserved,
        op: V3UpstreamSseStreamOp::ReceiveStart,
        guard: UpstreamSseGuard::ReceiveStart,
        to: UpstreamSseTablePhase::Streaming,
        emit: "sse.upstream.enter_streaming",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::TerminalObserved,
        op: V3UpstreamSseStreamOp::ReceiveDelta,
        guard: UpstreamSseGuard::ReceiveDelta,
        to: UpstreamSseTablePhase::TerminalObserved,
        emit: "sse.upstream.stay_in_phase",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::TerminalObserved,
        op: V3UpstreamSseStreamOp::ReceivePing,
        guard: UpstreamSseGuard::ReceivePing,
        to: UpstreamSseTablePhase::TerminalObserved,
        emit: "sse.upstream.stay_in_phase",
    },
    UpstreamSseTransition {
        from: UpstreamSseTablePhase::TerminalObserved,
        op: V3UpstreamSseStreamOp::ObserveTerminal,
        guard: UpstreamSseGuard::ObserveTerminal,
        to: UpstreamSseTablePhase::TerminalObserved,
        emit: "sse.upstream.reach_terminal",
    },
];

const UPSTREAM_SSE_OPS: &[V3UpstreamSseStreamOp] = &[
    V3UpstreamSseStreamOp::ReceiveStart,
    V3UpstreamSseStreamOp::ReceiveDelta,
    V3UpstreamSseStreamOp::ReceivePing,
    V3UpstreamSseStreamOp::ObserveTerminal,
];

fn plan_upstream_sse_enter_streaming(
    _phase: V3UpstreamSseStreamPhase,
    _ctx: &V3UpstreamSseOpContext,
) -> V3UpstreamSseTransitionPlan {
    V3UpstreamSseTransitionPlan::EnterStreaming
}

fn plan_upstream_sse_stay_in_phase(
    phase: V3UpstreamSseStreamPhase,
    _ctx: &V3UpstreamSseOpContext,
) -> V3UpstreamSseTransitionPlan {
    V3UpstreamSseTransitionPlan::StayInPhase { phase }
}

fn plan_upstream_sse_reach_terminal(
    _phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> V3UpstreamSseTransitionPlan {
    V3UpstreamSseTransitionPlan::ReachTerminal {
        kind: ctx.observed_terminal.expect("guarded"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpstreamSsePlanKind {
    EnterStreaming,
    StayInPhase,
    ReachTerminal,
}

type UpstreamSsePlanRow = (&'static str, UpstreamSsePlanKind);

const UPSTREAM_SSE_PLAN_ROWS: &[UpstreamSsePlanRow] = &[
    (
        "sse.upstream.enter_streaming",
        UpstreamSsePlanKind::EnterStreaming,
    ),
    (
        "sse.upstream.stay_in_phase",
        UpstreamSsePlanKind::StayInPhase,
    ),
    (
        "sse.upstream.reach_terminal",
        UpstreamSsePlanKind::ReachTerminal,
    ),
];

fn project_upstream_sse_plan(
    kind: UpstreamSsePlanKind,
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> V3UpstreamSseTransitionPlan {
    match kind {
        UpstreamSsePlanKind::EnterStreaming => plan_upstream_sse_enter_streaming(phase, ctx),
        UpstreamSsePlanKind::StayInPhase => plan_upstream_sse_stay_in_phase(phase, ctx),
        UpstreamSsePlanKind::ReachTerminal => plan_upstream_sse_reach_terminal(phase, ctx),
    }
}

fn upstream_sse_deny_reason(
    phase: V3UpstreamSseStreamPhase,
    op: V3UpstreamSseStreamOp,
    ctx: &V3UpstreamSseOpContext,
) -> String {
    let table_phase = upstream_sse_to_table_phase(phase);
    select(UPSTREAM_SSE_TRANSITIONS, |row| {
        row.from == table_phase && row.op == op
    })
    .and_then(|row| upstream_sse_guard(row.guard, phase, ctx).err())
    .unwrap_or_else(|| "upstream SSE transition is not allowed".to_string())
}

pub fn enabled_upstream_sse_operations(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Vec<V3UpstreamSseEnabledOp> {
    let table_phase = upstream_sse_to_table_phase(phase);
    UPSTREAM_SSE_OPS
        .iter()
        .map(|&op| {
            let allowed = decide_one(
                UPSTREAM_SSE_TRANSITIONS,
                |row| {
                    row.from == table_phase
                        && row.op == op
                        && upstream_sse_guard(row.guard, phase, ctx).is_ok()
                },
                |row| *row,
            )
            .is_ok();
            V3UpstreamSseEnabledOp {
                op,
                enabled: allowed,
                reason: (!allowed).then(|| upstream_sse_deny_reason(phase, op, ctx)),
            }
        })
        .collect()
}

pub fn evaluate_upstream_sse_transition(
    phase: V3UpstreamSseStreamPhase,
    op: V3UpstreamSseStreamOp,
    ctx: &V3UpstreamSseOpContext,
) -> Result<V3UpstreamSseTransitionPlan, String> {
    let table_phase = upstream_sse_to_table_phase(phase);
    let row = decide_one(
        UPSTREAM_SSE_TRANSITIONS,
        |row| {
            row.from == table_phase
                && row.op == op
                && upstream_sse_guard(row.guard, phase, ctx).is_ok()
        },
        |row| *row,
    )
    .map_err(|_| upstream_sse_deny_reason(phase, op, ctx))?;
    select(UPSTREAM_SSE_PLAN_ROWS, |candidate| candidate.0 == row.emit)
        .map(|candidate| project_upstream_sse_plan(candidate.1, phase, ctx))
        .ok_or_else(|| "upstream SSE transition has no plan projection".to_string())
}

pub fn apply_upstream_sse_transition(
    _phase: V3UpstreamSseStreamPhase,
    plan: &V3UpstreamSseTransitionPlan,
) -> V3UpstreamSseStreamPhase {
    match *plan {
        V3UpstreamSseTransitionPlan::EnterStreaming => V3UpstreamSseStreamPhase::Streaming,
        V3UpstreamSseTransitionPlan::StayInPhase { phase } => phase,
        V3UpstreamSseTransitionPlan::ReachTerminal { kind } => {
            V3UpstreamSseStreamPhase::Terminal { kind }
        }
    }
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
