// @chip:circuit-pure
//! SESE 2-chip circuit harvesting leaked `<tool_call><invoke...>` XML markup.

use crate::chat_settle::is_non_empty_str as non_blank;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Map, Value};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    ResponseDeliveryAction, ResponseDeliveryEvent, ResponseDeliveryState,
    RESPONSE_DELIVERY_TRANSITIONS,
};

const TOOL_CALL_OPEN: &str = "<tool_call>";
const TOOL_CALL_CLOSE: &str = "</tool_call>";
const INVOKE_OPEN: &str = "<invoke";
const INVOKE_CLOSE: &str = "</invoke>";
const PARAM_OPEN: &str = "<parameter";
const PARAM_CLOSE: &str = "</parameter>";

/// Input buffered canonical Chat completion passed into tool harvest.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolHarvestInput {
    pub body_json: Value,
}

/// Outcome emitted by `routecodex.v4.protocol.harvest_tools`.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolHarvestOutcome {
    Clean(Value),
    Harvested(Value),
    MalformedLeakEmpty502 { reason: &'static str },
}

/// Exhaustive PLA decision over leaked `<tool_call>` markup facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarvestDecision {
    PassthroughClean,
    AttemptHarvest,
    MalformedLeak,
}

// Fact vector order: [has_tool_call_marker, has_valid_invoke, has_existing_tool_calls].
// @table:decisions id=v4.decisions.tool_harvest object=ResponseDelivery hit=unique
pub const TOOL_HARVEST_PLA: &[FlagRow<HarvestDecision, 3>] = &[
    FlagRow {
        when: [NOT, ANY, ANY],
        out: HarvestDecision::PassthroughClean,
    },
    FlagRow {
        when: [IS, IS, ANY],
        out: HarvestDecision::AttemptHarvest,
    },
    FlagRow {
        when: [IS, NOT, NOT],
        out: HarvestDecision::MalformedLeak,
    },
    FlagRow {
        when: [IS, NOT, IS],
        out: HarvestDecision::MalformedLeak,
    },
];

/// Typed cold policy owning the harvest PLA and `ResponseDelivery` FSM table.
#[derive(Debug, Clone, Copy)]
pub struct V4ProtocolHarvestColdPolicy {
    pub pla_rows: &'static [FlagRow<HarvestDecision, 3>],
    pub transitions: &'static [TransitionRow<
        ResponseDeliveryState,
        ResponseDeliveryEvent,
        ResponseDeliveryAction,
    >],
}

pub const DEFAULT_PROTOCOL_HARVEST_POLICY: V4ProtocolHarvestColdPolicy =
    V4ProtocolHarvestColdPolicy {
        pla_rows: TOOL_HARVEST_PLA,
        transitions: RESPONSE_DELIVERY_TRANSITIONS,
    };

impl V4L0FlagPlaPolicy<3> for V4ProtocolHarvestColdPolicy {
    type Decision = HarvestDecision;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 3>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ResponseDeliveryState, ResponseDeliveryEvent, ResponseDeliveryAction>
    for V4ProtocolHarvestColdPolicy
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

#[derive(Debug, Clone)]
struct HarvestParseResult {
    cleaned_text: String,
    calls: Vec<(String, String)>,
}

fn unquote_attr(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let dq = trimmed.strip_prefix('"').and_then(|s| s.split_once('"')).map(|(v, _)| v);
    let sq = trimmed.strip_prefix('\'').and_then(|s| s.split_once('\'')).map(|(v, _)| v);
    dq.or(sq)
        .filter(|v| non_blank(v))
        .map(|v| v.trim().to_owned())
}

fn extract_name_attr(header: &str) -> Option<String> {
    header
        .split_once("name=")
        .and_then(|(_, rest)| unquote_attr(rest))
}

fn parse_param_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    let looks_json = logic::or4(
        trimmed.starts_with('{'),
        trimmed.starts_with('['),
        cmp::eq(trimmed, "true"),
        cmp::eq(trimmed, "false"),
    );
    let parsed_json = mux::gate_opt(looks_json, ())
        .and_then(|_| serde_json::from_str::<Value>(trimmed).ok());
    let parsed_num = trimmed
        .parse::<i64>()
        .ok()
        .map(Value::from)
        .or_else(|| {
            trimmed
                .contains('.')
                .then(|| trimmed.parse::<f64>().ok())
                .flatten()
                .map(Value::from)
        });
    parsed_json
        .or(parsed_num)
        .unwrap_or_else(|| Value::String(trimmed.to_owned()))
}

fn parse_parameter_blocks(body: &str) -> Option<String> {
    let mut parts = body.split(PARAM_OPEN);
    let _lead = parts.next();
    let map = parts.try_fold(Map::new(), |mut acc, chunk| {
        let (header, rest) = chunk.split_once('>')?;
        let name = extract_name_attr(header)?;
        let (val_raw, _after) = rest.split_once(PARAM_CLOSE)?;
        acc.insert(name, parse_param_value(val_raw));
        Some(acc)
    })?;
    mux::gate_opt(cmp::gt(map.len(), 0), ()).map(|_| Value::Object(map).to_string())
}

fn parse_invoke_arguments(body: &str) -> Option<String> {
    let trimmed = body.trim();
    let has_params = trimmed.contains(PARAM_OPEN);
    let is_json_obj = logic::and(trimmed.starts_with('{'), trimmed.ends_with('}'));
    let is_empty = trimmed.is_empty();
    let from_params = mux::gate_opt(has_params, ()).and_then(|_| parse_parameter_blocks(trimmed));
    let from_json = mux::gate_opt(is_json_obj, ()).and_then(|_| {
        serde_json::from_str::<Value>(trimmed)
            .ok()
            .filter(Value::is_object)
            .map(|v| v.to_string())
    });
    let from_empty = mux::gate_opt(is_empty, ()).map(|_| "{}".to_owned());
    from_params.or(from_json).or(from_empty)
}

fn parse_invoke_blocks(inner: &str) -> Option<Vec<(String, String)>> {
    let mut parts = inner.split(INVOKE_OPEN);
    let lead = parts.next()?;
    let lead_clean = mux::gate_opt(logic::not(lead.contains(INVOKE_CLOSE)), ())?;
    let _ = lead_clean;
    let calls = parts.try_fold(Vec::new(), |mut acc, chunk| {
        let (header, rest) = chunk.split_once('>')?;
        let name = extract_name_attr(header)?;
        let (body, tail) = rest.split_once(INVOKE_CLOSE)?;
        mux::gate_opt(logic::not(tail.contains(INVOKE_CLOSE)), ())?;
        let args = parse_invoke_arguments(body)?;
        acc.push((name, args));
        Some(acc)
    })?;
    mux::gate_opt(cmp::gt(calls.len(), 0), ()).map(|_| calls)
}

fn parse_leaked_tool_calls(content: &str) -> Option<HarvestParseResult> {
    let mut parts = content.split(TOOL_CALL_OPEN);
    let leading = parts.next()?;
    mux::gate_opt(logic::not(leading.contains(TOOL_CALL_CLOSE)), ())?;
    let (mut kept, calls) = parts.try_fold(
        (vec![leading.to_owned()], Vec::new()),
        |(mut texts, mut calls), chunk| {
            let (inner, trailing) = chunk.split_once(TOOL_CALL_CLOSE)?;
            mux::gate_opt(logic::not(trailing.contains(TOOL_CALL_CLOSE)), ())?;
            let parsed = parse_invoke_blocks(inner)?;
            calls.extend(parsed);
            texts.push(trailing.to_owned());
            Some((texts, calls))
        },
    )?;
    let valid_count = mux::gate_opt(cmp::gt(calls.len(), 0), ())?;
    let _ = valid_count;
    let cleaned_text = kept.drain(..).collect::<Vec<String>>().join("").trim().to_owned();
    Some(HarvestParseResult { cleaned_text, calls })
}

fn first_choice_text(body: &Value) -> Option<&str> {
    body.get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
}

fn has_existing_tools(body: &Value) -> bool {
    body.get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
        .map(|arr| cmp::gt(arr.len(), 0))
        .unwrap_or(false)
}

fn has_leak_marker(text: &str) -> bool {
    logic::or3(
        text.contains(TOOL_CALL_OPEN),
        text.contains(TOOL_CALL_CLOSE),
        text.contains(INVOKE_OPEN),
    )
}

fn apply_harvested_to_body(mut body: Value, parsed: HarvestParseResult) -> Value {
    let maybe_msg = body
        .get_mut("choices")
        .and_then(Value::as_array_mut)
        .and_then(|c| c.first_mut());
    let () = maybe_msg.map_or((), |choice| {
        let existing_len = choice
            .get("message")
            .and_then(|m| m.get("tool_calls"))
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let mut tool_calls: Vec<Value> = choice
            .get("message")
            .and_then(|m| m.get("tool_calls"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let added = parsed.calls.into_iter().enumerate().map(|(offset, (name, args))| {
            let idx = existing_len + offset;
            json!({
                "id": format!("call_harvest_{idx}"),
                "type": "function",
                "function": { "name": name, "arguments": args }
            })
        });
        tool_calls.extend(added);
        let new_content = mux::mux2_owned(
            non_blank(&parsed.cleaned_text),
            Value::String(parsed.cleaned_text),
            Value::Null,
        );
        let () = choice.get_mut("message").and_then(Value::as_object_mut).map_or((), |msg| {
            msg.insert("content".to_owned(), new_content);
            msg.insert("tool_calls".to_owned(), Value::Array(tool_calls));
        });
        let () = choice.as_object_mut().map_or((), |c| {
            c.insert("finish_reason".to_owned(), json!("tool_calls"));
        });
    });
    body
}

#[derive(Debug, Clone)]
struct HarvestCarry {
    body_json: Value,
    parsed: Option<HarvestParseResult>,
}

fn step_decide_harvest(
    cold: &V4ProtocolHarvestColdPolicy,
    input: ToolHarvestInput,
) -> Result<Tagged<HarvestDecision, HarvestCarry>, String> {
    let content = first_choice_text(&input.body_json).unwrap_or_default();
    let has_marker = has_leak_marker(content);
    let parsed = mux::gate_opt(has_marker, ()).and_then(|_| parse_leaked_tool_calls(content));
    let flags = [
        has_marker,
        cmp::is_some(&parsed),
        has_existing_tools(&input.body_json),
    ];
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: flags,
            payload: HarvestCarry {
                body_json: input.body_json,
                parsed,
            },
        },
    )
}

fn step_transition_harvest(
    cold: &V4ProtocolHarvestColdPolicy,
    verdict: Tagged<HarvestDecision, HarvestCarry>,
) -> Result<ToolHarvestOutcome, String> {
    let s0 = SealedState::<ResponseDeliveryState>::init();
    let (s1, _) = l0_fsm_transition(cold, s0, ResponseDeliveryEvent::ApplyCompat)?;
    let (s2, _) = l0_fsm_transition(cold, s1, ResponseDeliveryEvent::Normalize)?;
    let (s3, _) = l0_fsm_transition(cold, s2, ResponseDeliveryEvent::HarvestTools)?;
    let is_malformed = cmp::eq(verdict.value, HarvestDecision::MalformedLeak);
    let is_harvest = cmp::eq(verdict.value, HarvestDecision::AttemptHarvest);
    mux::mux2_lazy(
        is_malformed,
        (s3, verdict.payload),
        |(state, _)| {
            let (_s_empty, _) =
                l0_fsm_transition(cold, state, ResponseDeliveryEvent::EmitEmpty502)?;
            Ok(ToolHarvestOutcome::MalformedLeakEmpty502 {
                reason: "MALFORMED_TOOL_CALL_LEAK",
            })
        },
        |(_state, carry)| {
            Ok(mux::mux2_lazy(
                is_harvest,
                carry,
                |c| {
                    let parsed = c.parsed.unwrap_or(HarvestParseResult {
                        cleaned_text: String::new(),
                        calls: Vec::new(),
                    });
                    ToolHarvestOutcome::Harvested(apply_harvested_to_body(c.body_json, parsed))
                },
                |c| ToolHarvestOutcome::Clean(c.body_json),
            ))
        },
    )
}

/// Acyclic SESE 2-chip circuit detecting and harvesting leaked tool XML markup.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_protocol_harvest_tools_circuit(
) -> impl CompositeChip<V4ProtocolHarvestColdPolicy, ToolHarvestInput, ToolHarvestOutcome> {
    StaticChain::bind_chips(
        "routecodex.v4.protocol.harvest_tools",
        "tool-harvest-input",
        "tool-harvest-output",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "tool-harvest-input",
                "tool-harvest-verdict",
                Effect::Pure,
                step_decide_harvest,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "tool-harvest-verdict",
                "tool-harvest-output",
                Effect::Pure,
                step_transition_harvest,
            ),
        ],
    )
}
