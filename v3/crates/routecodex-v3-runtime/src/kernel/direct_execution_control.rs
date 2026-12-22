use super::{runtime_source, V3Config05ManifestPublished, V3RequestExecutionControl};
use crate::refill_history::{V3RefillHistory, V3RefillScope};
use std::sync::{Arc, OnceLock};

/// One attempt only. The successful attempt publishes its source associations
/// to the request after the response has passed governance.
#[derive(Clone)]
pub(crate) struct DirectRefillCapture {
    identity: routecodex_v3_target::V3ActiveKeyIdentity,
    scope: V3RefillScope,
    history: Arc<OnceLock<V3RefillHistory>>,
}

impl std::fmt::Debug for DirectRefillCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectRefillCapture(<opaque>)")
    }
}

impl DirectRefillCapture {
    pub(super) fn new(
        identity: routecodex_v3_target::V3ActiveKeyIdentity,
        scope: V3RefillScope,
    ) -> Self {
        Self {
            identity,
            scope,
            history: Arc::default(),
        }
    }

    pub(super) fn capture(&self, source: &serde_json::Value) {
        self.history
            .get_or_init(|| V3RefillHistory::capture(self.identity.clone(), source, self.scope));
    }

    pub(super) fn publish(
        &self,
        control: &V3RequestExecutionControl,
        input_len: usize,
    ) -> Result<(), &'static str> {
        if let Some(history) = self.history.get().filter(|history| !history.is_empty()) {
            control
                .direct_refill_history
                .lock()
                .map_err(|_| "Direct refill history unavailable")?
                .push((input_len, history.clone()));
        }
        Ok(())
    }
}

pub(super) fn resolve_v3_direct_request_execution_control(
    control: Option<V3RequestExecutionControl>,
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
) -> crate::shared_parts::V3DirectSourceResult<V3RequestExecutionControl> {
    match control {
        Some(control) => Ok(control),
        None => V3RequestExecutionControl::from_manifest(manifest, server_id)
            .map_err(|error| runtime_source("V3ExecutionAttemptBudget", error)),
    }
}

#[cfg(test)]
#[test]
fn direct_refill_restores_each_source_turn_only_in_the_selected_transport_copy() {
    use serde_json::json;
    let identity = routecodex_v3_target::V3ActiveKeyIdentity {
        provider_id: "upstream".into(),
        auth_alias: "key".into(),
        interface_id: "responses".into(),
        model_id: "gpt-test".into(),
    };
    let scope = V3RefillScope::Direct {
        retain_request_cipher: true,
    };
    let control = V3RequestExecutionControl::for_isolated_tests();
    let first = DirectRefillCapture::new(identity.clone(), scope);
    first.capture(&json!({"output":[
        {"type":"reasoning","id":"r1","encrypted_content":"opaque1"},
        {"type":"message","role":"assistant"}
    ]}));
    first.publish(&control, 1).unwrap();
    let second = DirectRefillCapture::new(identity.clone(), scope);
    second.capture(&json!({"output":[
        {"type":"reasoning","id":"r2","content":"kept","encrypted_content":"opaque2"},
        {"type":"reasoning","id":"r3","encrypted_content":"opaque3"}
    ]}));
    second.publish(&control, 3).unwrap();
    let clean = json!({"input":[
        {"role":"user"}, {"role":"assistant"}, {"role":"user"},
        {"type":"reasoning","id":"r2","content":"kept"}, {"role":"user"}
    ]});
    let hook_registry = crate::hooks::register_responses_direct_hooks();
    let mut wire = clean.clone();
    hook_registry
        .restore_direct_refill_history(&mut wire, &control, &identity, scope)
        .unwrap();
    assert_eq!(wire["input"].as_array().unwrap().len(), 7);
    assert_eq!(wire["input"][1]["encrypted_content"], "opaque1");
    assert_eq!(wire["input"][4]["content"], "kept");
    assert_eq!(wire["input"][4]["encrypted_content"], "opaque2");
    assert_eq!(wire["input"][5]["encrypted_content"], "opaque3");
    let mut changed = clean.clone();
    let other = routecodex_v3_target::V3ActiveKeyIdentity {
        auth_alias: "other".into(),
        ..identity
    };
    hook_registry
        .restore_direct_refill_history(&mut changed, &control, &other, scope)
        .unwrap();
    assert_eq!(changed, clean);
}
