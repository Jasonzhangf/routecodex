// @chip:circuit-pure
//! Wire protocol tables, execution mode PLA, and small shared JSON helpers.

use pipeline_runtime::operators::flag_lut::{FlagRow, IS, NOT};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{Map, Value};

/// Canonical wire protocol identifiers supported by RouteCodex V4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireProtocol {
    OpenAiChat,
    OpenAiResponses,
    AnthropicMessages,
    GeminiChat,
}

/// Static protocol endpoint row mapping wire labels to upstream HTTP paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireProtocolSpec {
    pub label: &'static str,
    pub protocol: WireProtocol,
    pub static_path: &'static str,
}

// @table:protocols id=v4.protocols.wire_endpoints object=ResponseDelivery
pub const WIRE_PROTOCOLS: &[WireProtocolSpec] = &[
    WireProtocolSpec {
        label: "openai-chat",
        protocol: WireProtocol::OpenAiChat,
        static_path: "/v1/chat/completions",
    },
    WireProtocolSpec {
        label: "openai-responses",
        protocol: WireProtocol::OpenAiResponses,
        static_path: "/v1/responses",
    },
    WireProtocolSpec {
        label: "anthropic-messages",
        protocol: WireProtocol::AnthropicMessages,
        static_path: "/v1/messages",
    },
    WireProtocolSpec {
        label: "gemini-chat",
        protocol: WireProtocol::GeminiChat,
        static_path: "",
    },
];

impl WireProtocol {
    /// Parse a wire protocol label strictly via `WIRE_PROTOCOLS`.
    pub fn from_label(label: &str) -> Result<Self, &'static str> {
        let trimmed = label.trim();
        lut::lookup_unique(WIRE_PROTOCOLS, |spec| cmp::eq(spec.label, trimmed))
            .map(|spec| spec.protocol)
    }

    /// Return the canonical label for this wire protocol via `WIRE_PROTOCOLS`.
    pub fn as_str(&self) -> &'static str {
        lut::lookup_unique(WIRE_PROTOCOLS, |spec| cmp::eq(spec.protocol, *self))
            .map(|spec| spec.label)
            .unwrap_or("openai-chat")
    }

    /// Resolve the upstream HTTP path for this protocol, model, and stream mode.
    pub fn upstream_path(&self, model: &str, stream: bool) -> String {
        let static_path = lut::lookup_unique(WIRE_PROTOCOLS, |spec| cmp::eq(spec.protocol, *self))
            .map(|spec| spec.static_path)
            .unwrap_or("/v1/chat/completions");
        let is_gemini = cmp::eq(*self, WireProtocol::GeminiChat);
        let gemini_action = mux::mux2(stream, "streamGenerateContent", "generateContent");
        mux::mux2_owned(
            is_gemini,
            format!("/v1beta/models/{model}:{gemini_action}"),
            static_path.to_owned(),
        )
    }
}

/// Request projection execution mode derived from entry vs target protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    Direct,
    Relay,
}

// Fact vector order: [is_same_protocol].
// @table:decisions id=v4.decisions.execution_mode object=ResponseDelivery hit=unique
pub const EXECUTION_MODE_PLA: &[FlagRow<ExecutionMode, 1>] = &[
    FlagRow {
        when: [IS],
        out: ExecutionMode::Direct,
    },
    FlagRow {
        when: [NOT],
        out: ExecutionMode::Relay,
    },
];

use crate::chat_settle::insert_if_present;

pub(crate) fn put_non_null(target: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    let filtered = value.filter(|v| logic::not(v.is_null()));
    insert_if_present(target, key, filtered);
}

pub(crate) fn json_str_or_empty(val: &Value, key: &str) -> String {
    val.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn parse_tool_args_object(raw: Option<&str>) -> Value {
    let parsed = raw.and_then(|s| serde_json::from_str::<Value>(s).ok());
    mux::mux_opt(parsed, Value::Object(Map::new()))
}

pub(crate) fn extract_text_from_parts(value: Option<&Value>) -> String {
    let direct = value
        .and_then(Value::as_str)
        .map(str::to_owned);
    let from_arr = value
        .and_then(Value::as_array)
        .map(|parts| {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|part| logic::not(crate::content_parts::is_thought_or_reasoning_part(part)))
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect();
            texts.join("")
        });
    direct.or(from_arr).unwrap_or_default()
}
