// @chip:circuit-pure
//! Bidirectional tool namespace encoding and compat response restoration.

use crate::profiles::{lookup_profile_row, COMPAT_PROFILES};
use pipeline_runtime::operators::{cmp, identity, logic, lut, mux};
use serde_json::{Map, Value};

/// Wire function name prefix used for custom tools projected as Responses function calls.
pub const CUSTOM_TOOL_WIRE_PREFIX: &str = "routecodex_custom__";

const NS_ESC: &str = "__rc";
const NS_SANITIZE_RULES: &[(&str, &str)] = &[
    ("__rc", "__rce"),
    (".", "__rcd"),
    ("/", "__rcs"),
    (":", "__rcc"),
];
const NS_RESTORE_CODES: &[(char, &str)] = &[
    ('e', "__rc"),
    ('d', "."),
    ('s', "/"),
    ('c', ":"),
];

const TOOL_ENVELOPE_TYPES: &[&str] = &[
    "function",
    "custom",
    "function_call",
    "custom_tool_call",
    "tool_use",
];

const MINIMAX_SENTINEL: &str = "]<]minimax[>[";
const MINIMAX_THINK_PREFIXES: &[&str] = &["<think\r\n", "<think\n", "<think"];

type ResponseRestoreFn = fn(Value) -> Value;

const RESPONSE_RESTORE_DISPATCH: &[(&str, ResponseRestoreFn)] = &[
    ("compat:passthrough", restore_passthrough),
    ("chat:openai", restore_passthrough),
    ("chat:minimax", restore_minimax_value),
    ("chat:opencode-zen-tcm", restore_namespaced_response),
    ("anthropic:goaichat", restore_namespaced_response),
    ("responses:custom-tool-function", restore_custom_tool_response),
    ("responses:deepseek-console-go", restore_custom_tool_response),
    ("responses:xingchiapi-agent-message", restore_namespaced_response),
];

/// Encode a tool name containing `.`, `/`, or `:` into a deterministic, reversible
/// safe identifier free of dots, slashes, and colons.
pub fn sanitize_tool_namespace(name: &str) -> String {
    NS_SANITIZE_RULES
        .iter()
        .fold(name.to_owned(), |acc, (from, to)| acc.replace(from, to))
}

fn decode_ns_chunk(chunk: &str) -> (&'static str, &str) {
    chunk
        .chars()
        .next()
        .and_then(|ch| {
            lut::lookup_unique(NS_RESTORE_CODES, |(code, _)| cmp::eq(*code, ch))
                .ok()
                .map(|(_, lit)| (*lit, &chunk[ch.len_utf8()..]))
        })
        .unwrap_or((NS_ESC, chunk))
}

/// Decode a tool name previously encoded by [`sanitize_tool_namespace`].
pub fn restore_tool_namespace(sanitized: &str) -> String {
    let parts: Vec<&str> = sanitized.split(NS_ESC).collect();
    parts
        .split_first()
        .map(|(head, tail)| {
            tail.iter().fold((*head).to_owned(), |mut acc, chunk| {
                let (decoded, rest) = decode_ns_chunk(chunk);
                acc.push_str(decoded);
                acc.push_str(rest);
                acc
            })
        })
        .unwrap_or_default()
}

/// Restore compat-transformed upstream response payloads according to `profile`.
///
/// `None`, blank strings, `"compat:passthrough"`, `"default"`, and unknown profile
/// names return `body` untouched.
pub fn restore_compat_response(profile: Option<&str>, body: Value) -> Value {
    let handler = profile
        .map(str::trim)
        .filter(|name| logic::not(name.is_empty()))
        .and_then(|name| lookup_profile_row(COMPAT_PROFILES, name).ok())
        .and_then(|(canonical, _)| {
            lut::lookup_unique(RESPONSE_RESTORE_DISPATCH, |(label, _)| {
                identity::key_eq(*label, *canonical)
            })
            .ok()
        })
        .map(|(_, f)| *f)
        .unwrap_or(restore_passthrough);
    handler(body)
}

fn restore_passthrough(body: Value) -> Value {
    body
}

fn strip_minimax_sentinel(text: &str) -> String {
    let has_sentinel = text.contains(MINIMAX_SENTINEL);
    let no_sentinel = text.replace(MINIMAX_SENTINEL, "");
    let without_think = MINIMAX_THINK_PREFIXES
        .iter()
        .filter_map(|prefix| no_sentinel.strip_prefix(prefix))
        .next()
        .unwrap_or(&no_sentinel)
        .to_owned();
    let trimmed = without_think
        .trim_start_matches(['\r', '\n', ' ', '\t'])
        .strip_prefix("<continue")
        .map(str::to_owned)
        .unwrap_or(without_think);
    mux::mux2_owned(has_sentinel, trimmed, text.to_owned())
}

fn restore_minimax_value(value: Value) -> Value {
    value
        .as_str()
        .map(|text| Value::String(strip_minimax_sentinel(text)))
        .or_else(|| {
            value.as_array().map(|items| {
                Value::Array(items.iter().cloned().map(restore_minimax_value).collect())
            })
        })
        .or_else(|| {
            value.as_object().map(|map| {
                Value::Object(
                    map.iter()
                        .map(|(k, v)| (k.clone(), restore_minimax_value(v.clone())))
                        .collect(),
                )
            })
        })
        .unwrap_or(value)
}

fn is_tool_envelope(obj: &Map<String, Value>) -> bool {
    let has_fn = obj.get("function").is_some_and(Value::is_object);
    let kind_match = obj
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            lut::lookup_unique(TOOL_ENVELOPE_TYPES, |entry| identity::key_eq(*entry, kind))
                .is_ok()
        });
    logic::or(has_fn, kind_match)
}

fn restore_name_field(obj: &mut Map<String, Value>) {
    let restored = obj
        .get("name")
        .and_then(Value::as_str)
        .map(restore_tool_namespace);
    restored.into_iter().for_each(|name| {
        obj.insert("name".to_owned(), Value::String(name));
    });
}

fn restore_namespaced_item(item: Value) -> Value {
    item.as_object()
        .filter(|obj| is_tool_envelope(obj))
        .map(|obj| {
            let mut next = obj.clone();
            let has_fn_obj = next.get("function").is_some_and(Value::is_object);
            next.get_mut("function")
                .and_then(Value::as_object_mut)
                .into_iter()
                .for_each(restore_name_field);
            mux::gate_opt(logic::not(has_fn_obj), ())
                .into_iter()
                .for_each(|()| restore_name_field(&mut next));
            Value::Object(next)
        })
        .unwrap_or(item)
}

fn unwrap_custom_input(raw_args: &Value) -> Option<Value> {
    let text = raw_args.as_str()?;
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|parsed| parsed.get("input").cloned())
        .or_else(|| Some(Value::String(text.to_owned())))
}

fn restore_custom_tool_item(item: Value) -> Value {
    let custom_restored = item.as_object().and_then(|obj| {
        let is_fn_call = cmp::eq(obj.get("type").and_then(Value::as_str), Some("function_call"));
        let stripped = obj
            .get("name")
            .and_then(Value::as_str)
            .and_then(|name| name.strip_prefix(CUSTOM_TOOL_WIRE_PREFIX));
        let raw_name = mux::gate_opt(is_fn_call, stripped).flatten()?;
        let mut next = obj.clone();
        next.insert("type".to_owned(), Value::String("custom_tool_call".to_owned()));
        next.insert("name".to_owned(), Value::String(restore_tool_namespace(raw_name)));
        obj.get("arguments")
            .and_then(unwrap_custom_input)
            .into_iter()
            .for_each(|input_val| {
                next.remove("arguments");
                next.insert("input".to_owned(), input_val);
            });
        Some(Value::Object(next))
    });
    custom_restored.unwrap_or_else(|| restore_namespaced_item(item))
}

fn map_array_field(mut obj: Map<String, Value>, key: &str, f: fn(Value) -> Value) -> Map<String, Value> {
    let mapped = obj
        .get(key)
        .and_then(Value::as_array)
        .map(|items| Value::Array(items.iter().cloned().map(f).collect()));
    mapped.into_iter().for_each(|val| {
        obj.insert(key.to_owned(), val);
    });
    obj
}

fn map_choice_tool_calls(choice: Value, f: fn(Value) -> Value) -> Value {
    choice
        .as_object()
        .cloned()
        .map(|mut obj| {
            let mapped_msg = obj
                .get("message")
                .and_then(Value::as_object)
                .cloned()
                .map(|msg| Value::Object(map_array_field(msg, "tool_calls", f)));
            mapped_msg.into_iter().for_each(|val| {
                obj.insert("message".to_owned(), val);
            });
            Value::Object(obj)
        })
        .unwrap_or(choice)
}

fn rewrite_response_tool_items(body: Value, f: fn(Value) -> Value) -> Value {
    body.as_object()
        .cloned()
        .map(|obj| {
            let obj = map_array_field(obj, "output", f);
            let obj = map_array_field(obj, "content", f);
            let mapped_choices = obj.get("choices").and_then(Value::as_array).map(|choices| {
                Value::Array(
                    choices
                        .iter()
                        .cloned()
                        .map(|choice| map_choice_tool_calls(choice, f))
                        .collect(),
                )
            });
            let mut obj = obj;
            mapped_choices.into_iter().for_each(|val| {
                obj.insert("choices".to_owned(), val);
            });
            Value::Object(obj)
        })
        .unwrap_or(body)
}

fn restore_namespaced_response(body: Value) -> Value {
    rewrite_response_tool_items(body, restore_namespaced_item)
}

fn restore_custom_tool_response(body: Value) -> Value {
    rewrite_response_tool_items(body, restore_custom_tool_item)
}
