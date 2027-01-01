// @chip:circuit-pure
//! Declarative protocol, selection, default-pool synthesis, and static-auth tables for `v4-config`.

use crate::manifest::ConfigError;
use pipeline_runtime::operators::flag_lut::{FlagRow, ANY, IS, NOT};
use pipeline_runtime::operators::identity::{self, AliasRow};
use pipeline_runtime::operators::{cmp, lut};

/// Supported inbound entry protocol identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryProtocol {
    OpenAiChat = 0,
    OpenAiResponses = 1,
    AnthropicMessages = 2,
    GeminiChat = 3,
    OpenAiImages = 4,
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
    ("openai-images", EntryProtocol::OpenAiImages),
];

const _: () = assert!(ENTRY_PROTOCOLS.len() == 5);

/// Canonical alias mapping from endpoint/provider shorthand labels to entry protocols.
pub const ENTRY_PROTOCOL_ALIASES: &[AliasRow] = &[
    AliasRow { alias: "openai-chat", canonical: "openai-chat" },
    AliasRow { alias: "openai_chat", canonical: "openai-chat" },
    AliasRow { alias: "openai", canonical: "openai-chat" },
    AliasRow { alias: "chat", canonical: "openai-chat" },
    AliasRow { alias: "openai-responses", canonical: "openai-responses" },
    AliasRow { alias: "openai_responses", canonical: "openai-responses" },
    AliasRow { alias: "responses", canonical: "openai-responses" },
    AliasRow { alias: "anthropic-messages", canonical: "anthropic-messages" },
    AliasRow { alias: "anthropic_messages", canonical: "anthropic-messages" },
    AliasRow { alias: "anthropic", canonical: "anthropic-messages" },
    AliasRow { alias: "gemini-chat", canonical: "gemini-chat" },
    AliasRow { alias: "gemini_chat", canonical: "gemini-chat" },
    AliasRow { alias: "gemini", canonical: "gemini-chat" },
    AliasRow { alias: "openai-images", canonical: "openai-images" },
    AliasRow { alias: "openai_images", canonical: "openai-images" },
    AliasRow { alias: "images", canonical: "openai-images" },
];

/// Route pool member selection strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionStrategy {
    Priority = 0,
    Weighted = 1,
    RoundRobin = 2,
}

impl SelectionStrategy {
    /// Return the canonical label via const-indexed lookup into `SELECTION_STRATEGIES`.
    pub const fn as_str(&self) -> &'static str {
        SELECTION_STRATEGIES[*self as usize].0
    }

    /// Parse a selection strategy label strictly through `SELECTION_STRATEGY_ALIASES`.
    pub fn from_label(raw: &str) -> Result<Self, ConfigError> {
        let canonical = identity::canonical_key(raw, SELECTION_STRATEGY_ALIASES)
            .map_err(|code| ConfigError::new("CFG_SELECTION_ALIAS_ERROR", code))?;
        lut::lookup_unique(SELECTION_STRATEGIES, |(label, _)| {
            cmp::eq(*label, canonical.as_str())
        })
        .map(|(_, strategy)| *strategy)
        .map_err(|_| {
            ConfigError::new(
                "CFG_UNKNOWN_SELECTION_STRATEGY",
                format!("unknown selection strategy `{}`", raw.trim()),
            )
        })
    }
}

/// Static mapping from canonical selection strategy label to enum value.
pub const SELECTION_STRATEGIES: &[(&str, SelectionStrategy)] = &[
    ("priority", SelectionStrategy::Priority),
    ("weighted", SelectionStrategy::Weighted),
    ("round-robin", SelectionStrategy::RoundRobin),
];

const _: () = assert!(SELECTION_STRATEGIES.len() == 3);

/// Canonical alias mapping for route selection strategy labels.
pub const SELECTION_STRATEGY_ALIASES: &[AliasRow] = &[
    AliasRow { alias: "priority", canonical: "priority" },
    AliasRow { alias: "weighted", canonical: "weighted" },
    AliasRow { alias: "round-robin", canonical: "round-robin" },
    AliasRow { alias: "round_robin", canonical: "round-robin" },
    AliasRow { alias: "roundrobin", canonical: "round-robin" },
    AliasRow { alias: "rr", canonical: "round-robin" },
];

/// Exhaustive verdict identifying how a server's `default` route pool is materialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultPoolSource {
    ExplicitDefault,
    MainThenSub,
    OnlyMain,
    OnlySub,
    OnlyImage,
    MissingDefault,
}

// Fact vector order: [has_default, has_main, has_sub, has_image].
// Covers all 2^4 = 16 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.default_pool_synth object=ConfigManifest hit=unique
pub const DEFAULT_POOL_SYNTH_PLA: &[FlagRow<DefaultPoolSource, 4>] = &[
    FlagRow {
        when: [IS, ANY, ANY, ANY],
        out: DefaultPoolSource::ExplicitDefault,
    },
    FlagRow {
        when: [NOT, IS, IS, ANY],
        out: DefaultPoolSource::MainThenSub,
    },
    FlagRow {
        when: [NOT, IS, NOT, ANY],
        out: DefaultPoolSource::OnlyMain,
    },
    FlagRow {
        when: [NOT, NOT, IS, ANY],
        out: DefaultPoolSource::OnlySub,
    },
    FlagRow {
        when: [NOT, NOT, NOT, IS],
        out: DefaultPoolSource::OnlyImage,
    },
    FlagRow {
        when: [NOT, NOT, NOT, NOT],
        out: DefaultPoolSource::MissingDefault,
    },
];

/// Ordered source pool keys contributing to the synthesized `default` pool.
pub const DEFAULT_POOL_SYNTH_PLAN: &[(DefaultPoolSource, &[&str])] = &[
    (DefaultPoolSource::ExplicitDefault, &["default"]),
    (DefaultPoolSource::MainThenSub, &["main", "sub"]),
    (DefaultPoolSource::OnlyMain, &["main"]),
    (DefaultPoolSource::OnlySub, &["sub"]),
    (DefaultPoolSource::OnlyImage, &["image"]),
    (DefaultPoolSource::MissingDefault, &[]),
];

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

/// Parse an entry endpoint protocol string strictly through `ENTRY_PROTOCOL_ALIASES`.
pub fn parse_entry_protocol(raw: &str) -> Result<EntryProtocol, ConfigError> {
    let trimmed = raw.trim();
    let canonical = identity::canonical_key(trimmed, ENTRY_PROTOCOL_ALIASES)
        .map_err(|code| ConfigError::new("CFG_PROTOCOL_ALIAS_ERROR", code))?;
    let (_, protocol) = lut::lookup_unique(ENTRY_PROTOCOLS, |(label, _)| {
        cmp::eq(*label, canonical.as_str())
    })
    .map_err(|_| {
        ConfigError::new(
            "CFG_UNKNOWN_PROTOCOL",
            format!("unknown entry protocol `{trimmed}`"),
        )
    })?;
    Ok(*protocol)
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
