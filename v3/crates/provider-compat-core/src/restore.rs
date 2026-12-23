//! Attempt-local representation bindings, never a request snapshot.
use crate::profile::{ResponseFieldRename, ToolNameAlias};
use crate::{CompatError, CustomToolFunctionBinding, CustomToolFunctionSseState};
use serde_json::Value;
use std::sync::Mutex;

#[derive(Debug, Default)]
pub struct CompatRestorePlan {
    pub namespace_aliases: crate::namespace_identity::NamespaceToolAliases,
    pub xml_aliases: Vec<ToolNameAlias>,
    pub response_fields: Vec<ResponseFieldRename>,
    pub zen_tcm_binding: Option<crate::opencode_zen_tcm::OpencodeZenTcmBridgeBinding>,
    custom_binding: Option<CustomToolFunctionBinding>,
    // Delta assembly is scoped to this attempt and uses the existing transport owner.
    custom_sse: Mutex<Option<CustomToolFunctionSseState>>,
}
impl CompatRestorePlan {
    pub fn set_custom_binding(&mut self, binding: CustomToolFunctionBinding) {
        *self.custom_sse.get_mut().unwrap_or_else(|e| e.into_inner()) =
            Some(CustomToolFunctionSseState::new(binding.clone()));
        self.custom_binding = Some(binding);
    }
}

/// Traverse only protocol envelopes and tool items. Never traverse arguments,
/// schemas, message content or arbitrary extensions that happen to have a name.
// @table:decisions object=CompatToolNameEnvelopeTypes module=provider-compat-restore
const COMPAT_TOOL_NAME_ENVELOPE_TYPES: &[(&str, bool)] = &[
    ("function", true),
    ("custom", true),
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_use", true),
];
// @table:decisions object=CompatRestoreToolCallTypes module=provider-compat-restore
const COMPAT_RESTORE_TOOL_CALL_TYPES: &[(&str, bool)] = &[
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_use", true),
];

fn compat_restore_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_fsm::select(table, |&(row, _)| row == value).is_some()
}

pub(crate) fn map_tool_names(value: &mut Value, aliases: &[ToolNameAlias], restore: bool) {
    visit_items(value, &mut |item| {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if compat_restore_table_contains(COMPAT_TOOL_NAME_ENVELOPE_TYPES, kind)
            || item.get("function").is_some()
        {
            let target = if item.get("function").is_some() {
                &mut item["function"]
            } else {
                item
            };
            if let Some(name) = target.get_mut("name") {
                if let Some(alias) = routecodex_v3_fsm::ordered(aliases, |a| {
                    name.as_str()
                        == Some(if restore {
                            &a.wire_name
                        } else {
                            &a.client_name
                        })
                }) {
                    *name = Value::String(if restore {
                        alias.client_name.clone()
                    } else {
                        alias.wire_name.clone()
                    });
                }
            }
        }
    });
}
fn visit_items(value: &mut Value, f: &mut impl FnMut(&mut Value)) {
    f(value);
    for key in ["output", "input", "tools", "tool_calls", "choices"] {
        if let Some(items) = value.get_mut(key).and_then(Value::as_array_mut) {
            for item in items {
                visit_items(item, f);
            }
        }
    }
    for key in ["item", "response", "message", "delta"] {
        if let Some(item) = value.get_mut(key).filter(|v| v.is_object()) {
            visit_items(item, f);
        }
    }
}
fn restore_common(payload: &mut Value, plan: &CompatRestorePlan) -> Result<(), CompatError> {
    visit_items(payload, &mut |item| {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if compat_restore_table_contains(COMPAT_RESTORE_TOOL_CALL_TYPES, kind)
            || item.get("function").is_some()
        {
            let item_kind = if kind == "custom_tool_call" {
                crate::namespace_identity::ToolKind::Custom
            } else {
                crate::namespace_identity::ToolKind::Function
            };
            let target = if item.get("function").is_some() {
                &mut item["function"]
            } else {
                item
            };
            if let Some(alias) = target
                .get("name")
                .and_then(Value::as_str)
                .and_then(|n| plan.namespace_aliases.get(n))
                .filter(|alias| alias.kind.is_none_or(|expected| expected == item_kind))
            {
                target["name"] = Value::String(alias.name.clone());
                if !alias.namespace.is_empty() {
                    target["namespace"] = Value::String(alias.namespace.clone());
                }
            }
        }
    });
    map_tool_names(payload, &plan.xml_aliases, true);
    for r in &plan.response_fields {
        crate::profile::rename(payload, &r.from, &r.to)?;
    }
    Ok(())
}
pub fn restore_response_compat(
    payload: &mut Value,
    plan: &CompatRestorePlan,
) -> Result<(), CompatError> {
    if let Some(binding) = &plan.custom_binding {
        *payload =
            crate::apply_custom_tool_function_response_compat(std::mem::take(payload), binding);
    }
    if let Some(binding) = &plan.zen_tcm_binding {
        crate::opencode_zen_tcm::apply_opencode_zen_tcm_response(payload, binding);
    }
    restore_common(payload, plan)
}
pub fn restore_sse_event_compat(
    event: &mut Value,
    plan: &CompatRestorePlan,
) -> Result<(), CompatError> {
    {
        let mut state = plan.custom_sse.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = state.as_mut() {
            crate::apply_custom_tool_function_sse_event_compat(event, state);
        }
    }
    if let Some(response) = event.get_mut("response") {
        if let Some(binding) = &plan.custom_binding {
            *response = crate::apply_custom_tool_function_response_compat(
                std::mem::take(response),
                binding,
            );
        }
    }
    if let Some(binding) = &plan.zen_tcm_binding {
        crate::opencode_zen_tcm::apply_opencode_zen_tcm_response(event, binding);
    }
    restore_common(event, plan)
}
