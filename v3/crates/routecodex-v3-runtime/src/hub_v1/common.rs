use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_provider_responses::{
    apply_v3_chat_reasoning_cipher_policy, apply_v3_response_cipher_policy,
};
use serde_json::Value;
use std::sync::Arc;

pub(crate) fn v3_tool_thinking_enabled_for_server(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
) -> bool {
    v3_feature_enabled_for_server(manifest, server_id, "tool_thinking", false)
}

pub(crate) fn v3_feature_enabled_for_server(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    feature: &str,
    default_enabled: bool,
) -> bool {
    let global_enabled = manifest
        .features
        .get(feature)
        .copied()
        .unwrap_or(default_enabled);
    manifest
        .servers
        .get(server_id)
        .and_then(|server| server.features.get(feature).copied())
        .unwrap_or(global_enabled)
}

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
pub enum V3HubRequestSemanticProtocol {
    Chat,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseCipherPolicy {
    Responses,
    Anthropic,
    ChatReasoning,
    Passthrough,
}

type ResponseCipherRule = (V3HubProviderWireProtocol, ResponseCipherPolicy);

// @table:decisions object=ResponseCipher module=response-projection
const RESPONSE_CIPHER_RULES: [ResponseCipherRule; 5] = [
    (
        V3HubProviderWireProtocol::Responses,
        ResponseCipherPolicy::Responses,
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        ResponseCipherPolicy::Anthropic,
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        ResponseCipherPolicy::ChatReasoning,
    ),
    (
        V3HubProviderWireProtocol::Gemini,
        ResponseCipherPolicy::ChatReasoning,
    ),
    (
        V3HubProviderWireProtocol::OpenAiImages,
        ResponseCipherPolicy::Passthrough,
    ),
];

fn apply_response_cipher_policy(payload: &mut Value, policy: ResponseCipherPolicy) {
    match policy {
        ResponseCipherPolicy::Responses => apply_v3_response_cipher_policy(payload, false),
        ResponseCipherPolicy::Anthropic => apply_v3_response_cipher_policy(payload, true),
        ResponseCipherPolicy::ChatReasoning => apply_v3_chat_reasoning_cipher_policy(payload),
        ResponseCipherPolicy::Passthrough => {}
    }
}

impl V3HubProviderWireProtocol {
    pub(crate) fn protocol_name(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiImages => "openai_images",
        }
    }

    /// The original wire protocol selects the response policy for both Direct
    /// hooks and Relay Chat Process. Request history has its own policy.
    pub(crate) fn project_response_cipher(self, payload: &mut Value) {
        self.project_response_cipher_with(payload, &RESPONSE_CIPHER_RULES);
    }

    fn project_response_cipher_with(self, payload: &mut Value, rules: &[ResponseCipherRule]) {
        let rule = routecodex_v3_config::table_fsm::select(rules, |row| row.0 == self)
            .expect("every provider wire protocol has a response cipher rule");
        apply_response_cipher_policy(payload, rule.1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HubTargetResolution {
    Routed,
    Pinned,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HubTransportIntent {
    Json,
    Sse,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3HubOpaquePayload(pub(crate) Arc<Value>);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3HubResponsePayload(pub(crate) Arc<Value>);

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
pub enum V3HubResponseNormalizedKind {
    Json,
    Sse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HubResponseTerminality {
    Terminal,
    NonTerminal,
}

/// Chat Process per-complete-execution outcome for bounded automatic refill.
/// Deliver ends the automatic chain; RequestRefill asks Runtime to launch one
/// more normal request-mainline execution when the request-local budget allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ChatProcessRefillDisposition {
    Deliver,
    RequestRefill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum V3HubRelayToolKind {
    Function,
    Custom,
    ApplyPatch,
    Mcp,
    Native,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3HubResponseToolCall {
    pub(crate) call_id: String,
    pub(crate) name: String,
    pub(crate) kind: V3HubRelayToolKind,
}

#[test]
fn changing_only_the_cipher_row_changes_the_selected_projection() {
    use V3HubProviderWireProtocol::{Anthropic, Gemini, OpenAiChat, Responses};
    for protocol in [Responses, Anthropic, OpenAiChat, Gemini] {
        assert_eq!(
            RESPONSE_CIPHER_RULES
                .iter()
                .filter(|row| row.0 == protocol)
                .count(),
            1,
            "{protocol:?} should have exactly one rule"
        );
    }
    let input = serde_json::json!({
        "output":[{"type":"reasoning","encrypted_content":"opaque","summary":[{"text":"plain"}]}]
    });
    let mut changed = RESPONSE_CIPHER_RULES;
    let strip = routecodex_v3_config::table_fsm::select(&changed, |row| row.0 == Responses)
        .unwrap()
        .1;
    changed.iter_mut().find(|row| row.0 == Gemini).unwrap().1 = strip;

    let mut original = input.clone();
    Gemini.project_response_cipher(&mut original);
    assert_eq!(original, input);
    let mut projected = input.clone();
    Gemini.project_response_cipher_with(&mut projected, &changed);
    assert!(projected["output"][0].get("encrypted_content").is_none());
    assert_eq!(
        projected["output"][0]["summary"],
        input["output"][0]["summary"]
    );
    let mut neighbor = input.clone();
    OpenAiChat.project_response_cipher_with(&mut neighbor, &changed);
    assert_eq!(neighbor, input);
}
