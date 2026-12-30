//! Pure protocol-aware Resp03 response governance.

use super::{
    ChatProcessRespError as Error, ChatProcessResponseTerminality, ChatProcessToolCall,
    ChatProcessToolKind, ChatProcessTransportIntent, ChatProcessWireProtocol,
};
use crate::direct_sse::scrub_v3_provider_model_identity_instructions;
use crate::tool_markup::{scan_tool_markup, ToolMarkupDeclarations, ToolMarkupSegment};
use crate::tool_thinking_fields::{
    recognized_v3_custom_tool_wrapper_input, tool_thinking_response_fields,
    TOOL_THINKING_RESPONSE_FIELDS,
};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolThinkingFields {
    pub reason: String,
    pub goal_alignment_confidence: Option<u8>,
}

pub fn parse_resp03_unambiguous_object(raw: &str) -> Option<Value> {
    struct ObjectVisitor;
    impl<'de> Visitor<'de> for ObjectVisitor {
        type Value = Map<String, Value>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
        where
            M: MapAccess<'de>,
        {
            let mut object = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if object.contains_key(&key) {
                    return Err(serde::de::Error::custom("ambiguous object key"));
                }
                object.insert(key, map.next_value::<Value>()?);
            }
            Ok(object)
        }
    }
    let mut deserializer = serde_json::Deserializer::from_str(raw);
    let object = deserializer.deserialize_map(ObjectVisitor).ok()?;
    deserializer.end().ok()?;
    Some(Value::Object(object))
}

fn parse_tool_thinking_fields_from_object(
    object: &serde_json::Map<String, Value>,
) -> Result<ToolThinkingFields, &'static str> {
    let reason = object
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
        .ok_or("reason")?;
    let confidence = match object.get("goal_alignment_confidence") {
        Some(Value::Number(value)) => Some(
            value
                .as_u64()
                .filter(|value| *value <= 100)
                .map(|value| value as u8)
                .ok_or("goal_alignment_confidence")?,
        ),
        Some(_) => return Err("goal_alignment_confidence"),
        None => None,
    };
    Ok(ToolThinkingFields {
        reason,
        goal_alignment_confidence: confidence,
    })
}

fn is_gemini_tool_call_object(object: &serde_json::Map<String, Value>) -> bool {
    object.contains_key("functionCall")
        || object.contains_key("functionResponse")
        || object.get("type").and_then(Value::as_str) == Some("functionCall")
}

fn tool_thinking_object_reason(
    object: &serde_json::Map<String, Value>,
) -> Option<ToolThinkingFields> {
    if is_gemini_tool_call_object(object) {
        return None;
    }
    let fields = parse_tool_thinking_fields_from_object(object).ok()?;
    Some(fields)
}

fn tool_thinking_fields_from_parameter_value(value: &Value) -> Option<ToolThinkingFields> {
    match value {
        Value::Object(object) => tool_thinking_object_reason(object),
        Value::String(text) => parse_resp03_unambiguous_object(text)
            .as_ref()
            .and_then(tool_thinking_fields_from_parameter_value),
        _ => None,
    }
}

pub fn custom_tool_thinking_wrapper(
    object: &serde_json::Map<String, Value>,
) -> Option<(ToolThinkingFields, String)> {
    if let Ok(fields) = parse_tool_thinking_fields_from_object(object) {
        let native_input = object.get("input")?.as_str()?.to_string();
        return Some((fields, native_input));
    }
    let raw_input = object.get("input")?.as_str()?.trim();
    let wrapper = if raw_input.starts_with('"') {
        let mut de = serde_json::Deserializer::from_str(raw_input);
        let encoded_wrapper = String::deserialize(&mut de).ok()?;
        de.end().ok()?;
        parse_resp03_unambiguous_object(&encoded_wrapper)?
    } else {
        parse_resp03_unambiguous_object(raw_input)?
    };
    let wrapper = wrapper.as_object()?;
    let fields = parse_tool_thinking_fields_from_object(wrapper).ok()?;
    let native_input = recognized_v3_custom_tool_wrapper_input(wrapper)?.to_string();
    Some((fields, native_input))
}

fn strip_tool_thinking_fields_from_object(object: &mut serde_json::Map<String, Value>) {
    if is_gemini_tool_call_object(object) {
        return;
    }
    if is_tool_call_object(object) {
        if object.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
            if let Some((_fields, native_input)) = custom_tool_thinking_wrapper(object) {
                object.insert("input".to_string(), Value::String(native_input));
                for &(field, _) in TOOL_THINKING_RESPONSE_FIELDS {
                    object.remove(field);
                }
            }
            return;
        }
        object.remove("model_id");
        if object.get("type").and_then(Value::as_str) == Some("tool_use") {
            if let Some(value) = object.get_mut("input") {
                strip_tool_thinking_fields_from_parameter_value(value);
            }
        } else if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            if let Some(value) = function.get_mut("arguments") {
                strip_tool_thinking_fields_from_parameter_value(value);
            }
        } else if let Some(value) = object.get_mut("arguments") {
            strip_tool_thinking_fields_from_parameter_value(value);
        }
    }
}

fn strip_tool_thinking_fields_from_parameter_value(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if tool_thinking_object_reason(object).is_some() {
                object.remove("reason");
                object.remove("goal_alignment_confidence");
            }
            object.remove("model_id");
        }
        Value::String(text) => {
            let Some(mut parsed) = parse_resp03_unambiguous_object(text) else {
                return;
            };
            let Some(parsed_object) = parsed.as_object() else {
                return;
            };
            let has_valid_tool_thinking = tool_thinking_object_reason(parsed_object).is_some();
            if !has_valid_tool_thinking && !parsed_object.contains_key("model_id") {
                return;
            }
            if let Some(parsed_object) = parsed.as_object_mut() {
                if has_valid_tool_thinking {
                    parsed_object.remove("reason");
                    parsed_object.remove("goal_alignment_confidence");
                }
                parsed_object.remove("model_id");
            }
            if let Ok(serialized) = serde_json::to_string(&parsed) {
                *text = serialized;
            }
        }
        _ => {}
    }
}

const RESP03_TOOL_THINKING_PAYLOAD_KEYS: &[(&str, bool)] = &[
    ("arguments", true),
    ("input", true),
    ("parameters", true),
    ("args", true),
    ("function", true),
];
pub const RESP03_TOOL_CALL_ITEM_TYPES: &[(&str, bool)] = &[
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_call", true),
];
const RESP03_TOOL_CALL_OBJECT_TYPES: &[(&str, bool)] = &[
    ("tool_use", true),
    ("tool_call", true),
    ("function_call", true),
    ("custom_tool_call", true),
];

pub fn strip_tool_thinking_fields_from_json(value: &mut Value) {
    match value {
        Value::Object(object) => {
            let is_gemini = is_gemini_tool_call_object(object);
            strip_tool_thinking_fields_from_object(object);
            if is_gemini {
                return;
            }
            if let Some(function) = object.get_mut("function") {
                strip_tool_thinking_fields_from_json(function);
            }
            for (key, child) in object.iter_mut() {
                if routecodex_v3_config::table_fsm::contains_key(
                    RESP03_TOOL_THINKING_PAYLOAD_KEYS,
                    key.as_str(),
                ) {
                    continue;
                }
                strip_tool_thinking_fields_from_json(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                strip_tool_thinking_fields_from_json(child);
            }
        }
        Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub fn parse_custom_tool_wrapper_for_resp03(
    arguments: &str,
) -> Option<(String, Vec<(String, Value)>)> {
    let Value::Object(wrapper) = parse_resp03_unambiguous_object(arguments)? else {
        return None;
    };
    let native_input = recognized_v3_custom_tool_wrapper_input(&wrapper)?.to_owned();
    wrapper.get("reason")?.as_str()?;
    let fields = tool_thinking_response_fields(&wrapper).collect();
    Some((native_input, fields))
}

pub fn restore_tool_thinking_custom_calls_in_payload(
    payload: &mut Value,
    original_custom_tool_names: &BTreeSet<String>,
) {
    if original_custom_tool_names.is_empty() {
        return;
    }
    if let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) {
        for item in output {
            let Some(row) = item.as_object_mut() else {
                continue;
            };
            if row.get("type").and_then(Value::as_str) != Some("function_call") {
                continue;
            }
            let Some(name) = row.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !original_custom_tool_names.contains(name) {
                continue;
            }
            let Some(arguments) = row.get("arguments").and_then(Value::as_str) else {
                continue;
            };
            let Some((native_input, fields)) = parse_custom_tool_wrapper_for_resp03(arguments)
            else {
                continue;
            };
            row.insert(
                "type".to_string(),
                Value::String("custom_tool_call".to_string()),
            );
            row.insert("input".to_string(), Value::String(native_input));
            row.remove("arguments");
            for (key, value) in fields {
                row.insert(key, value);
            }
        }
    }
    if let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices {
            let Some(tool_calls) = choice
                .pointer_mut("/message/tool_calls")
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for call in tool_calls {
                let Some(row) = call.as_object_mut() else {
                    continue;
                };
                let Some(function) = row.get_mut("function").and_then(Value::as_object_mut) else {
                    continue;
                };
                let Some(name) = function.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if !original_custom_tool_names.contains(name) {
                    continue;
                }
                let Some(arguments) = function.get("arguments").and_then(Value::as_str) else {
                    continue;
                };
                let Some((native_input, _fields)) = parse_custom_tool_wrapper_for_resp03(arguments)
                else {
                    continue;
                };
                function.insert(
                    "arguments".to_string(),
                    Value::String(serde_json::json!({"input": native_input}).to_string()),
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resp03FinishReasonBranch {
    ToolCall,
    Stop,
    Other,
}

pub struct Resp03ProtocolGovernance {
    pub status_terminality: ChatProcessResponseTerminality,
    pub tool_calls: Vec<ChatProcessToolCall>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resp03BranchPlan {
    pub project_tool_calls: bool,
}

#[allow(dead_code)]
struct Resp03GovernanceDecisionRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    escalation: &'static str,
    branch: Resp03FinishReasonBranch,
    project_tool_calls: bool,
}

// @table:decisions object=Resp03Outcome module=chat-process-resp
const RESP03_GOVERNANCE_DECISION_TABLE: &[Resp03GovernanceDecisionRule] = &[
    Resp03GovernanceDecisionRule {
        state: "MarkersStripped",
        fact: "ToolCallBranch",
        op: "ProjectApplyPatchAndRestoreCustomCalls",
        escalation: "recompute_governance",
        branch: Resp03FinishReasonBranch::ToolCall,
        project_tool_calls: true,
    },
    Resp03GovernanceDecisionRule {
        state: "MarkersStripped",
        fact: "StopBranch",
        op: "KeepGovernanceAndVerifyVisibleContent",
        escalation: "reject_empty_if_complete",
        branch: Resp03FinishReasonBranch::Stop,
        project_tool_calls: false,
    },
    Resp03GovernanceDecisionRule {
        state: "MarkersStripped",
        fact: "OtherBranch",
        op: "KeepGovernanceAndVerifyVisibleContent",
        escalation: "reject_empty_if_complete",
        branch: Resp03FinishReasonBranch::Other,
        project_tool_calls: false,
    },
];

pub fn plan_resp03_branch(branch: Resp03FinishReasonBranch) -> Resp03BranchPlan {
    let rule = routecodex_v3_config::table_fsm::select(RESP03_GOVERNANCE_DECISION_TABLE, |row| {
        row.branch == branch
    })
    .expect("all Resp03FinishReasonBranch variants covered");
    Resp03BranchPlan {
        project_tool_calls: rule.project_tool_calls,
    }
}

// @table:decisions object=Resp03FinishReasonPaths module=chat-process-resp
const RESP03_FINISH_REASON_PATHS: &[&[&str]] = &[
    &["finish_reason"],
    &["finishReason"],
    &["stop_reason"],
    &["stopReason"],
    &["response", "finish_reason"],
    &["response", "finishReason"],
    &["response", "stop_reason"],
    &["response", "stopReason"],
    &["choices", "0", "finish_reason"],
    &["candidates", "0", "finishReason"],
];

// @table:decisions object=Resp03ReasonAliases module=chat-process-resp
const RESP03_REASON_ALIASES: &[(&str, Resp03FinishReasonBranch)] = &[
    ("tool_calls", Resp03FinishReasonBranch::ToolCall),
    ("tool_call", Resp03FinishReasonBranch::ToolCall),
    ("stop", Resp03FinishReasonBranch::Stop),
    ("end_turn", Resp03FinishReasonBranch::Stop),
    ("complete", Resp03FinishReasonBranch::Stop),
    ("completed", Resp03FinishReasonBranch::Stop),
    ("STOP", Resp03FinishReasonBranch::Stop),
];

// @table:decisions object=ResponsesStatusTerminalityTable module=chat-process-resp
const RESPONSES_STATUS_TERMINALITY_TABLE: &[(&str, ChatProcessResponseTerminality)] = &[
    ("completed", ChatProcessResponseTerminality::Terminal),
    ("incomplete", ChatProcessResponseTerminality::Terminal),
    (
        "requires_action",
        ChatProcessResponseTerminality::NonTerminal,
    ),
    ("in_progress", ChatProcessResponseTerminality::NonTerminal),
    ("queued", ChatProcessResponseTerminality::NonTerminal),
];

type FinishReasonRuleRow = (
    &'static str,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Resp03FinishReasonBranch,
);

struct FinishReasonFacts {
    tool_calls: bool,
    tool_reason: bool,
    terminal: bool,
    stop_reason: bool,
    reasons_empty: bool,
    completed: bool,
}

fn finish_reason_rule_matches(row: &FinishReasonRuleRow, facts: &FinishReasonFacts) -> bool {
    let (_, tool_calls, tool_reason, terminal, stop_reason, reasons_empty, completed, _) = *row;
    let expected = [
        tool_calls,
        tool_reason,
        terminal,
        stop_reason,
        reasons_empty,
        completed,
    ];
    let observed = [
        facts.tool_calls,
        facts.tool_reason,
        facts.terminal,
        facts.stop_reason,
        facts.reasons_empty,
        facts.completed,
    ];
    expected
        .into_iter()
        .zip(observed)
        .all(|(expected, observed)| expected.is_none_or(|flag| flag == observed))
}

pub fn inspect_finish_reason(
    payload: &Value,
    governance: &Resp03ProtocolGovernance,
) -> Resp03FinishReasonBranch {
    use routecodex_v3_config::table_fsm::{find_rule, ordered};
    use Resp03FinishReasonBranch::{Other, Stop, ToolCall};
    // @table:decisions object=Resp03FinishReason module=chat-process-resp
    #[rustfmt::skip]
    const RULES: &[FinishReasonRuleRow] = &[
        ("structured_tool", Some(true), None, None, None, None, None, ToolCall),
        ("tool_reason", None, Some(true), None, None, None, None, ToolCall),
        ("terminal_stop", None, None, Some(true), Some(true), None, None, Stop),
        ("completed_without_reason", None, None, Some(true), None, Some(true), Some(true), Stop),
        ("other", None, None, None, None, None, None, Other),
    ];
    let reasons: Vec<Option<Resp03FinishReasonBranch>> = response_finish_reasons(payload)
        .iter()
        .map(|reason| {
            find_rule(RESP03_REASON_ALIASES, |&(alias, _)| alias == reason)
                .expect("response finish reason aliases must be unique")
                .map(|row| row.1)
        })
        .collect();
    let facts = FinishReasonFacts {
        tool_calls: !governance.tool_calls.is_empty(),
        tool_reason: reasons.contains(&Some(ToolCall)),
        terminal: governance.status_terminality == ChatProcessResponseTerminality::Terminal,
        stop_reason: reasons.contains(&Some(Stop)),
        reasons_empty: reasons.is_empty(),
        completed: payload.get("status").and_then(Value::as_str) == Some("completed"),
    };
    ordered(RULES, |row| finish_reason_rule_matches(row, &facts))
        .expect("response finish reason requires a terminal row")
        .7
}

fn response_finish_reasons(payload: &Value) -> Vec<String> {
    routecodex_v3_config::table_fsm::matching_map(RESP03_FINISH_REASON_PATHS, |path| {
        string_path(payload, path)
    })
    .collect()
}

fn string_path(value: &Value, path: &[&str]) -> Option<String> {
    let mut current = value;
    for segment in path {
        if let Ok(index) = segment.parse::<usize>() {
            current = current.as_array()?.get(index)?;
        } else {
            current = current.as_object()?.get(*segment)?;
        }
    }
    current.as_str().map(str::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GovernanceKind {
    Responses,
    OpenAiChat,
    Gemini,
    Anthropic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkHarvestKind {
    Responses,
    OpenAiChat,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlStripKind {
    Responses,
    OpenAiChat,
}

struct ProtocolHandler {
    protocol: ChatProcessWireProtocol,
    governance: GovernanceKind,
    think_harvest: Option<ThinkHarvestKind>,
    control_strip: Option<ControlStripKind>,
}

fn responses_governance(payload: &Value) -> Result<Resp03ProtocolGovernance, Error> {
    build_responses_protocol_governance(payload)
}

fn openai_chat_governance(payload: &Value) -> Result<Resp03ProtocolGovernance, Error> {
    build_openai_chat_protocol_governance(payload)
}

fn gemini_governance(
    payload: &Value,
    transport_intent: ChatProcessTransportIntent,
) -> Result<Resp03ProtocolGovernance, Error> {
    build_gemini_protocol_governance(payload, transport_intent)
}

fn anthropic_governance(_payload: &Value) -> Result<Resp03ProtocolGovernance, Error> {
    Err(Error::ProviderProtocolResponseMalformed {
        protocol: "anthropic",
        reason: "Anthropic provider wire is not a Relay Chat Process response protocol",
    })
}

// @table:protocols object=Resp03ProtocolHandler module=chat-process-resp
const RESP03_PROTOCOL_HANDLERS: &[ProtocolHandler] = &[
    ProtocolHandler {
        protocol: ChatProcessWireProtocol::Responses,
        governance: GovernanceKind::Responses,
        think_harvest: Some(ThinkHarvestKind::Responses),
        control_strip: Some(ControlStripKind::Responses),
    },
    ProtocolHandler {
        protocol: ChatProcessWireProtocol::OpenAiChat,
        governance: GovernanceKind::OpenAiChat,
        think_harvest: Some(ThinkHarvestKind::OpenAiChat),
        control_strip: Some(ControlStripKind::OpenAiChat),
    },
    ProtocolHandler {
        protocol: ChatProcessWireProtocol::Gemini,
        governance: GovernanceKind::Gemini,
        think_harvest: Some(ThinkHarvestKind::Gemini),
        control_strip: None,
    },
    ProtocolHandler {
        protocol: ChatProcessWireProtocol::Anthropic,
        governance: GovernanceKind::Anthropic,
        think_harvest: None,
        control_strip: None,
    },
    ProtocolHandler {
        protocol: ChatProcessWireProtocol::OpenAiImages,
        governance: GovernanceKind::Anthropic,
        think_harvest: None,
        control_strip: None,
    },
];

fn protocol_handler(protocol: ChatProcessWireProtocol) -> &'static ProtocolHandler {
    routecodex_v3_config::table_fsm::select(RESP03_PROTOCOL_HANDLERS, |handler| {
        handler.protocol == protocol
    })
    .expect("resp03 protocol handler table must cover every provider wire protocol")
}

fn run_governance(
    kind: GovernanceKind,
    payload: &Value,
    transport_intent: ChatProcessTransportIntent,
) -> Result<Resp03ProtocolGovernance, Error> {
    match kind {
        GovernanceKind::Responses => responses_governance(payload),
        GovernanceKind::OpenAiChat => openai_chat_governance(payload),
        GovernanceKind::Gemini => gemini_governance(payload, transport_intent),
        GovernanceKind::Anthropic => anthropic_governance(payload),
    }
}

fn run_think_harvest(kind: ThinkHarvestKind, value: &mut Value) -> bool {
    match kind {
        ThinkHarvestKind::Responses => harvest_responses_think_blocks(value),
        ThinkHarvestKind::OpenAiChat => harvest_openai_chat_think_blocks(value),
        ThinkHarvestKind::Gemini => harvest_gemini_think_blocks(value),
    }
}

fn run_control_strip(
    kind: ControlStripKind,
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, Error> {
    match kind {
        ControlStripKind::Responses => strip_responses_control_markers(value, declarations),
        ControlStripKind::OpenAiChat => strip_openai_chat_control_markers(value, declarations),
    }
}

pub fn build_protocol_governance(
    protocol: ChatProcessWireProtocol,
    payload: &Value,
    transport_intent: ChatProcessTransportIntent,
) -> Result<Resp03ProtocolGovernance, Error> {
    run_governance(
        protocol_handler(protocol).governance,
        payload,
        transport_intent,
    )
}

fn build_responses_protocol_governance(payload: &Value) -> Result<Resp03ProtocolGovernance, Error> {
    let object = payload
        .as_object()
        .ok_or(Error::ProviderResponseNotObject)?;
    let output = match object.get("output") {
        Some(Value::Array(output)) => output.as_slice(),
        Some(_) => return Err(Error::ProviderResponseOutputNotArray),
        None => &[],
    };
    let tool_calls = collect_responses_tool_calls(output)?;
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .ok_or(Error::MissingStatus)?;
    let status_terminality = routecodex_v3_config::table_fsm::find_rule(
        RESPONSES_STATUS_TERMINALITY_TABLE,
        |&(key, _)| key == status,
    )
    .expect("response status declarations must be unique")
    .map(|&(_, terminality)| terminality)
    .ok_or_else(|| Error::UnsupportedStatus {
        status: status.to_owned(),
    })?;
    Ok(Resp03ProtocolGovernance {
        status_terminality,
        tool_calls,
    })
}

fn collect_responses_tool_calls(output: &[Value]) -> Result<Vec<ChatProcessToolCall>, Error> {
    let mut tool_calls = Vec::new();
    for (index, item) in output.iter().enumerate() {
        let Some(item) = item.as_object() else {
            continue;
        };
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if !routecodex_v3_config::table_fsm::contains_key(RESP03_TOOL_CALL_ITEM_TYPES, kind) {
            continue;
        }
        let call_id = item
            .get("call_id")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(Error::MalformedToolCall {
                index,
                reason: "missing call_id/id",
            })?;
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("function")
                    .and_then(Value::as_object)
                    .and_then(|function| function.get("name"))
                    .and_then(Value::as_str)
            })
            .filter(|value| !value.is_empty())
            .ok_or(Error::MalformedToolCall {
                index,
                reason: "missing name/function.name",
            })?;
        tool_calls.push(ChatProcessToolCall {
            call_id: call_id.to_owned(),
            name: name.to_owned(),
            kind: classify_tool_kind(kind, name),
        });
    }
    Ok(tool_calls)
}

fn build_openai_chat_protocol_governance(
    payload: &Value,
) -> Result<Resp03ProtocolGovernance, Error> {
    let choices = payload.get("choices").and_then(Value::as_array).ok_or(
        Error::ProviderProtocolResponseMalformed {
            protocol: "openai_chat",
            reason: "choices must be an array",
        },
    )?;
    let mut output = Vec::new();
    for choice in choices {
        for call in choice
            .pointer("/message/tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            output.push(json!({
                "type": "function_call",
                "call_id": call.get("id").cloned().unwrap_or(Value::Null),
                "name": call.pointer("/function/name").cloned().unwrap_or(Value::Null)
            }));
        }
    }
    Ok(Resp03ProtocolGovernance {
        status_terminality: ChatProcessResponseTerminality::Terminal,
        tool_calls: collect_responses_tool_calls(&output)?,
    })
}

fn build_gemini_protocol_governance(
    payload: &Value,
    transport_intent: ChatProcessTransportIntent,
) -> Result<Resp03ProtocolGovernance, Error> {
    let prompt_blocked = crate::gemini_terminal_semantics::prompt_block_reason(payload).is_some();
    if payload.get("candidates").is_none() && prompt_blocked {
        return Ok(Resp03ProtocolGovernance {
            status_terminality: ChatProcessResponseTerminality::Terminal,
            tool_calls: Vec::new(),
        });
    }
    let candidates = payload.get("candidates").and_then(Value::as_array).ok_or(
        Error::ProviderProtocolResponseMalformed {
            protocol: "gemini",
            reason: "candidates must be an array",
        },
    )?;
    let mut output = Vec::new();
    for candidate in candidates {
        for part in candidate
            .get("content")
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(function_call) = part.get("functionCall") else {
                continue;
            };
            let name = function_call
                .get("name")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or(Error::ProviderProtocolResponseMalformed {
                    protocol: "gemini",
                    reason: "functionCall.name is required",
                })?;
            output.push(json!({"type":"function_call","call_id":name,"name":name}));
        }
    }
    let terminal = prompt_blocked
        || candidates.iter().any(|candidate| {
            candidate
                .get("finishReason")
                .is_some_and(|value| !value.is_null())
        });
    let status_terminality = if transport_intent == ChatProcessTransportIntent::Sse && !terminal {
        ChatProcessResponseTerminality::NonTerminal
    } else {
        ChatProcessResponseTerminality::Terminal
    };
    Ok(Resp03ProtocolGovernance {
        status_terminality,
        tool_calls: collect_responses_tool_calls(&output)?,
    })
}

enum RelayToolMatch {
    Name(&'static str),
    RawKind(&'static str),
    Prefix(&'static str),
    Any,
}

pub fn classify_tool_kind(raw_kind: &str, name: &str) -> ChatProcessToolKind {
    use ChatProcessToolKind::{ApplyPatch, Custom, Function, Mcp, Native};
    use RelayToolMatch::{Any, Name, Prefix, RawKind};
    const MCP_DOT: &str = "mcp.";
    const NATIVE_DOT: &str = "native.";
    // @table:decisions object=RelayToolKind module=chat-process-resp
    const RULES: &[(RelayToolMatch, ChatProcessToolKind)] = &[
        (Name("apply_patch"), ApplyPatch),
        (RawKind("custom_tool_call"), Custom),
        (Prefix(MCP_DOT), Mcp),
        (Prefix("mcp__"), Mcp),
        (Prefix(NATIVE_DOT), Native),
        (Prefix("native__"), Native),
        (Any, Function),
    ];
    routecodex_v3_config::table_fsm::ordered(RULES, |(pattern, _)| match pattern {
        Name(exact) => name == *exact,
        RawKind(kind) => raw_kind == *kind,
        Prefix(prefix) => name.starts_with(prefix),
        Any => true,
    })
    .expect("relay tool kind table must include its ordinary function row")
    .1
}

pub fn payload_contains(value: &Value, predicate: &impl Fn(&str, &Value) -> bool) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| predicate(key, value) || payload_contains(value, predicate)),
        Value::Array(items) => items.iter().any(|value| payload_contains(value, predicate)),
        _ => predicate("", value),
    }
}

pub fn has_markup(payload: &Value) -> bool {
    payload_contains(payload, &|_, value| {
        value.as_str().is_some_and(|text| text.contains('<'))
    })
}

pub fn harvest_think_blocks(payload: &mut Value, protocol: ChatProcessWireProtocol) -> bool {
    if !has_markup(payload) {
        return false;
    }
    protocol_handler(protocol)
        .think_harvest
        .is_some_and(|kind| run_think_harvest(kind, payload))
}

pub fn govern_control_markers(
    payload: &mut Value,
    protocol: ChatProcessWireProtocol,
) -> Result<bool, Error> {
    if !has_markup(payload) {
        return Ok(false);
    }
    let declarations = ToolMarkupDeclarations::default();
    match protocol_handler(protocol).control_strip {
        Some(kind) => run_control_strip(kind, payload, &declarations),
        None => Ok(false),
    }
}

fn strip_relay_control_marker_text(
    text: &str,
    declarations: &ToolMarkupDeclarations,
) -> Result<Option<String>, Error> {
    let scan = scan_tool_markup(text, declarations);
    if scan.incomplete_tool_invocation {
        return Err(Error::UnharvestableToolMarkup);
    }
    if !scan.removed_label {
        return Ok(None);
    }
    let mut visible = String::with_capacity(text.len());
    for segment in scan.segments {
        match segment {
            ToolMarkupSegment::Text(text) => visible.push_str(text),
            ToolMarkupSegment::Calls(calls) => {
                if let Some(call) = calls.first() {
                    visible.push_str(call.envelope);
                }
            }
        }
    }
    Ok(Some(visible))
}

fn strip_relay_control_marker_string(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, Error> {
    let Some(text) = value.as_str() else {
        return Ok(false);
    };
    let Some(stripped) = strip_relay_control_marker_text(text, declarations)? else {
        return Ok(false);
    };
    *value = Value::String(stripped);
    Ok(true)
}

#[rustfmt::skip]
const RELAY_CONTROL_TEXT_PART_KINDS: &[(&str, bool)] = &[
    ("text", true),
    ("output_text", true),
    ("input_text", true),
    ("refusal", true),
];

fn is_relay_control_text_part_kind(kind: Option<&str>) -> bool {
    kind.is_none_or(|kind| {
        routecodex_v3_config::table_fsm::select(RELAY_CONTROL_TEXT_PART_KINDS, |row| row.0 == kind)
            .is_some()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesControlItemUpdateKind {
    Message,
    Text,
}

#[derive(Debug, Clone, Copy)]
enum ResponsesControlField {
    Scalar(&'static str),
    Content,
}

const RESPONSES_MESSAGE_CONTROL_FIELDS: &[ResponsesControlField] = &[
    ResponsesControlField::Scalar("text"),
    ResponsesControlField::Content,
];
const RESPONSES_TEXT_CONTROL_FIELDS: &[ResponsesControlField] = &[
    ResponsesControlField::Scalar("text"),
    ResponsesControlField::Scalar("refusal"),
];

fn apply_responses_control_item_update(
    kind: ResponsesControlItemUpdateKind,
    object: &mut serde_json::Map<String, Value>,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, Error> {
    let fields = routecodex_v3_config::table_fsm::select(
        RESPONSES_CONTROL_ITEM_FIELDS,
        |(update_kind, _)| *update_kind == kind,
    )
    .expect("every Responses control item kind has one field list")
    .1;
    let mut changed = false;
    for field in fields {
        match field {
            ResponsesControlField::Scalar(key) => {
                if let Some(value) = object.get_mut(*key) {
                    changed |= strip_relay_control_marker_string(value, declarations)?;
                }
            }
            ResponsesControlField::Content => {
                if let Some(value) = object.get_mut("content") {
                    changed |= strip_relay_control_marker_content(value, declarations)?;
                }
            }
        }
    }
    Ok(changed)
}

// @table:decisions object=ResponsesControlItemKind module=chat-process-resp
const RESPONSES_CONTROL_ITEM_UPDATES: &[(&str, ResponsesControlItemUpdateKind)] = &[
    ("message", ResponsesControlItemUpdateKind::Message),
    ("output_text", ResponsesControlItemUpdateKind::Text),
    ("refusal", ResponsesControlItemUpdateKind::Text),
];

const RESPONSES_CONTROL_ITEM_FIELDS: &[(
    ResponsesControlItemUpdateKind,
    &[ResponsesControlField],
)] = &[
    (
        ResponsesControlItemUpdateKind::Message,
        RESPONSES_MESSAGE_CONTROL_FIELDS,
    ),
    (
        ResponsesControlItemUpdateKind::Text,
        RESPONSES_TEXT_CONTROL_FIELDS,
    ),
];

fn strip_relay_control_marker_content(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, Error> {
    match value {
        Value::String(_) => strip_relay_control_marker_string(value, declarations),
        Value::Array(parts) => {
            let mut changed = false;
            for part in parts {
                match part {
                    Value::String(_) => {
                        changed |= strip_relay_control_marker_string(part, declarations)?;
                    }
                    Value::Object(object) => {
                        let text_part = is_relay_control_text_part_kind(
                            object.get("type").and_then(Value::as_str),
                        );
                        if !text_part {
                            continue;
                        }
                        if let Some(text) = object.get_mut("text") {
                            changed |= strip_relay_control_marker_string(text, declarations)?;
                        }
                        if let Some(refusal) = object.get_mut("refusal") {
                            changed |= strip_relay_control_marker_string(refusal, declarations)?;
                        }
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {}
                }
            }
            Ok(changed)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Ok(false),
    }
}

fn strip_openai_chat_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, Error> {
    let mut changed = false;
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    for choice in choices {
        for carrier in ["message", "delta"] {
            let Some(object) = choice.get_mut(carrier).and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(content) = object.get_mut("content") {
                changed |= strip_relay_control_marker_content(content, declarations)?;
            }
        }
    }
    Ok(changed)
}

fn strip_responses_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, Error> {
    let mut changed = false;
    if let Some(output_text) = payload.get_mut("output_text") {
        changed |= strip_relay_control_marker_string(output_text, declarations)?;
    }
    let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(changed);
    };
    for item in output {
        match item {
            Value::String(_) => {
                changed |= strip_relay_control_marker_string(item, declarations)?;
            }
            Value::Object(object) => {
                if let Some(update) =
                    routecodex_v3_config::table_fsm::select(RESPONSES_CONTROL_ITEM_UPDATES, |row| {
                        Some(row.0) == object.get("type").and_then(Value::as_str)
                    })
                {
                    changed |= apply_responses_control_item_update(update.1, object, declarations)?;
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {}
        }
    }
    Ok(changed)
}

#[derive(Default)]
pub struct ThinkHarvest {
    pub visible_text: String,
    pub reasoning_segments: Vec<String>,
    pub changed: bool,
}

pub fn harvest_think_text(text: &str) -> ThinkHarvest {
    let mut output = String::new();
    let mut reasoning_segments = Vec::new();
    let mut cursor = 0usize;
    let mut changed = false;
    while let Some(relative_start) = text[cursor..].find("<think>") {
        let start = cursor + relative_start;
        output.push_str(&text[cursor..start].replace("</think>", ""));
        let content_start = start + "<think>".len();
        let Some(relative_end) = text[content_start..].find("</think>") else {
            output.push_str(&text[content_start..]);
            changed = true;
            return ThinkHarvest {
                visible_text: output,
                reasoning_segments,
                changed,
            };
        };
        let end = content_start + relative_end;
        if let Some(reasoning) = read_resp03_trimmed_owned(&text[content_start..end]) {
            reasoning_segments.push(reasoning);
        }
        cursor = end + "</think>".len();
        changed = true;
    }
    let trailing = &text[cursor..];
    if trailing.contains("</think>") {
        output.push_str(&trailing.replace("</think>", ""));
        changed = true;
    } else {
        output.push_str(trailing);
    }
    ThinkHarvest {
        visible_text: output,
        reasoning_segments,
        changed,
    }
}

pub fn read_resp03_trimmed_owned(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub fn resp03_reasoning_item(reasoning_segments: Vec<String>) -> Value {
    let mut summary = Vec::new();
    for text in reasoning_segments {
        let Some(text) = read_resp03_trimmed_owned(&text) else {
            continue;
        };
        summary.push(json!({"type":"summary_text","text":text}));
    }
    json!({
        "type": "reasoning",
        "summary": summary
    })
}

pub fn remap_response_candidate_output_indices(payload: &mut Value, output_sources: &[Vec<usize>]) {
    let Some(outcomes) = payload
        .get_mut("gemini_candidate_outcomes")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for outcome in outcomes {
        let Some(indices) = outcome
            .get_mut("output_indices")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let final_indices = output_sources
            .iter()
            .enumerate()
            .filter(|(_, sources)| {
                sources.iter().any(|source| {
                    indices
                        .iter()
                        .any(|index| index.as_u64() == Some(*source as u64))
                })
            })
            .map(|(index, _)| json!(index))
            .collect();
        *indices = final_indices;
    }
}

fn harvest_responses_think_blocks(payload: &mut Value) -> bool {
    let Some(object) = payload.as_object_mut() else {
        return false;
    };
    let Some(output) = object.get_mut("output").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    let mut next_output = Vec::with_capacity(output.len());
    let mut output_sources = Vec::with_capacity(output.len());
    let mut aggregate_output_text = String::new();
    for (source, mut item) in std::mem::take(output).into_iter().enumerate() {
        let mut reasoning_segments = Vec::new();
        if harvest_responses_output_item_think_blocks(&mut item, &mut reasoning_segments) {
            changed = true;
            if !reasoning_segments.is_empty() {
                next_output.push(resp03_reasoning_item(reasoning_segments));
                output_sources.push(vec![source]);
            }
        }
        if !is_resp03_empty_visible_text_item(&item) {
            append_resp03_output_text_segments(&mut aggregate_output_text, &item);
            next_output.push(item);
            output_sources.push(vec![source]);
        } else {
            changed = true;
        }
    }
    *output = next_output;
    if changed {
        if aggregate_output_text.trim().is_empty() {
            object.remove("output_text");
        } else {
            object.insert(
                "output_text".to_string(),
                Value::String(aggregate_output_text),
            );
        }
        remap_response_candidate_output_indices(payload, &output_sources);
    }
    changed
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponsesTextSlotKind {
    Direct,
    MessageParts,
}

// @table:decisions object=ResponsesTextSlotItem module=chat-process-resp
#[rustfmt::skip]
const RESPONSES_TEXT_SLOT_ITEMS: &[(&str, ResponsesTextSlotKind)] = &[
    ("output_text", ResponsesTextSlotKind::Direct),
    ("message", ResponsesTextSlotKind::MessageParts),
];

#[rustfmt::skip]
const RESPONSES_TEXT_SLOT_PARTS: &[(&str, bool)] = &[
    ("output_text", true),
    ("text", true),
];

fn responses_text_slot_kind(item_type: Option<&str>) -> Option<ResponsesTextSlotKind> {
    routecodex_v3_config::table_fsm::select(RESPONSES_TEXT_SLOT_ITEMS, |row| {
        Some(row.0) == item_type
    })
    .map(|row| row.1)
}

fn is_responses_text_slot_part(part_type: Option<&str>) -> bool {
    routecodex_v3_config::table_fsm::select(RESPONSES_TEXT_SLOT_PARTS, |row| {
        Some(row.0) == part_type
    })
    .is_some_and(|row| row.1)
}

fn responses_text_slot_pointers(item: &Value) -> Vec<String> {
    let Some(row) = item.as_object() else {
        return Vec::new();
    };
    let Some(kind) = responses_text_slot_kind(row.get("type").and_then(Value::as_str)) else {
        return Vec::new();
    };
    if kind == ResponsesTextSlotKind::Direct {
        return vec![String::new()];
    }
    let Some(content) = row.get("content").and_then(Value::as_array) else {
        return Vec::new();
    };
    content
        .iter()
        .enumerate()
        .filter(|(_, part)| {
            part.as_object().is_some_and(|part_row| {
                is_responses_text_slot_part(part_row.get("type").and_then(Value::as_str))
            })
        })
        .map(|(index, _)| format!("/content/{index}"))
        .collect()
}

fn harvest_responses_output_item_think_blocks(
    item: &mut Value,
    reasoning_segments: &mut Vec<String>,
) -> bool {
    let mut changed = false;
    for pointer in responses_text_slot_pointers(item) {
        let Some(slot) = item.pointer_mut(&pointer).and_then(Value::as_object_mut) else {
            continue;
        };
        if let Some(text) = slot.get("text").and_then(Value::as_str) {
            let harvest = harvest_think_text(text);
            if harvest.changed {
                changed = true;
                reasoning_segments.extend(harvest.reasoning_segments);
                slot.insert("text".to_string(), Value::String(harvest.visible_text));
            }
        }
    }
    changed
}

pub fn is_resp03_empty_visible_text_item(item: &Value) -> bool {
    let Some(row) = item.as_object() else {
        return false;
    };
    let Some(kind) = responses_text_slot_kind(row.get("type").and_then(Value::as_str)) else {
        return false;
    };
    if kind == ResponsesTextSlotKind::Direct {
        return row
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.trim().is_empty());
    }
    row.get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts.iter().all(|part| {
                part.as_object()
                    .filter(|p| is_responses_text_slot_part(p.get("type").and_then(Value::as_str)))
                    .and_then(|p| p.get("text"))
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.trim().is_empty())
            })
        })
}

pub fn append_resp03_output_text_segments(output_text: &mut String, item: &Value) {
    for pointer in responses_text_slot_pointers(item) {
        if let Some(text) = item
            .pointer(&pointer)
            .and_then(|slot| slot.get("text"))
            .and_then(Value::as_str)
        {
            output_text.push_str(text);
        }
    }
}

fn harvest_openai_chat_think_blocks(payload: &mut Value) -> bool {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for choice in choices {
        let Some(message) = choice.get_mut("message").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(content) = message.get("content").and_then(Value::as_str) else {
            continue;
        };
        let harvest = harvest_think_text(content);
        if !harvest.changed {
            continue;
        }
        changed = true;
        message.insert("content".to_string(), Value::String(harvest.visible_text));
        append_openai_chat_reasoning_content(message, harvest.reasoning_segments);
    }
    changed
}

fn join_reasoning_segments(existing: &str, segments: impl IntoIterator<Item = String>) -> String {
    std::iter::once(existing.to_string())
        .chain(
            segments
                .into_iter()
                .filter_map(|text| read_resp03_trimmed_owned(&text)),
        )
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn append_openai_chat_reasoning_content(
    message: &mut Map<String, Value>,
    reasoning_segments: Vec<String>,
) {
    let existing = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let joined = join_reasoning_segments(&existing, reasoning_segments);
    if !joined.is_empty() {
        message.insert("reasoning_content".to_string(), Value::String(joined));
    }
}

pub fn strip_tool_thinking_fields(payload: &mut Value, enabled: bool) {
    scrub_v3_provider_model_identity_instructions(payload);
    if !enabled {
        return;
    }
    strip_tool_thinking_request_artifacts(payload);
    strip_openai_chat_tool_thinking_delta(payload);
    strip_tool_thinking_fields_from_json(payload);
}

pub fn strip_tool_thinking_request_artifacts(payload: &mut Value) {
    fn visit(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if let Some(tools) = object.get_mut("tools").and_then(Value::as_array_mut) {
                    for tool in tools {
                        strip_tool(tool);
                    }
                }
                for child in object.values_mut() {
                    visit(child);
                }
            }
            Value::Array(values) => {
                for value in values {
                    visit(value);
                }
            }
            Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    fn strip_tool(tool: &mut Value) {
        let Some(object) = tool.as_object_mut() else {
            return;
        };
        strip_guidance(object.get_mut("description"));
        if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            strip_guidance(function.get_mut("description"));
            strip_schema(function.get_mut("parameters"));
        }
        strip_schema(object.get_mut("parameters"));
        strip_schema(object.get_mut("input_schema"));
    }

    fn strip_guidance(value: Option<&mut Value>) {
        let Some(Value::String(text)) = value else {
            return;
        };
        let marker = "工具调用协议（只适用于本轮工具调用";
        let Some(start) = text.find(marker) else {
            return;
        };
        text.truncate(start);
        while text.ends_with([' ', '\n', '\r']) {
            text.pop();
        }
    }

    fn strip_schema(value: Option<&mut Value>) {
        let Some(schema) = value.and_then(Value::as_object_mut) else {
            return;
        };
        let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
            return;
        };
        let removed: Vec<_> = routecodex_v3_config::table_fsm::matching(
            TOOL_THINKING_RESPONSE_FIELDS,
            |(name, _)| properties.contains_key(*name),
        )
        .map(|(name, _)| *name)
        .collect();
        for name in &removed {
            properties.remove(*name);
        }
        if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
            required.retain(|field| {
                !removed
                    .iter()
                    .any(|removed| field.as_str() == Some(*removed))
            });
        }
    }

    visit(payload);
}

fn strip_openai_chat_tool_thinking_delta(payload: &mut Value) {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return;
    };
    for choice in choices {
        let Some(delta) = choice.get_mut("delta").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(tool_calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) else {
            continue;
        };
        for tool_call in tool_calls.iter_mut() {
            let Some(function) = tool_call.get_mut("function").and_then(Value::as_object_mut)
            else {
                continue;
            };
            let Some(arguments) = function.get("arguments").and_then(Value::as_str) else {
                continue;
            };
            let Some(mut parameter) = parse_resp03_unambiguous_object(arguments) else {
                continue;
            };
            if tool_thinking_fields_from_parameter_value(&parameter).is_none() {
                continue;
            }
            strip_tool_thinking_fields_from_parameter_value(&mut parameter);
            let Ok(redacted_arguments) = serde_json::to_string(&parameter) else {
                continue;
            };
            function.insert("arguments".to_string(), Value::String(redacted_arguments));
        }
    }
}

#[derive(Clone, Copy)]
enum ResponsesToolThinkingStreamAction {
    StripRequestArtifacts,
    BufferArgumentsDelta,
    RedactArgumentsDone,
    StripOutputItemDone,
}

// @table:decisions object=ResponsesToolThinkingEventTable module=chat-process-resp
const RESPONSES_TOOL_THINKING_EVENT_TABLE: &[(&str, ResponsesToolThinkingStreamAction)] = &[
    (
        "response.created",
        ResponsesToolThinkingStreamAction::StripRequestArtifacts,
    ),
    (
        "response.function_call_arguments.delta",
        ResponsesToolThinkingStreamAction::BufferArgumentsDelta,
    ),
    (
        "response.function_call_arguments.done",
        ResponsesToolThinkingStreamAction::RedactArgumentsDone,
    ),
    (
        "response.output_item.done",
        ResponsesToolThinkingStreamAction::StripOutputItemDone,
    ),
];

fn push_buffered_tool_arg_fragment<'a>(
    buffers: &'a mut Vec<String>,
    index: usize,
    fragment: &str,
) -> &'a str {
    if buffers.len() <= index {
        buffers.resize(index + 1, String::new());
    }
    buffers[index].push_str(fragment);
    buffers[index].as_str()
}

pub fn map_anthropic_tool_thinking_stream_event(
    payload: &mut Value,
    argument_buffers: &mut Vec<String>,
) {
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(index) = payload
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
    else {
        return;
    };
    match event_type {
        "content_block_start" => {
            let Some(block) = payload
                .get_mut("content_block")
                .and_then(Value::as_object_mut)
            else {
                return;
            };
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                return;
            }
            if let Some(input) = block.get_mut("input") {
                if input.is_object() && tool_thinking_fields_from_parameter_value(input).is_some() {
                    strip_tool_thinking_fields_from_parameter_value(input);
                }
            }
        }
        "content_block_delta" => {
            let Some(delta) = payload.get_mut("delta").and_then(Value::as_object_mut) else {
                return;
            };
            if delta.get("type").and_then(Value::as_str) != Some("input_json_delta") {
                return;
            }
            let Some(partial_json) = delta
                .get("partial_json")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return;
            };
            let buffer = push_buffered_tool_arg_fragment(argument_buffers, index, &partial_json);
            delta.insert("partial_json".to_string(), Value::String(String::new()));
            if let Ok(mut object) = serde_json::from_str::<Value>(buffer) {
                if object.as_object().is_some() {
                    strip_tool_thinking_fields_from_parameter_value(&mut object);
                    if let Ok(redacted) = serde_json::to_string(&object) {
                        delta.insert("partial_json".to_string(), Value::String(redacted));
                    }
                }
            }
        }
        _ => {}
    }
}

pub fn map_tool_thinking_stream_event(
    payload: &mut Value,
    enabled: bool,
    argument_buffers: Option<&mut Vec<String>>,
) {
    if !enabled {
        return;
    }
    if payload.get("object").and_then(Value::as_str) == Some("chat.completion.chunk") {
        if let Some(buffers) = argument_buffers {
            strip_openai_chat_tool_thinking_chunk(payload, buffers);
        } else {
            strip_openai_chat_tool_thinking_delta(payload);
        }
        return;
    }
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(action) = routecodex_v3_config::table_fsm::lookup_value(
        RESPONSES_TOOL_THINKING_EVENT_TABLE,
        event_type,
    ) else {
        return;
    };
    let output_index = payload
        .get("output_index")
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .unwrap_or(0);
    match action {
        ResponsesToolThinkingStreamAction::StripRequestArtifacts => {
            strip_tool_thinking_request_artifacts(payload);
        }
        ResponsesToolThinkingStreamAction::BufferArgumentsDelta => {
            let Some(delta) = payload.get("delta").and_then(Value::as_str) else {
                return;
            };
            if let Some(buffers) = argument_buffers {
                push_buffered_tool_arg_fragment(buffers, output_index, delta);
                payload["delta"] = Value::String(String::new());
            }
        }
        ResponsesToolThinkingStreamAction::RedactArgumentsDone => {
            let buffered_arguments = argument_buffers.as_deref().and_then(|buffers| {
                buffers
                    .get(output_index)
                    .filter(|arguments| !arguments.is_empty())
                    .map(String::as_str)
            });
            let Some(arguments) =
                buffered_arguments.or_else(|| payload.get("arguments").and_then(Value::as_str))
            else {
                return;
            };
            let arguments_were_buffered = buffered_arguments.is_some();
            let Some(mut parameter) = parse_resp03_unambiguous_object(arguments) else {
                if arguments_were_buffered {
                    payload["arguments"] = Value::String(arguments.to_string());
                }
                return;
            };
            if tool_thinking_fields_from_parameter_value(&parameter).is_none() {
                if arguments_were_buffered {
                    payload["arguments"] = Value::String(arguments.to_string());
                }
                return;
            }
            strip_tool_thinking_fields_from_parameter_value(&mut parameter);
            if let Ok(redacted_arguments) = serde_json::to_string(&parameter) {
                payload["arguments"] = Value::String(redacted_arguments);
            }
        }
        ResponsesToolThinkingStreamAction::StripOutputItemDone => {
            if payload.pointer("/item/type").and_then(Value::as_str) != Some("message") {
                if let Some(item) = payload.get_mut("item").and_then(Value::as_object_mut) {
                    strip_tool_thinking_fields_from_object(item);
                }
            }
        }
    }
}

fn strip_openai_chat_tool_thinking_chunk(payload: &mut Value, argument_buffers: &mut Vec<String>) {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return;
    };
    for choice in choices {
        let Some(delta) = choice.get_mut("delta").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(tool_calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) else {
            continue;
        };
        for tool_call in tool_calls {
            let buffer_index = tool_call
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|index| usize::try_from(index).ok())
                .unwrap_or(0);
            let Some(function) = tool_call.get_mut("function").and_then(Value::as_object_mut)
            else {
                continue;
            };
            let Some(arguments) = function
                .get("arguments")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            if argument_buffers.len() <= buffer_index {
                argument_buffers.resize(buffer_index + 1, String::new());
            }
            let buffer = &mut argument_buffers[buffer_index];
            buffer.push_str(&arguments);
            match redact_tool_thinking_parameter(buffer) {
                Some(redacted) => {
                    function.insert("arguments".to_string(), Value::String(redacted));
                }
                None => {
                    function.insert("arguments".to_string(), Value::String(String::new()));
                }
            }
        }
    }
}

fn redact_tool_thinking_parameter(raw: &str) -> Option<String> {
    let mut parameter = parse_resp03_unambiguous_object(raw)?;
    strip_tool_thinking_fields_from_parameter_value(&mut parameter);
    serde_json::to_string(&parameter).ok()
}

fn has_any_key(object: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().any(|key| object.contains_key(*key))
}

fn is_tool_call_object(object: &serde_json::Map<String, Value>) -> bool {
    let object_type = object.get("type").and_then(Value::as_str);
    if object_type.is_some_and(|kind| {
        routecodex_v3_config::table_fsm::contains_key(RESP03_TOOL_CALL_OBJECT_TYPES, kind)
    }) {
        return true;
    }
    let function_arguments = object
        .get("function")
        .and_then(Value::as_object)
        .is_some_and(|function| has_any_key(function, &["arguments", "input", "args"]));
    let call_fields = has_any_key(object, &["arguments", "call_id", "id"]);
    if object_type == Some("function") {
        return call_fields || function_arguments;
    }
    let gemini_call = object
        .get("functionCall")
        .and_then(Value::as_object)
        .and_then(|call| call.get("name"))
        .and_then(Value::as_str)
        .is_some();
    if gemini_call {
        return true;
    }
    let has_name = object.get("name").and_then(Value::as_str).is_some();
    let function_named = object
        .get("function")
        .and_then(Value::as_object)
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str)
        .is_some();
    (has_name && has_any_key(object, &["args", "arguments", "input"]))
        || (function_named && (call_fields || function_arguments))
}

fn harvest_gemini_think_blocks(payload: &mut Value) -> bool {
    let Some(candidates) = payload.get_mut("candidates").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for candidate in candidates {
        let Some(parts) = candidate
            .get_mut("content")
            .and_then(|content| content.get_mut("parts"))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for part in parts {
            let Some(row) = part.as_object_mut() else {
                continue;
            };
            let Some(text) = row.get("text").and_then(Value::as_str) else {
                continue;
            };
            let harvest = harvest_think_text(text);
            if !harvest.changed {
                continue;
            }
            changed = true;
            row.insert("text".to_string(), Value::String(harvest.visible_text));
            let thought = join_reasoning_segments("", harvest.reasoning_segments);
            if !thought.is_empty() {
                row.insert("thought".to_string(), Value::String(thought));
            }
        }
    }
    changed
}

pub fn project_apply_patch_freeform_calls(payload: &mut Value) -> bool {
    let Some(output) = payload
        .as_object_mut()
        .and_then(|object| object.get_mut("output"))
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for item in output {
        let Some(row) = item.as_object_mut() else {
            continue;
        };
        changed |= project_apply_patch_freeform_output_item(row);
    }
    changed
}

fn project_apply_patch_freeform_output_item(row: &mut Map<String, Value>) -> bool {
    let item_type = row
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !routecodex_v3_config::table_fsm::contains_key(
        RESP03_TOOL_CALL_ITEM_TYPES,
        item_type.as_str(),
    ) {
        return false;
    }
    if read_apply_patch_tool_name(row).as_deref() != Some("apply_patch") {
        return false;
    }
    if item_type == "custom_tool_call" {
        return false;
    }

    let input = row
        .get("arguments")
        .or_else(|| row.get("input"))
        .or_else(|| row.get("args"))
        .map(normalize_apply_patch_freeform_value_for_client)
        .unwrap_or_default();
    if let Some(call_id) = row
        .get("call_id")
        .or_else(|| row.get("id"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
    {
        row.insert("call_id".to_string(), Value::String(call_id));
    }
    row.insert(
        "type".to_string(),
        Value::String("custom_tool_call".to_string()),
    );
    row.insert("name".to_string(), Value::String("apply_patch".to_string()));
    row.insert("input".to_string(), Value::String(input));
    row.remove("arguments");
    row.remove("args");
    row.remove("function");
    true
}

fn read_apply_patch_tool_name(row: &Map<String, Value>) -> Option<String> {
    let raw = match row.get("name").and_then(Value::as_str) {
        Some(name) => name,
        None => row.get("function")?.get("name")?.as_str()?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

fn normalize_apply_patch_freeform_value_for_client(value: &Value) -> String {
    match value {
        Value::String(raw) => normalize_apply_patch_freeform_input_for_client(raw),
        Value::Object(record) => record
            .get("patch")
            .or_else(|| record.get("input"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| value.to_string()),
        _ => value.to_string(),
    }
}

fn normalize_apply_patch_freeform_input_for_client(arguments_text: &str) -> String {
    let parsed = arguments_text.parse::<Value>().ok();
    let Some(Value::Object(record)) = parsed else {
        return arguments_text.to_string();
    };
    record
        .get("patch")
        .or_else(|| record.get("input"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| arguments_text.to_string())
}

pub fn has_source_explicit_nonempty_summary(payload: &Value) -> bool {
    let responses = payload
        .get("output")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some("reasoning")
                    && has_nonempty_summary_text(item.get("summary"))
            })
        });
    let openai_chat = payload
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|choice| {
                has_nonempty_summary_text(choice.pointer("/message/reasoning/summary"))
            })
        });
    responses || openai_chat
}

fn has_nonempty_summary_text(summaries: Option<&Value>) -> bool {
    summaries
        .and_then(Value::as_array)
        .is_some_and(|summaries| {
            summaries.iter().any(|summary| {
                summary
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.trim().is_empty())
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finish_reason_priority_and_status_terminality() {
        use Resp03FinishReasonBranch::{Other, Stop, ToolCall};
        let cases = [
            (json!({"status":"completed"}), Stop),
            (json!({"status":"incomplete"}), Other),
            (
                json!({"status":"completed","finish_reason":"length"}),
                Other,
            ),
            (json!({"status":"queued","stop_reason":"end_turn"}), Other),
            (json!({"status":"incomplete","finishReason":"STOP"}), Stop),
            (
                json!({"status":"completed","finish_reason":"stop","response":{"stop_reason":"tool_calls"}}),
                ToolCall,
            ),
            (
                json!({"status":"in_progress","finish_reason":"tool_call"}),
                ToolCall,
            ),
            (
                json!({"status":"completed","finish_reason":"stop","output":[
                    {"type":"function_call","call_id":"call_1","name":"tool","arguments":"{}"}
                ]}),
                ToolCall,
            ),
        ];
        for (payload, expected) in cases {
            let governance = build_protocol_governance(
                ChatProcessWireProtocol::Responses,
                &payload,
                ChatProcessTransportIntent::Json,
            )
            .unwrap();
            assert_eq!(
                inspect_finish_reason(&payload, &governance),
                expected,
                "{payload}"
            );
        }
        assert!(matches!(
            build_protocol_governance(
                ChatProcessWireProtocol::Responses,
                &json!({"status":"unknown_status"}),
                ChatProcessTransportIntent::Json
            ),
            Err(Error::UnsupportedStatus { status }) if status == "unknown_status"
        ));
    }

    #[test]
    fn four_protocol_governance_boundaries() {
        let responses = json!({
            "status":"completed",
            "output":[
                {"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{}"},
                {"type":"custom_tool_call","call_id":"call_2","name":"apply_patch","input":"p"}
            ]
        });
        let g = build_protocol_governance(
            ChatProcessWireProtocol::Responses,
            &responses,
            ChatProcessTransportIntent::Json,
        )
        .unwrap();
        assert_eq!(
            g.status_terminality,
            ChatProcessResponseTerminality::Terminal
        );
        assert_eq!(g.tool_calls.len(), 2);
        assert_eq!(g.tool_calls[0].kind, ChatProcessToolKind::Function);
        assert_eq!(g.tool_calls[1].kind, ChatProcessToolKind::ApplyPatch);

        let chat = json!({"choices":[{"message":{"tool_calls":[
            {"id":"call_1","function":{"name":"lookup","arguments":"{}"}},
            {"id":"call_2","function":{"name":"mcp.fs","arguments":"{}"}}
        ]}}]});
        let g = build_protocol_governance(
            ChatProcessWireProtocol::OpenAiChat,
            &chat,
            ChatProcessTransportIntent::Json,
        )
        .unwrap();
        assert_eq!(
            g.status_terminality,
            ChatProcessResponseTerminality::Terminal
        );
        assert_eq!(g.tool_calls[0].kind, ChatProcessToolKind::Function);
        assert_eq!(g.tool_calls[1].kind, ChatProcessToolKind::Mcp);

        let gemini_sse = json!({"candidates":[{"content":{"parts":[
            {"functionCall":{"name":"lookup"}}
        ]}}]});
        let g = build_protocol_governance(
            ChatProcessWireProtocol::Gemini,
            &gemini_sse,
            ChatProcessTransportIntent::Sse,
        )
        .unwrap();
        assert_eq!(
            g.status_terminality,
            ChatProcessResponseTerminality::NonTerminal
        );
        assert_eq!(g.tool_calls.len(), 1);

        let gemini_blocked = json!({"promptFeedback":{"blockReason":"SAFETY"}});
        let g = build_protocol_governance(
            ChatProcessWireProtocol::Gemini,
            &gemini_blocked,
            ChatProcessTransportIntent::Sse,
        )
        .unwrap();
        assert_eq!(
            g.status_terminality,
            ChatProcessResponseTerminality::Terminal
        );
        assert!(g.tool_calls.is_empty());

        assert!(matches!(
            build_protocol_governance(
                ChatProcessWireProtocol::Anthropic,
                &json!({"output":[]}),
                ChatProcessTransportIntent::Json,
            ),
            Err(Error::ProviderProtocolResponseMalformed {
                protocol: "anthropic",
                ..
            })
        ));
    }

    #[test]
    fn classify_tool_kind_table() {
        assert_eq!(
            classify_tool_kind("", "apply_patch"),
            ChatProcessToolKind::ApplyPatch
        );
        assert_eq!(
            classify_tool_kind("custom_tool_call", "x"),
            ChatProcessToolKind::Custom
        );
        assert_eq!(classify_tool_kind("", "mcp.foo"), ChatProcessToolKind::Mcp);
        assert_eq!(classify_tool_kind("", "mcp__foo"), ChatProcessToolKind::Mcp);
        assert_eq!(
            classify_tool_kind("", "native.search"),
            ChatProcessToolKind::Native
        );
        assert_eq!(
            classify_tool_kind("", "native__search"),
            ChatProcessToolKind::Native
        );
        assert_eq!(
            classify_tool_kind("function_call", "lookup"),
            ChatProcessToolKind::Function
        );
    }

    #[test]
    fn think_harvest_responses_chat_and_gemini() {
        let mut responses = json!({
            "output_text":"<think>why</think>visible",
            "output":[
                {"type":"message","content":[
                    {"type":"output_text","text":"<think>why</think>"},
                    {"type":"output_text","text":"visible"}
                ]},
                {"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{}"}
            ],
            "gemini_candidate_outcomes":[{"output_indices":[0,1,2]}]
        });
        assert!(harvest_think_blocks(
            &mut responses,
            ChatProcessWireProtocol::Responses
        ));
        assert_eq!(responses["output_text"], "visible");
        assert_eq!(responses["output"][0]["type"], "reasoning");
        assert_eq!(responses["output"][0]["summary"][0]["text"], "why");
        assert_eq!(responses["output"][1]["type"], "message");
        assert_eq!(responses["output"][2]["type"], "function_call");
        assert_eq!(
            responses["gemini_candidate_outcomes"][0]["output_indices"],
            json!([0, 1, 2])
        );

        let mut chat = json!({"choices":[{"message":{"role":"assistant","content":"<think>why</think>visible","reasoning_content":"prior"}}]});
        assert!(harvest_think_blocks(
            &mut chat,
            ChatProcessWireProtocol::OpenAiChat
        ));
        assert_eq!(chat["choices"][0]["message"]["content"], "visible");
        assert_eq!(
            chat["choices"][0]["message"]["reasoning_content"],
            "prior\nwhy"
        );

        let mut gemini =
            json!({"candidates":[{"content":{"parts":[{"text":"<think>why</think>visible"}]}}]});
        assert!(harvest_think_blocks(
            &mut gemini,
            ChatProcessWireProtocol::Gemini
        ));
        assert_eq!(
            gemini["candidates"][0]["content"]["parts"][0]["text"],
            "visible"
        );
        assert_eq!(
            gemini["candidates"][0]["content"]["parts"][0]["thought"],
            "why"
        );
    }

    #[test]
    fn control_markers_cover_responses_and_chat_carriers() {
        let mut responses = json!({"output":[
            {"type":"message","content":[{"type":"output_text","text":"<|end_of_analysis|>\nanswer"}]},
            {"type":"output_text","text":"<|end_of_analysis|>\nsecond"}
        ]});
        assert!(
            govern_control_markers(&mut responses, ChatProcessWireProtocol::Responses).unwrap()
        );
        assert_eq!(responses["output"][0]["content"][0]["text"], "answer");
        assert_eq!(responses["output"][1]["text"], "second");

        let mut chat = json!({"choices":[
            {"message":{"role":"assistant","content":"<|end_of_analysis|>\nanswer"},"delta":{"content":"<|end_of_analysis|>\npart"}}
        ]});
        assert!(govern_control_markers(&mut chat, ChatProcessWireProtocol::OpenAiChat).unwrap());
        assert_eq!(chat["choices"][0]["message"]["content"], "answer");
        assert_eq!(chat["choices"][0]["delta"]["content"], "part");

        let mut literal = json!({"output":[{"type":"message","content":[{"type":"output_text","text":"`<|end_of_analysis|>`"}]}]});
        assert!(!govern_control_markers(&mut literal, ChatProcessWireProtocol::Responses).unwrap());
        assert_eq!(
            literal["output"][0]["content"][0]["text"],
            "`<|end_of_analysis|>`"
        );

        let mut orphan = json!({"output":[{"type":"message","content":[{"type":"output_text","text":"</｜｜DSML｜>end"}]}]});
        assert!(matches!(
            govern_control_markers(&mut orphan, ChatProcessWireProtocol::Responses),
            Ok(_)
        ));
    }

    #[test]
    fn tool_thinking_redaction_and_stream_mapping() {
        let mut payload = json!({"status":"completed","output":[
            {"type":"function_call","call_id":"c1","name":"lookup","arguments":"{\"query\":\"x\",\"reason\":\"why\",\"model_id\":\"m\"}"},
            {"type":"message","content":[{"type":"output_text","text":"ok"}]}
        ]});
        strip_tool_thinking_fields(&mut payload, true);
        assert_eq!(payload["output"][0]["arguments"], r#"{"query":"x"}"#);

        let mut chunk = json!({"object":"chat.completion.chunk","choices":[{"delta":{"tool_calls":[
            {"index":0,"function":{"arguments":"{\"query\":\"x\",\"reason\":\"why\"}"}}
        ]}}]});
        let mut buffers = Vec::new();
        map_tool_thinking_stream_event(&mut chunk, true, Some(&mut buffers));
        assert_eq!(
            chunk["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            r#"{"query":"x"}"#
        );

        let mut anthropic = json!({
            "type":"content_block_delta","index":0,
            "delta":{"type":"input_json_delta","partial_json":"{\"query\":\"x\",\"reason\":\"why\"}"}
        });
        let mut buffers = Vec::new();
        map_anthropic_tool_thinking_stream_event(&mut anthropic, &mut buffers);
        assert_eq!(anthropic["delta"]["partial_json"], r#"{"query":"x"}"#);

        let mut stream_done = json!({
            "type":"response.function_call_arguments.done","output_index":0,
            "arguments":"{\"query\":\"x\",\"reason\":\"why\",\"goal_alignment_confidence\":90}"
        });
        map_tool_thinking_stream_event(&mut stream_done, true, None);
        assert_eq!(stream_done["arguments"], r#"{"query":"x"}"#);
    }

    #[test]
    fn apply_patch_freeform_and_explicit_summary_facts() {
        let mut payload = json!({"output":[
            {"type":"function_call","call_id":"c1","name":"apply_patch","arguments":"{\"patch\":\"*** Begin Patch\"}"}
        ]});
        assert!(project_apply_patch_freeform_calls(&mut payload));
        assert_eq!(payload["output"][0]["type"], "custom_tool_call");
        assert_eq!(payload["output"][0]["input"], "*** Begin Patch");
        assert!(payload["output"][0].get("arguments").is_none());

        assert!(has_source_explicit_nonempty_summary(&json!({"output":[
            {"type":"reasoning","summary":[{"type":"summary_text","text":"belief"}]}
        ]})));
        assert!(has_source_explicit_nonempty_summary(&json!({"choices":[
            {"message":{"reasoning":{"summary":[{"text":"belief"}]}}}
        ]})));
        assert!(!has_source_explicit_nonempty_summary(&json!({"choices":[
            {"message":{"reasoning_content":"not a summary"}}
        ]})));
        assert!(!has_source_explicit_nonempty_summary(&json!({"output":[
            {"type":"reasoning","summary":[{"text":"  "}]}
        ]})));
    }

    #[test]
    fn branch_plan_projects_tool_calls_only_on_tool_call_branch() {
        assert!(plan_resp03_branch(Resp03FinishReasonBranch::ToolCall).project_tool_calls);
        assert!(!plan_resp03_branch(Resp03FinishReasonBranch::Stop).project_tool_calls);
        assert!(!plan_resp03_branch(Resp03FinishReasonBranch::Other).project_tool_calls);
    }
}
