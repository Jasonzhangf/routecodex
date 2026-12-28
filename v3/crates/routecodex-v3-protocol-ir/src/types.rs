use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolId {
    OpenaiChat,
    Responses,
    Anthropic,
    Gemini,
}

impl std::fmt::Display for ProtocolId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ProtocolId {
    pub const ALL: [ProtocolId; 4] = [
        ProtocolId::OpenaiChat,
        ProtocolId::Responses,
        ProtocolId::Anthropic,
        ProtocolId::Gemini,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenaiChat => "openai_chat",
            Self::Responses => "responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Decode,
    Encode,
}

impl std::fmt::Display for Direction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Direction {
    pub const ALL: [Direction; 2] = [Direction::Decode, Direction::Encode];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Decode => "decode",
            Self::Encode => "encode",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Request,
    Response,
    Message,
    ContentPart,
    ToolDeclaration,
    ToolCall,
    ToolResult,
    Reasoning,
    Sampling,
    ReasoningConfig,
    ToolChoice,
    Usage,
    StreamEvent,
}

impl std::fmt::Display for NodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl NodeKind {
    pub const ALL: [NodeKind; 13] = [
        NodeKind::Request,
        NodeKind::Response,
        NodeKind::Message,
        NodeKind::ContentPart,
        NodeKind::ToolDeclaration,
        NodeKind::ToolCall,
        NodeKind::ToolResult,
        NodeKind::Reasoning,
        NodeKind::Sampling,
        NodeKind::ReasoningConfig,
        NodeKind::ToolChoice,
        NodeKind::Usage,
        NodeKind::StreamEvent,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Message => "message",
            Self::ContentPart => "content_part",
            Self::ToolDeclaration => "tool_declaration",
            Self::ToolCall => "tool_call",
            Self::ToolResult => "tool_result",
            Self::Reasoning => "reasoning",
            Self::Sampling => "sampling",
            Self::ReasoningConfig => "reasoning_config",
            Self::ToolChoice => "tool_choice",
            Self::Usage => "usage",
            Self::StreamEvent => "stream_event",
        }
    }
}
