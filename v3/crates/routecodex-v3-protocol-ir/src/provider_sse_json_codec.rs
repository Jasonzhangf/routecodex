use crate::gemini_stream::classify_provider_gemini_json_event;
use crate::provider_responses_classifier::is_v3_provider_sse_transport_keepalive_event_type;
use crate::provider_sse_classifier::{
    classify_provider_anthropic_sse_json_event, classify_provider_openai_chat_sse_json_event,
};
use crate::provider_sse_outcome::ProviderSseFrameOutcome;
use routecodex_v3_sse::SseField;
use serde_json::Value;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSseProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
}

pub trait ProviderSseCodecProbe {
    fn gemini_prompt_feedback_terminal(&self, event: &Value) -> bool;
    fn classify_responses_event(&self, event: &Value) -> Result<ProviderSseFrameOutcome, String>;
}

pub fn parse_v3_provider_sse_json_data(data: &str) -> Result<Option<Value>, String> {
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
pub fn collect_v3_provider_sse_json_data_cow<'a>(fields: &'a [SseField]) -> Cow<'a, str> {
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

pub fn normalize_v3_provider_sse_json_data_for_event_name(
    provider_protocol: ProviderSseProtocol,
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

pub fn normalize_v3_provider_sse_json_data_with_event_name(
    provider_protocol: ProviderSseProtocol,
    data: &str,
    event_name: Option<&str>,
) -> Result<String, String> {
    if is_v3_provider_sse_keepalive_event_name(event_name) {
        return Ok(String::new());
    }
    if provider_protocol != ProviderSseProtocol::Responses {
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

pub fn normalize_v3_provider_sse_json_value_with_event_name(
    provider_protocol: ProviderSseProtocol,
    mut event: Value,
    event_name: Option<&str>,
) -> Result<Value, String> {
    if is_v3_provider_sse_keepalive_event_name(event_name) {
        return serde_json::from_str::<Value>("").map_err(|error| error.to_string());
    }
    if provider_protocol == ProviderSseProtocol::Responses {
        normalize_v3_responses_function_call_arguments(&mut event)?;
    }
    Ok(event)
}

pub fn normalize_v3_responses_function_call_arguments(event: &mut Value) -> Result<bool, String> {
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
pub fn classify_v3_provider_sse_json_data(
    provider_protocol: ProviderSseProtocol,
    data: &str,
    probe: &impl ProviderSseCodecProbe,
) -> Result<Option<ProviderSseFrameOutcome>, String> {
    if is_v3_provider_sse_keepalive_text(data) {
        return Ok(None);
    }
    let Some(event) = parse_v3_provider_sse_json_data(data)? else {
        return Ok(None);
    };
    classify_v3_provider_sse_json_event(provider_protocol, &event, probe)
}

pub fn classify_v3_provider_sse_json_event(
    provider_protocol: ProviderSseProtocol,
    event: &Value,
    probe: &impl ProviderSseCodecProbe,
) -> Result<Option<ProviderSseFrameOutcome>, String> {
    let mut normalized;
    let event = if provider_protocol == ProviderSseProtocol::Responses {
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
        ProviderSseProtocol::Responses | ProviderSseProtocol::Anthropic
    ) && event.get("type").and_then(Value::as_str) == Some("ping")
    {
        return Ok(None);
    }
    if provider_protocol == ProviderSseProtocol::OpenAiChat
        && matches!(
            event.get("choices").and_then(Value::as_array),
            Some(choices) if choices.is_empty()
        )
    {
        return Ok(None);
    }
    let outcome = classify_provider_sse_json_event(
        provider_sse_json_classifier(provider_protocol),
        event,
        probe,
    )?;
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
const PROVIDER_SSE_JSON_CLASSIFIERS: &[(ProviderSseProtocol, ProviderSseJsonClassifierKind)] = &[
    (
        ProviderSseProtocol::Responses,
        ProviderSseJsonClassifierKind::Responses,
    ),
    (
        ProviderSseProtocol::Anthropic,
        ProviderSseJsonClassifierKind::Anthropic,
    ),
    (
        ProviderSseProtocol::OpenAiChat,
        ProviderSseJsonClassifierKind::OpenAiChat,
    ),
    (
        ProviderSseProtocol::Gemini,
        ProviderSseJsonClassifierKind::Gemini,
    ),
];

fn provider_sse_json_classifier(protocol: ProviderSseProtocol) -> ProviderSseJsonClassifierKind {
    routecodex_v3_config::table_fsm::select(PROVIDER_SSE_JSON_CLASSIFIERS, |row| row.0 == protocol)
        .map(|row| row.1)
        .expect("provider SSE JSON classifier table must cover every provider wire protocol")
}

fn classify_provider_sse_json_event(
    kind: ProviderSseJsonClassifierKind,
    event: &Value,
    probe: &impl ProviderSseCodecProbe,
) -> Result<ProviderSseFrameOutcome, String> {
    match kind {
        ProviderSseJsonClassifierKind::Responses => probe.classify_responses_event(event),
        ProviderSseJsonClassifierKind::Anthropic => {
            classify_provider_anthropic_sse_json_event(event)
        }
        ProviderSseJsonClassifierKind::OpenAiChat => {
            classify_provider_openai_chat_sse_json_event(event)
        }
        ProviderSseJsonClassifierKind::Gemini => {
            classify_provider_gemini_json_event(event, probe.gemini_prompt_feedback_terminal(event))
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

pub fn is_v3_provider_sse_transport_keepalive_event(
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
pub fn is_v3_provider_sse_keepalive_text(data: &str) -> bool {
    data.trim().is_empty()
        || routecodex_v3_config::table_fsm::enabled_key_ascii_lowercase(
            PROVIDER_SSE_KEEPALIVE_TEXT_TOKENS,
            data,
        )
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

pub fn is_v3_provider_sse_transport_keepalive_data(data: &str) -> bool {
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
pub fn is_v3_provider_sse_keepalive_candidate(fields: &[SseField], data: &str) -> bool {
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

pub fn is_v3_provider_sse_transport_keepalive_frame(fields: &[SseField]) -> bool {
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

/// First-frame decision shared by Direct and Relay provider SSE guards.
///
/// Runtime keeps the timeout, incremental decoder, replay and transport error
/// projection; this decision owns only the protocol semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderSseFirstFrameDecision {
    ContinueBuffering,
    StartClientStream,
    InvalidEvent {
        code: &'static str,
        message: String,
    },
    ProviderFailure {
        application_event: bool,
        code: String,
        message: String,
    },
}

const PROVIDER_RESPONSE_SSE_EVENT_INVALID_CODE: &str = "provider_response_sse_event_invalid";

fn first_frame_invalid(message: String) -> ProviderSseFirstFrameDecision {
    ProviderSseFirstFrameDecision::InvalidEvent {
        code: PROVIDER_RESPONSE_SSE_EVENT_INVALID_CODE,
        message,
    }
}

/// Shared first-frame guard classification for Direct and Relay provider SSE
/// streams. Both paths consume the same incremental decoder and semantic
/// classifier; only the transport/error projection stays in runtime.
pub fn classify_provider_sse_first_frame_fields(
    provider_protocol: ProviderSseProtocol,
    fields: &[SseField],
    allow_responses_incomplete: bool,
    validate_responses_event: bool,
    probe: &impl ProviderSseCodecProbe,
) -> ProviderSseFirstFrameDecision {
    let data = match normalize_v3_provider_sse_json_data_for_event_name(provider_protocol, fields) {
        Ok(data) => data,
        Err(message) => return first_frame_invalid(message),
    };
    if data.trim() == "[DONE]" || is_v3_provider_sse_transport_keepalive_data(&data) {
        return ProviderSseFirstFrameDecision::ContinueBuffering;
    }
    if allow_responses_incomplete && provider_protocol == ProviderSseProtocol::Responses {
        let terminal = serde_json::from_str::<Value>(&data).ok();
        if terminal
            .as_ref()
            .and_then(|event| event.get("type"))
            .and_then(Value::as_str)
            == Some("response.incomplete")
            && matches!(
                terminal.as_ref().and_then(|event| {
                    event
                        .pointer("/response/incomplete_details/reason")
                        .or_else(|| event.pointer("/incomplete_details/reason"))
                        .and_then(Value::as_str)
                }),
                Some("max_output_tokens" | "content_filter")
            )
        {
            return ProviderSseFirstFrameDecision::StartClientStream;
        }
    }
    let parsed = match classify_v3_provider_sse_json_data(provider_protocol, &data, probe) {
        Ok(parsed) => parsed,
        Err(message) => return first_frame_invalid(message),
    };
    let Some(outcome) = parsed else {
        return ProviderSseFirstFrameDecision::ContinueBuffering;
    };
    if validate_responses_event && provider_protocol == ProviderSseProtocol::Responses {
        let event = match parse_v3_provider_sse_json_data(&data) {
            Ok(Some(event)) => event,
            Ok(None) => {
                return first_frame_invalid(
                    "provider Responses SSE semantic event is empty".to_owned(),
                )
            }
            Err(message) => return first_frame_invalid(message),
        };
        if event
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|event_type| event_type.starts_with("response."))
        {
            if let Err(error) =
                crate::sse_trees::responses_sse_tree::classify_v3_responses_sse_event(&event)
            {
                return first_frame_invalid(error.to_string());
            }
        }
    }
    match outcome {
        ProviderSseFrameOutcome::ContinueBuffering => {
            ProviderSseFirstFrameDecision::ContinueBuffering
        }
        ProviderSseFrameOutcome::StartClientStream
        | ProviderSseFrameOutcome::Terminal
        | ProviderSseFrameOutcome::TerminalWithoutOutput => {
            ProviderSseFirstFrameDecision::StartClientStream
        }
        ProviderSseFrameOutcome::Failure { code, message } => {
            // A flat failure carries diagnostics, not an application error envelope.
            let application_event = match parse_v3_provider_sse_json_data(&data) {
                Ok(event) => ["/error", "/response/error"]
                    .iter()
                    .filter_map(|path| event.as_ref()?.pointer(path))
                    .any(|error| error.is_object()),
                Err(message) => return first_frame_invalid(message),
            };
            ProviderSseFirstFrameDecision::ProviderFailure {
                application_event,
                code,
                message,
            }
        }
    }
}
