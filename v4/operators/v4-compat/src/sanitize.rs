// @chip:circuit-pure
//! Lossless outbound request sanitization for foreign encrypted content and
//! Responses function tool schema canonicalization.

use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Map, Value};

fn is_item_type(obj: &Map<String, Value>, expected: &str) -> bool {
    cmp::eq(
        obj.get("type").and_then(Value::as_str).map(str::trim),
        Some(expected),
    )
}

fn trimmed_non_empty<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| logic::not(value.is_empty()))
}

fn is_encrypted_content_part(part: &Value) -> bool {
    part.as_object()
        .is_some_and(|obj| is_item_type(obj, "encrypted_content"))
}

fn strip_reasoning_cipher(mut obj: Map<String, Value>) -> Map<String, Value> {
    let should_remove = is_item_type(&obj, "reasoning");
    mux::gate_opt(should_remove, ()).into_iter().for_each(|()| {
        obj.remove("encrypted_content");
    });
    obj
}

fn strip_agent_message_cipher_parts(
    mut obj: Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let is_agent = is_item_type(&obj, "agent_message");
    let next_content = mux::gate_opt(is_agent, ())
        .and_then(|()| obj.get("content").and_then(Value::as_array))
        .map(|parts| {
            let total = parts.len();
            let retained: Vec<Value> = parts
                .iter()
                .filter(|part| logic::not(is_encrypted_content_part(part)))
                .cloned()
                .collect();
            let removed = total.saturating_sub(retained.len());
            let has_removed = logic::not(cmp::eq(removed, 0usize));
            let cipher_only = logic::and(has_removed, retained.is_empty());
            mux::require(logic::not(cipher_only), "COMPAT_INCOMPATIBLE_CIPHER_ONLY")
                .map_err(str::to_owned)
                .map(|()| mux::gate_opt(has_removed, retained))
        })
        .transpose()?
        .flatten();
    next_content.into_iter().for_each(|retained| {
        obj.insert("content".to_owned(), Value::Array(retained));
    });
    Ok(obj)
}

fn sanitize_input_item(
    item: Value,
    strip_agent_message_cipher: bool,
) -> Result<Value, String> {
    let Some(obj) = item.as_object().cloned() else {
        return Ok(item);
    };
    let after_reasoning = strip_reasoning_cipher(obj);
    let after_agent = mux::mux_opt_lazy(
        mux::gate_opt(strip_agent_message_cipher, ()),
        |()| strip_agent_message_cipher_parts(after_reasoning.clone()),
        || Ok(after_reasoning.clone()),
    )?;
    Ok(Value::Object(after_agent))
}

/// Remove foreign `encrypted_content` payloads from Responses `input[]`.
///
/// - Always removes `"encrypted_content"` from `input[]` objects with
///   `"type" == "reasoning"`.
/// - When `strip_agent_message_cipher` is `true`, removes `content[]` parts with
///   `"type" == "encrypted_content"` from `input[]` objects with
///   `"type" == "agent_message"`.
/// - Returns `Err("COMPAT_INCOMPATIBLE_CIPHER_ONLY")` when stripping leaves an
///   `agent_message`'s `content[]` empty after removing at least one encrypted
///   part.
pub fn strip_foreign_encrypted_content(
    body: Value,
    strip_agent_message_cipher: bool,
) -> Result<Value, String> {
    let Some(mut root) = body.as_object().cloned() else {
        return Ok(body);
    };
    let next_input = root
        .remove("input")
        .map(|input_val| {
            input_val
                .as_array()
                .cloned()
                .map(|items| {
                    items
                        .into_iter()
                        .try_fold(Vec::new(), |mut acc, item| {
                            let sanitized = sanitize_input_item(item, strip_agent_message_cipher)?;
                            acc.push(sanitized);
                            Ok::<Vec<Value>, String>(acc)
                        })
                        .map(Value::Array)
                })
                .transpose()
                .map(|opt| opt.unwrap_or(input_val))
        })
        .transpose()?;
    next_input.into_iter().for_each(|val| {
        root.insert("input".to_owned(), val);
    });
    Ok(Value::Object(root))
}

fn normalize_responses_tool_parameters(raw: Option<&Value>) -> Value {
    let candidate = mux::mux_opt(raw.cloned(), Value::Null);
    let parsed_opt = candidate
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let parsed = mux::mux_opt(parsed_opt, candidate);
    mux::mux2_owned(
        parsed.is_object(),
        parsed,
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": true
        }),
    )
}

fn normalize_tool_entry(entry: Value) -> Value {
    let flattened = entry.as_object().and_then(|tool_obj| {
        let is_fn = is_item_type(tool_obj, "function");
        let fn_obj = mux::gate_opt(is_fn, ())
            .and_then(|()| tool_obj.get("function").and_then(Value::as_object))?;
        let name = trimmed_non_empty(tool_obj, "name")
            .or_else(|| trimmed_non_empty(fn_obj, "name"))?;
        let mut normalized = Map::new();
        normalized.insert("type".to_owned(), Value::String("function".to_owned()));
        normalized.insert("name".to_owned(), Value::String(name.to_owned()));
        let description = trimmed_non_empty(tool_obj, "description")
            .or_else(|| trimmed_non_empty(fn_obj, "description"));
        description.into_iter().for_each(|desc| {
            normalized.insert("description".to_owned(), Value::String(desc.to_owned()));
        });
        let raw_params = tool_obj.get("parameters").or_else(|| fn_obj.get("parameters"));
        normalized.insert(
            "parameters".to_owned(),
            normalize_responses_tool_parameters(raw_params),
        );
        let strict = tool_obj.get("strict").or_else(|| fn_obj.get("strict"));
        strict.into_iter().for_each(|flag| {
            normalized.insert("strict".to_owned(), flag.clone());
        });
        Some(Value::Object(normalized))
    });
    flattened.unwrap_or(entry)
}

/// Flatten nested Chat-style function tools in `body.tools[]` into canonical
/// Responses wire shape `{"type":"function","name",...}`.
///
/// Outer `description`/`parameters`/`strict` take precedence when present,
/// falling back to nested `function.*`. Non-function tools and already-flat
/// function tools are preserved losslessly.
pub fn normalize_responses_function_tools(body: Value) -> Value {
    let Some(mut root) = body.as_object().cloned() else {
        return body;
    };
    let next_tools = root.get("tools").and_then(Value::as_array).map(|tools| {
        Value::Array(tools.iter().cloned().map(normalize_tool_entry).collect())
    });
    next_tools.into_iter().for_each(|val| {
        root.insert("tools".to_owned(), val);
    });
    Value::Object(root)
}
