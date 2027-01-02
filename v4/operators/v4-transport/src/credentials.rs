//! Thin env and file IO shell resolving static provider credentials.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use std::path::{Path, PathBuf};

fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("~/")
        .and_then(|rest| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(rest)))
        .unwrap_or_else(|| PathBuf::from(trimmed))
}

fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn is_matching_quote_pair(first: u8, last: u8) -> bool {
    (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'')
}

fn strip_matching_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && is_matching_quote_pair(bytes[0], bytes[bytes.len() - 1]) {
        return trimmed[1..trimmed.len() - 1].trim();
    }
    trimmed
}

fn parse_secret_entry(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
    let (raw_name, value) = body.split_once('=')?;
    let cleaned = strip_matching_quotes(value);
    if cleaned.is_empty() {
        return None;
    }
    Some((raw_name.trim(), cleaned))
}

#[derive(Default)]
struct SecretKeyMatches {
    prefix: Option<String>,
    exact: Option<String>,
    unscoped: Option<String>,
}

impl SecretKeyMatches {
    fn record(&mut self, name: &str, value: &str, pid: &str, prefix: &str) {
        if name.starts_with(prefix) {
            self.prefix.get_or_insert_with(|| value.to_owned());
            return;
        }
        if name == pid {
            self.exact.get_or_insert_with(|| value.to_owned());
            return;
        }
        if !name.contains('.') {
            self.unscoped.get_or_insert_with(|| value.to_owned());
        }
    }

    fn best(self) -> Option<String> {
        self.prefix.or(self.exact).or(self.unscoped)
    }
}

fn parse_secret_file_key(
    content: &str,
    target_key: Option<&str>,
    provider_id: Option<&str>,
) -> Option<String> {
    let mut matches = SecretKeyMatches::default();
    let scoped_prefix = provider_id.map(|pid| format!("{pid}."));
    for line in content.lines() {
        let Some((name, cleaned)) = parse_secret_entry(line) else {
            continue;
        };
        if let Some(key) = target_key {
            if name == key {
                return Some(cleaned.to_owned());
            }
            continue;
        }
        let Some(pid) = provider_id else {
            return Some(cleaned.to_owned());
        };
        let prefix = scoped_prefix.as_deref().unwrap_or("");
        matches.record(name, cleaned, pid, prefix);
    }
    matches.best()
}

fn resolve_env_credential(alias: &str, env_name: &str) -> Result<String, String> {
    let value = std::env::var(env_name)
        .map_err(|_| format!("CRED_ENV_MISSING: alias `{alias}` env `{env_name}` not set"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "CRED_ENV_EMPTY: alias `{alias}` env `{env_name}` is empty"
        ));
    }
    Ok(trimmed.to_owned())
}

fn resolve_token_file_credential(alias: &str, file_raw: &str) -> Result<String, String> {
    let path = expand_home(file_raw);
    let content = std::fs::read_to_string(&path).map_err(|err| {
        format!(
            "CRED_TOKEN_FILE_ERROR: alias `{alias}` path `{}` read failed: {err}",
            path.display()
        )
    })?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "CRED_TOKEN_FILE_EMPTY: alias `{alias}` path `{}` is empty",
            path.display()
        ));
    }
    Ok(trimmed.to_owned())
}

fn missing_secret_key_error(
    alias: &str,
    path: &Path,
    key_opt: Option<&str>,
    pid_opt: Option<&str>,
) -> String {
    match (key_opt, pid_opt) {
        (Some(key_name), _) => format!(
            "CRED_SECRET_KEY_MISSING: alias `{alias}` key `{key_name}` missing or empty in `{}`",
            path.display()
        ),
        (None, Some(pid)) => format!(
            "CRED_SECRET_KEY_MISSING: alias `{alias}` no matching key for provider `{pid}` in `{}`",
            path.display()
        ),
        (None, None) => format!(
            "CRED_SECRET_FILE_EMPTY: alias `{alias}` no non-empty entry in `{}`",
            path.display()
        ),
    }
}

fn resolve_secret_file_credential(
    alias: &str,
    file_raw: &str,
    secret_key: Option<&str>,
    provider_id: Option<&str>,
) -> Result<String, String> {
    let path = expand_home(file_raw);
    let content = std::fs::read_to_string(&path).map_err(|err| {
        format!(
            "CRED_SECRET_FILE_ERROR: alias `{alias}` path `{}` read failed: {err}",
            path.display()
        )
    })?;
    let key_opt = non_empty_trimmed(secret_key);
    let pid_opt = non_empty_trimmed(provider_id);
    parse_secret_file_key(&content, key_opt, pid_opt)
        .ok_or_else(|| missing_secret_key_error(alias, &path, key_opt, pid_opt))
}

/// Resolve one static provider credential from literal key, env var, token file,
/// or `name = value` secret file. When `secret_key` is `None` and `provider_id`
/// is `Some(pid)`, prefers `{pid}.*`, then exact `{pid}`, then the first
/// unscoped key (without `.`), failing closed if only other providers' scoped
/// keys exist. Fails closed on missing or empty secret.
pub fn resolve_static_credential_for_provider(
    provider_id: Option<&str>,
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
        return resolve_env_credential(alias, env_name);
    }
    if let Some(file_raw) = non_empty_trimmed(token_file) {
        return resolve_token_file_credential(alias, file_raw);
    }
    if let Some(file_raw) = non_empty_trimmed(secret_file) {
        return resolve_secret_file_credential(alias, file_raw, secret_key, provider_id);
    }
    Err(format!(
        "CRED_MISSING_SOURCE: alias `{alias}` has no configured static credential source"
    ))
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
    resolve_static_credential_for_provider(
        None,
        alias,
        env,
        api_key,
        token_file,
        secret_file,
        secret_key,
    )
}
