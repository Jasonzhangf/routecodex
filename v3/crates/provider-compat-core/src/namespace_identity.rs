//! Request-local namespace tool identity: the single source that keeps forward
//! provider-wire flattening and the response inverse from diverging.
//!
//! Every declaration channel (`tools`, `additional_tools`, and discovered
//! `tool_search_output` tools) is merged through
//! [`NamespaceToolIdentityRegistry::merge_tools`]. The original namespace
//! hierarchy, leaf name, function/custom kind, source, and emitted wire name are
//! stored together, so the inverse never reconstructs identity by splitting a
//! flattened provider name.

use crate::namespace_identity_chip::{
    classify_declaration_kind, classify_history_call_kind, classify_reference_kind,
    classify_wire_name_op, project_wire_name, DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
};
use crate::namespace_tools::provider_function_tool_name;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Fixed wire name of the standard Responses native tool-discovery declaration.
///
/// It is protocol data only. A request that actually declares this native tool
/// lets a same-request provider call regain the declared native kind; the
/// spelling alone never authorizes an undeclared or ordinary call.
pub const NATIVE_TOOL_SEARCH_WIRE_NAME: &str = "tool_search";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolKind {
    Function,
    Custom,
}

/// Attempt-local inverse for a tool actually emitted with a flat name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceToolAlias {
    pub namespace: String,
    pub name: String,
    /// Passthrough has no private tool-kind conversion. A compatibility profile
    /// may wrap a custom call as a function and uses its existing inverse.
    pub kind: Option<ToolKind>,
}

pub type NamespaceToolAliases = HashMap<String, NamespaceToolAlias>;

type IdentityKey = (Vec<String>, String, ToolKind);

/// A declared tool identity preserved from the originating request.
///
/// The namespace path is stored as its original components. It is never
/// reconstructed by splitting a flattened provider name, so a plain flat
/// declaration cannot silently become a namespace identity.
#[derive(Debug, Clone, PartialEq)]
pub struct NamespaceToolIdentity {
    /// Original nested namespace path. The first component is the outer
    /// declaration name and later components preserve their own spelling.
    /// Empty for a plain flat declaration.
    pub namespace_segments: Vec<String>,
    /// Ordered documentation for each namespace segment. Empty and missing
    /// entries contribute no text during standard description composition.
    pub namespace_descriptions: Vec<Option<String>>,
    pub leaf_name: String,
    pub kind: ToolKind,
    pub source: Value,
    /// The exact name emitted to the target provider wire.
    pub actual_wire_name: String,
}

impl NamespaceToolIdentity {
    pub fn client_namespace(&self) -> String {
        self.namespace_segments.join(".")
    }

    pub fn is_namespaced(&self) -> bool {
        !self.namespace_segments.is_empty()
    }

    pub fn client_path(&self) -> String {
        if self.namespace_segments.is_empty() {
            self.leaf_name.clone()
        } else {
            format!("{}.{}", self.client_namespace(), self.leaf_name)
        }
    }

    /// Rebuild the original ancestor wrappers around the retained leaf source
    /// without reparsing a flattened provider name.
    fn source_declaration(&self) -> Value {
        let mut tool = self.source.clone();
        for (index, namespace) in self.namespace_segments.iter().enumerate().rev() {
            let mut wrapper = serde_json::json!({
                "type": "namespace",
                "name": namespace,
                "tools": [tool],
            });
            if let Some(Some(description)) = self.namespace_descriptions.get(index) {
                wrapper["description"] = Value::String(description.clone());
            }
            tool = wrapper;
        }
        tool
    }
}

/// The single request-local source of namespace tool identity.
///
/// Every current declaration source (`tools`, `additional_tools`, and
/// discovered `tool_search_output` tools) is merged through [`Self::merge_tools`]
/// so forward flattening and the response inverse never diverge. Plain tools
/// reserve their original addresses. A renamed plain tool gets a name-only
/// inverse; only an explicit namespace declaration can restore a namespace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NamespaceToolIdentityRegistry {
    /// `(original namespace components, leaf, kind)` -> declared identity.
    /// A function and a custom declaration may share one client path; they stay
    /// distinct entries instead of overwriting each other.
    by_identity: BTreeMap<IdentityKey, NamespaceToolIdentity>,
    declaration_order: Vec<IdentityKey>,
    /// Actual wire name -> exact identity keys. Before binding, a collision
    /// remains non-restorable. Binding assigns unique names to the whole set.
    namespaced_wire_paths: BTreeMap<String, BTreeSet<IdentityKey>>,
    /// Every current plain tool name and namespace wire name. Alias
    /// allocation must reserve these names before assigning generated names.
    declared_wire_names: BTreeSet<String>,
    native_only_responses_tool_names: Option<BTreeSet<String>>,
    flat_function_aliases: BTreeSet<String>,
    /// Whether the current declaration grants the client executor for the
    /// standard native `tool_search` discovery tool. Declaration presence alone
    /// never grants it: the current official default is server-hosted, and an
    /// omitted `execution` field follows that same default. Only the explicit
    /// client declaration authorizes client-native restoration.
    client_executed_native_tool_search: bool,
    /// Typed function/custom kinds captured before a Responses request is
    /// projected into the target protocol. `None` records a conflicting call
    /// ID so a later association cannot guess across kinds.
    responses_history_call_kinds: BTreeMap<String, Option<ToolKind>>,
}

impl NamespaceToolIdentityRegistry {
    pub fn from_tools(tools: &[Value]) -> Result<Self, String> {
        let mut registry = Self::default();
        registry.merge_tools(tools)?;
        Ok(registry)
    }

    /// Merge one declaration source into the request-local registry.
    pub fn merge_tools(&mut self, tools: &[Value]) -> Result<(), String> {
        let mut source = Self::default();
        for tool in tools {
            source.collect_declaration(tool)?;
        }
        self.client_executed_native_tool_search |= source.client_executed_native_tool_search;
        for key in source.declaration_order {
            if !self.by_identity.contains_key(&key) {
                self.declaration_order.push(key.clone());
            }
            self.by_identity
                .insert(key.clone(), source.by_identity.remove(&key).unwrap());
        }
        self.reindex();
        Ok(())
    }

    fn reindex(&mut self) {
        self.namespaced_wire_paths.clear();
        self.declared_wire_names.clear();
        for (key, identity) in &self.by_identity {
            self.namespaced_wire_paths
                .entry(identity.actual_wire_name.clone())
                .or_default()
                .insert(key.clone());
            self.declared_wire_names
                .insert(identity.actual_wire_name.clone());
        }
    }

    pub fn from_request(request: &Value, protocol: &str) -> Result<Self, String> {
        let mut registry = Self::default();
        // A history record states the tools a past search already discovered;
        // the request's own declaration surface states what it declares now.
        // Records therefore merge first, so a current declaration always
        // refreshes them no matter which representation carries the history.
        // A collapsed continuation keeps the record in `messages` while the
        // refreshed declaration becomes the root `tools`, so positional order
        // alone cannot express this precedence.
        for item in request
            .get("input")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if item.get("type").and_then(Value::as_str) == Some("tool_search_output") {
                if let Some(tools) = item.get("tools").and_then(Value::as_array) {
                    registry.merge_tools(tools)?;
                }
            }
        }
        for message in request
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if message
                .pointer("/routecodex_chat_extension/responses_tool_output_type")
                .and_then(Value::as_str)
                == Some("tool_search_output")
            {
                let tools = match message.get("content") {
                    Some(Value::String(text)) => {
                        serde_json::from_str::<Value>(text).map_err(|error| error.to_string())?
                    }
                    Some(value) => value.clone(),
                    None => continue,
                };
                if let Some(tools) = tools.as_array() {
                    registry.merge_tools(tools)?;
                }
            }
        }
        if let Some(tools) = request.get("tools").and_then(Value::as_array) {
            registry.merge_tools(tools)?;
        }
        for item in request
            .get("input")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if item.get("type").and_then(Value::as_str) == Some("additional_tools") {
                if let Some(tools) = item.get("tools").and_then(Value::as_array) {
                    registry.merge_tools(tools)?;
                }
            }
        }
        registry.capture_responses_history_call_kinds(request);
        registry.bind_wire_names(protocol);
        if protocol == "anthropic" {
            registry.bind_flat_function_aliases(request, 128, |name| {
                name.contains('.').then(|| anthropic_wire_name(name))
            });
        }
        Ok(registry)
    }

    fn capture_responses_history_call_kinds(&mut self, request: &Value) {
        for item in request
            .get("input")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            self.capture_responses_history_call_kind(item);
        }
        for call in request
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|message| {
                message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
        {
            self.capture_responses_history_call_kind(call);
        }
    }

    fn capture_responses_history_call_kind(&mut self, value: &Value) {
        let Some(call_id) = value
            .get("call_id")
            .or_else(|| value.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let extension_is_custom = value
            .pointer("/routecodex_chat_extension/responses_tool_call_type")
            .and_then(Value::as_str)
            == Some("custom_tool_call");
        let Some(kind) = classify_history_call_kind(
            &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
            value.get("type").and_then(Value::as_str),
            extension_is_custom,
        ) else {
            return;
        };
        let previous = self.responses_history_call_kinds.get(call_id).copied();
        if previous.is_none() {
            self.responses_history_call_kinds
                .insert(call_id.to_owned(), Some(kind));
        } else if previous != Some(Some(kind)) {
            self.responses_history_call_kinds
                .insert(call_id.to_owned(), None);
        }
    }

    /// Project declarations using the already assigned names. Namespace
    /// recursion and identity collection have only one owner.
    pub fn project_tools(&self, protocol: &str, tools: &[Value]) -> Result<Vec<Value>, String> {
        let mut result: Vec<_> = tools
            .iter()
            .filter(|tool| {
                !tool
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|tool_type| {
                        routecodex_v3_fsm::contains_key(NAMESPACE_DECLARATION_TOOL_TYPES, tool_type)
                    })
            })
            .cloned()
            .collect();
        for identity in self.identities() {
            result.push(project_tool(protocol, identity)?);
        }
        Ok(result)
    }

    pub fn project_references(&self, body: &mut Value) {
        self.project_references_with_native_tools(body, None);
    }

    fn project_references_with_native_tools(
        &self,
        body: &mut Value,
        native: Option<&BTreeSet<String>>,
    ) {
        let rewrite = |value: &mut Value| {
            let registry = self;
            if native.is_some()
                && !value["type"].as_str().is_some_and(|tool_type| {
                    routecodex_v3_fsm::contains_key(NAMESPACE_REFERENCE_TOOL_TYPES, tool_type)
                })
            {
                return;
            }
            let extension_is_custom = native.is_none()
                && value
                    .pointer("/routecodex_chat_extension/responses_tool_call_type")
                    .and_then(Value::as_str)
                    == Some("custom_tool_call");
            let kind = classify_reference_kind(
                &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
                value.get("type").and_then(Value::as_str),
                extension_is_custom,
            );
            let Some(name) = value
                .get("name")
                .or_else(|| value.pointer("/function/name"))
                .and_then(Value::as_str)
            else {
                return;
            };
            let namespace = value.get("namespace").and_then(Value::as_str);
            let wire = registry
                .wire_name_for_client(namespace, name, kind)
                .or_else(|| {
                    if native.is_some() {
                        return None;
                    }
                    // Chat's registered custom wrapper is a function call on the
                    // wire. Only a unique declaration supplies the source kind.
                    let mut matches = registry.identities().filter(|identity| match namespace {
                        Some(namespace) => {
                            identity.client_namespace() == namespace && identity.leaf_name == name
                        }
                        None => identity.client_path() == name,
                    });
                    let identity = matches.next()?;
                    (matches.next().is_none()
                        && !registry
                            .flat_function_aliases
                            .contains(&identity.actual_wire_name))
                    .then_some(identity.actual_wire_name.as_str())
                })
                .map(str::to_owned);
            let Some(wire) = wire else { return };
            if native.is_some_and(|names| names.contains(&wire)) {
                if let Some(identity) = registry.identity_for_wire_name(&wire) {
                    set_wire_name(value, &identity.leaf_name);
                    value["namespace"] = Value::String(identity.client_namespace());
                    return;
                }
            }
            set_wire_name(value, &wire);
            if let Some(object) = value.as_object_mut() {
                object.remove("namespace");
            }
        };
        if let Some(choice) = body.get_mut("tool_choice") {
            if choice["type"] == "allowed_tools"
                && (native.is_some() || !self.flat_function_aliases.is_empty())
            {
                if let Some(tools) = choice.get_mut("tools").and_then(Value::as_array_mut) {
                    tools.iter_mut().for_each(rewrite);
                }
            } else {
                rewrite(choice);
            }
        }
        for item in body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if item
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|tool_type| {
                    routecodex_v3_fsm::contains_key(NAMESPACE_TOOL_CALL_TYPES, tool_type)
                })
            {
                rewrite(item);
            }
        }
        for message in body
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            for call in message
                .get_mut("tool_calls")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                rewrite(call);
            }
        }
        for name in body
            .pointer_mut("/toolConfig/functionCallingConfig/allowedFunctionNames")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(identity) = name
                .as_str()
                .and_then(|name| self.identity_for_client_path(name))
            {
                *name = Value::String(identity.actual_wire_name.clone());
            }
        }
    }

    /// Apply standard declaration and reference projection before private compat.
    pub fn project_request(&self, body: &mut Value, protocol: &str) -> Result<(), String> {
        if let Some(tools) = body.get("tools").and_then(Value::as_array) {
            body["tools"] = Value::Array(self.project_tools(protocol, tools)?);
        }
        self.project_references(body);
        self.project_discovered_tool_declarations(body, protocol)
    }

    pub fn project_responses_passthrough_request(
        &mut self,
        body: &mut Value,
    ) -> Result<(), String> {
        let protocol = "openai-responses";
        if let Some(tools) = body.get("tools").and_then(Value::as_array) {
            body["tools"] = Value::Array(self.project_tools(protocol, tools)?);
        }
        let mut native_only = self.preserve_native_additional_tool_declarations(body)?;
        self.project_references_with_native_tools(body, Some(&native_only));
        self.project_discovered_tool_declarations_recording_aliases(body, protocol, |alias| {
            native_only.remove(alias);
        })?;
        self.native_only_responses_tool_names = Some(native_only);
        Ok(())
    }

    /// Keep additional tools in their original carrier. A declaration whose
    /// implicit flattened name collides uses the assigned alias in that carrier.
    fn preserve_native_additional_tool_declarations(
        &self,
        body: &mut Value,
    ) -> Result<BTreeSet<String>, String> {
        let mut native_names = BTreeSet::new();
        let mut additional_names = BTreeSet::new();
        for item in body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if item.get("type").and_then(Value::as_str) != Some("additional_tools") {
                continue;
            }
            let Some(tools) = item.get_mut("tools").and_then(Value::as_array_mut) else {
                continue;
            };
            let mut flat = Vec::new();
            self.project_additional_tool_declarations(
                tools,
                &mut Vec::new(),
                &mut flat,
                &mut native_names,
                &mut additional_names,
            )?;
            tools.extend(flat);
        }
        if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
            tools.retain(|tool| {
                !tool
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|tool_type| {
                        routecodex_v3_fsm::contains_key(NAMESPACE_EXECUTABLE_TOOL_TYPES, tool_type)
                    })
                    || !tool
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| additional_names.contains(name))
            });
        }
        Ok(native_names)
    }

    fn project_additional_tool_declarations(
        &self,
        tools: &mut Vec<Value>,
        namespace: &mut Vec<(String, Option<String>)>,
        flat: &mut Vec<Value>,
        native_names: &mut BTreeSet<String>,
        additional_names: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        for mut tool in std::mem::take(tools) {
            let type_value = tool.get("type").and_then(Value::as_str);
            if type_value == Some("namespace") {
                if let Some(name) = tool.get("name").and_then(Value::as_str) {
                    let name = name.trim().to_owned();
                    let description = tool
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    if let Some(children) = tool.get_mut("tools").and_then(Value::as_array_mut) {
                        let had_tools = !children.is_empty();
                        namespace.push((name, description));
                        self.project_additional_tool_declarations(
                            children,
                            namespace,
                            flat,
                            native_names,
                            additional_names,
                        )?;
                        namespace.pop();
                        if had_tools && children.is_empty() {
                            continue;
                        }
                    }
                }
                tools.push(tool);
                continue;
            }
            let kind =
                classify_declaration_kind(&DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY, type_value);
            if let Some((kind, leaf)) = kind.zip(provider_function_tool_name(&tool)) {
                let leaf = if namespace.is_empty() {
                    leaf
                } else {
                    leaf.trim()
                };
                let path: Vec<_> = namespace.iter().map(|(name, _)| name.clone()).collect();
                if let Some(identity) = self.by_identity.get(&(path, leaf.into(), kind)) {
                    additional_names.insert(identity.actual_wire_name.clone());
                    let implicit_name = if namespace.is_empty() {
                        leaf.to_owned()
                    } else {
                        namespace_wire_name(&identity.namespace_segments, leaf)
                    };
                    if identity.actual_wire_name != implicit_name {
                        let mut declaration = identity.clone();
                        declaration.source = tool;
                        declaration.namespace_descriptions = namespace
                            .iter()
                            .map(|(_, description)| description.clone())
                            .collect();
                        let mut projected = canonical_source(&declaration.source);
                        let flat_tool = project_tool("openai-responses", &declaration)?;
                        if let (Some(projected), Some(flat_tool)) =
                            (projected.as_object_mut(), flat_tool.as_object())
                        {
                            projected.extend(flat_tool.clone());
                        }
                        flat.push(projected);
                        continue;
                    }
                    if identity.is_namespaced() {
                        native_names.insert(identity.actual_wire_name.clone());
                    }
                }
            }
            tools.push(tool);
        }
        Ok(())
    }

    /// Project each retained discovery surface with the complete request's
    /// binding. A discovered declaration and its promoted top-level declaration
    /// must use the same wire name, kind and schema.
    pub fn project_discovered_tool_declarations(
        &self,
        body: &mut Value,
        protocol: &str,
    ) -> Result<(), String> {
        self.project_discovered_tool_declarations_recording_aliases(body, protocol, |_| {})
    }

    fn project_discovered_tool_declarations_recording_aliases(
        &self,
        body: &mut Value,
        protocol: &str,
        mut record_alias: impl FnMut(&str),
    ) -> Result<(), String> {
        for item in body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if item.get("type").and_then(Value::as_str) != Some("tool_search_output") {
                continue;
            }
            let Some(tools) = item.get("tools").and_then(Value::as_array) else {
                continue;
            };
            let mut surface = Self::from_tools(tools)?;
            for (key, identity) in &mut surface.by_identity {
                if let Some(bound) = self.by_identity.get(key) {
                    *identity = bound.clone();
                }
            }
            item["tools"] = Value::Array(surface.project_tools(protocol, tools)?);
            for identity in surface.identities() {
                record_alias(&identity.actual_wire_name);
            }
        }
        Ok(())
    }

    pub fn identities(&self) -> impl Iterator<Item = &NamespaceToolIdentity> {
        self.declaration_order
            .iter()
            .filter_map(|key| self.by_identity.get(key))
    }

    pub fn source_tools(&self, tools: &[Value]) -> Vec<Value> {
        let mut result: Vec<_> = tools
            .iter()
            .filter(|tool| {
                !tool
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|tool_type| {
                        routecodex_v3_fsm::contains_key(NAMESPACE_DECLARATION_TOOL_TYPES, tool_type)
                    })
            })
            .cloned()
            .collect();
        for identity in self.identities() {
            result.push(identity.source_declaration());
        }
        result
    }

    pub fn identity_for_client_path(&self, client_path: &str) -> Option<&NamespaceToolIdentity> {
        let mut found = self
            .identities()
            .filter(|identity| identity.client_path() == client_path);
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }

    /// Bind the whole declaration set before any target name is emitted.
    /// Plain names reserve their addresses. Colliding namespace identities get
    /// unique names; every projection uses this same deterministic binding.
    pub fn bind_wire_names(&mut self, protocol: &str) {
        // Target name domain: OpenAI Chat hashes to 64 characters; Anthropic
        // rejects dotted names and allows at most 128 characters.
        let candidate = |identity: &NamespaceToolIdentity| {
            let qualified = if identity.is_namespaced() {
                namespace_wire_name(&identity.namespace_segments, &identity.leaf_name)
            } else {
                identity.leaf_name.clone()
            };
            let (op, limit) = classify_wire_name_op(
                &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
                protocol,
                identity.kind,
            );
            project_wire_name(op, limit, &qualified)
        };
        let mut used: BTreeSet<String> = self.identities().map(candidate).collect();
        let mut assigned = BTreeSet::new();
        // Give unmodified plain declarations priority over generated names.
        let mut keys: Vec<_> = self.by_identity.keys().cloned().collect();
        keys.sort_by_key(|key| (!key.0.is_empty(), key.clone()));
        for key in keys {
            let identity = self.by_identity.get_mut(&key).unwrap();
            let base = candidate(identity);
            let name = if assigned.insert(base.clone()) {
                base
            } else {
                let (op, limit) = classify_wire_name_op(
                    &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
                    protocol,
                    identity.kind,
                );
                let head = project_wire_name(op, limit, &base);
                let mut index = 1;
                loop {
                    let suffix = format!("_{index}");
                    let prefix: String = head
                        .chars()
                        .take(limit.saturating_sub(suffix.len()))
                        .collect();
                    let name = format!("{prefix}{suffix}");
                    if used.insert(name.clone()) {
                        assigned.insert(name.clone());
                        break name;
                    }
                    index += 1;
                }
            };
            identity.actual_wire_name = name;
        }
        self.namespaced_wire_paths.clear();
        self.declared_wire_names.clear();
        for (key, identity) in &self.by_identity {
            self.namespaced_wire_paths
                .entry(identity.actual_wire_name.clone())
                .or_default()
                .insert(key.clone());
            self.declared_wire_names
                .insert(identity.actual_wire_name.clone());
        }
    }

    /// Apply the restricted flat function-name alphabet at the Responses
    /// provider boundary. Reserve the existing addresses first, including
    /// implicit addresses used by native additional_tools namespaces.
    pub fn bind_responses_flat_function_names(&mut self, request: &Value) {
        self.bind_flat_function_names_with_limit(request, usize::MAX);
    }

    /// Apply the restricted flat function-name alphabet (`^[a-zA-Z0-9_-]+$`,
    /// at most 64 characters) at the OpenAI Chat provider boundary.
    pub fn bind_openai_chat_flat_function_names(&mut self, request: &Value) {
        self.bind_flat_function_names_with_limit(request, 64);
    }

    fn bind_flat_function_names_with_limit(&mut self, request: &Value, max_len: usize) {
        let allowed =
            |character: char| character.is_ascii_alphanumeric() || matches!(character, '_' | '-');
        self.bind_flat_function_aliases(request, max_len, |name| {
            (!name.chars().all(allowed)).then(|| {
                name.chars()
                    .map(|character| if allowed(character) { character } else { '_' })
                    .collect()
            })
        });
    }

    fn bind_flat_function_aliases(
        &mut self,
        request: &Value,
        limit: usize,
        projected_name: impl Fn(&str) -> Option<String>,
    ) {
        let mut used = self.declared_wire_names.clone();
        // The target codec can emit named declarations outside the registry,
        // including flat Anthropic tools with an omitted type.
        used.extend(
            request["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(provider_function_tool_name)
                .map(str::to_owned),
        );
        // Reserve existing flat references even when the current declaration
        // set no longer contains that tool.
        let history = request["input"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| {
                item["type"].as_str().is_some_and(|tool_type| {
                    routecodex_v3_fsm::contains_key(NAMESPACE_TOOL_CALL_TYPES, tool_type)
                })
            });
        let chat_history = request["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|message| message["tool_calls"].as_array().into_iter().flatten());
        let choice = &request["tool_choice"];
        let choice_references = if choice["type"] == "allowed_tools" {
            choice["tools"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
        } else {
            std::slice::from_ref(choice)
        };
        used.extend(
            history
                .chain(chat_history)
                .chain(choice_references)
                .filter(|item| item["namespace"].is_null())
                .filter_map(|item| {
                    item["name"]
                        .as_str()
                        .or_else(|| item["function"]["name"].as_str())
                })
                .map(str::to_owned),
        );
        for identity in self
            .by_identity
            .values_mut()
            .filter(|identity| !identity.is_namespaced() && identity.kind == ToolKind::Function)
        {
            let Some(base) = projected_name(&identity.actual_wire_name) else {
                continue;
            };
            let base = truncate_wire_name(&base, limit);
            let name = if used.insert(base.clone()) {
                base
            } else {
                (1..)
                    .map(|index| {
                        let suffix = format!("_{index}");
                        let prefix = truncate_wire_name(&base, limit.saturating_sub(suffix.len()));
                        format!("{prefix}{suffix}")
                    })
                    .find(|name| used.insert(name.clone()))
                    .expect("an unused name follows the finite declaration set")
            };
            self.flat_function_aliases.insert(name.clone());
            identity.actual_wire_name = name;
        }
        self.reindex();
    }

    /// Rewrite only aliased flat function names in-place without reshaping
    /// non-aliased tool declarations.
    pub fn project_flat_function_aliases(&self, body: &mut Value) {
        if self.flat_function_aliases.is_empty() {
            return;
        }
        let forward: HashMap<&str, &str> = self
            .identities()
            .filter(|identity| {
                !identity.is_namespaced()
                    && identity.kind == ToolKind::Function
                    && self
                        .flat_function_aliases
                        .contains(&identity.actual_wire_name)
            })
            .map(|identity| {
                (
                    identity.leaf_name.as_str(),
                    identity.actual_wire_name.as_str(),
                )
            })
            .collect();
        if forward.is_empty() {
            return;
        }
        let rewrite = |value: Option<&mut Value>| {
            if let Some(value) = value {
                if let Some(wire) = value.as_str().and_then(|name| forward.get(name)) {
                    *value = Value::String((*wire).to_owned());
                }
            }
        };
        for tool in body
            .get_mut("tools")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            rewrite(tool.pointer_mut("/function/name"));
            rewrite(tool.get_mut("name"));
        }
        for message in body
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            for call in message
                .get_mut("tool_calls")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                rewrite(call.pointer_mut("/function/name"));
            }
        }
        for item in body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if item
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|tool_type| {
                    routecodex_v3_fsm::contains_key(NAMESPACE_TOOL_CALL_TYPES, tool_type)
                })
            {
                rewrite(item.get_mut("name"));
            }
        }
        if let Some(choice) = body.get_mut("tool_choice") {
            if choice["type"] == "allowed_tools" {
                for tool in choice
                    .get_mut("tools")
                    .and_then(Value::as_array_mut)
                    .into_iter()
                    .flatten()
                {
                    rewrite(tool.pointer_mut("/function/name"));
                    rewrite(tool.get_mut("name"));
                }
            } else {
                rewrite(choice.pointer_mut("/function/name"));
                rewrite(choice.get_mut("name"));
            }
        }
    }

    pub fn wire_name_for_client(
        &self,
        namespace: Option<&str>,
        name: &str,
        kind: ToolKind,
    ) -> Option<&str> {
        if namespace.is_none() && !self.flat_function_aliases.is_empty() {
            let key = (Vec::new(), name.to_owned(), kind);
            if let Some(flat) = self.by_identity.get(&key).filter(|identity| {
                self.flat_function_aliases
                    .contains(&identity.actual_wire_name)
            }) {
                return Some(flat.actual_wire_name.as_str());
            }
        }
        let mut found = self.identities().filter(|identity| {
            identity.kind == kind
                && match namespace {
                    Some(namespace) => {
                        identity.client_namespace() == namespace && identity.leaf_name == name
                    }
                    None => identity.client_path() == name,
                }
        });
        let first = found.next()?;
        found
            .next()
            .is_none()
            .then_some(first.actual_wire_name.as_str())
    }

    /// Project only Responses-origin history calls whose current request
    /// declares one unique same-kind namespace leaf. This is deliberately
    /// separate from exact client-reference projection: forced choice and
    /// native Chat history keep their exact-only behavior.
    pub fn project_responses_history_references(&self, body: &mut Value) {
        for item in body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let item_type = item.get("type").and_then(Value::as_str);
            let Some(kind) = classify_history_call_kind(
                &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
                item_type,
                false,
            ) else {
                continue;
            };
            project_responses_history_reference(self, item, kind);
        }
        for message in body
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            for call in message
                .get_mut("tool_calls")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                let call_kind = call
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|call_id| self.responses_history_call_kinds.get(call_id))
                    .copied();
                let kind = match call_kind {
                    Some(Some(kind)) => kind,
                    Some(None) => continue,
                    None => classify_reference_kind(
                        &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
                        call.get("type").and_then(Value::as_str),
                        call.pointer("/routecodex_chat_extension/responses_tool_call_type")
                            .and_then(Value::as_str)
                            == Some("custom_tool_call"),
                    ),
                };
                project_responses_history_reference(self, call, kind);
            }
        }
    }

    /// Responses history may use a bare leaf name only when the current
    /// declarations contain one unique same-kind namespace identity with that
    /// leaf and no same-kind plain declaration owns the name.
    pub fn wire_name_for_responses_history(
        &self,
        namespace: Option<&str>,
        name: &str,
        kind: ToolKind,
    ) -> Option<&str> {
        if namespace.is_some() {
            return self.wire_name_for_client(namespace, name, kind);
        }
        // An exact declared wire name is already the final identity. It may
        // only have reached this pass after an explicit namespace reference
        // was projected, so it must not be reinterpreted as another
        // declaration's unique leaf.
        if self.declared_wire_names.contains(name) {
            return None;
        }
        if self.identities().any(|identity| {
            identity.kind == kind && !identity.is_namespaced() && identity.leaf_name == name
        }) {
            return None;
        }
        let mut found = self.identities().filter(|identity| {
            identity.kind == kind && identity.is_namespaced() && identity.leaf_name == name
        });
        let first = found.next()?;
        found
            .next()
            .is_none()
            .then_some(first.actual_wire_name.as_str())
    }

    /// Resolve the unique namespace identity emitted for a provider wire name.
    /// Returns `None` for a plain flat name, an undeclared name, or a genuine
    /// collision where two distinct namespace identities share one wire name.
    pub fn identity_for_wire_name(&self, actual_wire_name: &str) -> Option<&NamespaceToolIdentity> {
        let identities = self.namespaced_wire_paths.get(actual_wire_name)?;
        if identities.len() != 1 {
            return None;
        }
        identities
            .iter()
            .next()
            .and_then(|key| self.by_identity.get(key))
            .filter(|identity| {
                identity.is_namespaced() || identity.actual_wire_name != identity.leaf_name
            })
    }

    pub fn is_ambiguous_wire_name(&self, actual_wire_name: &str) -> bool {
        self.namespaced_wire_paths
            .get(actual_wire_name)
            .is_some_and(|paths| paths.len() > 1)
    }

    pub fn declared_wire_names(&self) -> &BTreeSet<String> {
        &self.declared_wire_names
    }

    /// The single owner of "a declared native discovery tool regains its kind".
    ///
    /// True only when the current request actually declares the standard
    /// native `tool_search` tool and no ordinary function/custom declaration
    /// claims the same provider name. Ordinary and custom precedence therefore
    /// keeps its own kind, and a call that is not declared never gains the
    /// native kind from its name alone.
    ///
    /// The declaration must also grant client execution. An explicit
    /// `execution = "server"` declaration, and a declaration that omits the
    /// field, stay with their own ordinary projection: they never gain
    /// client-native authority from being named `tool_search`.
    pub fn declares_native_tool_search(&self) -> bool {
        self.client_executed_native_tool_search
            && !self.identities().any(|identity| {
                matches!(identity.kind, ToolKind::Function | ToolKind::Custom)
                    && identity.actual_wire_name == NATIVE_TOOL_SEARCH_WIRE_NAME
            })
    }

    /// The request-local inverse map consumed by every response projection
    /// owner: provider wire name -> `(client namespace, leaf name)`. Ambiguous
    /// wire names and plain flat declarations are omitted, so an undeclared or
    /// colliding call is forwarded verbatim instead of being guessed.
    pub fn restore_identities(&self) -> HashMap<String, (String, String)> {
        self.emitted_alias_identities()
            .map(|(wire, identity)| {
                (
                    wire.clone(),
                    (identity.client_namespace(), identity.leaf_name.clone()),
                )
            })
            .collect()
    }

    pub fn flat_function_restore_aliases(&self) -> NamespaceToolAliases {
        self.emitted_alias_identities()
            .filter(|(wire, _)| self.flat_function_aliases.contains(*wire))
            .map(|(wire, identity)| {
                (
                    wire.clone(),
                    NamespaceToolAlias {
                        namespace: String::new(),
                        name: identity.leaf_name.clone(),
                        kind: Some(identity.kind),
                    },
                )
            })
            .collect()
    }

    pub fn restore_aliases(&self) -> NamespaceToolAliases {
        self.emitted_alias_identities()
            .map(|(wire, identity)| {
                (
                    wire.clone(),
                    NamespaceToolAlias {
                        namespace: identity.client_namespace(),
                        name: identity.leaf_name.clone(),
                        kind: (self.native_only_responses_tool_names.is_some()
                            || self.flat_function_aliases.contains(wire))
                        .then_some(identity.kind),
                    },
                )
            })
            .collect()
    }

    fn emitted_alias_identities(&self) -> impl Iterator<Item = (&String, &NamespaceToolIdentity)> {
        self.namespaced_wire_paths.keys().filter_map(|wire| {
            if self
                .native_only_responses_tool_names
                .as_ref()
                .is_some_and(|names| names.contains(wire))
            {
                return None;
            }
            self.identity_for_wire_name(wire)
                .map(|identity| (wire, identity))
        })
    }

    fn collect_declaration(&mut self, tool: &Value) -> Result<(), String> {
        let Some(object) = tool.as_object() else {
            return Ok(());
        };
        match object.get("type").and_then(Value::as_str) {
            Some("namespace") => {
                let Some(name) = object
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                else {
                    return Ok(());
                };
                let Some(children) = object.get("tools").and_then(Value::as_array) else {
                    return Ok(());
                };
                let mut namespace_segments = Vec::new();
                let mut namespace_descriptions = Vec::new();
                self.collect_namespace(
                    name,
                    object
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    &mut namespace_segments,
                    &mut namespace_descriptions,
                    children,
                    &format!("provider namespace tool {name}"),
                )?;
            }
            Some("tool_search") => {
                // The standard native discovery declaration is protocol data.
                // The response inverse restores client-native execution only
                // when the current declaration grants that executor.
                self.client_executed_native_tool_search |=
                    object.get("execution").and_then(Value::as_str) == Some("client");
            }
            Some(kind @ ("function" | "custom")) => {
                let Some(name) = provider_function_tool_name(tool) else {
                    return Ok(());
                };
                let kind =
                    classify_declaration_kind(&DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY, Some(kind))
                        .unwrap_or(ToolKind::Function);
                let provider_name = name.to_string();
                // A plain flat declaration keeps its raw identity; no dotted
                // string is split back into a namespace.
                self.insert_identity(NamespaceToolIdentity {
                    namespace_segments: Vec::new(),
                    namespace_descriptions: Vec::new(),
                    leaf_name: name.to_string(),
                    kind,
                    source: tool.clone(),
                    actual_wire_name: provider_name,
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    fn collect_namespace(
        &mut self,
        namespace_name: &str,
        namespace_description: Option<String>,
        namespace_segments: &mut Vec<String>,
        namespace_descriptions: &mut Vec<Option<String>>,
        children: &[Value],
        path: &str,
    ) -> Result<(), String> {
        namespace_segments.push(namespace_name.to_string());
        namespace_descriptions.push(namespace_description);
        for (index, child) in children.iter().enumerate() {
            let Some(object) = child.as_object() else {
                continue;
            };
            let child_path = format!("{path}.tools[{index}]");
            match object.get("type").and_then(Value::as_str) {
                Some("namespace") => {
                    let Some(name) = object
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                    else {
                        continue;
                    };
                    let Some(nested) = object.get("tools").and_then(Value::as_array) else {
                        continue;
                    };
                    self.collect_namespace(
                        name,
                        object
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        namespace_segments,
                        namespace_descriptions,
                        nested,
                        &child_path,
                    )?;
                }
                Some(kind @ ("function" | "custom")) => {
                    let Some(leaf_name) = object
                        .get("name")
                        .or_else(|| {
                            object
                                .get("function")
                                .and_then(Value::as_object)
                                .and_then(|function| function.get("name"))
                        })
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                    else {
                        continue;
                    };
                    let kind = classify_declaration_kind(
                        &DEFAULT_NAMESPACE_IDENTITY_COLD_POLICY,
                        Some(kind),
                    )
                    .unwrap_or(ToolKind::Function);
                    let actual_wire_name = namespace_wire_name(namespace_segments, leaf_name);
                    self.insert_identity(NamespaceToolIdentity {
                        namespace_segments: namespace_segments.clone(),
                        namespace_descriptions: namespace_descriptions.clone(),
                        leaf_name: leaf_name.to_string(),
                        kind,
                        source: child.clone(),
                        actual_wire_name,
                    })?;
                }
                _ => {}
            }
        }
        namespace_descriptions.pop();
        namespace_segments.pop();
        Ok(())
    }

    fn insert_identity(&mut self, identity: NamespaceToolIdentity) -> Result<(), String> {
        let client_path = identity.client_path();
        let key = (
            identity.namespace_segments.clone(),
            identity.leaf_name.clone(),
            identity.kind,
        );
        if let Some(existing) = self.by_identity.get(&key) {
            if canonical_source(&existing.source) != canonical_source(&identity.source) {
                return Err(format!(
                    "ConflictingOutboundFields client tool `{client_path}` wire `{}` has conflicting schemas within the same declaration source",
                    identity.actual_wire_name
                ));
            }
            // The same identity may refresh its schema in a later source.
            self.declared_wire_names
                .insert(identity.actual_wire_name.clone());
            self.by_identity.insert(key, identity);
            return Ok(());
        }
        self.declared_wire_names
            .insert(identity.actual_wire_name.clone());
        self.namespaced_wire_paths
            .entry(identity.actual_wire_name.clone())
            .or_default()
            .insert(key.clone());
        self.declaration_order.push(key.clone());
        self.by_identity.insert(key, identity);
        Ok(())
    }
}

fn project_responses_history_reference(
    registry: &NamespaceToolIdentityRegistry,
    value: &mut Value,
    kind: ToolKind,
) {
    let namespace = value
        .get("namespace")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let name = value
        .get("name")
        .or_else(|| value.pointer("/function/name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(name) = name else {
        return;
    };
    let Some(wire) = registry.wire_name_for_responses_history(namespace.as_deref(), &name, kind)
    else {
        return;
    };
    set_wire_name(value, wire);
    if let Some(object) = value.as_object_mut() {
        object.remove("namespace");
    }
}

fn project_tool(protocol: &str, identity: &NamespaceToolIdentity) -> Result<Value, String> {
    let mut tool = if identity.is_namespaced() {
        crate::namespace_tools::flatten_namespace_tool_for_provider(
            protocol,
            &identity.source_declaration(),
        )?
        .unwrap()
        .remove(0)
    } else {
        identity.source.clone()
    };
    set_wire_name(&mut tool, &identity.actual_wire_name);
    Ok(tool)
}

fn canonical_source(tool: &Value) -> Value {
    let mut source = tool.clone();
    if tool.get("type").and_then(Value::as_str) == Some("function") {
        if let Some(function) = tool.get("function").and_then(Value::as_object) {
            let object = source.as_object_mut().unwrap();
            object.remove("function");
            object.extend(function.clone());
        }
    }
    source
}

fn set_wire_name(tool: &mut Value, name: &str) {
    if let Some(object) = tool.as_object_mut() {
        if object.contains_key("name") {
            object.insert("name".into(), Value::String(name.into()));
        }
        if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            function.insert("name".into(), Value::String(name.into()));
        }
    }
}

fn namespace_wire_name(namespace_segments: &[String], leaf_name: &str) -> String {
    let qualified_namespace = namespace_segments.join("__");
    format!("{qualified_namespace}__{leaf_name}")
}

/// Anthropic tool names reject dots; the protected underscore form keeps the
/// original client path visually readable and stays inside the provider
/// name domain whenever the source name is otherwise legal.
fn anthropic_wire_name(name: &str) -> String {
    name.replace('.', "__")
}

fn truncate_wire_name(name: &str, limit: usize) -> String {
    name.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_preserves_original_namespace_hierarchy_and_leaf_without_reparsing() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"namespace",
            "name":"mcp__mcpx",
            "tools":[{
                "type":"namespace",
                "name":"workspace",
                "tools":[{"type":"function","name":"read","parameters":{"type":"object"}}]
            }]
        })])
        .unwrap();

        let identity = registry
            .identity_for_wire_name("mcp__mcpx__workspace__read")
            .expect("nested wire name must resolve to one identity");
        assert_eq!(
            identity.namespace_segments,
            vec!["mcp__mcpx".to_string(), "workspace".to_string()]
        );
        assert_eq!(identity.leaf_name, "read");
        assert_eq!(identity.kind, ToolKind::Function);
        assert_eq!(identity.actual_wire_name, "mcp__mcpx__workspace__read");
        assert_eq!(identity.client_path(), "mcp__mcpx.workspace.read");
    }

    #[test]
    fn registry_keeps_leading_underscore_leaf_verbatim() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"namespace",
            "name":"mcp__codex_apps__gmail",
            "tools":[{
                "type":"function",
                "name":"_archive_emails",
                "parameters":{"type":"object"}
            }]
        })])
        .unwrap();

        let identity = registry
            .identity_for_wire_name("mcp__codex_apps__gmail___archive_emails")
            .expect("triple-underscore wire name must resolve from the original identity");
        assert_eq!(identity.namespace_segments, vec!["mcp__codex_apps__gmail"]);
        assert_eq!(identity.leaf_name, "_archive_emails");
        assert_eq!(
            identity.actual_wire_name,
            "mcp__codex_apps__gmail___archive_emails"
        );
    }

    #[test]
    fn registry_marks_distinct_wire_name_collisions_ambiguous_instead_of_last_write_winning() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[
            json!({"type":"namespace","name":"mcp__a","tools":[
                {"type":"function","name":"b__c","parameters":{"type":"object"}}
            ]}),
            json!({"type":"namespace","name":"mcp__a__b","tools":[
                {"type":"function","name":"c","parameters":{"type":"object"}}
            ]}),
        ])
        .unwrap();

        assert!(registry.is_ambiguous_wire_name("mcp__a__b__c"));
        assert!(registry.identity_for_wire_name("mcp__a__b__c").is_none());
        assert!(!registry.restore_identities().contains_key("mcp__a__b__c"));
        assert_eq!(
            registry
                .identity_for_client_path("mcp__a.b__c")
                .unwrap()
                .leaf_name,
            "b__c"
        );
        assert_eq!(
            registry
                .identity_for_client_path("mcp__a__b.c")
                .unwrap()
                .leaf_name,
            "c"
        );
    }

    #[test]
    fn registry_keeps_function_and_custom_with_the_same_client_path_distinct() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"namespace","name":"functions","tools":[
                {"type":"function","name":"exec","parameters":{"type":"object"}},
                {"type":"custom","name":"exec","format":{"type":"text"}}
            ]
        })])
        .expect("function and custom identities must both be collected");

        // Both kinds stay queryable under one client path; the shared wire name
        // is a real collision, so it never becomes a guessed inverse.
        let mut kinds: Vec<ToolKind> = registry
            .identities()
            .filter(|identity| identity.client_path() == "functions.exec")
            .map(|identity| identity.kind)
            .collect();
        kinds.sort();
        assert_eq!(kinds, vec![ToolKind::Function, ToolKind::Custom]);
        assert!(registry.is_ambiguous_wire_name("functions__exec"));
        assert!(registry.identity_for_wire_name("functions__exec").is_none());
        assert!(!registry
            .restore_identities()
            .contains_key("functions__exec"));
    }

    #[test]
    fn registry_does_not_infer_namespace_from_a_flat_mcp_declaration() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"function",
            "name":"mcp__codex_app__list_threads",
            "parameters":{"type":"object"}
        })])
        .unwrap();

        // The flat name is reserved for alias allocation, but it must never
        // become an inverse namespace identity.
        assert!(registry
            .declared_wire_names()
            .contains("mcp__codex_app__list_threads"));
        assert!(registry
            .identity_for_wire_name("mcp__codex_app__list_threads")
            .is_none());
        assert!(registry.restore_identities().is_empty());
    }

    #[test]
    fn registry_restore_identities_are_request_local_and_unique() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"namespace","name":"mcp__codex_app","tools":[
                {"type":"function","name":"list_threads","parameters":{"type":"object"}}
            ]
        })])
        .unwrap();

        let identities = registry.restore_identities();
        assert_eq!(
            identities.get("mcp__codex_app__list_threads"),
            Some(&("mcp__codex_app".to_string(), "list_threads".to_string()))
        );
        // An unrelated flat declaration in a different request cannot leak in.
        let other = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"function","name":"mcp__codex_app__list_threads","parameters":{"type":"object"}
        })])
        .unwrap();
        assert!(other.restore_identities().is_empty());
    }

    #[test]
    fn native_tool_search_declaration_is_request_local_and_kind_bearing() {
        let declared = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"tool_search",
            "execution":"client",
            "parameters":{"type":"object","properties":{"query":{"type":"string"}}}
        })])
        .unwrap();
        assert!(declared.declares_native_tool_search());

        // The declaration is request-local: another request without it cannot
        // promote a same-named call.
        let other = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"function",
            "name":"local_note",
            "parameters":{"type":"object"}
        })])
        .unwrap();
        assert!(!other.declares_native_tool_search());
    }

    #[test]
    fn native_tool_search_declaration_is_collected_from_every_source() {
        let additional = NamespaceToolIdentityRegistry::from_request(
            &json!({
                "tools":[{"type":"function","name":"local_note","parameters":{"type":"object"}}],
                "input":[{"type":"additional_tools","tools":[{"type":"tool_search","execution":"client"}]}]
            }),
            "anthropic",
        )
        .unwrap();
        assert!(additional.declares_native_tool_search());

        let discovered = NamespaceToolIdentityRegistry::from_request(
            &json!({
                "tools":[{"type":"function","name":"local_note","parameters":{"type":"object"}}],
                "input":[{"type":"tool_search_output","call_id":"call_search","tools":[{"type":"tool_search","execution":"client"}]}]
            }),
            "anthropic",
        )
        .unwrap();
        assert!(discovered.declares_native_tool_search());
    }

    #[test]
    fn only_a_client_executed_tool_search_declaration_grants_client_native_authority() {
        let client = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"tool_search",
            "execution":"client",
            "parameters":{"type":"object"}
        })])
        .unwrap();
        assert!(client.declares_native_tool_search());

        // Server execution is a real legal declaration, and it must not gain
        // client-native authority from its name.
        let server = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"tool_search",
            "execution":"server",
            "parameters":{"type":"object"}
        })])
        .unwrap();
        assert!(!server.declares_native_tool_search());

        // The current official default is server-hosted, so an omitted
        // execution field must not grant client-native authority either.
        let omitted = NamespaceToolIdentityRegistry::from_tools(&[json!({
            "type":"tool_search",
            "parameters":{"type":"object"}
        })])
        .unwrap();
        assert!(!omitted.declares_native_tool_search());
    }

    #[test]
    fn merged_declaration_sources_keep_native_authority_request_local() {
        // A client-executed declaration in a later source still grants the
        // shared inverse, while an earlier server declaration does not leak.
        let merged = NamespaceToolIdentityRegistry::from_request(
            &json!({
                "tools":[{"type":"function","name":"local_note","parameters":{"type":"object"}}],
                "input":[{"type":"additional_tools","tools":[{"type":"tool_search","execution":"server"}]}]
            }),
            "anthropic",
        )
        .unwrap();
        assert!(!merged.declares_native_tool_search());

        let registry = NamespaceToolIdentityRegistry::from_request(
            &json!({
                "tools":[{"type":"function","name":"local_note","parameters":{"type":"object"}}],
                "input":[
                    {"type":"additional_tools","tools":[{"type":"tool_search","execution":"server"}]},
                    {"type":"tool_search_output","call_id":"call_search","tools":[{"type":"tool_search","execution":"client"}]}
                ]
            }),
            "anthropic",
        )
        .unwrap();
        assert!(registry.declares_native_tool_search());

        // One source reporting both shapes must not make the server
        // declaration eligible.
        let both = NamespaceToolIdentityRegistry::from_tools(&[
            json!({"type":"tool_search","execution":"server"}),
            json!({"type":"tool_search","execution":"client"}),
        ])
        .unwrap();
        assert!(both.declares_native_tool_search());
    }

    #[test]
    fn ordinary_function_named_tool_search_keeps_its_kind_over_native_declaration() {
        let registry = NamespaceToolIdentityRegistry::from_tools(&[
            json!({"type":"tool_search","execution":"client"}),
            json!({"type":"function","name":"tool_search","parameters":{"type":"object"}}),
        ])
        .unwrap();
        assert!(
            !registry.declares_native_tool_search(),
            "an ordinary declaration that claims the native name keeps its own kind"
        );
    }

    #[test]
    fn native_tool_search_declaration_projects_unchanged_and_once() {
        let tool = json!({
            "type":"tool_search",
            "execution":"client",
            "parameters":{"type":"object","properties":{"query":{"type":"string"}}}
        });
        let tools = vec![
            tool.clone(),
            json!({"type":"function","name":"local_note","parameters":{"type":"object"}}),
        ];
        let registry = NamespaceToolIdentityRegistry::from_tools(&tools).unwrap();
        let projected = registry.project_tools("openai-responses", &tools).unwrap();
        let native: Vec<_> = projected
            .iter()
            .filter(|candidate| candidate["type"] == "tool_search")
            .collect();
        assert_eq!(
            native.len(),
            1,
            "native declaration must project exactly once"
        );
        assert_eq!(
            native[0], &tool,
            "native declaration must project unchanged"
        );
        let sourced = registry.source_tools(&tools);
        assert_eq!(
            sourced
                .iter()
                .filter(|candidate| candidate["type"] == "tool_search")
                .count(),
            1
        );
    }

    #[test]
    fn bug4beffbf_anthropic_dotted_flat_custom_is_rewritten_and_restored() {
        let registry = NamespaceToolIdentityRegistry::from_request(
            &json!({
                "tools":[{"type":"custom","name":"functions.exec","format":{"type":"text"}}],
                "input":[
                    {"type":"message","role":"user","content":"calculate"},
                    {"type":"custom_tool_call","call_id":"call_dotted","name":"functions.exec","input":"1+1"},
                    {"type":"custom_tool_call_output","call_id":"call_dotted","output":"2"}
                ]
            }),
            "anthropic",
        )
        .unwrap();
        let identity = registry.identities().next().unwrap();
        assert_eq!(identity.actual_wire_name, "functions__exec");
        assert_eq!(identity.client_path(), "functions.exec");
        assert_eq!(
            registry.restore_identities().get("functions__exec"),
            Some(&("".to_string(), "functions.exec".to_string()))
        );
        assert_eq!(
            registry.wire_name_for_client(None, "functions.exec", ToolKind::Custom),
            Some("functions__exec")
        );
    }

    #[test]
    fn responses_additional_tools_are_not_duplicated_in_top_level_declarations() {
        let mut request = json!({
            "tools": [{"type":"function","name":"ordinary","parameters":{"type":"object"}}],
            "input": [{"type":"additional_tools","role":"developer","opaque":"keep",
                "tools":[{"type":"namespace","name":"functions","tools":[
                    {"type":"function","name":"wait","description":"wait for a task",
                     "parameters":{"type":"object","properties":{"task":{"type":"string"}}}}
                ]}]}]
        });
        let mut registry =
            NamespaceToolIdentityRegistry::from_request(&request, "openai-responses").unwrap();
        registry
            .project_responses_passthrough_request(&mut request)
            .unwrap();
        let root = request["tools"].as_array().unwrap();
        let additional = request["input"][0]["tools"].as_array().unwrap();
        assert_eq!(
            root.len(),
            1,
            "additional declarations must not also be promoted to root tools"
        );
        assert_eq!(root[0]["name"], "ordinary");
        assert_eq!(additional[0]["name"], "functions");
        assert_eq!(
            additional[0]["tools"][0]["parameters"]["properties"]["task"]["type"],
            "string"
        );
        assert_eq!(request["input"][0]["opaque"], "keep");
    }

    #[test]
    fn discovered_declaration_uses_complete_request_collision_binding() {
        let mut request = json!({
            "tools":[{"type":"function","name":"n__f","parameters":{"type":"object"}}],
            "input":[{"type":"tool_search_output","call_id":"search","opaque":{"keep":true},
                "tools":[{"type":"namespace","name":"n","tools":[
                    {"type":"function","name":"f","parameters":{"type":"object","required":["nonce"]}}
                ]}]},
                {"type":"additional_tools","role":"developer","tools":[
                    {"type":"namespace","name":"functions","tools":[
                        {"type":"custom","name":"exec","format":{"type":"text"}}
                    ]}
                ]}
            ]
        });
        let additional = request["input"][1].clone();
        let registry =
            NamespaceToolIdentityRegistry::from_request(&request, "openai-responses").unwrap();
        let name = registry
            .wire_name_for_client(Some("n"), "f", ToolKind::Function)
            .unwrap();
        assert_ne!(name, "n__f", "the plain declaration reserves its wire name");
        registry
            .project_request(&mut request, "openai-responses")
            .unwrap();
        let discovered = &request["input"][0]["tools"][0];
        assert_eq!(discovered["name"], name);
        let promoted = request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap();
        assert_eq!(discovered, promoted);
        assert_eq!(request["input"][0]["call_id"], "search");
        assert_eq!(request["input"][0]["opaque"], json!({"keep":true}));
        assert_eq!(
            request["input"][1], additional,
            "TCM declarations remain opaque in history"
        );
        let once = request.clone();
        registry
            .project_discovered_tool_declarations(&mut request, "openai-responses")
            .unwrap();
        assert_eq!(request, once);
    }

    #[test]
    fn bug4beffbf_anthropic_flat_collision_gets_deterministic_unique_aliases() {
        let registry = NamespaceToolIdentityRegistry::from_request(
            &json!({
                "tools":[
                    {"type":"custom","name":"functions.exec","format":{"type":"text"}},
                    {"type":"custom","name":"functions__exec","format":{"type":"text"}}
                ]
            }),
            "anthropic",
        )
        .unwrap();
        let names: Vec<_> = registry
            .identities()
            .map(|identity| identity.actual_wire_name.clone())
            .collect();
        assert_eq!(
            names,
            vec!["functions__exec".to_string(), "functions__exec_1".to_string()],
            "declaration order must choose the unchanged candidate first, then a deterministic suffix"
        );
        assert_eq!(registry.restore_identities().len(), 2);
    }

    #[test]
    fn bug4beffbf_anthropic_long_shared_prefix_stays_under_provider_limit() {
        let long_name = format!("{}{}", "shared.prefix.", "x".repeat(60));
        let underscore_twin = format!("{}{}", "shared__prefix__", "x".repeat(60));
        let registry = NamespaceToolIdentityRegistry::from_request(
            &json!({"tools":[
                {"type":"custom","name":long_name,"format":{"type":"text"}},
                {"type":"custom","name":underscore_twin,"format":{"type":"text"}}
            ]}),
            "anthropic",
        )
        .unwrap();
        let names: Vec<_> = registry
            .identities()
            .map(|identity| identity.actual_wire_name.clone())
            .collect();
        assert!(names.iter().all(|name| name.chars().count() <= 128));
        assert_eq!(
            names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            2,
            "long shared-prefix tools must stay distinct"
        );
        assert!(names.iter().any(|name| name.contains("shared__prefix__")));
        assert!(names.iter().any(|name| name.ends_with("_1")));
    }

    #[test]
    fn bug4beffbf_anthropic_repeated_binding_is_deterministic() {
        let tools = [
            json!({"type":"custom","name":"functions.exec","format":{"type":"text"}}),
            json!({"type":"custom","name":"functions__exec","format":{"type":"text"}}),
        ];
        let first = NamespaceToolIdentityRegistry::from_tools(&tools).unwrap();
        let mut first = first;
        first.bind_wire_names("anthropic");
        let second = NamespaceToolIdentityRegistry::from_tools(&tools).unwrap();
        let mut second = second;
        second.bind_wire_names("anthropic");
        assert_eq!(
            first
                .identities()
                .map(|identity| identity.actual_wire_name.clone())
                .collect::<Vec<_>>(),
            second
                .identities()
                .map(|identity| identity.actual_wire_name.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn outbound_projection_keeps_namespace_descriptions_without_repeated_prepending() {
        let request = json!({
            "tools":[
                {"type":"function","name":"n__f","parameters":{"type":"object"}},
                {"type":"namespace","name":"n","description":"Namespace docs.","tools":[
                    {"type":"function","name":"f","description":"Leaf docs.","parameters":{"type":"object","required":["nonce"]}}
                ]}
            ]
        });
        let registry =
            NamespaceToolIdentityRegistry::from_request(&request, "openai-responses").unwrap();
        let name = registry
            .wire_name_for_client(Some("n"), "f", ToolKind::Function)
            .expect("the namespaced collision identity must bind one wire name")
            .to_string();
        let first = registry
            .project_tools("openai-responses", request["tools"].as_array().unwrap())
            .unwrap();
        let second = registry
            .project_tools("openai-responses", request["tools"].as_array().unwrap())
            .unwrap();
        assert_eq!(first, second, "repeated projection must be stable");
        let projected = first.iter().find(|tool| tool["name"] == name).unwrap();
        let description = projected["description"].as_str().unwrap();
        assert_eq!(description, "Namespace docs.\n\nLeaf docs.");
        assert_eq!(description.matches("Namespace docs.").count(), 1);
        assert_eq!(description.matches("Leaf docs.").count(), 1);
        assert_ne!(
            name, "n__f",
            "collision allocation must reserve a unique name"
        );
    }

    #[test]
    fn later_namespace_source_refreshes_description_context_together_with_leaf() {
        let request = json!({
            "tools":[{"type":"namespace","name":"mcp","description":"Old namespace.","tools":[
                {"type":"function","name":"read","description":"Old leaf.","parameters":{"type":"object","properties":{"old":{"type":"string"}}}}
            ]}],
            "input":[{"type":"additional_tools","role":"developer","tools":[
                {"type":"namespace","name":"mcp","description":"New namespace.","tools":[
                    {"type":"function","name":"read","description":"New leaf.","parameters":{"type":"object","properties":{"new":{"type":"string"}}}}
                ]}
            ]}]
        });
        let registry =
            NamespaceToolIdentityRegistry::from_request(&request, "openai-responses").unwrap();
        let projected = registry
            .project_tools("openai-responses", request["tools"].as_array().unwrap())
            .unwrap();
        let tool = projected
            .iter()
            .find(|tool| tool["name"] == "mcp__read")
            .unwrap();
        assert_eq!(tool["description"], "New namespace.\n\nNew leaf.");
        let sourced = registry.source_tools(request["tools"].as_array().unwrap());
        let wrapper = sourced
            .iter()
            .find(|tool| tool["type"] == "namespace" && tool["name"] == "mcp")
            .unwrap();
        assert_eq!(wrapper["description"], "New namespace.");
        assert_eq!(wrapper["tools"][0]["description"], "New leaf.");
    }

    #[test]
    fn description_projection_leaves_additional_tools_history_unchanged() {
        let declaration = json!({
            "type":"namespace",
            "name":"functions",
            "description":"Namespace docs.",
            "tools":[{"type":"custom","name":"exec","description":"Leaf docs.","format":{"type":"text"}}]
        });
        let additional = json!({
            "type":"additional_tools",
            "role":"developer",
            "opaque":{"keep":true},
            "tools":[declaration.clone()]
        });
        let mut request = json!({
            "tools":[],
            "input":[
                additional.clone(),
                {"type":"tool_search_output","call_id":"call_search","tools":[declaration]}
            ]
        });
        let registry =
            NamespaceToolIdentityRegistry::from_request(&request, "openai-responses").unwrap();
        registry
            .project_request(&mut request, "openai-responses")
            .unwrap();
        assert_eq!(
            request["input"][0], additional,
            "TCM additional_tools history must remain exactly unchanged"
        );
    }

    #[test]
    fn current_declaration_refreshes_history_discovery_record() {
        // A tool_search_output records tools discovered by a past search; a
        // later additional_tools declaration refreshes the same identity. The
        // current declaration must win regardless of whether the record lives
        // in `input` (either position) or in merged Chat messages, because the
        // collapser may keep either representation.
        for record_source in ["input_before", "input_after", "messages"] {
            let mut request = json!({
                "tools":[],
                "input":[
                    {"type":"additional_tools","role":"developer","tools":[
                        {"type":"function","name":"read_value","description":"current declaration",
                         "parameters":{"type":"object","properties":{"fresh":{"type":"string"}}}}
                    ]}
                ]
            });
            if record_source.starts_with("input") {
                // A collapsed continuation can leave the record either before
                // or after the refreshed declaration on the same surface, so
                // precedence must not depend on the record's position.
                let record = json!(
                    {"type":"tool_search_output","call_id":"search_1","tools":[
                        {"type":"function","name":"read_value","description":"stale discovery",
                         "parameters":{"type":"object","properties":{"old":{"type":"string"}}}}
                    ]}
                );
                let position = if record_source == "input_before" {
                    0
                } else {
                    1
                };
                request["input"]
                    .as_array_mut()
                    .unwrap()
                    .insert(position, record);
            } else {
                request["messages"] = json!([
                    {"role":"tool","tool_call_id":"search_1",
                     "content": "[{\"type\":\"function\",\"name\":\"read_value\",\"description\":\"stale discovery\",\"parameters\":{\"type\":\"object\",\"properties\":{\"old\":{\"type\":\"string\"}}}}]",
                     "routecodex_chat_extension":{"responses_tool_output_type":"tool_search_output"}}
                ]);
            }
            let registry =
                NamespaceToolIdentityRegistry::from_request(&request, "openai-responses").unwrap();
            let identity = registry
                .identity_for_client_path("read_value")
                .expect("the refreshed identity must be present");
            assert_eq!(
                identity.source["description"], "current declaration",
                "record_source={record_source}: the current declaration must refresh the stale record"
            );
            assert!(
                identity.source["parameters"]["properties"]["fresh"].is_object(),
                "record_source={record_source}: the current schema must win"
            );
            let projected = registry
                .project_tools("openai-responses", request["tools"].as_array().unwrap())
                .unwrap();
            let tool = projected
                .iter()
                .find(|tool| tool["name"] == "read_value")
                .unwrap();
            assert_eq!(
                tool["description"], "current declaration",
                "record_source={record_source}: projection must use the refreshed source"
            );
        }
    }
} // @table:decisions object=NamespaceDeclarationToolTypes module=provider-compat-namespace
const NAMESPACE_DECLARATION_TOOL_TYPES: &[(&str, bool)] =
    &[("namespace", true), ("function", true), ("custom", true)];
// @table:decisions object=NamespaceReferenceToolTypes module=provider-compat-namespace
const NAMESPACE_REFERENCE_TOOL_TYPES: &[(&str, bool)] = &[
    ("function", true),
    ("custom", true),
    ("function_call", true),
    ("custom_tool_call", true),
];
// @table:decisions object=NamespaceExecutableToolTypes module=provider-compat-namespace
const NAMESPACE_EXECUTABLE_TOOL_TYPES: &[(&str, bool)] = &[("function", true), ("custom", true)];
// @table:decisions object=NamespaceToolCallTypes module=provider-compat-namespace
const NAMESPACE_TOOL_CALL_TYPES: &[(&str, bool)] = &[
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_call", true),
];
