// @chip:circuit-pure
//! SESE 2-chip response settlement circuit for OpenAI Chat completions.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    ResponseDeliveryAction, ResponseDeliveryEvent, ResponseDeliveryState,
    RESPONSE_DELIVERY_TRANSITIONS,
};

/// Buffered upstream OpenAI Chat response ready for deliverability adjudication.
#[derive(Debug, Clone, PartialEq)]
pub struct RawResponseInput {
    pub body_json: Value,
    pub want_stream: bool,
    pub model: String,
}

/// One framed Server-Sent Event ready for wire serialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

/// Settled delivery outcome emitted by `routecodex.v4.protocol.settle_response`.
#[derive(Debug, Clone, PartialEq)]
pub enum DeliverySettlementOutcome {
    Json(Value),
    Sse(Vec<SseFrame>),
    Empty502 { reason: &'static str },
}

/// Exhaustive deliverability decision emitted by `CHAT_DELIVERABILITY_PLA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliverabilityKind {
    Empty502,
    DeliverJson,
    DeliverSse,
}

// Fact vector order: [has_non_empty_text, has_tool_calls, want_stream].
// Covers all 2^3 = 8 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.chat_deliverability object=ResponseDelivery hit=unique
pub const CHAT_DELIVERABILITY_PLA: &[FlagRow<DeliverabilityKind, 3>] = &[
    FlagRow {
        when: [NOT, NOT, ANY],
        out: DeliverabilityKind::Empty502,
    },
    FlagRow {
        when: [IS, ANY, NOT],
        out: DeliverabilityKind::DeliverJson,
    },
    FlagRow {
        when: [NOT, IS, NOT],
        out: DeliverabilityKind::DeliverJson,
    },
    FlagRow {
        when: [IS, ANY, IS],
        out: DeliverabilityKind::DeliverSse,
    },
    FlagRow {
        when: [NOT, IS, IS],
        out: DeliverabilityKind::DeliverSse,
    },
];

/// Static KV mapping from `DeliverabilityKind` to the `ToolHarvested` FSM event.
const DELIVERABILITY_EVENTS: &[(DeliverabilityKind, ResponseDeliveryEvent)] = &[
    (
        DeliverabilityKind::Empty502,
        ResponseDeliveryEvent::EmitEmpty502,
    ),
    (
        DeliverabilityKind::DeliverJson,
        ResponseDeliveryEvent::MarkDeliverable,
    ),
    (
        DeliverabilityKind::DeliverSse,
        ResponseDeliveryEvent::MarkDeliverable,
    ),
];

/// Typed cold policy owning the deliverability PLA and `ResponseDelivery` FSM table.
#[derive(Debug, Clone, Copy)]
pub struct V4ProtocolSettleColdPolicy {
    pub pla_rows: &'static [FlagRow<DeliverabilityKind, 3>],
    pub transitions: &'static [TransitionRow<
        ResponseDeliveryState,
        ResponseDeliveryEvent,
        ResponseDeliveryAction,
    >],
}

pub const DEFAULT_PROTOCOL_SETTLE_POLICY: V4ProtocolSettleColdPolicy =
    V4ProtocolSettleColdPolicy {
        pla_rows: CHAT_DELIVERABILITY_PLA,
        transitions: RESPONSE_DELIVERY_TRANSITIONS,
    };

impl V4L0FlagPlaPolicy<3> for V4ProtocolSettleColdPolicy {
    type Decision = DeliverabilityKind;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 3>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ResponseDeliveryState, ResponseDeliveryEvent, ResponseDeliveryAction>
    for V4ProtocolSettleColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<
        ResponseDeliveryState,
        ResponseDeliveryEvent,
        ResponseDeliveryAction,
    >] {
        self.transitions
    }
}

pub(crate) fn is_non_empty_str(raw: &str) -> bool {
    logic::not(raw.trim().is_empty())
}

fn first_choice_message(body: &Value) -> Option<&Value> {
    body.get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
}

fn extract_deliverability_flags(body: &Value, want_stream: bool) -> [bool; 3] {
    let message = first_choice_message(body);
    let content_str_ok = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(is_non_empty_str)
        .unwrap_or(false);
    let content_arr_ok = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts.iter().fold(false, |acc, part| {
                let text_ok = part
                    .get("text")
                    .and_then(Value::as_str)
                    .map(is_non_empty_str)
                    .unwrap_or(false);
                logic::or(acc, text_ok)
            })
        })
        .unwrap_or(false);
    let refusal_ok = message
        .and_then(|m| m.get("refusal"))
        .and_then(Value::as_str)
        .map(is_non_empty_str)
        .unwrap_or(false);
    let has_tool_calls = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .fold(false, |acc, item| logic::or(acc, item.is_object()))
        })
        .unwrap_or(false);
    let has_non_empty_text = logic::or3(content_str_ok, content_arr_ok, refusal_ok);
    [has_non_empty_text, has_tool_calls, want_stream]
}

fn step_decide_deliverability(
    cold: &V4ProtocolSettleColdPolicy,
    input: RawResponseInput,
) -> Result<Tagged<DeliverabilityKind, RawResponseInput>, String> {
    let flags = extract_deliverability_flags(&input.body_json, input.want_stream);
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: flags,
            payload: input,
        },
    )
}

pub(crate) fn insert_if_present(target: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    value.into_iter().for_each(|v| {
        target.insert(key.to_owned(), v);
    });
}

fn normalize_tool_calls_for_sse(calls: &[Value]) -> Value {
    let indexed: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let mut obj = item.as_object().cloned().unwrap_or_default();
            let has_index = obj.contains_key("index");
            let entry_idx = mux::mux2_owned(
                has_index,
                obj.get("index").cloned().unwrap_or_else(|| json!(idx)),
                json!(idx),
            );
            obj.insert("index".to_owned(), entry_idx);
            Value::Object(obj)
        })
        .collect();
    Value::Array(indexed)
}

fn project_sse_frames(input: &RawResponseInput) -> Vec<SseFrame> {
    let body = &input.body_json;
    let id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("chatcmpl-v4");
    let created = body.get("created").cloned().unwrap_or_else(|| json!(0));
    let body_model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .unwrap_or(input.model.as_str());
    let first_choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    let message = first_choice.and_then(|c| c.get("message"));
    let role = message
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        .unwrap_or("assistant");
    let content = message.and_then(|m| m.get("content")).cloned();
    let refusal = message.and_then(|m| m.get("refusal")).cloned();
    let tool_calls = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
        .filter(|arr| cmp::gt(arr.len(), 0))
        .map(|arr| normalize_tool_calls_for_sse(arr));
    let has_tools = cmp::is_some(&tool_calls);
    let default_finish = mux::mux2(has_tools, "tool_calls", "stop");
    let finish_reason = first_choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .unwrap_or(default_finish);

    let mut delta = Map::new();
    delta.insert("role".to_owned(), json!(role));
    let keep_content = content
        .as_ref()
        .map(|v| logic::not(v.is_null()))
        .unwrap_or(false);
    insert_if_present(&mut delta, "content", mux::gate_opt(keep_content, ()).and(content));
    let keep_refusal = refusal
        .as_ref()
        .map(|v| logic::not(v.is_null()))
        .unwrap_or(false);
    insert_if_present(&mut delta, "refusal", mux::gate_opt(keep_refusal, ()).and(refusal));
    insert_if_present(&mut delta, "tool_calls", tool_calls);

    let content_chunk = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": body_model,
        "choices": [{
            "index": 0,
            "delta": Value::Object(delta),
            "finish_reason": Value::Null,
        }]
    });
    let mut finish_chunk = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": body_model,
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": finish_reason,
        }]
    });
    body.get("usage").cloned().into_iter().for_each(|usage| {
        finish_chunk.as_object_mut().into_iter().for_each(|obj| {
            obj.insert("usage".to_owned(), usage.clone());
        });
    });

    vec![
        SseFrame {
            event: None,
            data: content_chunk.to_string(),
        },
        SseFrame {
            event: None,
            data: finish_chunk.to_string(),
        },
        SseFrame {
            event: None,
            data: "[DONE]".to_owned(),
        },
    ]
}

fn settle_non_empty(
    cold: &V4ProtocolSettleColdPolicy,
    state: SealedState<ResponseDeliveryState>,
    kind: DeliverabilityKind,
    input: RawResponseInput,
) -> Result<DeliverySettlementOutcome, String> {
    let is_sse = cmp::eq(kind, DeliverabilityKind::DeliverSse);
    mux::mux2_lazy(
        is_sse,
        (state, input),
        |(s, req)| {
            let (s_stream, _) = l0_fsm_transition(cold, s, ResponseDeliveryEvent::StartStream)?;
            let (s_chunk, _) = l0_fsm_transition(cold, s_stream, ResponseDeliveryEvent::EmitChunk)?;
            let (_s_done, _) =
                l0_fsm_transition(cold, s_chunk, ResponseDeliveryEvent::CommitFrame)?;
            Ok(DeliverySettlementOutcome::Sse(project_sse_frames(&req)))
        },
        |(s, req)| {
            let (_s_done, _) = l0_fsm_transition(cold, s, ResponseDeliveryEvent::CommitFrame)?;
            Ok(DeliverySettlementOutcome::Json(req.body_json))
        },
    )
}

fn step_advance_and_project(
    cold: &V4ProtocolSettleColdPolicy,
    verdict: Tagged<DeliverabilityKind, RawResponseInput>,
) -> Result<DeliverySettlementOutcome, String> {
    let (_, event) = lut::lookup_unique(DELIVERABILITY_EVENTS, |(candidate, _)| {
        cmp::eq(*candidate, verdict.value)
    })
    .map_err(str::to_owned)?;
    let s0 = SealedState::<ResponseDeliveryState>::init();
    let (s1, _) = l0_fsm_transition(cold, s0, ResponseDeliveryEvent::ApplyCompat)?;
    let (s2, _) = l0_fsm_transition(cold, s1, ResponseDeliveryEvent::Normalize)?;
    let (s3, _) = l0_fsm_transition(cold, s2, ResponseDeliveryEvent::HarvestTools)?;
    let (s4, _) = l0_fsm_transition(cold, s3, *event)?;
    let is_empty = cmp::eq(verdict.value, DeliverabilityKind::Empty502);
    mux::mux2_lazy(
        is_empty,
        (s4, verdict.payload),
        |(_s_empty, _)| {
            Ok(DeliverySettlementOutcome::Empty502 {
                reason: "EMPTY_MODEL_RESPONSE",
            })
        },
        |(s_deliverable, req)| settle_non_empty(cold, s_deliverable, verdict.value, req),
    )
}

/// Acyclic SESE 2-chip circuit deciding deliverability and projecting JSON/SSE/Empty502.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_protocol_settle_response_circuit(
) -> impl CompositeChip<V4ProtocolSettleColdPolicy, RawResponseInput, DeliverySettlementOutcome> {
    StaticChain::bind_chips(
        "routecodex.v4.protocol.settle_response",
        "raw-response-input",
        "delivery-settlement-outcome",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "raw-response-input",
                "deliverability-verdict",
                Effect::Pure,
                step_decide_deliverability,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "deliverability-verdict",
                "delivery-settlement-outcome",
                Effect::Pure,
                step_advance_and_project,
            ),
        ],
    )
}

/// Format one `SseFrame` into standard wire-format Server-Sent Events text.
pub fn format_sse_frame(frame: &SseFrame) -> String {
    let ev_line = frame
        .event
        .as_deref()
        .map(|ev| format!("event: {ev}\n"))
        .unwrap_or_default();
    let prefix = mux::mux2_owned(cmp::is_some(&frame.event), ev_line, String::new());
    format!("{prefix}data: {}\n\n", frame.data)
}
