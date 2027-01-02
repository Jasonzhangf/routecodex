// @chip:circuit-pure
//! Declarative RFC 6901 provider compatibility profiles for RouteCodex V4.
//!
//! All rules are single-pointer deterministic operations with no recursive or
//! wildcard matching and no dynamic learned denylist.

use pipeline_runtime::operators::identity::{self, AliasRow};
use pipeline_runtime::operators::{lut, mux};

/// Supported declarative RFC 6901 pointer operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatOp {
    /// Remove the object member addressed by `from`.
    DropField,
    /// Move the object member at `from` to `to` when `from` exists and `to` is absent.
    RenameField,
    /// Set boolean default parsed from `to` (`"true"` / `"false"`) at `from` when absent.
    SetDefaultBool,
    /// Set string default `to` at `from` when absent.
    SetDefaultStr,
}

/// One declarative compatibility rule bound to RFC 6901 pointer paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatRule {
    pub from: &'static str,
    pub to: &'static str,
    pub op: CompatOp,
}

const CHAT_OPENAI_RULES: &[CompatRule] = &[
    CompatRule {
        from: "/prompt_cache_key",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/verbosity",
        to: "",
        op: CompatOp::DropField,
    },
];

const CHAT_MINIMAX_RULES: &[CompatRule] = &[
    CompatRule {
        from: "/metadata",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/frequency_penalty",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/presence_penalty",
        to: "",
        op: CompatOp::DropField,
    },
];

const CHAT_OPENCODE_ZEN_TCM_RULES: &[CompatRule] = &[
    CompatRule {
        from: "/prompt_cache_key",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/parallel_tool_calls",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/max_completion_tokens",
        to: "/max_tokens",
        op: CompatOp::RenameField,
    },
];

const ANTHROPIC_GOAICHAT_RULES: &[CompatRule] = &[
    CompatRule {
        from: "/store",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/prompt_cache_key",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/verbosity",
        to: "",
        op: CompatOp::DropField,
    },
];

const RESPONSES_CUSTOM_TOOL_FUNCTION_RULES: &[CompatRule] = &[
    CompatRule {
        from: "/parallel_tool_calls",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/max_output_tokens",
        to: "/max_tokens",
        op: CompatOp::RenameField,
    },
];

const RESPONSES_DEEPSEEK_CONSOLE_GO_RULES: &[CompatRule] = &[
    CompatRule {
        from: "/store",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/reasoning",
        to: "",
        op: CompatOp::DropField,
    },
    CompatRule {
        from: "/max_completion_tokens",
        to: "/max_tokens",
        op: CompatOp::RenameField,
    },
];

const RESPONSES_XINGCHIAPI_AGENT_MESSAGE_RULES: &[CompatRule] = &[CompatRule {
    from: "/routecodex_chat_extension",
    to: "",
    op: CompatOp::DropField,
}];

// @table:protocols id=v4.protocols.compat_profiles object=ProviderHealth
pub const COMPAT_PROFILES: &[(&str, &[CompatRule])] = &[
    ("compat:passthrough", &[]),
    ("chat:openai", CHAT_OPENAI_RULES),
    ("chat:minimax", CHAT_MINIMAX_RULES),
    ("chat:opencode-zen-tcm", CHAT_OPENCODE_ZEN_TCM_RULES),
    ("anthropic:goaichat", ANTHROPIC_GOAICHAT_RULES),
    ("responses:custom-tool-function", RESPONSES_CUSTOM_TOOL_FUNCTION_RULES),
    ("responses:deepseek-console-go", RESPONSES_DEEPSEEK_CONSOLE_GO_RULES),
    ("responses:xingchiapi-agent-message", RESPONSES_XINGCHIAPI_AGENT_MESSAGE_RULES),
];

/// Canonical alias mapping from legacy short names to production compat profile IDs.
pub const COMPAT_PROFILE_ALIASES: &[AliasRow] = &[
    AliasRow {
        alias: "compat:passthrough",
        canonical: "compat:passthrough",
    },
    AliasRow {
        alias: "default",
        canonical: "compat:passthrough",
    },
    AliasRow {
        alias: "chat:openai",
        canonical: "chat:openai",
    },
    AliasRow {
        alias: "chat:minimax",
        canonical: "chat:minimax",
    },
    AliasRow {
        alias: "minimax_anthropic",
        canonical: "chat:minimax",
    },
    AliasRow {
        alias: "chat:opencode-zen-tcm",
        canonical: "chat:opencode-zen-tcm",
    },
    AliasRow {
        alias: "anthropic:goaichat",
        canonical: "anthropic:goaichat",
    },
    AliasRow {
        alias: "responses:custom-tool-function",
        canonical: "responses:custom-tool-function",
    },
    AliasRow {
        alias: "custom_tool_function",
        canonical: "responses:custom-tool-function",
    },
    AliasRow {
        alias: "responses:deepseek-console-go",
        canonical: "responses:deepseek-console-go",
    },
    AliasRow {
        alias: "deepseek_console",
        canonical: "responses:deepseek-console-go",
    },
    AliasRow {
        alias: "responses:xingchiapi-agent-message",
        canonical: "responses:xingchiapi-agent-message",
    },
];

pub(crate) fn lookup_profile_row<'a>(
    profiles: &'a [(&'static str, &'static [CompatRule])],
    name: &str,
) -> Result<&'a (&'static str, &'static [CompatRule]), &'static str> {
    let exact = lut::lookup_unique(profiles, |(label, _)| identity::key_eq(*label, name)).ok();
    let alias_target = COMPAT_PROFILE_ALIASES
        .iter()
        .find_map(|row| mux::gate_opt(identity::key_eq(row.alias, name), row.canonical));
    let target = mux::mux_opt(alias_target, name);
    exact.map_or_else(
        || lut::lookup_unique(profiles, |(label, _)| identity::key_eq(*label, target)),
        Ok,
    )
}
