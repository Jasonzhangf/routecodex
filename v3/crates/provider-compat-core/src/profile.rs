//! Compiled declarations. Order: role/tools, renames, static drops, learned drops.
use crate::{learned_denylist::LearnedCompatDenylist, CompatRestorePlan};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatError {
    InvalidPath(String),
    RenameConflict(String),
    Transport(String),
}
impl std::fmt::Display for CompatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for CompatError {}

/// Exact RFC 6901 pointer, with no wildcard or recursive matching.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CompatPath(pub Cow<'static, str>);
impl CompatPath {
    pub fn new(path: impl Into<Cow<'static, str>>) -> Result<Self, CompatError> {
        let path = Self(path.into());
        path.tokens()?;
        Ok(path)
    }
    pub(crate) fn tokens(&self) -> Result<Vec<String>, CompatError> {
        let s = self.0.as_ref();
        if !s.starts_with('/') || s.len() > 512 {
            return Err(CompatError::InvalidPath(s.into()));
        }
        s[1..]
            .split('/')
            .map(|part| {
                let mut out = String::new();
                let mut chars = part.chars();
                while let Some(c) = chars.next() {
                    if c == '~' {
                        out.push(match chars.next() {
                            Some('0') => '~',
                            Some('1') => '/',
                            _ => return Err(CompatError::InvalidPath(s.into())),
                        });
                    } else {
                        out.push(c);
                    }
                }
                if out.is_empty() || out == "*" {
                    return Err(CompatError::InvalidPath(s.into()));
                }
                Ok(out)
            })
            .collect()
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn remove(&self, payload: &mut Value) -> bool {
        let Ok(tokens) = self.tokens() else {
            return false;
        };
        let (parent_path, _) = self.as_str().rsplit_once('/').unwrap();
        let Some(parent) = payload.pointer_mut(parent_path) else {
            return false;
        };
        // Never shift array indices: declarations remove exact object members only.
        parent
            .as_object_mut()
            .and_then(|o| o.remove(tokens.last().unwrap()))
            .is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldRename {
    pub from: CompatPath,
    pub to: CompatPath,
    /// Explicit response mapping; request renames have no inferred inverse.
    #[serde(default)]
    pub response: Option<ResponseFieldRename>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseFieldRename {
    pub from: CompatPath,
    pub to: CompatPath,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmptyToolsPolicy {
    #[default]
    Keep,
    Remove,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SystemRolePolicy {
    #[default]
    Preserve,
    SystemToDeveloper,
    DeveloperToSystem,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolTransport {
    #[default]
    Native,
    Namespace,
    CustomFunction,
    /// Explicit XML wire aliases. XML text parsing remains with its existing owner.
    Xml {
        aliases: Vec<ToolNameAlias>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolNameAlias {
    pub client_name: String,
    pub wire_name: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CompatProfileSpec {
    pub protocol: Option<Cow<'static, str>>,
    pub model_id: Option<Cow<'static, str>>,
    pub unsupported_request_paths: Vec<CompatPath>,
    pub field_renames: Vec<FieldRename>,
    pub empty_tools_policy: EmptyToolsPolicy,
    pub system_role_policy: SystemRolePolicy,
    pub tool_transport: ToolTransport,
}
#[derive(Debug, Clone, Default)]
pub struct CompiledCompatProfile {
    spec: CompatProfileSpec,
}
impl CompatProfileSpec {
    pub fn compile(self) -> Result<CompiledCompatProfile, CompatError> {
        for p in &self.unsupported_request_paths {
            p.tokens()?;
        }
        for rename in &self.field_renames {
            rename.from.tokens()?;
            rename.to.tokens()?;
            if let Some(r) = &rename.response {
                r.from.tokens()?;
                r.to.tokens()?;
            }
        }
        Ok(CompiledCompatProfile { spec: self })
    }
}
#[derive(Default)]
pub struct CompatRequestContext<'a> {
    pub provider_id: &'a str,
    pub model_id: &'a str,
    pub protocol: &'a str,
    pub learned_denylist: Option<&'a LearnedCompatDenylist>,
}

pub(crate) fn rename(
    payload: &mut Value,
    from: &CompatPath,
    to: &CompatPath,
) -> Result<(), CompatError> {
    let tokens = from.tokens()?;
    to.tokens()?;
    if from == to || payload.pointer(from.as_str()).is_none() {
        return Ok(());
    }
    if to.as_str().starts_with(&format!("{}/", from.as_str())) {
        return Err(CompatError::InvalidPath(to.as_str().into()));
    }
    if payload.pointer(to.as_str()).is_some() {
        return Err(CompatError::RenameConflict(to.as_str().into()));
    }
    let (parent, leaf) = to.as_str().rsplit_once('/').unwrap();
    if !payload.pointer(parent).is_some_and(Value::is_object) {
        return Err(CompatError::InvalidPath(to.as_str().into()));
    }
    // Move the value; never copy business payloads for diagnostics.
    let (src_parent, _) = from.as_str().rsplit_once('/').unwrap();
    let Some(source) = payload
        .pointer_mut(src_parent)
        .and_then(Value::as_object_mut)
    else {
        return Err(CompatError::InvalidPath(from.as_str().into()));
    };
    let value = source.remove(tokens.last().unwrap()).unwrap();
    let key = leaf.replace("~1", "/").replace("~0", "~");
    payload
        .pointer_mut(parent)
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert(key, value);
    Ok(())
}

pub fn apply_request_compat(
    payload: &mut Value,
    profile: &CompiledCompatProfile,
    context: &CompatRequestContext<'_>,
) -> Result<CompatRestorePlan, CompatError> {
    let spec = &profile.spec;
    let mut plan = CompatRestorePlan::default();
    if spec
        .protocol
        .as_deref()
        .is_some_and(|p| p != context.protocol)
        || spec
            .model_id
            .as_deref()
            .is_some_and(|m| m != context.model_id)
    {
        return Ok(plan);
    }
    // @table:decisions object=CompatSystemRoleMap module=provider-compat-core
    const ROLE_RULES: &[(SystemRolePolicy, &str, &str)] = &[
        (SystemRolePolicy::SystemToDeveloper, "system", "developer"),
        (SystemRolePolicy::DeveloperToSystem, "developer", "system"),
    ];
    for key in ["messages", "input"] {
        if let Some(messages) = payload.get_mut(key).and_then(Value::as_array_mut) {
            for message in messages {
                let role = message.get("role").and_then(Value::as_str);
                if let Some((_, _, replacement)) =
                    routecodex_v3_fsm::select(ROLE_RULES, |(policy, from, _)| {
                        *policy == spec.system_role_policy && role == Some(*from)
                    })
                {
                    message["role"] = (*replacement).into();
                }
            }
        }
    }
    match &spec.tool_transport {
        ToolTransport::Native => {}
        ToolTransport::Namespace => {
            let registry = crate::namespace_identity::NamespaceToolIdentityRegistry::from_request(
                payload,
                context.protocol,
            )
            .map_err(CompatError::Transport)?;
            registry
                .project_request(payload, context.protocol)
                .map_err(CompatError::Transport)?;
            plan.namespace_aliases = registry.restore_aliases();
        }
        ToolTransport::CustomFunction => {
            if !payload.is_object() {
                return Err(CompatError::Transport("request_object_required".into()));
            }
            let binding = crate::compile_custom_tool_function_binding(payload);
            let result = crate::custom_tool_function::apply_request_compat_with_binding(
                std::mem::take(payload),
                &binding,
            )
            .map_err(CompatError::Transport)?;
            *payload = result;
            plan.set_custom_binding(binding);
        }
        ToolTransport::Xml { aliases } => {
            crate::restore::map_tool_names(payload, aliases, false);
            plan.xml_aliases = aliases.clone();
        }
    }
    if matches!(spec.empty_tools_policy, EmptyToolsPolicy::Remove)
        && payload
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        payload.as_object_mut().unwrap().remove("tools");
    }
    for r in &spec.field_renames {
        rename(payload, &r.from, &r.to)?;
        if let Some(response) = &r.response {
            plan.response_fields.push(response.clone());
        }
    }
    for path in &spec.unsupported_request_paths {
        path.remove(payload);
    }
    if let Some(cache) = context.learned_denylist {
        cache.apply(context.provider_id, context.model_id, payload);
    }
    Ok(plan)
}
