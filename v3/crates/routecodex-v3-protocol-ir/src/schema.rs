use crate::types::NodeKind;

/// Core fields every protocol adapter must classify for each IR node.
#[derive(Debug, Clone, Copy)]
pub struct NodeSchema {
    pub node: NodeKind,
    pub fields: &'static [&'static str],
}

pub const SCHEMA_NODES: &[NodeSchema] = &[
    NodeSchema {
        node: NodeKind::Request,
        fields: &[
            "model",
            "items",
            "tools",
            "tool_choice",
            "sampling",
            "reasoning",
            "response_format",
            "stream",
            "metadata",
        ],
    },
    NodeSchema {
        node: NodeKind::Response,
        fields: &["id", "model", "status", "items", "finish", "usage"],
    },
    NodeSchema {
        node: NodeKind::Message,
        fields: &["role", "content", "name"],
    },
    NodeSchema {
        node: NodeKind::ContentPart,
        fields: &["kind", "text", "url", "data", "media_type"],
    },
    NodeSchema {
        node: NodeKind::ToolDeclaration,
        fields: &["kind", "name", "description", "payload"],
    },
    NodeSchema {
        node: NodeKind::ToolCall,
        fields: &["kind", "id", "name", "namespace", "arguments"],
    },
    NodeSchema {
        node: NodeKind::ToolResult,
        fields: &["kind", "call_id", "name", "content", "is_error"],
    },
    NodeSchema {
        node: NodeKind::Reasoning,
        fields: &["id", "summary", "content", "encrypted_content", "opaque"],
    },
    NodeSchema {
        node: NodeKind::Sampling,
        fields: &[
            "temperature",
            "top_p",
            "top_k",
            "max_output_tokens",
            "stop",
            "seed",
        ],
    },
    NodeSchema {
        node: NodeKind::ReasoningConfig,
        fields: &["effort", "max_tokens", "summary"],
    },
    NodeSchema {
        node: NodeKind::ToolChoice,
        fields: &["mode", "name", "namespace"],
    },
    NodeSchema {
        node: NodeKind::Usage,
        fields: &[
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "reasoning_tokens",
            "cached_input_tokens",
        ],
    },
    NodeSchema {
        node: NodeKind::StreamEvent,
        fields: &[
            "kind",
            "id",
            "model",
            "index",
            "part_index",
            "delta",
            "call_id",
            "name",
            "arguments_delta",
            "item",
            "usage",
            "response",
            "finish",
            "code",
            "message",
            "error_type",
        ],
    },
];

pub fn schema_for(node: NodeKind) -> Option<&'static NodeSchema> {
    SCHEMA_NODES.iter().find(|entry| entry.node == node)
}

pub fn field_is_declared(node: NodeKind, field: &str) -> bool {
    schema_for(node)
        .map(|schema| schema.fields.contains(&field))
        .unwrap_or(false)
}
