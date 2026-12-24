use super::resp_chat_process_03_governed::{refill_reasoning_positions, V3RefillPlainReasoning};
use super::V3HubReqInbound02Normalized;
use crate::protocol_tables::stage_tables::{run_process_stage_static, stage_tables, V3Stage};
use crate::refill_history::{V3RefillHistory, V3RefillScope};
use routecodex_v3_target::V3TargetCandidate;
use serde_json::Value;

/// Only the refill attempt owns this association. No source payload or cipher
/// is retained in the canonical request shared by other candidates.
#[derive(Debug, Clone)]
pub(crate) struct V3RelayRefillReasoning {
    history: V3RefillHistory,
    plain: Option<V3RefillPlainReasoning>,
    // Source output index -> (absolute assistant ordinal in Chat history, item ordinal).
    positions: std::collections::BTreeMap<usize, (usize, usize)>,
}

impl V3RelayRefillReasoning {
    pub(crate) fn capture(
        protocol: super::V3HubProviderWireProtocol,
        candidate: &V3TargetCandidate,
        source: &Value,
        request: &V3HubReqChatProcess04Governed,
    ) -> Option<Self> {
        if protocol != super::V3HubProviderWireProtocol::Responses {
            return None;
        }
        let history =
            V3RefillHistory::capture(candidate.active_key_identity(), source, V3RefillScope::Chat);
        let positions = refill_reasoning_positions(source, request)?;
        Some(Self {
            history,
            positions,
            plain: None,
        })
    }

    pub(crate) fn finish(
        mut self,
        finalized: &Value,
        request: &V3HubReqChatProcess04Governed,
    ) -> Option<Self> {
        self.plain = V3RefillPlainReasoning::capture(finalized, request);
        (!self.history.is_empty() || self.plain.is_some()).then_some(self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubReqChatProcess04Governed {
    pub(crate) previous: V3HubReqInbound02Normalized,
}

impl V3HubReqChatProcess04Governed {
    pub(crate) fn restore_refill_reasoning(
        &mut self,
        candidate: &V3TargetCandidate,
        saved: &V3RelayRefillReasoning,
    ) -> Result<(), String> {
        if let Some(plain) = &saved.plain {
            plain.restore(self)?;
        }
        let identity = candidate.active_key_identity();
        for (index, item) in saved.history.items(&identity, V3RefillScope::Chat) {
            let (assistant_index, ordinal) = saved.positions[&index];
            self.insert_refill_reasoning(
                assistant_index,
                ordinal,
                serde_json::json!({"id":item["id"]}),
            )?;
        }
        Ok(())
    }

    pub(crate) fn insert_refill_reasoning(
        &mut self,
        assistant_index: usize,
        ordinal: usize,
        item: Value,
    ) -> Result<(), String> {
        use super::responses_openai_codec::RESPONSES_REASONING_ITEMS_EXTENSION;
        let payload = std::sync::Arc::make_mut(&mut self.previous.previous.payload.0);
        let assistant = payload
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .and_then(|messages| {
                messages
                    .iter_mut()
                    .filter(|m| m["role"] == "assistant")
                    .nth(assistant_index)
            })
            .ok_or_else(|| "refill reasoning lost its assistant turn".to_string())?;
        let extension = assistant
            .as_object_mut()
            .expect("assistant has role")
            .entry("routecodex_chat_extension")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| "invalid refill Chat extension".to_string())?;
        let items = extension
            .entry(RESPONSES_REASONING_ITEMS_EXTENSION)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| "invalid refill reasoning associations".to_string())?;
        if items.iter().any(|entry| entry["id"] == item["id"]) {
            return Ok(());
        }
        if ordinal > items.len() {
            return Err("refill reasoning lost an earlier association".to_string());
        }
        items.insert(ordinal, item);
        Ok(())
    }

    /// 治理后的 Chat canonical payload（Req04 治理原地修改 Req02 payload）。
    pub(crate) fn governed_payload(&self) -> &Value {
        self.previous.payload()
    }
}

pub fn build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(
    mut input: V3HubReqInbound02Normalized,
) -> V3HubReqChatProcess04Governed {
    let protocol = input.previous.entry_protocol.protocol_name();
    if stage_tables().is_ok_and(|tables| tables.has_rules(V3Stage::RequestProcess, protocol)) {
        let payload = std::sync::Arc::make_mut(&mut input.previous.payload.0);
        run_process_stage_static(V3Stage::RequestProcess, protocol, payload)
            .expect("request process stage table must execute on canonical request");
    }
    V3HubReqChatProcess04Governed { previous: input }
}
