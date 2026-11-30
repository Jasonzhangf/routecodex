use futures_util::Stream;
use routecodex_v3_error::{
    build_v3_error_01_source_raised, V3Error01SourceRaised, V3ErrorSourceKind,
    V3ProviderFailureSessionScope,
};
use routecodex_v3_route_classifier::{
    build_v3_current_turn_route_facts_from_value, classify_route, V3CurrentTurnRouteFacts,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};

pub(crate) use crate::execution_control::{
    V3AttemptBudget, V3AttemptStoreError, V3CommittedClientSseBuilder, V3SseAttemptFrame,
    V3SseFrameDisposition,
};

pub(crate) type V3SseAttemptStream = Pin<
    Box<dyn Stream<Item = crate::shared_parts::V3DirectSourceResult<V3SseAttemptFrame>> + Send>,
>;
pub use crate::execution_control::{
    V3AttemptSuccessReceipt, V3CommittedClientSseStream, V3CommittedSseTerminal,
    V3RequestExecutionControl,
};

#[derive(Debug, Clone, PartialEq)]
pub struct V3Server03HttpRequestRaw {
    pub server_id: String,
    /// Listener port is a control-plane scope component. It is optional on
    /// legacy/unit construction paths and must be present before restart
    /// handoff is admitted; no owner may infer it from server_id or payload.
    pub port: Option<u16>,
    /// Request ingress pipeline identity. Missing legacy/unit scope remains
    /// explicit and cannot be reconstructed from execution_id or payload.
    pub pipeline_id: Option<String>,
    pub failure_session_scope: V3ProviderFailureSessionScope,
    pub request_id: String,
    pub execution_id: String,
    pub method: String,
    pub path: String,
    pub request_purpose: V3RequestPurpose,
    pub body: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RequestPurpose {
    Conversation,
    AuxiliaryCompaction,
    NativeCompaction,
}

impl V3RequestPurpose {
    pub fn is_compaction(self) -> bool {
        matches!(self, Self::AuxiliaryCompaction | Self::NativeCompaction)
    }
}

pub fn build_v3_server_03_http_request_raw(
    server_id: String,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: String,
    execution_id: String,
    method: String,
    path: String,
    body: Value,
) -> V3Server03HttpRequestRaw {
    build_v3_server_03_http_request_raw_with_purpose(
        server_id,
        failure_session_scope,
        request_id,
        execution_id,
        method,
        path,
        V3RequestPurpose::Conversation,
        body,
    )
}

pub fn build_v3_server_03_http_request_raw_with_purpose(
    server_id: String,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: String,
    execution_id: String,
    method: String,
    path: String,
    request_purpose: V3RequestPurpose,
    body: Value,
) -> V3Server03HttpRequestRaw {
    build_v3_server_03_http_request_raw_with_purpose_and_scope(
        server_id,
        failure_session_scope,
        request_id,
        execution_id,
        method,
        path,
        request_purpose,
        None,
        None,
        body,
    )
}

pub fn build_v3_server_03_http_request_raw_with_purpose_and_port(
    server_id: String,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: String,
    execution_id: String,
    method: String,
    path: String,
    request_purpose: V3RequestPurpose,
    port: Option<u16>,
    body: Value,
) -> V3Server03HttpRequestRaw {
    build_v3_server_03_http_request_raw_with_purpose_and_scope(
        server_id,
        failure_session_scope,
        request_id,
        execution_id,
        method,
        path,
        request_purpose,
        port,
        None,
        body,
    )
}

pub fn build_v3_server_03_http_request_raw_with_purpose_and_scope(
    server_id: String,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: String,
    execution_id: String,
    method: String,
    path: String,
    request_purpose: V3RequestPurpose,
    port: Option<u16>,
    pipeline_id: Option<String>,
    body: Value,
) -> V3Server03HttpRequestRaw {
    V3Server03HttpRequestRaw {
        server_id,
        port,
        pipeline_id,
        failure_session_scope,
        request_id,
        execution_id,
        method,
        path,
        request_purpose,
        body,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3Req04StandardizedResponses {
    pub body: Value,
    pub memory_raw_capture_guidance_injected: bool,
    pub server_id: String,
    pub port: Option<u16>,
    pub pipeline_id: Option<String>,
    pub failure_session_scope: V3ProviderFailureSessionScope,
    pub request_id: String,
    pub execution_id: String,
    pub endpoint: String,
    pub method: String,
    pub request_purpose: V3RequestPurpose,
    pub tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext,
}

/// Chat 入口标准化（与 V3Req04StandardizedResponses 同构，协议不同）：
/// 校验 chat 协议必需字段（messages）；历史图片与工具配对保持原值。
/// chat 不携带 Responses continuation 字段。
#[derive(Debug, Clone, PartialEq)]
pub struct V3Req04StandardizedChat {
    pub body: Value,
    pub server_id: String,
    pub port: Option<u16>,
    pub pipeline_id: Option<String>,
    pub failure_session_scope: V3ProviderFailureSessionScope,
    pub request_id: String,
    pub execution_id: String,
    pub endpoint: String,
    pub method: String,
    pub request_purpose: V3RequestPurpose,
    pub tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext,
}

/// Chat direct 执行策略节点（与 V3ResponsesDirect11Policy 同构）。
#[derive(Debug, Clone, PartialEq)]
pub struct V3ChatDirect11Policy {
    pub target: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    pub request_id: String,
    pub request_body: Value,
}

pub fn build_v3_chat_direct_11_policy_from_v3_target_10(
    selected: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    standardized: &V3Req04StandardizedChat,
) -> V3ChatDirect11Policy {
    V3ChatDirect11Policy {
        target: selected,
        request_id: standardized.request_id.clone(),
        request_body: standardized.body.clone(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3ResponsesDirect11Policy {
    pub target: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    pub request_id: String,
    pub request_purpose: V3RequestPurpose,
    pub request_body: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3Execution11ProtocolDecisionMode {
    SameProtocolDirect,
    HubRelay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Execution11ProtocolDecision {
    pub mode: V3Execution11ProtocolDecisionMode,
    pub entry_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    pub selected_provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    pub target: routecodex_v3_target::V3Target10ConcreteProviderSelected,
}

pub type V3ClientSseStream =
    Pin<Box<dyn Stream<Item = Result<Vec<u8>, V3Error01SourceRaised>> + Send>>;
pub(crate) type V3ProviderAttemptSseInnerStream =
    Pin<Box<dyn Stream<Item = crate::shared_parts::V3DirectSourceResult<Vec<u8>>> + Send>>;
pub(crate) struct V3ProviderAttemptSseStream {
    inner: V3ProviderAttemptSseInnerStream,
}

impl V3ProviderAttemptSseStream {
    pub(crate) fn new(inner: V3ProviderAttemptSseInnerStream) -> Self {
        Self { inner }
    }
}

impl Stream for V3ProviderAttemptSseStream {
    type Item = crate::shared_parts::V3DirectSourceResult<Vec<u8>>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

impl fmt::Debug for V3ProviderAttemptSseStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("V3ProviderAttemptSseStream(<provider-attempt>)")
    }
}

pub enum V3ClientBody {
    Json(Value),
    Bytes(Vec<u8>),
    /// Runtime-projected client stream. The server owns the HTTP/SSE frame
    /// and heartbeat boundary; typed stream errors remain on the Error chain
    /// until the front transport projects the post-commit failure.
    Sse(V3ClientSseStream),
    /// Runtime-sealed client stream. Provider/Broker errors have already been
    /// resolved before this public boundary; only validated bytes may escape.
    CommittedSse(V3CommittedClientSseStream),
}

impl fmt::Debug for V3ClientBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(value) => formatter.debug_tuple("Json").field(value).finish(),
            Self::Bytes(bytes) => formatter
                .debug_struct("Bytes")
                .field("byte_len", &bytes.len())
                .finish(),
            Self::Sse(_) => formatter.write_str("Sse(<runtime-client-stream>)"),
            Self::CommittedSse(_) => formatter.write_str("CommittedSse(<front-event-stream>)"),
        }
    }
}

#[derive(Debug)]
pub struct V3Resp15ClientPayload {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: V3ClientBody,
}

pub fn build_v3_req_04_standardized_responses_from_v3_server_03(
    raw: V3Server03HttpRequestRaw,
) -> Result<V3Req04StandardizedResponses, String> {
    let body = raw.body;
    match body.get("previous_response_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() {
                return Err("previous_response_id must be null or a non-empty string".to_string());
            }
            Some(value.to_string())
        }
        Some(_) => {
            return Err("previous_response_id must be null or a non-empty string".to_string())
        }
    };
    Ok(V3Req04StandardizedResponses {
        memory_raw_capture_guidance_injected: false,
        server_id: raw.server_id,
        port: raw.port,
        pipeline_id: raw.pipeline_id,
        failure_session_scope: raw.failure_session_scope,
        request_id: raw.request_id,
        execution_id: raw.execution_id,
        endpoint: raw.path,
        method: raw.method,
        request_purpose: raw.request_purpose,
        body,
        tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext::disabled(),
    })
}

pub fn build_v3_chat_req_04_standardized_from_v3_server_03(
    raw: V3Server03HttpRequestRaw,
) -> Result<V3Req04StandardizedChat, String> {
    let body = raw.body;
    if body.get("messages").and_then(Value::as_array).is_none() {
        return Err("Chat request payload must contain a messages array".to_string());
    }
    Ok(V3Req04StandardizedChat {
        server_id: raw.server_id,
        port: raw.port,
        pipeline_id: raw.pipeline_id,
        failure_session_scope: raw.failure_session_scope,
        request_id: raw.request_id,
        execution_id: raw.execution_id,
        endpoint: raw.path,
        method: raw.method,
        request_purpose: raw.request_purpose,
        body,
        tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext::disabled(),
    })
}

pub fn build_v3_router_request_facts_from_v3_req_04_chat(
    standardized: &V3Req04StandardizedChat,
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    build_v3_router_request_facts_for_entry_with_control(
        &standardized.body,
        "openai_chat",
        configured_v3_longcontext_threshold_tokens(manifest, &standardized.server_id),
        standardized.request_purpose.is_compaction()
            || is_v3_compaction_endpoint(&standardized.endpoint),
        Some(manifest),
    )
}

pub fn build_v3_router_request_facts_from_v3_req_04(
    standardized: &V3Req04StandardizedResponses,
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    let entry_protocol = if standardized.endpoint.starts_with("/v1/messages") {
        "anthropic"
    } else {
        "responses"
    };
    let mut facts = build_v3_router_request_facts_for_entry_with_control(
        &standardized.body,
        entry_protocol,
        configured_v3_longcontext_threshold_tokens(manifest, &standardized.server_id),
        standardized.request_purpose.is_compaction()
            || is_v3_compaction_endpoint(&standardized.endpoint),
        Some(manifest),
    );
    if standardized.request_purpose.is_compaction()
        || is_v3_compaction_endpoint(&standardized.endpoint)
    {
        facts.client_model = None;
    }
    facts
}

pub fn build_v3_router_request_facts_for_entry(
    body: &Value,
    entry_protocol: &str,
    longcontext_threshold_tokens: Option<u64>,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    // 分类只读取当前轮 typed 投影，不读取或改写业务历史 payload。
    build_v3_router_request_facts_for_entry_with_control(
        body,
        entry_protocol,
        longcontext_threshold_tokens,
        false,
        None,
    )
}

pub(crate) fn build_v3_router_request_facts_for_entry_and_endpoint(
    body: &Value,
    entry_protocol: &str,
    endpoint: &str,
    longcontext_threshold_tokens: Option<u64>,
    manifest: Option<&routecodex_v3_config::V3Config05ManifestPublished>,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    let mut facts = build_v3_router_request_facts_for_entry_with_control(
        body,
        entry_protocol,
        longcontext_threshold_tokens,
        is_v3_compaction_endpoint(endpoint),
        manifest,
    );
    if is_v3_compaction_endpoint(endpoint) {
        facts.client_model = None;
    }
    facts
}

/// relay 目标解析（provider_failure_runtime_policy）使用的 facts 构建：
/// Hosted web_search declarations contribute native provider routing capability.
/// RCC does not execute search locally.
#[cfg(test)]
pub(crate) fn build_v3_router_request_facts_for_entry_with_manifest(
    body: &Value,
    entry_protocol: &str,
    longcontext_threshold_tokens: Option<u64>,
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    build_v3_router_request_facts_for_entry_with_control(
        body,
        entry_protocol,
        longcontext_threshold_tokens,
        false,
        Some(manifest),
    )
}

fn build_v3_router_request_facts_for_entry_with_control(
    body: &Value,
    entry_protocol: &str,
    longcontext_threshold_tokens: Option<u64>,
    is_compaction: bool,
    _manifest: Option<&routecodex_v3_config::V3Config05ManifestPublished>,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    let mut capabilities = BTreeSet::from(["text".to_string()]);
    let input_tokens = estimate_v3_routing_input_tokens(body);
    let current_turn_tokens = crate::token_estimation::estimate_v3_current_turn_tokens(body);
    let active_turn = build_v3_current_turn_route_facts_from_value(body);
    let has_image_attachment = active_turn.has_current_turn_image;
    let declares_web_search_tool = request_declares_v3_web_search_tool(body);
    let route_facts = V3CurrentTurnRouteFacts {
        reached_long_context: longcontext_threshold_tokens
            .is_some_and(|threshold| current_turn_tokens >= threshold),
        is_compaction: is_compaction || active_turn.is_compaction,
        has_image_attachment,
        latest_message_from_user: active_turn.latest_message_from_user,
        has_current_turn_tool_output: active_turn.has_current_turn_tool_output,
        has_current_turn_tool_execution_error: active_turn.has_current_turn_tool_execution_error,
        has_current_turn_web_search: active_turn.has_current_turn_web_search,
        last_assistant_tool_category: active_turn
            .last_assistant_tool
            .as_ref()
            .map(|tool| tool.category.clone()),
        current_turn_tool_categories: active_turn.current_turn_tool_categories.clone(),
        has_background_keyword: false,
        current_user_text: active_turn.current_user_text.clone(),
    };
    let route_classification = classify_route(&route_facts);
    for capability in &route_classification.required_capabilities {
        capabilities.insert(capability.clone());
    }
    if has_image_attachment {
        capabilities.insert("multimodal".to_string());
        capabilities.insert("vision".to_string());
    }
    if active_turn.has_current_turn_tool_output {
        capabilities.insert("tool_outputs".to_string());
    }
    if request_declares_v3_client_tool_surface(body) {
        capabilities.insert("tools".to_string());
    }
    if active_turn.latest_message_from_user && declares_web_search_tool {
        capabilities.insert("web_search".to_string());
    }
    routecodex_v3_virtual_router::V3RouterRequestFacts {
        entry_protocol: entry_protocol.to_string(),
        client_model: body
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned),
        capabilities,
        input_tokens,
        current_turn_input_tokens: current_turn_tokens,
        estimated_history_turns: (!route_facts.is_compaction)
            .then(|| estimate_history_turns(body, entry_protocol)),
        route_classification,
    }
}

pub(crate) fn estimate_history_turns(body: &Value, entry_protocol: &str) -> u64 {
    let field = match entry_protocol {
        "responses" => "input",
        "gemini" => "contents",
        _ => "messages",
    };
    let Some(items) = body.get(field).and_then(Value::as_array).or_else(|| {
        ["input", "messages", "contents"]
            .into_iter()
            .find_map(|field| body.get(field).and_then(Value::as_array))
    }) else {
        return 0;
    };

    let mut count = 0_u64;
    let mut last_is_user = false;
    for item in items {
        let kind = item.get("type").and_then(Value::as_str);
        match kind {
            Some("agent_message") => {
                count += 1;
                last_is_user = false;
            }
            Some(kind) if kind.ends_with("_call") => {
                // A standalone call can be the entire model reply (function_call,
                // custom_tool_call, web_search_call, local_shell_call, apply_patch_call, ...).
                // Counting each call is conservative when a reply contains parallel calls.
                count += 1;
                last_is_user = false;
            }
            Some(kind) if kind.ends_with("_call_output") || kind == "tool_search_output" => {
                last_is_user = false;
            }
            _ => {}
        }
        if kind.is_some_and(|kind| kind != "message") {
            continue;
        }
        let role = item.get("role").and_then(Value::as_str).or_else(|| {
            (entry_protocol == "gemini" && item.get("parts").is_some()).then_some("user")
        });
        match role {
            Some("user") => {
                let tool_result = item
                    .get("content")
                    .or_else(|| item.get("parts"))
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        !parts.is_empty()
                            && parts.iter().all(|part| {
                                part.get("type").is_some_and(|kind| kind == "tool_result")
                                    || part.get("functionResponse").is_some()
                            })
                    });
                if tool_result {
                    last_is_user = false;
                    continue;
                }
                last_is_user = true;
            }
            Some("assistant" | "model") => last_is_user = false,
            Some("tool") => {
                last_is_user = false;
                continue;
            }
            _ => continue,
        }
        count += 1;
    }
    count.saturating_sub(u64::from(last_is_user))
}

/// Resolve-target uses the same complete facts builder as direct routing,
/// including compaction and current-turn context.
pub(crate) fn build_v3_router_request_facts_for_resolve_target(
    body: &Value,
    entry_protocol: &str,
    endpoint: &str,
    longcontext_threshold_tokens: Option<u64>,
    is_compaction: bool,
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    let compaction = is_compaction || is_v3_compaction_endpoint(endpoint);
    let mut facts = build_v3_router_request_facts_for_entry_with_control(
        body,
        entry_protocol,
        longcontext_threshold_tokens,
        compaction,
        Some(manifest),
    );
    if compaction && entry_protocol != "openai_chat" {
        facts.client_model = None;
    }
    facts
}

fn is_v3_compaction_endpoint(endpoint: &str) -> bool {
    endpoint
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|segment| segment.eq_ignore_ascii_case("compact"))
}

fn request_declares_v3_client_tool_surface(body: &Value) -> bool {
    body.get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| tools.iter().any(is_v3_client_tool_declaration))
        || body
            .get("input")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("type").and_then(Value::as_str) == Some("additional_tools")
                        && item
                            .get("tools")
                            .and_then(Value::as_array)
                            .is_some_and(|tools| tools.iter().any(is_v3_client_tool_declaration))
                })
            })
}

/// Hosted web search 声明：typed 当前轮路由事实，驱动 VR 命中 web_search pool。
///
/// 与客户端本地 function/custom 工具严格区分（function-map 契约：暴露的工具声明
/// 本身绝不设置 web_search 路由或能力）：
/// - 客户端本地 function/custom 工具（即使名为 websearch/web_search/web-search）
///   只贡献 `tools` 能力（`request_declares_v3_client_tool_surface`），不贡献
///   hosted `web_search` 能力——否则 Codex/DSH 的普通工具列表会把请求收窄到
///   仅 web_search-capable 候选、cooldown 时 pool 耗尽投影 502。
/// - 标准 hosted 声明 `{"type":"web_search"}` / `{"type":"web_search_preview"}` /
///   `{"type":"web_search_20250305","name":"web_search"}` contributes the
///   hosted search routing capability for native provider passthrough.
fn request_declares_v3_web_search_tool(body: &Value) -> bool {
    let declares = |tools: &Value, predicate: fn(&Value) -> bool| {
        tools
            .as_array()
            .is_some_and(|tools| tools.iter().any(predicate))
    };
    let declares_anywhere = |predicate: fn(&Value) -> bool| {
        body.get("tools")
            .is_some_and(|tools| declares(tools, predicate))
            || body
                .get("input")
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items.iter().any(|item| {
                        item.get("type").and_then(Value::as_str) == Some("additional_tools")
                            && item
                                .get("tools")
                                .is_some_and(|tools| declares(tools, predicate))
                    })
                })
    };
    // 仅标准 hosted 声明贡献；客户端 function/custom 工具（含名为 web_search）
    // 由 tools 面承载，不进入 hosted web_search 路由。
    declares_anywhere(is_v3_web_search_standard_declaration)
}

fn is_v3_web_search_standard_declaration(tool: &Value) -> bool {
    let kind = tool
        .get("type")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        kind.as_str(),
        "web_search" | "web_search_preview" | "web_search_20250305"
    )
}

fn is_v3_client_tool_declaration(tool: &Value) -> bool {
    let kind = tool
        .get("type")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(kind.as_str(), "web_search" | "web_search_preview") {
        return false;
    }
    let name = tool
        .pointer("/function/name")
        .or_else(|| tool.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    !name.is_empty() && matches!(kind.as_str(), "function" | "custom" | "")
}

pub fn configured_v3_longcontext_threshold_tokens(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    server_id: &str,
) -> Option<u64> {
    manifest
        .servers
        .get(server_id)
        .and_then(|server| manifest.route_groups.get(&server.routing_group))
        .and_then(|group| group.pools.get("longcontext"))
        .and_then(|pool| pool.match_rule.as_ref())
        .and_then(|match_rule| match_rule.min_input_tokens)
}

fn estimate_v3_routing_input_tokens(body: &Value) -> u64 {
    crate::token_estimation::estimate_v3_request_tokens(body)
}

pub fn build_v3_responses_direct_11_policy_from_v3_target_10(
    selected: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    standardized: &V3Req04StandardizedResponses,
) -> V3ResponsesDirect11Policy {
    V3ResponsesDirect11Policy {
        target: selected,
        request_id: standardized.request_id.clone(),
        request_purpose: standardized.request_purpose,
        request_body: standardized.body.clone(),
    }
}

pub(crate) fn raise_v3_execution_11_protocol_decision_failure(
    source: V3Error01SourceRaised,
) -> crate::shared_parts::V3DirectSourceError {
    crate::shared_parts::direct_plain_error(
        source.source_kind,
        source.source_stage,
        source.code,
        source.message,
    )
}

fn protocol_decision_err01(code: &str, message: impl Into<String>) -> V3Error01SourceRaised {
    // Candidate filtering calls `build_v3_execution_11_protocol_decision_from_v3_target_10`
    // speculatively; `PlanExecutionOperator` executes `Err01` once only when a real
    // protocol decision failure occurs.
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Execution11ProtocolDecision",
        code,
        message,
    )
}

pub fn build_v3_execution_11_protocol_decision_from_v3_target_10(
    selected: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    entry_protocol: &str,
    allowed_modes: &[String],
) -> Result<V3Execution11ProtocolDecision, V3Error01SourceRaised> {
    let entry_protocol = entry_protocol_wire_protocol(entry_protocol)?;
    let selected_provider_protocol = crate::hub_v1::provider_wire_protocol_for_provider_type(
        &selected.candidate.provider_id,
        &selected.candidate.provider_type,
    )
    .map_err(|error| protocol_decision_err01("provider_protocol_unresolved", error))?;
    let direct_allowed = allowed_modes
        .iter()
        .any(|mode| mode.trim().eq_ignore_ascii_case("direct"));
    let relay_allowed = allowed_modes
        .iter()
        .any(|mode| mode.trim().eq_ignore_ascii_case("relay"));
    let responses_process_requires_relay = selected_provider_protocol
        == crate::hub_v1::V3HubProviderWireProtocol::Responses
        && selected
            .candidate
            .responses_process
            .as_deref()
            .map(|process| process.trim().eq_ignore_ascii_case("chat"))
            .unwrap_or(false);
    let mode = if responses_process_requires_relay {
        if !relay_allowed {
            return Err(protocol_decision_err01(
                "responses_process_chat_relay_not_allowed",
                "responses provider process=chat requires relay mode but relay is not allowed",
            ));
        }
        V3Execution11ProtocolDecisionMode::HubRelay
    } else if entry_protocol == selected_provider_protocol {
        if direct_allowed {
            V3Execution11ProtocolDecisionMode::SameProtocolDirect
        } else if relay_allowed {
            V3Execution11ProtocolDecisionMode::HubRelay
        } else {
            return Err(protocol_decision_err01(
                "protocol_same_execution_mode_not_allowed",
                "same protocol selected target requires direct or relay mode but neither is allowed",
            ));
        }
    } else if relay_allowed {
        V3Execution11ProtocolDecisionMode::HubRelay
    } else {
        return Err(protocol_decision_err01(
            "protocol_mismatch_relay_not_allowed",
            format!(
                "entry protocol {:?} selected provider protocol {:?} requires relay but relay is not allowed",
                entry_protocol, selected_provider_protocol
            ),
        ));
    };
    Ok(V3Execution11ProtocolDecision {
        mode,
        entry_protocol,
        selected_provider_protocol,
        target: selected,
    })
}

fn entry_protocol_wire_protocol(
    entry_protocol: &str,
) -> Result<crate::hub_v1::V3HubProviderWireProtocol, V3Error01SourceRaised> {
    match entry_protocol.trim() {
        "responses" | "openai_responses" | "openai-responses" => {
            Ok(crate::hub_v1::V3HubProviderWireProtocol::Responses)
        }
        "anthropic" | "anthropic_messages" | "anthropic-messages" => {
            Ok(crate::hub_v1::V3HubProviderWireProtocol::Anthropic)
        }
        "openai_chat" | "openai-chat" | "chat_completions" | "chat-completions" => {
            Ok(crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat)
        }
        "gemini" | "gemini_chat" | "gemini-chat" => {
            Ok(crate::hub_v1::V3HubProviderWireProtocol::Gemini)
        }
        other => Err(protocol_decision_err01(
            "entry_protocol_unresolved",
            format!("unsupported entry protocol for protocol decision: {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_v3_chat_req_04_standardized_from_v3_server_03,
        build_v3_req_04_standardized_responses_from_v3_server_03,
        build_v3_router_request_facts_for_entry,
        build_v3_router_request_facts_for_entry_with_control,
        build_v3_router_request_facts_from_v3_req_04,
        build_v3_router_request_facts_from_v3_req_04_chat, build_v3_server_03_http_request_raw,
        build_v3_server_03_http_request_raw_with_purpose,
        build_v3_server_03_http_request_raw_with_purpose_and_scope, V3RequestPurpose,
    };
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    use routecodex_v3_error::V3ProviderFailureSessionScope;
    use serde_json::json;

    #[test]
    fn estimated_turns_ignore_tool_results_and_only_use_the_protocol_history() {
        let responses = json!({
            "input": [
                {"role":"system","content":"instructions"},
                {"role":"user","content":"question"},
                {"type":"reasoning"},
                {"type":"function_call","call_id":"call-1"},
                {"type":"function_call_output","call_id":"call-1","output":"result"},
                {"type":"message","role":"assistant","content":"answer"},
                {"role":"user","content":"current"}
            ],
            "messages": [{"role":"user"}, {"role":"assistant"}, {"role":"assistant"}]
        });
        assert_eq!(super::estimate_history_turns(&responses, "responses"), 3);
        assert_eq!(super::estimate_history_turns(&responses, "openai_chat"), 3);
        let continuation = json!({"input":[
            {"role":"user","content":"question"},
            {"type":"function_call","call_id":"call-1"},
            {"type":"function_call_output","call_id":"call-1","output":"result"}
        ]});
        assert_eq!(super::estimate_history_turns(&continuation, "responses"), 2);
        for (call, output) in [
            ("custom_tool_call", "custom_tool_call_output"),
            ("tool_call", "tool_call_output"),
        ] {
            let continuation = json!({"input":[
                {"role":"user","content":"question"},
                {"type":call,"call_id":"call-1"},
                {"type":output,"call_id":"call-1","output":"result"}
            ]});
            assert_eq!(super::estimate_history_turns(&continuation, "responses"), 2);
        }
        let anthropic = json!({"messages":[
            {"role":"user","content":"question"},
            {"role":"assistant","content":[{"type":"tool_use","id":"tool-1"}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"tool-1"}]}
        ]});
        assert_eq!(super::estimate_history_turns(&anthropic, "anthropic"), 2);
        let gemini = json!({"contents":[
            {"parts":[{"text":"question"}]},
            {"role":"model","parts":[{"functionCall":{"name":"lookup"}}]},
            {"parts":[{"functionResponse":{"name":"lookup"}}]}
        ]});
        assert_eq!(super::estimate_history_turns(&gemini, "gemini"), 2);
        let responses_hosted_and_agent = json!({"input":[
            {"role":"user","content":"start"},
            {"type":"agent_message","content":[{"type":"output_text","text":"step 1"}]},
            {"type":"web_search_call","id":"ws_1","status":"completed"},
            {"type":"tool_search_call","call_id":"ts_1"},
            {"type":"tool_search_output","call_id":"ts_1","output":"ok"},
            {"type":"local_shell_call","call_id":"sh_1"},
            {"type":"local_shell_call_output","call_id":"sh_1","output":"ok"},
            {"type":"apply_patch_call","call_id":"ap_1"},
            {"type":"apply_patch_call_output","call_id":"ap_1","output":"ok"},
            {"role":"user","content":"next"}
        ]});
        assert_eq!(
            super::estimate_history_turns(&responses_hosted_and_agent, "responses"),
            6
        );
        let compact = build_v3_router_request_facts_for_entry_with_control(
            &responses,
            "responses",
            None,
            true,
            None,
        );
        assert_eq!(compact.estimated_history_turns, None);
    }

    const TEST_LONGCONTEXT_THRESHOLD_TOKENS: Option<u64> = Some(180_000);

    #[test]
    fn req04_carries_listener_port_as_typed_scope_only() {
        let raw = build_v3_server_03_http_request_raw_with_purpose_and_scope(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            V3RequestPurpose::Conversation,
            Some(7777),
            Some("responses-pipeline-1".to_string()),
            json!({"model":"gpt-5.5","input":[]}),
        );
        let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("Responses inbound must preserve typed scope");
        assert_eq!(normalized.port, Some(7777));
        assert_eq!(
            normalized.pipeline_id.as_deref(),
            Some("responses-pipeline-1")
        );
        assert!(normalized.body.get("port").is_none());
    }

    #[test]
    fn req04_preserves_responses_data_for_retired_previous_response_id() {
        let raw = build_v3_server_03_http_request_raw(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            json!({
                "model":"gpt-5.5",
                "previous_response_id":"resp_typed_1",
                "input":[{"role":"user","content":[{"type":"input_text","text":"hello"}]}],
                "include":["reasoning.encrypted_content"]
            }),
        );

        let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("Responses inbound must preserve same-protocol data");

        assert!(normalized.body.get("messages").is_none());
        assert!(normalized.body.get("input").is_some());
        assert_eq!(normalized.body["include"][0], "reasoning.encrypted_content");
        assert_eq!(normalized.body["previous_response_id"], "resp_typed_1");
    }

    #[test]
    fn req04_treats_null_previous_response_id_as_fresh_request() {
        let raw = build_v3_server_03_http_request_raw(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            json!({
                "model":"gpt-5.5",
                "previous_response_id": null,
                "input":[{"role":"user","content":[{"type":"input_text","text":"hello"}]}]
            }),
        );

        let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("null previous_response_id is semantically absent");

        assert!(normalized.body["previous_response_id"].is_null());
        assert_eq!(normalized.body["model"], "gpt-5.5");
    }

    #[test]
    fn req04_responses_keeps_history_tool_image_and_call_pairing() {
        let raw = build_v3_server_03_http_request_raw(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            json!({
                "model": "gpt-5.5",
                "input": [
                    {"type":"message","role":"user","content":[{"type":"input_text","text":"look"}]},
                    {"type":"function_call","call_id":"call_hist","name":"read_image","arguments":"{}"},
                    {"type":"function_call_output","call_id":"call_hist","output":[
                        {"type":"input_image","image_url":"data:image/png;base64,HISTORY_TOOL"}
                    ]},
                    {"type":"message","role":"assistant","content":[{"type":"output_text","text":"seen"}]},
                    {"type":"message","role":"user","content":[{"type":"input_text","text":"explain"}]}
                ]
            }),
        );

        let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("Responses Req04 must normalize");

        assert_eq!(
            normalized.body["input"][2]["call_id"], "call_hist",
            "history tool call pairing must survive standardization"
        );
        assert_eq!(
            normalized.body["input"][2]["output"][0]["image_url"],
            "data:image/png;base64,HISTORY_TOOL",
            "history tool image bytes must survive standardization"
        );
    }

    #[test]
    fn anthropic_messages_req04_preserves_entry_protocol_for_route_facts() {
        let raw = build_v3_server_03_http_request_raw(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/messages".to_string(),
            json!({
                "model": "claude-client-alias",
                "messages": [{"role": "user", "content": "call pwd"}],
                "tools": [{"name": "pwd", "description": "cwd", "input_schema": {"type": "object"}}]
            }),
        );
        let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("Anthropic messages request must normalize");
        let facts = super::build_v3_router_request_facts_from_v3_req_04(
            &normalized,
            &hosted_websearch_manifest_for_routing_facts(),
        );

        assert_eq!(facts.entry_protocol, "anthropic");
    }

    #[test]
    fn auxiliary_compaction_purpose_reaches_responses_route_facts() {
        let raw = build_v3_server_03_http_request_raw_with_purpose(
            "controlled".to_string(),
            V3ProviderFailureSessionScope::new("controlled", "controlled", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            V3RequestPurpose::AuxiliaryCompaction,
            json!({
                "model": "gpt-5.5",
                "input": "compact this conversation"
            }),
        );
        let normalized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("auxiliary compaction must normalize as Responses");
        let facts = super::build_v3_router_request_facts_from_v3_req_04(
            &normalized,
            &hosted_websearch_manifest_for_routing_facts(),
        );

        assert_eq!(facts.route_classification.route_name, "compact");
        assert!(facts
            .route_classification
            .reasoning
            .contains("compact:registered-ingress"));
    }

    #[test]
    fn declared_web_search_tool_does_not_activate_web_search_route() {
        let request = serde_json::json!({
            "model": "gpt-5.5",
            "messages": [{"role": "user", "content": "fix the routing bug"}],
            "tools": [{"type": "function", "function": {
                "name": "web_search",
                "description": "search the web",
                "parameters": {"type": "object"}
            }}]
        });

        let facts = build_v3_router_request_facts_for_entry(&request, "chat", None);
        assert_ne!(
            facts.route_classification.route_name, "web_search",
            "declared tools are not current-turn web-search evidence"
        );
        assert!(!facts
            .route_classification
            .required_capabilities
            .iter()
            .any(|capability| capability == "web_search"));
    }

    #[test]
    fn client_function_tool_named_web_search_does_not_contribute_hosted_capability() {
        // 回归：客户端本地 function 工具即使名为 web_search，也只贡献 tools 面，
        // 不得强制 hosted web_search 能力（否则普通工具列表把请求收窄到仅
        // web_search-capable 候选，cooldown 时 pool 耗尽投影 502）。
        let request = serde_json::json!({
            "model": "gpt-5.5",
            "messages": [{"role": "user", "content": "continue"}],
            "tools": [{"type": "function", "function": {
                "name": "web_search",
                "description": "client-side web search",
                "parameters": {"type": "object"}
            }}]
        });
        let facts = build_v3_router_request_facts_for_entry(&request, "chat", None);
        assert!(
            facts.capabilities.contains("tools"),
            "client-local function tool must still contribute tools surface: {:?}",
            facts.capabilities
        );
        assert!(
            !facts.capabilities.contains("web_search"),
            "client-local function tool named web_search must not force hosted web_search capability: {:?}",
            facts.capabilities
        );
    }

    #[test]
    fn hosted_search_declaration_does_not_route_tool_result_continuation() {
        let manifest = hosted_websearch_manifest_for_routing_facts();
        let request = serde_json::json!({
            "model": "MiniMax-M3",
            "messages": [
                {"role": "user", "content": "read this file"},
                {"role": "assistant", "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "call_1", "content": "file contents"}
            ],
            "tools": [{"type": "web_search"}]
        });
        let facts = build_v3_router_request_facts_for_entry_with_control(
            &request,
            "chat",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            false,
            Some(&manifest),
        );
        assert!(!facts.capabilities.contains("web_search"));
        assert_ne!(facts.route_classification.route_name, "web_search");
    }

    #[test]
    fn client_function_tool_named_web_search_stays_tools_only_with_manifest() {
        // 客户端本地 function 工具 web_search 依然不是 hosted 声明：只有标准
        // hosted 形状（type=web_search / web_search_preview / web_search_20250305）
        // 才贡献 hosted web_search 能力。
        let manifest = hosted_websearch_manifest_for_routing_facts();
        let request = serde_json::json!({
            "model": "MiniMax-M3",
            "messages": [{"role": "user", "content": "search routecodex"}],
            "tools": [{"type": "function", "function": {
                "name": "web_search",
                "description": "client-side web search",
                "parameters": {"type": "object"}
            }}]
        });
        let facts = build_v3_router_request_facts_for_entry_with_control(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            false,
            Some(&manifest),
        );
        assert!(
            facts.capabilities.contains("tools"),
            "client-local function tool must still contribute tools surface: {:?}",
            facts.capabilities
        );
        assert!(
            !facts.capabilities.contains("web_search"),
            "client-local function tool must not force hosted web_search capability: {:?}",
            facts.capabilities
        );
    }

    #[test]
    fn req04_rejects_malformed_previous_response_id_instead_of_starting_fresh() {
        for previous_response_id in [json!(""), json!(42), json!({"id":"resp_1"}), json!([])] {
            let raw = build_v3_server_03_http_request_raw(
                "server".to_string(),
                V3ProviderFailureSessionScope::new("server", "default", "request")
                    .expect("failure scope"),
                "request".to_string(),
                "execution".to_string(),
                "POST".to_string(),
                "/v1/responses".to_string(),
                json!({
                    "model":"gpt-5.5",
                    "previous_response_id": previous_response_id,
                    "input":"hello"
                }),
            );

            let error = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
                .expect_err("malformed previous_response_id must fail before routing");
            assert_eq!(
                error,
                "previous_response_id must be null or a non-empty string"
            );
        }
    }

    #[test]
    fn v3_routing_token_estimate_omits_image_payload_bytes() {
        let base = json!({
            "model": "gpt-5.6-sol",
            "input": [
                {
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "Describe this image." }
                    ]
                }
            ],
            "tools": []
        });
        let with_image = json!({
            "model": "gpt-5.6-sol",
            "input": [
                {
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "Describe this image." },
                        {
                            "type": "input_image",
                            "image_url": {
                                "url": format!("data:image/png;base64,{}", "A".repeat(1_200_000))
                            }
                        }
                    ]
                }
            ],
            "tools": []
        });

        let base_tokens = build_v3_router_request_facts_for_entry(
            &base,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        )
        .input_tokens;
        let image_tokens = build_v3_router_request_facts_for_entry(
            &with_image,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        )
        .input_tokens;

        assert!(
            image_tokens <= base_tokens + 8,
            "V3 routing token estimate must omit image/base64 bytes like the V2 Rust estimator; base={base_tokens}, image={image_tokens}"
        );
    }

    #[test]
    fn v3_routing_facts_use_protocol_image_as_multimodal_signal() {
        let request = json!({
            "model": "gpt-5.6-sol",
            "input": [
                {
                    "role": "user",
                    "content": [
                        {"type": "input_text", "text": "Describe this image."},
                        {"type": "input_image", "image_url": {"url": "data:image/png;base64,AAAA"}}
                    ]
                }
            ],
            "tools": []
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert!(facts.capabilities.contains("multimodal"));
        assert!(facts.capabilities.contains("vision"));
    }

    #[test]
    fn v3_chat_direct_facts_current_turn_image_with_tool_history_routes_multimodal() {
        // 用户 TUI（pocketcode）真实特征：多轮工具历史 + reasoning_content + 当前轮图。
        // direct chat 路径 facts 必须仍识别当前轮图为 multimodal（曾落 default 打到
        // opencode-go 上游 → 400 unknown variant image_url）。
        let raw = build_v3_server_03_http_request_raw(
            "server".to_string(),
            V3ProviderFailureSessionScope::new("server", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/chat/completions".to_string(),
            json!({
                "model": "deepseek-v4-flash",
                "messages": [
                    {"role": "user", "content": "帮我看看当前仓库的改动"},
                    {"role": "assistant", "content": null, "reasoning_content": "思考",
                     "tool_calls": [{"id": "call_1", "type": "function",
                                     "function": {"name": "bash", "arguments": "{}"}}]},
                    {"role": "tool", "tool_call_id": "call_1", "content": " M package.json"},
                    {"role": "user", "content": "好的，继续"},
                    {"role": "assistant", "content": "已看到", "reasoning_content": "确认"},
                    {"role": "user", "content": [
                        {"type": "text", "text": "这张截图里有什么？"},
                        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
                    ]}
                ]
            }),
        );
        let normalized =
            build_v3_chat_req_04_standardized_from_v3_server_03(raw).expect("chat req04 normalize");
        let facts = build_v3_router_request_facts_from_v3_req_04_chat(
            &normalized,
            &hosted_websearch_manifest_for_routing_facts(),
        );
        assert!(
            facts.capabilities.contains("multimodal"),
            "current-turn image with tool history must route multimodal; caps={:?}",
            facts.capabilities
        );
    }

    #[test]
    fn v3_routing_facts_ignore_client_metadata_image_claim_without_protocol_image() {
        let request = json!({
            "model": "gpt-5.6-sol",
            "metadata": {"hasImageAttachment": true},
            "input": [{
                "role": "user",
                "content": [
                    {"type": "input_text", "text": "Describe this image [Image #1]."}
                ]
            }]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert!(!facts.capabilities.contains("multimodal"));
        assert!(!facts.capabilities.contains("vision"));
    }

    #[test]
    fn v3_routing_facts_ignore_client_runtime_control_metadata() {
        let request = json!({
            "model": "gpt-5.5",
            "metadata": {"runtime_control": {"serverToolFollowup": true}},
            "input": [{"role":"user","content":"continue"}]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert_eq!(facts.route_classification.route_name, "thinking");
        assert_eq!(
            facts.route_classification.candidates,
            ["thinking", "default"]
        );
    }

    #[test]
    fn v3_routing_facts_do_not_model_stream_as_capability() {
        let request = json!({
            "model": "gpt-5.5",
            "stream": true,
            "input": [
                {
                    "role": "user",
                    "content": [
                        {"type": "input_text", "text": "ping"}
                    ]
                }
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert!(facts.capabilities.contains("text"));
        assert!(
            !facts.capabilities.contains("streaming"),
            "stream is a transport intent, not a routing/model capability"
        );
    }

    #[test]
    fn v3_routing_facts_do_not_use_reasoning_as_route_signal() {
        let request = json!({
            "model": "gpt-5.5",
            "reasoning": {"effort": "medium"},
            "input": [
                {"role":"user","content":"apply the patch"},
                {
                    "type":"custom_tool_call",
                    "name":"apply_patch",
                    "call_id":"call_patch",
                    "input":"*** Begin Patch\n*** Update File: a\n*** End Patch"
                },
                {
                    "type":"custom_tool_call_output",
                    "call_id":"call_patch",
                    "output":"Done!"
                }
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert_eq!(facts.route_classification.route_name, "coding");
        assert!(!facts.capabilities.contains("coding"));
        assert!(!facts.capabilities.contains("thinking"));
        assert!(!facts.capabilities.contains("reasoning"));
    }

    #[test]
    fn v3_routing_facts_mark_current_user_input_as_thinking() {
        let request = json!({
            "model": "gpt-5.5",
            "input": [{"role":"user","content":"继续按照合同进行修复"}]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert!(
            !facts.capabilities.contains("thinking"),
            "thinking is a route classification, not a target capability: {:?}",
            facts.capabilities
        );
        assert_eq!(facts.route_classification.route_name, "thinking");
        assert_eq!(
            facts.route_classification.candidates,
            ["thinking", "default"]
        );
    }

    #[test]
    fn v3_routing_facts_use_configured_longcontext_threshold() {
        let request = json!({
            "model": "gpt-5.5",
            "input": [{"role":"user","content":"short request"}]
        });

        let below_configured_threshold =
            build_v3_router_request_facts_for_entry(&request, "responses", Some(10_000));
        assert_eq!(
            below_configured_threshold.route_classification.route_name,
            "thinking"
        );

        let at_configured_threshold =
            build_v3_router_request_facts_for_entry(&request, "responses", Some(1));
        assert_eq!(
            at_configured_threshold.route_classification.route_name,
            "longcontext"
        );
        assert_eq!(
            at_configured_threshold.route_classification.candidates,
            ["longcontext", "thinking", "default"]
        );
    }

    #[test]
    fn v3_routing_long_context_ignores_long_completed_history() {
        let request = json!({
            "model": "gpt-5.5",
            "input": [
                {"role":"user","content":"alpha beta gamma delta ".repeat(4_000)},
                {"role":"assistant","content":"history response"},
                {"role":"user","content":"short current request"}
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(&request, "responses", Some(1_000));

        assert!(
            facts.input_tokens >= 1_000,
            "complete request tokens must remain available for provider capacity: {}",
            facts.input_tokens
        );
        assert!(
            facts.current_turn_input_tokens < 1_000
                && facts.current_turn_input_tokens < facts.input_tokens,
            "current-turn tokens must exclude completed history: current={} full={}",
            facts.current_turn_input_tokens,
            facts.input_tokens
        );
        assert_eq!(
            facts.route_classification.route_name, "thinking",
            "completed history must not satisfy the current-turn longcontext threshold"
        );
        assert!(!facts
            .route_classification
            .candidates
            .iter()
            .any(|candidate| candidate == "longcontext"));
    }

    #[test]
    fn v3_routing_long_context_isolation_reaches_public_router_facts_builder() {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.controlled]
bind = "127.0.0.1"
port = 1
routing_group = "controlled"
[providers.mm]
type = "anthropic"
base_url = "https://api.minimaxi.com/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_KEY" }] }
[providers.mm.models.MiniMax-M3]
wire_name = "MiniMax-M3"
capabilities = ["text", "tools"]
[route_groups.controlled.pools.longcontext]
selection = { strategy = "priority" }
match = { precedence = 1, min_input_tokens = 1_000 }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
[route_groups.controlled.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap();
        let raw = build_v3_server_03_http_request_raw(
            "controlled".to_string(),
            V3ProviderFailureSessionScope::new("controlled", "default", "request")
                .expect("failure scope"),
            "request".to_string(),
            "execution".to_string(),
            "POST".to_string(),
            "/v1/responses".to_string(),
            json!({
                "model": "gpt-5.5",
                "input": [
                    {"role":"user","content":"alpha beta gamma delta ".repeat(4_000)},
                    {"role":"assistant","content":"history response"},
                    {"role":"user","content":"short current request"}
                ]
            }),
        );
        let standardized = build_v3_req_04_standardized_responses_from_v3_server_03(raw)
            .expect("Responses req04 must normalize");
        let facts = build_v3_router_request_facts_from_v3_req_04(&standardized, &manifest);

        assert!(
            facts.input_tokens >= 1_000,
            "public builder must preserve complete request capacity tokens: {}",
            facts.input_tokens
        );
        assert!(
            facts.current_turn_input_tokens < 1_000
                && facts.current_turn_input_tokens < facts.input_tokens,
            "public builder must keep current-turn tokens separate from full capacity: current={} full={}",
            facts.current_turn_input_tokens,
            facts.input_tokens
        );
        assert_eq!(
            facts.route_classification.route_name, "thinking",
            "public builder must classify only the current turn"
        );
    }

    #[test]
    fn v3_routing_long_context_uses_active_tool_segment() {
        let request = json!({
            "model": "gpt-5.5",
            "input": [
                {"role":"user","content":"short history"},
                {"role":"assistant","content":"history response"},
                {"role":"user","content":"inspect the current result"},
                {
                    "type":"function_call",
                    "call_id":"call_current",
                    "name":"exec_command",
                    "arguments":"{\"cmd\":\"cargo test\"}"
                },
                {
                    "type":"function_call_output",
                    "call_id":"call_current",
                    "output":"alpha beta gamma delta ".repeat(4_000)
                }
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(&request, "responses", Some(1_000));

        assert_eq!(
            facts.route_classification.route_name, "longcontext",
            "current-turn tool output must count toward the current-turn threshold"
        );
        assert_eq!(
            facts.route_classification.candidates,
            ["longcontext", "tools", "default"]
        );
    }

    #[test]
    fn v3_routing_current_turn_image_survives_history_without_long_context() {
        let request = json!({
            "model": "gpt-5.5",
            "messages": [
                {"role":"user","content":[
                    {"type":"text","text":"alpha beta gamma delta ".repeat(4_000)},
                    {"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}
                ]},
                {"role":"assistant","content":"history response"},
                {"role":"user","content":[
                    {"type":"text","text":"describe this"},
                    {"type":"image_url","image_url":{"url":"data:image/png;base64,BBBB"}}
                ]}
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(&request, "openai_chat", Some(1_000));

        assert!(facts.capabilities.contains("multimodal"));
        assert_eq!(facts.route_classification.route_name, "multimodal");
        assert!(
            !facts
                .route_classification
                .candidates
                .iter()
                .any(|candidate| candidate == "longcontext"),
            "historical content must not trigger longcontext for a short current image turn"
        );
    }

    #[test]
    fn v3_routing_facts_mark_declared_codex_tool_surface_for_tools_pool() {
        let request = json!({
            "model": "gpt-5.5",
            "input": [
                {
                    "role": "developer",
                    "tools": [
                        {"type":"function","name":"exec_command"},
                        {"type":"function","name":"apply_patch"},
                        {"type":"function","name":"tool_search"}
                    ],
                    "type": "additional_tools"
                },
                {"role":"user","content":"继续实现并验证"}
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert_eq!(facts.route_classification.route_name, "thinking");
        assert!(!facts.capabilities.contains("thinking"));
        assert!(facts.capabilities.contains("tools"));
        assert!(!facts.capabilities.contains("coding"));
        assert!(!facts.capabilities.contains("search"));
    }

    #[test]
    fn v3_routing_facts_ignore_stringified_tool_surface_text() {
        let request = json!({
            "model": "gpt-5.5",
            "input": "[{\"role\":\"developer\",\"type\":\"additional_tools\",\"tools\":[{\"type\":\"function\",\"name\":\"exec_command\"}]}]",
            "messages": [{"role":"user","content":"继续实现并验证"}]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert!(!facts.capabilities.contains("tools"));
    }

    #[test]
    fn v3_routing_facts_canonical_web_search_tool_declaration_contributes_capability() {
        // canonical（responses → chat）的 tools 数组含标准 `{"type":"web_search"}`
        // 声明（responses web_search item 转换形状）时必须产生 hosted web_search
        // 能力——真实路由的 facts 在 canonical 上构建（kernel/foundation 传 req04
        // 的 canonical payload），仅检测原始 input part 或 function/custom
        // websearch 名都会漏检 → web_search pool 不命中、落 default（真实故障 20260808）。
        let manifest = hosted_websearch_manifest_for_routing_facts();
        let request = json!({
            "model": "MiniMax-M3",
            "messages": [{"role": "user", "content": "search routecodex"}],
            "tools": [{"type": "web_search"}]
        });
        let facts = build_v3_router_request_facts_for_entry_with_control(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            false,
            Some(&manifest),
        );
        assert!(
            facts.capabilities.contains("web_search"),
            "canonical web_search tool declaration must contribute web_search capability: {:?}",
            facts.capabilities
        );
    }

    #[test]
    fn v3_routing_facts_anthropic_hosted_web_search_20250305_declaration_contributes_capability() {
        // anthropic hosted server tool 风格声明（`{"type":"web_search_20250305",
        // "name":"web_search"}`，MiniMax/Anthropic hosted web_search）与 responses
        // 标准 `{"type":"web_search"}` 是两种 web search capability 形状，都必须
        // 贡献 web_search 路由能力（声明决定路由）——否则 anthropic 入口的 hosted
        // web_search 声明不命中 web_search 池、落 default（真实故障风险）。
        let manifest = hosted_websearch_manifest_for_routing_facts();
        let request = json!({
            "model": "MiniMax-M3",
            "messages": [{"role": "user", "content": "search routecodex"}],
            "tools": [{"type": "web_search_20250305", "name": "web_search"}]
        });
        let facts = build_v3_router_request_facts_for_entry_with_control(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            false,
            Some(&manifest),
        );
        assert!(
            facts.capabilities.contains("web_search"),
            "anthropic hosted web_search_20250305 declaration must contribute web_search capability: {:?}",
            facts.capabilities
        );
    }

    #[test]
    fn v3_routing_facts_canonical_web_search_declaration_contributes_for_any_model() {
        // provider 原生 hosted web_search 声明与请求 model 无关，只要最新消息
        // 是用户消息就贡献 web_search 路由能力；RCC 不再执行本地搜索。
        let manifest = hosted_websearch_manifest_for_routing_facts();
        let request = json!({
            "model": "gpt-5.5",
            "messages": [{"role": "user", "content": "continue"}],
            "tools": [{"type": "web_search"}]
        });
        let facts = build_v3_router_request_facts_for_entry_with_control(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            false,
            Some(&manifest),
        );
        assert!(
            facts.capabilities.contains("web_search"),
            "hosted web_search declaration must contribute for any model: {:?}",
            facts.capabilities
        );
    }

    fn hosted_websearch_manifest_for_routing_facts(
    ) -> routecodex_v3_config::V3Config05ManifestPublished {
        compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.controlled]
bind = "127.0.0.1"
port = 1
routing_group = "controlled"
[providers.mm]
type = "anthropic"
base_url = "https://api.minimaxi.com/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_KEY" }] }
[providers.mm.models.MiniMax-M3]
wire_name = "MiniMax-M3"
capabilities = ["text", "tools", "web_search"]
web_search_execution_mode = "native_remote_search_tool_mix"
[route_groups.controlled.pools.web_search]
selection = { strategy = "priority" }
match = { precedence = 20, required_capabilities = ["web_search"] }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
[route_groups.controlled.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "mm", model = "MiniMax-M3", key = "key1", priority = 1 }]
"#,
            )
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn v3_routing_facts_current_turn_web_search_input_part_contributes_capability() {
        // 当前轮显式 web_search part（Responses input 数组）必须产生 web_search
        // 能力（否则 web_search pool 不命中、落 default——真实故障 20260808）。
        let request = json!({
            "model": "MiniMax-M3",
            "input": [
                {
                    "type": "message",
                    "role": "user",
                    "content": [{"type": "input_text", "text": "search routecodex"}, {"type": "web_search", "query": "routecodex"}]
                }
            ]
        });
        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );
        assert!(
            facts.capabilities.contains("web_search"),
            "responses input web_search part must contribute web_search capability: {:?}",
            facts.capabilities
        );
    }

    #[test]
    fn v3_routing_facts_classify_actual_current_turn_tools() {
        let classify = |name: &str, arguments: serde_json::Value| {
            let request = json!({
                "model": "gpt-5.5",
                "tools": [{"type":"web_search"}],
                "input": [
                    {"role":"user","content":"continue"},
                    {
                        "type":"function_call",
                        "name":name,
                        "call_id":"call_tool",
                        "arguments":arguments
                    },
                    {
                        "type":"function_call_output",
                        "call_id":"call_tool",
                        "output":"ok"
                    }
                ]
            });
            build_v3_router_request_facts_for_entry(
                &request,
                "responses",
                TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            )
        };

        let thinking = classify("exec_command", json!({"cmd":"cat src/lib.rs"}));
        assert_eq!(thinking.route_classification.route_name, "thinking");
        assert!(!thinking.capabilities.contains("thinking"));
        assert!(!thinking.capabilities.contains("web_search"));

        let search = classify("exec_command", json!({"cmd":"rg -n route src"}));
        assert_eq!(search.route_classification.route_name, "search");
        assert!(!search.capabilities.contains("search"));

        let tools = classify("exec_command", json!({"cmd":"cargo test"}));
        assert_eq!(tools.route_classification.route_name, "tools");
        assert!(!tools.capabilities.contains("tools"));

        let web = classify("web_search", json!({"query":"latest release"}));
        assert_eq!(web.route_classification.route_name, "default");
        assert_eq!(web.route_classification.candidates, ["default"]);
        assert!(!web.capabilities.contains("web_search"));
    }

    #[test]
    fn v3_routing_facts_ignore_historical_tools_after_new_user_turn() {
        let request = json!({
            "model": "gpt-5.5",
            "input": [
                {"role":"user","content":"search the repo"},
                {
                    "type":"function_call",
                    "name":"exec_command",
                    "call_id":"call_old",
                    "arguments":{"cmd":"rg -n route src"}
                },
                {"type":"function_call_output","call_id":"call_old","output":"old"},
                {"role":"user","content":"now explain the result"}
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert_eq!(facts.route_classification.route_name, "thinking");
        assert!(!facts.capabilities.contains("thinking"));
        assert!(!facts.capabilities.contains("search"));
        assert!(!facts.capabilities.contains("tools"));
    }

    #[test]
    fn v3_routing_facts_classify_old_failure_sample_as_coding_not_web_search() {
        let request = json!({
            "model": "gpt-5.5",
            "metadata": null,
            "reasoning": {"effort":"medium","summary":"detailed"},
            "tools": [
                {"type":"web_search"},
                {"type":"custom","name":"apply_patch"}
            ],
            "input": [
                {"type":"message","role":"user","content":[{"type":"input_text","text":"continue"}]},
                {
                    "type":"custom_tool_call",
                    "name":"apply_patch",
                    "call_id":"call_019fa961f9cc765083b8b8d3",
                    "input":"*** Update File: v3/crates/routecodex-v3-server/src/lib.rs"
                },
                {
                    "type":"custom_tool_call_output",
                    "call_id":"call_019fa961f9cc765083b8b8d3",
                    "output":"apply_patch verification failed"
                }
            ]
        });

        let facts = build_v3_router_request_facts_for_entry(
            &request,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        assert_eq!(facts.route_classification.route_name, "coding");
        assert!(!facts.capabilities.contains("coding"));
        assert!(!facts.capabilities.contains("web_search"));
        assert_eq!(facts.route_classification.candidates, ["coding", "default"]);
    }

    #[test]
    fn v3_routing_token_estimate_excludes_stringified_media_payload_bytes() {
        let base_input = serde_json::to_string(&json!([
            { "type": "input_text", "text": "Summarize this clip." }
        ]))
        .unwrap();
        let base = json!({
            "model": "gpt-5.6-sol",
            "input": base_input,
            "tools": []
        });
        let base_facts = build_v3_router_request_facts_for_entry(
            &base,
            "responses",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );

        let large_payload = "B".repeat(1_200_000);
        let top_level_cases = [
            serde_json::to_string(&json!([
                { "type": "input_text", "text": "Summarize this clip." },
                { "type": "input_video", "video_url": format!("data:video/mp4;base64,{large_payload}") }
            ]))
            .unwrap(),
            serde_json::to_string(&json!([
                { "type": "input_text", "text": "Summarize this clip." },
                { "type": "input_image", "image_url": format!("data:image/png;base64,{large_payload}") }
            ]))
            .unwrap(),
            serde_json::to_string(&json!([
                { "type": "input_text", "text": "Summarize this clip." },
                { "type": "input_audio", "audio_url": format!("data:audio/wav;base64,{large_payload}") }
            ]))
            .unwrap(),
            format!(
                r#"[{{"type":"input_text","text":"Summarize this clip."}},{{"type":"input_video","video_url":"data:video\/mp4;base64,{large_payload}"}}]"#
            ),
        ];

        let threshold = TEST_LONGCONTEXT_THRESHOLD_TOKENS.expect("longcontext threshold");
        for stringified in top_level_cases {
            let req = json!({
                "model": "gpt-5.6-sol",
                "input": stringified,
                "tools": []
            });
            let facts = build_v3_router_request_facts_for_entry(
                &req,
                "responses",
                TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            );
            assert!(
                facts.input_tokens.saturating_sub(base_facts.input_tokens) <= 12,
                "total base={} media={}",
                base_facts.input_tokens,
                facts.input_tokens
            );
            assert!(
                facts
                    .current_turn_input_tokens
                    .saturating_sub(base_facts.current_turn_input_tokens)
                    <= 12,
                "current_turn base={} media={}",
                base_facts.current_turn_input_tokens,
                facts.current_turn_input_tokens
            );
            assert!(
                facts.input_tokens < threshold,
                "input_tokens={} should stay below {}",
                facts.input_tokens,
                threshold
            );
            assert!(
                facts.current_turn_input_tokens < threshold,
                "current_turn_input_tokens={} should stay below {}",
                facts.current_turn_input_tokens,
                threshold
            );
            assert!(
                !facts
                    .route_classification
                    .candidates
                    .iter()
                    .any(|c| c == "longcontext"),
                "stringified media must not trigger longcontext: {:?}",
                facts.route_classification.candidates
            );
        }

        // Nested function_call_output.output with \u002f escaped stringified media
        // and inlineData bare base64, plus input_text.text stringified media.
        let nested_cases = [
            json!({
                "model": "gpt-5.6-sol",
                "input": [
                    { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Inspect" }] },
                    { "type": "function_call_output", "call_id": "call_1", "output": format!(r#"[{{"type":"input_image","image_url":"data:image\u002fpng;base64,{large_payload}"}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": [
                    { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Inspect" }] },
                    { "type": "function_call_output", "call_id": "call_2", "output": format!(r#"[{{"inline\u0044ata":{{"mimeType":"image/png","\u0064ata":"{large_payload}"}}}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": [
                    { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": format!(r#"[{{"type":"input_video","video_url":"data:video\u002fmp4;base64,{large_payload}"}}]"#) }] }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": [
                    { "type": "input_text", "text": format!(r#"[{{"type":"input_image","image_url":"data:image/png;base64,{large_payload}"}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": [
                    { "type": "input_text", "text": format!(r#"[{{"type":"input_image","image_url":"https://cdn.example/image.png?token={large_payload}"}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": [
                    { "type": "text", "text": format!(r#"[{{"type":"input_video","video_url":{{"url":"https://cdn.example/video.mp4?token={large_payload}"}}}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": serde_json::to_string(&json!([
                    {
                        "type": "message",
                        "role": "user",
                        "content": serde_json::to_string(&json!([
                            { "type": "input_text", "text": "Inspect\n" },
                            { "type": "input_image", "image_url": format!("data:image/png;base64,{large_payload}") }
                        ])).unwrap()
                    }
                ])).unwrap(),
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": serde_json::to_string(&json!([
                    {
                        "type": "message",
                        "role": "user",
                        "content": format!(
                            r#"[{{"type":"input_image","\u0069\u006d\u0061\u0067\u0065\u005f\u0075\u0072\u006c":"https://cdn.example/image.png?token={large_payload}"}}]"#
                        )
                    }
                ])).unwrap(),
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "input": serde_json::to_string(&json!([
                    {
                        "type": "message",
                        "role": "user",
                        "content": format!(
                            r#"[{{"payload":"\u0064\u0061\u0074\u0061\u003a\u0069\u006d\u0061\u0067\u0065\u002fpng;base64,{large_payload}"}}]"#
                        )
                    }
                ])).unwrap(),
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "messages": [
                    { "role": "user", "content": format!(r#"[{{"fileData":{{"mimeType":"image/png","fileUri":"https://example.test/{large_payload}"}}}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "messages": [
                    { "role": "user", "content": format!(r#"[{{"file_data":{{"mime_type":"image/png","file_uri":"https://example.test/{large_payload}"}}}}]"#) }
                ],
                "tools": []
            }),
            json!({
                "model": "gpt-5.6-sol",
                "messages": [
                    {
                        "role": "user",
                        "content": format!(
                            r#"{{"meta":{}{}0{}{},"fileData":{{"mimeType":"image/png","fileUri":"https://example.test/{large_payload}"}}}}"#,
                            "[".repeat(65),
                            "",
                            "",
                            "]".repeat(65)
                        )
                    }
                ],
                "tools": []
            }),
        ];
        for nested_req in nested_cases {
            let nested_facts = build_v3_router_request_facts_for_entry(
                &nested_req,
                "responses",
                TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            );
            assert!(
                nested_facts.input_tokens < threshold,
                "nested media inflated input_tokens={}",
                nested_facts.input_tokens
            );
            assert!(
                nested_facts.current_turn_input_tokens < threshold,
                "nested media triggered threshold: {}",
                nested_facts.current_turn_input_tokens
            );
            assert!(
                !nested_facts
                    .route_classification
                    .candidates
                    .iter()
                    .any(|c| c == "longcontext"),
                "nested stringified media triggered longcontext: {:?}",
                nested_facts.route_classification.candidates
            );
        }

        // Control: equally large ordinary text (including bracket-prefixed prose with quoted media keys)
        // MUST trigger longcontext.
        for ordinary_text in [
            large_payload.clone(),
            format!(r#"[Migration note] replace "image_url": "{large_payload}""#),
            format!(r#"[{{"image_url":"https://example.test/{large_payload}"}},]"#),
            serde_json::to_string(&json!([
                {
                    "type": "message",
                    "role": "user",
                    "content": format!(r#"[{{"image_url":"https://example.test/{large_payload}"}},]"#)
                }
            ])).unwrap(),
            serde_json::to_string(&json!([
                {
                    "type": "message",
                    "role": "user",
                    "content": format!(r#"[{{"image_url\u00e9":"{large_payload}"}}]"#)
                }
            ])).unwrap(),
            format!("[\x0c{{\"image_url\":\"https://example.test/{large_payload}\"}}]"),
        ] {
            let large_text_req = json!({
                "model": "gpt-5.6-sol",
                "input": ordinary_text,
                "tools": []
            });
            let large_text_facts = build_v3_router_request_facts_for_entry(
                &large_text_req,
                "responses",
                TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            );
            assert!(
                large_text_facts.input_tokens >= threshold,
                "large ordinary text should meet total threshold: {}",
                large_text_facts.input_tokens
            );
            assert!(
                large_text_facts.current_turn_input_tokens >= threshold,
                "large ordinary text should meet threshold: {}",
                large_text_facts.current_turn_input_tokens
            );
            assert!(
                large_text_facts
                    .route_classification
                    .candidates
                    .iter()
                    .any(|c| c == "longcontext"),
                "large ordinary text must trigger longcontext: {:?}",
                large_text_facts.route_classification.candidates
            );
        }

        // Gemini user prompt -> model functionCall -> short user tool-output followup must keep
        // the earlier user prompt in current_turn_input_tokens and trigger longcontext, while
        // a genuine new user turn resets current_turn_input_tokens below threshold.
        for followup_part in [
            json!({ "functionResponse": { "name": "lookup", "response": { "ok": true } } }),
            json!({ "type": "tool_output", "text": "ok" }),
            json!({ "type": "functionResponse", "text": "ok" }),
        ] {
            let gemini_tool_followup = json!({
                "contents": [
                    { "role": "user", "parts": [{ "text": large_payload }] },
                    { "role": "model", "parts": [{ "functionCall": { "name": "lookup", "args": {} } }] },
                    { "role": "user", "parts": [followup_part] }
                ]
            });
            let gemini_facts = build_v3_router_request_facts_for_entry(
                &gemini_tool_followup,
                "gemini",
                TEST_LONGCONTEXT_THRESHOLD_TOKENS,
            );
            assert!(
                gemini_facts.current_turn_input_tokens >= threshold,
                "gemini tool followup should retain prompt tokens: {}",
                gemini_facts.current_turn_input_tokens
            );
            assert!(
                gemini_facts
                    .route_classification
                    .candidates
                    .iter()
                    .any(|c| c == "longcontext"),
                "gemini tool followup should route to longcontext: {:?}",
                gemini_facts.route_classification.candidates
            );
        }

        let gemini_new_user = json!({
            "contents": [
                { "role": "user", "parts": [{ "text": large_payload }] },
                { "role": "model", "parts": [{ "text": "ok" }] },
                { "role": "user", "parts": [{ "text": "short new turn" }] }
            ]
        });
        let gemini_new_facts = build_v3_router_request_facts_for_entry(
            &gemini_new_user,
            "gemini",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );
        assert!(gemini_new_facts.current_turn_input_tokens < threshold);
        assert!(!gemini_new_facts
            .route_classification
            .candidates
            .iter()
            .any(|c| c == "longcontext"));

        // Chat user prompt -> assistant tool_use -> user envelope with tool_output must retain
        // the prompt in current_turn_input_tokens and trigger longcontext, while a genuine new
        // user turn resets current_turn_input_tokens below threshold.
        let chat_tool_followup = json!({
            "messages": [
                { "role": "user", "content": large_payload },
                { "role": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "read", "input": {} }] },
                { "role": "user", "content": [{ "type": "tool_output", "text": "ok" }] }
            ]
        });
        let chat_facts = build_v3_router_request_facts_for_entry(
            &chat_tool_followup,
            "openai-chat",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );
        assert!(chat_facts.current_turn_input_tokens >= threshold);
        assert!(chat_facts
            .route_classification
            .candidates
            .iter()
            .any(|c| c == "longcontext"));

        let chat_new_user = json!({
            "messages": [
                { "role": "user", "content": large_payload },
                { "role": "assistant", "content": "ok" },
                { "role": "user", "content": "short new turn" }
            ]
        });
        let chat_new_facts = build_v3_router_request_facts_for_entry(
            &chat_new_user,
            "openai-chat",
            TEST_LONGCONTEXT_THRESHOLD_TOKENS,
        );
        assert!(chat_new_facts.current_turn_input_tokens < threshold);
        assert!(!chat_new_facts
            .route_classification
            .candidates
            .iter()
            .any(|c| c == "longcontext"));
    }
}
