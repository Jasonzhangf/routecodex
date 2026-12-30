use crate::diagnostics::ProtocolIrError;
use crate::engine::ProtocolIrEngine;
use crate::hooks::HookRegistry;
use crate::schema::{field_is_declared, schema_for, SCHEMA_NODES};
use crate::tables::{
    DirectionTables, FieldRule, NodeRuleSet, Predicate, ProtocolAdapterTable, RuleOp,
};
use crate::types::{Direction, NodeKind, ProtocolId};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

const OPENAI_CHAT_TABLE: &str = include_str!("../tables/openai_chat.adapter.json");
const RESPONSES_TABLE: &str = include_str!("../tables/responses.adapter.json");
const ANTHROPIC_TABLE: &str = include_str!("../tables/anthropic.adapter.json");
const GEMINI_TABLE: &str = include_str!("../tables/gemini.adapter.json");

#[derive(Debug, Clone)]
pub struct ProtocolRegistry {
    tables: BTreeMap<ProtocolId, Arc<ProtocolAdapterTable>>,
}

impl ProtocolRegistry {
    pub fn load_embedded(hooks: &HookRegistry) -> Result<Self, ProtocolIrError> {
        Self::from_json_tables(
            [
                OPENAI_CHAT_TABLE,
                RESPONSES_TABLE,
                ANTHROPIC_TABLE,
                GEMINI_TABLE,
            ],
            hooks,
        )
    }

    pub fn from_json_tables<'a>(
        tables: impl IntoIterator<Item = &'a str>,
        hooks: &HookRegistry,
    ) -> Result<Self, ProtocolIrError> {
        let mut parsed = Vec::new();
        for source in tables {
            let table: ProtocolAdapterTable = serde_json::from_str(source)?;
            parsed.push(table);
        }
        Self::from_tables(parsed, hooks)
    }

    pub fn from_tables(
        tables: impl IntoIterator<Item = ProtocolAdapterTable>,
        hooks: &HookRegistry,
    ) -> Result<Self, ProtocolIrError> {
        let mut registry = BTreeMap::new();
        let mut table_ids = BTreeSet::new();
        for table in tables {
            if !table_ids.insert(table.table_id.clone()) {
                return Err(ProtocolIrError::Registry(format!(
                    "duplicate adapter table id {}",
                    table.table_id
                )));
            }
            validate_table(&table, hooks)?;
            let protocol = table.protocol;
            if registry.insert(protocol, Arc::new(table)).is_some() {
                return Err(ProtocolIrError::Registry(format!(
                    "multiple adapter tables declared for protocol {}",
                    protocol.as_str()
                )));
            }
        }
        for protocol in ProtocolId::ALL {
            if !registry.contains_key(&protocol) {
                return Err(ProtocolIrError::Registry(format!(
                    "missing adapter table for protocol {}",
                    protocol.as_str()
                )));
            }
        }
        Ok(Self { tables: registry })
    }

    pub fn table(&self, protocol: ProtocolId) -> Result<&ProtocolAdapterTable, ProtocolIrError> {
        self.tables.get(&protocol).map(Arc::as_ref).ok_or_else(|| {
            ProtocolIrError::Registry(format!(
                "missing adapter table for protocol {}",
                protocol.as_str()
            ))
        })
    }

    pub fn node_rules(
        &self,
        protocol: ProtocolId,
        direction: Direction,
        node: NodeKind,
    ) -> Result<&NodeRuleSet, ProtocolIrError> {
        let table = self.table(protocol)?;
        let nodes = match direction {
            Direction::Decode => &table.decode,
            Direction::Encode => &table.encode,
        };
        nodes
            .get(&node)
            .ok_or_else(|| ProtocolIrError::MissingNodeTable {
                table_id: table.table_id.clone(),
                node,
                direction,
            })
    }

    pub fn supports_capability(&self, protocol: ProtocolId, capability: &str) -> bool {
        self.table(protocol)
            .map(|table| table.capabilities.iter().any(|entry| entry == capability))
            .unwrap_or(false)
    }

    pub fn protocols(&self) -> impl Iterator<Item = ProtocolId> + '_ {
        self.tables.keys().copied()
    }
}

fn validate_table(
    table: &ProtocolAdapterTable,
    hooks: &HookRegistry,
) -> Result<(), ProtocolIrError> {
    if table.schema_version != 1 {
        return Err(ProtocolIrError::Schema(format!(
            "{}: unsupported schema_version {}",
            table.table_id, table.schema_version
        )));
    }
    if table.table_id.trim().is_empty() {
        return Err(ProtocolIrError::Schema(
            "adapter table_id must not be empty".to_owned(),
        ));
    }
    let mut seen_capabilities = BTreeSet::new();
    for capability in &table.capabilities {
        if capability.trim().is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{}: capability must not be empty",
                table.table_id
            )));
        }
        if !seen_capabilities.insert(capability.as_str()) {
            return Err(ProtocolIrError::Schema(format!(
                "{}: duplicate capability {capability}",
                table.table_id
            )));
        }
    }
    for direction in Direction::ALL {
        let nodes = match direction {
            Direction::Decode => &table.decode,
            Direction::Encode => &table.encode,
        };
        validate_direction(table, direction, nodes, hooks)?;
        hooks.validate_table_with_direction(table, direction)?;
    }
    Ok(())
}

fn validate_direction(
    table: &ProtocolAdapterTable,
    direction: Direction,
    nodes: &DirectionTables,
    hooks: &HookRegistry,
) -> Result<(), ProtocolIrError> {
    let schema_nodes: BTreeSet<NodeKind> = SCHEMA_NODES.iter().map(|entry| entry.node).collect();
    for node in nodes.keys() {
        if !schema_nodes.contains(node) {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}: unknown node {}",
                table.table_id,
                node.as_str()
            )));
        }
    }
    for schema in SCHEMA_NODES {
        let rule_set =
            nodes
                .get(&schema.node)
                .ok_or_else(|| ProtocolIrError::MissingNodeTable {
                    table_id: table.table_id.clone(),
                    node: schema.node,
                    direction,
                })?;
        validate_node_rules(table, direction, schema.node, rule_set, hooks)?;
    }
    Ok(())
}

fn validate_node_rules(
    table: &ProtocolAdapterTable,
    direction: Direction,
    node: NodeKind,
    rule_set: &NodeRuleSet,
    hooks: &HookRegistry,
) -> Result<(), ProtocolIrError> {
    let schema = schema_for(node).ok_or_else(|| {
        ProtocolIrError::Schema(format!(
            "{}: missing schema for node {}",
            table.table_id,
            node.as_str()
        ))
    })?;
    let mut declared = BTreeSet::new();
    for rule in &rule_set.rules {
        if !field_is_declared(node, &rule.field) {
            return Err(ProtocolIrError::UnknownField {
                table_id: table.table_id.clone(),
                direction,
                node,
                field: rule.field.clone(),
            });
        }
        if !declared.insert(rule.field.as_str()) && !matches!(rule.op, RuleOp::ConstWhen { .. }) {
            return Err(ProtocolIrError::DuplicateField {
                table_id: table.table_id.clone(),
                direction,
                node,
                field: rule.field.clone(),
            });
        }
        if matches!(rule.op, RuleOp::ContentUrl { .. }) {
            for implicit in ["data", "media_type"] {
                if !declared.insert(implicit) {
                    return Err(ProtocolIrError::DuplicateField {
                        table_id: table.table_id.clone(),
                        direction,
                        node,
                        field: implicit.to_owned(),
                    });
                }
            }
        }
        validate_field_rule(table, direction, node, rule, hooks)?;
    }
    for unsupported in &rule_set.unsupported {
        if !field_is_declared(node, &unsupported.field) {
            return Err(ProtocolIrError::UnknownField {
                table_id: table.table_id.clone(),
                direction,
                node,
                field: unsupported.field.clone(),
            });
        }
        if !declared.insert(unsupported.field.as_str()) {
            return Err(ProtocolIrError::DuplicateField {
                table_id: table.table_id.clone(),
                direction,
                node,
                field: unsupported.field.clone(),
            });
        }
        if unsupported.reason.trim().is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/{node}: unsupported field {} requires a reason",
                table.table_id, unsupported.field
            )));
        }
    }
    if let Some(reason) = &rule_set.unsupported_all {
        if reason.trim().is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/{node}: unsupported_all requires a reason",
                table.table_id
            )));
        }
    }
    if !rule_set.stream_variants.is_empty() {
        if node != NodeKind::StreamEvent {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/{node}: stream_variants is only valid for stream_event",
                table.table_id
            )));
        }
        validate_stream_variants(table, direction, &rule_set.stream_variants)?;
    }
    let missing: Vec<&str> = schema
        .fields
        .iter()
        .copied()
        .filter(|field| !declared.contains(field))
        .collect();
    if !missing.is_empty()
        && rule_set.unsupported_all.is_none()
        && rule_set.stream_variants.is_empty()
    {
        return Err(ProtocolIrError::IncompleteNodeTable {
            table_id: table.table_id.clone(),
            direction,
            node,
            message: format!("missing declarations for fields: {}", missing.join(", ")),
        });
    }
    Ok(())
}

fn validate_stream_variants(
    table: &ProtocolAdapterTable,
    direction: Direction,
    variants: &[crate::tables::StreamEventVariant],
) -> Result<(), ProtocolIrError> {
    let allowed_kinds = [
        "response_started",
        "item_added",
        "content_delta",
        "tool_call_delta",
        "reasoning_delta",
        "item_done",
        "usage",
        "response_completed",
        "error",
        "extension",
    ];
    for variant in variants {
        if !allowed_kinds.contains(&variant.kind.as_str()) {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/stream_event: unknown canonical stream event kind {}",
                table.table_id, variant.kind
            )));
        }
        let missing_required = match variant.kind.as_str() {
            "content_delta" | "reasoning_delta" => variant.delta.is_none(),
            "tool_call_delta" => variant.arguments_delta.is_none(),
            "usage" => variant.usage.is_none(),
            "item_added" => variant.item.is_none(),
            "response_completed" => variant.response.is_none() && variant.finish.is_none(),
            "error" => variant.message.is_none(),
            _ => false,
        };
        if missing_required {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/stream_event: variant {} is missing required field mapping",
                table.table_id, variant.kind
            )));
        }
        let item_nodes = variant
            .item_node
            .iter()
            .chain(variant.item_variants.values());
        for node in item_nodes {
            if !matches!(
                node,
                NodeKind::Message | NodeKind::ToolCall | NodeKind::ToolResult | NodeKind::Reasoning
            ) {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/stream_event: item mapping uses non-item node {}",
                    table.table_id,
                    node.as_str()
                )));
            }
        }
        if variant.item_discriminant.is_some() && variant.item_variants.is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/stream_event: item_discriminant requires item_variants",
                table.table_id
            )));
        }
        if direction == Direction::Encode {
            let mut targets = BTreeSet::new();
            for ir_value in variant.finish_values.values() {
                if !targets.insert(ir_value.as_str()) {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/stream_event: duplicate finish target {ir_value}",
                        table.table_id
                    )));
                }
            }
        }
        validate_stream_match(table, direction, &variant.match_rule)?;
    }
    Ok(())
}

fn validate_stream_match(
    table: &ProtocolAdapterTable,
    direction: Direction,
    rule: &crate::tables::StreamMatch,
) -> Result<(), ProtocolIrError> {
    use crate::tables::StreamMatch;
    let check_path = |path: &str| -> Result<(), ProtocolIrError> {
        if path.trim().is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/stream_event: stream match path must not be empty",
                table.table_id
            )));
        }
        Ok(())
    };
    match rule {
        StreamMatch::PathEquals { path, value } => {
            check_path(path)?;
            if value.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/stream_event: stream match value must not be empty",
                    table.table_id
                )));
            }
        }
        StreamMatch::PathPresent { path } | StreamMatch::PathAbsent { path } => check_path(path)?,
        StreamMatch::AllPresent { paths } => {
            if paths.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/stream_event: all_present requires paths",
                    table.table_id
                )));
            }
            for path in paths {
                check_path(path)?;
            }
        }
        StreamMatch::All { matches } => {
            if matches.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/stream_event: all match requires matches",
                    table.table_id
                )));
            }
            for nested in matches {
                validate_stream_match(table, direction, nested)?;
            }
        }
        StreamMatch::Always => {}
    }
    Ok(())
}

fn validate_field_rule(
    table: &ProtocolAdapterTable,
    direction: Direction,
    node: NodeKind,
    rule: &FieldRule,
    hooks: &HookRegistry,
) -> Result<(), ProtocolIrError> {
    if let Some(predicate) = &rule.predicate {
        validate_predicate(table, direction, node, &rule.field, predicate)?;
    }
    match &rule.op {
        RuleOp::Direct { wire } => {
            require_wire(table, direction, node, &rule.field, wire)?;
        }
        RuleOp::Enum {
            wire,
            values,
            preserve_wire: _,
            preserve_unknown: _,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            if values.is_empty() {
                return Err(ProtocolIrError::InvalidEnumMapping {
                    table_id: table.table_id.clone(),
                    direction,
                    node,
                    field: rule.field.clone(),
                    message: "enum mapping must not be empty".to_owned(),
                });
            }
            let mut targets = BTreeSet::new();
            for (wire_value, ir_value) in values {
                if wire_value.is_empty() || ir_value.is_empty() {
                    return Err(ProtocolIrError::InvalidEnumMapping {
                        table_id: table.table_id.clone(),
                        direction,
                        node,
                        field: rule.field.clone(),
                        message: "enum keys and values must not be empty".to_owned(),
                    });
                }
                if direction == Direction::Encode && !targets.insert(ir_value.as_str()) {
                    return Err(ProtocolIrError::InvalidEnumMapping {
                        table_id: table.table_id.clone(),
                        direction,
                        node,
                        field: rule.field.clone(),
                        message: format!("duplicate enum target {ir_value}"),
                    });
                }
            }
        }
        RuleOp::Const { .. } => {}
        RuleOp::Nested {
            wire,
            node: nested_node,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            require_node(table, direction, node, &rule.field, *nested_node)?;
        }
        RuleOp::List {
            wire,
            node: nested_node,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            require_node(table, direction, node, &rule.field, *nested_node)?;
        }
        RuleOp::NestedList {
            wire,
            inner_wire,
            node: nested_node,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            require_wire(table, direction, node, &rule.field, inner_wire)?;
            require_node(table, direction, node, &rule.field, *nested_node)?;
        }
        RuleOp::PresenceEnum { values, default } => {
            if values.is_empty() || default.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: presence enum requires values and default",
                    table.table_id, rule.field
                )));
            }
            for (wire_field, ir_value) in values {
                if wire_field.trim().is_empty() || ir_value.trim().is_empty() {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: presence enum keys and values must not be empty",
                        table.table_id, rule.field
                    )));
                }
            }
        }
        RuleOp::EnumPath { path, values } => {
            if path.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: enum path must not be empty",
                    table.table_id, rule.field
                )));
            }
            if values.is_empty() {
                return Err(ProtocolIrError::InvalidEnumMapping {
                    table_id: table.table_id.clone(),
                    direction,
                    node,
                    field: rule.field.clone(),
                    message: "enum path mapping must not be empty".to_owned(),
                });
            }
            let mut targets = BTreeSet::new();
            for (wire_value, ir_value) in values {
                if wire_value.is_empty() || ir_value.is_empty() {
                    return Err(ProtocolIrError::InvalidEnumMapping {
                        table_id: table.table_id.clone(),
                        direction,
                        node,
                        field: rule.field.clone(),
                        message: "enum path keys and values must not be empty".to_owned(),
                    });
                }
                if direction == Direction::Encode && !targets.insert(ir_value.as_str()) {
                    return Err(ProtocolIrError::InvalidEnumMapping {
                        table_id: table.table_id.clone(),
                        direction,
                        node,
                        field: rule.field.clone(),
                        message: format!("duplicate enum path target {ir_value}"),
                    });
                }
            }
        }
        RuleOp::ItemList {
            wire,
            discriminant,
            variants,
            default_node,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            if discriminant.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: item list discriminant must not be empty",
                    table.table_id, rule.field
                )));
            }
            if variants.is_empty() && default_node.is_none() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: item list requires variants or default_node",
                    table.table_id, rule.field
                )));
            }
            for (wire_kind, variant_node) in variants {
                if wire_kind.trim().is_empty() {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: item list variant key must not be empty",
                        table.table_id, rule.field
                    )));
                }
                require_node(table, direction, node, &rule.field, *variant_node)?;
            }
            if let Some(default_node) = default_node {
                require_node(table, direction, node, &rule.field, *default_node)?;
            }
        }
        RuleOp::Content { wire, .. } => {
            require_wire(table, direction, node, &rule.field, wire)?;
        }
        RuleOp::TextList {
            wire,
            text_key,
            item_type: _,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            if text_key.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: text list text_key must not be empty",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::Flatten {
            wire,
            node: nested_node,
        } => {
            if wire.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: flatten requires at least one wire field",
                    table.table_id, rule.field
                )));
            }
            for wire_field in wire {
                require_wire(table, direction, node, &rule.field, wire_field)?;
            }
            require_node(table, direction, node, &rule.field, *nested_node)?;
        }
        RuleOp::StringMap { wire } => {
            require_wire(table, direction, node, &rule.field, wire)?;
        }
        RuleOp::Path { path } | RuleOp::PeekPath { path } => {
            if path.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: path must not be empty",
                    table.table_id, rule.field
                )));
            }
            for segment in path {
                if segment.trim().is_empty() {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: path segment must not be empty",
                        table.table_id, rule.field
                    )));
                }
            }
        }
        RuleOp::ToolArguments {
            path,
            malformed_wrapper_field,
            ..
        } => {
            if node != NodeKind::ToolCall || rule.field != "arguments" {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: tool_arguments is only valid for tool_call.arguments",
                    table.table_id, rule.field
                )));
            }
            if path.is_empty() || path.iter().any(|segment| segment.trim().is_empty()) {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: tool_arguments path must not be empty",
                    table.table_id, rule.field
                )));
            }
            if malformed_wrapper_field
                .as_deref()
                .is_some_and(|field| field.trim().is_empty())
            {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: malformed wrapper field must not be empty",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::ToolChoice { wire, .. } => {
            if node != NodeKind::Request || rule.field != "tool_choice" {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: tool_choice is only valid for request.tool_choice",
                    table.table_id, rule.field
                )));
            }
            if wire.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: tool_choice wire must not be empty",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::ResponseFormat { .. } => {
            if node != NodeKind::Request || rule.field != "response_format" {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: response_format is only valid for request.response_format",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::Reasoning { .. } => {
            if node != NodeKind::Request || rule.field != "reasoning" {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: reasoning is only valid for request.reasoning",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::ContentUrl { path } => {
            if node != NodeKind::ContentPart || rule.field != "url" {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: content_url is only valid for content_part.url",
                    table.table_id, rule.field
                )));
            }
            if path.is_empty() || path.iter().any(|segment| segment.trim().is_empty()) {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: content_url path must not be empty",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::ConstWhen {
            path,
            present_field,
            value,
        } => {
            if node != NodeKind::ContentPart
                || !field_is_declared(NodeKind::ContentPart, present_field)
            {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: const_when is only valid for declared content_part fields",
                    table.table_id, rule.field
                )));
            }
            if path.is_empty() || path.iter().any(|segment| segment.trim().is_empty()) {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: const_when path must not be empty",
                    table.table_id, rule.field
                )));
            }
            if value.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: const_when value must not be empty",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::ContentPath { path, .. } => {
            if node != NodeKind::Message && node != NodeKind::ToolResult {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: content_path is only valid for message/content fields",
                    table.table_id, rule.field
                )));
            }
            if rule.field != "content" {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: content_path is only valid for content fields",
                    table.table_id, rule.field
                )));
            }
            if path.is_empty() || path.iter().any(|segment| segment.trim().is_empty()) {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: content_path path must not be empty",
                    table.table_id, rule.field
                )));
            }
        }
        RuleOp::ItemStream {
            wire,
            item_field,
            index_field,
            discriminant,
            variants,
            default_node,
        } => {
            require_wire(table, direction, node, &rule.field, wire)?;
            if discriminant.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: item stream discriminant must not be empty",
                    table.table_id, rule.field
                )));
            }
            if item_field
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
                || index_field
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
            {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: item stream wrapper fields must not be empty",
                    table.table_id, rule.field
                )));
            }
            if variants.is_empty() && default_node.is_none() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: item stream requires variants or default_node",
                    table.table_id, rule.field
                )));
            }
            for (variant_key, variant) in variants {
                if variant_key.trim().is_empty() {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: item stream variant key must not be empty",
                        table.table_id, rule.field
                    )));
                }
                validate_item_variant_spec(table, direction, node, &rule.field, variant)?;
            }
            if let Some(default_node) = default_node {
                require_node(table, direction, node, &rule.field, *default_node)?;
            }
        }
        RuleOp::ItemStreams { sources } => {
            if sources.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: item streams requires at least one source",
                    table.table_id, rule.field
                )));
            }
            for source in sources {
                require_wire(table, direction, node, &rule.field, &source.wire)?;
                if source.text_message_role.is_some() {
                    if source
                        .text_message_role
                        .as_deref()
                        .is_some_and(|role| role.trim().is_empty())
                    {
                        return Err(ProtocolIrError::Schema(format!(
                            "{} {direction}/{node}.{}: item stream text_message_role must not be empty",
                            table.table_id, rule.field
                        )));
                    }
                    if source.discriminant.is_some()
                        || !source.variants.is_empty()
                        || source.default_node.is_some()
                    {
                        return Err(ProtocolIrError::Schema(format!(
                            "{} {direction}/{node}.{}: text_message_role source cannot also declare variants",
                            table.table_id, rule.field
                        )));
                    }
                    if source
                        .text_object_wire
                        .as_deref()
                        .is_some_and(|wire| wire.trim().is_empty())
                    {
                        return Err(ProtocolIrError::Schema(format!(
                            "{} {direction}/{node}.{}: text_object_wire must not be empty",
                            table.table_id, rule.field
                        )));
                    }
                    continue;
                }
                if source
                    .text_object_wire
                    .as_deref()
                    .is_some_and(|wire| wire.trim().is_empty())
                {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: text_object_wire must not be empty",
                        table.table_id, rule.field
                    )));
                }
                let discriminant = source.discriminant.as_deref().unwrap_or("");
                if discriminant.trim().is_empty() {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: item stream source discriminant must not be empty",
                        table.table_id, rule.field
                    )));
                }
                if source
                    .item_field
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
                    || source
                        .index_field
                        .as_deref()
                        .is_some_and(|value| value.trim().is_empty())
                {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: item stream wrapper fields must not be empty",
                        table.table_id, rule.field
                    )));
                }
                if source.variants.is_empty() && source.default_node.is_none() {
                    return Err(ProtocolIrError::Schema(format!(
                        "{} {direction}/{node}.{}: item stream source requires variants or default_node",
                        table.table_id, rule.field
                    )));
                }
                for (variant_key, variant) in &source.variants {
                    if variant_key.trim().is_empty() {
                        return Err(ProtocolIrError::Schema(format!(
                            "{} {direction}/{node}.{}: item stream variant key must not be empty",
                            table.table_id, rule.field
                        )));
                    }
                    validate_item_variant_spec(table, direction, node, &rule.field, variant)?;
                }
                if let Some(default_node) = source.default_node {
                    require_node(table, direction, node, &rule.field, default_node)?;
                }
            }
        }
        RuleOp::Rest => {}
        RuleOp::Hook { hook_id, wire } => {
            if hook_id.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: hook_id must not be empty",
                    table.table_id, rule.field
                )));
            }
            if wire.is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: hook requires at least one wire field",
                    table.table_id, rule.field
                )));
            }
            for wire_field in wire {
                require_wire(table, direction, node, &rule.field, wire_field)?;
            }
            if !hooks.contains(hook_id) {
                return Err(ProtocolIrError::UnknownHook {
                    table_id: table.table_id.clone(),
                    direction,
                    node,
                    field: rule.field.clone(),
                    hook_id: hook_id.clone(),
                });
            }
        }
        RuleOp::Unsupported { reason, wire } => {
            if reason.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{}: unsupported rule requires a reason",
                    table.table_id, rule.field
                )));
            }
            if let Some(wire_field) = wire {
                require_wire(table, direction, node, &rule.field, wire_field)?;
            }
        }
    }
    Ok(())
}

fn validate_item_variant_spec(
    table: &ProtocolAdapterTable,
    direction: Direction,
    node: NodeKind,
    field: &str,
    variant: &crate::tables::ItemVariantSpec,
) -> Result<(), ProtocolIrError> {
    require_node(table, direction, node, field, variant.node)?;
    for embedded in &variant.embedded {
        require_wire(table, direction, node, field, &embedded.wire)?;
        require_node(table, direction, node, field, embedded.node)?;
    }
    for content in &variant.content_embedded {
        require_wire(table, direction, node, field, &content.wire)?;
        if content.discriminant.trim().is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/{node}.{field}: content embedded discriminant must not be empty",
                table.table_id
            )));
        }
        if content.variants.is_empty() && content.presence_variants.is_empty() {
            return Err(ProtocolIrError::Schema(format!(
                "{} {direction}/{node}.{field}: content embedded requires variants or presence_variants",
                table.table_id
            )));
        }
        for (kind, variant_node) in &content.variants {
            if kind.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{field}: content embedded variant key must not be empty",
                    table.table_id
                )));
            }
            require_node(table, direction, node, field, *variant_node)?;
        }
        for (wire_field, variant_node) in &content.presence_variants {
            if wire_field.trim().is_empty() {
                return Err(ProtocolIrError::Schema(format!(
                    "{} {direction}/{node}.{field}: content embedded presence key must not be empty",
                    table.table_id
                )));
            }
            require_node(table, direction, node, field, *variant_node)?;
        }
    }
    if let Some(wrap) = &variant.wrap {
        require_wire(table, direction, node, field, &wrap.wire_field)?;
    }
    Ok(())
}

fn require_wire(
    table: &ProtocolAdapterTable,
    direction: Direction,
    node: NodeKind,
    field: &str,
    wire: &str,
) -> Result<(), ProtocolIrError> {
    if wire.trim().is_empty() {
        return Err(ProtocolIrError::Schema(format!(
            "{} {direction}/{node}.{field}: wire field must not be empty",
            table.table_id
        )));
    }
    Ok(())
}

fn require_node(
    table: &ProtocolAdapterTable,
    direction: Direction,
    node: NodeKind,
    field: &str,
    nested_node: NodeKind,
) -> Result<(), ProtocolIrError> {
    if schema_for(nested_node).is_none() {
        return Err(ProtocolIrError::Schema(format!(
            "{} {direction}/{node}.{field}: unknown nested node {}",
            table.table_id,
            nested_node.as_str()
        )));
    }
    Ok(())
}

fn validate_predicate(
    table: &ProtocolAdapterTable,
    direction: Direction,
    node: NodeKind,
    field: &str,
    predicate: &Predicate,
) -> Result<(), ProtocolIrError> {
    let invalid = |message: &str| {
        Err(ProtocolIrError::InvalidPredicate {
            table_id: table.table_id.clone(),
            direction,
            node,
            field: field.to_owned(),
            message: message.to_owned(),
        })
    };
    match predicate {
        Predicate::WireFieldPresent { wire } => {
            if wire.trim().is_empty() {
                invalid("wire field must not be empty")
            } else {
                Ok(())
            }
        }
        Predicate::WireFieldEquals { wire, value } => {
            if wire.trim().is_empty() {
                invalid("wire field must not be empty")
            } else if value.is_empty() {
                invalid("wire field value must not be empty")
            } else {
                Ok(())
            }
        }
        Predicate::NodeKind { .. } => Ok(()),
        Predicate::TargetCapability { capability, .. } => {
            if capability.trim().is_empty() {
                invalid("capability must not be empty")
            } else {
                Ok(())
            }
        }
    }
}

impl HookRegistry {
    fn validate_table_with_direction(
        &self,
        table: &ProtocolAdapterTable,
        direction: Direction,
    ) -> Result<(), ProtocolIrError> {
        self.validate_table(table, direction)
    }
}

/// Process-wide embedded adapter tables shared by protocol helpers that run
/// the unified engine without an external registry handle.
pub(crate) struct EmbeddedProtocolIr {
    hooks: HookRegistry,
    registry: ProtocolRegistry,
}

impl EmbeddedProtocolIr {
    pub(crate) fn engine(&self) -> ProtocolIrEngine<'_> {
        ProtocolIrEngine::new(&self.registry, &self.hooks)
    }
}

pub(crate) fn embedded_protocol_ir() -> Option<&'static EmbeddedProtocolIr> {
    static INSTANCE: OnceLock<Option<EmbeddedProtocolIr>> = OnceLock::new();
    INSTANCE
        .get_or_init(|| {
            let hooks = HookRegistry::new();
            let registry = ProtocolRegistry::load_embedded(&hooks).ok()?;
            Some(EmbeddedProtocolIr { hooks, registry })
        })
        .as_ref()
}

/// Direction of a JSON-roundtrip normalization through the embedded IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IrJsonSurface {
    Request,
    Response,
}

/// Decode/encode a JSON payload through the embedded unified IR engine.
/// Malformed payloads that fail engine decode/encode pass through intact so
/// downstream typed validation still owns their declared failure.
pub(crate) fn roundtrip_embedded_protocol_json(
    payload: &Value,
    protocol: ProtocolId,
    surface_kind: IrJsonSurface,
    surface: &str,
    registry_label: &str,
) -> Result<Value, String> {
    if !payload.is_object() {
        return Err(format!("protocol IR {surface} payload must be an object"));
    }
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("protocol IR {surface} serialization failed: {error}"))?;
    let state = embedded_protocol_ir()
        .ok_or_else(|| format!("protocol IR embedded {registry_label} registry failed"))?;
    let engine = state.engine();
    let output = match surface_kind {
        IrJsonSurface::Request => engine
            .decode_request(protocol, &bytes)
            .and_then(|decoded| engine.encode_request(protocol, decoded.value))
            .and_then(|encoded| encoded.to_bytes()),
        IrJsonSurface::Response => engine
            .decode_response(protocol, &bytes)
            .and_then(|decoded| engine.encode_response(protocol, decoded.value))
            .and_then(|encoded| encoded.to_bytes()),
    };
    let output = match output {
        Ok(output) => output,
        Err(_) => return Ok(payload.clone()),
    };
    serde_json::from_slice(&output)
        .map_err(|error| format!("protocol IR {surface} output parse failed: {error}"))
}
