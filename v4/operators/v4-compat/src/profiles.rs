// @chip:circuit-pure
//! Declarative RFC 6901 provider compatibility profiles for RouteCodex V4.
//!
//! All rules are single-pointer deterministic operations with no recursive or
//! wildcard matching and no dynamic learned denylist.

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

const DEEPSEEK_CONSOLE_RULES: &[CompatRule] = &[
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

const MINIMAX_ANTHROPIC_RULES: &[CompatRule] = &[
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

const CUSTOM_TOOL_FUNCTION_RULES: &[CompatRule] = &[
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

// @table:protocols id=v4.protocols.compat_profiles object=ProviderHealth
pub const COMPAT_PROFILES: &[(&str, &[CompatRule])] = &[
    ("default", &[]),
    ("deepseek_console", DEEPSEEK_CONSOLE_RULES),
    ("minimax_anthropic", MINIMAX_ANTHROPIC_RULES),
    ("custom_tool_function", CUSTOM_TOOL_FUNCTION_RULES),
];
