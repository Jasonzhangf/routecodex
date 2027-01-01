// @chip:circuit-pure
//! Declarative protocol and static-auth admission tables for `v4-config`.

use crate::manifest::ConfigError;
use pipeline_runtime::operators::flag_lut::{FlagRow, ANY, IS, NOT};
use pipeline_runtime::operators::{cmp, lut};

/// Supported inbound entry protocol identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryProtocol {
    OpenAiChat = 0,
    OpenAiResponses = 1,
    AnthropicMessages = 2,
    GeminiChat = 3,
}

impl EntryProtocol {
    /// Return the canonical wire label via const-indexed lookup into `ENTRY_PROTOCOLS`.
    pub const fn as_str(&self) -> &'static str {
        ENTRY_PROTOCOLS[*self as usize].0
    }
}

// @table:protocols id=v4.protocols.entry_endpoints object=ConfigManifest
pub const ENTRY_PROTOCOLS: &[(&str, EntryProtocol)] = &[
    ("openai-chat", EntryProtocol::OpenAiChat),
    ("openai-responses", EntryProtocol::OpenAiResponses),
    ("anthropic-messages", EntryProtocol::AnthropicMessages),
    ("gemini-chat", EntryProtocol::GeminiChat),
];

const _: () = assert!(ENTRY_PROTOCOLS.len() == 4);

/// Exhaustive admission verdict for a single provider auth entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthAdmissionVerdict {
    AdmitStatic,
    RejectOAuthUnsupported,
    RejectMissingSecret,
    RejectMissingAlias,
}

// Fact vector order: [is_oauth_type, has_static_secret, has_alias].
// Covers all 2^3 = 8 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.auth_admission object=ConfigManifest hit=unique
pub const AUTH_ADMISSION_PLA: &[FlagRow<AuthAdmissionVerdict, 3>] = &[
    FlagRow {
        when: [IS, ANY, ANY],
        out: AuthAdmissionVerdict::RejectOAuthUnsupported,
    },
    FlagRow {
        when: [NOT, ANY, NOT],
        out: AuthAdmissionVerdict::RejectMissingAlias,
    },
    FlagRow {
        when: [NOT, NOT, IS],
        out: AuthAdmissionVerdict::RejectMissingSecret,
    },
    FlagRow {
        when: [NOT, IS, IS],
        out: AuthAdmissionVerdict::AdmitStatic,
    },
];

/// Static KV mapping from `AuthAdmissionVerdict` to its rejection `(code, message)`.
pub const AUTH_VERDICT_OUTCOMES: &[(AuthAdmissionVerdict, Option<(&str, &str)>)] = &[
    (AuthAdmissionVerdict::AdmitStatic, None),
    (
        AuthAdmissionVerdict::RejectOAuthUnsupported,
        Some((
            "CFG_AUTH_OAUTH_UNSUPPORTED",
            "oauth auth type is unsupported; v4 admits static credentials only",
        )),
    ),
    (
        AuthAdmissionVerdict::RejectMissingSecret,
        Some((
            "CFG_AUTH_MISSING_SECRET",
            "static auth entry requires env, api_key, token_file, or secret_file+secret_key",
        )),
    ),
    (
        AuthAdmissionVerdict::RejectMissingAlias,
        Some((
            "CFG_AUTH_MISSING_ALIAS",
            "auth entry alias must be non-empty",
        )),
    ),
];

/// Parse an entry endpoint protocol string strictly through `ENTRY_PROTOCOLS`.
pub fn parse_entry_protocol(raw: &str) -> Result<EntryProtocol, ConfigError> {
    let trimmed = raw.trim();
    lut::lookup_unique(ENTRY_PROTOCOLS, |(label, _)| cmp::eq(*label, trimmed))
        .map(|(_, protocol)| *protocol)
        .map_err(|_| {
            ConfigError::new(
                "CFG_UNKNOWN_PROTOCOL",
                format!("unknown entry protocol `{trimmed}`"),
            )
        })
}

/// Map an `AuthAdmissionVerdict` to `Ok(verdict)` or its table-declared `ConfigError`.
pub fn verdict_to_result(verdict: AuthAdmissionVerdict) -> Result<AuthAdmissionVerdict, ConfigError> {
    let (_, rejection) = lut::lookup_unique(AUTH_VERDICT_OUTCOMES, |(candidate, _)| {
        cmp::eq(*candidate, verdict)
    })
    .map_err(|code| ConfigError::new(code, "auth verdict outcome table lookup failed"))?;
    rejection
        .map(|(code, msg)| Err(ConfigError::new(code, msg)))
        .unwrap_or(Ok(verdict))
}
