use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Non-Chat protocol extensions carried losslessly across Inbound -> Outbound
/// without filtering or semantic rewriting.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProtocolExtensions {
    pub fields: Map<String, Value>,
}

/// Lossless data-plane envelope. Inbound produces it; only Chat Process
/// (Relay) or registered Direct hooks may mutate it (`&mut LosslessEnvelope`);
/// Outbound borrows it immutably to project the target wire payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LosslessEnvelope<CanonicalChat = Value, Ext = ProtocolExtensions> {
    pub canonical: CanonicalChat,
    pub extensions: Ext,
}

impl<CanonicalChat, Ext> LosslessEnvelope<CanonicalChat, Ext> {
    pub fn new(canonical: CanonicalChat, extensions: Ext) -> Self {
        Self {
            canonical,
            extensions,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedInboundError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmappedFieldWarning {
    pub field_name: String,
    pub target_protocol: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledAllowlistSpec {
    pub target_protocol: String,
    pub allowed_fields: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderWirePayload {
    pub body: Map<String, Value>,
}

pub trait InboundCodecOperator {
    fn normalize(
        &self,
        raw: Value,
    ) -> Result<LosslessEnvelope<Value, ProtocolExtensions>, TypedInboundError>;
}

pub trait ChatProcessReqOperator {
    fn process_request(&self, envelope: &mut LosslessEnvelope<Value, ProtocolExtensions>);
}

pub trait ChatProcessRespOperator {
    fn process_response(&self, envelope: &mut LosslessEnvelope<Value, ProtocolExtensions>);
}

pub trait DirectHookOperator {
    fn apply_direct(&self, envelope: &mut LosslessEnvelope<Value, ProtocolExtensions>);
}

pub struct OutboundProjectOperator;

impl OutboundProjectOperator {
    /// Mechanically project canonical + extensions into target wire payload
    /// using the compiled allowlist. Any valid business field absent from the
    /// allowlist produces a scoped `UnmappedFieldWarning` and is omitted from
    /// wire without failing or triggering provider reselection.
    pub fn project(
        envelope: &LosslessEnvelope<Value, ProtocolExtensions>,
        spec: &CompiledAllowlistSpec,
    ) -> (ProviderWirePayload, Vec<UnmappedFieldWarning>) {
        let mut body = Map::new();
        let mut warnings = Vec::new();

        if let Some(canonical_obj) = envelope.canonical.as_object() {
            for (k, v) in canonical_obj {
                if routecodex_v3_config::table_fsm::member(&spec.allowed_fields, k) {
                    body.insert(k.clone(), v.clone());
                } else {
                    warnings.push(UnmappedFieldWarning {
                        field_name: k.clone(),
                        target_protocol: spec.target_protocol.clone(),
                        reason: "absent_from_target_allowlist".to_string(),
                    });
                }
            }
        }

        for (k, v) in &envelope.extensions.fields {
            if routecodex_v3_config::table_fsm::member(&spec.allowed_fields, k) {
                body.entry(k.clone()).or_insert_with(|| v.clone());
            } else {
                warnings.push(UnmappedFieldWarning {
                    field_name: k.clone(),
                    target_protocol: spec.target_protocol.clone(),
                    reason: "absent_from_target_allowlist".to_string(),
                });
            }
        }

        (ProviderWirePayload { body }, warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn outbound_project_emits_warning_and_omits_unmapped_without_abort() {
        let mut canonical = Map::new();
        canonical.insert("model".to_string(), json!("gpt-5.5"));
        canonical.insert(
            "messages".to_string(),
            json!([{"role": "user", "content": "hi"}]),
        );
        canonical.insert("custom_business_hint".to_string(), json!("keep-going"));

        let mut ext = ProtocolExtensions::default();
        ext.fields
            .insert("metadata".to_string(), json!({"trace": "1"}));

        let envelope = LosslessEnvelope::new(Value::Object(canonical), ext);
        let spec = CompiledAllowlistSpec {
            target_protocol: "openai_chat".to_string(),
            allowed_fields: BTreeSet::from(["model".to_string(), "messages".to_string()]),
        };

        let (wire, warnings) = OutboundProjectOperator::project(&envelope, &spec);
        assert_eq!(wire.body.get("model"), Some(&json!("gpt-5.5")));
        assert!(wire.body.contains_key("messages"));
        assert!(!wire.body.contains_key("custom_business_hint"));
        assert!(!wire.body.contains_key("metadata"));
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0].field_name, "custom_business_hint");
        assert_eq!(warnings[1].field_name, "metadata");
    }
}
