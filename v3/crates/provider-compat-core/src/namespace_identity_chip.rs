// @chip:circuit-pure
//! Pure zero-branch classification/derivation circuit for namespace tool
//! identity.
//!
//! The stateful registry in `namespace_identity.rs` owns the request-local
//! identity maps and declaration recursion. This circuit owns the discrete
//! declaration/reference/history kind classification and the protocol-driven
//! wire-name strategy, driven by `@table:decisions` rows and AppSDK
//! combinational operators (`cmp`, `logic`, `mux`). No handwritten `if` /
//! `match` policy branch lives outside `#[cfg(test)]`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_fsm::select;

use crate::namespace_identity::ToolKind;

// @table:decisions object=NamespaceDeclarationKind module=provider-compat-core
const NAMESPACE_DECLARATION_KIND_ROWS: &[(&str, ToolKind)] = &[
    ("function", ToolKind::Function),
    ("custom", ToolKind::Custom),
];

// @table:decisions object=NamespaceHistoryCallKind module=provider-compat-core
const NAMESPACE_HISTORY_CALL_KIND_ROWS: &[(&str, ToolKind)] = &[
    ("function_call", ToolKind::Function),
    ("function", ToolKind::Function),
    ("custom_tool_call", ToolKind::Custom),
    ("custom", ToolKind::Custom),
];

// @table:decisions object=NamespaceReferenceCustomType module=provider-compat-core
const NAMESPACE_REFERENCE_CUSTOM_TYPE_ROWS: &[(&str, &str)] =
    &[("custom", "custom"), ("custom_tool_call", "custom")];

// @table:decisions object=NamespaceWireNameLimit module=provider-compat-core
const NAMESPACE_WIRE_NAME_LIMITS: &[(&str, usize)] = &[("openai-chat", 64), ("anthropic", 128)];

// @table:decisions object=NamespaceWireNameStrategy module=provider-compat-core
const NAMESPACE_WIRE_NAME_STRATEGY_ROWS: &[(&str, Option<ToolKind>, WireNameOp)] = &[
    ("openai-chat", None, WireNameOp::OpenaiChatHash),
    (
        "anthropic",
        Some(ToolKind::Custom),
        WireNameOp::AnthropicCustomTruncate,
    ),
];

/// Protocol-driven wire-name projection strategy resolved from the strategy
/// table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireNameOp {
    OpenaiChatHash,
    AnthropicCustomTruncate,
    Verbatim,
}

/// Cold policy carrying every namespace-identity decision table. The pure
/// circuit never reads a discrete rule from `()`.
#[derive(Debug, Clone, Copy)]
pub struct V3NamespaceIdentityColdPolicy {
    pub declaration_kind_rows: &'static [(&'static str, ToolKind)],
    pub history_call_kind_rows: &'static [(&'static str, ToolKind)],
    pub reference_custom_type_rows: &'static [(&'static str, &'static str)],
    pub wire_name_limit_rows: &'static [(&'static str, usize)],
    pub wire_name_strategy_rows: &'static [(&'static str, Option<ToolKind>, WireNameOp)],
}

pub const DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY: V3NamespaceIdentityColdPolicy =
    V3NamespaceIdentityColdPolicy {
        declaration_kind_rows: NAMESPACE_DECLARATION_KIND_ROWS,
        history_call_kind_rows: NAMESPACE_HISTORY_CALL_KIND_ROWS,
        reference_custom_type_rows: NAMESPACE_REFERENCE_CUSTOM_TYPE_ROWS,
        wire_name_limit_rows: NAMESPACE_WIRE_NAME_LIMITS,
        wire_name_strategy_rows: NAMESPACE_WIRE_NAME_STRATEGY_ROWS,
    };

/// Compact per-identity facts supplied by the projection shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceIdentityFacts {
    pub protocol: String,
    pub type_value: Option<String>,
    pub extension_is_custom: bool,
    pub kind: ToolKind,
    pub namespace_segments: Vec<String>,
    pub leaf_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceIdentityVerdict {
    pub kind: ToolKind,
    pub op: WireNameOp,
    pub limit: usize,
    pub qualified: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamespaceWireName {
    pub wire_name: String,
}

const _: () = assert!(std::mem::size_of::<NamespaceIdentityFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<NamespaceIdentityVerdict>() <= 128);
const _: () = assert!(std::mem::size_of::<NamespaceWireName>() <= 128);

/// Classify a declaration type spelling into its typed function/custom kind.
pub fn classify_declaration_kind(
    cold: &V3NamespaceIdentityColdPolicy,
    type_value: Option<&str>,
) -> Option<ToolKind> {
    let Some(type_value) = type_value else {
        return None;
    };
    select(cold.declaration_kind_rows, |row| cmp::eq(row.0, type_value)).map(|row| row.1)
}

/// Classify a Responses history call type spelling into its typed kind. The
/// recorded extension type wins when present; otherwise the history type row
/// resolves it.
pub fn classify_history_call_kind(
    cold: &V3NamespaceIdentityColdPolicy,
    type_value: Option<&str>,
    extension_is_custom: bool,
) -> Option<ToolKind> {
    let typed = type_value.unwrap_or_default();
    let history = select(cold.history_call_kind_rows, |row| cmp::eq(row.0, typed)).map(|row| row.1);
    mux::mux2(extension_is_custom, Some(ToolKind::Custom), history)
}

/// Classify a reference call's typed kind from its type spelling or the
/// recorded extension type.
pub fn classify_reference_kind(
    cold: &V3NamespaceIdentityColdPolicy,
    type_value: Option<&str>,
    extension_is_custom: bool,
) -> ToolKind {
    let typed = type_value.unwrap_or_default();
    let custom_by_type =
        select(cold.reference_custom_type_rows, |row| cmp::eq(row.0, typed)).is_some();
    mux::mux2(
        logic::or(custom_by_type, extension_is_custom),
        ToolKind::Custom,
        ToolKind::Function,
    )
}

/// Resolve the protocol/kind wire-name strategy and the matching name limit.
pub fn classify_wire_name_op(
    cold: &V3NamespaceIdentityColdPolicy,
    protocol: &str,
    kind: ToolKind,
) -> (WireNameOp, usize) {
    let matched = select(cold.wire_name_strategy_rows, |row| {
        cmp::eq(row.0, protocol) && row.1.is_none_or(|row_kind| cmp::eq(row_kind, kind))
    });
    let limit = select(cold.wire_name_limit_rows, |row| cmp::eq(row.0, protocol))
        .map(|row| row.1)
        .unwrap_or(usize::MAX);
    let op = matched.map(|row| row.2).unwrap_or(WireNameOp::Verbatim);
    (op, limit)
}

/// Join the namespace segments and leaf into the provider-qualified base name.
pub fn derive_namespace_wire_name(segments: &[String], leaf_name: &str) -> String {
    let qualified_namespace = segments.join("__");
    format!("{qualified_namespace}__{leaf_name}")
}

/// Anthropic names reject dots; the protected underscore form keeps the
/// original client path readable inside the provider name domain.
pub fn derive_anthropic_wire_name(name: &str) -> String {
    name.replace('.', "__")
}

pub fn derive_truncate_wire_name(name: &str, limit: usize) -> String {
    name.chars().take(limit).collect()
}

/// Apply the resolved protocol/kind strategy to the qualified base name.
pub fn project_wire_name(op: WireNameOp, limit: usize, qualified: &str) -> String {
    let hashed = crate::namespace_tools::openai_chat_namespace_wire_name(qualified);
    let anthropic = derive_truncate_wire_name(&derive_anthropic_wire_name(qualified), limit);
    let verbatim = qualified.to_owned();
    let anthropic_choice = mux::mux2_lazy(
        cmp::eq(op, WireNameOp::AnthropicCustomTruncate),
        (anthropic, verbatim),
        |(anthropic, _)| anthropic,
        |(_, verbatim)| verbatim,
    );
    mux::mux2_lazy(
        cmp::eq(op, WireNameOp::OpenaiChatHash),
        (hashed, anthropic_choice),
        |(hashed, _)| hashed,
        |(_, anthropic_choice)| anthropic_choice,
    )
}

fn chip_classify_identity_kind(
    cold: &V3NamespaceIdentityColdPolicy,
    facts: NamespaceIdentityFacts,
) -> Result<NamespaceIdentityVerdict, String> {
    let qualified = mux::mux2_lazy(
        facts.namespace_segments.is_empty(),
        &facts,
        |facts| facts.leaf_name.clone(),
        |facts| derive_namespace_wire_name(&facts.namespace_segments, &facts.leaf_name),
    );
    let (op, limit) = classify_wire_name_op(cold, &facts.protocol, facts.kind);
    Ok(NamespaceIdentityVerdict {
        kind: facts.kind,
        op,
        limit,
        qualified,
    })
}

fn chip_project_wire_name(
    _cold: &V3NamespaceIdentityColdPolicy,
    verdict: NamespaceIdentityVerdict,
) -> Result<NamespaceWireName, String> {
    let wire_name = project_wire_name(verdict.op, verdict.limit, &verdict.qualified);
    Ok(NamespaceWireName { wire_name })
}

#[compile_chips(typed)]
pub fn v3_namespace_identity_wire_name_circuit(
) -> impl CompositeChip<V3NamespaceIdentityColdPolicy, NamespaceIdentityFacts, NamespaceWireName> {
    StaticChain::bind_chips(
        "routecodex.v3.namespace_identity.wire_name",
        "namespace-identity-facts",
        "namespace-wire-name",
        [
            Chip::new(
                "classify_identity_kind",
                "namespace-identity-facts",
                "namespace-identity-verdict",
                Effect::Pure,
                chip_classify_identity_kind,
            ),
            Chip::new(
                "project_wire_name",
                "namespace-identity-verdict",
                "namespace-wire-name",
                Effect::Pure,
                chip_project_wire_name,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_kind_table_maps_function_and_custom() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        assert_eq!(
            classify_declaration_kind(cold, Some("function")),
            Some(ToolKind::Function)
        );
        assert_eq!(
            classify_declaration_kind(cold, Some("custom")),
            Some(ToolKind::Custom)
        );
        assert_eq!(classify_declaration_kind(cold, Some("namespace")), None);
        assert_eq!(classify_declaration_kind(cold, None), None);
    }

    #[test]
    fn history_call_kind_table_maps_recorded_and_type_spellings() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        assert_eq!(
            classify_history_call_kind(cold, Some("function_call"), false),
            Some(ToolKind::Function)
        );
        assert_eq!(
            classify_history_call_kind(cold, Some("function"), false),
            Some(ToolKind::Function)
        );
        assert_eq!(
            classify_history_call_kind(cold, Some("custom_tool_call"), false),
            Some(ToolKind::Custom)
        );
        assert_eq!(
            classify_history_call_kind(cold, Some("custom"), false),
            Some(ToolKind::Custom)
        );
        assert_eq!(
            classify_history_call_kind(cold, Some("unknown"), false),
            None
        );
        assert_eq!(
            classify_history_call_kind(cold, Some("unknown"), true),
            Some(ToolKind::Custom)
        );
    }

    #[test]
    fn reference_kind_table_maps_custom_types_and_extension() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        assert_eq!(
            classify_reference_kind(cold, Some("custom"), false),
            ToolKind::Custom
        );
        assert_eq!(
            classify_reference_kind(cold, Some("custom_tool_call"), false),
            ToolKind::Custom
        );
        assert_eq!(
            classify_reference_kind(cold, Some("function"), false),
            ToolKind::Function
        );
        assert_eq!(
            classify_reference_kind(cold, Some("function"), true),
            ToolKind::Custom
        );
    }

    #[test]
    fn wire_name_strategy_table_resolves_protocol_and_kind() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        assert_eq!(
            classify_wire_name_op(cold, "openai-chat", ToolKind::Function).0,
            WireNameOp::OpenaiChatHash
        );
        assert_eq!(
            classify_wire_name_op(cold, "anthropic", ToolKind::Custom).0,
            WireNameOp::AnthropicCustomTruncate
        );
        assert_eq!(
            classify_wire_name_op(cold, "anthropic", ToolKind::Function).0,
            WireNameOp::Verbatim
        );
        assert_eq!(
            classify_wire_name_op(cold, "openai-responses", ToolKind::Custom).0,
            WireNameOp::Verbatim
        );
    }

    #[test]
    fn circuit_projects_openai_chat_hashed_namespace_name() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        let circuit = v3_namespace_identity_wire_name_circuit();
        let facts = NamespaceIdentityFacts {
            protocol: "openai-chat".to_string(),
            type_value: Some("function".to_string()),
            extension_is_custom: false,
            kind: ToolKind::Function,
            namespace_segments: vec!["alpha".to_string(), "beta".to_string()],
            leaf_name: "search".to_string(),
        };
        let out = circuit
            .run(cold, facts)
            .expect("circuit must project the wire name");
        assert!(out.wire_name.starts_with("alpha__beta__search"));
    }

    #[test]
    fn circuit_projects_anthropic_custom_underscore_name() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        let circuit = v3_namespace_identity_wire_name_circuit();
        let facts = NamespaceIdentityFacts {
            protocol: "anthropic".to_string(),
            type_value: Some("custom".to_string()),
            extension_is_custom: false,
            kind: ToolKind::Custom,
            namespace_segments: vec!["alpha.beta".to_string()],
            leaf_name: "search".to_string(),
        };
        let out = circuit
            .run(cold, facts)
            .expect("circuit must project the wire name");
        assert!(!out.wire_name.contains('.'));
        assert!(out.wire_name.contains("alpha__beta"));
    }

    #[test]
    fn circuit_projects_plain_verbatim_name() {
        let cold = &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY;
        let circuit = v3_namespace_identity_wire_name_circuit();
        let facts = NamespaceIdentityFacts {
            protocol: "openai-responses".to_string(),
            type_value: Some("function".to_string()),
            extension_is_custom: false,
            kind: ToolKind::Function,
            namespace_segments: Vec::new(),
            leaf_name: "plain_tool".to_string(),
        };
        let out = circuit
            .run(cold, facts)
            .expect("circuit must project the wire name");
        assert_eq!(out.wire_name, "plain_tool");
    }
}
