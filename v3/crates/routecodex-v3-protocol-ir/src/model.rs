use crate::wire::Extensions;
use serde_json::value::RawValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    System,
    Developer,
    User,
    Assistant,
    Tool,
    Other(String),
}

impl Role {
    pub fn from_ir_name(value: &str) -> Self {
        match value {
            "system" => Self::System,
            "developer" => Self::Developer,
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "tool" => Self::Tool,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ir_name(&self) -> &str {
        match self {
            Self::System => "system",
            Self::Developer => "developer",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::Other(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    Length,
    ToolCalls,
    ContentFilter,
    Other(String),
}

impl FinishReason {
    pub fn from_ir_name(value: &str) -> Self {
        match value {
            "stop" => Self::Stop,
            "length" => Self::Length,
            "tool_calls" => Self::ToolCalls,
            "content_filter" => Self::ContentFilter,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ir_name(&self) -> &str {
        match self {
            Self::Stop => "stop",
            Self::Length => "length",
            Self::ToolCalls => "tool_calls",
            Self::ContentFilter => "content_filter",
            Self::Other(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseStatus {
    Queued,
    InProgress,
    Completed,
    Incomplete,
    Failed,
    Cancelled,
    Other(String),
}

impl ResponseStatus {
    pub fn from_ir_name(value: &str) -> Self {
        match value {
            "queued" => Self::Queued,
            "in_progress" => Self::InProgress,
            "completed" => Self::Completed,
            "incomplete" => Self::Incomplete,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ir_name(&self) -> &str {
        match self {
            Self::Queued => "queued",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Incomplete => "incomplete",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Other(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentPartKind {
    Text,
    Image,
    Audio,
    File,
    Refusal,
    Other(String),
}

impl ContentPartKind {
    pub fn from_ir_name(value: &str) -> Self {
        match value {
            "text" => Self::Text,
            "image" => Self::Image,
            "audio" => Self::Audio,
            "file" => Self::File,
            "refusal" => Self::Refusal,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ir_name(&self) -> &str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::File => "file",
            Self::Refusal => "refusal",
            Self::Other(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContentPart {
    pub kind: ContentPartKind,
    pub text: Option<String>,
    pub url: Option<String>,
    pub data: Option<String>,
    pub media_type: Option<String>,
    pub extensions: Extensions,
}

impl Default for ContentPart {
    fn default() -> Self {
        Self {
            kind: ContentPartKind::Text,
            text: None,
            url: None,
            data: None,
            media_type: None,
            extensions: Extensions::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ToolKind {
    #[default]
    Function,
    Custom,
    Hosted {
        kind: String,
    },
    Other(String),
}

impl ToolKind {
    pub fn from_ir_name(value: &str) -> Self {
        match value {
            "function" => Self::Function,
            "custom" => Self::Custom,
            other if other.starts_with("hosted:") => Self::Hosted {
                kind: other.trim_start_matches("hosted:").to_owned(),
            },
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ir_name(&self) -> String {
        match self {
            Self::Function => "function".to_owned(),
            Self::Custom => "custom".to_owned(),
            Self::Hosted { kind } => format!("hosted:{kind}"),
            Self::Other(value) => value.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolDeclaration {
    pub kind: ToolKind,
    pub name: Option<String>,
    pub description: Option<String>,
    pub payload: Option<Box<RawValue>>,
    pub extensions: Extensions,
    pub grouped: bool,
    pub group_extensions: Extensions,
}

impl Default for ToolDeclaration {
    fn default() -> Self {
        Self {
            kind: ToolKind::Function,
            name: None,
            description: None,
            payload: None,
            extensions: Extensions::default(),
            grouped: false,
            group_extensions: Extensions::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolChoiceMode {
    Auto,
    None,
    Required,
    Named,
    Other(String),
}

impl ToolChoiceMode {
    pub fn from_ir_name(value: &str) -> Self {
        match value {
            "auto" => Self::Auto,
            "none" => Self::None,
            "required" => Self::Required,
            "named" => Self::Named,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ir_name(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::Required => "required",
            Self::Named => "named",
            Self::Other(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolChoice {
    pub mode: ToolChoiceMode,
    pub name: Option<String>,
    pub namespace: Option<String>,
    pub extensions: Extensions,
}

impl Default for ToolChoice {
    fn default() -> Self {
        Self {
            mode: ToolChoiceMode::Auto,
            name: None,
            namespace: None,
            extensions: Extensions::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolCall {
    pub kind: ToolKind,
    pub id: String,
    pub name: String,
    pub namespace: Option<String>,
    pub arguments: Option<Box<RawValue>>,
    pub extensions: Extensions,
}

impl Default for ToolCall {
    fn default() -> Self {
        Self {
            kind: ToolKind::Function,
            id: String::new(),
            name: String::new(),
            namespace: None,
            arguments: None,
            extensions: Extensions::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolResult {
    pub kind: ToolKind,
    pub call_id: String,
    pub name: Option<String>,
    pub content: Vec<ContentPart>,
    pub is_error: bool,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Default)]
pub struct Reasoning {
    pub id: Option<String>,
    pub summary: Vec<String>,
    pub content: Vec<String>,
    pub encrypted_content: Option<String>,
    pub opaque: Option<Box<RawValue>>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentPart>,
    pub name: Option<String>,
    pub extensions: Extensions,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            role: Role::User,
            content: Vec::new(),
            name: None,
            extensions: Extensions::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Item {
    Message(Message),
    ToolCall(ToolCall),
    ToolResult(ToolResult),
    Reasoning(Reasoning),
    Opaque {
        kind: String,
        payload: Box<RawValue>,
        extensions: Extensions,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sampling {
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub stop: Vec<String>,
    pub seed: Option<i64>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReasoningConfig {
    pub effort: Option<String>,
    pub max_tokens: Option<u32>,
    pub summary: Option<String>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone)]
pub enum ResponseFormat {
    Text,
    JsonObject,
    JsonSchema {
        name: String,
        schema: Box<RawValue>,
        strict: Option<bool>,
    },
    Other(Box<RawValue>),
}

#[derive(Debug, Clone, Default)]
pub struct CanonicalRequest {
    pub model: Option<String>,
    pub items: Vec<Item>,
    pub tools: Vec<ToolDeclaration>,
    pub tool_choice: Option<ToolChoice>,
    pub sampling: Sampling,
    pub reasoning: Option<ReasoningConfig>,
    pub response_format: Option<ResponseFormat>,
    pub stream: bool,
    pub metadata: Vec<(String, String)>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone)]
pub struct CanonicalResponse {
    pub id: Option<String>,
    pub model: Option<String>,
    pub status: ResponseStatus,
    pub items: Vec<Item>,
    pub finish: Option<FinishReason>,
    pub usage: Option<Usage>,
    pub extensions: Extensions,
}

impl Default for CanonicalResponse {
    fn default() -> Self {
        Self {
            id: None,
            model: None,
            status: ResponseStatus::Completed,
            items: Vec::new(),
            finish: None,
            usage: None,
            extensions: Extensions::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    ResponseStarted {
        id: Option<String>,
        model: Option<String>,
    },
    ItemAdded {
        index: usize,
        item: Item,
    },
    ContentDelta {
        index: usize,
        part_index: usize,
        delta: String,
    },
    ToolCallDelta {
        index: usize,
        call_id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    ReasoningDelta {
        index: usize,
        delta: String,
    },
    ItemDone {
        index: usize,
        item: Option<Item>,
    },
    Usage {
        usage: Usage,
    },
    ResponseCompleted {
        response: CanonicalResponse,
    },
    Error {
        code: Option<String>,
        message: String,
        error_type: Option<String>,
    },
    Extension {
        kind: String,
        payload: Box<RawValue>,
    },
}

#[derive(Debug, Clone)]
pub struct CanonicalStreamEvent {
    pub event: StreamEvent,
    pub extensions: Extensions,
}
