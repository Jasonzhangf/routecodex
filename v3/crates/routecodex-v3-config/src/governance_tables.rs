//! Cross-crate public governance tables.
//!
//! Single source of truth for facts shared by config validation, runtime
//! protocol routing, server model catalog, debug sanitization and admin probes.
//!
//! AppSDK Table Standard v1 classification:
//! - wire/alias/endpoint mappings are `@table:protocols` with unique explicit
//!   `id=` and standard `AliasRow` or plain tuple rows;
//! - static capability and credential whitelists are plain `const` slices and
//!   intentionally carry no `@table:*` annotation.

use crate::table_fsm;
use pipeline_runtime::operators::identity::AliasRow;

/// (protocol, compat_id, entry_protocol, provider_protocol, reasoning_effort)
pub type ProtocolRow = (&'static str, &'static str, bool, bool, bool);

const PROTOCOL_GOVERNANCE: &[ProtocolRow] = &[
    ("responses", "openai-responses", true, true, true),
    ("anthropic", "anthropic-messages", true, true, false),
    ("gemini", "gemini-chat", true, true, false),
    ("openai_chat", "openai-chat", true, true, true),
    ("openai_images", "openai-images", true, true, false),
];

// @table:protocols id=v3.protocol_endpoints direction=req_in
const PROTOCOL_ENDPOINTS: &[(&str, &[&str])] = &[
    ("responses", &["/v1/responses", "/v1/responses/compact"]),
    ("anthropic", &["/v1/messages"]),
    ("gemini", &["/v1beta/models/:model/generateContent"]),
    ("openai_chat", &["/v1/chat/completions"]),
    (
        "openai_images",
        &["/v1/images/generations", "/v1/images/edits"],
    ),
];

// @table:protocols id=v3.protocol_provider_aliases direction=req_in
const PROTOCOL_PROVIDER_ALIASES: &[AliasRow] = &[
    AliasRow {
        alias: "openai",
        canonical: "openai_chat",
    },
    AliasRow {
        alias: "openai-standard",
        canonical: "openai_chat",
    },
];

// @table:protocols id=v3.protocol_wire_aliases direction=req_in
const PROTOCOL_WIRE_ALIASES: &[AliasRow] = &[
    AliasRow {
        alias: "openai_responses",
        canonical: "responses",
    },
    AliasRow {
        alias: "openai-responses",
        canonical: "responses",
    },
    AliasRow {
        alias: "anthropic_messages",
        canonical: "anthropic",
    },
    AliasRow {
        alias: "anthropic-messages",
        canonical: "anthropic",
    },
    AliasRow {
        alias: "gemini_chat",
        canonical: "gemini",
    },
    AliasRow {
        alias: "gemini-chat",
        canonical: "gemini",
    },
    AliasRow {
        alias: "openai-chat",
        canonical: "openai_chat",
    },
    AliasRow {
        alias: "openai_chat_completions",
        canonical: "openai_chat",
    },
    AliasRow {
        alias: "openai-chat-completions",
        canonical: "openai_chat",
    },
    AliasRow {
        alias: "chat_completions",
        canonical: "openai_chat",
    },
    AliasRow {
        alias: "chat-completions",
        canonical: "openai_chat",
    },
    AliasRow {
        alias: "openai-images",
        canonical: "openai_images",
    },
];

pub fn protocol_governance_rows() -> &'static [ProtocolRow] {
    PROTOCOL_GOVERNANCE
}

fn protocol_row(protocol: &str) -> Option<&'static ProtocolRow> {
    table_fsm::select(PROTOCOL_GOVERNANCE, |row| row.0 == protocol)
}

fn protocol_for_alias(aliases: &'static [AliasRow], alias: &str) -> Option<&'static str> {
    table_fsm::select(aliases, |row| row.alias == alias)
        .map(|row| row.canonical)
        .or_else(|| protocol_row(alias).map(|row| row.0))
}

pub fn is_provider_protocol(protocol: &str) -> bool {
    protocol_row(protocol).is_some_and(|row| row.3)
}

pub fn is_hub_entry_protocol(protocol: &str) -> bool {
    protocol_row(protocol).is_some_and(|row| row.2)
}

pub fn is_non_responses_entry_protocol(protocol: &str) -> bool {
    protocol != "responses" && is_hub_entry_protocol(protocol)
}

pub fn provider_reasoning_effort_supported(protocol: &str) -> bool {
    protocol_row(protocol).is_some_and(|row| row.4)
}

pub fn protocol_for_provider_type(declared: &str) -> Option<&'static str> {
    protocol_for_alias(PROTOCOL_PROVIDER_ALIASES, declared)
}

pub fn protocol_for_wire_alias(alias: &str) -> Option<&'static str> {
    protocol_for_alias(PROTOCOL_WIRE_ALIASES, alias)
}

pub fn compat_id_for_protocol(protocol: &str) -> Option<&'static str> {
    protocol_row(protocol).map(|row| row.1)
}

pub fn endpoint_patterns_for_protocol(protocol: &str) -> Option<&'static [&'static str]> {
    table_fsm::lookup_value(PROTOCOL_ENDPOINTS, protocol)
}

const REASONING_EFFORT_LEVELS: &[(&str, u8, bool, bool)] = &[
    ("none", 0, true, false),
    ("minimal", 0, true, true),
    ("low", 1, true, true),
    ("medium", 2, true, true),
    ("high", 3, true, true),
    ("xhigh", 4, true, false),
    ("max", 5, true, false),
    ("ultra", 5, false, false),
];

// @table:protocols id=v3.reasoning_effort_descriptions direction=ui
const REASONING_EFFORT_DESCRIPTIONS: &[(&str, &str)] = &[
    ("low", "Fast responses with lighter reasoning"),
    (
        "medium",
        "Balances speed and reasoning depth for everyday tasks",
    ),
    ("high", "Greater reasoning depth for complex problems"),
    ("xhigh", "Extra high reasoning depth for complex problems"),
    ("max", "Maximum reasoning depth for the hardest tasks"),
    ("ultra", "Ultra reasoning depth for frontier-grade tasks"),
];

// @table:protocols id=v3.anthropic_reasoning_effort_projection direction=req_in
const ANTHROPIC_REASONING_EFFORT_PROJECTION: &[(&str, &str)] = &[
    ("none", "low"),
    ("minimal", "low"),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
    ("xhigh", "xhigh"),
    ("max", "max"),
];

fn reasoning_effort_level(value: &str) -> Option<&'static (&'static str, u8, bool, bool)> {
    table_fsm::select(REASONING_EFFORT_LEVELS, |row| row.0 == value)
}

pub fn reasoning_effort_rank(value: &str) -> Option<u8> {
    reasoning_effort_level(value).map(|row| row.1)
}

pub fn reasoning_effort_description(value: &str) -> Option<&'static str> {
    table_fsm::lookup_value(REASONING_EFFORT_DESCRIPTIONS, value)
}

pub fn is_responses_reasoning_effort_value(value: &str) -> bool {
    reasoning_effort_level(value).is_some_and(|row| row.2)
}

pub fn is_gemini_reasoning_effort_level(value: &str) -> bool {
    reasoning_effort_level(value).is_some_and(|row| row.3)
}

pub fn anthropic_reasoning_effort_projection(value: &str) -> Option<&'static str> {
    table_fsm::lookup_value(ANTHROPIC_REASONING_EFFORT_PROJECTION, value)
}

const CREDENTIAL_FIELD_EXACT: &[&str] = &[
    "authorization",
    "proxyauthorization",
    "cookie",
    "setcookie",
    "apikey",
    "xapikey",
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "token",
    "clientsecret",
    "password",
    "credential",
    "credentials",
    "authentication",
    "authenticationdiagnostics",
];
const CREDENTIAL_FIELD_EXCLUDED: &[&str] = &["keyalias"];
const CREDENTIAL_FIELD_SUFFIXES: &[&str] = &["token", "secret", "key"];
const CREDENTIAL_SECRET_HEADERS: &[&str] = &[
    "authorization",
    "x-api-key",
    "api_key",
    "apikey",
    "x-goog-api-key",
    "cookie",
];
const CREDENTIAL_QUERY_SECRETS: &[&str] = &[
    "key",
    "secret",
    "signature",
    "sig",
    "x-amz-credential",
    "x-amz-signature",
];

fn token_in_whitelist(table: &[&str], value: &str, case_insensitive: bool) -> bool {
    table_fsm::select(table, |token| {
        if case_insensitive {
            (*token).eq_ignore_ascii_case(value)
        } else {
            *token == value
        }
    })
    .is_some()
}

pub fn is_credential_field_exact(compact: &str) -> bool {
    token_in_whitelist(CREDENTIAL_FIELD_EXACT, compact, false)
}

pub fn is_credential_field_excluded(compact: &str) -> bool {
    token_in_whitelist(CREDENTIAL_FIELD_EXCLUDED, compact, false)
}

pub fn credential_field_suffix_matches(suffix: &[u8]) -> bool {
    table_fsm::matching(CREDENTIAL_FIELD_SUFFIXES, |_| true)
        .any(|token| suffix.ends_with(token.as_bytes()))
}

pub fn is_secret_header_name(name: &str) -> bool {
    token_in_whitelist(CREDENTIAL_SECRET_HEADERS, name, true)
}

pub fn is_generic_query_secret_name(name: &str) -> bool {
    token_in_whitelist(CREDENTIAL_QUERY_SECRETS, name, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_governance_queries_cover_shared_facts() {
        assert_eq!(protocol_for_provider_type("openai"), Some("openai_chat"));
        assert_eq!(
            protocol_for_wire_alias("chat_completions"),
            Some("openai_chat")
        );
        assert_eq!(
            protocol_for_wire_alias("anthropic-messages"),
            Some("anthropic")
        );
        assert_eq!(protocol_for_wire_alias("unknown"), None);
        assert_eq!(compat_id_for_protocol("gemini"), Some("gemini-chat"));
        assert_eq!(
            endpoint_patterns_for_protocol("anthropic"),
            Some(&["/v1/messages"][..])
        );
        assert!(provider_reasoning_effort_supported("responses"));
        assert!(!provider_reasoning_effort_supported("gemini"));
        assert!(is_non_responses_entry_protocol("anthropic"));
        assert!(!is_non_responses_entry_protocol("responses"));
        assert_eq!(reasoning_effort_rank("minimal"), Some(0));
        assert_eq!(reasoning_effort_rank("ultra"), Some(5));
        assert_eq!(reasoning_effort_rank("unknown"), None);
        assert_eq!(
            reasoning_effort_description("low"),
            Some("Fast responses with lighter reasoning")
        );
        assert!(is_responses_reasoning_effort_value("max"));
        assert!(!is_responses_reasoning_effort_value("ultra"));
        assert!(is_gemini_reasoning_effort_level("minimal"));
        assert!(!is_gemini_reasoning_effort_level("xhigh"));
        assert_eq!(
            anthropic_reasoning_effort_projection("minimal"),
            Some("low")
        );
        assert_eq!(anthropic_reasoning_effort_projection("ultra"), None);
        assert!(is_credential_field_exact("authorization"));
        assert!(is_credential_field_excluded("keyalias"));
        assert!(credential_field_suffix_matches(b"customkey"));
        assert!(!credential_field_suffix_matches(b"model"));
        assert!(is_secret_header_name("X-Api-Key"));
        assert!(!is_secret_header_name("x-request-id"));
        assert!(is_generic_query_secret_name("X-Amz-Signature"));
    }
}
