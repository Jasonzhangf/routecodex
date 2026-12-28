use crate::wire::Extensions;
use serde_json::value::RawValue;

macro_rules! ir_string_enum {
    ($(#[$meta:meta])* $vis:vis enum $name:ident { $($variant:ident => $wire:literal,)* @other $other:ident(String) }) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        $(#[$meta])*
        $vis enum $name {
            $($variant,)*
            $other(String),
        }

        impl $name {
            pub fn from_ir_name(value: &str) -> Self {
                match value {
                    $($wire => Self::$variant,)*
                    other => Self::$other(other.to_owned()),
                }
            }

            pub fn as_ir_name(&self) -> &str {
                match self {
                    $(Self::$variant => $wire,)*
                    Self::$other(value) => value,
                }
            }
        }
    };
}

ir_string_enum! {
    pub enum Role {
        System => "system",
        Developer => "developer",
        User => "user",
        Assistant => "assistant",
        Tool => "tool",
        @other Other(String)
    }
}

ir_string_enum! {
    pub enum FinishReason {
        Stop => "stop",
        Length => "length",
        ToolCalls => "tool_calls",
        ContentFilter => "content_filter",
        @other Other(String)
    }
}

ir_string_enum! {
    pub enum ResponseStatus {
        Queued => "queued",
        InProgress => "in_progress",
        Completed => "completed",
        Incomplete => "incomplete",
        Failed => "failed",
        Cancelled => "cancelled",
        @other Other(String)
    }
}

ir_string_enum! {
    pub enum ContentPartKind {
        Text => "text",
        Image => "image",
        Audio => "audio",
        File => "file",
        Refusal => "refusal",
        @other Other(String)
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

ir_string_enum! {
    pub enum ToolChoiceMode {
        Auto => "auto",
        None => "none",
        Required => "required",
        Named => "named",
        @other Other(String)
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
    pub content_was_null: bool,
    pub name: Option<String>,
    pub extensions: Extensions,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            role: Role::User,
            content: Vec::new(),
            content_was_null: false,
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
    Text {
        extensions: Extensions,
    },
    JsonObject {
        extensions: Extensions,
    },
    JsonSchema {
        name: Option<String>,
        description: Option<String>,
        schema: Box<RawValue>,
        strict: Option<bool>,
        extensions: Extensions,
        schema_extensions: Extensions,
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
    pub stream: Option<bool>,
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
    /// Whether the source wire carried an explicit status value.
    pub status_present: bool,
    pub items: Vec<Item>,
    /// Whether the source wire carried the response items field even when empty.
    pub items_present: bool,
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
            status_present: true,
            items: Vec::new(),
            items_present: false,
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
