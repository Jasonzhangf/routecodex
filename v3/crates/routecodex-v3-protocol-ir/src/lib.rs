//! Protocol-neutral typed IR, unified conversion engine and protocol adapter registry.
//!
//! This crate is the phase-one foundation for the RouteCodex V3 protocol conversion
//! architecture. It owns the canonical typed model and table engine only; runtime
//! routing, transport, provider compatibility policy and control state stay outside.

pub mod anthropic_codec;
pub mod anthropic_codec_tool_projection;
pub mod anthropic_request_field_projection;
pub mod anthropic_response_outbound;
pub mod anthropic_stopped_delta;
pub mod anthropic_stream;
pub mod chat_process_resp;
pub mod chip_registry;
pub mod client_sse_outbound;
pub mod diagnostics;
#[rustfmt::skip]
pub mod engine;
pub mod gemini_client_response;
pub mod gemini_request_inbound;
pub mod gemini_request_outbound;
pub mod gemini_response_inbound;
pub mod gemini_stream;
pub mod gemini_terminal_semantics;
pub mod hooks;
pub mod model;
pub mod openai_chat_request_outbound;
pub mod openai_chat_response_outbound;
pub mod openai_chat_validation;
pub mod outbound_projection;
pub mod projection_drop_log;
pub mod protocol_json_normalize;
pub mod protocol_maps;
pub mod provider_business_content;
pub mod provider_req_compat_06_content_layout;
pub mod provider_req_compat_06_deepseek;
pub mod provider_req_compat_06_glm;
pub mod provider_req_compat_06_image_placeholder;
pub mod provider_req_compat_06_output_cap;
pub mod provider_req_compat_06_reasoning_effort;
pub mod provider_request_dry_run;
pub mod provider_responses_classifier;
pub mod provider_sse_classifier;
pub mod provider_sse_json_codec;
pub mod provider_sse_outcome;
pub mod relay_provider_sse;
pub mod request_inbound_normalize;
pub mod request_outbound_dispatch;
pub mod response_inbound_normalize;
pub mod sse_object_pipeline;
pub mod sse_trees;
pub mod tool_markup;
pub mod tool_thinking_fields;

extern crate self as routecodex_v3_protocol_ir;

pub trait SseObservationErrorSink {
    fn record_observation_error(&self, message: &str) -> Result<(), String>;
}
pub mod registry;
pub mod request_outbound_chat_extension;
pub mod request_outbound_mcp_names;
pub mod request_outbound_metadata;
pub mod request_outbound_tool_projection;
pub mod responses_input_items;
pub mod responses_request_inbound;
pub mod responses_request_outbound;
pub mod responses_response_inbound;
pub mod responses_response_outbound;
pub mod schema;
pub mod stream_accumulator;
pub mod tables;
pub mod types;
pub mod usage_normalization;
pub mod wire;

// Direct protocol path owners moved out of runtime codecs/SSE glue.
pub mod direct_request_key_hooks;
pub mod direct_response_compat;
pub mod direct_sse;
pub mod direct_thinking_compat;

pub use diagnostics::{ConversionDiagnostic, DiagnosticKind, ProtocolIrError};
pub use engine::{DecodeOutcome, EncodeOutcome, EngineStats, ProtocolIrEngine};
pub use hooks::{HookRegistry, SharedHook};
pub use model::{
    CanonicalRequest, CanonicalResponse, CanonicalStreamEvent, ContentPart, ContentPartKind,
    FinishReason, Item, Message, Reasoning, ReasoningConfig, ResponseFormat, ResponseStatus, Role,
    Sampling, StreamEvent, ToolCall, ToolChoice, ToolChoiceMode, ToolDeclaration, ToolKind,
    ToolResult, Usage,
};
pub use registry::ProtocolRegistry;
pub use stream_accumulator::{StreamAccumulator, StreamAccumulatorError};
pub use types::{Direction, NodeKind, ProtocolId};
pub use wire::{Extensions, WireObject};
