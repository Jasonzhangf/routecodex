use routecodex_v3_target::V3TargetCandidate;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum V3HubEntryProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
    OpenAiImages,
}

impl V3HubEntryProtocol {
    pub(crate) fn protocol_name(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiImages => "openai_images",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HubExecutionMode {
    Direct,
    Relay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HubProviderWireProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
    OpenAiImages,
}

impl V3HubProviderWireProtocol {
    #[cfg(test)]
    pub(crate) fn protocol_name(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiImages => "openai_images",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HubInvocationSource {
    Client,
    /// A Runtime-launched bounded Chat Process refill execution. The original
    /// client execution stays `Client`; only an actually launched continuation
    /// carries this typed origin.
    Refill,
    DryRun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ProviderCompatProfileId {
    Passthrough,
    Profile(String),
}

impl V3ProviderCompatProfileId {
    pub(crate) fn from_config(profile: Option<&str>) -> Self {
        match profile.map(str::trim).filter(|profile| !profile.is_empty()) {
            Some(profile) if profile.eq_ignore_ascii_case("compat:passthrough") => {
                Self::Passthrough
            }
            Some(profile) => Self::Profile(profile.to_string()),
            None => Self::Passthrough,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Passthrough => "compat:passthrough",
            Self::Profile(profile) => profile.as_str(),
        }
    }

    pub(crate) fn as_optional_string(&self) -> Option<String> {
        match self {
            Self::Passthrough => None,
            Self::Profile(profile) => Some(profile.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderCompatErrorClassification {
    PayloadBoundaryViolation,
    RequestPayloadInvalid,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("provider compat profile {profile} failed at {stage}: {reason}")]
pub struct V3ProviderCompatError {
    pub(crate) stage: &'static str,
    pub(crate) profile: String,
    pub(crate) reason: String,
    pub(crate) classification: V3ProviderCompatErrorClassification,
}

impl V3ProviderCompatError {
    pub(crate) fn new_payload_boundary(
        stage: &'static str,
        profile: String,
        reason: String,
    ) -> Self {
        Self {
            stage,
            profile,
            reason,
            classification: V3ProviderCompatErrorClassification::PayloadBoundaryViolation,
        }
    }

    pub(crate) fn other(stage: &'static str, profile: String, reason: String) -> Self {
        Self {
            stage,
            profile,
            reason,
            classification: V3ProviderCompatErrorClassification::Other,
        }
    }

    pub(crate) fn classification(&self) -> V3ProviderCompatErrorClassification {
        self.classification
    }
}

// @table:decisions object=ProviderCompatRequestStages module=provider-compat-error
const PROVIDER_COMPAT_REQUEST_STAGES: &[(&str, bool)] =
    &[("request", true), ("request_protocol", true)];

pub(crate) fn classify_v3_provider_compat_error(
    stage: &'static str,
    profile: &V3ProviderCompatProfileId,
    reason: String,
) -> V3ProviderCompatError {
    if reason.starts_with("ProviderCompatPayloadBoundaryViolation") {
        V3ProviderCompatError::new_payload_boundary(stage, profile.as_str().to_string(), reason)
    } else if routecodex_v3_config::table_fsm::contains_key(PROVIDER_COMPAT_REQUEST_STAGES, stage)
        && (reason.starts_with("ProviderCompatIncompatibleContent")
            || reason.contains("MalformedOutboundField")
            || reason.contains("codec malformed"))
    {
        V3ProviderCompatError {
            stage,
            profile: profile.as_str().to_string(),
            reason,
            classification: V3ProviderCompatErrorClassification::RequestPayloadInvalid,
        }
    } else {
        V3ProviderCompatError::other(stage, profile.as_str().to_string(), reason)
    }
}

/// OpenCode Zen 免费层只接受 OpenCode 客户端的流式请求：非流式请求会直接
/// 返回 403 `FreeTierError`。该契约声明在上游必须始终走 SSE；客户端响应格式仍由
/// 客户端 transport intent 决定，因此非流式客户端得到的是缓冲后的 JSON。
pub(crate) fn v3_provider_profile_requires_upstream_sse(
    compatibility_profile: Option<&str>,
) -> bool {
    compatibility_profile.is_some_and(|profile| {
        profile
            .trim()
            .eq_ignore_ascii_case(provider_compat_core::opencode_zen_tcm::PROFILE)
    })
}

pub(crate) fn provider_protocol_compat_id(protocol: V3HubProviderWireProtocol) -> String {
    match protocol {
        V3HubProviderWireProtocol::Responses => "openai-responses",
        V3HubProviderWireProtocol::Anthropic => "anthropic-messages",
        V3HubProviderWireProtocol::Gemini => "gemini-chat",
        V3HubProviderWireProtocol::OpenAiChat => "openai-chat",
        V3HubProviderWireProtocol::OpenAiImages => "openai-images",
    }
    .to_string()
}

// @table:decisions object=ResponsesProviderTypeAliases module=provider-compat
const RESPONSES_PROVIDER_TYPE_ALIASES: &[(&str, bool)] = &[
    ("responses", true),
    ("openai_responses", true),
    ("openai-responses", true),
];
// @table:decisions object=AnthropicProviderTypeAliases module=provider-compat
const ANTHROPIC_PROVIDER_TYPE_ALIASES: &[(&str, bool)] = &[
    ("anthropic", true),
    ("anthropic_messages", true),
    ("anthropic-messages", true),
];
// @table:decisions object=OpenAiChatProviderTypeAliases module=provider-compat
const OPENAI_CHAT_PROVIDER_TYPE_ALIASES: &[(&str, bool)] = &[
    ("openai_chat", true),
    ("openai-chat", true),
    ("openai_chat_completions", true),
    ("openai-chat-completions", true),
    ("chat_completions", true),
    ("chat-completions", true),
];
// @table:decisions object=GeminiProviderTypeAliases module=provider-compat
const GEMINI_PROVIDER_TYPE_ALIASES: &[(&str, bool)] = &[
    ("gemini", true),
    ("gemini_chat", true),
    ("gemini-chat", true),
];
// @table:decisions object=OpenAiImagesProviderTypeAliases module=provider-compat
const OPENAI_IMAGES_PROVIDER_TYPE_ALIASES: &[(&str, bool)] =
    &[("openai_images", true), ("openai-images", true)];

pub(crate) fn provider_wire_protocol_for_provider_type(
    provider_id: &str,
    provider_type: &str,
) -> Result<V3HubProviderWireProtocol, String> {
    let provider_type = provider_type.trim();
    if routecodex_v3_config::table_fsm::contains_key(RESPONSES_PROVIDER_TYPE_ALIASES, provider_type)
    {
        Ok(V3HubProviderWireProtocol::Responses)
    } else if routecodex_v3_config::table_fsm::contains_key(
        ANTHROPIC_PROVIDER_TYPE_ALIASES,
        provider_type,
    ) {
        Ok(V3HubProviderWireProtocol::Anthropic)
    } else if routecodex_v3_config::table_fsm::contains_key(
        OPENAI_CHAT_PROVIDER_TYPE_ALIASES,
        provider_type,
    ) {
        Ok(V3HubProviderWireProtocol::OpenAiChat)
    } else if routecodex_v3_config::table_fsm::contains_key(
        GEMINI_PROVIDER_TYPE_ALIASES,
        provider_type,
    ) {
        Ok(V3HubProviderWireProtocol::Gemini)
    } else if routecodex_v3_config::table_fsm::contains_key(
        OPENAI_IMAGES_PROVIDER_TYPE_ALIASES,
        provider_type,
    ) {
        Ok(V3HubProviderWireProtocol::OpenAiImages)
    } else {
        Err(format!(
            "selected unsupported provider wire protocol: provider={provider_id} type={provider_type}"
        ))
    }
}

pub(crate) fn provider_wire_protocol_for_selected_candidate(
    selected: &V3TargetCandidate,
) -> Result<V3HubProviderWireProtocol, String> {
    provider_wire_protocol_for_provider_type(&selected.provider_id, &selected.provider_type)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3ToolThinkingTurnContext {
    enabled: bool,
    original_custom_tool_names: BTreeSet<String>,
}

impl V3ToolThinkingTurnContext {
    pub(crate) fn disabled() -> Self {
        Self::default()
    }

    pub(crate) fn enabled(original_custom_tool_names: BTreeSet<String>) -> Self {
        Self {
            enabled: true,
            original_custom_tool_names,
        }
    }

    pub(crate) fn enabled_flag(&self) -> bool {
        self.enabled
    }

    pub(crate) fn original_custom_tool_names(&self) -> Option<&BTreeSet<String>> {
        self.enabled.then_some(&self.original_custom_tool_names)
    }
}

pub(crate) const IMAGE_PLACEHOLDER: &str = "[Image]";

pub(crate) fn project_image_part(part: &mut Value, text_type: &str) -> bool {
    let Some(part) = part.as_object_mut() else {
        return false;
    };
    let is_image = match part.get("type").and_then(Value::as_str) {
        Some("input_image" | "output_image" | "image_url" | "image") => true,
        None => {
            part.contains_key("image_url")
                || part
                    .get("data")
                    .and_then(Value::as_str)
                    .is_some_and(|data| data.starts_with("data:image/"))
        }
        _ => false,
    };
    if !is_image {
        return false;
    }
    for field in [
        "image_url",
        "file_url",
        "file_id",
        "source",
        "data",
        "media_type",
        "detail",
        "url",
    ] {
        part.remove(field);
    }
    part.insert("type".into(), json!(text_type));
    part.insert("text".into(), json!(IMAGE_PLACEHOLDER));
    true
}
