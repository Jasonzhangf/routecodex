pub(crate) use super::common::V3ChatProcessRefillDisposition;
use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use routecodex_v3_protocol_ir::chat_process_resp::governed::{
    build_protocol_governance, govern_control_markers, harvest_think_blocks, has_markup,
    inspect_finish_reason, payload_contains, plan_resp03_branch,
    project_apply_patch_freeform_calls, restore_tool_thinking_custom_calls_in_payload,
    strip_tool_thinking_fields, Resp03ProtocolGovernance,
};
use routecodex_v3_protocol_ir::chat_process_resp::{
    ChatProcessEntryProtocol, ChatProcessRespError, ChatProcessResponseNormalizedKind,
    ChatProcessResponseTerminality, ChatProcessToolKind, ChatProcessTransportIntent,
    ChatProcessWireProtocol,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::ops::Deref;
use std::sync::Arc;

#[path = "operators/chat_process_resp/resp_chat_process_tool_markup.rs"]
mod tool_markup;

#[path = "operators/chat_process_resp/resp_chat_process_03_refill.rs"]
mod refill;
pub(crate) use refill::*;

pub(crate) use routecodex_v3_protocol_ir::chat_process_resp::tool_markup::SerializedToolContext as V3HubRelaySerializedToolContext;
pub(crate) use routecodex_v3_protocol_ir::direct_sse::{
    is_v3_provider_model_identity_instruction, scrub_v3_provider_model_identity_instructions,
};

pub(crate) use routecodex_v3_protocol_ir::chat_process_resp::governed::{
    has_source_explicit_nonempty_summary as has_v3_source_explicit_nonempty_summary,
    Resp03FinishReasonBranch as V3Resp03FinishReasonBranch,
};

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRespChatProcess03Governed {
    pub(crate) previous: V3HubRespInbound02Normalized,
    pub(crate) terminality: V3HubResponseTerminality,
    pub(crate) tool_calls: Vec<V3HubResponseToolCall>,
}

fn strip_v3_resp03_encrypted_reasoning_content(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    let source_provider_protocol = input.provider_raw().source_provider_protocol;
    if !payload_contains(input.provider_payload(), &|key, value| {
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

impl From<ChatProcessRespError> for V3HubRelayResponseError {
    fn from(error: ChatProcessRespError) -> Self {
        match error {
            ChatProcessRespError::RefillRuleDecision { reason } => {
                Self::RefillRuleDecision { reason }
            }
            ChatProcessRespError::ProviderResponseNotObject => Self::ProviderResponseNotObject,
            ChatProcessRespError::ProviderResponseOutputNotArray => {
                Self::ProviderResponseOutputNotArray
            }
            ChatProcessRespError::MalformedToolCall { index, reason } => {
                Self::MalformedToolCall { index, reason }
            }
            ChatProcessRespError::MissingStatus => Self::MissingStatus,
            ChatProcessRespError::UnsupportedStatus { status } => {
                Self::UnsupportedStatus { status }
            }
            ChatProcessRespError::ProviderProtocolResponseMalformed { protocol, reason } => {
                Self::ProviderProtocolResponseMalformed { protocol, reason }
            }
            ChatProcessRespError::UnharvestableToolMarkup => Self::UnharvestableToolMarkup,
        }
    }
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

const WIRE_PROTOCOL_MAP: &[(V3HubProviderWireProtocol, ChatProcessWireProtocol)] = &[
    (
        V3HubProviderWireProtocol::Responses,
        ChatProcessWireProtocol::Responses,
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        ChatProcessWireProtocol::Anthropic,
    ),
    (
        V3HubProviderWireProtocol::Gemini,
        ChatProcessWireProtocol::Gemini,
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        ChatProcessWireProtocol::OpenAiChat,
    ),
    (
        V3HubProviderWireProtocol::OpenAiImages,
        ChatProcessWireProtocol::OpenAiImages,
    ),
];

const ENTRY_PROTOCOL_MAP: &[(V3HubEntryProtocol, ChatProcessEntryProtocol)] = &[
    (
        V3HubEntryProtocol::Responses,
        ChatProcessEntryProtocol::Responses,
    ),
    (
        V3HubEntryProtocol::Anthropic,
        ChatProcessEntryProtocol::Anthropic,
    ),
    (V3HubEntryProtocol::Gemini, ChatProcessEntryProtocol::Gemini),
    (
        V3HubEntryProtocol::OpenAiChat,
        ChatProcessEntryProtocol::OpenAiChat,
    ),
    (
        V3HubEntryProtocol::OpenAiImages,
        ChatProcessEntryProtocol::OpenAiImages,
    ),
];

const TOOL_KIND_MAP: &[(ChatProcessToolKind, V3HubRelayToolKind)] = &[
    (ChatProcessToolKind::Function, V3HubRelayToolKind::Function),
    (ChatProcessToolKind::Custom, V3HubRelayToolKind::Custom),
    (
        ChatProcessToolKind::ApplyPatch,
        V3HubRelayToolKind::ApplyPatch,
    ),
    (ChatProcessToolKind::Mcp, V3HubRelayToolKind::Mcp),
    (ChatProcessToolKind::Native, V3HubRelayToolKind::Native),
];

fn mapped_row<S: Copy + PartialEq, T: Copy>(rows: &[(S, T)], source: S, none: &'static str) -> T {
    routecodex_v3_config::table_fsm::select(rows, |(key, _)| *key == source)
        .expect(none)
        .1
}
fn wire_protocol(protocol: V3HubProviderWireProtocol) -> ChatProcessWireProtocol {
    mapped_row(WIRE_PROTOCOL_MAP, protocol, "wire protocol row")
}
pub(crate) fn entry_protocol(protocol: V3HubEntryProtocol) -> ChatProcessEntryProtocol {
    mapped_row(ENTRY_PROTOCOL_MAP, protocol, "entry protocol row")
}
fn transport_intent(intent: V3HubTransportIntent) -> ChatProcessTransportIntent {
    match intent {
        V3HubTransportIntent::Json => ChatProcessTransportIntent::Json,
        V3HubTransportIntent::Sse => ChatProcessTransportIntent::Sse,
    }
}
fn normalized_kind(kind: V3HubResponseNormalizedKind) -> ChatProcessResponseNormalizedKind {
    match kind {
        V3HubResponseNormalizedKind::Json => ChatProcessResponseNormalizedKind::Json,
        V3HubResponseNormalizedKind::Sse => ChatProcessResponseNormalizedKind::Sse,
    }
}
pub(crate) fn tool_kind(kind: ChatProcessToolKind) -> V3HubRelayToolKind {
    mapped_row(TOOL_KIND_MAP, kind, "tool kind row")
}
fn terminality(value: ChatProcessResponseTerminality) -> V3HubResponseTerminality {
    match value {
        ChatProcessResponseTerminality::Terminal => V3HubResponseTerminality::Terminal,
        ChatProcessResponseTerminality::NonTerminal => V3HubResponseTerminality::NonTerminal,
    }
}

fn govern_v3_hub_relay_response(
    input: V3HubRespInbound02Normalized,
    profile: &V3HubRelayResponseHookProfile,
) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
    let mut input = strip_v3_resp03_encrypted_reasoning_content(input);
    let mut next = input.provider_payload().as_ref().clone();
    if harvest_think_blocks(&mut next, wire_protocol(input.semantic_protocol())) {
        *input.provider_payload_mut() = Arc::new(next);
    }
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
    if profile.tool_thinking_enabled() {
        strip_tool_thinking_fields(Arc::make_mut(input.provider_payload_mut()), true);
    }
    if profile.serialized_tool_context().is_empty()
        && (profile.complete_provider_attempt
            || normalized_kind(input.normalized_kind()) == ChatProcessResponseNormalizedKind::Json)
    {
        let mut next = input.provider_payload().as_ref().clone();
        if govern_control_markers(&mut next, wire_protocol(input.semantic_protocol()))? {
            *input.provider_payload_mut() = Arc::new(next);
        }
    } else if !profile.serialized_tool_context().is_empty() {
        tool_markup::govern(&mut input, profile.serialized_tool_context())?;
    }
    if profile.complete_provider_attempt && has_markup(input.provider_payload()) {
        tool_markup::govern_thinking(&mut input);
    }
    let mut governance = build_v3_resp03_protocol_governance(&input)?;
    let branch = inspect_v3_resp03_finish_reason(&input, &governance);
    if plan_resp03_branch(branch).project_tool_calls {
        project_v3_apply_patch_freeform_calls_at_resp03(&mut input);
        let original_custom_tool_names = profile.tool_thinking_original_custom_tool_names();
        if !original_custom_tool_names.is_empty() {
            restore_tool_thinking_custom_calls_in_payload(
                Arc::make_mut(input.provider_payload_mut()),
                original_custom_tool_names,
            );
        }
        governance = build_v3_resp03_protocol_governance(&input)?;
    }
    if profile.complete_provider_attempt {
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
        terminality(governance.status_terminality)
    } else {
        V3HubResponseTerminality::NonTerminal
    };
    let tool_calls = governance
        .tool_calls
        .into_iter()
        .map(|call| V3HubResponseToolCall {
            call_id: call.call_id,
            name: call.name,
            kind: tool_kind(call.kind),
        })
        .collect();
    Ok(V3HubRespChatProcess03Outcome {
        data: V3HubRespChatProcess03Governed {
            previous: input,
            terminality,
            tool_calls,
        },
    })
}

fn build_v3_resp03_protocol_governance(
    input: &V3HubRespInbound02Normalized,
) -> Result<Resp03ProtocolGovernance, V3HubRelayResponseError> {
    build_protocol_governance(
        wire_protocol(input.semantic_protocol()),
        input.provider_payload(),
        transport_intent(input.provider_raw().transport_intent),
    )
    .map_err(V3HubRelayResponseError::from)
}

fn inspect_v3_resp03_finish_reason(
    input: &V3HubRespInbound02Normalized,
    governance: &Resp03ProtocolGovernance,
) -> V3Resp03FinishReasonBranch {
    inspect_finish_reason(input.provider_payload(), governance)
}

pub(crate) fn restore_v3_tool_thinking_custom_calls_in_payload_at_resp03(
    payload: &mut Value,
    original_custom_tool_names: &BTreeSet<String>,
) {
    restore_tool_thinking_custom_calls_in_payload(payload, original_custom_tool_names);
}

pub(crate) fn strip_v3_tool_thinking_fields_at_resp03(payload: &mut Value, enabled: bool) {
    strip_tool_thinking_fields(payload, enabled);
}

pub(crate) fn map_v3_anthropic_tool_thinking_stream_event_at_resp03(
    payload: &mut Value,
    argument_buffers: &mut Vec<String>,
) {
    routecodex_v3_protocol_ir::chat_process_resp::governed::map_anthropic_tool_thinking_stream_event(
        payload,
        argument_buffers,
    );
}

pub(crate) fn map_v3_tool_thinking_stream_event_at_resp03(
    payload: &mut Value,
    enabled: bool,
    argument_buffers: Option<&mut Vec<String>>,
) {
    routecodex_v3_protocol_ir::chat_process_resp::governed::map_tool_thinking_stream_event(
        payload,
        enabled,
        argument_buffers,
    );
}

fn project_v3_apply_patch_freeform_calls_at_resp03(input: &mut V3HubRespInbound02Normalized) {
    let mut next = input.provider_payload().as_ref().clone();
    if project_apply_patch_freeform_calls(&mut next) {
        *input.provider_payload_mut() = Arc::new(next);
    }
}

#[cfg(test)]
mod canonical_govern_registry_tests {
    use super::*;
    use routecodex_v3_protocol_ir::chat_process_resp::governed::{
        custom_tool_thinking_wrapper as v3_custom_tool_thinking_wrapper_at_resp03,
        parse_custom_tool_wrapper_for_resp03 as parse_v3_custom_tool_wrapper_for_resp03,
        strip_tool_thinking_fields_from_json as strip_v3_tool_thinking_fields_from_json_at_resp03,
    };
    use serde_json::json;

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
