// @chip:circuit-pure
//! 4-protocol multi-part projection and historical image placeholder projection.

use crate::chat_settle::insert_if_present;
use crate::content_parts::{is_image_part, CanonicalImage, CanonicalPart};
use crate::proto_tables::WireProtocol;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

/// Text placeholder replacing historical image parts during non-vision fallback.
pub const HISTORICAL_IMAGE_PLACEHOLDER: &str = "[historical image omitted]";

fn project_img_chat(img: &CanonicalImage) -> Value {
    let mut inner = Map::new();
    inner.insert("url".to_owned(), json!(img.url));
    insert_if_present(&mut inner, "detail", img.detail.clone());
    json!({ "type": "image_url", "image_url": Value::Object(inner) })
}

fn project_img_responses(img: &CanonicalImage) -> Value {
    let mut out = Map::new();
    out.insert("type".to_owned(), json!("input_image"));
    out.insert("image_url".to_owned(), json!(img.url));
    insert_if_present(&mut out, "detail", img.detail.clone());
    Value::Object(out)
}

fn project_img_anthropic(img: &CanonicalImage) -> Value {
    let mime = img.mime_type.as_deref().unwrap_or("image/png");
    let source = img
        .base64_data
        .as_deref()
        .map(|data| json!({ "type": "base64", "media_type": mime, "data": data }))
        .unwrap_or_else(|| json!({ "type": "url", "url": img.url }));
    json!({ "type": "image", "source": source })
}

fn project_img_gemini(img: &CanonicalImage) -> Value {
    let mime = img.mime_type.as_deref().unwrap_or("image/png");
    img.base64_data
        .as_deref()
        .map(|data| json!({ "inlineData": { "mimeType": mime, "data": data } }))
        .unwrap_or_else(|| json!({ "fileData": { "fileUri": img.url, "mimeType": mime } }))
}

fn map_part(
    part: &CanonicalPart,
    on_text: fn(&str) -> Value,
    on_img: fn(&CanonicalImage) -> Value,
    on_refusal: fn(&str) -> Value,
) -> Value {
    part.text
        .as_deref()
        .map(on_text)
        .or_else(|| part.image.as_ref().map(on_img))
        .or_else(|| part.refusal.as_deref().map(on_refusal))
        .unwrap_or(Value::Null)
}

type PartSpec = (fn(&str) -> Value, fn(&CanonicalImage) -> Value, fn(&str) -> Value);

const PART_PROJECTORS: &[(WireProtocol, PartSpec)] = &[
    (
        WireProtocol::OpenAiChat,
        (
            |t| json!({ "type": "text", "text": t }),
            project_img_chat,
            |r| json!({ "type": "text", "text": r }),
        ),
    ),
    (
        WireProtocol::OpenAiResponses,
        (
            |t| json!({ "type": "input_text", "text": t }),
            project_img_responses,
            |r| json!({ "type": "refusal", "refusal": r }),
        ),
    ),
    (
        WireProtocol::AnthropicMessages,
        (
            |t| json!({ "type": "text", "text": t }),
            project_img_anthropic,
            |r| json!({ "type": "text", "text": r }),
        ),
    ),
    (
        WireProtocol::GeminiChat,
        (
            |t| json!({ "text": t }),
            project_img_gemini,
            |r| json!({ "text": r }),
        ),
    ),
];

/// Project canonical parts into the target wire protocol via `PART_PROJECTORS`.
pub(crate) fn project_parts(parts: &[CanonicalPart], target: WireProtocol) -> Vec<Value> {
    let spec = lut::lookup_unique(PART_PROJECTORS, |(p, _)| cmp::eq(*p, target))
        .map(|(_, s)| *s)
        .unwrap_or((
            |t| json!({ "type": "text", "text": t }),
            project_img_chat,
            |r| json!({ "type": "text", "text": r }),
        ));
    parts
        .iter()
        .map(|p| map_part(p, spec.0, spec.1, spec.2))
        .collect()
}

fn placeholder_for_part(part: &Value, gemini_shape: bool) -> Value {
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    let is_gemini_img = logic::or3(
        gemini_shape,
        part.get("inlineData").is_some(),
        part.get("inline_data").is_some(),
    );
    let is_input_img = cmp::eq(kind, "input_image");
    mux::mux2_owned(
        is_gemini_img,
        json!({ "text": HISTORICAL_IMAGE_PLACEHOLDER }),
        mux::mux2_owned(
            is_input_img,
            json!({ "type": "input_text", "text": HISTORICAL_IMAGE_PLACEHOLDER }),
            json!({ "type": "text", "text": HISTORICAL_IMAGE_PLACEHOLDER }),
        ),
    )
}

fn replace_nested_content(part: &Value, gemini_shape: bool) -> Value {
    let mut cloned = part.clone();
    cloned.get_mut("content").into_iter().for_each(|c| {
        c.as_array()
            .map(|a| replace_images_in_array(a, gemini_shape))
            .into_iter()
            .for_each(|v| *c = v);
    });
    cloned
}

fn replace_images_in_array(arr: &[Value], gemini_shape: bool) -> Value {
    let items: Vec<Value> = arr
        .iter()
        .map(|part| {
            let replaced = mux::gate_opt(is_image_part(part), ())
                .map(|()| placeholder_for_part(part, gemini_shape));
            let nested = mux::gate_opt(logic::not(is_image_part(part)), ())
                .map(|()| replace_nested_content(part, gemini_shape));
            replaced.or(nested).unwrap_or_else(|| part.clone())
        })
        .collect();
    Value::Array(items)
}

/// Replace historical image parts (`image_url`, `input_image`, `image`, `inlineData`)
/// with the deterministic text placeholder `[historical image omitted]`.
pub fn project_history_images_to_text(body: &Value) -> Value {
    let mut out = body.clone();
    out.as_object_mut().into_iter().for_each(|obj| {
        obj.get_mut("messages")
            .and_then(Value::as_array_mut)
            .into_iter()
            .for_each(|msgs| {
                msgs.iter_mut().for_each(|m| {
                    m.get_mut("content").into_iter().for_each(|c| {
                        c.as_array()
                            .map(|arr| replace_images_in_array(arr, false))
                            .into_iter()
                            .for_each(|v| *c = v);
                    });
                });
            });
        obj.get_mut("input").into_iter().for_each(|inp| {
            inp.as_array()
                .map(|items| {
                    let mapped: Vec<Value> = items
                        .iter()
                        .map(|item| {
                            let direct = mux::gate_opt(is_image_part(item), ())
                                .map(|()| placeholder_for_part(item, false));
                            let container = mux::gate_opt(logic::not(is_image_part(item)), ())
                                .map(|()| replace_nested_content(item, false));
                            direct.or(container).unwrap_or_else(|| item.clone())
                        })
                        .collect();
                    Value::Array(mapped)
                })
                .into_iter()
                .for_each(|v| *inp = v);
        });
        obj.get_mut("contents")
            .and_then(Value::as_array_mut)
            .into_iter()
            .for_each(|contents| {
                contents.iter_mut().for_each(|c| {
                    c.get_mut("parts").into_iter().for_each(|p| {
                        p.as_array()
                            .map(|arr| replace_images_in_array(arr, true))
                            .into_iter()
                            .for_each(|v| *p = v);
                    });
                });
            });
    });
    out
}
