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
#[cfg(test)]
pub(crate) type V3ProviderAttemptSseInnerStream =
    Pin<Box<dyn Stream<Item = crate::shared_parts::V3DirectSourceResult<Vec<u8>>> + Send>>;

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

pub(crate) fn detect_v3_media_kind(
    values: &serde_json::Map<String, Value>,
) -> Option<&'static str> {
    let type_value = values
        .get("type")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if type_value.contains("video") {
        return Some("video");
    }
    if type_value.contains("image") {
        return Some("image");
    }
    if values.contains_key("video_url") {
        return Some("video");
    }
    if values.contains_key("image_url") {
        return Some("image");
    }
    let data = values
        .get("data")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if data.starts_with("data:video/") {
        return Some("video");
    }
    if data.starts_with("data:image/") {
        return Some("image");
    }
    None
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
    .map_err(|error| {
        build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Execution11ProtocolDecision",
            "provider_protocol_unresolved",
            error,
        )
    })?;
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
            return Err(build_v3_error_01_source_raised(
                V3ErrorSourceKind::RuntimeFailure,
                "V3Execution11ProtocolDecision",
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
            return Err(build_v3_error_01_source_raised(
                V3ErrorSourceKind::RuntimeFailure,
                "V3Execution11ProtocolDecision",
                "protocol_same_execution_mode_not_allowed",
                "same protocol selected target requires direct or relay mode but neither is allowed",
            ));
        }
    } else if relay_allowed {
        V3Execution11ProtocolDecisionMode::HubRelay
    } else {
        return Err(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Execution11ProtocolDecision",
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
        other => Err(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Execution11ProtocolDecision",
            "entry_protocol_unresolved",
            format!("unsupported entry protocol for protocol decision: {other}"),
        )),
    }
}

#[cfg(test)]
#[path = "nodes/tests.rs"]
mod tests;
