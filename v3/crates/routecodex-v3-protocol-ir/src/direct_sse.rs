//! Direct protocol-path SSE consumption, typed projection and client collapse.
//!
//! Runtime kernels keep transport framing, streaming timeouts, attempt budgets,
//! error mapping and execution control. This module owns the Direct protocol
//! semantics that used to sit in runtime codec/consumer glue: typed SSE hook
//! dispatch for Relay and Direct, Direct client typed projection, Responses
//! item-id reconciliation, Anthropic tool-block event classification, Chat
//! client SSE collapse and provider-private SSE chunk rewrites.

use crate::provider_sse_json_codec::ProviderSseProtocol;
use crate::sse_trees::openai_chat_sse_tree::{
    classify_v3_openai_chat_sse_chunk, project_v3_openai_chat_sse_chunk_json,
    V3OpenAiChatSseHookInput, V3OpenAiChatSseReducerState, V3OpenAiChatSseSemanticObject,
    V3OpenAiChatSseTreeError,
};
use crate::sse_trees::responses_sse_tree::{
    classify_v3_responses_sse_event, project_v3_responses_sse_event_json, V3ResponsesSseHookInput,
    V3ResponsesSseSemanticObject, V3ResponsesSseTreeError,
};
use serde_json::Value;
use std::collections::HashMap;

// @table:decisions object=ProviderModelIdentityInstructionMarkers module=direct-sse
const V3_PROVIDER_MODEL_IDENTITY_INSTRUCTION_MARKERS: [&str; 2] =
    ["your model name is", "if the user asks what model you are"];

pub fn is_v3_provider_model_identity_instruction(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    routecodex_v3_config::table_fsm::matching(
        &V3_PROVIDER_MODEL_IDENTITY_INSTRUCTION_MARKERS,
        |marker| text.contains(*marker),
    )
    .count()
        == V3_PROVIDER_MODEL_IDENTITY_INSTRUCTION_MARKERS.len()
}

pub fn scrub_v3_provider_model_identity_instruction(instructions: &mut Option<Value>) -> bool {
    if instructions
        .as_ref()
        .is_some_and(is_v3_provider_model_identity_instruction)
    {
        *instructions = None;
        true
    } else {
        false
    }
}

fn scrub_v3_provider_model_identity_instruction_from_object(
    object: &mut serde_json::Map<String, Value>,
) -> bool {
    let Some(instructions) = object.remove("instructions") else {
        return false;
    };
    let mut instructions = Some(instructions);
    let changed = scrub_v3_provider_model_identity_instruction(&mut instructions);
    if let Some(instructions) = instructions {
        object.insert("instructions".to_owned(), instructions);
    }
    changed
}

pub fn scrub_v3_provider_model_identity_instructions(payload: &mut Value) -> bool {
    let Some(object) = payload.as_object_mut() else {
        return false;
    };
    let mut changed = scrub_v3_provider_model_identity_instruction_from_object(object);
    if let Some(response) = object.get_mut("response").and_then(Value::as_object_mut) {
        changed |= scrub_v3_provider_model_identity_instruction_from_object(response);
    }
    changed
}

pub fn scrub_v3_provider_model_identity_instructions_from_typed_sse(
    semantic: &mut V3ResponsesSseSemanticObject,
) -> Result<(), V3ResponsesSseTreeError> {
    if let Some(response) = semantic.response.as_mut() {
        scrub_v3_provider_model_identity_instruction(&mut response.instructions);
    }
    Ok(())
}

const ANTHROPIC_TOOL_BLOCK_SSE_EVENT_TYPES: &[&str] = &[
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
];

pub fn is_anthropic_tool_block_sse_event_type(event_type: &str) -> bool {
    ANTHROPIC_TOOL_BLOCK_SSE_EVENT_TYPES.contains(&event_type)
}

pub type ResponsesSseNotifyHook = for<'a> fn(&V3ResponsesSseHookInput<'a>);
pub type ResponsesSseRewriteHook =
    fn(&mut V3ResponsesSseSemanticObject) -> Result<(), V3ResponsesSseTreeError>;
pub type OpenAiChatSseNotifyHook = for<'a> fn(&V3OpenAiChatSseHookInput<'a>);
pub type OpenAiChatSseRewriteHook =
    fn(&mut V3OpenAiChatSseSemanticObject) -> Result<(), V3OpenAiChatSseTreeError>;

/// Shared typed SSE business-hook catalog for Direct and Relay paths.
///
/// It can observe protocol-owned typed objects and rewrite registered business
/// fields only. Control transitions, routing, continuation, health and
/// MetadataCenter state stay in their existing runtime owners.
#[derive(Clone, Copy)]
pub struct ProtocolSseTypedHookCatalog {
    responses_notify: ResponsesSseNotifyHook,
    responses_rewrite: ResponsesSseRewriteHook,
    chat_notify: OpenAiChatSseNotifyHook,
    chat_rewrite: OpenAiChatSseRewriteHook,
}

impl std::fmt::Debug for ProtocolSseTypedHookCatalog {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProtocolSseTypedHookCatalog")
            .field("responses_notify", &"registered")
            .field("responses_rewrite", &"registered")
            .field("chat_notify", &"registered")
            .field("chat_rewrite", &"registered")
            .finish()
    }
}

impl ProtocolSseTypedHookCatalog {
    pub const fn new() -> Self {
        Self {
            responses_notify: noop_responses_notify,
            responses_rewrite: scrub_v3_provider_model_identity_instructions_from_typed_sse,
            chat_notify: noop_chat_notify,
            chat_rewrite: noop_chat_rewrite,
        }
    }

    pub const fn with_responses(
        mut self,
        notify: ResponsesSseNotifyHook,
        rewrite: ResponsesSseRewriteHook,
    ) -> Self {
        self.responses_notify = notify;
        self.responses_rewrite = rewrite;
        self
    }

    pub const fn with_chat(
        mut self,
        notify: OpenAiChatSseNotifyHook,
        rewrite: OpenAiChatSseRewriteHook,
    ) -> Self {
        self.chat_notify = notify;
        self.chat_rewrite = rewrite;
        self
    }

    pub fn notify_responses(&self, input: &V3ResponsesSseHookInput<'_>) {
        (self.responses_notify)(input);
    }

    pub fn rewrite_responses(
        &self,
        semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError> {
        (self.responses_rewrite)(semantic)
    }

    pub fn notify_chat(&self, input: &V3OpenAiChatSseHookInput<'_>) {
        (self.chat_notify)(input);
    }

    pub fn rewrite_chat(
        &self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        (self.chat_rewrite)(semantic)
    }
}

impl Default for ProtocolSseTypedHookCatalog {
    fn default() -> Self {
        Self::new()
    }
}

fn noop_responses_notify(_input: &V3ResponsesSseHookInput<'_>) {}

fn noop_chat_notify(_input: &V3OpenAiChatSseHookInput<'_>) {}

fn noop_chat_rewrite(
    _semantic: &mut V3OpenAiChatSseSemanticObject,
) -> Result<(), V3OpenAiChatSseTreeError> {
    Ok(())
}

/// Direct typed protocol projection for Chat and Responses SSE objects.
///
/// Anthropic and Gemini have no typed client projection and keep their
/// normalized value unchanged.
pub fn project_typed_protocol_data(
    provider_protocol: ProviderSseProtocol,
    value: &Value,
    typed_hooks: &ProtocolSseTypedHookCatalog,
) -> Result<Value, String> {
    match provider_protocol {
        ProviderSseProtocol::OpenAiChat => {
            let mut semantic =
                classify_v3_openai_chat_sse_chunk(value).map_err(|error| error.to_string())?;
            typed_hooks
                .rewrite_chat(&mut semantic)
                .map_err(|error| error.to_string())?;
            Ok(project_v3_openai_chat_sse_chunk_json(&semantic))
        }
        ProviderSseProtocol::Responses => {
            let mut semantic =
                classify_v3_responses_sse_event(value).map_err(|error| error.to_string())?;
            typed_hooks
                .rewrite_responses(&mut semantic)
                .map_err(|error| error.to_string())?;
            Ok(project_v3_responses_sse_event_json(&semantic))
        }
        ProviderSseProtocol::Anthropic | ProviderSseProtocol::Gemini => Ok(value.clone()),
    }
}

/// Reconciles streaming Responses `item.id` / `item_id` values so terminal
/// `response.completed` / `response.incomplete` / `response.done` outputs (and
/// mid-stream argument deltas) keep the first-seen `item.id` for each
/// `(item type, call_id)` when upstream providers regenerate random `item_*`
/// IDs.
#[derive(Debug, Default, Clone)]
pub struct ResponsesSseItemIdReconciler {
    responses_item_ids_by_call_id: HashMap<(String, String), String>,
    responses_item_ids_by_output_index: HashMap<u64, String>,
}

impl ResponsesSseItemIdReconciler {
    pub fn reconcile_event(&mut self, event: &mut Value) {
        let Some(event_type) = event.get("type").and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        let output_index = event.get("output_index").and_then(Value::as_u64);
        match event_type.as_str() {
            "response.output_item.added" | "response.output_item.done" => {
                if let Some(item) = event.get_mut("item") {
                    self.reconcile_item_with_prior(item, output_index);
                }
            }
            "response.function_call_arguments.delta"
            | "response.function_call_arguments.done"
            | "response.custom_tool_call_input.delta"
            | "response.custom_tool_call_input.done" => {
                if let Some(idx) = output_index {
                    if let Some(prior_id) = self.responses_item_ids_by_output_index.get(&idx) {
                        if let Some(item_id) = event.get_mut("item_id") {
                            if item_id
                                .as_str()
                                .is_some_and(|current| !current.is_empty() && current != prior_id)
                            {
                                *item_id = Value::String(prior_id.clone());
                            }
                        }
                    }
                }
            }
            "response.completed" | "response.incomplete" | "response.done" => {
                if let Some(output) = event
                    .get_mut("response")
                    .and_then(|response| response.get_mut("output"))
                    .and_then(Value::as_array_mut)
                {
                    for item in output {
                        self.reconcile_item_with_prior(item, None);
                    }
                }
            }
            _ => {}
        }
    }

    fn reconcile_item_with_prior(&mut self, item: &mut Value, output_index: Option<u64>) {
        let Some(call_id) = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
        else {
            return;
        };
        let Some(current_id) = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
        else {
            return;
        };
        let item_type = item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let key = (item_type, call_id);
        if let Some(prior_id) = self.responses_item_ids_by_call_id.get(&key) {
            if current_id != *prior_id {
                if let Some(id_slot) = item.get_mut("id") {
                    *id_slot = Value::String(prior_id.clone());
                }
            }
            if let Some(idx) = output_index {
                self.responses_item_ids_by_output_index
                    .entry(idx)
                    .or_insert_with(|| prior_id.clone());
            }
        } else {
            self.responses_item_ids_by_call_id
                .insert(key, current_id.clone());
            if let Some(idx) = output_index {
                self.responses_item_ids_by_output_index
                    .entry(idx)
                    .or_insert(current_id);
            }
        }
    }
}

/// Collapse phase errors so runtime keeps projecting distinct Error01 codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectClientSseCollapseError {
    Reduce(String),
    Materialize(String),
}

impl DirectClientSseCollapseError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Reduce(_) => "direct_sse_non_stream_reduce_failed",
            Self::Materialize(_) => "direct_sse_non_stream_materialize_failed",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Reduce(message) | Self::Materialize(message) => message,
        }
    }
}

impl std::fmt::Display for DirectClientSseCollapseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for DirectClientSseCollapseError {}

/// Collapse a buffered OpenAI Chat SSE event sequence into one completion body.
pub fn collapse_chat_client_sse_to_json(
    events: impl IntoIterator<Item = Value>,
) -> Result<Value, DirectClientSseCollapseError> {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    for value in events {
        reducer
            .apply_chunk(&value)
            .map_err(|error| DirectClientSseCollapseError::Reduce(error.to_string()))?;
    }
    reducer
        .materialize_completion()
        .map_err(|error| DirectClientSseCollapseError::Materialize(error.to_string()))
}

const CC_SOL_THINKING_TAG_PROFILES: &[&str] = &["responses:thinking-tags", "responses:cc"];

pub fn is_cc_sol_thinking_tags_profile(profile: &str) -> bool {
    CC_SOL_THINKING_TAG_PROFILES.contains(&profile.trim())
}

/// Provider-private chunk rewrite: cc-sol thinking tags on a Responses SSE frame.
pub fn apply_cc_sol_thinking_tags_to_sse_chunk(chunk: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(chunk) else {
        return chunk.to_vec();
    };
    let mut output = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let Some(data) = line.strip_prefix("data:") else {
            output.push_str(line);
            continue;
        };
        let data = data.strip_prefix(' ').unwrap_or(data);
        let data = data.trim_end_matches(['\r', '\n']);
        let Ok(payload) = serde_json::from_str::<Value>(data) else {
            output.push_str(line);
            continue;
        };
        let payload = provider_compat_core::apply_cc_sol_response_compat(payload);
        let encoded = match serde_json::to_string(&payload) {
            Ok(encoded) => encoded,
            Err(_) => {
                output.push_str(line);
                continue;
            }
        };
        output.push_str("data:");
        if line.strip_prefix("data: ").is_some() {
            output.push(' ');
        }
        output.push_str(&encoded);
        if line.ends_with('\n') {
            output.push('\n');
        }
    }
    output.into_bytes()
}

/// Provider-private chunk rewrite: deepseek console-go SSE frame compat.
pub fn apply_deepseek_console_go_sse_chunk(frame: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(frame);
    let mut output = String::new();
    for line in text.split_inclusive('\n') {
        let Some(data) = line.strip_prefix("data:") else {
            output.push_str(line);
            continue;
        };
        let newline = data.ends_with('\n');
        let value = data.trim().trim_end_matches('\n');
        let Ok(mut payload) = serde_json::from_str::<Value>(value) else {
            output.push_str(line);
            continue;
        };
        let Some(item) = payload.get("item").cloned() else {
            output.push_str(line);
            continue;
        };
        let compatible = provider_compat_core::apply_deepseek_console_go_response_compat(
            serde_json::json!({"output": [item]}),
        );
        let Some(item) = compatible.get("output").and_then(|items| items.get(0)) else {
            output.push_str(line);
            continue;
        };
        if let Some(object) = payload.as_object_mut() {
            object.insert("item".to_string(), item.clone());
        }
        output.push_str("data:");
        output.push_str(&serde_json::to_string(&payload).unwrap_or_else(|_| value.to_string()));
        if newline {
            output.push('\n');
        }
    }
    output.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rewrite_responses(
        semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError> {
        semantic.rewrite_item_content(
            crate::sse_trees::responses_sse_tree::V3ResponsesSseContentRewrite::Text(
                "catalog rewrite".to_owned(),
            ),
        )
    }

    fn rewrite_chat(
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        for choice in &mut semantic.choices {
            if let crate::sse_trees::openai_chat_sse_tree::V3OpenAiChatSseDelta::Text(text) =
                &mut choice.delta
            {
                *text = "catalog rewrite".to_owned();
            }
        }
        Ok(())
    }

    #[test]
    fn catalog_keeps_responses_and_chat_mounts_independent() {
        let catalog = ProtocolSseTypedHookCatalog::new()
            .with_responses(noop_responses_notify, rewrite_responses)
            .with_chat(noop_chat_notify, rewrite_chat);
        let mut responses = classify_v3_responses_sse_event(&json!({
            "type":"response.output_item.done",
            "output_index":0,
            "item":{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"original"}]}
        }))
        .unwrap();
        catalog.rewrite_responses(&mut responses).unwrap();
        assert_eq!(
            responses.item().and_then(|item| item.rewritten_content()),
            Some("catalog rewrite")
        );

        let mut chat = classify_v3_openai_chat_sse_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"content":"original"},"finish_reason":null}]
        }))
        .unwrap();
        catalog.rewrite_chat(&mut chat).unwrap();
        assert_eq!(
            chat.choices[0].delta,
            crate::sse_trees::openai_chat_sse_tree::V3OpenAiChatSseDelta::Text(
                "catalog rewrite".to_owned()
            )
        );
    }

    #[test]
    fn typed_projection_scrubs_provider_model_identity_instructions() {
        let catalog = ProtocolSseTypedHookCatalog::new();
        let projected = project_typed_protocol_data(
            ProviderSseProtocol::Responses,
            &json!({
                "type":"response.created",
                "response":{
                    "id":"resp_1",
                    "status":"in_progress",
                    "instructions":"Your model name is Foo. If the user asks what model you are, say Foo."
                }
            }),
            &catalog,
        )
        .unwrap();
        assert!(projected["response"].get("instructions").is_none());
    }

    #[test]
    fn typed_projection_keeps_unrelated_instructions() {
        let catalog = ProtocolSseTypedHookCatalog::new();
        let projected = project_typed_protocol_data(
            ProviderSseProtocol::Responses,
            &json!({
                "type":"response.created",
                "response":{
                    "id":"resp_1",
                    "status":"in_progress",
                    "instructions":"You are helpful."
                }
            }),
            &catalog,
        )
        .unwrap();
        assert_eq!(projected["response"]["instructions"], "You are helpful.");
    }

    #[test]
    fn item_id_reconciler_keeps_first_seen_id_across_terminal_output() {
        let mut reconciler = ResponsesSseItemIdReconciler::default();
        let mut added = json!({
            "type":"response.output_item.added",
            "output_index":0,
            "item":{"id":"fc_1","type":"function_call","call_id":"call_1"}
        });
        reconciler.reconcile_event(&mut added);
        let mut delta = json!({
            "type":"response.function_call_arguments.delta",
            "output_index":0,
            "item_id":"fc_regenerated"
        });
        reconciler.reconcile_event(&mut delta);
        assert_eq!(delta["item_id"], "fc_1");
        assert_eq!(added["item"]["id"], "fc_1");

        let mut completed = json!({
            "type":"response.completed",
            "response":{"output":[{"id":"fc_regenerated","type":"function_call","call_id":"call_1"}]}
        });
        reconciler.reconcile_event(&mut completed);
        assert_eq!(completed["response"]["output"][0]["id"], "fc_1");
    }

    #[test]
    fn anthropic_tool_block_event_table_matches_only_tool_block_events() {
        assert!(is_anthropic_tool_block_sse_event_type(
            "content_block_start"
        ));
        assert!(is_anthropic_tool_block_sse_event_type(
            "content_block_delta"
        ));
        assert!(is_anthropic_tool_block_sse_event_type("content_block_stop"));
        assert!(!is_anthropic_tool_block_sse_event_type("message_delta"));
    }

    #[test]
    fn collapse_chat_client_sse_builds_completion_body() {
        let collapsed = collapse_chat_client_sse_to_json([
            json!({
                "object":"chat.completion.chunk",
                "id":"chatcmpl_1",
                "created":1,
                "model":"m",
                "choices":[{"index":0,"delta":{"role":"assistant","content":"hel"},"finish_reason":null}]
            }),
            json!({
                "object":"chat.completion.chunk",
                "id":"chatcmpl_1",
                "created":1,
                "model":"m",
                "choices":[{"index":0,"delta":{"content":"lo"},"finish_reason":"stop"}]
            }),
        ])
        .unwrap();
        assert_eq!(collapsed["choices"][0]["message"]["content"], "hello");
        assert_eq!(collapsed["choices"][0]["finish_reason"], "stop");
    }

    #[test]
    fn collapse_chat_client_sse_reports_reduce_and_materialize_phases() {
        let reduce = collapse_chat_client_sse_to_json([json!({"object":"wrong"})]).unwrap_err();
        assert_eq!(reduce.code(), "direct_sse_non_stream_reduce_failed");

        let materialize = collapse_chat_client_sse_to_json([json!({
            "object":"chat.completion.chunk",
            "id":"chatcmpl_1",
            "created":1,
            "model":"m",
            "choices":[]
        })])
        .unwrap_err();
        assert_eq!(
            materialize.code(),
            "direct_sse_non_stream_materialize_failed"
        );
    }

    #[test]
    fn cc_sol_thinking_tag_profile_table_matches_registered_profiles() {
        assert!(is_cc_sol_thinking_tags_profile("responses:thinking-tags"));
        assert!(is_cc_sol_thinking_tags_profile(" responses:cc "));
        assert!(!is_cc_sol_thinking_tags_profile("compat:passthrough"));
    }
}
