// @chip:circuit-pure
//! Pure HTTP console metadata extraction and Gemini route action parsing.

use axum::http::HeaderMap;
use pipeline_runtime::operators::{logic, mux};
use serde_json::{json, Value};
use v4_router::ProviderHealthState;

pub(crate) const SSE_KEEPALIVE_INTERVAL_MS: u64 = 15_000;
pub(crate) const SSE_KEEPALIVE_FRAME: &[u8] = b": keep-alive\n\n";
pub(crate) const SERVER_DRAIN_TIMEOUT_MS: u64 = 8_000;

pub(super) struct ConsoleRequestMeta {
    pub session_id: Option<String>,
    pub project: Option<String>,
    pub color_key: Option<String>,
}

pub(super) fn build_health_payload(
    generation: u64,
    supervisor_pid: u32,
    server_id: &str,
    port: u16,
) -> Value {
    json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "generation": generation,
        "supervisor_pid": supervisor_pid,
        "server_id": server_id,
        "port": port,
    })
}

pub(super) fn build_inspect_payload(snapshot: Vec<(String, ProviderHealthState)>) -> Value {
    let mut payload = v4_ontology::registry::inspect_ontology_json();
    let health_rows: Vec<Value> = snapshot
        .into_iter()
        .map(|(provider, health)| json!({ "provider": provider, "state": format!("{health:?}") }))
        .collect();
    payload.as_object_mut().into_iter().for_each(|obj| {
        obj.insert("provider_health".to_owned(), Value::Array(health_rows.clone()));
    });
    payload
}

const CACHE_KEY_HEADERS: &[&str] = &[
    "x-prompt-cache-key",
    "prompt-cache-key",
    "prompt_cache_key",
    "prompt-cache-id",
    "prompt_cache_id",
];

const SESSION_HEADERS: &[&str] = &[
    "session-id",
    "session_id",
    "x-session-id",
    "x-routecodex-session-id",
    "x-rcc-session-id",
    "thread-id",
    "thread_id",
    "conversation-id",
    "conversation_id",
    "x-conversation-id",
    "x-routecodex-conversation-id",
];

const WORKDIR_HEADERS: &[&str] = &["x-routecodex-workdir", "x-rcc-workdir", "x-workdir"];

const WORKDIR_TEXT_MARKERS: &[&str] = &["Current workspace: ", "Working directory: "];

const BODY_MESSAGE_KEYS: &[&str] = &["messages", "input"];

const CLIENT_UA_RULES: &[(&str, &str)] = &[("codex", "codex"), ("claude", "claude")];

fn first_non_empty<'a>(
    keys: &[&str],
    mut lookup: impl FnMut(&str) -> Option<&'a str>,
) -> Option<String> {
    keys.iter().find_map(|key| {
        lookup(key)
            .map(str::trim)
            .filter(|s| logic::not(s.is_empty()))
            .map(str::to_owned)
    })
}

fn first_header(headers: &HeaderMap, names: &[&str]) -> Option<String> {
    first_non_empty(names, |name| headers.get(name).and_then(|v| v.to_str().ok()))
}

fn extract_quoted_after(text: &str, marker: &str) -> Option<String> {
    text.find(marker)
        .and_then(|idx| text[idx + marker.len()..].trim_start().strip_prefix('"'))
        .and_then(|after_q| after_q.find('"').map(|end| after_q[..end].trim()))
        .filter(|cwd| logic::not(cwd.is_empty()))
        .map(str::to_owned)
}

fn extract_tag_cwd(text: &str) -> Option<String> {
    text.find("<cwd>")
        .map(|idx| &text[idx + "<cwd>".len()..])
        .and_then(|tail| tail.find("</cwd>").map(|end| tail[..end].trim()))
        .filter(|cwd| logic::not(cwd.is_empty()))
        .map(str::to_owned)
}

fn extract_cwd_from_text(text: &str) -> Option<String> {
    WORKDIR_TEXT_MARKERS
        .iter()
        .find_map(|marker| extract_quoted_after(text, marker))
        .or_else(|| extract_tag_cwd(text))
}

fn is_system_or_developer_role(item: &Value) -> bool {
    let role = item.get("role").and_then(Value::as_str).unwrap_or("");
    logic::or(
        role.is_empty(),
        logic::or(
            role.eq_ignore_ascii_case("system"),
            role.eq_ignore_ascii_case("developer"),
        ),
    )
}

fn item_content_text(item: &Value) -> Option<String> {
    item.get("content").and_then(|content| {
        content.as_str().map(str::to_owned).or_else(|| {
            content.as_array().map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        })
    })
}

fn extract_body_workdir(req_body: &Value) -> Option<String> {
    req_body
        .get("instructions")
        .and_then(Value::as_str)
        .and_then(extract_cwd_from_text)
        .or_else(|| {
            BODY_MESSAGE_KEYS
                .iter()
                .filter_map(|key| req_body.get(*key).and_then(Value::as_array))
                .flat_map(|arr| arr.iter())
                .filter(|item| is_system_or_developer_role(item))
                .filter_map(item_content_text)
                .find_map(|text| extract_cwd_from_text(&text))
        })
}

fn project_basename(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    mux::gate_opt(logic::not(trimmed.is_empty()), trimmed)
        .and_then(|t| {
            std::path::Path::new(t)
                .file_name()
                .and_then(|s| s.to_str())
                .or_else(|| {
                    t.rsplit(['/', '\\'])
                        .filter(|s| logic::not(s.trim().is_empty()))
                        .next()
                })
        })
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
        .map(str::to_owned)
}

fn first_json_str(obj: Option<&Value>, keys: &[&str]) -> Option<String> {
    let target = obj?;
    first_non_empty(keys, |key| target.get(key).and_then(Value::as_str))
}

fn extract_body_cache_key(req_body: &Value) -> Option<String> {
    first_json_str(Some(req_body), &["prompt_cache_key", "prompt_cache_id"]).or_else(|| {
        first_json_str(
            req_body.get("metadata"),
            &["prompt_cache_key", "prompt_cache_id"],
        )
    })
}

fn extract_body_session_or_cache_key(req_body: &Value) -> Option<String> {
    extract_body_cache_key(req_body)
        .or_else(|| {
            first_json_str(
                Some(req_body),
                &["session_id", "conversation_id", "thread_id"],
            )
        })
        .or_else(|| {
            first_json_str(
                req_body.get("metadata"),
                &["session_id", "conversation_id", "user_id"],
            )
        })
        .or_else(|| first_json_str(Some(req_body), &["user"]))
}

fn detect_client_label(headers: &HeaderMap) -> Option<&'static str> {
    let ua = first_header(headers, &["user-agent", "originator"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    CLIENT_UA_RULES
        .iter()
        .find_map(|(needle, label)| mux::gate_opt(ua.contains(needle), *label))
}

fn fallback_color_key(client: Option<&str>, project: Option<&str>) -> Option<String> {
    client
        .zip(project)
        .map(|(c, p)| format!("rcc-session:{c}:{p}"))
        .or_else(|| client.map(|c| format!("rcc-session:{c}")))
        .or_else(|| project.map(|p| format!("rcc-session:{p}")))
}

pub(super) fn extract_console_meta(headers: &HeaderMap, req_body: &Value) -> ConsoleRequestMeta {
    let prompt_cache_key =
        first_header(headers, CACHE_KEY_HEADERS).or_else(|| extract_body_cache_key(req_body));
    let session_id = first_header(headers, SESSION_HEADERS)
        .or_else(|| extract_body_session_or_cache_key(req_body));
    let project = first_header(headers, WORKDIR_HEADERS)
        .or_else(|| extract_body_workdir(req_body))
        .and_then(|raw| project_basename(&raw));
    let client = detect_client_label(headers);
    let color_key = prompt_cache_key
        .or_else(|| session_id.clone())
        .or_else(|| fallback_color_key(client, project.as_deref()));

    ConsoleRequestMeta {
        session_id,
        project,
        color_key,
    }
}

pub(super) fn parse_gemini_model_action(raw: &str) -> Result<(String, bool), &'static str> {
    let trimmed = raw.trim().trim_start_matches('/');
    trimmed
        .strip_suffix(":streamGenerateContent")
        .map(|m| (m, true))
        .or_else(|| trimmed.strip_suffix(":generateContent").map(|m| (m, false)))
        .ok_or("UNSUPPORTED_GEMINI_ACTION")
        .and_then(|(model, stream)| {
            mux::gate_opt(logic::not(model.is_empty()), (model.to_owned(), stream))
                .ok_or("EMPTY_GEMINI_MODEL")
        })
}
