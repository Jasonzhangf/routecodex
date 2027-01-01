//! Thin WebUI shell for provider `config.v2.toml` inspection, validated atomic save,
//! and isolated live provider test probes.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use axum::http::StatusCode;
use serde_json::{json, Value};
use uuid::Uuid;
use v4_compat::restore_compat_response;
use v4_config::{validate_external_provider_override, ConfigManifest};
use v4_ontology::sealed::{issue_dispatch_auth, AttemptId, ProviderId, SealedState};
use v4_ontology::states::{
    ActiveKeySlotEvent, ActiveKeySlotState, ACTIVE_KEY_SLOT_TRANSITIONS,
};
use v4_protocol::{normalize_upstream_response, WireProtocol};
use v4_router::HealthStore;
use v4_transport::{execute_attempt, ProviderAttemptOutcome};

use crate::access_log::{sanitize_error_hint, unix_ts_ms};
use crate::candidate_plan::resolve_effective_target;
use crate::driver::{build_outbound_request, resolve_provider_key};
use crate::slot_store::SlotStore;
use crate::webui::build_providers_json;

pub const PROBE_TIMEOUT_MS: u64 = 15_000;
const MASK_PLACEHOLDER: &str = "***";
const PROVIDER_FILE_NAME: &str = "config.v2.toml";
const MAX_REPLY_PREVIEW_CHARS: usize = 200;
const INLINE_KEY_FIELDS: &[&str] = &["api_key", "apiKey"];

fn err_response(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Value) {
    (
        status,
        json!({
            "ok": false,
            "error": code,
            "message": message.into(),
        }),
    )
}

fn parse_provider_id(raw: &str) -> Result<ProviderId, (StatusCode, Value)> {
    ProviderId::parse(raw).map_err(|code| {
        err_response(
            StatusCode::BAD_REQUEST,
            code,
            "provider id contains invalid characters or path traversal tokens",
        )
    })
}

fn provider_config_file(config_path: Option<&Path>, pid: &ProviderId) -> Option<PathBuf> {
    let parent = config_path?.parent()?;
    Some(
        parent
            .join("provider")
            .join(pid.as_str())
            .join(PROVIDER_FILE_NAME),
    )
}

fn extract_provider_summary(
    manifest: &ConfigManifest,
    health: &HealthStore,
    slots: &SlotStore,
    pid: &ProviderId,
) -> Option<Value> {
    let payload = build_providers_json(manifest, health, slots);
    payload
        .get("providers")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(pid.as_str()))
                .cloned()
        })
}

fn is_ident_boundary(ch: Option<char>) -> bool {
    match ch {
        None => true,
        Some(c) => matches!(c, ' ' | '\t' | '{' | ',' | '.'),
    }
}

fn find_quoted_span(s: &str, start: usize) -> Option<(usize, usize, char)> {
    let bytes = s.as_bytes();
    let quote = *bytes.get(start)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if quote == b'"' && b == b'\\' {
            i += 2;
            continue;
        }
        if b == quote {
            return Some((start + 1, i, quote as char));
        }
        i += 1;
    }
    None
}

fn find_key_value_span(line: &str, from: usize, field: &str) -> Option<(usize, usize, usize, char)> {
    let mut pos = from;
    while let Some(rel) = line[pos..].find(field) {
        let idx = pos + rel;
        let prev = line[..idx].chars().next_back();
        let after_key = idx + field.len();
        let prefix_hash = line[..idx].contains('#') && !line[..idx].contains('"') && !line[..idx].contains('\'');
        if prefix_hash {
            return None;
        }
        if !is_ident_boundary(prev) {
            pos = after_key;
            continue;
        }
        let mut cursor = after_key;
        let bytes = line.as_bytes();
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            pos = after_key;
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if let Some((val_start, val_end, quote)) = find_quoted_span(line, cursor) {
            return Some((idx, val_start, val_end, quote));
        }
        pos = after_key;
    }
    None
}

fn extract_inline_alias(line: &str) -> Option<String> {
    let (_, val_start, val_end, _) = find_key_value_span(line, 0, "alias")?;
    let val = line[val_start..val_end].trim();
    (!val.is_empty()).then(|| val.to_owned())
}

fn parse_section_header(trimmed: &str) -> Option<&str> {
    if let Some(inner) = trimmed.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
        return Some(inner.trim());
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some(inner.trim());
    }
    None
}

fn next_key_match(line: &str, from: usize) -> Option<(usize, &'static str, usize, usize, char)> {
    let mut best: Option<(usize, &'static str, usize, usize, char)> = None;
    for &field in INLINE_KEY_FIELDS {
        if let Some((key_idx, val_start, val_end, quote)) = find_key_value_span(line, from, field) {
            let replace = match best {
                None => true,
                Some((b_idx, _, _, _, _)) => key_idx < b_idx,
            };
            if replace {
                best = Some((key_idx, field, val_start, val_end, quote));
            }
        }
    }
    best
}

fn slot_key(section: &str, alias: Option<&str>, idx: usize, field: &str) -> String {
    match alias {
        Some(a) => format!("{section}|alias={a}|{field}"),
        None => format!("{section}|#{idx}|{field}"),
    }
}

struct KeyLineCtx {
    section: String,
    block_alias: Option<String>,
    section_idx: usize,
}

impl KeyLineCtx {
    fn new() -> Self {
        Self {
            section: String::new(),
            block_alias: None,
            section_idx: 0,
        }
    }

    fn observe_line(&mut self, line: &str) -> Option<String> {
        if let Some(hdr) = parse_section_header(line.trim()) {
            self.section = hdr.to_owned();
            self.block_alias = None;
            self.section_idx = 0;
            return None;
        }
        let inline_alias = extract_inline_alias(line);
        if let Some(a) = inline_alias.as_ref() {
            if !line.contains('{') {
                self.block_alias = Some(a.clone());
            }
        }
        inline_alias.or_else(|| self.block_alias.clone())
    }

    fn next_slot_key(&mut self, alias: Option<&str>, field: &str) -> String {
        let key = slot_key(&self.section, alias, self.section_idx, field);
        self.section_idx += 1;
        key
    }
}

/// Replace every inline `api_key = "..."` / `apiKey = "..."` literal with `"***"`.
pub fn mask_inline_api_keys(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for chunk in raw.split_inclusive('\n') {
        let (line, ending) = chunk.strip_suffix('\n').map_or((chunk, ""), |l| (l, "\n"));
        if line.trim_start().starts_with('#') {
            out.push_str(line);
            out.push_str(ending);
            continue;
        }
        let mut cursor = 0usize;
        while let Some((_, _, val_start, val_end, _)) = next_key_match(line, cursor) {
            out.push_str(&line[cursor..val_start]);
            out.push_str(MASK_PLACEHOLDER);
            cursor = val_end;
        }
        out.push_str(&line[cursor..]);
        out.push_str(ending);
    }
    out
}

fn collect_existing_api_keys(existing: &str) -> (BTreeMap<String, Option<String>>, Vec<String>) {
    let mut map: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut all_secrets = Vec::new();
    let mut ctx = KeyLineCtx::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let alias = ctx.observe_line(line);
        let mut cursor = 0usize;
        while let Some((_, field, val_start, val_end, _)) = next_key_match(line, cursor) {
            let value = &line[val_start..val_end];
            if value != MASK_PLACEHOLDER {
                let key = ctx.next_slot_key(alias.as_deref(), field);
                map.entry(key)
                    .and_modify(|slot| *slot = None)
                    .or_insert_with(|| Some(value.to_owned()));
                if !value.is_empty() {
                    all_secrets.push(value.to_owned());
                }
            } else {
                ctx.section_idx += 1;
            }
            cursor = val_end + 1;
        }
    }
    (map, all_secrets)
}

/// Restore inline `api_key`/`apiKey` `"***"` placeholders from matching entries in `existing`.
///
/// Matches per TOML section by `(section, alias, field_name)` when an alias is present in the
/// `[[...]]` block or inline table, else `(section, local_index, field_name)`.
/// Duplicate existing keys or unmatched `"***"` placeholders fail closed with an error.
pub fn restore_masked_api_keys(existing: &str, proposed: &str) -> Result<String, String> {
    let (existing_map, _) = collect_existing_api_keys(existing);
    let mut out = String::with_capacity(proposed.len());
    let mut ctx = KeyLineCtx::new();
    for chunk in proposed.split_inclusive('\n') {
        let (line, ending) = chunk.strip_suffix('\n').map_or((chunk, ""), |l| (l, "\n"));
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push_str(line);
            out.push_str(ending);
            continue;
        }
        let alias = ctx.observe_line(line);
        let mut cursor = 0usize;
        while let Some((_, field, val_start, val_end, _)) = next_key_match(line, cursor) {
            let value = &line[val_start..val_end];
            out.push_str(&line[cursor..val_start]);
            let key = ctx.next_slot_key(alias.as_deref(), field);
            if value == MASK_PLACEHOLDER {
                match existing_map.get(&key) {
                    Some(Some(orig)) => out.push_str(orig),
                    Some(None) => return Err(format!("API_KEY_PLACEHOLDER_AMBIGUOUS: duplicate key `{key}`")),
                    None => return Err(format!("API_KEY_PLACEHOLDER_UNMATCHED: no existing secret matches `{key}`")),
                }
            } else {
                out.push_str(value);
            }
            cursor = val_end;
        }
        out.push_str(&line[cursor..]);
        out.push_str(ending);
    }
    Ok(out)
}

fn scrub_secrets(raw: &str, secrets: &[String]) -> String {
    let mut out = raw.to_owned();
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|err| format!("failed to open temp file: {err}"))?;
    file.write_all(bytes)
        .map_err(|err| format!("failed to write file: {err}"))?;
    file.sync_all()
        .map_err(|err| format!("failed to sync file: {err}"))?;
    Ok(())
}

fn atomic_backup_and_save(target: &Path, existing_bytes: &[u8], new_bytes: &[u8]) -> Result<String, String> {
    let parent = target
        .parent()
        .ok_or_else(|| "provider config has no parent directory".to_owned())?;
    let ts_ms = unix_ts_ms();
    let backup_name = format!("{PROVIDER_FILE_NAME}.bak-{ts_ms}");
    let backup_path = parent.join(&backup_name);
    write_private_file(&backup_path, existing_bytes)
        .map_err(|err| format!("BACKUP_WRITE_FAILED: {err}"))?;

    let tmp_name = format!("{PROVIDER_FILE_NAME}.tmp-{}-{ts_ms}", std::process::id());
    let tmp_path = parent.join(&tmp_name);
    if let Err(err) = write_private_file(&tmp_path, new_bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("TEMP_WRITE_FAILED: {err}"));
    }
    if let Err(err) = std::fs::rename(&tmp_path, target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("ATOMIC_RENAME_FAILED: {err}"));
    }
    Ok(backup_name)
}

/// Handle `GET /_routecodex/api/providers/:id`.
pub fn get_provider_detail(
    manifest: &ConfigManifest,
    health: &HealthStore,
    slots: &SlotStore,
    config_path: Option<&Path>,
    raw_id: &str,
) -> (StatusCode, Value) {
    let pid = match parse_provider_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(summary) = extract_provider_summary(manifest, health, slots, &pid) else {
        return err_response(
            StatusCode::NOT_FOUND,
            "PROVIDER_NOT_FOUND",
            format!("provider `{}` is not registered in active manifest", pid.as_str()),
        );
    };
    let interfaces: Vec<String> = manifest
        .provider(&pid)
        .map(|p| p.interfaces().keys().cloned().collect())
        .unwrap_or_default();

    let (editable, file_name, toml_text) = match provider_config_file(config_path, &pid) {
        Some(path) if path.is_file() => match std::fs::read_to_string(&path) {
            Ok(raw) => (
                true,
                Value::String(PROVIDER_FILE_NAME.to_owned()),
                Value::String(mask_inline_api_keys(&raw)),
            ),
            Err(err) => {
                return err_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "PROVIDER_FILE_READ_FAILED",
                    format!("failed to read {PROVIDER_FILE_NAME}: {err}"),
                );
            }
        },
        _ => (false, Value::Null, Value::Null),
    };

    (
        StatusCode::OK,
        json!({
            "summary": summary,
            "interfaces": interfaces,
            "editable": editable,
            "file_name": file_name,
            "toml": toml_text,
        }),
    )
}

/// Handle `PUT /_routecodex/api/providers/:id`.
pub fn save_provider_toml(
    health: &HealthStore,
    slots: &SlotStore,
    config_path: Option<&Path>,
    raw_id: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let pid = match parse_provider_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(cfg_path) = config_path else {
        return err_response(
            StatusCode::BAD_REQUEST,
            "CONFIG_PATH_UNSET",
            "server was started without a writable config path",
        );
    };
    let Some(target_file) = provider_config_file(Some(cfg_path), &pid) else {
        return err_response(
            StatusCode::BAD_REQUEST,
            "CONFIG_PATH_INVALID",
            "cannot resolve provider config directory",
        );
    };
    if !target_file.is_file() {
        return err_response(
            StatusCode::NOT_FOUND,
            "PROVIDER_FILE_NOT_FOUND",
            format!("editable {PROVIDER_FILE_NAME} does not exist for `{}`", pid.as_str()),
        );
    }
    let Some(submitted_toml) = body.get("toml").and_then(Value::as_str) else {
        return err_response(
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST_BODY",
            "expected JSON object with string field `toml`",
        );
    };
    let existing_raw = match std::fs::read_to_string(&target_file) {
        Ok(s) => s,
        Err(err) => {
            return err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "PROVIDER_FILE_READ_FAILED",
                format!("failed to read existing {PROVIDER_FILE_NAME}: {err}"),
            );
        }
    };
    let (_, existing_secrets) = collect_existing_api_keys(&existing_raw);
    let restored_toml = match restore_masked_api_keys(&existing_raw, submitted_toml) {
        Ok(s) => s,
        Err(msg) => {
            let safe = scrub_secrets(&msg, &existing_secrets);
            return err_response(StatusCode::BAD_REQUEST, "API_KEY_PLACEHOLDER_ERROR", safe);
        }
    };

    let validated = match validate_external_provider_override(cfg_path, pid.as_str(), &restored_toml)
    {
        Ok(manifest) => manifest,
        Err(err) => {
            let safe = scrub_secrets(err.message(), &existing_secrets);
            return err_response(StatusCode::BAD_REQUEST, err.code(), safe);
        }
    };

    let backup_name = match atomic_backup_and_save(
        &target_file,
        existing_raw.as_bytes(),
        restored_toml.as_bytes(),
    ) {
        Ok(name) => name,
        Err(err) => {
            let safe = scrub_secrets(&err, &existing_secrets);
            return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_SAVE_FAILED", safe);
        }
    };

    let summary = extract_provider_summary(&validated, health, slots, &pid);
    (
        StatusCode::OK,
        json!({
            "ok": true,
            "restart_required": true,
            "backup": backup_name,
            "summary": summary,
        }),
    )
}

fn extract_reply_preview(body: &Value, secret: &str) -> Option<String> {
    let raw = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .or_else(|| {
            body.get("output")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter().find(|it| {
                        it.get("type").and_then(Value::as_str) == Some("message")
                    })
                })
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
                .and_then(|parts| parts.iter().find_map(|p| p.get("text").and_then(Value::as_str)))
        })?;
    let scrubbed = if !secret.is_empty() {
        raw.replace(secret, "[redacted]")
    } else {
        raw.to_owned()
    };
    let preview: String = scrubbed.trim().chars().take(MAX_REPLY_PREVIEW_CHARS).collect();
    (!preview.is_empty()).then_some(preview)
}

fn scrub_error_with_secret(raw: &str, secret: &str) -> String {
    let cleaned = if !secret.is_empty() && raw.contains(secret) {
        raw.replace(secret, "[redacted]")
    } else {
        raw.to_owned()
    };
    sanitize_error_hint(&cleaned)
}

fn opt_body_str(body: Option<&Value>, field: &str) -> Option<String> {
    body.and_then(|v| v.get(field))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn probe_reply(
    ok: bool,
    status: u16,
    started: Instant,
    provider: &str,
    model: &str,
    protocol: &str,
    reply_preview: Option<String>,
    error_hint: Option<String>,
) -> (StatusCode, Value) {
    (
        StatusCode::OK,
        json!({
            "ok": ok,
            "status": status,
            "latency_ms": started.elapsed().as_millis() as u64,
            "provider": provider,
            "model": model,
            "protocol": protocol,
            "reply_preview": reply_preview,
            "error_hint": error_hint,
        }),
    )
}

/// Handle `POST /_routecodex/api/providers/:id/test`.
///
/// Runs an isolated single-attempt probe with `timeout_ms: 15_000`.
/// Never mutates `HealthStore` or `SlotStore`.
pub async fn probe_provider(
    manifest: &ConfigManifest,
    raw_id: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let started = Instant::now();
    let pid = match parse_provider_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(provider) = manifest.provider(&pid) else {
        return err_response(
            StatusCode::NOT_FOUND,
            "PROVIDER_NOT_FOUND",
            format!("provider `{}` is not registered in active manifest", pid.as_str()),
        );
    };
    let Some(model) = opt_body_str(body, "model").or_else(|| provider.models().first().cloned()) else {
        return err_response(
            StatusCode::BAD_REQUEST,
            "MODEL_REQUIRED",
            "provider has no default model; specify `model` in request body",
        );
    };
    let iface_opt = opt_body_str(body, "interface");
    let (target_protocol, base_url, compat_profile, _) =
        match resolve_effective_target(provider, iface_opt.as_deref(), PROBE_TIMEOUT_MS) {
            Ok(resolved) => resolved,
            Err(err) => {
                return probe_reply(false, 0, started, pid.as_str(), &model, provider.protocol().as_str(), None, Some(sanitize_error_hint(&err)));
            }
        };
    let proto_label = target_protocol.as_str();
    let key_alias = provider.auth_entries().first().map(|e| e.alias()).unwrap_or("");
    let api_key = match resolve_provider_key(provider, key_alias) {
        Ok(key) => key,
        Err(err) => {
            return probe_reply(false, 0, started, pid.as_str(), &model, proto_label, None, Some(sanitize_error_hint(&err)));
        }
    };
    let probe_body = json!({
        "model": model,
        "messages": [{ "role": "user", "content": "reply with OK" }],
        "max_tokens": 16,
        "stream": false,
    });
    let mut wire_req = match build_outbound_request(
        WireProtocol::OpenAiChat, target_protocol, &base_url, compat_profile.as_deref(),
        PROBE_TIMEOUT_MS, PROBE_TIMEOUT_MS, provider.headers().to_vec(),
        &model, &probe_body, api_key.clone(), false,
    ) {
        Ok(req) => req,
        Err(err) => {
            return probe_reply(false, 0, started, pid.as_str(), &model, proto_label, None, Some(scrub_error_with_secret(&err, &api_key)));
        }
    };
    wire_req.timeout_ms = PROBE_TIMEOUT_MS;
    wire_req.sse_first_frame_timeout_ms = PROBE_TIMEOUT_MS;

    let slot = match SealedState::<ActiveKeySlotState>::init()
        .advance(ACTIVE_KEY_SLOT_TRANSITIONS, ActiveKeySlotEvent::Lease)
    {
        Ok((s, _)) => s,
        Err(err) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROBE_SLOT_FSM_ERROR", err),
    };
    let attempt_id = match AttemptId::parse(&format!("probe-{}", Uuid::new_v4().simple())) {
        Ok(id) => id,
        Err(err) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROBE_ATTEMPT_ID_ERROR", err),
    };
    let auth = match issue_dispatch_auth(&slot, pid.clone(), attempt_id) {
        Ok(a) => a,
        Err(err) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROBE_AUTH_ERROR", err),
    };

    match execute_attempt(auth, wire_req).await {
        ProviderAttemptOutcome::BufferedSuccess { status, body, folded_from_sse, .. } => {
            let norm_proto = if folded_from_sse { WireProtocol::OpenAiChat } else { target_protocol };
            let normalized = restore_compat_response(
                compat_profile.as_deref(),
                normalize_upstream_response(norm_proto, body),
            );
            let preview = extract_reply_preview(&normalized, &api_key);
            probe_reply(true, status, started, pid.as_str(), &model, proto_label, preview, None)
        }
        ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
            probe_reply(false, status, started, pid.as_str(), &model, proto_label, None, Some(scrub_error_with_secret(&body, &api_key)))
        }
        ProviderAttemptOutcome::TransportError { message } => {
            probe_reply(false, 0, started, pid.as_str(), &model, proto_label, None, Some(scrub_error_with_secret(&message, &api_key)))
        }
        ProviderAttemptOutcome::StreamingSuccess { status, .. } => {
            probe_reply(true, status, started, pid.as_str(), &model, proto_label, None, None)
        }
    }
}


#[cfg(test)]
#[path = "provider_ops_tests.rs"]
mod provider_ops_tests;
