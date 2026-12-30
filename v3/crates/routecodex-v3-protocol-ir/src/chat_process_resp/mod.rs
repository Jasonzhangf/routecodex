//! Pure protocol-aware Chat Process response processing moved from runtime:
//! Resp03 governance, refill, complete-SSE closeout, tool markup/thinking and
//! Codex integer normalization.

pub mod codex_integer_values;
pub mod complete_chat_sse;
pub mod governed;
pub mod refill;
pub mod tool_markup;
pub mod tool_thinking_hooks;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatProcessWireProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
    OpenAiImages,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatProcessEntryProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
    OpenAiImages,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatProcessTransportIntent {
    Json,
    Sse,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatProcessResponseNormalizedKind {
    Json,
    Sse,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatProcessResponseTerminality {
    Terminal,
    NonTerminal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChatProcessToolKind {
    Function,
    Custom,
    ApplyPatch,
    Mcp,
    Native,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatProcessToolCall {
    pub call_id: String,
    pub name: String,
    pub kind: ChatProcessToolKind,
}

/// Typed error produced by pure Chat Process response operators.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChatProcessRespError {
    #[error("refill structural tool-call rule error: {reason}")]
    RefillRuleDecision { reason: &'static str },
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
    #[error("provider response contains a recognized incomplete tool invocation")]
    UnharvestableToolMarkup,
}
