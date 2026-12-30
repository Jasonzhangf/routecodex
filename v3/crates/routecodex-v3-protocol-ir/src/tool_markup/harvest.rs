//! Complete Responses Direct tool-envelope projection. No routing or error policy.
use crate::tool_markup::V3DirectResponseHookFailure;
use crate::tool_markup::{
    scan_tool_markup, ParsedToolCall, ToolMarkupDeclarations, ToolMarkupIdentity, ToolMarkupKind,
    ToolMarkupParamKind, ToolMarkupScan, ToolMarkupSegment,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Default)]
pub struct V3DirectDsmlContext {
    tools: HashMap<String, DsmlToolIdentity>,
    declarations: ToolMarkupDeclarations,
}

#[derive(Clone, PartialEq)]
pub struct DsmlToolIdentity {
    namespace: Option<String>,
    leaf: String,
}

const HARVESTABLE_NATIVE_TOOL_CALL_TYPES: &[(&str, bool)] =
    &[("function_call", true), ("custom_tool_call", true)];

pub fn declared_parameter_objects(source: &Value) -> Option<&Map<String, Value>> {
    source
        .get("parameters")
        .or_else(|| source.pointer("/function/parameters"))
        .and_then(|parameters| parameters.get("properties"))
        .and_then(Value::as_object)
}

pub fn declared_parameter_kinds(source: &Value) -> HashMap<String, ToolMarkupParamKind> {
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
    /// Resolve dispatch identities through the single declaration owner
    /// (`NamespaceToolIdentityRegistry`) and bind them to the exact attempt
    /// inverse (provider wire name -> client namespace + leaf). The registry
    /// owns nested namespace recursion and every supported discovery channel;
    /// this module never traverses declarations itself.
    pub fn from_request_with_aliases(
        body: &Value,
        aliases: &provider_compat_core::namespace_identity::NamespaceToolAliases,
    ) -> Self {
        let inverse = aliases
            .iter()
            .map(|(wire, alias)| (wire.clone(), (alias.namespace.clone(), alias.name.clone())))
            .collect();
        Self::from_request(body, &inverse)
    }

    pub fn from_request(body: &Value, inverse: &HashMap<String, (String, String)>) -> Self {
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

pub fn fresh_id(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{prefix}_dsml_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

pub fn dsml_function_call(
    identity: &DsmlToolIdentity,
    arguments: String,
    call_id: String,
) -> Value {
    let mut call = json!({"id":fresh_id("fc"),"type":"function_call","call_id":call_id,"name":identity.leaf.clone(),"arguments":arguments,"status":"completed"});
    if let Some(namespace) = &identity.namespace {
        call["namespace"] = namespace.clone().into();
    }
    call
}

pub fn direct_function_call(call: ParsedToolCall<'_>, context: &V3DirectDsmlContext) -> Value {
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

pub struct Replacement {
    pub old: usize,
    pub start: usize,
    pub items: Vec<Value>,
}

fn complete_native_call(item: &Value) -> bool {
    // A native model call remains business content even when its name or
    // arguments are invalid. Only serialized text needs harvesting here.
    item["type"].as_str().is_some_and(|item_type| {
        routecodex_v3_config::table_fsm::contains_key(HARVESTABLE_NATIVE_TOOL_CALL_TYPES, item_type)
    })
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
pub fn normalize_with_protected(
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

fn only_known_fields(value: &Value, fields: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.keys().all(|key| {
            routecodex_v3_config::table_fsm::select(fields, |f| *f == key.as_str()).is_some()
        })
    })
}

fn known_typed_object(
    value: &Value,
    expected_type: &str,
    fields: &[&str],
    extra: impl FnOnce(&Value) -> bool,
) -> bool {
    value.get("type").and_then(Value::as_str) == Some(expected_type)
        && only_known_fields(value, fields)
        && extra(value)
}

pub fn known_message_item(item: &Value) -> bool {
    const FIELDS: &[&str] = &["id", "type", "role", "status", "content"];
    known_typed_object(item, "message", FIELDS, |item| {
        item.get("role").and_then(Value::as_str) == Some("assistant")
            && item.get("id").is_none_or(Value::is_string)
            && item.get("status").is_none_or(Value::is_string)
            && item["content"]
                .as_array()
                .is_some_and(|parts| parts.iter().all(known_text_part))
    })
}

pub fn known_text_part(part: &Value) -> bool {
    const FIELDS: &[&str] = &["type", "text", "annotations", "logprobs"];
    known_typed_object(part, "output_text", FIELDS, |part| {
        part["text"].is_string()
            && part
                .get("annotations")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
            && empty_logprobs(part)
    })
}

pub fn empty_logprobs(value: &Value) -> bool {
    value
        .get("logprobs")
        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
}

pub fn joined_text(output: &[Value]) -> String {
    output
        .iter()
        .filter_map(|i| i["content"].as_array())
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect()
}

pub fn refresh_matching_aggregate(payload: &mut Value, original: &str) {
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

pub(super) fn context_declarations(context: &V3DirectDsmlContext) -> &ToolMarkupDeclarations {
    &context.declarations
}

pub(crate) fn split_harvested(
    scan: &ToolMarkupScan,
    declarations: &ToolMarkupDeclarations,
) -> (String, Vec<(String, String, String)>) {
    let mut kept_text = String::new();
    let mut harvested = Vec::new();
    for seg in &scan.segments {
        match seg {
            ToolMarkupSegment::Text(t) => kept_text.push_str(t),
            ToolMarkupSegment::Calls(calls) => {
                for call in calls {
                    if declarations.get(call.wire_name).is_none() {
                        continue;
                    }
                    let call_id = call
                        .call_id
                        .map(str::to_owned)
                        .unwrap_or_else(|| fresh_id("call"));
                    harvested.push((call_id, call.wire_name.to_owned(), call.arguments.clone()));
                }
            }
        }
    }
    (kept_text, harvested)
}

fn normalize_chat_choices(
    payload: &mut Value,
    context: &V3DirectDsmlContext,
) -> Result<(), V3DirectResponseHookFailure> {
    if context.declarations.is_empty() {
        return Ok(());
    }
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for choice in choices.iter_mut() {
        let Some(message) = choice.get_mut("message").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(content) = message
            .get("content")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let scan = scan_tool_markup(&content, &context.declarations);
        if scan.incomplete_tool_invocation {
            return Err(V3DirectResponseHookFailure::UnharvestableToolMarkup);
        }
        let has_calls = scan
            .segments
            .iter()
            .any(|seg| matches!(seg, ToolMarkupSegment::Calls(calls) if !calls.is_empty()));
        if !has_calls && !scan.removed_label && !scan.opener_label {
            continue;
        }
        let (kept_text, harvested) = split_harvested(&scan, &context.declarations);
        let harvested_calls: Vec<Value> = harvested
            .into_iter()
            .map(|(call_id, name, arguments)| {
                json!({
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": arguments,
                    }
                })
            })
            .collect();
        if kept_text.is_empty() && !harvested_calls.is_empty() {
            message.insert("content".to_string(), Value::Null);
        } else {
            message.insert("content".to_string(), Value::String(kept_text));
        }
        if !harvested_calls.is_empty() {
            let existing = message
                .entry("tool_calls".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(arr) = existing.as_array_mut() {
                arr.extend(harvested_calls);
            }
            if choice.get("finish_reason").and_then(Value::as_str) == Some("stop") {
                choice["finish_reason"] = Value::String("tool_calls".to_string());
            }
        }
    }
    Ok(())
}

pub fn normalize_v3_direct_dsml_response(
    payload: &mut Value,
    context: &V3DirectDsmlContext,
) -> Result<(), V3DirectResponseHookFailure> {
    if payload.get("choices").and_then(Value::as_array).is_some() {
        return normalize_chat_choices(payload, context);
    }
    normalize_with_protected(payload, context, &HashSet::new()).map(|_| ())
}

/// The event-level extension keys the synthesized replacement events keep.
/// A replaced carrier event that carries any other data field cannot have it
/// associated with the projected result, so its item keeps provider text.
pub const KNOWN_EVENT_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("output_index", true),
    ("content_index", true),
    ("item_id", true),
    ("delta", true),
    ("text", true),
    ("item", true),
    ("part", true),
    ("sequence_number", true),
    ("logprobs", true),
];
