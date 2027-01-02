// @chip:circuit-pure
//! Pure multi-part content normalization and reasoning extraction.

use crate::chat_settle::is_non_empty_str;
use crate::proto_tables::json_str_or_empty;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Value};

/// Normalized image attachment portable across all 4 wire protocols.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CanonicalImage {
    pub(crate) url: String,
    pub(crate) mime_type: Option<String>,
    pub(crate) base64_data: Option<String>,
    pub(crate) detail: Option<Value>,
}

/// Normalized content part portable across Chat, Responses, Anthropic, and Gemini.
/// Pure product-type representation avoiding any branchy enum destructuring.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CanonicalPart {
    pub(crate) text: Option<String>,
    pub(crate) image: Option<CanonicalImage>,
    pub(crate) refusal: Option<String>,
}

impl CanonicalPart {
    pub(crate) fn text(value: String) -> Self {
        Self {
            text: Some(value),
            image: None,
            refusal: None,
        }
    }

    pub(crate) fn image(value: CanonicalImage) -> Self {
        Self {
            text: None,
            image: Some(value),
            refusal: None,
        }
    }

    pub(crate) fn refusal(value: String) -> Self {
        Self {
            text: None,
            image: None,
            refusal: Some(value),
        }
    }
}

/// Return true when a content part represents reasoning/thinking rather than visible output.
pub(crate) fn is_thought_or_reasoning_part(part: &Value) -> bool {
    let thought_flag = part
        .get("thought")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    let is_reason_type = logic::or4(
        cmp::eq(kind, "thinking"),
        cmp::eq(kind, "redacted_thinking"),
        cmp::eq(kind, "reasoning"),
        cmp::eq(kind, "reasoning_text"),
    );
    logic::or(thought_flag, is_reason_type)
}

/// Return true when a JSON part carries an image attachment in any supported dialect.
pub(crate) fn is_image_part(part: &Value) -> bool {
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    let by_type = logic::or3(
        cmp::eq(kind, "image_url"),
        cmp::eq(kind, "input_image"),
        cmp::eq(kind, "image"),
    );
    let by_gemini = logic::or3(
        part.get("inlineData").is_some(),
        part.get("inline_data").is_some(),
        part.get("fileData").is_some(),
    );
    logic::or(by_type, by_gemini)
}

fn parse_data_uri(url: &str) -> (Option<String>, Option<String>) {
    let parsed = url
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .filter(|(mime, data)| logic::and(is_non_empty_str(mime), is_non_empty_str(data)));
    (
        parsed.map(|(mime, _)| mime.to_owned()),
        parsed.map(|(_, data)| data.to_owned()),
    )
}

fn build_data_uri(mime: &str, data: &str) -> String {
    format!("data:{mime};base64,{data}")
}

fn parse_image_from_part(part: &Value) -> Option<CanonicalImage> {
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    let detail = part
        .get("detail")
        .or_else(|| part.get("image_url").and_then(|v| v.get("detail")))
        .cloned();

    let from_openai = mux::gate_opt(
        logic::or(cmp::eq(kind, "image_url"), cmp::eq(kind, "input_image")),
        (),
    )
    .and_then(|_| part.get("image_url"))
    .and_then(|v| {
        let s = v.as_str().or_else(|| v.get("url").and_then(Value::as_str))?;
        let (mime_type, base64_data) = parse_data_uri(s);
        Some(CanonicalImage {
            url: s.to_owned(),
            mime_type,
            base64_data,
            detail: detail.clone(),
        })
    });

    let from_anthropic = mux::gate_opt(cmp::eq(kind, "image"), ())
        .and_then(|_| part.get("source"))
        .and_then(|src| {
            let src_type = src.get("type").and_then(Value::as_str).unwrap_or("base64");
            let b64 = mux::gate_opt(cmp::eq(src_type, "base64"), ()).and_then(|_| {
                let mime = src
                    .get("media_type")
                    .and_then(Value::as_str)
                    .unwrap_or("image/png");
                let data = src.get("data").and_then(Value::as_str)?;
                Some(CanonicalImage {
                    url: build_data_uri(mime, data),
                    mime_type: Some(mime.to_owned()),
                    base64_data: Some(data.to_owned()),
                    detail: detail.clone(),
                })
            });
            let url_img = mux::gate_opt(cmp::eq(src_type, "url"), ()).and_then(|_| {
                let url = src.get("url").and_then(Value::as_str)?;
                Some(CanonicalImage {
                    url: url.to_owned(),
                    mime_type: None,
                    base64_data: None,
                    detail: detail.clone(),
                })
            });
            b64.or(url_img)
        });

    let from_gemini_inline = part
        .get("inlineData")
        .or_else(|| part.get("inline_data"))
        .and_then(|d| {
            let mime = d
                .get("mimeType")
                .or_else(|| d.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            let data = d.get("data").and_then(Value::as_str)?;
            Some(CanonicalImage {
                url: build_data_uri(mime, data),
                mime_type: Some(mime.to_owned()),
                base64_data: Some(data.to_owned()),
                detail: None,
            })
        });

    let from_gemini_file = part.get("fileData").and_then(|f| {
        let uri = f.get("fileUri").and_then(Value::as_str)?;
        let mime = f
            .get("mimeType")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Some(CanonicalImage {
            url: uri.to_owned(),
            mime_type: mime,
            base64_data: None,
            detail: None,
        })
    });

    from_openai
        .or(from_anthropic)
        .or(from_gemini_inline)
        .or(from_gemini_file)
}

/// Normalize a content field (string or part array) into portable `CanonicalPart`s.
pub(crate) fn parse_canonical_parts(value: Option<&Value>) -> Vec<CanonicalPart> {
    let from_str = value
        .and_then(Value::as_str)
        .filter(|s| logic::not(s.is_empty()))
        .map(|s| vec![CanonicalPart::text(s.to_owned())]);
    let from_arr = value.and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter(|p| logic::not(is_thought_or_reasoning_part(p)))
            .filter_map(|p| {
                let kind = p.get("type").and_then(Value::as_str).unwrap_or("");
                let img = parse_image_from_part(p).map(CanonicalPart::image);
                let ref_part = mux::gate_opt(cmp::eq(kind, "refusal"), ())
                    .and_then(|_| {
                        p.get("refusal")
                            .or_else(|| p.get("text"))
                            .and_then(Value::as_str)
                    })
                    .map(|t| CanonicalPart::refusal(t.to_owned()));
                let txt = mux::gate_opt(
                    logic::not(logic::or(
                        is_image_part(p),
                        cmp::eq(kind, "refusal"),
                    )),
                    (),
                )
                .and_then(|_| {
                    let is_visible_kind = logic::or4(
                        cmp::eq(kind, ""),
                        cmp::eq(kind, "text"),
                        cmp::eq(kind, "input_text"),
                        cmp::eq(kind, "output_text"),
                    );
                    mux::gate_opt(is_visible_kind, ())
                        .and_then(|_| p.get("text").and_then(Value::as_str))
                        .map(|t| CanonicalPart::text(t.to_owned()))
                });
                img.or(ref_part).or(txt)
            })
            .collect()
    });
    from_str.or(from_arr).unwrap_or_default()
}

pub(crate) fn join_canonical_text(parts: &[CanonicalPart]) -> String {
    parts
        .iter()
        .filter_map(|p| p.text.as_deref())
        .collect::<Vec<&str>>()
        .join("")
}

pub(crate) fn parts_contain_image(parts: &[CanonicalPart]) -> bool {
    parts
        .iter()
        .fold(false, |acc, p| logic::or(acc, p.image.is_some()))
}

/// Extract reasoning/thinking text from a canonical Chat message or nested summary/blocks.
pub(crate) fn extract_reasoning_text(msg: &Value) -> Option<String> {
    let from_rc = msg
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(str::to_owned);
    let from_r_str = msg
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(str::to_owned);
    let from_r_obj = msg
        .get("reasoning")
        .and_then(|v| {
            let from_sum = v
                .get("summary")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.get("text").and_then(Value::as_str))
                        .collect::<Vec<&str>>()
                        .join("")
                });
            let from_cnt = v.get("content").and_then(Value::as_str).map(str::to_owned);
            from_sum.filter(|s| is_non_empty_str(s)).or(from_cnt)
        })
        .filter(|s| is_non_empty_str(s));
    let from_thinking_str = msg
        .get("thinking")
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(str::to_owned);
    let from_thinking_arr = msg
        .get("thinking")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|b| {
                    b.get("thinking")
                        .or_else(|| b.get("text"))
                        .and_then(Value::as_str)
                })
                .collect::<Vec<&str>>()
                .join("")
        })
        .filter(|s| is_non_empty_str(s));
    let from_content_thoughts = msg
        .get("content")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|p| is_thought_or_reasoning_part(p))
                .filter_map(|p| {
                    p.get("thinking")
                        .or_else(|| p.get("text"))
                        .and_then(Value::as_str)
                })
                .collect::<Vec<&str>>()
                .join("")
        })
        .filter(|s| is_non_empty_str(s));
    from_rc
        .or(from_r_str)
        .or(from_r_obj)
        .or(from_thinking_str)
        .or(from_thinking_arr)
        .or(from_content_thoughts)
}

pub(crate) fn extract_gemini_tool_response_text(part: &Value) -> Option<(String, String)> {
    part.get("functionResponse").map(|fr| {
        let name = json_str_or_empty(fr, "name");
        let resp = fr.get("response").cloned().unwrap_or_else(|| json!({}));
        let text = resp
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| resp.to_string());
        (name, text)
    })
}

pub use crate::content_project::{project_history_images_to_text, HISTORICAL_IMAGE_PLACEHOLDER};
pub(crate) use crate::content_project::project_parts;
