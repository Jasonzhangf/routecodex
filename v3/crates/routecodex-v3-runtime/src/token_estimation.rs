// feature_id: v3.virtual_router_full_function
// Fast routing-only token estimate. This is deliberately an approximation:
// bytes / 4 for ASCII and bytes / 2 for non-ASCII, with media payload objects
// and data: media URIs excluded so base64 does not trip long-context routing.
// The previous character-level JSON parser cost ~1.3k production lines and
// dominated large-request routing; routing thresholds only need a stable
// magnitude estimate, not tokenizer-exact counts.
use serde_json::Value;

#[derive(Default)]
struct ByteCount {
    ascii: usize,
    non_ascii: usize,
}

impl ByteCount {
    fn add_text(&mut self, text: &str) {
        for byte in text.bytes() {
            if byte.is_ascii() {
                self.ascii += 1;
            } else {
                self.non_ascii += 1;
            }
        }
    }

    fn add_text_excluding_media(&mut self, text: &str) {
        if is_data_media_uri(text) {
            return;
        }
        let trimmed = text.trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            let has_media = trimmed.contains("\"data:")
                || trimmed.contains("\"inline_data\"")
                || trimmed.contains("\"inlineData\"")
                || trimmed.contains("\"file_data\"")
                || trimmed.contains("\"fileData\"")
                || trimmed.contains("\"image_url\"")
                || trimmed.contains("\"video_url\"")
                || trimmed.contains("\"audio_url\"");
            if has_media {
                if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                    count_structured(&value, self);
                    return;
                }
            }
        }
        self.add_text(text);
    }

    fn tokens(&self) -> u64 {
        (self.ascii / 4 + self.non_ascii / 2) as u64
    }
}

fn is_data_media_uri(text: &str) -> bool {
    let trimmed = text.trim_start();
    let Some(head) = trimmed.get(..11) else {
        return false;
    };
    head.eq_ignore_ascii_case("data:image/")
        || head.eq_ignore_ascii_case("data:video/")
        || head.eq_ignore_ascii_case("data:audio/")
}

// @table:decisions object=TokenEstimationMediaPayloadKey module=token-estimation
const MEDIA_PAYLOAD_KEYS: &[&str] = &["inlineData", "inline_data", "fileData", "file_data"];

// @table:decisions object=TokenEstimationMediaType module=token-estimation
const MEDIA_TYPES: &[&str] = &[
    "input_image",
    "image_url",
    "input_video",
    "video_url",
    "input_audio",
    "audio_url",
    "image",
    "video",
    "audio",
];

// @table:decisions object=TokenEstimationMediaUrlKey module=token-estimation
const MEDIA_URL_KEYS: &[&str] = &["image_url", "video_url", "audio_url", "url", "data"];

fn is_media_object(map: &serde_json::Map<String, Value>) -> bool {
    if MEDIA_PAYLOAD_KEYS.iter().any(|key| map.contains_key(*key)) {
        return true;
    }
    if let Some(kind) = map.get("type").and_then(Value::as_str) {
        if MEDIA_TYPES
            .iter()
            .any(|media| media.eq_ignore_ascii_case(kind))
        {
            return true;
        }
    }
    MEDIA_URL_KEYS.iter().any(|key| {
        let Some(value) = map.get(*key) else {
            return false;
        };
        value.as_str().is_some_and(is_data_media_uri)
            || value
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(is_data_media_uri)
    })
}

pub(crate) fn estimate_v3_request_tokens(body: &Value) -> u64 {
    let mut count = ByteCount::default();
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for message in messages {
            count_message(message, &mut count);
        }
    }
    if let Some(contents) = body.get("contents").and_then(Value::as_array) {
        for content in contents {
            if let Some(role) = content.get("role").and_then(Value::as_str) {
                count.add_text(role);
            }
            if let Some(parts) = content.get("parts") {
                count_content(parts, &mut count);
            }
        }
    }
    let mut responses = ByteCount::default();
    if let Some(input) = body.get("input") {
        count_responses_context(input, &mut responses);
    }
    if let Some(input) = semantic_responses_input(body) {
        let mut semantic = ByteCount::default();
        for item in input {
            count_responses_context(item, &mut semantic);
        }
        if semantic.tokens() > responses.tokens() {
            responses = semantic;
        }
    }
    let mut extras = ByteCount::default();
    count_request_extras(body, &mut extras);
    count.tokens().max(responses.tokens()) + extras.tokens()
}

pub(crate) fn estimate_v3_current_turn_tokens(body: &Value) -> u64 {
    let mut count = ByteCount::default();
    let semantic_input = semantic_responses_input(body);

    if let Some(messages) = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        for message in &messages[current_chat_start(messages)..] {
            count_message(message, &mut count);
        }
    } else if let Some(input) = body
        .get("input")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        for item in &input[current_responses_start(input)..] {
            count_responses_context(item, &mut count);
        }
    } else if let Some(input) = body
        .get("input")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    {
        count.add_text_excluding_media(input);
    } else if let Some(input) = semantic_input {
        for item in &input[current_responses_start(input)..] {
            count_responses_context(item, &mut count);
        }
    } else if let Some(contents) = body
        .get("contents")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        for content in &contents[current_gemini_start(contents)..] {
            if let Some(role) = content.get("role").and_then(Value::as_str) {
                count.add_text(role);
            }
            if let Some(parts) = content.get("parts") {
                count_content(parts, &mut count);
            }
        }
    } else if let Some(prompt) = body.get("prompt").and_then(Value::as_str) {
        count.add_text(prompt);
    }
    let mut extras = ByteCount::default();
    count_request_extras(body, &mut extras);
    count.tokens() + extras.tokens()
}

fn semantic_responses_input(body: &Value) -> Option<&Vec<Value>> {
    body.get("semantics")
        .and_then(|semantics| semantics.get("responses"))
        .and_then(|responses| responses.get("context"))
        .and_then(|context| context.get("input"))
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
}

fn count_request_extras(body: &Value, count: &mut ByteCount) {
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        for tool in tools {
            count_structured(tool, count);
        }
    }
    if let Some(parameters) = body.get("parameters") {
        count_structured(parameters, count);
    }
    if let Some(instructions) = body.get("instructions") {
        count_content(instructions, count);
    }
}

fn current_chat_start(items: &[Value]) -> usize {
    let Some(mut start) = items
        .iter()
        .rposition(routecodex_v3_route_classifier::is_chat_user_entry)
    else {
        return 0;
    };
    while start > 0 && routecodex_v3_route_classifier::is_chat_user_entry(&items[start - 1]) {
        start -= 1;
    }
    start
}

fn current_responses_start(items: &[Value]) -> usize {
    let Some(mut start) = items
        .iter()
        .rposition(routecodex_v3_route_classifier::is_responses_user_entry)
    else {
        return 0;
    };
    while start > 0 && routecodex_v3_route_classifier::is_responses_user_entry(&items[start - 1]) {
        start -= 1;
    }
    start
}

fn current_gemini_start(items: &[Value]) -> usize {
    let Some(mut start) = items
        .iter()
        .rposition(routecodex_v3_route_classifier::is_gemini_user_entry)
    else {
        return 0;
    };
    while start > 0 && routecodex_v3_route_classifier::is_gemini_user_entry(&items[start - 1]) {
        start -= 1;
    }
    start
}

fn count_message(message: &Value, count: &mut ByteCount) {
    if let Some(role) = message.get("role").and_then(Value::as_str) {
        count.add_text(role);
    }
    if let Some(content) = message.get("content") {
        count_content(content, count);
    }
    if let Some(tool_calls) = message.get("tool_calls") {
        count_structured(tool_calls, count);
    }
    for key in ["name", "tool_call_id"] {
        if let Some(value) = message.get(key).and_then(Value::as_str) {
            count.add_text(value);
        }
    }
}

fn count_responses_context(value: &Value, count: &mut ByteCount) {
    match value {
        Value::Object(map) => {
            if is_media_object(map) {
                if let Some(kind) = map.get("type").and_then(Value::as_str) {
                    count.add_text(kind);
                }
                return;
            }
            match map.get("type").and_then(Value::as_str) {
                Some("message") => {
                    if let Some(role) = map.get("role").and_then(Value::as_str) {
                        count.add_text(role);
                    }
                    if let Some(content) = map.get("content") {
                        count_content(content, count);
                    }
                }
                Some("function_call") => {
                    for key in ["name", "arguments"] {
                        if let Some(text) = map.get(key).and_then(Value::as_str) {
                            count.add_text(text);
                        }
                    }
                }
                Some("function_call_output") | Some("tool_call_output") => {
                    if let Some(output) = map.get("output") {
                        count_content(output, count);
                    }
                }
                Some("custom_tool_call") => {
                    if let Some(name) = map.get("name").and_then(Value::as_str) {
                        count.add_text(name);
                    }
                    if let Some(input) = map.get("input") {
                        count_content(input, count);
                    }
                }
                Some("custom_tool_call_output") => {
                    if let Some(output) = map.get("output") {
                        count_content(output, count);
                    }
                }
                Some("reasoning") => {
                    for key in ["summary", "content"] {
                        if let Some(content) = map.get(key) {
                            count_content(content, count);
                        }
                    }
                }
                Some("input_text") | Some("text") => {
                    if let Some(text) = map.get("text") {
                        count_content(text, count);
                    }
                }
                _ => count_structured(value, count),
            }
        }
        Value::Array(items) => {
            for item in items {
                count_responses_context(item, count);
            }
        }
        Value::String(text) => count.add_text_excluding_media(text),
        _ => count_content(value, count),
    }
}

fn count_content(value: &Value, count: &mut ByteCount) {
    match value {
        Value::String(text) => count.add_text_excluding_media(text),
        Value::Array(items) => {
            for item in items {
                count_content(item, count);
            }
        }
        Value::Object(map) => {
            if is_media_object(map) {
                return;
            }
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                count.add_text_excluding_media(text);
            } else if let Some(content) = map.get("content").and_then(Value::as_str) {
                count.add_text_excluding_media(content);
            } else {
                count_structured(value, count);
            }
        }
        _ => {}
    }
}

fn count_structured(value: &Value, count: &mut ByteCount) {
    match value {
        Value::Null => {}
        Value::Bool(value) => count.add_text(if *value { "true" } else { "false" }),
        Value::Number(value) => count.add_text(&value.to_string()),
        Value::String(value) => count.add_text(value),
        Value::Array(values) => {
            for value in values {
                count_structured(value, count);
            }
        }
        Value::Object(map) => {
            if is_media_object(map) {
                return;
            }
            for (key, value) in map {
                count.add_text(key);
                count_structured(value, count);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn p5_ws2_large_json_string_tool_output_counts_borrowed_bytes() {
        let output = serde_json::to_string(&json!({"result":"abcd".repeat(262_144)})).unwrap();
        let expected = (output.len() / 4) as u64;
        let request = json!({"input":[{"type":"function_call_output","output":output}]});
        assert_eq!(estimate_v3_request_tokens(&request), expected);
        assert_eq!(estimate_v3_current_turn_tokens(&request), expected);
    }

    #[test]
    fn p5_ws2_structured_numbers_match_decimal_byte_count() {
        for value in [
            json!(i64::MIN),
            json!(u64::MAX),
            json!(f64::MAX),
            json!(1.25),
            json!(-0.0),
        ] {
            let mut count = ByteCount::default();
            count_structured(&value, &mut count);
            assert_eq!(count.ascii, value.to_string().len());
            assert_eq!(count.non_ascii, 0);
        }
    }

    #[test]
    fn p5_ws2_token_ascii_non_ascii_byte_formula() {
        for (text, expected) in [("abcd", 1), ("中文", 3), ("abcd中文", 4)] {
            let mut bytes = ByteCount::default();
            bytes.add_text(text);
            assert_eq!(bytes.tokens(), expected);
            assert_eq!(
                estimate_v3_request_tokens(&json!({"messages":[{"role":"user","content":text}]})),
                expected + 1
            );
        }
    }

    #[test]
    fn p5_ws2_token_current_turn_borrows_chat_slice() {
        let request = json!({"messages":[{"role":"user","content":"old"},{"role":"assistant","content":"answer"},{"role":"user","content":"current"}]});
        assert!(estimate_v3_current_turn_tokens(&request) < estimate_v3_request_tokens(&request));
    }

    #[test]
    fn p5_ws2_token_current_turn_borrows_responses_slice() {
        let request = json!({"input":[{"role":"user","content":"old"},{"role":"assistant","content":"answer"},{"role":"user","content":"current"},{"type":"function_call_output","output":"result"}]});
        assert!(estimate_v3_current_turn_tokens(&request) > 0);
    }

    #[test]
    fn p5_ws2_token_gemini_and_prompt_paths_remain_supported() {
        assert!(
            estimate_v3_current_turn_tokens(
                &json!({"contents":[{"role":"user","parts":[{"text":"hello"}]}]})
            ) > 0
        );
        assert!(estimate_v3_current_turn_tokens(&json!({"prompt":"hello"})) > 0);
    }

    #[test]
    fn p5_ws2_media_payloads_are_excluded_and_semantic_only_preserved() {
        let media = json!({"type":"input_image","image_url":{"url":"data:image/png;base64,AAAA"}});
        let mut count = ByteCount::default();
        count_structured(&media, &mut count);
        assert_eq!(count.tokens(), 0);
        for base in [
            json!({}),
            json!({"input": []}),
            json!({"input": ""}),
            json!({"input": "   "}),
        ] {
            let mut semantic_only = base;
            semantic_only["semantics"] = json!({
                "responses": {"context": {"input": [{"role":"user","content":"x".repeat(800_000)}]}}
            });
            assert!(estimate_v3_current_turn_tokens(&semantic_only) >= 180_000);
        }
        let anthropic_tool_continuation = json!({
            "messages": [
                {"role":"user","content":"y".repeat(800_000)},
                {"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"read","input":{}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}
            ]
        });
        assert!(estimate_v3_current_turn_tokens(&anthropic_tool_continuation) >= 180_000);
        for current in [
            json!({"type":"input_text","text":"short"}),
            json!({"type":"text","text":"short"}),
            json!({"type":"OUTPUT_TEXT","text":"short"}),
            json!({"type":" output_text ","text":"short"}),
        ] {
            let roleless_current_turn = json!({
                "input": [
                    {"role":"user","content":"z".repeat(800_000)},
                    {"role":"assistant","content":"ok"},
                    current
                ]
            });
            assert!(estimate_v3_request_tokens(&roleless_current_turn) >= 180_000);
            assert!(estimate_v3_current_turn_tokens(&roleless_current_turn) < 100);
        }
        for non_user in [
            json!({"type":"output_text","text":"assistant reply"}),
            json!({"type":"input_audio","input_audio":{"data":"abc","format":"wav"}}),
            json!({"type":"input_video","video_url":"data:video/mp4;base64,AAAA"}),
        ] {
            let non_user_turn = json!({
                "input": [
                    {"role":"user","content":"z".repeat(800_000)},
                    {"role":"assistant","content":"ok"},
                    non_user
                ]
            });
            assert!(estimate_v3_current_turn_tokens(&non_user_turn) >= 180_000);
        }
    }
}
