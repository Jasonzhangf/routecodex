//! Thin env and file IO shell resolving static provider credentials.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use std::path::PathBuf;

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

fn parse_secret_file_key(
    content: &str,
    target_key: Option<&str>,
    provider_id: Option<&str>,
) -> Option<String> {
    let mut prefix_match: Option<String> = None;
    let mut exact_match: Option<String> = None;
    let mut unscoped_match: Option<String> = None;
    let scoped_prefix = provider_id.map(|pid| format!("{pid}."));

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let Some((raw_name, value)) = body.split_once('=') else {
            continue;
        };
        let name = raw_name.trim();
        let cleaned = strip_matching_quotes(value);
        if cleaned.is_empty() {
            continue;
        }
        if let Some(key) = target_key {
            if name == key {
                return Some(cleaned.to_owned());
            }
            continue;
        }
        let Some(pid) = provider_id else {
            return Some(cleaned.to_owned());
        };
        if let Some(ref prefix) = scoped_prefix {
            if name.starts_with(prefix.as_str()) {
                if prefix_match.is_none() {
                    prefix_match = Some(cleaned.to_owned());
                }
                continue;
            }
        }
        if name == pid {
            if exact_match.is_none() {
                exact_match = Some(cleaned.to_owned());
            }
            continue;
        }
        if !name.contains('.') && unscoped_match.is_none() {
            unscoped_match = Some(cleaned.to_owned());
        }
    }

    prefix_match.or(exact_match).or(unscoped_match)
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
        let value = std::env::var(env_name)
            .map_err(|_| format!("CRED_ENV_MISSING: alias `{alias}` env `{env_name}` not set"))?;
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(format!(
                "CRED_ENV_EMPTY: alias `{alias}` env `{env_name}` is empty"
            ));
        }
        return Ok(trimmed.to_owned());
    }

    if let Some(file_raw) = non_empty_trimmed(token_file) {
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
        return Ok(trimmed.to_owned());
    }

    if let Some(file_raw) = non_empty_trimmed(secret_file) {
        let path = expand_home(file_raw);
        let content = std::fs::read_to_string(&path).map_err(|err| {
            format!(
                "CRED_SECRET_FILE_ERROR: alias `{alias}` path `{}` read failed: {err}",
                path.display()
            )
        })?;
        let key_opt = non_empty_trimmed(secret_key);
        let pid_opt = non_empty_trimmed(provider_id);
        return parse_secret_file_key(&content, key_opt, pid_opt).ok_or_else(|| match (key_opt, pid_opt) {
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
        });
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
