use super::*;

// @table:decisions object=AnthropicReasoningExtensionBlockFields module=anthropic-codec
const ANTHROPIC_REASONING_EXTENSION_BLOCK_FIELDS: &[(&str, bool)] =
    &[("signature", true), ("data", true)];

pub(super) fn chat_message_reasoning_as_anthropic_content(
    object: &Map<String, Value>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let reasoning_content = match object.get("reasoning_content") {
        Some(Value::String(value)) => value.as_str(),
        Some(Value::Null) | None => "",
        Some(_) => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "reasoning_content",
            })
        }
    };
    let extension = object
        .get("routecodex_chat_extension")
        .and_then(Value::as_object);
    if let Some(blocks) =
        extension.and_then(|extension| extension.get(ANTHROPIC_REASONING_BLOCKS_EXTENSION))
    {
        let blocks = blocks
            .as_array()
            .ok_or(V3AnthropicCodecError::MalformedField {
                field: "anthropic_reasoning_blocks",
            })?;
        let mut output = Vec::new();
        for block in blocks {
            output.extend(project_chat_reasoning_block_record(block)?);
        }
        return Ok(output);
    }
    let anthropic_reasoning = extension
        .and_then(|extension| extension.get(ANTHROPIC_REASONING_EXTENSION))
        .and_then(Value::as_object);
    let encrypted_content = extension
        .and_then(|extension| extension.get("responses_reasoning_encrypted_content"))
        .and_then(Value::as_str);
    project_chat_reasoning_block(
        reasoning_content,
        encrypted_content,
        anthropic_reasoning
            .and_then(|extension| extension.get("type"))
            .and_then(Value::as_str),
        anthropic_reasoning,
    )
}

fn project_chat_reasoning_block_record(value: &Value) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let record = value
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "anthropic_reasoning_blocks",
        })?;
    let reasoning_content = record
        .get("reasoning_content")
        .and_then(Value::as_str)
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "anthropic_reasoning_blocks.reasoning_content",
        })?;
    let encrypted_content = match record.get("encrypted_content") {
        Some(Value::String(value)) => Some(value.as_str()),
        Some(Value::Null) | None => None,
        Some(_) => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "anthropic_reasoning_blocks.encrypted_content",
            })
        }
    };
    let anthropic_reasoning = record
        .get(ANTHROPIC_REASONING_EXTENSION)
        .map(|value| {
            value
                .as_object()
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "anthropic_reasoning_blocks.anthropic_reasoning",
                })
        })
        .transpose()?;
    let native_type = record
        .get("type")
        .map(|value| {
            value
                .as_str()
                .filter(|value| {
                    super::in_anthropic_set(super::ANTHROPIC_REASONING_BLOCK_TYPES, value)
                })
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "anthropic_reasoning_blocks.type",
                })
        })
        .transpose()?
        .or_else(|| {
            anthropic_reasoning
                .and_then(|extension| extension.get("type"))
                .and_then(Value::as_str)
        });
    project_chat_reasoning_block(
        reasoning_content,
        encrypted_content,
        native_type,
        anthropic_reasoning,
    )
}

fn project_chat_reasoning_block(
    reasoning_content: &str,
    encrypted_content: Option<&str>,
    block_type: Option<&str>,
    anthropic_reasoning: Option<&Map<String, Value>>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    if block_type == Some("redacted_thinking") {
        let data = encrypted_content.filter(|value| !value.is_empty()).ok_or(
            V3AnthropicCodecError::MalformedField {
                field: "anthropic_reasoning_blocks.encrypted_content",
            },
        )?;
        let mut block = Map::from_iter([
            (
                "type".to_string(),
                Value::String("redacted_thinking".to_string()),
            ),
            ("data".to_string(), Value::String(data.to_string())),
        ]);
        if let Some(anthropic_reasoning) = anthropic_reasoning {
            restore_anthropic_reasoning_extension(anthropic_reasoning, &mut block);
        }
        return Ok(vec![Value::Object(block)]);
    }
    if reasoning_content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut block = Map::from_iter([
        ("type".to_string(), Value::String("thinking".to_string())),
        (
            "thinking".to_string(),
            Value::String(reasoning_content.to_string()),
        ),
    ]);
    if let Some(signature) = encrypted_content {
        block.insert(
            "signature".to_string(),
            Value::String(signature.to_string()),
        );
    }
    if let Some(anthropic_reasoning) = anthropic_reasoning {
        restore_anthropic_reasoning_extension(anthropic_reasoning, &mut block);
    }
    Ok(vec![Value::Object(block)])
}

pub(crate) fn project_v3_responses_reasoning_item_as_anthropic_content(
    item: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let object = item
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "reasoning item",
        })?;
    let content_text =
        responses_reasoning_text_entries(object.get("content"), &["reasoning_text"])?;
    let summary_text = responses_reasoning_text_entries(object.get("summary"), &["summary_text"])?;
    let encrypted_content = match object.get("encrypted_content") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let value = value
                .as_str()
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "reasoning item",
                })?;
            if value.trim().is_empty() {
                return Err(V3AnthropicCodecError::MalformedField {
                    field: "reasoning item",
                });
            }
            Some(value)
        }
    };
    enum Projection {
        Content,
        Summary,
        Identical,
        Redacted,
        Reject,
    }
    use Projection::*;
    type ReasoningRule = ((bool, bool, bool), Option<bool>, Projection);

    // @table:decisions object=ResponsesReasoningProjection module=anthropic
    // Compare original entries before trimming or joining can hide a difference.
    // (has content, has summary, identical entries), optional signature presence, plan.
    const RULES: &[ReasoningRule] = &[
        ((false, false, true), Some(false), Reject),
        ((false, false, true), Some(true), Redacted),
        ((true, false, false), None, Content),
        ((false, true, false), None, Summary),
        ((true, true, true), None, Identical),
        ((true, true, false), None, Reject),
    ];
    let key = (
        !content_text.is_empty(),
        !summary_text.is_empty(),
        content_text == summary_text,
    );
    let (_, _, plan) = routecodex_v3_config::table_fsm::find_rule(RULES, |(facts, signed, _)| {
        *facts == key && signed.is_none_or(|present| present == encrypted_content.is_some())
    })
    .expect("unambiguous Anthropic reasoning projection")
    .expect("complete Anthropic reasoning projection");
    let malformed = V3AnthropicCodecError::MalformedField {
        field: "reasoning item",
    };
    let mut block = Map::new();
    let single_text = |parts: Vec<&str>| {
        parts
            .into_iter()
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let thinking = match plan {
        Content => Some(single_text(content_text)),
        Summary => Some(single_text(summary_text)),
        Identical => Some(content_text.join("\n\n")),
        Redacted => {
            block.insert("type".into(), Value::String("redacted_thinking".into()));
            block.insert(
                "data".into(),
                Value::String(encrypted_content.ok_or(malformed)?.into()),
            );
            None
        }
        Reject => return Err(malformed),
    };
    if let Some(text) = thinking {
        block.insert("type".into(), Value::String("thinking".into()));
        block.insert("thinking".into(), Value::String(text));
        if let Some(signature) = encrypted_content {
            block.insert("signature".into(), Value::String(signature.into()));
        }
    }
    restore_anthropic_reasoning_extensions(object, &mut block);
    Ok(Value::Object(block))
}

pub(super) fn restore_anthropic_reasoning_extensions(
    item: &Map<String, Value>,
    block: &mut Map<String, Value>,
) {
    let Some(extension) = item
        .get("routecodex_chat_extension")
        .and_then(Value::as_object)
        .and_then(|extension| extension.get(ANTHROPIC_REASONING_EXTENSION))
        .and_then(Value::as_object)
    else {
        return;
    };
    restore_anthropic_reasoning_extension(extension, block);
}

fn restore_anthropic_reasoning_extension(
    extension: &Map<String, Value>,
    block: &mut Map<String, Value>,
) {
    let same_block_type =
        extension.get("type").and_then(Value::as_str) == block.get("type").and_then(Value::as_str);
    for (key, value) in extension {
        if key == "type"
            || (super::in_anthropic_set(ANTHROPIC_REASONING_EXTENSION_BLOCK_FIELDS, key.as_str())
                && !same_block_type)
        {
            continue;
        }
        block.entry(key.clone()).or_insert_with(|| value.clone());
    }
}

fn responses_reasoning_text_entries<'a>(
    value: Option<&'a Value>,
    accepted_types: &[&str],
) -> Result<Vec<&'a str>, V3AnthropicCodecError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let entries = value
        .as_array()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "reasoning item",
        })?;
    let mut text = Vec::new();
    for entry in entries {
        let object = entry
            .as_object()
            .ok_or(V3AnthropicCodecError::MalformedField {
                field: "reasoning item",
            })?;
        if !accepted_types
            .iter()
            .any(|accepted| object.get("type").and_then(Value::as_str) == Some(*accepted))
        {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "reasoning item",
            });
        }
        let value = object
            .get("text")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or(V3AnthropicCodecError::MalformedField {
                field: "reasoning item",
            })?;
        text.push(value);
    }
    Ok(text)
}
