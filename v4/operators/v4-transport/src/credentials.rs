//! Thin env and file IO shell resolving static provider credentials.
//!
//! Allowlisted in `.appsdk/shell-manifest.json`.

use std::path::PathBuf;

fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn strip_matching_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let first = bytes[0];
        let last = bytes[trimmed.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return trimmed[1..trimmed.len() - 1].trim();
        }
    }
    trimmed
}

fn parse_secret_file_key(content: &str, target_key: Option<&str>) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let Some((name, value)) = body.split_once('=') else {
            continue;
        };
        let matches = match target_key {
            Some(key) => name.trim() == key,
            None => true,
        };
        if matches {
            let cleaned = strip_matching_quotes(value);
            if !cleaned.is_empty() {
                return Some(cleaned.to_owned());
            }
        }
    }
    None
}

fn resolve_env_cred(alias: &str, env_name: &str) -> Result<String, String> {
    let value = std::env::var(env_name)
        .map_err(|_| format!("CRED_ENV_MISSING: alias `{alias}` env `{env_name}` not set"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("CRED_ENV_EMPTY: alias `{alias}` env `{env_name}` is empty"));
    }
    Ok(trimmed.to_owned())
}

fn resolve_token_file_cred(alias: &str, file_raw: &str) -> Result<String, String> {
    let path = expand_home(file_raw);
    let content = std::fs::read_to_string(&path).map_err(|err| {
        format!("CRED_TOKEN_FILE_ERROR: alias `{alias}` path `{}` read failed: {err}", path.display())
    })?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(format!("CRED_TOKEN_FILE_EMPTY: alias `{alias}` path `{}` is empty", path.display()));
    }
    Ok(trimmed.to_owned())
}

fn resolve_secret_file_cred(
    alias: &str,
    file_raw: &str,
    secret_key: Option<&str>,
) -> Result<String, String> {
    let path = expand_home(file_raw);
    let content = std::fs::read_to_string(&path).map_err(|err| {
        format!("CRED_SECRET_FILE_ERROR: alias `{alias}` path `{}` read failed: {err}", path.display())
    })?;
    let key_opt = non_empty_trimmed(secret_key);
    parse_secret_file_key(&content, key_opt).ok_or_else(|| match key_opt {
        Some(key_name) => format!(
            "CRED_SECRET_KEY_MISSING: alias `{alias}` key `{key_name}` missing or empty in `{}`",
            path.display()
        ),
        None => format!("CRED_SECRET_FILE_EMPTY: alias `{alias}` no non-empty entry in `{}`", path.display()),
    })
}

/// Resolve one static provider credential from literal key, env var, token file,
/// or `name = value` secret file (with optional key; defaults to first non-empty entry).
/// Fails closed on missing or empty secret.
pub fn resolve_static_credential(
    alias: &str,
    env: Option<&str>,
    api_key: Option<&str>,
    token_file: Option<&str>,
    secret_file: Option<&str>,
    secret_key: Option<&str>,
) -> Result<String, String> {
    if let Some(literal) = non_empty_trimmed(api_key) {
        return Ok(literal.to_owned());
    }
    if let Some(env_name) = non_empty_trimmed(env) {
        return resolve_env_cred(alias, env_name);
    }
    if let Some(file_raw) = non_empty_trimmed(token_file) {
        return resolve_token_file_cred(alias, file_raw);
    }
    if let Some(file_raw) = non_empty_trimmed(secret_file) {
        return resolve_secret_file_cred(alias, file_raw, secret_key);
    }
    Err(format!("CRED_MISSING_SOURCE: alias `{alias}` has no configured static credential source"))
}
