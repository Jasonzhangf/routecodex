use super::{FieldDirection, FieldOperatorRegistry};
use routecodex_v3_config::table_fsm;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileError(pub(crate) String);
impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ProfileError {}

// @table:decisions object=FieldWalkerRequiredWhitelistProtocols module=operation-runner
const FIELD_WALKER_REQUIRED_WHITELIST_PROTOCOLS: &[(&str, bool)] =
    &[("responses", true), ("gemini", true)];
// @table:decisions object=FieldWalkerRuleShapes module=operation-runner
const FIELD_WALKER_RULE_SHAPES: &[(&str, bool)] = &[
    ("object", true),
    ("array", true),
    ("array_item", true),
    ("leaf", true),
    ("opaque_complete_value", true),
    ("inverse_projection", true),
    ("fold_merge", true),
    ("unrepresentable", true),
];

pub(crate) struct FieldProfile {
    pub(crate) protocol: String,
    pub(crate) direction: FieldDirection,
    pub(super) rules: Vec<Rule>,
    inventory: BTreeSet<String>,
    allowed_top_level: BTreeSet<String>,
    field_moves: Vec<DeclaredMove>,
    opaque_paths: BTreeSet<String>,
}

#[derive(Clone, Deserialize)]
pub(super) struct DeclaredMove {
    group: String,
    source_path: String,
    destination_path: String,
    collision_policy: String,
    operator: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct Rule {
    pub(super) path: String,
    #[serde(default)]
    pub(super) consumer: Option<String>,
    #[serde(default)]
    pub(super) scalar_consumer: Option<String>,
    #[serde(default)]
    pub(super) structure_only: bool,
    pub(super) shape: String,
    #[serde(default)]
    pub(super) typed_discriminator_cases: Option<Discriminator>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Discriminator {
    discriminator_path: String,
    cases: Vec<Case>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Case {
    type_value: Option<Value>,
    pub(super) semantic_id: String,
    pub(super) operator: String,
    #[serde(default)]
    predicates: Vec<Predicate>,
}
#[derive(Clone, Deserialize)]
struct Predicate {
    path: String,
    value: Option<Value>,
    state: Option<String>,
}

impl Rule {
    pub(super) fn matches_shape(&self, value: &Value) -> bool {
        let shape = self
            .shape
            .strip_prefix("enum(")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(&self.shape);
        shape.split(',').any(|shape| match shape.trim() {
            "object" => value.is_object(),
            "array" => value.is_array(),
            // Manifest array_item describes field location, not its value type.
            "array_item" if !self.structure_only => true,
            "array_item" => value.is_array(),
            "leaf" => !value.is_object() && !value.is_array(),
            "opaque_complete_value" | "inverse_projection" | "fold_merge" | "unrepresentable" => {
                true
            }
            _ => false,
        })
    }

    pub(super) fn branch<'a>(&'a self, root: &Value, pointer: &str) -> Option<&'a Case> {
        let discriminator = self.typed_discriminator_cases.as_ref()?;
        table_fsm::ordered(&discriminator.cases, |case| {
            if case.predicates.is_empty() {
                lookup(root, &discriminator.discriminator_path, &self.path, pointer)
                    == case.type_value.as_ref()
            } else {
                case.predicates.iter().all(|predicate| {
                    let actual = lookup(root, &predicate.path, &self.path, pointer);
                    match predicate.state.as_deref() {
                        Some("missing") => actual.is_none(),
                        Some("present") => actual.is_some(),
                        _ => actual.is_some() && actual == predicate.value.as_ref(),
                    }
                })
            }
        })
    }
}

fn lookup<'a>(root: &'a Value, path: &str, rule_path: &str, pointer: &str) -> Option<&'a Value> {
    let concrete: Vec<&str> = pointer.trim_start_matches('/').split('/').collect();
    let rule_parts = rule_path
        .split('.')
        .skip(1)
        .flat_map(|s| {
            s.strip_suffix("[]")
                .map_or_else(|| vec![s], |s| vec![s, "[]"])
        })
        .collect::<Vec<_>>();
    let indices: Vec<&str> = rule_parts
        .iter()
        .zip(&concrete)
        .filter_map(|(part, actual)| (*part == "[]").then_some(*actual))
        .collect();
    let mut index = 0;
    let mut value = root;
    for part in path.split('.').skip(1) {
        if let Some(member) = part.strip_suffix("[]") {
            value = value
                .get(member)?
                .get(indices.get(index)?.parse::<usize>().ok()?)?;
            index += 1;
        } else {
            value = value.get(part)?;
        }
    }
    Some(value)
}

impl FieldProfile {
    pub(crate) fn accepts_top_level(&self, key: &str) -> bool {
        table_fsm::member(&self.allowed_top_level, key)
    }

    pub(super) fn moves_for<'a>(
        &'a self,
        group: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        table_fsm::matching(&self.field_moves, move |movement| movement.group == group).map(
            |movement| {
                (
                    movement.source_path.as_str(),
                    movement.destination_path.as_str(),
                )
            },
        )
    }

    /// Parses the shared profile document exactly once. Callers project every protocol and
    /// direction from the returned value instead of re-parsing the same manifest per protocol.
    pub(crate) fn parse_document(source: &str) -> Result<Value, ProfileError> {
        serde_yaml::from_str(source).map_err(|e| ProfileError(e.to_string()))
    }

    /// Projects one protocol/direction out of an already parsed profile document.
    pub(crate) fn from_document(
        manifest: &Value,
        inventory: BTreeSet<String>,
        protocol: &str,
        direction: FieldDirection,
    ) -> Result<Self, ProfileError> {
        let direction_key = serde_json::to_value(direction)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        let mut rules = Vec::new();
        for row in ["path_consumers", "extension_path_consumers"]
            .into_iter()
            .flat_map(|key| manifest[key].as_array().into_iter().flatten())
        {
            if row["protocol"].as_str() != Some(protocol) {
                continue;
            }
            if row.get("alias_of").is_some() {
                if row.get("consumers").is_some() {
                    return Err(ProfileError("inventory alias declares consumers".into()));
                }
                continue;
            }
            let consumer = row["consumers"][&direction_key].as_str().map(str::to_owned);
            let scalar_consumer = row["scalar_consumer"][&direction_key]
                .as_str()
                .map(str::to_owned);
            let path = row["path"]
                .as_str()
                .ok_or_else(|| ProfileError("missing path".into()))?;
            if !path.starts_with(&format!("{}.", direction.root())) {
                continue;
            }
            if consumer.is_none()
                && scalar_consumer.is_none()
                && !row["structure_only"].as_bool().unwrap_or(false)
            {
                continue;
            }
            rules.push(Rule {
                path: path.into(),
                consumer,
                scalar_consumer,
                structure_only: row["structure_only"].as_bool().unwrap_or(false),
                shape: row["params"]["shape"]
                    .as_str()
                    .ok_or_else(|| ProfileError(format!("missing shape: {path}")))?
                    .into(),
                typed_discriminator_cases: row
                    .get("typed_discriminator_cases")
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()
                    .map_err(|e| ProfileError(e.to_string()))?,
            });
        }
        let opaque_paths = manifest["field_walker"]["opaque_tool_payload_paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["protocol"].as_str() == Some(protocol))
            .filter_map(|row| row["path"].as_str().map(str::to_owned))
            .collect();
        let has_whitelists = manifest["field_walker"]
            .get("request_field_whitelists")
            .is_some_and(|value| !value.is_null());
        let whitelist_value = &manifest["field_walker"]["request_field_whitelists"][protocol];
        let allowed_top_level: BTreeSet<String> = if whitelist_value.is_null() {
            if has_whitelists
                && routecodex_v3_config::table_fsm::contains_key(
                    FIELD_WALKER_REQUIRED_WHITELIST_PROTOCOLS,
                    protocol,
                )
            {
                return Err(ProfileError(format!(
                    "missing request_field_whitelists entry for protocol {protocol}"
                )));
            }
            BTreeSet::new()
        } else {
            let items = whitelist_value.as_array().ok_or_else(|| {
                ProfileError(format!(
                    "malformed request_field_whitelists.{protocol}: expected array"
                ))
            })?;
            let mut set = BTreeSet::new();
            for item in items {
                let name = item.as_str().ok_or_else(|| {
                    ProfileError(format!(
                        "malformed request_field_whitelists.{protocol} element: expected string"
                    ))
                })?;
                set.insert(name.to_owned());
            }
            if routecodex_v3_config::table_fsm::contains_key(
                FIELD_WALKER_REQUIRED_WHITELIST_PROTOCOLS,
                protocol,
            ) && set.is_empty()
            {
                return Err(ProfileError(format!(
                    "empty request_field_whitelists.{protocol}"
                )));
            }
            set
        };
        let field_moves = manifest["field_walker"]["field_moves"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["protocol"].as_str() == Some(protocol))
            .map(|row| {
                serde_json::from_value(row.clone()).map_err(|error| ProfileError(error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            protocol: protocol.into(),
            direction,
            rules,
            inventory,
            allowed_top_level,
            field_moves,
            opaque_paths,
        })
    }

    /// Parses `source` and projects a single protocol/direction out of it.
    #[cfg(test)]
    pub(crate) fn from_yaml(
        source: &str,
        inventory: BTreeSet<String>,
        protocol: &str,
        direction: FieldDirection,
    ) -> Result<Self, ProfileError> {
        Self::from_document(
            &Self::parse_document(source)?,
            inventory,
            protocol,
            direction,
        )
    }

    pub(super) fn validate(&self, registry: &FieldOperatorRegistry) -> Result<(), ProfileError> {
        let mut ownership = BTreeMap::new();
        for rule in &self.rules {
            let shapes = rule
                .shape
                .strip_prefix("enum(")
                .and_then(|shape| shape.strip_suffix(')'))
                .unwrap_or(&rule.shape);
            if shapes.split(',').any(|shape| {
                !routecodex_v3_config::table_fsm::contains_key(
                    FIELD_WALKER_RULE_SHAPES,
                    shape.trim(),
                )
            }) {
                return Err(ProfileError(format!("invalid shape: {}", rule.shape)));
            }
            if !table_fsm::member(&self.inventory, &rule.path) {
                return Err(ProfileError(format!(
                    "unauthorized inventory path: {}",
                    rule.path
                )));
            }
            if ownership.insert(&rule.path, ()).is_some() {
                return Err(ProfileError(format!(
                    "duplicate consumer ownership: {}",
                    rule.path
                )));
            }
            if rule.structure_only && rule.consumer.is_some() {
                return Err(ProfileError(format!(
                    "structural row has consumer: {}",
                    rule.path
                )));
            }
            for operator in rule.consumer.iter().chain(rule.scalar_consumer.iter()) {
                if registry.get(operator).is_none() {
                    return Err(ProfileError(format!(
                        "missing operator registration: {operator}"
                    )));
                }
                if operator == "routecodex.v3.field.opaque_tool_payload@1"
                    && !table_fsm::member(&self.opaque_paths, &rule.path)
                {
                    return Err(ProfileError(format!(
                        "opaque operator outside classified path: {}",
                        rule.path
                    )));
                }
                if table_fsm::member(&self.opaque_paths, &rule.path)
                    && operator != "routecodex.v3.field.opaque_tool_payload@1"
                {
                    return Err(ProfileError(format!(
                        "opaque payload has non-opaque consumer: {}",
                        rule.path
                    )));
                }
            }
            if let Some(discriminator) = &rule.typed_discriminator_cases {
                if !table_fsm::member(&self.inventory, &discriminator.discriminator_path) {
                    return Err(ProfileError("unauthorized discriminator path".into()));
                }
                for case in &discriminator.cases {
                    if registry.get(&case.operator).is_none() {
                        return Err(ProfileError(format!(
                            "missing operator registration: {}",
                            case.operator
                        )));
                    }
                    if table_fsm::member(&self.opaque_paths, &rule.path)
                        && case.operator != "routecodex.v3.field.opaque_tool_payload@1"
                    {
                        return Err(ProfileError("opaque branch has non-opaque consumer".into()));
                    }
                    if case.operator == "routecodex.v3.field.opaque_tool_payload@1"
                        && !table_fsm::member(&self.opaque_paths, &rule.path)
                    {
                        return Err(ProfileError("opaque branch outside classified path".into()));
                    }
                    for predicate in &case.predicates {
                        if !table_fsm::member(&self.inventory, &predicate.path) {
                            return Err(ProfileError("unauthorized predicate path".into()));
                        }
                        // @table:decisions object=FieldWalkerPredicateStates module=operation-runner
                        const FIELD_WALKER_PREDICATE_STATES: &[(&str, bool)] =
                            &[("present", true), ("missing", true)];
                        if predicate.state.as_deref().is_some_and(|state| {
                            routecodex_v3_config::table_fsm::select(
                                FIELD_WALKER_PREDICATE_STATES,
                                |&(row, _)| row == state,
                            )
                            .is_none()
                        }) {
                            return Err(ProfileError("invalid predicate state".into()));
                        }
                    }
                }
            }
        }
        for parent in &self.rules {
            if parent.structure_only {
                continue;
            }
            if table_fsm::ordered(&self.rules, |child| {
                child.path.starts_with(&format!("{}.", parent.path))
                    || child.path.starts_with(&format!("{}[]", parent.path))
            })
            .is_some()
            {
                return Err(ProfileError(format!(
                    "container and descendant both consume: {}",
                    parent.path
                )));
            }
        }
        let mut move_sources = BTreeSet::new();
        for movement in &self.field_moves {
            if movement.group.is_empty()
                || movement.source_path.is_empty()
                || movement.destination_path.is_empty()
                || movement.collision_policy != "source_overwrites"
                || movement.operator != "routecodex.v3.field.declared_field_move@1"
                || registry.get(&movement.operator).is_none()
            {
                return Err(ProfileError(format!(
                    "invalid declared field move: {} -> {}",
                    movement.source_path, movement.destination_path
                )));
            }
            if !move_sources.insert((&movement.group, &movement.source_path)) {
                return Err(ProfileError(format!(
                    "duplicate declared field move: {}",
                    movement.source_path
                )));
            }
        }
        Ok(())
    }
}
