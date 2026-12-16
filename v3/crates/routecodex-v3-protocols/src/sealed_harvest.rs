//! AppSDK `v0.1.0021` sealed WASM protocol circuits:
//! - `routecodex.v3.protocol.harvest_and_seal` -> `inference-sse-decode-chip@0.2.0`
//! - `routecodex.v3.protocol.wire_encode_sealed` -> `inference-wire-encode-chip@0.1.0`
//!
//! Consumes read-only `.wasm` binaries from `~/.local/share/appsdk/chips/sealed/`
//! with zero duplicate harvest state machine, zero synthetic SSE wrapping for
//! `json_response`, and strict Fail-Closed error propagation.

use crate::sealed_wasm_host::{
    V3SealedWasmBufferPolicy, V3SealedWasmChipInstance, V3SealedWasmError,
};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_sse::{SseField, SseTransportIn03ValidatedFrameStream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
use thiserror::Error;

pub const SEALED_SSE_DECODE_CHIP_ID: &str = "inference-sse-decode-chip";
pub const SEALED_SSE_DECODE_CHIP_VERSION: &str = "0.2.0";
pub const SEALED_WIRE_ENCODE_CHIP_ID: &str = "inference-wire-encode-chip";
pub const SEALED_WIRE_ENCODE_CHIP_VERSION: &str = "0.1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3SealedDecodeProtocol {
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "responses")]
    Responses,
    #[serde(rename = "codex-responses")]
    CodexResponses,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3SealedDecodeErrorMode {
    #[default]
    Structured,
    RefuseCode,
}

fn default_true() -> bool {
    true
}

fn default_chars_per_token_x10() -> u32 {
    35
}

fn default_min_stream_ms() -> u64 {
    250
}

fn default_sse_tail_window() -> usize {
    3
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedSseDecodePolicyTable {
    pub protocol: V3SealedDecodeProtocol,
    #[serde(default)]
    pub transient_error_kinds: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_double_underscore_tool_fallback: bool,
    #[serde(default = "default_chars_per_token_x10")]
    pub chars_per_token_est_x10: u32,
    #[serde(default = "default_min_stream_ms")]
    pub min_stream_ms_for_tps: u64,
    #[serde(default = "default_sse_tail_window")]
    pub sse_tail_window: usize,
    #[serde(default)]
    pub unknown_error_retryable: bool,
    #[serde(default)]
    pub error_mode: V3SealedDecodeErrorMode,
    #[serde(default)]
    pub preserve_chunk_boundaries: bool,
}

impl V3SealedSseDecodePolicyTable {
    pub fn for_protocol(protocol: V3SealedDecodeProtocol) -> Self {
        Self {
            protocol,
            transient_error_kinds: vec![
                "overloaded_error".to_string(),
                "rate_limit_error".to_string(),
                "server_error".to_string(),
            ],
            allow_double_underscore_tool_fallback: true,
            chars_per_token_est_x10: 35,
            min_stream_ms_for_tps: 250,
            sse_tail_window: 3,
            unknown_error_retryable: false,
            error_mode: V3SealedDecodeErrorMode::Structured,
            preserve_chunk_boundaries: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedSseDecodeRequest {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sse_data_lines: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_response: Option<Value>,
    #[serde(default)]
    pub wire_to_internal_tools: BTreeMap<String, String>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_chunk_boundaries: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3SealedDecodedToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3SealedDecodedUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3SealedDecodedTiming {
    pub model: String,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_per_sec: Option<f64>,
    pub estimated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_hit_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3SealedDecodedStepOutput {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<V3SealedDecodedToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<V3SealedDecodedUsage>,
    pub timing: V3SealedDecodedTiming,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_chunks: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_chunks: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3SealedDecodedErrorDetail {
    pub error_code: String,
    pub retryable: bool,
    pub message: String,
    #[serde(default)]
    pub sse_tail: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum V3SealedDecodeOutcome {
    Ok(V3SealedDecodedStepOutput),
    Error(V3SealedDecodedErrorDetail),
}

#[derive(Debug, Clone, PartialEq)]
pub enum V3ProtocolHarvestPayload {
    ValidatedSseFrames(Vec<SseTransportIn03ValidatedFrameStream>),
    SseDataLines(Vec<String>),
    DirectJsonResponse(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3ProtocolHarvestInput {
    pub model: String,
    pub payload: V3ProtocolHarvestPayload,
    pub wire_to_internal_tools: BTreeMap<String, String>,
    pub duration_ms: u64,
    pub first_token_ms: Option<u64>,
    pub preserve_chunk_boundaries: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HarvestedStepEnvelope {
    pub protocol: V3SealedDecodeProtocol,
    pub step: V3SealedDecodedStepOutput,
    pub zero_page_growth: bool,
    pub eval_elapsed_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum V3ProtocolHarvestError {
    #[error("transport frame contained invalid UTF-8 bytes")]
    InvalidFrameUtf8,
    #[error(transparent)]
    WasmHost(#[from] V3SealedWasmError),
    #[error("sealed decode outcome JSON parse failure: {0}")]
    OutcomeDeserialize(String),
    #[error("upstream structured failure [{error_code}] retryable={retryable}: {message}")]
    UpstreamStructured {
        error_code: String,
        retryable: bool,
        message: String,
        sse_tail: Vec<String>,
        upstream_kind: Option<String>,
    },
}

struct PreparedDecodeRequestPort(V3SealedSseDecodeRequest);
struct RawDecodedOutcomePort {
    outcome: V3SealedDecodeOutcome,
    zero_page_growth: bool,
    elapsed_ns: u64,
}

fn resident_decode_pool() -> &'static Mutex<HashMap<Vec<u8>, V3SealedWasmChipInstance>> {
    static POOL: OnceLock<Mutex<HashMap<Vec<u8>, V3SealedWasmChipInstance>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn eval_resident_sse_decode(
    policy: &V3SealedSseDecodePolicyTable,
    request: &V3SealedSseDecodeRequest,
) -> Result<RawDecodedOutcomePort, V3ProtocolHarvestError> {
    let table_bytes = serde_json::to_vec(policy)
        .map_err(|error| V3ProtocolHarvestError::OutcomeDeserialize(error.to_string()))?;
    let input_bytes = serde_json::to_vec(request)
        .map_err(|error| V3ProtocolHarvestError::OutcomeDeserialize(error.to_string()))?;
    let mut guard = resident_decode_pool()
        .lock()
        .expect("resident sealed sse decode pool lock");
    if !guard.contains_key(&table_bytes) {
        let instance = V3SealedWasmChipInstance::load_from_sealed_catalog(
            SEALED_SSE_DECODE_CHIP_ID,
            SEALED_SSE_DECODE_CHIP_VERSION,
            &table_bytes,
            V3SealedWasmBufferPolicy::default(),
        )?;
        guard.insert(table_bytes.clone(), instance);
    }
    let instance = guard
        .get_mut(&table_bytes)
        .expect("resident instance just initialized");
    let receipt = instance.eval_bytes(&input_bytes)?;
    let outcome: V3SealedDecodeOutcome = serde_json::from_slice(&receipt.payload)
        .map_err(|error| V3ProtocolHarvestError::OutcomeDeserialize(error.to_string()))?;
    Ok(RawDecodedOutcomePort {
        outcome,
        zero_page_growth: receipt.zero_page_growth(),
        elapsed_ns: receipt.elapsed_ns,
    })
}

fn chip_prepare_harvest_request(
    _cold: &V3SealedSseDecodePolicyTable,
    input: V3ProtocolHarvestInput,
) -> Result<PreparedDecodeRequestPort, String> {
    let (sse_data_lines, json_response) = match input.payload {
        V3ProtocolHarvestPayload::ValidatedSseFrames(frames) => {
            let mut lines = Vec::with_capacity(frames.len());
            for frame in &frames {
                if !frame.frame().raw_utf8_valid() {
                    return Err(V3ProtocolHarvestError::InvalidFrameUtf8.to_string());
                }
                let mut data_parts = Vec::new();
                for field in frame.frame().fields() {
                    match field {
                        SseField::Named { name, value }
                        | SseField::NamedSeparated { name, value }
                            if name == "data" =>
                        {
                            data_parts.push(value.as_str());
                        }
                        _ => {}
                    }
                }
                if data_parts.is_empty() {
                    continue;
                }
                let joined = data_parts.join("\n");
                if joined.trim() == "[DONE]" {
                    continue;
                }
                lines.push(joined);
            }
            (Some(lines), None)
        }
        V3ProtocolHarvestPayload::SseDataLines(lines) => {
            let filtered = lines
                .into_iter()
                .filter(|line| line.trim() != "[DONE]")
                .collect();
            (Some(filtered), None)
        }
        V3ProtocolHarvestPayload::DirectJsonResponse(value) => (None, Some(value)),
    };
    Ok(PreparedDecodeRequestPort(V3SealedSseDecodeRequest {
        model: input.model,
        sse_data_lines,
        json_response,
        wire_to_internal_tools: input.wire_to_internal_tools,
        duration_ms: input.duration_ms,
        first_token_ms: input.first_token_ms,
        preserve_chunk_boundaries: input.preserve_chunk_boundaries,
    }))
}

type HarvestCircuitResult = Result<V3HarvestedStepEnvelope, V3ProtocolHarvestError>;
struct EvaluatedDecodePort(Result<RawDecodedOutcomePort, V3ProtocolHarvestError>);

fn chip_eval_sealed_sse_decode(
    cold: &V3SealedSseDecodePolicyTable,
    PreparedDecodeRequestPort(req): PreparedDecodeRequestPort,
) -> Result<EvaluatedDecodePort, String> {
    Ok(EvaluatedDecodePort(eval_resident_sse_decode(cold, &req)))
}

fn chip_seal_harvested_step(
    cold: &V3SealedSseDecodePolicyTable,
    EvaluatedDecodePort(evaluated): EvaluatedDecodePort,
) -> Result<HarvestCircuitResult, String> {
    let raw = match evaluated {
        Ok(raw) => raw,
        Err(error) => return Ok(Err(error)),
    };
    match raw.outcome {
        V3SealedDecodeOutcome::Ok(step) => Ok(Ok(V3HarvestedStepEnvelope {
            protocol: cold.protocol,
            step,
            zero_page_growth: raw.zero_page_growth,
            eval_elapsed_ns: raw.elapsed_ns,
        })),
        V3SealedDecodeOutcome::Error(detail) => {
            Ok(Err(V3ProtocolHarvestError::UpstreamStructured {
                error_code: detail.error_code,
                retryable: detail.retryable,
                message: detail.message,
                sse_tail: detail.sse_tail,
                upstream_kind: detail.upstream_kind,
            }))
        }
    }
}

#[compile_chips(typed)]
pub fn v3_protocol_harvest_and_seal_circuit(
) -> impl CompositeChip<V3SealedSseDecodePolicyTable, V3ProtocolHarvestInput, HarvestCircuitResult>
{
    StaticChain::bind_chips(
        "routecodex.v3.protocol.harvest_and_seal",
        "protocol-harvest-input",
        "sealed-step-envelope",
        [
            Chip::new(
                "prepare_harvest_request",
                "protocol-harvest-input",
                "prepared-decode-request",
                Effect::Pure,
                chip_prepare_harvest_request,
            ),
            Chip::new(
                "eval_sealed_sse_decode",
                "prepared-decode-request",
                "evaluated-decode-outcome",
                Effect::Read,
                chip_eval_sealed_sse_decode,
            ),
            Chip::new(
                "seal_harvested_step",
                "evaluated-decode-outcome",
                "sealed-step-envelope",
                Effect::Pure,
                chip_seal_harvested_step,
            ),
        ],
    )
}

pub fn run_v3_protocol_harvest_and_seal(
    policy: &V3SealedSseDecodePolicyTable,
    input: V3ProtocolHarvestInput,
) -> Result<V3HarvestedStepEnvelope, V3ProtocolHarvestError> {
    v3_protocol_harvest_and_seal_circuit()
        .run(policy, input)
        .map_err(|message| {
            if message == V3ProtocolHarvestError::InvalidFrameUtf8.to_string() {
                V3ProtocolHarvestError::InvalidFrameUtf8
            } else {
                V3ProtocolHarvestError::OutcomeDeserialize(message)
            }
        })?
}

pub fn v3_protocol_harvest_chain_descriptor() -> Value {
    describe_chip_inspection(&v3_protocol_harvest_and_seal_circuit().inspect())
}

// --- Sealed Wire Encode (`inference-wire-encode-chip@0.1.0`) ----------------

fn default_wire_max_tokens() -> u64 {
    16_384
}

fn default_anthropic_version() -> String {
    "2023-06-01".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3SealedWireProtocol {
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "responses")]
    Responses,
    #[serde(rename = "codex-responses")]
    CodexResponses,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedThinkingBudgetRule {
    pub effort: String,
    pub budget_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedReasoningEffortRule {
    pub effort: String,
    pub wire_effort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedModelPatternRule {
    pub substring_lower: String,
    pub allow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedWireEncodePolicyTable {
    pub protocol: V3SealedWireProtocol,
    #[serde(default)]
    pub default_base_url: String,
    #[serde(default)]
    pub default_instructions: String,
    #[serde(default = "default_wire_max_tokens")]
    pub default_max_tokens: u64,
    #[serde(default = "default_anthropic_version")]
    pub anthropic_version: String,
    #[serde(default)]
    pub static_headers: Vec<(String, String)>,
    #[serde(default)]
    pub session_header_names: Vec<String>,
    #[serde(default)]
    pub sticky_turn_state_header: Option<String>,
    #[serde(default)]
    pub system_split_markers: Vec<String>,
    #[serde(default)]
    pub volatile_prefix_markers: Vec<String>,
    #[serde(default)]
    pub ephemeral_tail_markers: Vec<String>,
    #[serde(default)]
    pub anthropic_thinking_budgets: Vec<V3SealedThinkingBudgetRule>,
    #[serde(default)]
    pub anthropic_thinking_model_patterns: Vec<V3SealedModelPatternRule>,
    #[serde(default)]
    pub responses_reasoning_rules: Vec<V3SealedReasoningEffortRule>,
    #[serde(default)]
    pub responses_reasoning_model_patterns: Vec<V3SealedModelPatternRule>,
    #[serde(default = "default_true")]
    pub encode_wire_tool_names: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum V3SealedWireRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedWireImage {
    pub mime_type: String,
    pub base64_data: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedWireToolCall {
    pub id: String,
    pub name: String,
    pub arguments: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedWireMessage {
    pub role: V3SealedWireRole,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tool_calls: Vec<V3SealedWireToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub images: Vec<V3SealedWireImage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedWireToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedStaticPrefixInput {
    pub stable_header: String,
    #[serde(default)]
    pub dynamic_tail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedWireEncodeRequest {
    #[serde(default)]
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub max_tokens: u64,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub static_prefix: Option<V3SealedStaticPrefixInput>,
    #[serde(default)]
    pub messages: Vec<V3SealedWireMessage>,
    #[serde(default)]
    pub tools: Vec<V3SealedWireToolDef>,
    #[serde(default)]
    pub transient_nudge: Option<String>,
    #[serde(default)]
    pub cache_key: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub previous_response_id: Option<String>,
    #[serde(default)]
    pub turn_state: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub extra_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub extra_params: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct V3SealedEncodedWireEnvelope {
    pub protocol: V3SealedWireProtocol,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub stream: bool,
    pub wire_to_internal_tools: BTreeMap<String, String>,
    pub breakpoint_count: u8,
    pub system_block_count: u8,
}

fn resident_encode_pool() -> &'static Mutex<HashMap<Vec<u8>, V3SealedWasmChipInstance>> {
    static POOL: OnceLock<Mutex<HashMap<Vec<u8>, V3SealedWasmChipInstance>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

struct SerializedWireInputPort(Vec<u8>);
type WireEncodeCircuitResult = Result<V3SealedEncodedWireEnvelope, V3SealedWasmError>;

fn chip_serialize_wire_encode_input(
    _cold: &V3SealedWireEncodePolicyTable,
    request: V3SealedWireEncodeRequest,
) -> Result<SerializedWireInputPort, String> {
    serde_json::to_vec(&request)
        .map(SerializedWireInputPort)
        .map_err(|error| error.to_string())
}

fn chip_eval_sealed_wire_encode(
    cold: &V3SealedWireEncodePolicyTable,
    SerializedWireInputPort(input_bytes): SerializedWireInputPort,
) -> Result<WireEncodeCircuitResult, String> {
    let table_bytes = serde_json::to_vec(cold).map_err(|error| error.to_string())?;
    let mut guard = resident_encode_pool()
        .lock()
        .expect("resident sealed wire encode pool lock");
    if !guard.contains_key(&table_bytes) {
        match V3SealedWasmChipInstance::load_from_sealed_catalog(
            SEALED_WIRE_ENCODE_CHIP_ID,
            SEALED_WIRE_ENCODE_CHIP_VERSION,
            &table_bytes,
            V3SealedWasmBufferPolicy::default(),
        ) {
            Ok(instance) => {
                guard.insert(table_bytes.clone(), instance);
            }
            Err(error) => return Ok(Err(error)),
        }
    }
    let instance = guard
        .get_mut(&table_bytes)
        .expect("resident wire encode instance present");
    let receipt = match instance.eval_bytes(&input_bytes) {
        Ok(receipt) => receipt,
        Err(error) => return Ok(Err(error)),
    };
    let envelope: V3SealedEncodedWireEnvelope =
        serde_json::from_slice(&receipt.payload).map_err(|error| error.to_string())?;
    Ok(Ok(envelope))
}

#[compile_chips(typed)]
pub fn v3_protocol_wire_encode_circuit(
) -> impl CompositeChip<V3SealedWireEncodePolicyTable, V3SealedWireEncodeRequest, WireEncodeCircuitResult>
{
    StaticChain::bind_chips(
        "routecodex.v3.protocol.wire_encode_sealed",
        "wire-encode-request",
        "encoded-wire-envelope",
        [
            Chip::new(
                "serialize_wire_encode_input",
                "wire-encode-request",
                "serialized-wire-input",
                Effect::Pure,
                chip_serialize_wire_encode_input,
            ),
            Chip::new(
                "eval_sealed_wire_encode",
                "serialized-wire-input",
                "encoded-wire-envelope",
                Effect::Read,
                chip_eval_sealed_wire_encode,
            ),
        ],
    )
}

pub fn run_v3_protocol_wire_encode_sealed(
    policy: &V3SealedWireEncodePolicyTable,
    request: V3SealedWireEncodeRequest,
) -> Result<V3SealedEncodedWireEnvelope, V3SealedWasmError> {
    v3_protocol_wire_encode_circuit()
        .run(policy, request)
        .map_err(|message| V3SealedWasmError::Runtime {
            chip_id: SEALED_WIRE_ENCODE_CHIP_ID.to_string(),
            version: SEALED_WIRE_ENCODE_CHIP_VERSION.to_string(),
            message,
        })?
}

pub fn v3_protocol_wire_encode_chain_descriptor() -> Value {
    describe_chip_inspection(&v3_protocol_wire_encode_circuit().inspect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sealed_wasm_host::{resolve_sealed_wasm_artifact_path, V3WasmAbiErrorCode};
    use routecodex_v3_sse::{
        build_v3_sse_transport_in_01_raw_chunk, SseIncrementalDecoder, SseTransportLimits,
    };
    use serde_json::json;

    #[test]
    fn sealed_sse_decode_020_handles_sse_frames_chunk_boundaries_direct_json_and_fail_closed_errors(
    ) {
        assert!(
            resolve_sealed_wasm_artifact_path(
                SEALED_SSE_DECODE_CHIP_ID,
                SEALED_SSE_DECODE_CHIP_VERSION
            )
            .is_ok(),
            "AppSDK v0.1.0021 inference-sse-decode-chip@0.2.0 must be installed in sealed catalog"
        );

        let mut policy =
            V3SealedSseDecodePolicyTable::for_protocol(V3SealedDecodeProtocol::Anthropic);
        policy.preserve_chunk_boundaries = true;

        let raw_sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":12,\"cache_read_input_tokens\":4}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"step-1 \"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"step-2\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello \"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"world\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"mcp__fs__read_file\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"/tmp/a\\\"}\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let frames = decoder
            .push(build_v3_sse_transport_in_01_raw_chunk(raw_sse.as_bytes()))
            .unwrap();
        let mut tool_map = BTreeMap::new();
        tool_map.insert(
            "mcp__fs__read_file".to_string(),
            "mcp.fs.read_file".to_string(),
        );

        let harvested = run_v3_protocol_harvest_and_seal(
            &policy,
            V3ProtocolHarvestInput {
                model: "claude-sonnet-4-5".to_string(),
                payload: V3ProtocolHarvestPayload::ValidatedSseFrames(frames),
                wire_to_internal_tools: tool_map.clone(),
                duration_ms: 400,
                first_token_ms: Some(45),
                preserve_chunk_boundaries: Some(true),
            },
        )
        .expect("sealed 0.2.0 SSE harvest must succeed");

        assert_eq!(harvested.step.text, "hello world");
        assert_eq!(harvested.step.reasoning, "step-1 step-2");
        assert_eq!(
            harvested.step.text_chunks.as_deref(),
            Some(&["hello ".to_string(), "world".to_string()][..])
        );
        assert_eq!(
            harvested.step.reasoning_chunks.as_deref(),
            Some(&["step-1 ".to_string(), "step-2".to_string()][..])
        );
        assert_eq!(harvested.step.tool_calls.len(), 1);
        assert_eq!(harvested.step.tool_calls[0].name, "mcp.fs.read_file");
        assert_eq!(harvested.step.tool_calls[0].arguments["path"], "/tmp/a");

        // Direct non-stream JSON response without synthetic SSE assembly
        let direct_json = json!({
            "id": "resp_direct_1",
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "content": [{"type": "output_text", "text": "direct json ok"}]
                }
            ],
            "usage": {"input_tokens": 10, "output_tokens": 4, "total_tokens": 14}
        });
        let resp_policy =
            V3SealedSseDecodePolicyTable::for_protocol(V3SealedDecodeProtocol::Responses);
        let direct_harvested = run_v3_protocol_harvest_and_seal(
            &resp_policy,
            V3ProtocolHarvestInput {
                model: "gpt-5".to_string(),
                payload: V3ProtocolHarvestPayload::DirectJsonResponse(direct_json),
                wire_to_internal_tools: BTreeMap::new(),
                duration_ms: 300,
                first_token_ms: None,
                preserve_chunk_boundaries: Some(false),
            },
        )
        .expect("direct json_response harvest must succeed");
        assert_eq!(direct_harvested.step.text, "direct json ok");
        assert!(direct_harvested.zero_page_growth);

        // Structured upstream error Fail-Closed verification
        let err = run_v3_protocol_harvest_and_seal(
            &policy,
            V3ProtocolHarvestInput {
                model: "claude-sonnet-4-5".to_string(),
                payload: V3ProtocolHarvestPayload::SseDataLines(vec![
                    "{\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"upstream overloaded\"}}".to_string(),
                ]),
                wire_to_internal_tools: BTreeMap::new(),
                duration_ms: 50,
                first_token_ms: None,
                preserve_chunk_boundaries: None,
            },
        )
        .expect_err("upstream error frame must fail closed");
        match err {
            V3ProtocolHarvestError::UpstreamStructured {
                error_code,
                retryable,
                upstream_kind,
                sse_tail,
                ..
            } => {
                assert_eq!(error_code, "provider.error");
                assert!(retryable);
                assert_eq!(upstream_kind.as_deref(), Some("overloaded_error"));
                assert_eq!(sse_tail.len(), 1);
            }
            other => panic!("expected UpstreamStructured, got {other:?}"),
        }

        // Negative ABI code (-3 ERR_INVALID_INPUT on empty model) Fail-Closed verification
        let empty_model_err = run_v3_protocol_harvest_and_seal(
            &resp_policy,
            V3ProtocolHarvestInput {
                model: "   ".to_string(),
                payload: V3ProtocolHarvestPayload::SseDataLines(vec![]),
                wire_to_internal_tools: BTreeMap::new(),
                duration_ms: 10,
                first_token_ms: None,
                preserve_chunk_boundaries: None,
            },
        )
        .expect_err("empty model must fail closed with -3 ERR_INVALID_INPUT");
        assert!(matches!(
            empty_model_err,
            V3ProtocolHarvestError::WasmHost(V3SealedWasmError::AbiNegativeCode {
                code: -3,
                kind: V3WasmAbiErrorCode::InvalidInput,
                ..
            })
        ));
    }

    #[test]
    fn sealed_wire_encode_010_and_zero_page_growth_across_steady_state_evals() {
        let policy = V3SealedWireEncodePolicyTable {
            protocol: V3SealedWireProtocol::Anthropic,
            default_base_url: "https://api.anthropic.com".to_string(),
            default_instructions: String::new(),
            default_max_tokens: 8192,
            anthropic_version: "2023-06-01".to_string(),
            static_headers: Vec::new(),
            session_header_names: vec!["x-session-id".to_string()],
            sticky_turn_state_header: None,
            system_split_markers: Vec::new(),
            volatile_prefix_markers: Vec::new(),
            ephemeral_tail_markers: Vec::new(),
            anthropic_thinking_budgets: vec![V3SealedThinkingBudgetRule {
                effort: "high".to_string(),
                budget_tokens: 4096,
            }],
            anthropic_thinking_model_patterns: Vec::new(),
            responses_reasoning_rules: Vec::new(),
            responses_reasoning_model_patterns: Vec::new(),
            encode_wire_tool_names: true,
        };
        let req = V3SealedWireEncodeRequest {
            base_url: "https://api.anthropic.com".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            stream: true,
            max_tokens: 4096,
            reasoning_effort: Some("high".to_string()),
            static_prefix: Some(V3SealedStaticPrefixInput {
                stable_header: "You are a strict coding agent.".to_string(),
                dynamic_tail: String::new(),
            }),
            messages: vec![V3SealedWireMessage {
                role: V3SealedWireRole::User,
                content: "inspect workspace".to_string(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                images: Vec::new(),
            }],
            tools: vec![V3SealedWireToolDef {
                name: "fs.read_file".to_string(),
                description: "Read a file".to_string(),
                input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            }],
            transient_nudge: None,
            cache_key: None,
            session_id: Some("sess-42".to_string()),
            previous_response_id: None,
            turn_state: None,
            instructions: None,
            extra_headers: BTreeMap::new(),
            extra_params: None,
        };
        let encoded = run_v3_protocol_wire_encode_sealed(&policy, req.clone())
            .expect("sealed wire encode 0.1.0");
        let t0 = std::time::Instant::now();
        for _ in 0..200 {
            let _ = run_v3_protocol_wire_encode_sealed(&policy, req.clone())
                .expect("steady-state wire encode");
        }
        let wire_avg_us = t0.elapsed().as_secs_f64() * 1_000_000.0 / 200.0;
        eprintln!(
            "[wave5-evidence] sealed_wire_encode@0.1.0 avg_us={:.2} breakpoints={}",
            wire_avg_us, encoded.breakpoint_count
        );
        assert_eq!(encoded.url, "https://api.anthropic.com/v1/messages");
        assert_eq!(
            encoded
                .wire_to_internal_tools
                .get("fs__read_file")
                .map(String::as_str),
            Some("fs.read_file")
        );
        assert!(encoded.breakpoint_count >= 1);

        // Verify 0-host-import enforcement rejects a synthetic WASM binary declaring an import:
        // (module (import "env" "clock" (func)))
        let wasm_with_import: &[u8] = &[
            0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
            0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type section: () -> ()
            0x02, 0x0d, 0x01, 0x03, b'e', b'n', b'v', 0x05, b'c', b'l', b'o', b'c', b'k', 0x00,
            0x00, // import section: env.clock
        ];
        let import_err = V3SealedWasmChipInstance::from_wasm_bytes(
            "impure-chip",
            "0.1.0",
            wasm_with_import,
            b"{}",
            V3SealedWasmBufferPolicy::default(),
        )
        .err()
        .expect("host import must be rejected at load time");
        assert!(matches!(
            import_err,
            V3SealedWasmError::ForbiddenHostImports { count: 1, .. }
        ));

        // Verify zero page growth across 100 repeated evaluations on a single instance
        let table_bytes = serde_json::to_vec(&V3SealedSseDecodePolicyTable::for_protocol(
            V3SealedDecodeProtocol::Responses,
        ))
        .unwrap();
        let mut instance = V3SealedWasmChipInstance::load_from_sealed_catalog(
            SEALED_SSE_DECODE_CHIP_ID,
            SEALED_SSE_DECODE_CHIP_VERSION,
            &table_bytes,
            V3SealedWasmBufferPolicy {
                initial_output_cap: 16 * 1024,
                max_output_cap: 16 * 1024,
                allow_output_growth: false,
            },
        )
        .unwrap();
        let input_bytes = serde_json::to_vec(&V3SealedSseDecodeRequest {
            model: "gpt-5".to_string(),
            sse_data_lines: None,
            json_response: Some(json!({
                "id": "r1",
                "status": "completed",
                "output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}],
                "usage": {"input_tokens": 5, "output_tokens": 1, "total_tokens": 6}
            })),
            wire_to_internal_tools: BTreeMap::new(),
            duration_ms: 100,
            first_token_ms: None,
            preserve_chunk_boundaries: Some(false),
        })
        .unwrap();
        let initial_pages = instance.current_memory_pages();
        for _ in 0..100 {
            let receipt = instance.eval_bytes(&input_bytes).unwrap();
            assert!(receipt.zero_page_growth());
        }
        assert_eq!(instance.current_memory_pages(), initial_pages);
    }
}
