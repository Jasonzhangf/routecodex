use super::*;

pub fn rewrite_v3_responses_sse_content(
    mut item: V3ResponsesSseOutputItem,
    rewrite: V3ResponsesSseContentRewrite,
) -> Result<V3ResponsesSseOutputItem, V3ResponsesSseTreeError> {
    let compatible = matches!(
        (&rewrite, item.kind),
        (
            V3ResponsesSseContentRewrite::Text(_),
            V3ResponsesSseOutputItemKind::OutputText
        ) | (
            V3ResponsesSseContentRewrite::Text(_),
            V3ResponsesSseOutputItemKind::Message
        ) | (
            V3ResponsesSseContentRewrite::Refusal(_),
            V3ResponsesSseOutputItemKind::Message
        ) | (
            V3ResponsesSseContentRewrite::Reasoning(_),
            V3ResponsesSseOutputItemKind::Reasoning
        ) | (
            V3ResponsesSseContentRewrite::FunctionArguments(_),
            V3ResponsesSseOutputItemKind::FunctionCall,
        ) | (
            V3ResponsesSseContentRewrite::CustomToolInput(_),
            V3ResponsesSseOutputItemKind::CustomToolCall,
        )
    );
    if !compatible {
        let content = match rewrite {
            V3ResponsesSseContentRewrite::Text(_) | V3ResponsesSseContentRewrite::Refusal(_) => {
                "message"
            }
            V3ResponsesSseContentRewrite::Reasoning(_) => "reasoning",
            V3ResponsesSseContentRewrite::FunctionArguments(_) => "function_call",
            V3ResponsesSseContentRewrite::CustomToolInput(_) => "custom_tool_call",
        };
        return Err(V3ResponsesSseTreeError::IncompatibleContentRewrite {
            content: content.to_owned(),
            item_type: item.kind.to_string(),
        });
    }
    item.rewritten_content = Some(match rewrite {
        V3ResponsesSseContentRewrite::Text(value)
        | V3ResponsesSseContentRewrite::Refusal(value)
        | V3ResponsesSseContentRewrite::Reasoning(value)
        | V3ResponsesSseContentRewrite::FunctionArguments(value)
        | V3ResponsesSseContentRewrite::CustomToolInput(value) => value,
    });
    Ok(item)
}

pub fn project_v3_responses_sse_event_json(semantic: &V3ResponsesSseSemanticObject) -> Value {
    semantic.to_normalized_value()
}
