//! Pure zero-IO FSM operator for upstream SSE stream terminal transitions and
//! deliverability classification across OpenAI Chat, Responses, and Anthropic.
//!
//! Single source of truth for:
//! - Stream lifecycle phase (`AwaitingStart -> Streaming -> Terminal`)
//! - Operation enablement (`enabled_upstream_sse_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_upstream_sse_transition`)
//! - Deterministic state folding (`apply_upstream_sse_transition`)
//! - Protocol-neutral deliverability verdict (`evaluate_upstream_sse_deliverability`).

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3UpstreamSseStreamPhase {
    AwaitingStart,
    Streaming,
    Terminal { kind: V3UpstreamSseTerminalKind },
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3UpstreamSseEnabledOp {
    pub op: V3UpstreamSseStreamOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3UpstreamSseEnabledOp {
    pub fn allow(op: V3UpstreamSseStreamOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3UpstreamSseStreamOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3UpstreamSseOpContext {
    pub protocol: V3UpstreamSseProtocol,
    pub observed_terminal: Option<V3UpstreamSseTerminalKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3UpstreamSseTransitionPlan {
    EnterStreaming,
    StayInPhase {
        phase: V3UpstreamSseStreamPhase,
    },
    ReachTerminal {
        kind: V3UpstreamSseTerminalKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3UpstreamSseDeliverabilityFacts {
    pub has_visible_text: bool,
    pub has_complete_tool_call: bool,
    pub has_refusal: bool,
    pub has_other_business_result: bool,
    pub has_reasoning_only: bool,
    pub has_unharvestable_tool_leakage: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3UpstreamSseDeliverabilityVerdict {
    DeliverableTerminal,
    ProviderFailureTerminal,
    EmptyUndeliverable502,
    UnharvestableToolLeakage502,
    IncompleteWithoutTerminal502,
}

/// Canonical OpenAI Chat `finish_reason` normalization and terminal mapping.
pub fn normalize_openai_chat_finish_reason(raw: &str) -> (String, V3UpstreamSseTerminalKind) {
    let normalized = match raw.to_ascii_lowercase().as_str() {
        "max_tokens" | "max-tokens" | "max_output_tokens" | "max-output-tokens" => {
            "length".to_owned()
        }
        _ => raw.to_owned(),
    };
    let kind = match normalized.to_ascii_lowercase().as_str() {
        "stop" => V3UpstreamSseTerminalKind::Completed,
        "length" | "max_tokens" | "max_output_tokens" => V3UpstreamSseTerminalKind::Length,
        "tool_calls" => V3UpstreamSseTerminalKind::ToolCalls,
        "content_filter" => V3UpstreamSseTerminalKind::ContentFilter,
        "function_call" => V3UpstreamSseTerminalKind::FunctionCall,
        _ => V3UpstreamSseTerminalKind::Opaque,
    };
    (normalized, kind)
}

/// Canonical Responses SSE terminal event mapping.
pub fn classify_responses_sse_terminal_event(
    event_type: &str,
) -> Option<V3UpstreamSseTerminalKind> {
    match event_type {
        "response.completed" => Some(V3UpstreamSseTerminalKind::Completed),
        "response.incomplete" => Some(V3UpstreamSseTerminalKind::Incomplete),
        "response.failed" => Some(V3UpstreamSseTerminalKind::Failed),
        "response.cancelled" => Some(V3UpstreamSseTerminalKind::Cancelled),
        _ => None,
    }
}

pub fn enabled_upstream_sse_operations(
    phase: V3UpstreamSseStreamPhase,
    ctx: &V3UpstreamSseOpContext,
) -> Vec<V3UpstreamSseEnabledOp> {
    let receive_ping = V3UpstreamSseEnabledOp::allow(V3UpstreamSseStreamOp::ReceivePing);

    let strict_post_terminal = matches!(ctx.protocol, V3UpstreamSseProtocol::Anthropic);
    if phase.is_terminal() && strict_post_terminal {
        return vec![
            V3UpstreamSseEnabledOp::deny(
                V3UpstreamSseStreamOp::ReceiveStart,
                "event received after Anthropic message_stop",
            ),
            V3UpstreamSseEnabledOp::deny(
                V3UpstreamSseStreamOp::ReceiveDelta,
                "event received after Anthropic message_stop",
            ),
            receive_ping,
            V3UpstreamSseEnabledOp::deny(
                V3UpstreamSseStreamOp::ObserveTerminal,
                "event received after Anthropic message_stop",
            ),
        ];
    }

    let receive_start = V3UpstreamSseEnabledOp::allow(V3UpstreamSseStreamOp::ReceiveStart);
    let receive_delta = V3UpstreamSseEnabledOp::allow(V3UpstreamSseStreamOp::ReceiveDelta);

    let observe_terminal = match (ctx.protocol, phase, ctx.observed_terminal) {
        (_, _, None) => V3UpstreamSseEnabledOp::deny(
            V3UpstreamSseStreamOp::ObserveTerminal,
            "terminal transition requires a classified terminal kind",
        ),
        (
            V3UpstreamSseProtocol::Anthropic,
            V3UpstreamSseStreamPhase::AwaitingStart,
            Some(V3UpstreamSseTerminalKind::Completed),
        ) => V3UpstreamSseEnabledOp::deny(
            V3UpstreamSseStreamOp::ObserveTerminal,
            "Anthropic message_stop requires message_start first",
        ),
        _ => V3UpstreamSseEnabledOp::allow(V3UpstreamSseStreamOp::ObserveTerminal),
    };

    vec![receive_start, receive_delta, receive_ping, observe_terminal]
}

pub fn evaluate_upstream_sse_transition(
    phase: V3UpstreamSseStreamPhase,
    op: V3UpstreamSseStreamOp,
    ctx: &V3UpstreamSseOpContext,
) -> Result<V3UpstreamSseTransitionPlan, String> {
    let ops = enabled_upstream_sse_operations(phase, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }

    Ok(match op {
        V3UpstreamSseStreamOp::ReceiveStart => V3UpstreamSseTransitionPlan::EnterStreaming,
        V3UpstreamSseStreamOp::ReceivePing => V3UpstreamSseTransitionPlan::StayInPhase { phase },
        V3UpstreamSseStreamOp::ReceiveDelta => match phase {
            V3UpstreamSseStreamPhase::AwaitingStart => V3UpstreamSseTransitionPlan::EnterStreaming,
            other => V3UpstreamSseTransitionPlan::StayInPhase { phase: other },
        },
        V3UpstreamSseStreamOp::ObserveTerminal => {
            let kind = ctx
                .observed_terminal
                .ok_or_else(|| "missing observed terminal kind".to_string())?;
            V3UpstreamSseTransitionPlan::ReachTerminal { kind }
        }
    })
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

pub fn evaluate_upstream_sse_deliverability(
    phase: V3UpstreamSseStreamPhase,
    facts: &V3UpstreamSseDeliverabilityFacts,
) -> V3UpstreamSseDeliverabilityVerdict {
    if facts.has_unharvestable_tool_leakage {
        return V3UpstreamSseDeliverabilityVerdict::UnharvestableToolLeakage502;
    }
    let Some(kind) = phase.terminal_kind() else {
        return V3UpstreamSseDeliverabilityVerdict::IncompleteWithoutTerminal502;
    };
    match kind {
        V3UpstreamSseTerminalKind::Failed | V3UpstreamSseTerminalKind::Cancelled => {
            V3UpstreamSseDeliverabilityVerdict::ProviderFailureTerminal
        }
        V3UpstreamSseTerminalKind::ContentFilter => {
            // `content_filter` is a legal provider terminal, never a provider failure.
            V3UpstreamSseDeliverabilityVerdict::DeliverableTerminal
        }
        V3UpstreamSseTerminalKind::Completed
        | V3UpstreamSseTerminalKind::ToolCalls
        | V3UpstreamSseTerminalKind::Length
        | V3UpstreamSseTerminalKind::FunctionCall
        | V3UpstreamSseTerminalKind::Opaque
        | V3UpstreamSseTerminalKind::Incomplete => {
            let has_deliverable = facts.has_visible_text
                || facts.has_complete_tool_call
                || facts.has_refusal
                || facts.has_other_business_result;
            if has_deliverable {
                V3UpstreamSseDeliverabilityVerdict::DeliverableTerminal
            } else {
                // Reasoning alone without a deliverable body does not authorize success.
                let _ = facts.has_reasoning_only;
                V3UpstreamSseDeliverabilityVerdict::EmptyUndeliverable502
            }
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
    fn deliverability_treats_content_filter_as_legal_and_reasoning_only_as_empty_502() {
        assert_eq!(
            evaluate_upstream_sse_deliverability(
                V3UpstreamSseStreamPhase::Terminal {
                    kind: V3UpstreamSseTerminalKind::ContentFilter
                },
                &V3UpstreamSseDeliverabilityFacts::default(),
            ),
            V3UpstreamSseDeliverabilityVerdict::DeliverableTerminal
        );
        assert_eq!(
            evaluate_upstream_sse_deliverability(
                V3UpstreamSseStreamPhase::Terminal {
                    kind: V3UpstreamSseTerminalKind::Completed
                },
                &V3UpstreamSseDeliverabilityFacts {
                    has_reasoning_only: true,
                    ..V3UpstreamSseDeliverabilityFacts::default()
                },
            ),
            V3UpstreamSseDeliverabilityVerdict::EmptyUndeliverable502
        );
        assert_eq!(
            evaluate_upstream_sse_deliverability(
                V3UpstreamSseStreamPhase::Terminal {
                    kind: V3UpstreamSseTerminalKind::Completed
                },
                &V3UpstreamSseDeliverabilityFacts {
                    has_visible_text: true,
                    has_unharvestable_tool_leakage: true,
                    ..V3UpstreamSseDeliverabilityFacts::default()
                },
            ),
            V3UpstreamSseDeliverabilityVerdict::UnharvestableToolLeakage502
        );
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
