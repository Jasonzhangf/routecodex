use routecodex_v3_sse::SseField;
use serde_json::Value;
use std::borrow::Cow;

use super::{V3HubProviderWireProtocol, V3RuntimeStreamObservation};
use routecodex_v3_protocol_ir::provider_responses_classifier::ResponsesProviderSseContentProbe;

pub(crate) use routecodex_v3_protocol_ir::provider_responses_classifier::{
    is_v3_cross_protocol_anthropic_sse_event_type,
    is_v3_provider_sse_transport_keepalive_event_type,
};

pub(crate) use routecodex_v3_protocol_ir::provider_sse_outcome::ProviderSseFrameOutcome as V3ProviderResponsesJsonFrameOutcome;

struct RuntimeResponsesSseContentProbe;

impl ResponsesProviderSseContentProbe for RuntimeResponsesSseContentProbe {
    fn terminal_has_client_output(&self, event: &Value) -> Result<bool, String> {
        response_terminal_has_client_output(event)
    }

    fn output_item_has_client_output(&self, item: &Value) -> Result<bool, String> {
        response_output_item_has_client_output(item)
    }

    fn message_part_has_client_output(&self, part: &Value) -> Result<bool, String> {
        response_message_part_has_client_output(part)
    }
}

pub(crate) fn parse_v3_provider_sse_json_data(data: &str) -> Result<Option<Value>, String> {
    let data = data.trim();
    if data.is_empty() || data == "[DONE]" {
        return Ok(None);
    }
    if let Ok(value) = serde_json::from_str(data) {
        return Ok(Some(value));
    }
    // SSE data 的多行语义是一个聚合 payload，不能逐行挑出首个可解析 JSON。
    // 那会把同帧后续数据静默丢弃，错误地把不完整流当作成功。兼容只处理
    // JSON 字符串内未转义的控制字符；结构性尾随、截断和多对象帧必须保留为
    // Error01，让 Direct 在客户端提交前按既有策略重新执行完整尝试。
    let normalized = escape_v3_sse_raw_control_characters(data);
    match serde_json::from_str(&normalized) {
        Ok(value) => Ok(Some(value)),
        Err(error) => Err(format!("provider SSE JSON payload is malformed: {error}")),
    }
}

/// 聚合 provider SSE data。少数 provider 会把一个 JSON 值换行，却没有给
/// 续行补 `data:` 前缀；SSE framing 层会把这种行保留为 field name。只有当
/// 当前 JSON 仍处于字符串内，或续行明显以 JSON 结构字符开头时，才把它
/// 恢复为 data；普通 `event`/扩展 field 继续保持非 payload 语义。
/// 常用的单 `data:` 帧直接借用 field 内容，不复制整段 JSON；只有
/// 多行拼接/续行恢复时才构造 owned 缓冲。
pub(crate) fn collect_v3_provider_sse_json_data_cow<'a>(fields: &'a [SseField]) -> Cow<'a, str> {
    let mut data: Option<Cow<'a, str>> = None;
    let mut in_string = false;
    let mut escaped = false;
    for field in fields {
        let SseField::Named { name, value } = field else {
            continue;
        };
        let has_nonempty_data = data.as_deref().is_some_and(|text| !text.is_empty());
        let fragment = if name == "data" {
            Some(value.as_str())
        } else if has_nonempty_data
            && (in_string
                || name
                    .trim_start()
                    .chars()
                    .next()
                    .is_some_and(|character| matches!(character, '"' | '{' | '[' | '}' | ']')))
        {
            Some(name.as_str())
        } else {
            None
        };
        let Some(fragment) = fragment else {
            continue;
        };
        if let Some(existing) = data.as_mut() {
            if existing.is_empty() {
                *existing = Cow::Borrowed(fragment);
            } else if let Cow::Owned(owned) = existing {
                owned.push('\n');
                owned.push_str(fragment);
            } else {
                let mut owned = String::with_capacity(existing.len() + 1 + fragment.len());
                owned.push_str(existing);
                owned.push('\n');
                owned.push_str(fragment);
                *existing = Cow::Owned(owned);
            }
        } else {
            data = Some(Cow::Borrowed(fragment));
        }
        for character in fragment.chars() {
            if escaped {
                escaped = false;
            } else if character == '\\' && in_string {
                escaped = true;
            } else if character == '"' {
                in_string = !in_string;
            }
        }
    }
    data.unwrap_or(Cow::Borrowed(""))
}

pub(crate) fn normalize_v3_provider_sse_json_data_for_event_name(
    provider_protocol: V3HubProviderWireProtocol,
    fields: &[SseField],
) -> Result<String, String> {
    let data = collect_v3_provider_sse_json_data_cow(fields);
    let event_name = fields.iter().find_map(|field| match field {
        SseField::Named { name, value } if name == "event" => Some(value.as_str()),
        _ => None,
    });
    normalize_v3_provider_sse_json_data_with_event_name(
        provider_protocol,
        data.as_ref(),
        event_name,
    )
}

pub(crate) fn normalize_v3_provider_sse_json_data_with_event_name(
    provider_protocol: V3HubProviderWireProtocol,
    data: &str,
    event_name: Option<&str>,
) -> Result<String, String> {
    if is_v3_provider_sse_keepalive_event_name(event_name) {
        return Ok(String::new());
    }
    if provider_protocol != V3HubProviderWireProtocol::Responses {
        return Ok(data.to_owned());
    }
    let Some(mut event) = parse_v3_provider_sse_json_data(data)? else {
        return Ok(data.to_owned());
    };
    let arguments_normalized = normalize_v3_responses_function_call_arguments(&mut event)?;
    if arguments_normalized {
        serde_json::to_string(&event).map_err(|error| error.to_string())
    } else {
        Ok(data.to_owned())
    }
}

pub(crate) fn normalize_v3_provider_sse_json_value_with_event_name(
    provider_protocol: V3HubProviderWireProtocol,
    mut event: Value,
    event_name: Option<&str>,
) -> Result<Value, String> {
    if is_v3_provider_sse_keepalive_event_name(event_name) {
        return serde_json::from_str::<Value>("").map_err(|error| error.to_string());
    }
    if provider_protocol == V3HubProviderWireProtocol::Responses {
        normalize_v3_responses_function_call_arguments(&mut event)?;
    }
    Ok(event)
}

pub(crate) fn normalize_v3_responses_function_call_arguments(
    event: &mut Value,
) -> Result<bool, String> {
    normalize_v3_responses_function_call_arguments_for_event(event)
}

fn normalize_v3_responses_function_call_arguments_for_event(
    event: &mut Value,
) -> Result<bool, String> {
    let mut normalized = false;
    let mut normalize_item = |item: &mut Value| -> Result<(), String> {
        let Some(object) = item.as_object_mut() else {
            return Ok(());
        };
        if object.get("type").and_then(Value::as_str) != Some("function_call") {
            return Ok(());
        }
        let Some(arguments) = object.get_mut("arguments") else {
            return Ok(());
        };
        if !arguments.is_string() {
            // Responses function_call.arguments is JSON text. Providers may
            // emit the JSON value itself (object/array/number/bool/null);
            // serialize that value at the provider-response boundary without
            // interpreting or rewriting tool semantics. A missing field stays
            // absent because there is no value to preserve.
            *arguments =
                Value::String(serde_json::to_string(arguments).map_err(|error| error.to_string())?);
            normalized = true;
        }
        Ok(())
    };
    if let Some(object) = event.as_object_mut() {
        if let Some(item) = object.get_mut("item") {
            normalize_item(item)?;
        }
        if let Some(output) = object
            .get_mut("response")
            .and_then(Value::as_object_mut)
            .and_then(|response| response.get_mut("output"))
            .and_then(Value::as_array_mut)
        {
            for item in output {
                normalize_item(item)?;
            }
        }
        if let Some(output) = object.get_mut("output").and_then(Value::as_array_mut) {
            for item in output {
                normalize_item(item)?;
            }
        }
    }
    Ok(normalized)
}

/// 把字符串值内未转义的 \u0000-\u001F 转义为 JSON 合法形式（\n/\r/\t 或
/// \u00XX）。只在字符串值内转义：结构外（JSON 空白）的控制字符保持原样，
/// 不改变 JSON 结构语义；已转义序列（\\n 文本）不含控制字节，天然安全。
fn escape_v3_sse_raw_control_characters(data: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(data.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in data.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_string => {
                out.push(ch);
                escaped = true;
            }
            '"' if in_string => {
                out.push(ch);
                in_string = false;
            }
            '"' => {
                out.push(ch);
                in_string = true;
            }
            ch if in_string && ch.is_control() => match ch {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                other => {
                    let _ = write!(out, "\\u{:04x}", other as u32);
                }
            },
            ch => out.push(ch),
        }
    }
    out
}

/// Direct precommit 的唯一 provider SSE 语义分类入口。协议必须来自已经完成的
/// Direct 协议决策，禁止根据 JSON shape 再猜协议；否则 Anthropic 的 `type`
/// 会被误送入 Responses classifier，生命周期帧会错误取得或永远无法取得
/// client commit authority。
pub(crate) fn classify_v3_provider_sse_json_data(
    provider_protocol: V3HubProviderWireProtocol,
    data: &str,
) -> Result<Option<V3ProviderResponsesJsonFrameOutcome>, String> {
    if is_v3_provider_sse_keepalive_text(data) {
        return Ok(None);
    }
    let Some(event) = parse_v3_provider_sse_json_data(data)? else {
        return Ok(None);
    };
    classify_v3_provider_sse_json_event(provider_protocol, &event)
}

pub(crate) fn classify_v3_provider_sse_json_event(
    provider_protocol: V3HubProviderWireProtocol,
    event: &Value,
) -> Result<Option<V3ProviderResponsesJsonFrameOutcome>, String> {
    let mut normalized;
    let event = if provider_protocol == V3HubProviderWireProtocol::Responses {
        // This classifier is also called directly by the precommit observer,
        // outside the normal direct consumer normalization pass. Keep the
        // Responses wire compatibility rule at this codec owner so every
        // caller validates the same provider shape.
        normalized = event.clone();
        normalize_v3_responses_function_call_arguments(&mut normalized)?;
        &normalized
    } else {
        event
    };
    // A valid JSON scalar/array can be emitted by an upstream transport as a
    // control/settlement frame.  It is not a semantic event for any registered
    // provider protocol.  The shared relay codec already consumes these frames
    // before semantic classification; keep the direct precommit classifier on
    // the same boundary so it cannot manufacture a protocol failure from a
    // non-object transport frame.
    if !event.is_object() {
        return Ok(None);
    }
    if is_v3_provider_sse_protocol_neutral_keepalive_json_event(event) {
        return Ok(None);
    }
    if matches!(
        provider_protocol,
        V3HubProviderWireProtocol::Responses | V3HubProviderWireProtocol::Anthropic
    ) && event.get("type").and_then(Value::as_str) == Some("ping")
    {
        return Ok(None);
    }
    if provider_protocol == V3HubProviderWireProtocol::OpenAiChat
        && matches!(
            event.get("choices").and_then(Value::as_array),
            Some(choices) if choices.is_empty()
        )
    {
        return Ok(None);
    }
    let outcome =
        classify_provider_sse_json_event(provider_sse_json_classifier(provider_protocol), event)?;
    Ok(Some(outcome))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderSseJsonClassifierKind {
    Responses,
    Anthropic,
    OpenAiChat,
    Gemini,
}

// @table:decisions object=ProviderSseJsonClassifier module=provider-sse
const PROVIDER_SSE_JSON_CLASSIFIERS: &[(
    V3HubProviderWireProtocol,
    ProviderSseJsonClassifierKind,
)] = &[
    (
        V3HubProviderWireProtocol::Responses,
        ProviderSseJsonClassifierKind::Responses,
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        ProviderSseJsonClassifierKind::Anthropic,
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        ProviderSseJsonClassifierKind::OpenAiChat,
    ),
    (
        V3HubProviderWireProtocol::Gemini,
        ProviderSseJsonClassifierKind::Gemini,
    ),
];

fn provider_sse_json_classifier(
    protocol: V3HubProviderWireProtocol,
) -> ProviderSseJsonClassifierKind {
    routecodex_v3_config::table_fsm::select(PROVIDER_SSE_JSON_CLASSIFIERS, |row| row.0 == protocol)
        .map(|row| row.1)
        .expect("provider SSE JSON classifier table must cover every provider wire protocol")
}

fn classify_provider_sse_json_event(
    kind: ProviderSseJsonClassifierKind,
    event: &Value,
) -> Result<V3ProviderResponsesJsonFrameOutcome, String> {
    match kind {
        ProviderSseJsonClassifierKind::Responses => {
            routecodex_v3_protocol_ir::provider_responses_classifier::classify_provider_responses_sse_json_event(event, &RuntimeResponsesSseContentProbe)
        }
        ProviderSseJsonClassifierKind::Anthropic => {
            routecodex_v3_protocol_ir::provider_sse_classifier::classify_provider_anthropic_sse_json_event(event)
        }
        ProviderSseJsonClassifierKind::OpenAiChat => {
            routecodex_v3_protocol_ir::provider_sse_classifier::classify_provider_openai_chat_sse_json_event(event)
        }
        ProviderSseJsonClassifierKind::Gemini => {
            routecodex_v3_protocol_ir::gemini_stream::classify_provider_gemini_json_event(
                event,
                super::v3_gemini_prompt_feedback_is_terminal(event),
            )
        }
    }
}

#[rustfmt::skip]
const PROVIDER_SSE_KEEPALIVE_TEXT_TOKENS: &[(&str, bool)] = &[
    ("ping", true),
    ("pong", true),
    ("keep-alive", true),
    ("keepalive", true),
    ("heartbeat", true),
    ("ok", true),
];

fn has_non_keepalive_payload_fields(event: &Value) -> bool {
    let Some(object) = event.as_object() else {
        return false;
    };
    const PAYLOAD_OR_ERROR_KEYS: [&str; 8] = [
        "error",
        "choices",
        "candidates",
        "output",
        "content",
        "delta",
        "message",
        "response",
    ];
    routecodex_v3_config::table_fsm::matching(&PAYLOAD_OR_ERROR_KEYS, |key| {
        object.contains_key(*key)
    })
    .next()
    .is_some()
}

pub(crate) fn is_v3_provider_sse_transport_keepalive_event(
    event_name: Option<&str>,
    event: &Value,
) -> bool {
    if has_non_keepalive_payload_fields(event) {
        return false;
    }
    event_name.is_some_and(is_v3_provider_sse_transport_keepalive_event_type)
        || event
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(is_v3_provider_sse_transport_keepalive_event_type)
}

/// 所有已登记 provider 协议共享的 transport-only JSON keepalive。协议专属
/// settlement（Anthropic `type=ping`、Chat `choices=[]`）必须由对应 codec 判定，
/// 不能在这里借 shape 重分类。
fn is_v3_provider_sse_protocol_neutral_keepalive_json_event(event: &Value) -> bool {
    if event.is_null() {
        return true;
    }
    let Some(object) = event.as_object() else {
        return false;
    };
    object.get("type").and_then(Value::as_str) == Some("ping")
        || object.contains_key("ping")
        || object.is_empty()
}

/// 非 JSON keepalive data 文本（如 `data: ping` / `data: keep-alive`）：
/// 无 JSON 结构的单 token 保活帧，Direct/Relay 一致忽略；其余 malformed
/// JSON 文本保持显式 Error01（不允许静默吞并截断/控制字符污染）。
pub(crate) fn is_v3_provider_sse_keepalive_text(data: &str) -> bool {
    let token = data.trim().to_ascii_lowercase();
    token.is_empty()
        || routecodex_v3_config::table_fsm::select(PROVIDER_SSE_KEEPALIVE_TEXT_TOKENS, |row| {
            row.0 == token
        })
        .is_some_and(|row| row.1)
}

const PROVIDER_SSE_KEEPALIVE_EVENT_NAMES: &[(&str, bool)] = &[
    ("ping", true),
    ("pong", true),
    ("keep-alive", true),
    ("keepalive", true),
    ("heartbeat", true),
];

fn is_v3_provider_sse_keepalive_event_name(event_name: Option<&str>) -> bool {
    event_name.map(str::trim).is_some_and(|name| {
        routecodex_v3_config::table_fsm::enabled_key(
            PROVIDER_SSE_KEEPALIVE_EVENT_NAMES,
            &name.to_ascii_lowercase(),
        )
    })
}

pub(super) fn response_terminal_has_client_output(event: &Value) -> Result<bool, String> {
    let output = event
        .pointer("/response/output")
        .or_else(|| event.get("output"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut has_output = false;
    for item in output {
        has_output |= response_output_item_has_client_output(item)?;
    }
    Ok(has_output)
}

const RESPONSES_MESSAGE_FALLBACK_TEXT_FIELDS: &[(&str, bool)] = &[
    ("text", true),
    ("reasoning", true),
    ("reasoning_content", true),
    ("reasoning_text", true),
];
const RESPONSES_REASONING_OUTPUT_FIELDS: &[(&str, bool)] = &[("content", true), ("summary", true)];
const RESPONSES_REMOTE_CALL_ITEM_TYPES: &[(&str, bool)] = &[
    ("web_search_call", true),
    ("file_search_call", true),
    ("mcp_call", true),
    ("computer_call", true),
];
const RESPONSES_CALL_IDENTITY_FIELDS: &[(&str, bool)] = &[("id", true), ("call_id", true)];

pub(super) fn response_output_item_has_client_output(item: &Value) -> Result<bool, String> {
    let item_value = item;
    let item = item
        .as_object()
        .ok_or_else(|| "provider Responses output item must be an object".to_string())?;
    let item_type = item
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match item_type {
        Some("message") => {
            if item.get("content").is_none()
                && RESPONSES_MESSAGE_FALLBACK_TEXT_FIELDS
                    .iter()
                    .any(|&(field, _)| item.get(field).is_some())
            {
                return Ok(super::provider_attempt_business_content::v3_responses_output_item_has_deliverable_content(item_value));
            }
            let content = item
                .get("content")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    "provider Responses message output requires content array".to_string()
                })?;
            let mut has_output = false;
            for part in content {
                has_output |= response_message_part_has_client_output(part)?;
            }
            Ok(has_output)
        }
        Some("reasoning") => {
            let mut has_output = has_non_empty_string(item.get("encrypted_content"));
            for &(field, _) in RESPONSES_REASONING_OUTPUT_FIELDS {
                let Some(parts) = item.get(field) else {
                    continue;
                };
                let parts = parts.as_array().ok_or_else(|| {
                    format!("provider Responses reasoning output requires {field} array")
                })?;
                for part in parts {
                    has_output |= response_reasoning_part_has_client_output(part)?;
                }
            }
            Ok(has_output)
        }
        Some("output_text") => {
            let text = item.get("text").and_then(Value::as_str).ok_or_else(|| {
                "provider Responses output_text item requires string field text".to_string()
            })?;
            Ok(!text.trim().is_empty())
        }
        Some("refusal") => {
            let refusal = item.get("refusal").and_then(Value::as_str).ok_or_else(|| {
                "provider Responses refusal item requires string field refusal".to_string()
            })?;
            Ok(!refusal.trim().is_empty())
        }
        Some("function_call") => {
            require_non_empty_output_string(item, "function_call", "call_id")?;
            require_non_empty_output_string(item, "function_call", "name")?;
            Ok(true)
        }
        Some("custom_tool_call") => {
            require_non_empty_output_string(item, "custom_tool_call", "call_id")?;
            require_non_empty_output_string(item, "custom_tool_call", "name")?;
            Ok(true)
        }
        Some("function_call_output") => Ok(true),
        Some("tool_search_call") => {
            require_non_empty_output_string(item, "tool_search_call", "call_id")?;
            if !item.get("arguments").is_some_and(Value::is_object) {
                return Err(
                    "provider Responses tool_search_call output requires arguments object"
                        .to_string(),
                );
            }
            Ok(true)
        }
        Some(output_type)
            if routecodex_v3_config::table_fsm::enabled_key(
                RESPONSES_REMOTE_CALL_ITEM_TYPES,
                output_type,
            ) =>
        {
            Ok(RESPONSES_CALL_IDENTITY_FIELDS
                .iter()
                .any(|&(field, _)| has_non_empty_string(item.get(field))))
        }
        Some(output_type) => {
            eprintln!(
                "[v3-sse-warning] protocol=responses stage=response_output_item output_type={output_type:?} reason=unregistered_item_ignored"
            );
            Ok(false)
        }
        None => Err("provider Responses output item requires a non-empty type".to_string()),
    }
}

pub(crate) fn is_v3_provider_sse_transport_keepalive_data(data: &str) -> bool {
    is_v3_provider_sse_keepalive_text(data)
        || serde_json::from_str::<Value>(data.trim())
            .ok()
            .is_some_and(|value| {
                value.is_null() || is_v3_provider_sse_transport_keepalive_event(None, &value)
            })
}

fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

/// 绝大多数 provider 语义帧不可能是 keepalive；先用无分配的文本候选
/// 预筛，只有候选帧才进入 JSON 完整判别。
pub(crate) fn is_v3_provider_sse_keepalive_candidate(fields: &[SseField], data: &str) -> bool {
    let trimmed = data.trim();
    if is_v3_provider_sse_keepalive_text(trimmed) || trimmed.eq_ignore_ascii_case("null") {
        return true;
    }
    if fields.iter().any(|field| match field {
        SseField::Named { name, value } => {
            name == "event" && is_v3_provider_sse_transport_keepalive_event_type(value)
        }
        _ => false,
    }) {
        return true;
    }
    let bytes = trimmed.as_bytes();
    ["ping", "pong", "keepalive", "keep-alive", "heartbeat"]
        .iter()
        .any(|token| contains_ascii_case_insensitive(bytes, token.as_bytes()))
}

pub(crate) fn is_v3_provider_sse_transport_keepalive_frame(fields: &[SseField]) -> bool {
    let event_name = fields.iter().find_map(|field| match field {
        SseField::Named { name, value } if name == "event" => Some(value.as_str()),
        _ => None,
    });
    let data = collect_v3_provider_sse_json_data_cow(fields);
    if !is_v3_provider_sse_keepalive_candidate(fields, data.as_ref()) {
        return false;
    }
    if is_v3_provider_sse_keepalive_text(data.as_ref()) {
        return true;
    }
    if event_name.is_some_and(is_v3_provider_sse_transport_keepalive_event_type) {
        return match serde_json::from_str::<Value>(data.trim()) {
            Ok(event) => !has_non_keepalive_payload_fields(&event),
            Err(_) => true,
        };
    }
    let Ok(event) = serde_json::from_str::<Value>(data.trim()) else {
        return false;
    };
    event.is_null() || is_v3_provider_sse_transport_keepalive_event(event_name, &event)
}

// @table:decisions object=ResponsesMessagePartField module=provider-sse
#[rustfmt::skip]
const RESPONSES_MESSAGE_PART_FIELDS: &[(&str, &str, bool)] = &[
    ("output_text", "text", false),
    ("reasoning_text", "text", false),
    ("summary_text", "text", false),
    ("refusal", "refusal", false),
    ("output_audio", "transcript", false),
    ("encrypted_content", "", true),
];

#[rustfmt::skip]
const RESPONSES_REASONING_PART_TYPES: &[(&str, bool)] = &[
    ("reasoning_text", true),
    ("summary_text", true),
];

fn responses_message_part_field(part_type: &str) -> Option<(&'static str, bool)> {
    routecodex_v3_config::table_fsm::select(RESPONSES_MESSAGE_PART_FIELDS, |row| row.0 == part_type)
        .map(|row| (row.1, row.2))
}

pub(super) fn response_message_part_has_client_output(part: &Value) -> Result<bool, String> {
    if let Some(text) = part.as_str() {
        return Ok(!text.trim().is_empty());
    }
    let part = part
        .as_object()
        .ok_or_else(|| "provider Responses message content part must be an object".to_string())?;
    let part_type = part
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "provider Responses message content part requires type".to_string())?;
    let Some((field, ignored)) = responses_message_part_field(part_type) else {
        eprintln!(
            "[v3-sse-warning] protocol=responses stage=response_message_part part_type={part_type:?} reason=unregistered_part_ignored"
        );
        return Ok(false);
    };
    if ignored {
        return Ok(false);
    }
    let text = part.get(field).and_then(Value::as_str).ok_or_else(|| {
        format!("provider Responses {part_type} content part requires string field {field}")
    })?;
    Ok(!text.trim().is_empty())
}

pub(super) fn response_reasoning_part_has_client_output(part: &Value) -> Result<bool, String> {
    let part = part
        .as_object()
        .ok_or_else(|| "provider Responses reasoning content part must be an object".to_string())?;
    let part_type = part
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "provider Responses reasoning content part requires type".to_string())?;
    if routecodex_v3_config::table_fsm::select(RESPONSES_REASONING_PART_TYPES, |row| {
        row.0 == part_type
    })
    .is_none()
    {
        eprintln!(
            "[v3-sse-warning] protocol=responses stage=response_reasoning_part part_type={part_type:?} reason=unregistered_part_ignored"
        );
        return Ok(false);
    }
    let text = part.get("text").and_then(Value::as_str).ok_or_else(|| {
        format!("provider Responses {part_type} content part requires string field text")
    })?;
    Ok(!text.trim().is_empty())
}

pub(super) fn require_non_empty_output_string(
    item: &serde_json::Map<String, Value>,
    output_type: &str,
    field: &str,
) -> Result<(), String> {
    if !has_non_empty_string(item.get(field)) {
        return Err(format!(
            "provider Responses {output_type} output requires non-empty {field}"
        ));
    }
    Ok(())
}

pub(super) fn has_non_empty_string(value: Option<&Value>) -> bool {
    routecodex_v3_protocol_ir::provider_sse_outcome::has_non_empty_string(value)
}

pub(crate) fn record_v3_provider_sse_json_event_for_protocol(
    event: &Value,
    stream_observation: &V3RuntimeStreamObservation,
    provider_protocol: V3HubProviderWireProtocol,
) -> Result<(), String> {
    if provider_protocol == V3HubProviderWireProtocol::Responses {
        // This observer runs before the registered Direct complete hooks. It
        // owns explicit provider reasons and generic typed terminal facts only;
        // a missing Direct reason is inferred later from the governed sealed
        // result that actually reaches client/attempt settlement.
        stream_observation.record_provider_event_json_without_generic_requires_action(event)?;
        stream_observation.record_direct_responses_finish_reason(
            read_direct_responses_explicit_reason(event),
            None,
            direct_responses_completion_is_terminal(event),
        )
    } else {
        stream_observation.record_provider_event_json(event)
    }
}

impl V3RuntimeStreamObservation {
    /// classified from its own output so text and tool terminals stay distinct.
    pub fn record_direct_responses_payload_observation(
        &self,
        payload: &Value,
    ) -> Result<(), String> {
        // The generic writer remains the owner of typed semantic-terminal state
        // and receives the original frame unchanged, exactly as before Direct
        // reason inference existed. Reason inference writes the diagnostic
        // snapshot only, so it cannot alter terminal or generic state.
        self.record_provider_event_json(payload)?;
        self.record_direct_responses_finish_reason(
            read_direct_responses_explicit_reason(payload),
            v3_direct_responses_finish_reason(payload),
            direct_responses_completion_is_terminal(payload),
        )
    }
}

const DIRECT_RESPONSES_COMPLETED_STATUSES: &[(&str, bool)] = &[("completed", true), ("done", true)];
const DIRECT_RESPONSES_TOOL_CALL_ITEM_TYPES: &[(&str, bool)] =
    &[("function_call", true), ("custom_tool_call", true)];
const DIRECT_RESPONSES_TEXT_ITEM_TYPES: &[(&str, bool)] = &[("text", true), ("output_text", true)];

fn direct_responses_status_is_completed(status: &str) -> bool {
    routecodex_v3_config::table_fsm::enabled_key(DIRECT_RESPONSES_COMPLETED_STATUSES, status)
}

fn direct_responses_completion_is_terminal(payload: &Value) -> bool {
    let event_type = payload.get("type").and_then(Value::as_str).map(str::trim);
    if let Some(event_type) = event_type {
        return event_type == "response.completed";
    }
    let semantic = payload.get("response").unwrap_or(payload);
    let status = semantic
        .get("status")
        .and_then(Value::as_str)
        .or_else(|| payload.get("status").and_then(Value::as_str))
        .map(str::trim);
    status.is_some_and(direct_responses_status_is_completed)
}

/// Console finish reason for a Direct Responses payload. The provider's own
/// explicit reason wins. A completed payload without one maps to `tool_calls`
/// only when its output carries a completed function/custom call. Completed
/// text maps to `stop`; unrelated or unfinished output supplies no inference.
pub fn v3_direct_responses_finish_reason(payload: &Value) -> Option<String> {
    if let Some(explicit) = read_direct_responses_explicit_reason(payload) {
        return Some(explicit);
    }
    v3_direct_responses_inferred_finish_reason(payload)
}

pub(crate) fn v3_direct_responses_inferred_finish_reason(payload: &Value) -> Option<String> {
    let event_type = payload.get("type").and_then(Value::as_str).map(str::trim);
    let completed_event = event_type == Some("response.completed");
    if event_type.is_some() && !completed_event {
        return None;
    }
    let semantic = payload.get("response").unwrap_or(payload);
    let status = semantic
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .or_else(|| payload.get("status").and_then(Value::as_str).map(str::trim));
    let completed = completed_event || status.is_some_and(direct_responses_status_is_completed);
    if !completed || status.is_some_and(|status| !direct_responses_status_is_completed(status)) {
        return None;
    }
    let output = semantic
        .get("output")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if output.iter().any(|item| {
        item.get("type")
            .and_then(Value::as_str)
            .is_some_and(|item_type| {
                routecodex_v3_config::table_fsm::enabled_key(
                    DIRECT_RESPONSES_TOOL_CALL_ITEM_TYPES,
                    item_type,
                )
            })
            && item
                .get("status")
                .and_then(Value::as_str)
                .is_none_or(|status| status == "completed")
    }) {
        return Some("tool_calls".to_owned());
    }
    if semantic
        .get("output_text")
        .and_then(Value::as_str)
        .is_some_and(super::v3_text_has_visible_content)
    {
        return Some("stop".to_owned());
    }
    output
        .iter()
        .any(direct_responses_item_has_visible_text)
        .then(|| "stop".to_owned())
}

fn direct_responses_item_is_complete(value: &Value) -> bool {
    value
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_none_or(|status| status == "completed")
}

fn direct_responses_text_part_has_visible_text(part: &Value) -> bool {
    direct_responses_item_is_complete(part)
        && part
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|part_type| {
                routecodex_v3_config::table_fsm::enabled_key(
                    DIRECT_RESPONSES_TEXT_ITEM_TYPES,
                    part_type,
                )
            })
        && part
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(super::v3_text_has_visible_content)
}

fn direct_responses_item_has_visible_text(item: &Value) -> bool {
    if !direct_responses_item_is_complete(item) {
        return false;
    }
    let item_type = item
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match item_type {
        Some(item_type)
            if routecodex_v3_config::table_fsm::enabled_key(
                DIRECT_RESPONSES_TEXT_ITEM_TYPES,
                item_type,
            ) =>
        {
            item.get("text")
                .and_then(Value::as_str)
                .is_some_and(super::v3_text_has_visible_content)
        }
        Some("message") => {
            item.get("text")
                .and_then(Value::as_str)
                .is_some_and(super::v3_text_has_visible_content)
                || item
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts
                            .iter()
                            .any(direct_responses_text_part_has_visible_text)
                    })
        }
        _ => false,
    }
}

const DIRECT_RESPONSES_REASON_POINTERS: &[(&str, bool)] = &[
    ("/finish_reason", true),
    ("/finishReason", true),
    ("/stop_reason", true),
    ("/stopReason", true),
    ("/delta/stop_reason", true),
    ("/message/stop_reason", true),
    ("/response/finish_reason", true),
    ("/response/finishReason", true),
    ("/response/stop_reason", true),
    ("/response/stopReason", true),
    ("/choices/0/finish_reason", true),
    ("/candidates/0/finishReason", true),
];

fn read_direct_responses_explicit_reason(payload: &Value) -> Option<String> {
    // Match the existing outer-first protocol helper priority, but retain the
    // provider's complete string. This does not change generic/Relay reading.
    routecodex_v3_config::table_fsm::matching_map(DIRECT_RESPONSES_REASON_POINTERS, |&(path, _)| {
        payload
            .pointer(path)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    })
    .next()
}
