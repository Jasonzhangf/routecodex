//! Gemini provider response -> Responses canonical response projection.
//!
//! Terminal reason classification stays supplied by the caller; this module owns
//! the canonical response assembly, candidate outcomes, output items and usage
//! projection inside the unified protocol IR crate.

use serde_json::{json, Value};

const GEMINI_USAGE_FIELDS: &[(&str, &str, Option<&str>)] = &[
    ("promptTokenCount", "input_tokens", Some("prompt_tokens")),
    (
        "candidatesTokenCount",
        "output_tokens",
        Some("completion_tokens"),
    ),
    ("totalTokenCount", "total_tokens", None),
];

pub fn project_gemini_response(
    payload: &Value,
    request_id: &str,
    candidates: &[Value],
    finish_reason: &str,
    incomplete_reason: Option<&str>,
) -> Result<Value, String> {
    let response_id = match payload.get("responseId").and_then(Value::as_str) {
        Some(id) => id.to_string(),
        None => format!("resp_{request_id}"),
    };
    let object = payload
        .as_object()
        .ok_or("Gemini response requires an object")?;
    let mut output = object.clone();
    output.remove("candidates");
    output.remove("usageMetadata");
    output.insert("object".into(), Value::String("response".into()));
    output.insert("id".into(), Value::String(response_id.clone()));
    let (output_items, candidate_outcomes) =
        project_gemini_response_output(candidates, &response_id)?;
    output.insert("output".into(), output_items);
    output.insert("gemini_candidate_outcomes".into(), candidate_outcomes);
    output.insert("finishReason".into(), json!(finish_reason));
    match incomplete_reason {
        Some(reason) => {
            output.insert("status".into(), json!("incomplete"));
            output.insert("incomplete_details".into(), json!({"reason": reason}));
        }
        None => {
            output.insert("status".into(), json!("completed"));
        }
    }
    if let Some(usage) = payload.get("usageMetadata") {
        let mut canonical_usage = (*usage).clone();
        for &(source, target, _) in GEMINI_USAGE_FIELDS {
            if let Some(value) = usage.get(source) {
                canonical_usage[target] = value.clone();
            }
        }
        output.insert("usage".into(), canonical_usage);
    }
    Ok(Value::Object(output))
}

fn project_gemini_response_output(
    candidates: &[Value],
    response_id: &str,
) -> Result<(Value, Value), String> {
    let mut output_items = Vec::new();
    let mut outcomes = Vec::new();
    for (candidate_index, candidate) in candidates.iter().enumerate() {
        let output_start = output_items.len();
        for (part_index, part) in candidate
            .pointer("/content/parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(call) = part.get("functionCall") {
                let mut item = call.clone();
                let item_row = item
                    .as_object_mut()
                    .ok_or("Gemini functionCall requires an object")?;
                let arguments = item_row.remove("args").unwrap_or_else(|| json!({}));
                item_row.insert(
                    "arguments".into(),
                    match arguments {
                        Value::String(text) => Value::String(text),
                        value => Value::String(
                            serde_json::to_string(&value).map_err(|error| error.to_string())?,
                        ),
                    },
                );
                let id = item_row.get("id").cloned().unwrap_or_else(|| {
                    json!(format!("{response_id}_call_{candidate_index}_{part_index}"))
                });
                item_row.insert("call_id".into(), id);
                item_row.insert("type".into(), json!("function_call"));
                if let Some(signature) = part.get("thoughtSignature") {
                    item_row.insert("thought_signature".into(), signature.clone());
                }
                output_items.push(item);
            } else if part.get("text").is_some() {
                let mut content = part.clone();
                content["type"] = json!("output_text");
                output_items.push(json!({"type":"message","role":"assistant","content":[content]}));
            } else {
                output_items.push(json!({"type":"message","role":"assistant","content":[part]}));
            }
        }
        let mut outcome = candidate
            .as_object()
            .cloned()
            .ok_or("Gemini candidate requires an object")?;
        if let Some(content) = outcome.get_mut("content").and_then(Value::as_object_mut) {
            content.remove("parts");
            if content.is_empty() {
                outcome.remove("content");
            }
        }
        let index = outcome
            .get("index")
            .cloned()
            .unwrap_or_else(|| json!(candidate_index));
        outcome.insert("candidate_index".into(), index);
        outcome.insert(
            "output_indices".into(),
            json!((output_start..output_items.len()).collect::<Vec<_>>()),
        );
        outcomes.push(Value::Object(outcome));
    }
    Ok((Value::Array(output_items), Value::Array(outcomes)))
}
