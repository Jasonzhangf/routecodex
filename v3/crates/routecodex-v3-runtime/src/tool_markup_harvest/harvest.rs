//! Complete Responses Direct tool-envelope projection. No routing or error policy.
use crate::direct_response_hooks::V3DirectResponseHookFailure;
use crate::tool_markup_parser::{
    scan_tool_markup, ParsedToolCall, ToolMarkupDeclarations, ToolMarkupIdentity, ToolMarkupKind,
    ToolMarkupParamKind, ToolMarkupSegment,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(crate) struct V3DirectDsmlContext {
    tools: HashMap<String, DsmlToolIdentity>,
    declarations: ToolMarkupDeclarations,
}

#[derive(Clone, PartialEq)]
pub(crate) struct DsmlToolIdentity {
    namespace: Option<String>,
    leaf: String,
}

pub(crate) fn declared_parameter_objects(source: &Value) -> Option<&Map<String, Value>> {
    source
        .get("parameters")
        .or_else(|| source.pointer("/function/parameters"))
        .and_then(|parameters| parameters.get("properties"))
        .and_then(Value::as_object)
}

pub(crate) fn declared_parameter_kinds(source: &Value) -> HashMap<String, ToolMarkupParamKind> {
    declared_parameter_objects(source)
        .map(|properties| {
            properties
                .iter()
                .filter_map(|(name, schema)| {
                    schema
                        .get("type")
                        .and_then(Value::as_str)
                        .map(|kind| (name.clone(), ToolMarkupParamKind::declared(kind)))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl V3DirectDsmlContext {
    /// True when no tool markup declaration can match provider output. The
    /// complete-attempt DSML rewrite still removes the standalone protocol
    /// labels for such requests, so it is not the identity; the caller must
    /// leave the early commit to the Direct content probe, which refuses to
    /// certify a prefix that carries a label.
    pub(crate) fn has_no_declared_tools(&self) -> bool {
        self.declarations.is_empty()
    }

    /// Resolve dispatch identities through the single declaration owner
    /// (`NamespaceToolIdentityRegistry`) and bind them to the exact attempt
    /// inverse (provider wire name -> client namespace + leaf). The registry
    /// owns nested namespace recursion and every supported discovery channel;
    /// this module never traverses declarations itself.
    pub(crate) fn from_request_with_aliases(
        body: &Value,
        aliases: &provider_compat_core::namespace_identity::NamespaceToolAliases,
    ) -> Self {
        let inverse = aliases
            .iter()
            .map(|(wire, alias)| (wire.clone(), (alias.namespace.clone(), alias.name.clone())))
            .collect();
        Self::from_request(body, &inverse)
    }

    pub(crate) fn from_request(body: &Value, inverse: &HashMap<String, (String, String)>) -> Self {
        use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;
        let mut result = Self::default();
        if body["tool_choice"] == "none" {
            return result;
        }
        let Ok(registry) = NamespaceToolIdentityRegistry::from_request(body, "openai-responses")
        else {
            return result;
        };
        let mut ambiguous = HashSet::new();
        for identity in registry.identities() {
            let namespace = identity
                .is_namespaced()
                .then(|| identity.client_namespace());
            let resolved = DsmlToolIdentity {
                namespace: namespace.clone(),
                leaf: identity.leaf_name.clone(),
            };
            let declaration = ToolMarkupIdentity {
                kind: match identity.kind {
                    provider_compat_core::namespace_tools::ToolKind::Function => {
                        ToolMarkupKind::Function
                    }
                    provider_compat_core::namespace_tools::ToolKind::Custom => {
                        ToolMarkupKind::Custom
                    }
                },
                parameter_kinds: declared_parameter_kinds(&identity.source),
            };
            // The exact attempt inverse is authoritative for the wire name.
            // A plain declaration whose wire name equals its leaf keeps the
            // leaf binding; a renamed plain declaration also keeps its wire.
            let keys = std::iter::once(identity.leaf_name.clone())
                .chain(
                    inverse
                        .iter()
                        .filter(|(_, (ns, leaf))| {
                            leaf == &identity.leaf_name
                                && Some(ns.as_str()) == namespace.as_deref().or(Some(""))
                        })
                        .map(|(wire, _)| wire.clone()),
                )
                .chain(
                    identity
                        .is_namespaced()
                        .then(|| identity.actual_wire_name.clone()),
                );
            for key in keys {
                if result.tools.get(&key).is_some_and(|old| old != &resolved) {
                    ambiguous.insert(key.clone());
                }
                result.tools.insert(key.clone(), resolved.clone());
                result.declarations.insert(key, declaration.clone());
            }
        }
        for name in ambiguous {
            result.tools.remove(&name);
            result.declarations.remove(&name);
        }
        result
    }
}

pub(crate) fn fresh_id(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{prefix}_dsml_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) fn dsml_function_call(identity: &DsmlToolIdentity, arguments: String, call_id: String) -> Value {
    let mut call = json!({"id":fresh_id("fc"),"type":"function_call","call_id":call_id,"name":identity.leaf.clone(),"arguments":arguments,"status":"completed"});
    if let Some(namespace) = &identity.namespace {
        call["namespace"] = namespace.clone().into();
    }
    call
}

pub(crate) fn direct_function_call(call: ParsedToolCall<'_>, context: &V3DirectDsmlContext) -> Value {
    let identity = context
        .tools
        .get(call.wire_name)
        .expect("declaration and Direct identity are built together");
    let call_id = call
        .call_id
        .map(str::to_owned)
        .unwrap_or_else(|| fresh_id("call"));
    dsml_function_call(identity, call.arguments, call_id)
}

pub(crate) struct Replacement {
    pub(crate) old: usize,
    pub(crate) start: usize,
    pub(crate) items: Vec<Value>,
}

pub(crate) fn normalize(
    payload: &mut Value,
    context: &V3DirectDsmlContext,
) -> Result<Vec<Replacement>, V3DirectResponseHookFailure> {
    normalize_with_protected(payload, context, &HashSet::new())
}

fn complete_native_call(item: &Value) -> bool {
    // A native model call remains business content even when its name or
    // arguments are invalid. Only serialized text needs harvesting here.
    matches!(
        item["type"].as_str(),
        Some("function_call" | "custom_tool_call")
    )
}

fn only_removable_labels_remain(output: &[Value]) -> bool {
    output.iter().all(|item| {
        item["type"] == "message"
            && item["content"].as_array().is_some_and(|parts| {
                parts
                    .iter()
                    .all(|part| part["text"].as_str().is_some_and(|text| text.is_empty()))
            })
    })
}

fn rewrite_finish_reason(payload: &mut Value) {
    for path in [
        "/finish_reason",
        "/response/finish_reason",
        "/choices/0/finish_reason",
    ] {
        let Some(slot) = payload.pointer_mut(path) else {
            continue;
        };
        if slot.as_str() == Some("stop") {
            *slot = "tool_calls".into();
        }
    }
}

/// Output indexes whose carrier events carry opaque extensions that the
/// synthesized replacement events cannot faithfully inherit keep their original
/// provider text and payload.
pub(crate) fn normalize_with_protected(
    payload: &mut Value,
    context: &V3DirectDsmlContext,
    protected: &HashSet<usize>,
) -> Result<Vec<Replacement>, V3DirectResponseHookFailure> {
    let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(Vec::new());
    };
    let old_text = joined_text(output);
    let native_complete_call = output.iter().any(complete_native_call);
    let mut next = Vec::new();
    let mut plans = Vec::new();
    let mut opening_tool_label = false;
    let mut harvested_calls = 0usize;
    let mut incomplete_invocation = false;
    let mut opaque_invocation = false;
    for (index, item) in output.iter().enumerate() {
        if protected.contains(&index) {
            next.push(item.clone());
            continue;
        }
        let Some(parts) = item.get("content").and_then(Value::as_array) else {
            next.push(item.clone());
            continue;
        };
        if !known_message_item(item) {
            next.push(item.clone());
            continue;
        }
        let mut items = Vec::new();
        let mut content = Vec::new();
        let mut changed = false;
        for part in parts {
            let scan = scan_tool_markup(part["text"].as_str().unwrap(), &context.declarations);
            changed |= scan.removed_label;
            opening_tool_label |= scan.opener_label;
            incomplete_invocation |= scan.incomplete_tool_invocation;
            opaque_invocation |= scan.opaque_invocation;
            for segment in scan.segments {
                match segment {
                    ToolMarkupSegment::Text(text) => {
                        let mut p = part.clone();
                        p["text"] = text.into();
                        content.push(p);
                    }
                    ToolMarkupSegment::Calls(calls) => {
                        changed = true;
                        harvested_calls += calls.len();
                        flush_message(item, &mut content, &mut items);
                        items.extend(
                            calls
                                .into_iter()
                                .map(|call| direct_function_call(call, context)),
                        );
                    }
                }
            }
        }
        if changed {
            flush_message(item, &mut content, &mut items);
            plans.push(Replacement {
                old: index,
                start: next.len(),
                items: items.clone(),
            });
            next.extend(items);
        } else {
            next.push(item.clone());
        }
    }
    if incomplete_invocation
        || (opening_tool_label
            && !opaque_invocation
            && !native_complete_call
            && harvested_calls == 0
            && !only_removable_labels_remain(&next))
    {
        return Err(V3DirectResponseHookFailure::UnharvestableToolMarkup);
    }
    if !plans.is_empty() {
        *output = next;
        refresh_matching_aggregate(payload, &old_text);
        if harvested_calls > 0 {
            rewrite_finish_reason(payload);
        }
    }
    Ok(plans)
}

pub(crate) fn known_message_item(item: &Value) -> bool {
    item["type"] == "message"
        && item["role"] == "assistant"
        && item.get("id").is_none_or(Value::is_string)
        && item.get("status").is_none_or(Value::is_string)
        && item["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().all(known_text_part))
        && item.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "id" | "type" | "role" | "status" | "content"))
        })
}

pub(crate) fn known_text_part(part: &Value) -> bool {
    part["type"] == "output_text"
        && part["text"].is_string()
        && part.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "type" | "text" | "annotations" | "logprobs"))
        })
        && part
            .get("annotations")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        && empty_logprobs(part)
}

pub(crate) fn empty_logprobs(value: &Value) -> bool {
    value
        .get("logprobs")
        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
}

pub(crate) fn joined_text(output: &[Value]) -> String {
    output
        .iter()
        .filter_map(|i| i["content"].as_array())
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect()
}

pub(crate) fn refresh_matching_aggregate(payload: &mut Value, original: &str) {
    if payload.get("output_text").and_then(Value::as_str) == Some(original) {
        if let Some(output) = payload["output"].as_array() {
            payload["output_text"] = joined_text(output).into();
        }
    }
}

fn flush_message(original: &Value, content: &mut Vec<Value>, items: &mut Vec<Value>) {
    if content.is_empty() {
        return;
    }
    let mut item = original.clone();
    if !items.is_empty() || original.get("id").is_none() {
        item["id"] = fresh_id("msg").into();
    }
    item["content"] = Value::Array(std::mem::take(content));
    items.push(item);
}

pub(crate) fn normalize_v3_direct_dsml_response(
    payload: &mut Value,
    context: &V3DirectDsmlContext,
) -> Result<(), V3DirectResponseHookFailure> {
    normalize(payload, context).map(|_| ())
}

/// The event-level extension keys the synthesized replacement events keep.
/// A replaced carrier event that carries any other data field cannot have it
/// associated with the projected result, so its item keeps provider text.
pub(crate) const KNOWN_EVENT_FIELDS: &[&str] = &[
    "type",
    "output_index",
    "content_index",
    "item_id",
    "delta",
    "text",
    "item",
    "part",
    "sequence_number",
    "logprobs",
];
