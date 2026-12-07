//! Relay 响应 hook 注册：序列化工具上下文、hook profile、typed 错误、注册表与
//! 四协议 shared hook 的编译入口。

use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use crate::tool_markup::{ToolMarkupDeclarations, ToolMarkupIdentity, ToolMarkupParamKind};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::*;

/// Exact-attempt tool declaration view consumed by the Relay serialized-tool
/// harvest. It is built only from the request-local namespace registry and its
/// bound wire inverse; it never reads response text, metadata or logs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3RelaySerializedToolIdentity {
    pub(crate) namespace: Option<String>,
    pub(crate) leaf: String,
    kind: ToolMarkupKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct V3HubRelaySerializedToolContext {
    pub(crate) declarations: ToolMarkupDeclarations,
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

    pub(crate) fn identity(&self, wire_name: &str) -> Option<&V3RelaySerializedToolIdentity> {
        self.identities.get(wire_name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRelayResponseHookProfile {
    /// 请求侧 VR 路由决策时算好的"该请求是否保留响应密文"标记：仅当目标是 gpt 模型
    /// **且该模型只有单一 provider 候选**时，响应里的 `encrypted_content` 才原样透传给
    /// Codex 客户端（客户端用自己的密文重建 reasoning 历史）；其余情况 Resp03 一律剥离。
    /// 默认 false（剥离），响应侧只消费该结果，不重复判定。
    retain_response_cipher: bool,
    tool_thinking: bool,
    tool_thinking_original_custom_tool_names: BTreeSet<String>,
    serialized_tool_context: V3HubRelaySerializedToolContext,
    complete_provider_attempt: bool,
}

impl V3HubRelayResponseHookProfile {
    pub fn empty() -> Self {
        Self {
            retain_response_cipher: false,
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

    /// 请求侧 VR 路由决策写入的"保留响应密文"标记；响应侧只消费，不重复判定。
    pub fn with_retain_response_cipher(mut self, retain: bool) -> Self {
        self.retain_response_cipher = retain;
        self
    }

    pub fn retain_response_cipher(&self) -> bool {
        self.retain_response_cipher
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

type V3NormalizeHookFn = fn(
    V3ProviderRespInbound01Raw,
    Option<&Value>,
    Option<&str>,
) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError>;

type V3CompleteChatSseHookFn =
    fn(
        &[bytes::Bytes],
        Option<usize>,
        &V3HubRelaySerializedToolContext,
    ) -> Result<Option<(Vec<Vec<u8>>, usize)>, super::V3RelayCompleteResponseError>;

#[derive(Debug, Clone, Copy)]
pub struct V3HubRelayResponseHookRegistry {
    normalize: V3NormalizeHookFn,
    govern: fn(
        V3HubRespInbound02Normalized,
        &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError>,
    typed_sse_catalog: V3RelaySseHookCatalog,
    complete_chat_sse: V3CompleteChatSseHookFn,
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
        (self.normalize)(input, chat_request, request_id)
    }

    pub fn govern(
        &self,
        input: V3HubRespInbound02Normalized,
        profile: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        (self.govern)(input, profile)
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
            (self.complete_chat_sse)(frames, source_terminal, &context)
        })
    }
}

pub fn compile_v3_hub_relay_response_hooks() -> V3HubRelayResponseHookRegistry {
    V3HubRelayResponseHookRegistry {
        normalize: normalize_v3_hub_relay_response,
        govern: govern_v3_hub_relay_response,
        typed_sse_catalog: V3RelaySseHookCatalog::new(),
        complete_chat_sse:
            super::resp_chat_process_complete_chat_sse::govern_complete_chat_sse_with_context,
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

pub(crate) fn govern_v3_hub_relay_response(
    input: V3HubRespInbound02Normalized,
    profile: &V3HubRelayResponseHookProfile,
) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
    // 响应侧密文清理（运行时真路径）：消费请求侧 VR 路由决策写入的
    // retain_response_cipher 标记——仅 gpt 单 provider 保留，其余一律剥离。
    let input =
        strip_v3_resp03_encrypted_reasoning_content(input, profile.retain_response_cipher());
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
    let governance = build_v3_resp03_protocol_governance(&input)?;
    let branch = inspect_v3_resp03_finish_reason(&input, &governance);
    let (input, governance) = match branch {
        V3Resp03FinishReasonBranch::ToolCall => {
            let mut input = project_v3_apply_patch_freeform_calls_at_resp03(input);
            restore_v3_tool_thinking_custom_calls_at_resp03(
                &mut input,
                profile.tool_thinking_original_custom_tool_names(),
            );
            let governance = build_v3_resp03_protocol_governance(&input)?;
            (input, governance)
        }
        V3Resp03FinishReasonBranch::Stop => {
            let governance = build_v3_resp03_protocol_governance(&input)?;
            (input, governance)
        }
        V3Resp03FinishReasonBranch::Other => (input, governance),
    };
    // Only the complete post-governance result authorizes client delivery.
    if profile.complete_provider_attempt {
        let has_business_content = super::v3_provider_attempt_has_deliverable_business_content(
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
