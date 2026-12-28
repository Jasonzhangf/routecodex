use crate::types::{NodeKind, ProtocolId};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtocolAdapterTable {
    pub schema_version: u32,
    pub table_id: String,
    pub protocol: ProtocolId,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub decode: DirectionTables,
    pub encode: DirectionTables,
}

pub type DirectionTables = BTreeMap<NodeKind, NodeRuleSet>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeRuleSet {
    #[serde(default)]
    pub rules: Vec<FieldRule>,
    #[serde(default)]
    pub unsupported_all: Option<String>,
    #[serde(default)]
    pub unsupported: Vec<UnsupportedField>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemVariantSpec {
    pub node: NodeKind,
    #[serde(default)]
    pub embedded: Vec<EmbeddedItemList>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddedItemList {
    pub wire: String,
    pub node: NodeKind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnsupportedField {
    pub field: String,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FieldRule {
    pub field: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub predicate: Option<Predicate>,
    #[serde(flatten)]
    pub op: RuleOp,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RuleOp {
    Direct {
        wire: String,
    },
    Enum {
        wire: String,
        values: BTreeMap<String, String>,
        #[serde(default)]
        preserve_wire: bool,
    },
    Const {
        value: Value,
    },
    Nested {
        wire: String,
        node: NodeKind,
    },
    List {
        wire: String,
        node: NodeKind,
    },
    ItemList {
        wire: String,
        discriminant: String,
        variants: BTreeMap<String, NodeKind>,
        #[serde(default)]
        default_node: Option<NodeKind>,
    },
    Content {
        wire: String,
    },
    TextList {
        wire: String,
        text_key: String,
        #[serde(default)]
        item_type: Option<String>,
    },
    Flatten {
        wire: Vec<String>,
        node: NodeKind,
    },
    StringMap {
        wire: String,
    },
    Path {
        path: Vec<String>,
    },
    PeekPath {
        path: Vec<String>,
    },
    ItemStream {
        wire: String,
        #[serde(default)]
        item_field: Option<String>,
        #[serde(default)]
        index_field: Option<String>,
        discriminant: String,
        variants: BTreeMap<String, ItemVariantSpec>,
        #[serde(default)]
        default_node: Option<NodeKind>,
    },
    Rest,
    Hook {
        hook_id: String,
        wire: Vec<String>,
    },
    Unsupported {
        reason: String,
        #[serde(default)]
        wire: Option<String>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "predicate", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    WireFieldPresent {
        wire: String,
    },
    WireFieldEquals {
        wire: String,
        value: String,
    },
    NodeKind {
        kind: NodeKind,
    },
    TargetCapability {
        protocol: ProtocolId,
        capability: String,
    },
}

impl NodeRuleSet {
    pub fn explicit_rule(&self, field: &str) -> Option<&FieldRule> {
        self.rules.iter().find(|rule| rule.field == field)
    }

    pub fn has_explicit_unsupported(&self, field: &str) -> bool {
        self.unsupported.iter().any(|entry| entry.field == field)
    }
}
