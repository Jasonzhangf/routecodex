pub(crate) use super::common::V3ChatProcessRefillDisposition;
use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use crate::tool_markup::{
    scan_tool_markup, ParsedToolCall, ToolMarkupDeclarations, ToolMarkupIdentity, ToolMarkupKind,
    ToolMarkupParamKind, ToolMarkupSegment,
};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

#[path = "operators/chat_process_resp/resp_chat_process_tool_markup.rs"]
mod tool_markup;
pub(crate) use tool_markup::harvest_chat_text;

#[path = "operators/chat_process_resp/resp_chat_process_03_refill.rs"]
mod refill;
pub(crate) use refill::*;

const V3_PROVIDER_MODEL_IDENTITY_INSTRUCTION_MARKERS: [&str; 2] =
    ["your model name is", "if the user asks what model you are"];

fn is_v3_provider_model_identity_instruction(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    routecodex_v3_config::table_fsm::matching(
        &V3_PROVIDER_MODEL_IDENTITY_INSTRUCTION_MARKERS,
        |marker| text.contains(*marker),
    )
    .count()
        == V3_PROVIDER_MODEL_IDENTITY_INSTRUCTION_MARKERS.len()
}

pub(crate) fn scrub_v3_provider_model_identity_instruction(
    instructions: &mut Option<Value>,
) -> bool {
    if instructions
        .as_ref()
        .is_some_and(is_v3_provider_model_identity_instruction)
    {
        *instructions = None;
        true
    } else {
        false
    }
}

fn scrub_v3_provider_model_identity_instruction_from_object(
    object: &mut serde_json::Map<String, Value>,
) -> bool {
    let Some(instructions) = object.remove("instructions") else {
        return false;
    };
    let mut instructions = Some(instructions);
    let changed = scrub_v3_provider_model_identity_instruction(&mut instructions);
    if let Some(instructions) = instructions {
        object.insert("instructions".to_owned(), instructions);
    }
    changed
}

pub(crate) fn scrub_v3_provider_model_identity_instructions(payload: &mut Value) -> bool {
    let Some(object) = payload.as_object_mut() else {
        return false;
    };
    let mut changed = scrub_v3_provider_model_identity_instruction_from_object(object);
    if let Some(response) = object.get_mut("response").and_then(Value::as_object_mut) {
        changed |= scrub_v3_provider_model_identity_instruction_from_object(response);
    }
    changed
}

pub(crate) fn scrub_v3_provider_model_identity_instructions_from_typed_sse(
    semantic: &mut V3ResponsesSseSemanticObject,
) -> Result<(), V3ResponsesSseTreeError> {
    if let Some(response) = semantic.response.as_mut() {
        scrub_v3_provider_model_identity_instruction(&mut response.instructions);
    }
    Ok(())
}

pub(crate) struct GovernChatResponseGraphOperator<F>(pub(crate) F);

impl<F> GovernChatResponseGraphOperator<F> {
    pub(crate) const fn new(step: F) -> Self {
        Self(step)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct V3ToolThinkingFields {
    reason: String,
    goal_alignment_confidence: Option<u8>,
}

/// Parse a governed object once. Ambiguous keys leave the original text opaque.
pub(crate) fn parse_v3_resp03_unambiguous_object(raw: &str) -> Option<Value> {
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

fn parse_v3_tool_thinking_fields_from_object_at_resp03(
    object: &serde_json::Map<String, Value>,
) -> Result<V3ToolThinkingFields, &'static str> {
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
    Ok(V3ToolThinkingFields {
        reason,
        goal_alignment_confidence: confidence,
    })
}

fn v3_is_gemini_tool_call_object_at_resp03(object: &serde_json::Map<String, Value>) -> bool {
    object.contains_key("functionCall")
        || object.contains_key("functionResponse")
        || object.get("type").and_then(Value::as_str) == Some("functionCall")
}

fn v3_tool_thinking_object_reason_at_resp03(
    object: &serde_json::Map<String, Value>,
) -> Option<V3ToolThinkingFields> {
    if v3_is_gemini_tool_call_object_at_resp03(object) {
        return None;
    }
    let fields = parse_v3_tool_thinking_fields_from_object_at_resp03(object).ok()?;
    Some(fields)
}

fn v3_tool_thinking_fields_from_parameter_value_at_resp03(
    value: &Value,
) -> Option<V3ToolThinkingFields> {
    match value {
        Value::Object(object) => v3_tool_thinking_object_reason_at_resp03(object),
        Value::String(text) => parse_v3_resp03_unambiguous_object(text)
            .as_ref()
            .and_then(v3_tool_thinking_fields_from_parameter_value_at_resp03),
        _ => None,
    }
}

/// Custom/free-form tools carry their native input as a string.  The only
/// governed wrapper accepted at Resp03 is an explicit JSON object inside that
/// string: `{"input":"<native>","reason":"...",...}`.  A malformed or
/// incomplete wrapper is deliberately not recovered.
fn v3_custom_tool_thinking_wrapper_at_resp03(
    object: &serde_json::Map<String, Value>,
) -> Option<(V3ToolThinkingFields, String)> {
    if let Ok(fields) = parse_v3_tool_thinking_fields_from_object_at_resp03(object) {
        let native_input = object.get("input")?.as_str()?.to_string();
        return Some((fields, native_input));
    }
    let raw_input = object.get("input")?.as_str()?.trim();
    let wrapper = if raw_input.starts_with('"') {
        let mut de = serde_json::Deserializer::from_str(raw_input);
        let encoded_wrapper = String::deserialize(&mut de).ok()?;
        de.end().ok()?;
        parse_v3_resp03_unambiguous_object(&encoded_wrapper)?
    } else {
        parse_v3_resp03_unambiguous_object(raw_input)?
    };
    let wrapper = wrapper.as_object()?;
    let fields = parse_v3_tool_thinking_fields_from_object_at_resp03(wrapper).ok()?;
    let native_input = recognized_v3_custom_tool_wrapper_input_at_resp03(wrapper)?.to_string();
    Some((fields, native_input))
}

// @table:decisions object=ToolThinkingResponseFields module=resp-chat-process
const TOOL_THINKING_RESPONSE_FIELDS: &[(&str, bool)] = &[
    ("reason", true),
    ("goal_alignment_confidence", true),
    ("model_id", true),
];

pub(super) fn tool_thinking_response_fields(
    wrapper: &Map<String, Value>,
) -> impl Iterator<Item = (String, Value)> + '_ {
    routecodex_v3_config::table_fsm::matching_map(
        TOOL_THINKING_RESPONSE_FIELDS,
        |&(key, enabled)| {
            enabled.then(|| {
                wrapper
                    .get(key)
                    .map(|value| (key.to_owned(), value.clone()))
            })?
        },
    )
}

/// The complete registered custom wrapper boundary. Unknown business fields
/// make the whole value opaque; they never authorize an inner-input inverse.
/// Auxiliary-field semantics remain owned by the Tool-Thinking parser.
pub(super) fn recognized_v3_custom_tool_wrapper_input_at_resp03(
    wrapper: &Map<String, Value>,
) -> Option<&str> {
    if wrapper.keys().any(|key| {
        key != "input"
            && routecodex_v3_config::table_fsm::select(
                TOOL_THINKING_RESPONSE_FIELDS,
                |&(field, enabled)| enabled && field == key,
            )
            .is_none()
    }) {
        return None;
    }
    wrapper.get("input")?.as_str()
}

fn strip_v3_tool_thinking_fields_from_object_at_resp03(
    object: &mut serde_json::Map<String, Value>,
) {
    if v3_is_gemini_tool_call_object_at_resp03(object) {
        return;
    }
    if v3_is_tool_call_object_at_resp03(object) {
        if object.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
            if let Some((_fields, native_input)) = v3_custom_tool_thinking_wrapper_at_resp03(object)
            {
                object.insert("input".to_string(), Value::String(native_input));
                for &(field, _) in TOOL_THINKING_RESPONSE_FIELDS {
                    object.remove(field);
                }
            }
            return;
        }
        // `model_id` is a legacy auxiliary compatibility field. Req04 never
        // injects it; Resp03 owns its removal even when it sits on the call
        // envelope instead of the parameter object.
        object.remove("model_id");
        if object.get("type").and_then(Value::as_str) == Some("tool_use") {
            if let Some(value) = object.get_mut("input") {
                strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value);
            }
        } else if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            if let Some(value) = function.get_mut("arguments") {
                strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value);
            }
        } else if let Some(value) = object.get_mut("arguments") {
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value);
        }
    }
}

fn strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if v3_tool_thinking_object_reason_at_resp03(object).is_some() {
                object.remove("reason");
                object.remove("goal_alignment_confidence");
            }
            // `model_id` is a legacy auxiliary field. Req04 never injects it;
            // Resp03 owns its compatibility removal even when the rest of the
            // auxiliary object is missing or invalid.
            object.remove("model_id");
        }
        Value::String(text) => {
            let Some(mut parsed) = parse_v3_resp03_unambiguous_object(text) else {
                return;
            };
            let Some(parsed_object) = parsed.as_object() else {
                return;
            };
            let has_valid_tool_thinking =
                v3_tool_thinking_object_reason_at_resp03(parsed_object).is_some();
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

// @table:decisions object=Resp03ToolThinkingPayloadKeys module=runtime-resp03-governed
const RESP03_TOOL_THINKING_PAYLOAD_KEYS: &[(&str, bool)] = &[
    ("arguments", true),
    ("input", true),
    ("parameters", true),
    ("args", true),
    ("function", true),
];
// @table:decisions object=Resp03ToolCallItemTypes module=runtime-resp03-governed
const RESP03_TOOL_CALL_ITEM_TYPES: &[(&str, bool)] = &[
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_call", true),
];
// @table:decisions object=Resp03ToolCallObjectTypes module=runtime-resp03-governed
const RESP03_TOOL_CALL_OBJECT_TYPES: &[(&str, bool)] = &[
    ("tool_use", true),
    ("tool_call", true),
    ("function_call", true),
    ("custom_tool_call", true),
];

fn strip_v3_tool_thinking_fields_from_json_at_resp03(value: &mut Value) {
    match value {
        Value::Object(object) => {
            let is_gemini = v3_is_gemini_tool_call_object_at_resp03(object);
            strip_v3_tool_thinking_fields_from_object_at_resp03(object);
            if is_gemini {
                return;
            }
            if let Some(function) = object.get_mut("function") {
                strip_v3_tool_thinking_fields_from_json_at_resp03(function);
            }
            for (key, child) in object.iter_mut() {
                if routecodex_v3_config::table_fsm::contains_key(
                    RESP03_TOOL_THINKING_PAYLOAD_KEYS,
                    key.as_str(),
                ) {
                    continue;
                }
                strip_v3_tool_thinking_fields_from_json_at_resp03(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                strip_v3_tool_thinking_fields_from_json_at_resp03(child);
            }
        }
        Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRespChatProcess03Governed {
    pub(crate) previous: V3HubRespInbound02Normalized,
    pub(crate) terminality: V3HubResponseTerminality,
    pub(crate) tool_calls: Vec<V3HubResponseToolCall>,
}

#[cfg(test)]
pub fn build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespChatProcess03Governed {
    let protocol = input.semantic_protocol().protocol_name();
    if crate::protocol_tables::stage_tables::stage_tables().is_ok_and(|tables| {
        tables.has_rules(
            crate::protocol_tables::stage_tables::V3Stage::ResponseProcess,
            protocol,
        )
    }) {
        let payload = std::sync::Arc::make_mut(input.provider_payload_mut());
        crate::protocol_tables::stage_tables::run_process_stage_static(
            crate::protocol_tables::stage_tables::V3Stage::ResponseProcess,
            protocol,
            payload,
        )
        .expect("response process stage table must execute on canonical response");
    }
    V3HubRespChatProcess03Governed {
        previous: input,
        terminality: V3HubResponseTerminality::Terminal,
        tool_calls: Vec::new(),
    }
}

/// Use the original wire protocol even after normalization to canonical Responses.
fn strip_v3_resp03_encrypted_reasoning_content(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    let source_provider_protocol = input.provider_raw().source_provider_protocol;
    if !resp03_payload_contains(input.provider_payload(), &|key, value| {
        key == "encrypted_content" || value.as_str() == Some("encrypted_content")
    }) {
        return input;
    }
    let payload = std::sync::Arc::make_mut(&mut input.previous.previous.payload.0);
    source_provider_protocol.project_response_cipher(payload);
    input
}

impl V3HubRespChatProcess03Governed {
    pub(crate) fn provider_payload(&self) -> &Value {
        self.previous.provider_payload().as_ref()
    }

    pub fn finalized_payload(&self) -> &Value {
        self.provider_payload()
    }

    pub fn terminality(&self) -> V3HubResponseTerminality {
        self.terminality
    }

    pub fn tool_call_count(&self) -> usize {
        self.tool_calls.len()
    }

    pub fn tool_call_kinds(&self) -> Vec<V3HubRelayToolKind> {
        self.tool_calls
            .iter()
            .map(|tool_call| tool_call.kind)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRespChatProcess03Outcome {
    data: V3HubRespChatProcess03Governed,
}

impl V3HubRespChatProcess03Outcome {
    pub fn into_governed(self) -> V3HubRespChatProcess03Governed {
        self.data
    }
}

impl Deref for V3HubRespChatProcess03Outcome {
    type Target = V3HubRespChatProcess03Governed;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

/// Source-explicit non-empty summary fact for refill gating.
///
/// Provenance contract: only a provider-mapped explicit summary field counts.
/// The fact is recognized in the two provider-native shapes that the runtime
/// reads before governance:
/// - Responses canonical: `output[]` items of type `reasoning` whose `summary[]`
///   entries carry a non-empty `text`.
/// - OpenAI Chat native: `choices[].message.reasoning.summary[]` entries with a
///   non-empty `text`.
///
/// RCC-synthesized reasoning content, ordinary assistant body text
/// (`output_text`, `content[].text`, `reasoning_content`, provider `thinking`),
/// native full-reasoning `reasoning.content`, and request-side summary policy
/// never count.
pub(crate) fn has_v3_source_explicit_nonempty_summary(payload: &Value) -> bool {
    has_responses_source_explicit_summary(payload)
        || has_openai_chat_source_explicit_summary(payload)
}

fn has_nonempty_summary_text(summaries: Option<&Value>) -> bool {
    summaries
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries.iter().any(|summary| {
                summary
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|text| !text.trim().is_empty())
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn has_responses_source_explicit_summary(payload: &Value) -> bool {
    payload
        .get("output")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some("reasoning")
                    && has_nonempty_summary_text(item.get("summary"))
            })
        })
        .unwrap_or(false)
}

fn has_openai_chat_source_explicit_summary(payload: &Value) -> bool {
    payload
        .get("choices")
        .and_then(Value::as_array)
        .map(|choices| {
            choices.iter().any(|choice| {
                let reasoning = choice
                    .get("message")
                    .and_then(|message| message.get("reasoning"));
                // Only the explicit `summary` field counts. Native full
                // reasoning (`reasoning.content`), `reasoning_content` and
                // `reasoning_text` are not summaries.
                has_nonempty_summary_text(reasoning.and_then(|reasoning| reasoning.get("summary")))
            })
        })
        .unwrap_or(false)
}

/// Exact-attempt tool declaration view consumed by the Relay serialized-tool
/// harvest. It is built only from the request-local namespace registry and its
/// bound wire inverse; it never reads response text, metadata or logs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3RelaySerializedToolIdentity {
    namespace: Option<String>,
    leaf: String,
    kind: ToolMarkupKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct V3HubRelaySerializedToolContext {
    declarations: ToolMarkupDeclarations,
    identities: HashMap<String, V3RelaySerializedToolIdentity>,
}

fn relay_declared_parameter_kinds(source: &Value) -> HashMap<String, ToolMarkupParamKind> {
    source
        .get("parameters")
        .or_else(|| source.pointer("/function/parameters"))
        .and_then(|parameters| parameters.get("properties"))
        .and_then(Value::as_object)
        .map(|properties| {
            properties
                .iter()
                .filter_map(|(name, schema)| {
                    schema
                        .get("type")
                        .and_then(Value::as_str)
                        .map(|kind| (name.clone(), ToolMarkupParamKind::declared(kind)))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl V3HubRelaySerializedToolContext {
    /// Build the parser declaration view and exact wire-name identity from the
    /// request-local registry. Duplicate keys are dropped rather than guessed.
    pub(crate) fn from_registry(
        registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    ) -> Self {
        let inverse = registry.restore_identities();
        let mut context = Self::default();
        let mut ambiguous: HashSet<String> = HashSet::new();
        for identity in registry.identities() {
            let namespace = identity
                .is_namespaced()
                .then(|| identity.client_namespace());
            let resolved = V3RelaySerializedToolIdentity {
                namespace: namespace.clone(),
                leaf: identity.leaf_name.clone(),
                kind: match identity.kind {
                    provider_compat_core::namespace_tools::ToolKind::Function => {
                        ToolMarkupKind::Function
                    }
                    provider_compat_core::namespace_tools::ToolKind::Custom => {
                        ToolMarkupKind::Custom
                    }
                },
            };
            let declaration = ToolMarkupIdentity {
                kind: resolved.kind,
                parameter_kinds: relay_declared_parameter_kinds(&identity.source),
            };
            let keys = std::iter::once(identity.actual_wire_name.clone())
                .chain(std::iter::once(identity.leaf_name.clone()))
                .chain(
                    inverse
                        .iter()
                        .filter(|(_, (ns, leaf))| {
                            leaf == &identity.leaf_name
                                && Some(ns.as_str()) == namespace.as_deref().or(Some(""))
                        })
                        .map(|(wire, _)| wire.clone()),
                );
            for key in keys {
                if context
                    .identities
                    .get(&key)
                    .is_some_and(|old| old != &resolved)
                {
                    ambiguous.insert(key.clone());
                }
                context.identities.insert(key.clone(), resolved.clone());
                context.declarations.insert(key, declaration.clone());
            }
        }
        for name in ambiguous {
            context.identities.remove(&name);
            context.declarations.remove(&name);
        }
        context
    }

    fn identity(&self, wire_name: &str) -> Option<&V3RelaySerializedToolIdentity> {
        self.identities.get(wire_name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRelayResponseHookProfile {
    tool_thinking: bool,
    tool_thinking_original_custom_tool_names: BTreeSet<String>,
    serialized_tool_context: V3HubRelaySerializedToolContext,
    complete_provider_attempt: bool,
}

impl V3HubRelayResponseHookProfile {
    pub fn empty() -> Self {
        Self {
            tool_thinking: false,
            tool_thinking_original_custom_tool_names: BTreeSet::new(),
            serialized_tool_context: V3HubRelaySerializedToolContext::default(),
            complete_provider_attempt: false,
        }
    }

    pub(crate) fn with_serialized_tool_context(
        mut self,
        context: V3HubRelaySerializedToolContext,
    ) -> Self {
        self.serialized_tool_context = context;
        self
    }

    fn serialized_tool_context(&self) -> &V3HubRelaySerializedToolContext {
        &self.serialized_tool_context
    }

    pub(crate) fn with_complete_provider_attempt(mut self, complete: bool) -> Self {
        self.complete_provider_attempt = complete;
        self
    }

    pub fn with_tool_thinking_enabled(mut self, enabled: bool) -> Self {
        self.tool_thinking = enabled;
        self
    }

    pub fn tool_thinking_enabled(&self) -> bool {
        self.tool_thinking
    }

    pub(crate) fn with_tool_thinking_turn_context(
        mut self,
        context: &super::tool_thinking_hooks::V3ToolThinkingTurnContext,
    ) -> Self {
        self.tool_thinking_original_custom_tool_names = context
            .original_custom_tool_names()
            .cloned()
            .unwrap_or_default();
        self
    }

    pub(crate) fn tool_thinking_original_custom_tool_names(&self) -> &BTreeSet<String> {
        &self.tool_thinking_original_custom_tool_names
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3HubRelayResponseError {
    #[error("refill structural tool-call rule error: {reason}")]
    RefillRuleDecision { reason: &'static str },
    #[error("Relay response hook received a non-Relay response")]
    ExecutionModeNotRelay,
    #[error("provider response must be an object")]
    ProviderResponseNotObject,
    #[error("provider response output must be an array")]
    ProviderResponseOutputNotArray,
    #[error("malformed tool call at output index {index}: {reason}")]
    MalformedToolCall { index: usize, reason: &'static str },
    #[error("provider response status is required")]
    MissingStatus,
    #[error("unsupported provider response status: {status}")]
    UnsupportedStatus { status: String },
    #[error("{protocol} provider response is malformed at Resp03: {reason}")]
    ProviderProtocolResponseMalformed {
        protocol: &'static str,
        reason: &'static str,
    },
    #[error("provider response compat failed: {reason}")]
    ProviderCompatFailed { reason: String },
    #[error("client SSE framing failed: {reason}")]
    ClientFrameFailed { reason: String },
    #[error("client SSE framing failed: {error}")]
    ClientFrameStoreFailed {
        error: crate::nodes::V3AttemptStoreError,
    },
    #[error("provider response contained no deliverable business content after Relay governance")]
    GovernedAttemptEmpty,
    #[error("provider response contains a recognized incomplete tool invocation")]
    UnharvestableToolMarkup,
}

#[derive(Debug, Clone, Copy)]
pub struct V3HubRelayResponseHookRegistry {
    typed_sse_catalog: V3RelaySseHookCatalog,
}

impl V3HubRelayResponseHookRegistry {
    pub fn normalize(
        &self,
        input: V3ProviderRespInbound01Raw,
    ) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError> {
        self.normalize_with_context(input, None, None)
    }

    pub(crate) fn normalize_with_context(
        &self,
        input: V3ProviderRespInbound01Raw,
        chat_request: Option<&Value>,
        request_id: Option<&str>,
    ) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError> {
        normalize_v3_hub_relay_response(input, chat_request, request_id)
    }

    pub fn govern(
        &self,
        input: V3HubRespInbound02Normalized,
        profile: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        govern_v3_hub_relay_response(input, profile)
    }

    pub(crate) fn typed_sse_catalog(&self) -> V3RelaySseHookCatalog {
        self.typed_sse_catalog
    }

    pub(crate) fn govern_complete_chat_sse(
        &self,
        builder: &mut crate::execution_control::V3CommittedClientSseBuilder,
        namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    ) -> Result<(), super::V3RelayCompleteResponseError> {
        let source_terminal = builder.last_marked_terminal_frame_index();
        let context = V3HubRelaySerializedToolContext::from_registry(namespace_registry);
        builder.rewrite_complete_attempt(|frames| {
            super::resp_chat_process_complete_chat_sse::govern_complete_chat_sse_with_context(
                frames,
                source_terminal,
                &context,
            )
        })
    }
}

pub fn compile_v3_hub_relay_response_hooks() -> V3HubRelayResponseHookRegistry {
    V3HubRelayResponseHookRegistry {
        typed_sse_catalog: V3RelaySseHookCatalog::new(),
    }
}

fn normalize_v3_hub_relay_response(
    input: V3ProviderRespInbound01Raw,
    chat_request: Option<&Value>,
    request_id: Option<&str>,
) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError> {
    if input.execution != V3HubExecutionMode::Relay {
        return Err(V3HubRelayResponseError::ExecutionModeNotRelay);
    }
    if !input.payload.0.is_object() {
        return Err(V3HubRelayResponseError::ProviderResponseNotObject);
    }
    let compat =
        build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(input).map_err(|error| {
            V3HubRelayResponseError::ProviderCompatFailed {
                reason: error.to_string(),
            }
        })?;
    build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
        compat,
        chat_request,
        request_id,
    )
    .map_err(|error| V3HubRelayResponseError::ProviderCompatFailed { reason: error })
}

#[allow(dead_code)]
struct Resp03GovernanceDecisionRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    escalation: &'static str,
    branch: V3Resp03FinishReasonBranch,
    project_tool_calls: bool,
}

// @table:decisions object=Resp03Outcome module=chat-process-resp
const V3_RESP03_GOVERNANCE_DECISION_TABLE: &[Resp03GovernanceDecisionRule] = &[
    Resp03GovernanceDecisionRule {
        state: "MarkersStripped",
        fact: "ToolCallBranch",
        op: "ProjectApplyPatchAndRestoreCustomCalls",
        escalation: "recompute_governance",
        branch: V3Resp03FinishReasonBranch::ToolCall,
        project_tool_calls: true,
    },
    Resp03GovernanceDecisionRule {
        state: "MarkersStripped",
        fact: "StopBranch",
        op: "KeepGovernanceAndVerifyVisibleContent",
        escalation: "reject_empty_if_complete",
        branch: V3Resp03FinishReasonBranch::Stop,
        project_tool_calls: false,
    },
    Resp03GovernanceDecisionRule {
        state: "MarkersStripped",
        fact: "OtherBranch",
        op: "KeepGovernanceAndVerifyVisibleContent",
        escalation: "reject_empty_if_complete",
        branch: V3Resp03FinishReasonBranch::Other,
        project_tool_calls: false,
    },
];

fn govern_v3_hub_relay_response(
    input: V3HubRespInbound02Normalized,
    profile: &V3HubRelayResponseHookProfile,
) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
    let input = strip_v3_resp03_encrypted_reasoning_content(input);
    let mut input = harvest_v3_think_blocks_at_resp03(input);
    let is_responses_protocol = input.semantic_protocol() == V3HubProviderWireProtocol::Responses;
    let identity_instructions = input
        .provider_payload()
        .get("instructions")
        .is_some_and(is_v3_provider_model_identity_instruction)
        || input
            .provider_payload()
            .pointer("/response/instructions")
            .is_some_and(is_v3_provider_model_identity_instruction);
    if is_responses_protocol && identity_instructions {
        scrub_v3_provider_model_identity_instructions(Arc::make_mut(input.provider_payload_mut()));
    }
    // ToolThinking response redaction only removes the registered auxiliary
    // fields. No observation or synthetic visible mirror is produced here.
    if profile.tool_thinking_enabled() {
        strip_v3_tool_thinking_fields_at_resp03(Arc::make_mut(input.provider_payload_mut()), true);
    }
    if profile.serialized_tool_context().identities.is_empty()
        && (profile.complete_provider_attempt
            || input.normalized_kind() == super::V3HubResponseNormalizedKind::Json)
    {
        govern_v3_relay_control_markers_at_resp03(&mut input)?;
    } else if !profile.serialized_tool_context().identities.is_empty() {
        tool_markup::govern(&mut input, profile.serialized_tool_context())?;
    }
    if profile.complete_provider_attempt && resp03_has_markup(input.provider_payload()) {
        tool_markup::govern_thinking(&mut input);
    }
    let mut governance = build_v3_resp03_protocol_governance(&input)?;
    let branch = inspect_v3_resp03_finish_reason(&input, &governance);
    let rule =
        routecodex_v3_config::table_fsm::select(V3_RESP03_GOVERNANCE_DECISION_TABLE, |row| {
            row.branch == branch
        })
        .expect("all V3Resp03FinishReasonBranch variants covered");
    if rule.project_tool_calls {
        input = project_v3_apply_patch_freeform_calls_at_resp03(input);
        restore_v3_tool_thinking_custom_calls_at_resp03(
            &mut input,
            profile.tool_thinking_original_custom_tool_names(),
        );
        governance = build_v3_resp03_protocol_governance(&input)?;
    }
    // Only the complete post-governance result authorizes client delivery.
    if profile.complete_provider_attempt {
        // `semantic_protocol` is the shape of the canonical payload, which a
        // native Anthropic attempt reaches after projection. The projection
        // consumes the native `stop_reason`, so the source protocol's terminal
        // witness must stay visible here: a provider-declared output-cap
        // truncation is deliverable even when it emitted no tokens.
        let has_business_content =
            super::v3_provider_attempt_has_deliverable_business_content_for_source(
                input.provider_raw().source_provider_protocol,
                input.semantic_protocol(),
                input.provider_payload(),
            ) || input.has_native_anthropic_search_result();
        if !has_business_content {
            return Err(V3HubRelayResponseError::GovernedAttemptEmpty);
        }
    }
    let terminality = if governance.tool_calls.is_empty() {
        governance.status_terminality
    } else {
        V3HubResponseTerminality::NonTerminal
    };
    Ok(V3HubRespChatProcess03Outcome {
        data: V3HubRespChatProcess03Governed {
            previous: input,
            terminality,
            tool_calls: governance.tool_calls,
        },
    })
}

fn restore_v3_tool_thinking_custom_calls_at_resp03(
    input: &mut V3HubRespInbound02Normalized,
    original_custom_tool_names: &BTreeSet<String>,
) {
    if original_custom_tool_names.is_empty() {
        return;
    }
    let payload = Arc::make_mut(input.provider_payload_mut());
    restore_v3_tool_thinking_custom_calls_in_payload_at_resp03(payload, original_custom_tool_names);
}

pub(crate) fn restore_v3_tool_thinking_custom_calls_in_payload_at_resp03(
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
            let Some((native_input, fields)) = parse_v3_custom_tool_wrapper_for_resp03(arguments)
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
                let Some((native_input, _fields)) =
                    parse_v3_custom_tool_wrapper_for_resp03(arguments)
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

fn parse_v3_custom_tool_wrapper_for_resp03(
    arguments: &str,
) -> Option<(String, Vec<(String, Value)>)> {
    let Value::Object(wrapper) = parse_v3_resp03_unambiguous_object(arguments)? else {
        return None;
    };
    let native_input = recognized_v3_custom_tool_wrapper_input_at_resp03(&wrapper)?.to_owned();
    wrapper.get("reason")?.as_str()?;
    let fields = tool_thinking_response_fields(&wrapper).collect();
    Some((native_input, fields))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3Resp03FinishReasonBranch {
    ToolCall,
    Stop,
    Other,
}

struct V3Resp03ProtocolGovernance {
    status_terminality: V3HubResponseTerminality,
    tool_calls: Vec<V3HubResponseToolCall>,
}

// @table:decisions object=V3Resp03FinishReasonPaths module=runtime-hub
const V3_RESP03_FINISH_REASON_PATHS: &[&[&str]] = &[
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

// @table:decisions object=V3Resp03ReasonAliases module=runtime-hub
const V3_RESP03_REASON_ALIASES: &[(&str, V3Resp03FinishReasonBranch)] = &[
    ("tool_calls", V3Resp03FinishReasonBranch::ToolCall),
    ("tool_call", V3Resp03FinishReasonBranch::ToolCall),
    ("stop", V3Resp03FinishReasonBranch::Stop),
    ("end_turn", V3Resp03FinishReasonBranch::Stop),
    ("complete", V3Resp03FinishReasonBranch::Stop),
    ("completed", V3Resp03FinishReasonBranch::Stop),
    ("STOP", V3Resp03FinishReasonBranch::Stop),
];

// @table:decisions object=V3ResponsesStatusTerminalityTable module=runtime-hub
const V3_RESPONSES_STATUS_TERMINALITY_TABLE: &[(&str, V3HubResponseTerminality)] = &[
    ("completed", V3HubResponseTerminality::Terminal),
    ("incomplete", V3HubResponseTerminality::Terminal),
    ("requires_action", V3HubResponseTerminality::NonTerminal),
    ("in_progress", V3HubResponseTerminality::NonTerminal),
    ("queued", V3HubResponseTerminality::NonTerminal),
];

type Resp03FinishReasonRuleRow = (
    &'static str,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3Resp03FinishReasonBranch,
);

struct Resp03FinishReasonFacts {
    tool_calls: bool,
    tool_reason: bool,
    terminal: bool,
    stop_reason: bool,
    reasons_empty: bool,
    completed: bool,
}

fn resp03_finish_reason_rule_matches(
    row: &Resp03FinishReasonRuleRow,
    facts: &Resp03FinishReasonFacts,
) -> bool {
    let (_, tool_calls, tool_reason, terminal, stop_reason, reasons_empty, completed, _) = *row;
    let flag_matches = |expected: Option<bool>, actual: bool| expected.is_none_or(|v| v == actual);
    flag_matches(tool_calls, facts.tool_calls)
        && flag_matches(tool_reason, facts.tool_reason)
        && flag_matches(terminal, facts.terminal)
        && flag_matches(stop_reason, facts.stop_reason)
        && flag_matches(reasons_empty, facts.reasons_empty)
        && flag_matches(completed, facts.completed)
}

fn inspect_v3_resp03_finish_reason(
    input: &V3HubRespInbound02Normalized,
    governance: &V3Resp03ProtocolGovernance,
) -> V3Resp03FinishReasonBranch {
    use routecodex_v3_config::table_fsm::{find_rule, ordered};
    use V3Resp03FinishReasonBranch::{Other, Stop, ToolCall};
    // @table:decisions object=Resp03FinishReason module=chat-process-resp
    #[rustfmt::skip]
    const RULES: &[Resp03FinishReasonRuleRow] = &[
        ("structured_tool", Some(true), None, None, None, None, None, ToolCall),
        ("tool_reason", None, Some(true), None, None, None, None, ToolCall),
        ("terminal_stop", None, None, Some(true), Some(true), None, None, Stop),
        ("completed_without_reason", None, None, Some(true), None, Some(true), Some(true), Stop),
        ("other", None, None, None, None, None, None, Other),
    ];
    let payload = input.provider_payload().as_ref();
    // Keep unknown reasons present. Only a genuinely absent reason permits status inference.
    let reasons: Vec<Option<V3Resp03FinishReasonBranch>> =
        response_v3_resp03_finish_reasons(payload)
            .iter()
            .map(|reason| {
                find_rule(V3_RESP03_REASON_ALIASES, |&(alias, _)| alias == reason)
                    .expect("response finish reason aliases must be unique")
                    .map(|row| row.1)
            })
            .collect();
    let facts = Resp03FinishReasonFacts {
        tool_calls: !governance.tool_calls.is_empty(),
        tool_reason: reasons.contains(&Some(ToolCall)),
        terminal: governance.status_terminality == V3HubResponseTerminality::Terminal,
        stop_reason: reasons.contains(&Some(Stop)),
        reasons_empty: reasons.is_empty(),
        completed: payload.get("status").and_then(Value::as_str) == Some("completed"),
    };
    ordered(RULES, |row| resp03_finish_reason_rule_matches(row, &facts))
        .expect("response finish reason requires a terminal row")
        .7
}

fn response_v3_resp03_finish_reasons(payload: &Value) -> Vec<String> {
    routecodex_v3_config::table_fsm::matching_map(V3_RESP03_FINISH_REASON_PATHS, |path| {
        v3_resp03_string_path(payload, path)
    })
    .collect()
}

fn v3_resp03_string_path(value: &Value, path: &[&str]) -> Option<String> {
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
enum Resp03GovernanceKind {
    Responses,
    OpenAiChat,
    Gemini,
    Anthropic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resp03ThinkHarvestKind {
    Responses,
    OpenAiChat,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resp03ControlStripKind {
    Responses,
    OpenAiChat,
}

struct Resp03ProtocolHandler {
    protocol: V3HubProviderWireProtocol,
    governance: Resp03GovernanceKind,
    think_harvest: Option<Resp03ThinkHarvestKind>,
    control_strip: Option<Resp03ControlStripKind>,
}

fn resp03_responses_governance(
    input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    build_v3_responses_resp03_protocol_governance(input.provider_payload().as_ref())
}

fn resp03_openai_chat_governance(
    input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    build_v3_openai_chat_resp03_protocol_governance(input.provider_payload().as_ref())
}

fn resp03_gemini_governance(
    input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    build_v3_gemini_resp03_protocol_governance(
        input.provider_payload().as_ref(),
        input.provider_raw().transport_intent,
    )
}

fn resp03_anthropic_governance(
    _input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    Err(V3HubRelayResponseError::ProviderProtocolResponseMalformed {
        protocol: "anthropic",
        reason: "Anthropic provider wire is not a Relay Chat Process response protocol",
    })
}

// @table:protocols object=Resp03ProtocolHandler module=chat-process-resp
const RESP03_PROTOCOL_HANDLERS: &[Resp03ProtocolHandler] = &[
    Resp03ProtocolHandler {
        protocol: V3HubProviderWireProtocol::Responses,
        governance: Resp03GovernanceKind::Responses,
        think_harvest: Some(Resp03ThinkHarvestKind::Responses),
        control_strip: Some(Resp03ControlStripKind::Responses),
    },
    Resp03ProtocolHandler {
        protocol: V3HubProviderWireProtocol::OpenAiChat,
        governance: Resp03GovernanceKind::OpenAiChat,
        think_harvest: Some(Resp03ThinkHarvestKind::OpenAiChat),
        control_strip: Some(Resp03ControlStripKind::OpenAiChat),
    },
    Resp03ProtocolHandler {
        protocol: V3HubProviderWireProtocol::Gemini,
        governance: Resp03GovernanceKind::Gemini,
        think_harvest: Some(Resp03ThinkHarvestKind::Gemini),
        control_strip: None,
    },
    Resp03ProtocolHandler {
        protocol: V3HubProviderWireProtocol::Anthropic,
        governance: Resp03GovernanceKind::Anthropic,
        think_harvest: None,
        control_strip: None,
    },
];

fn resp03_protocol_handler(protocol: V3HubProviderWireProtocol) -> &'static Resp03ProtocolHandler {
    routecodex_v3_config::table_fsm::select(RESP03_PROTOCOL_HANDLERS, |handler| {
        handler.protocol == protocol
    })
    .expect("resp03 protocol handler table must cover every provider wire protocol")
}

fn resp03_run_governance(
    kind: Resp03GovernanceKind,
    input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    match kind {
        Resp03GovernanceKind::Responses => resp03_responses_governance(input),
        Resp03GovernanceKind::OpenAiChat => resp03_openai_chat_governance(input),
        Resp03GovernanceKind::Gemini => resp03_gemini_governance(input),
        Resp03GovernanceKind::Anthropic => resp03_anthropic_governance(input),
    }
}

fn resp03_run_think_harvest(kind: Resp03ThinkHarvestKind, value: &mut Value) -> bool {
    match kind {
        Resp03ThinkHarvestKind::Responses => harvest_v3_responses_think_blocks(value),
        Resp03ThinkHarvestKind::OpenAiChat => harvest_v3_openai_chat_think_blocks(value),
        Resp03ThinkHarvestKind::Gemini => harvest_v3_gemini_think_blocks(value),
    }
}

fn resp03_run_control_strip(
    kind: Resp03ControlStripKind,
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    match kind {
        Resp03ControlStripKind::Responses => {
            strip_v3_responses_control_markers(value, declarations)
        }
        Resp03ControlStripKind::OpenAiChat => {
            strip_v3_openai_chat_control_markers(value, declarations)
        }
    }
}

fn build_v3_resp03_protocol_governance(
    input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    resp03_run_governance(
        resp03_protocol_handler(input.semantic_protocol()).governance,
        input,
    )
}

fn build_v3_responses_resp03_protocol_governance(
    payload: &Value,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    let object = payload
        .as_object()
        .ok_or(V3HubRelayResponseError::ProviderResponseNotObject)?;
    let output = match object.get("output") {
        Some(Value::Array(output)) => output.as_slice(),
        Some(_) => return Err(V3HubRelayResponseError::ProviderResponseOutputNotArray),
        None => &[],
    };
    let tool_calls = collect_v3_resp03_responses_tool_calls(output)?;
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .ok_or(V3HubRelayResponseError::MissingStatus)?;
    let status_terminality = routecodex_v3_config::table_fsm::find_rule(
        V3_RESPONSES_STATUS_TERMINALITY_TABLE,
        |&(key, _)| key == status,
    )
    .expect("response status declarations must be unique")
    .map(|&(_, terminality)| terminality)
    .ok_or_else(|| V3HubRelayResponseError::UnsupportedStatus {
        status: status.to_owned(),
    })?;
    Ok(V3Resp03ProtocolGovernance {
        status_terminality,
        tool_calls,
    })
}

fn collect_v3_resp03_responses_tool_calls(
    output: &[Value],
) -> Result<Vec<V3HubResponseToolCall>, V3HubRelayResponseError> {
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
            .ok_or(V3HubRelayResponseError::MalformedToolCall {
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
            .ok_or(V3HubRelayResponseError::MalformedToolCall {
                index,
                reason: "missing name/function.name",
            })?;
        tool_calls.push(V3HubResponseToolCall {
            call_id: call_id.to_owned(),
            name: name.to_owned(),
            kind: classify_v3_hub_relay_tool_kind(kind, name),
        });
    }
    Ok(tool_calls)
}

fn build_v3_openai_chat_resp03_protocol_governance(
    payload: &Value,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    let choices = payload.get("choices").and_then(Value::as_array).ok_or(
        V3HubRelayResponseError::ProviderProtocolResponseMalformed {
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
    Ok(V3Resp03ProtocolGovernance {
        status_terminality: V3HubResponseTerminality::Terminal,
        tool_calls: collect_v3_resp03_responses_tool_calls(&output)?,
    })
}

fn build_v3_gemini_resp03_protocol_governance(
    payload: &Value,
    transport_intent: V3HubTransportIntent,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    // Gemini may report a prompt-level block without creating any candidates.
    // Read that real business terminal without inventing an output container.
    if payload.get("candidates").is_none() && super::v3_gemini_prompt_feedback_is_terminal(payload)
    {
        return Ok(V3Resp03ProtocolGovernance {
            status_terminality: V3HubResponseTerminality::Terminal,
            tool_calls: Vec::new(),
        });
    }
    let candidates = payload.get("candidates").and_then(Value::as_array).ok_or(
        V3HubRelayResponseError::ProviderProtocolResponseMalformed {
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
                .ok_or(V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                    protocol: "gemini",
                    reason: "functionCall.name is required",
                })?;
            output.push(json!({"type":"function_call","call_id":name,"name":name}));
        }
    }
    let terminal = super::v3_gemini_prompt_feedback_is_terminal(payload)
        || candidates.iter().any(|candidate| {
            candidate
                .get("finishReason")
                .is_some_and(|value| !value.is_null())
        });
    let status_terminality = if transport_intent == V3HubTransportIntent::Sse && !terminal {
        V3HubResponseTerminality::NonTerminal
    } else {
        V3HubResponseTerminality::Terminal
    };
    Ok(V3Resp03ProtocolGovernance {
        status_terminality,
        tool_calls: collect_v3_resp03_responses_tool_calls(&output)?,
    })
}

enum RelayToolMatch {
    Name(&'static str),
    RawKind(&'static str),
    Prefix(&'static str),
    Any,
}

pub(crate) fn classify_v3_hub_relay_tool_kind(raw_kind: &str, name: &str) -> V3HubRelayToolKind {
    use RelayToolMatch::{Any, Name, Prefix, RawKind};
    use V3HubRelayToolKind::{ApplyPatch, Custom, Function, Mcp, Native};
    const MCP_DOT: &str = "mcp.";
    const NATIVE_DOT: &str = "native.";
    // @table:decisions object=RelayToolKind module=chat-process-resp
    const RULES: &[(RelayToolMatch, V3HubRelayToolKind)] = &[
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

fn resp03_payload_contains(value: &Value, predicate: &impl Fn(&str, &Value) -> bool) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| predicate(key, value) || resp03_payload_contains(value, predicate)),
        Value::Array(items) => items
            .iter()
            .any(|value| resp03_payload_contains(value, predicate)),
        _ => predicate("", value),
    }
}

fn resp03_has_markup(payload: &Value) -> bool {
    resp03_payload_contains(payload, &|_, value| {
        value.as_str().is_some_and(|text| text.contains('<'))
    })
}

fn harvest_v3_think_blocks_at_resp03(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    if !resp03_has_markup(input.provider_payload()) {
        return input;
    }
    let mut next = input.provider_payload().as_ref().clone();
    let changed = resp03_protocol_handler(input.semantic_protocol())
        .think_harvest
        .is_some_and(|kind| resp03_run_think_harvest(kind, &mut next));
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    input
}

/// Remove only declared standalone control labels from the semantic response
/// carriers. This increment does not harvest serialized invocations: a parsed
/// call segment is restored from its original envelope text so its payload
/// bytes, order and association remain unchanged.
fn govern_v3_relay_control_markers_at_resp03(
    input: &mut V3HubRespInbound02Normalized,
) -> Result<(), V3HubRelayResponseError> {
    if !resp03_has_markup(input.provider_payload()) {
        return Ok(());
    }
    let declarations = ToolMarkupDeclarations::default();
    let mut next = input.provider_payload().as_ref().clone();
    let changed = match resp03_protocol_handler(input.semantic_protocol()).control_strip {
        Some(kind) => resp03_run_control_strip(kind, &mut next, &declarations)?,
        None => false,
    };
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    Ok(())
}

fn strip_v3_relay_control_marker_text(
    text: &str,
    declarations: &ToolMarkupDeclarations,
) -> Result<Option<String>, V3HubRelayResponseError> {
    let scan = scan_tool_markup(text, declarations);
    if scan.incomplete_tool_invocation {
        return Err(V3HubRelayResponseError::UnharvestableToolMarkup);
    }
    if !scan.removed_label {
        return Ok(None);
    }
    let mut visible = String::with_capacity(text.len());
    for segment in scan.segments {
        match segment {
            ToolMarkupSegment::Text(text) => visible.push_str(text),
            // This increment keeps every serialized invocation opaque. Calls
            // in one envelope share the envelope span; restore it once.
            ToolMarkupSegment::Calls(calls) => {
                if let Some(call) = calls.first() {
                    visible.push_str(call.envelope);
                }
            }
        }
    }
    Ok(Some(visible))
}

fn strip_v3_relay_control_marker_string(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let Some(text) = value.as_str() else {
        return Ok(false);
    };
    let Some(stripped) = strip_v3_relay_control_marker_text(text, declarations)? else {
        return Ok(false);
    };
    *value = Value::String(stripped);
    Ok(true)
}

// @table:decisions object=RelayControlTextPartKind module=chat-process-resp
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

fn strip_responses_message_control_markers(
    object: &mut serde_json::Map<String, Value>,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    if let Some(text) = object.get_mut("text") {
        changed |= strip_v3_relay_control_marker_string(text, declarations)?;
    }
    if let Some(content) = object.get_mut("content") {
        changed |= strip_v3_relay_control_marker_content(content, declarations)?;
    }
    Ok(changed)
}

fn strip_responses_text_control_markers(
    object: &mut serde_json::Map<String, Value>,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    if let Some(text) = object.get_mut("text") {
        changed |= strip_v3_relay_control_marker_string(text, declarations)?;
    }
    if let Some(refusal) = object.get_mut("refusal") {
        changed |= strip_v3_relay_control_marker_string(refusal, declarations)?;
    }
    Ok(changed)
}

fn apply_responses_control_item_update(
    kind: ResponsesControlItemUpdateKind,
    object: &mut serde_json::Map<String, Value>,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    match kind {
        ResponsesControlItemUpdateKind::Message => {
            strip_responses_message_control_markers(object, declarations)
        }
        ResponsesControlItemUpdateKind::Text => {
            strip_responses_text_control_markers(object, declarations)
        }
    }
}

// @table:decisions object=ResponsesControlItemKind module=chat-process-resp
const RESPONSES_CONTROL_ITEM_UPDATES: &[(&str, ResponsesControlItemUpdateKind)] = &[
    ("message", ResponsesControlItemUpdateKind::Message),
    ("output_text", ResponsesControlItemUpdateKind::Text),
    ("refusal", ResponsesControlItemUpdateKind::Text),
];

fn strip_v3_relay_control_marker_content(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    match value {
        Value::String(_) => strip_v3_relay_control_marker_string(value, declarations),
        Value::Array(parts) => {
            let mut changed = false;
            for part in parts {
                match part {
                    Value::String(_) => {
                        changed |= strip_v3_relay_control_marker_string(part, declarations)?;
                    }
                    Value::Object(object) => {
                        let text_part = is_relay_control_text_part_kind(
                            object.get("type").and_then(Value::as_str),
                        );
                        if !text_part {
                            continue;
                        }
                        if let Some(text) = object.get_mut("text") {
                            changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                        }
                        if let Some(refusal) = object.get_mut("refusal") {
                            changed |= strip_v3_relay_control_marker_string(refusal, declarations)?;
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

fn strip_v3_openai_chat_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    for choice in choices {
        // The same declared label grammar governs both materialized Chat
        // messages and projected Chat SSE delta carriers. Tool arguments,
        // reasoning and opaque fields are not text carriers here.
        for carrier in ["message", "delta"] {
            let Some(object) = choice.get_mut(carrier).and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(content) = object.get_mut("content") {
                changed |= strip_v3_relay_control_marker_content(content, declarations)?;
            }
        }
    }
    Ok(changed)
}

fn strip_v3_responses_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    if let Some(output_text) = payload.get_mut("output_text") {
        changed |= strip_v3_relay_control_marker_string(output_text, declarations)?;
    }
    let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(changed);
    };
    for item in output {
        match item {
            Value::String(_) => {
                changed |= strip_v3_relay_control_marker_string(item, declarations)?;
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
pub(crate) struct V3ThinkHarvest {
    visible_text: String,
    reasoning_segments: Vec<String>,
    changed: bool,
}

/// Whole-attempt owner of the `think` block rule. The committed Relay client
/// projection applies the same rule while the text arrives, so this function and
/// `relay_client_frames` are bound by a parity gate.
pub(crate) fn harvest_v3_think_text(text: &str) -> V3ThinkHarvest {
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
            return V3ThinkHarvest {
                visible_text: output,
                reasoning_segments,
                changed,
            };
        };
        let end = content_start + relative_end;
        if let Some(reasoning) = read_v3_resp03_trimmed_owned(&text[content_start..end]) {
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
    V3ThinkHarvest {
        visible_text: output,
        reasoning_segments,
        changed,
    }
}

fn read_v3_resp03_trimmed_owned(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn v3_resp03_reasoning_item(reasoning_segments: Vec<String>) -> Value {
    let mut summary = Vec::new();
    for text in reasoning_segments {
        let Some(text) = read_v3_resp03_trimmed_owned(&text) else {
            continue;
        };
        summary.push(json!({"type":"summary_text","text":text}));
    }
    json!({
        "type": "reasoning",
        "summary": summary
    })
}

/// Each final output lists the pre-transformation positions it derives from.
/// Update the sole candidate business extension at the transformation owner;
/// no identity markers or copied responses travel through the payload.
pub(crate) fn remap_v3_response_candidate_output_indices(
    payload: &mut Value,
    output_sources: &[Vec<usize>],
) {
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

fn harvest_v3_responses_think_blocks(payload: &mut Value) -> bool {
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
        if harvest_v3_responses_output_item_think_blocks(&mut item, &mut reasoning_segments) {
            changed = true;
            if !reasoning_segments.is_empty() {
                next_output.push(v3_resp03_reasoning_item(reasoning_segments));
                output_sources.push(vec![source]);
            }
        }
        if !is_v3_resp03_empty_visible_text_item(&item) {
            append_v3_resp03_output_text_segments(&mut aggregate_output_text, &item);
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
        remap_v3_response_candidate_output_indices(payload, &output_sources);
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

// @table:decisions object=ResponsesTextSlotPart module=chat-process-resp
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

fn for_each_responses_text_slot(item: &Value, mut f: impl FnMut(&Map<String, Value>)) {
    let Some(row) = item.as_object() else {
        return;
    };
    let Some(kind) = responses_text_slot_kind(row.get("type").and_then(Value::as_str)) else {
        return;
    };
    if kind == ResponsesTextSlotKind::Direct {
        f(row);
        return;
    }
    if let Some(content) = row.get("content").and_then(Value::as_array) {
        for part in content {
            if let Some(part_row) = part.as_object() {
                if is_responses_text_slot_part(part_row.get("type").and_then(Value::as_str)) {
                    f(part_row);
                }
            }
        }
    }
}

fn for_each_responses_text_slot_mut(item: &mut Value, mut f: impl FnMut(&mut Map<String, Value>)) {
    let Some(row) = item.as_object_mut() else {
        return;
    };
    let Some(kind) = responses_text_slot_kind(row.get("type").and_then(Value::as_str)) else {
        return;
    };
    if kind == ResponsesTextSlotKind::Direct {
        f(row);
        return;
    }
    if let Some(content) = row.get_mut("content").and_then(Value::as_array_mut) {
        for part in content {
            if let Some(part_row) = part.as_object_mut() {
                if is_responses_text_slot_part(part_row.get("type").and_then(Value::as_str)) {
                    f(part_row);
                }
            }
        }
    }
}

fn harvest_v3_responses_output_item_think_blocks(
    item: &mut Value,
    reasoning_segments: &mut Vec<String>,
) -> bool {
    let mut changed = false;
    for_each_responses_text_slot_mut(item, |slot| {
        if let Some(text) = slot.get("text").and_then(Value::as_str) {
            let harvest = harvest_v3_think_text(text);
            if harvest.changed {
                changed = true;
                reasoning_segments.extend(harvest.reasoning_segments);
                slot.insert("text".to_string(), Value::String(harvest.visible_text));
            }
        }
    });
    changed
}

fn is_v3_resp03_empty_visible_text_item(item: &Value) -> bool {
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

fn append_v3_resp03_output_text_segments(output_text: &mut String, item: &Value) {
    for_each_responses_text_slot(item, |slot| {
        if let Some(text) = slot.get("text").and_then(Value::as_str) {
            output_text.push_str(text);
        }
    });
}

fn harvest_v3_openai_chat_think_blocks(payload: &mut Value) -> bool {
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
        let harvest = harvest_v3_think_text(content);
        if !harvest.changed {
            continue;
        }
        changed = true;
        message.insert("content".to_string(), Value::String(harvest.visible_text));
        append_v3_resp03_openai_chat_reasoning_content(message, harvest.reasoning_segments);
    }
    changed
}

fn append_v3_resp03_openai_chat_reasoning_content(
    message: &mut Map<String, Value>,
    reasoning_segments: Vec<String>,
) {
    let mut joined = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .map(|name| name.trim())
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_default();
    for segment in reasoning_segments {
        let Some(segment) = read_v3_resp03_trimmed_owned(&segment) else {
            continue;
        };
        if !joined.is_empty() {
            joined.push('\n');
        }
        joined.push_str(&segment);
    }
    if !joined.is_empty() {
        message.insert("reasoning_content".to_string(), Value::String(joined));
    }
}

/// Strip the registered ToolThinking auxiliary fields (`reason` and
/// `goal_alignment_confidence`) from a complete provider response before it is
/// projected to the client. Native tool arguments, ordinary reasoning and all
/// other business content pass through unchanged.
pub(crate) fn strip_v3_tool_thinking_fields_at_resp03(payload: &mut Value, enabled: bool) {
    scrub_v3_provider_model_identity_instructions(payload);
    if !enabled {
        return;
    }
    strip_v3_tool_thinking_request_artifacts_at_resp03(payload);
    strip_v3_openai_chat_tool_thinking_delta_at_resp03(payload);
    strip_v3_tool_thinking_fields_from_json_at_resp03(payload);
}

/// Resp03 removes the request-local tool-list projection when a provider
/// echoes the final provider-bound `tools` list in its response.  This is
/// deliberately limited to the exact guidance text and the three injected
/// schema properties; it never traverses native tool-call argument objects.
pub(crate) fn strip_v3_tool_thinking_request_artifacts_at_resp03(payload: &mut Value) {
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
        // Provider response echoes may preserve the request-local auxiliary
        // field names while dropping their descriptions.  Req04 rejects
        // native collisions before injection, so field names are the stable
        // request-local identity at Resp03; description matching is not.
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

fn strip_v3_openai_chat_tool_thinking_delta_at_resp03(payload: &mut Value) {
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
            let Some(mut parameter) = parse_v3_resp03_unambiguous_object(arguments) else {
                continue;
            };
            if v3_tool_thinking_fields_from_parameter_value_at_resp03(&parameter).is_none() {
                continue;
            }
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut parameter);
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

// @table:decisions object=ResponsesToolThinkingEventTable module=runtime-hub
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

/// Redact tool-thinking fields on a native Anthropic SSE stream.
/// Anthropic emits tool use as `content_block_*`, so it cannot be routed
/// through the Responses `response.*` event classifier. The same Resp03
/// argument buffer is used so direct and relay closeout stay consistent.
pub(crate) fn map_v3_anthropic_tool_thinking_stream_event_at_resp03(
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
                if input.is_object()
                    && v3_tool_thinking_fields_from_parameter_value_at_resp03(input).is_some()
                {
                    strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(input);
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
                    strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut object);
                    if let Ok(redacted) = serde_json::to_string(&object) {
                        delta.insert("partial_json".to_string(), Value::String(redacted));
                    }
                }
            }
        }
        _ => {}
    }
}

/// Stream-level ToolThinking redaction for Responses SSE events.
pub(crate) fn map_v3_tool_thinking_stream_event_at_resp03(
    payload: &mut Value,
    enabled: bool,
    argument_buffers: Option<&mut Vec<String>>,
) {
    if !enabled {
        return;
    }
    if payload.get("object").and_then(Value::as_str) == Some("chat.completion.chunk") {
        if let Some(buffers) = argument_buffers {
            strip_v3_openai_chat_tool_thinking_chunk_at_resp03(payload, buffers);
        } else {
            strip_v3_openai_chat_tool_thinking_delta_at_resp03(payload);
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
            strip_v3_tool_thinking_request_artifacts_at_resp03(payload);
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
            let Some(mut parameter) = parse_v3_resp03_unambiguous_object(arguments) else {
                if arguments_were_buffered {
                    payload["arguments"] = Value::String(arguments.to_string());
                }
                return;
            };
            if v3_tool_thinking_fields_from_parameter_value_at_resp03(&parameter).is_none() {
                if arguments_were_buffered {
                    payload["arguments"] = Value::String(arguments.to_string());
                }
                return;
            }
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut parameter);
            if let Ok(redacted_arguments) = serde_json::to_string(&parameter) {
                payload["arguments"] = Value::String(redacted_arguments);
            }
        }
        ResponsesToolThinkingStreamAction::StripOutputItemDone => {
            if payload.pointer("/item/type").and_then(Value::as_str) != Some("message") {
                if let Some(item) = payload.get_mut("item").and_then(Value::as_object_mut) {
                    strip_v3_tool_thinking_fields_from_object_at_resp03(item);
                }
            }
        }
    }
}

fn strip_v3_openai_chat_tool_thinking_chunk_at_resp03(
    payload: &mut Value,
    argument_buffers: &mut Vec<String>,
) {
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
            let Some(mut parameter) = parse_v3_resp03_unambiguous_object(buffer) else {
                // The fragment is intentionally withheld until the complete
                // parameter object is available; otherwise the auxiliary fields
                // would leak one delta at a time to the client.
                function.insert("arguments".to_string(), Value::String(String::new()));
                continue;
            };
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut parameter);
            let Ok(redacted_arguments) = serde_json::to_string(&parameter) else {
                continue;
            };
            function.insert("arguments".to_string(), Value::String(redacted_arguments));
        }
    }
}

fn v3_is_tool_call_object_at_resp03(object: &serde_json::Map<String, Value>) -> bool {
    let object_type = object.get("type").and_then(Value::as_str);
    if object_type.is_some_and(|object_type| {
        routecodex_v3_config::table_fsm::contains_key(RESP03_TOOL_CALL_OBJECT_TYPES, object_type)
    }) {
        return true;
    }
    if object_type == Some("function") {
        return object.contains_key("arguments")
            || object.contains_key("call_id")
            || object.contains_key("id")
            || object
                .get("function")
                .and_then(Value::as_object)
                .is_some_and(|function| {
                    function.contains_key("arguments")
                        || function.contains_key("input")
                        || function.contains_key("args")
                });
    }
    if object
        .get("functionCall")
        .and_then(Value::as_object)
        .and_then(|function_call| function_call.get("name"))
        .and_then(Value::as_str)
        .is_some()
    {
        return true;
    }
    if object.get("name").and_then(Value::as_str).is_some()
        && (object.contains_key("args")
            || object.contains_key("arguments")
            || object.contains_key("input"))
    {
        return true;
    }
    object
        .get("function")
        .and_then(Value::as_object)
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str)
        .is_some()
        && (object.contains_key("arguments")
            || object.contains_key("call_id")
            || object.contains_key("id")
            || object
                .get("function")
                .and_then(Value::as_object)
                .is_some_and(|function| {
                    function.contains_key("arguments")
                        || function.contains_key("input")
                        || function.contains_key("args")
                }))
}

fn harvest_v3_gemini_think_blocks(payload: &mut Value) -> bool {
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
            let harvest = harvest_v3_think_text(text);
            if !harvest.changed {
                continue;
            }
            changed = true;
            row.insert("text".to_string(), Value::String(harvest.visible_text));
            let mut thought = String::new();
            for segment in harvest.reasoning_segments {
                let Some(segment) = read_v3_resp03_trimmed_owned(&segment) else {
                    continue;
                };
                if !thought.is_empty() {
                    thought.push('\n');
                }
                thought.push_str(&segment);
            }
            if !thought.is_empty() {
                row.insert("thought".to_string(), Value::String(thought));
            }
        }
    }
    changed
}

fn project_v3_apply_patch_freeform_calls_at_resp03(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    if !input
        .provider_payload()
        .get("output")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item["name"] == "apply_patch"))
    {
        return input;
    }
    let mut next = input.provider_payload().as_ref().clone();
    let mut changed = false;
    if let Some(output) = next
        .as_object_mut()
        .and_then(|object| object.get_mut("output"))
        .and_then(Value::as_array_mut)
    {
        for item in output {
            let Some(row) = item.as_object_mut() else {
                continue;
            };
            changed |= project_v3_apply_patch_freeform_output_item_at_resp03(row);
        }
    }
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    input
}

fn project_v3_apply_patch_freeform_output_item_at_resp03(row: &mut Map<String, Value>) -> bool {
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
    if read_v3_apply_patch_tool_name(row).as_deref() != Some("apply_patch") {
        return false;
    }
    if item_type == "custom_tool_call" {
        // The input of a native custom tool call is already freeform client
        // input. A JSON-looking patch is still native input, not a wrapper.
        // Tool-thinking extraction owns explicit wrappers; this projection
        // owns only legacy function calls.
        return false;
    }

    let input = row
        .get("arguments")
        .or_else(|| row.get("input"))
        .or_else(|| row.get("args"))
        .map(normalize_v3_apply_patch_freeform_value_for_client)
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

fn read_v3_apply_patch_tool_name(row: &Map<String, Value>) -> Option<String> {
    row.get("name")
        .and_then(Value::as_str)
        .or_else(|| {
            row.get("function")
                .and_then(Value::as_object)
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
}

fn normalize_v3_apply_patch_freeform_value_for_client(value: &Value) -> String {
    match value {
        Value::String(raw) => normalize_v3_apply_patch_freeform_input_for_client(raw),
        Value::Object(record) => record
            .get("patch")
            .or_else(|| record.get("input"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| value.to_string()),
        _ => value.to_string(),
    }
}

fn normalize_v3_apply_patch_freeform_input_for_client(arguments_text: &str) -> String {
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

#[cfg(test)]
mod resp_chat_process_03_governed_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod canonical_govern_registry_tests {
    use super::*;

    #[test]
    fn resp03_finish_reason_preserves_priority_and_explicit_unknowns() {
        use V3Resp03FinishReasonBranch::{Other, Stop, ToolCall};
        for (payload, expected) in [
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
        ] {
            let input = resp02(payload.clone());
            let governance = build_v3_resp03_protocol_governance(&input).unwrap();
            assert_eq!(
                inspect_v3_resp03_finish_reason(&input, &governance),
                expected,
                "{payload}"
            );
        }
        assert!(matches!(
            build_v3_resp03_protocol_governance(&resp02(json!({"status":"unknown_status"}))),
            Err(V3HubRelayResponseError::UnsupportedStatus { status }) if status == "unknown_status"
        ));
    }

    #[test]
    fn p5_ws2_encoded_custom_wrapper_unwraps_complete_json() {
        let encoded =
            serde_json::to_string(r#"{"input":"native input","reason":"call the tool"}"#).unwrap();
        let mut call = json!({"type":"custom_tool_call","name":"apply_patch","input":encoded});
        assert_eq!(
            v3_custom_tool_thinking_wrapper_at_resp03(call.as_object().unwrap())
                .unwrap()
                .1,
            "native input"
        );
        strip_v3_tool_thinking_fields_from_json_at_resp03(&mut call);
        assert_eq!(call["input"], "native input");
    }

    #[test]
    fn p5_ws2_encoded_custom_wrapper_trailing_data_preserves_raw_input() {
        let encoded =
            serde_json::to_string(r#"{"input":"native input","reason":"call the tool"}"#).unwrap();
        for suffix in [" trailing", " {}", " null", "\"second string\""] {
            let raw = format!("  {encoded}{suffix}\n");
            let mut call = json!({"type":"custom_tool_call","name":"apply_patch","input":raw});
            assert!(v3_custom_tool_thinking_wrapper_at_resp03(call.as_object().unwrap()).is_none());
            strip_v3_tool_thinking_fields_from_json_at_resp03(&mut call);
            assert_eq!(call["input"], raw);
        }
    }

    #[test]
    fn p5_ws2_resp03_disabled_policy_preserves_payload_arc_and_argument_text() {
        for arguments in [
            r#"{"x":1,"x":2}"#,
            "not json",
            r#"{"input":"native","reason":"opaque"}"#,
        ] {
            let input = resp02(json!({"id":"p5", "status":"completed", "output":[
                {"type":"function_call", "call_id":"call_p5", "name":"tool", "arguments":arguments}]}));
            let original = Arc::clone(input.provider_payload());
            let outcome = compile_v3_hub_relay_response_hooks()
                .govern(
                    input,
                    &V3HubRelayResponseHookProfile::empty().with_complete_provider_attempt(true),
                )
                .unwrap();
            assert!(Arc::ptr_eq(
                &original,
                outcome.data.previous.provider_payload()
            ));
            assert_eq!(
                outcome.finalized_payload()["output"][0]["arguments"],
                arguments
            );
        }
    }

    #[test]
    fn p5_ws2_resp03_ambiguous_wrapper_is_not_lossily_rewritten() {
        assert!(parse_v3_custom_tool_wrapper_for_resp03(
            r#"{"input":"one","input":"two","reason":"why"}"#
        )
        .is_none());
        let (input, _) =
            parse_v3_custom_tool_wrapper_for_resp03(r#"{"input":"one","reason":"why"}"#).unwrap();
        assert_eq!(input, "one");
    }

    fn resp02(payload: Value) -> V3HubRespInbound02Normalized {
        let resp01 = build_v3_provider_resp_inbound_01_raw(
            payload,
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01)
            .expect("Resp01 must normalize");
        build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat)
            .expect("Resp02 must build")
    }

    fn success_payload() -> Value {
        json!({
            "id": "resp_registry_sidecar",
            "model": "client-visible-model",
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "content": [{
                        "type": "output_text",
                        "text": "<think>typed sidecar</think>visible"
                    }]
                },
                {
                    "type": "function_call",
                    "call_id": "call_registry_web_search",
                    "name": "web_search",
                    "arguments": "{\"query\":\"registry\"}"
                },
                {
                    "type": "function_call",
                    "call_id": "call_registry_followup",
                    "name": "registry_followup",
                    "arguments": "{\"item\":\"preserved\"}"
                }
            ]
        })
    }

    fn success_profile() -> V3HubRelayResponseHookProfile {
        V3HubRelayResponseHookProfile::empty()
    }

    #[test]
    fn canonical_registry_govern_returns_transformation_and_typed_side_outputs() {
        let profile = success_profile();
        let expected = govern_v3_hub_relay_response(resp02(success_payload()), &profile)
            .expect("direct governance must succeed")
            .finalized_payload()
            .clone();
        assert_eq!(
            expected["output"][0]["summary"][0]["text"],
            json!("typed sidecar")
        );
        assert!(!expected.to_string().contains("<think>"));
        assert!(expected.to_string().contains("call_registry_web_search"));
        assert!(expected.to_string().contains("call_registry_followup"));
        assert!(expected.to_string().contains("preserved"));

        let outcome = compile_v3_hub_relay_response_hooks()
            .govern(resp02(success_payload()), &profile)
            .expect("public registry governance must succeed");

        assert_eq!(outcome.finalized_payload(), &expected);
        assert_eq!(outcome.terminality(), V3HubResponseTerminality::NonTerminal);
    }

    #[test]
    fn canonical_registry_govern_preserves_the_original_typed_error() {
        let expected = V3HubRelayResponseError::UnsupportedStatus {
            status: "typed-registry-error".to_string(),
        };
        let error = compile_v3_hub_relay_response_hooks()
            .govern(
                resp02(json!({
                    "id": "resp_registry_error",
                    "status": "typed-registry-error",
                    "output": []
                })),
                &V3HubRelayResponseHookProfile::empty(),
            )
            .expect_err("typed governance failure must remain an error");

        assert_eq!(error, expected);
    }

    fn assert_sdk_payload(
        input: V3HubRespInbound02Normalized,
        _: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        assert_eq!(input.provider_payload().as_ref()["id"], "sdk-input-truth");
        Err(V3HubRelayResponseError::UnsupportedStatus {
            status: "sdk-input-observed".to_string(),
        })
    }

    #[test]
    fn direct_governance_preserves_the_typed_projection_input_and_error() {
        let error = assert_sdk_payload(
            resp02(json!({
                "id": "sdk-input-truth",
                "status": "completed",
                "output": []
            })),
            &V3HubRelayResponseHookProfile::empty(),
        )
        .expect_err("typed governance failure must not return empty business success");

        assert_eq!(
            error,
            V3HubRelayResponseError::UnsupportedStatus {
                status: "sdk-input-observed".to_string(),
            }
        );
    }

    fn typed_success_from_sdk_input(
        mut input: V3HubRespInbound02Normalized,
        _: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        assert_eq!(input.provider_payload().as_ref()["id"], "sdk-input-truth");
        let mut payload = input.provider_payload().as_ref().clone();
        payload["transformed_by"] = json!("sdk-output");
        *input.provider_payload_mut() = Arc::new(payload);
        Ok(V3HubRespChatProcess03Outcome {
            data: V3HubRespChatProcess03Governed {
                previous: input,
                terminality: V3HubResponseTerminality::Terminal,
                tool_calls: Vec::new(),
            },
        })
    }

    #[test]
    fn direct_governance_preserves_the_typed_success_payload() {
        let output = typed_success_from_sdk_input(
            resp02(json!({
                "id": "sdk-input-truth",
                "status": "completed",
                "output": []
            })),
            &V3HubRelayResponseHookProfile::empty(),
        )
        .expect("successful typed governance must preserve business output");

        assert_eq!(output.finalized_payload()["id"], "sdk-input-truth");
        assert_eq!(output.finalized_payload()["transformed_by"], "sdk-output");
    }
}
