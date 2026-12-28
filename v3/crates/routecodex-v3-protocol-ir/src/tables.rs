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
    #[serde(default)]
    pub content_embedded: Vec<ContentEmbeddedSpec>,
    #[serde(default)]
    pub wrap: Option<ContentWrap>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddedItemList {
    pub wire: String,
    pub node: NodeKind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentEmbeddedSpec {
    pub wire: String,
    pub discriminant: String,
    #[serde(default)]
    pub variants: BTreeMap<String, NodeKind>,
    #[serde(default)]
    pub presence_variants: BTreeMap<String, NodeKind>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentWrap {
    pub wire_field: String,
    #[serde(default)]
    pub inject: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemStreamSource {
    pub wire: String,
    #[serde(default)]
    pub item_field: Option<String>,
    #[serde(default)]
    pub index_field: Option<String>,
    #[serde(default)]
    pub discriminant: Option<String>,
    #[serde(default)]
    pub variants: BTreeMap<String, ItemVariantSpec>,
    #[serde(default)]
    pub default_node: Option<NodeKind>,
    #[serde(default)]
    pub text_message_role: Option<String>,
    #[serde(default)]
    pub text_object_wire: Option<String>,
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
    #[serde(default)]
    pub omit_when: Option<String>,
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
        #[serde(default)]
        preserve_unknown: bool,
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
    NestedList {
        wire: String,
        inner_wire: String,
        node: NodeKind,
    },
    PresenceEnum {
        values: BTreeMap<String, String>,
        default: String,
    },
    EnumPath {
        path: Vec<String>,
        values: BTreeMap<String, String>,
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
        #[serde(default = "default_true")]
        collapse: bool,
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
    ItemStreams {
        sources: Vec<ItemStreamSource>,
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

fn default_true() -> bool {
    true
}

impl NodeRuleSet {
    pub fn explicit_rule(&self, field: &str) -> Option<&FieldRule> {
        self.rules.iter().find(|rule| rule.field == field)
    }

    pub fn has_explicit_unsupported(&self, field: &str) -> bool {
        self.unsupported.iter().any(|entry| entry.field == field)
    }
}
