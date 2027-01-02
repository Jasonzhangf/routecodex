//! Thin WebUI shell for provider `config.v2.toml` inspection, validated atomic save,
//! and isolated live provider test probes.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

#[path = "provider_toml.rs"]
mod provider_toml;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use axum::http::StatusCode;
use serde_json::{json, Value};
use uuid::Uuid;
use v4_compat::restore_compat_response;
use v4_config::{validate_external_provider_override, ConfigManifest};
use v4_ontology::sealed::{issue_dispatch_auth, AttemptId, ProviderId, SealedState};
use v4_ontology::states::{ActiveKeySlotEvent, ActiveKeySlotState, ACTIVE_KEY_SLOT_TRANSITIONS};
use v4_protocol::{normalize_upstream_response, WireProtocol};
use v4_router::HealthStore;
use v4_transport::{execute_attempt, ProviderAttemptOutcome, ProviderWireRequest};

use crate::access_log::{sanitize_error_hint, unix_ts_ms};
use crate::candidate_plan::resolve_effective_target;
use crate::driver::{build_outbound_request, resolve_provider_key};
use v4_lifecycle::remove_file_ignoring_missing;
use crate::slot_store::SlotStore;

pub use provider_toml::{mask_inline_api_keys, restore_masked_api_keys};
use provider_toml::{
    collect_existing_api_keys, extract_provider_summary, extract_reply_preview, opt_body_str,
    scrub_error_with_secret, scrub_secrets, PROVIDER_FILE_NAME,
};

pub const PROBE_TIMEOUT_MS: u64 = 15_000;

fn err_response(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Value) {
    (status, json!({ "ok": false, "error": code, "message": message.into() }))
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
    config_path?
        .parent()
        .map(|parent| parent.join("provider").join(pid.as_str()).join(PROVIDER_FILE_NAME))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|err| format!("failed to open temp file: {err}"))?;
    file.write_all(bytes).map_err(|err| format!("failed to write file: {err}"))?;
    file.sync_all().map_err(|err| format!("failed to sync file: {err}"))
}

fn atomic_backup_and_save(
    target: &Path,
    existing_bytes: &[u8],
    new_bytes: &[u8],
) -> Result<String, String> {
    let parent = target.parent().ok_or_else(|| "provider config has no parent directory".to_owned())?;
    let ts_ms = unix_ts_ms();
    let backup_name = format!("{PROVIDER_FILE_NAME}.bak-{ts_ms}");
    write_private_file(&parent.join(&backup_name), existing_bytes)
        .map_err(|err| format!("BACKUP_WRITE_FAILED: {err}"))?;
    let tmp_path = parent.join(format!("{PROVIDER_FILE_NAME}.tmp-{}-{ts_ms}", std::process::id()));
    if let Err(err) = write_private_file(&tmp_path, new_bytes) {
        remove_file_ignoring_missing(&tmp_path, "provider_ops_tmp");
        return Err(format!("TEMP_WRITE_FAILED: {err}"));
    }
    if let Err(err) = std::fs::rename(&tmp_path, target) {
        remove_file_ignoring_missing(&tmp_path, "provider_ops_tmp");
        return Err(format!("ATOMIC_RENAME_FAILED: {err}"));
    }
    Ok(backup_name)
}

fn read_provider_toml_masked(
    config_path: Option<&Path>,
    pid: &ProviderId,
) -> Result<(bool, Value, Value), (StatusCode, Value)> {
    let Some(path) = provider_config_file(config_path, pid).filter(|p| p.is_file()) else {
        return Ok((false, Value::Null, Value::Null));
    };
    let raw = std::fs::read_to_string(&path).map_err(|err| {
        err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_FILE_READ_FAILED", format!("failed to read {PROVIDER_FILE_NAME}: {err}"))
    })?;
    Ok((true, Value::String(PROVIDER_FILE_NAME.to_owned()), Value::String(mask_inline_api_keys(&raw))))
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
        return err_response(StatusCode::NOT_FOUND, "PROVIDER_NOT_FOUND", format!("provider `{}` is not registered in active manifest", pid.as_str()));
    };
    let interfaces: Vec<String> = manifest
        .provider(&pid)
        .map(|p| p.interfaces().keys().cloned().collect())
        .unwrap_or_default();
    let (editable, file_name, toml_text) = match read_provider_toml_masked(config_path, &pid) {
        Ok(tuple) => tuple,
        Err(resp) => return resp,
    };
    (
        StatusCode::OK,
        json!({ "summary": summary, "interfaces": interfaces, "editable": editable, "file_name": file_name, "toml": toml_text }),
    )
}

fn resolve_editable_provider_file(
    config_path: Option<&Path>,
    pid: &ProviderId,
) -> Result<(PathBuf, PathBuf), (StatusCode, Value)> {
    let Some(cfg_path) = config_path else {
        return Err(err_response(StatusCode::BAD_REQUEST, "CONFIG_PATH_UNSET", "server was started without a writable config path"));
    };
    let Some(target_file) = provider_config_file(Some(cfg_path), pid) else {
        return Err(err_response(StatusCode::BAD_REQUEST, "CONFIG_PATH_INVALID", "cannot resolve provider config directory"));
    };
    if !target_file.is_file() {
        return Err(err_response(StatusCode::NOT_FOUND, "PROVIDER_FILE_NOT_FOUND", format!("editable {PROVIDER_FILE_NAME} does not exist for `{}`", pid.as_str())));
    }
    Ok((cfg_path.to_path_buf(), target_file))
}

fn validate_and_persist_toml(
    cfg_path: &Path,
    target_file: &Path,
    pid: &ProviderId,
    submitted_toml: &str,
) -> Result<(String, ConfigManifest), (StatusCode, Value)> {
    let existing_raw = std::fs::read_to_string(target_file).map_err(|err| {
        err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_FILE_READ_FAILED", format!("failed to read existing {PROVIDER_FILE_NAME}: {err}"))
    })?;
    let (_, existing_secrets) = collect_existing_api_keys(&existing_raw);
    let restored = restore_masked_api_keys(&existing_raw, submitted_toml).map_err(|msg| {
        err_response(StatusCode::BAD_REQUEST, "API_KEY_PLACEHOLDER_ERROR", scrub_secrets(&msg, &existing_secrets))
    })?;
    let validated = validate_external_provider_override(cfg_path, pid.as_str(), &restored).map_err(|err| {
        err_response(StatusCode::BAD_REQUEST, err.code(), scrub_secrets(err.message(), &existing_secrets))
    })?;
    let backup = atomic_backup_and_save(target_file, existing_raw.as_bytes(), restored.as_bytes()).map_err(|err| {
        err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_SAVE_FAILED", scrub_secrets(&err, &existing_secrets))
    })?;
    Ok((backup, validated))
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
    let (cfg_path, target_file) = match resolve_editable_provider_file(config_path, &pid) {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let Some(submitted_toml) = body.get("toml").and_then(Value::as_str) else {
        return err_response(StatusCode::BAD_REQUEST, "INVALID_REQUEST_BODY", "expected JSON object with string field `toml`");
    };
    let (backup_name, validated) = match validate_and_persist_toml(&cfg_path, &target_file, &pid, submitted_toml) {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let summary = extract_provider_summary(&validated, health, slots, &pid);
    (StatusCode::OK, json!({ "ok": true, "restart_required": true, "backup": backup_name, "summary": summary }))
}

struct ProbeOutcomeMeta<'a> {
    ok: bool,
    status: u16,
    started: Instant,
    provider: &'a str,
    model: &'a str,
    protocol: &'a str,
    reply_preview: Option<String>,
    error_hint: Option<String>,
}

fn probe_reply(meta: ProbeOutcomeMeta<'_>) -> (StatusCode, Value) {
    (
        StatusCode::OK,
        json!({
            "ok": meta.ok, "status": meta.status, "latency_ms": meta.started.elapsed().as_millis() as u64,
            "provider": meta.provider, "model": meta.model, "protocol": meta.protocol,
            "reply_preview": meta.reply_preview, "error_hint": meta.error_hint,
        }),
    )
}

struct PreparedProbe {
    pid: ProviderId,
    model: String,
    target_protocol: WireProtocol,
    compat_profile: Option<String>,
    api_key: String,
    wire_req: ProviderWireRequest,
}

fn prepare_probe_request(
    provider: &v4_config::CompiledProvider,
    pid: ProviderId,
    model: String,
    iface_opt: Option<&str>,
    started: Instant,
) -> Result<PreparedProbe, (StatusCode, Value)> {
    let fail = |proto: &str, err: String| {
        probe_reply(ProbeOutcomeMeta { ok: false, status: 0, started, provider: pid.as_str(), model: &model, protocol: proto, reply_preview: None, error_hint: Some(err) })
    };
    let (target_protocol, base_url, compat_profile, _) =
        resolve_effective_target(provider, iface_opt, PROBE_TIMEOUT_MS)
            .map_err(|err| fail(provider.protocol().as_str(), sanitize_error_hint(&err)))?;
    let proto_label = target_protocol.as_str();
    let key_alias = provider.auth_entries().first().map(|e| e.alias()).unwrap_or("");
    let api_key = resolve_provider_key(provider, key_alias)
        .map_err(|err| fail(proto_label, sanitize_error_hint(&err)))?;
    let probe_body = json!({
        "model": model, "messages": [{ "role": "user", "content": "reply with OK" }], "max_tokens": 16, "stream": false,
    });
    let mut wire_req = build_outbound_request(
        WireProtocol::OpenAiChat, target_protocol, &base_url, compat_profile.as_deref(),
        PROBE_TIMEOUT_MS, PROBE_TIMEOUT_MS, provider.headers().to_vec(),
        &model, &probe_body, api_key.clone(), false,
    )
    .map_err(|err| fail(proto_label, scrub_error_with_secret(&err, &api_key)))?;
    wire_req.timeout_ms = PROBE_TIMEOUT_MS;
    wire_req.sse_first_frame_timeout_ms = PROBE_TIMEOUT_MS;
    Ok(PreparedProbe { pid, model, target_protocol, compat_profile, api_key, wire_req })
}

async fn dispatch_probe_attempt(prep: PreparedProbe, started: Instant) -> (StatusCode, Value) {
    let slot = match SealedState::<ActiveKeySlotState>::init().advance(ACTIVE_KEY_SLOT_TRANSITIONS, ActiveKeySlotEvent::Lease) {
        Ok((s, _)) => s,
        Err(err) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROBE_SLOT_FSM_ERROR", err),
    };
    let attempt_id = match AttemptId::parse(&format!("probe-{}", Uuid::new_v4().simple())) {
        Ok(id) => id,
        Err(err) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROBE_ATTEMPT_ID_ERROR", err),
    };
    let auth = match issue_dispatch_auth(&slot, prep.pid.clone(), attempt_id) {
        Ok(a) => a,
        Err(err) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, "PROBE_AUTH_ERROR", err),
    };
    let proto_label = prep.target_protocol.as_str();
    let (ok, status, preview, hint) = match execute_attempt(auth, prep.wire_req).await {
        ProviderAttemptOutcome::BufferedSuccess { status, body, folded_from_sse, .. } => {
            let norm_proto = if folded_from_sse { WireProtocol::OpenAiChat } else { prep.target_protocol };
            let norm = restore_compat_response(prep.compat_profile.as_deref(), normalize_upstream_response(norm_proto, body));
            (true, status, extract_reply_preview(&norm, &prep.api_key), None)
        }
        ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
            (false, status, None, Some(scrub_error_with_secret(&body, &prep.api_key)))
        }
        ProviderAttemptOutcome::TransportError { message } => {
            (false, 0, None, Some(scrub_error_with_secret(&message, &prep.api_key)))
        }
        ProviderAttemptOutcome::StreamingSuccess { status, .. } => (true, status, None, None),
    };
    probe_reply(ProbeOutcomeMeta { ok, status, started, provider: prep.pid.as_str(), model: &prep.model, protocol: proto_label, reply_preview: preview, error_hint: hint })
}

/// Handle `POST /_routecodex/api/providers/:id/test` (`timeout_ms: 15_000`; never mutates HealthStore/SlotStore).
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
        return err_response(StatusCode::NOT_FOUND, "PROVIDER_NOT_FOUND", format!("provider `{}` is not registered in active manifest", pid.as_str()));
    };
    let Some(model) = opt_body_str(body, "model").or_else(|| provider.models().first().cloned()) else {
        return err_response(StatusCode::BAD_REQUEST, "MODEL_REQUIRED", "provider has no default model; specify `model` in request body");
    };
    let iface_opt = opt_body_str(body, "interface");
    let prep = match prepare_probe_request(provider, pid, model, iface_opt.as_deref(), started) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    dispatch_probe_attempt(prep, started).await
}

#[cfg(test)]
#[path = "provider_ops_tests.rs"]
mod provider_ops_tests;
