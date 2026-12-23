use crate::V3ProviderError;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use provider_compat_core::namespace_identity::NamespaceToolAliases;
use provider_compat_core::namespace_tools::{
    push_unique_provider_function_tool, NamespaceToolIdentityRegistry,
};
use routecodex_v3_config::internal::is_v3_gpt_family_model;
use routecodex_v3_config::{
    V3ProviderAuthEntryManifest, V3ProviderRequestCleanupAuthoringConfig, V3ResponsesTransportKind,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

/// Protocol name recognized by the shared namespace-tool flattener for Responses wire
/// function shape (`{type:"function", name, description?, parameters?, strict?}`).
const RESPONSES_WIRE_PROTOCOL_NAME: &str = "openai-responses";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ProviderAuthSecretHandle {
    Environment(String),
    TokenFile(String),
    /// 集中 secret 文件（每行 `name = value`），按 key 名取值。
    SecretFile {
        path: String,
        key: String,
    },
    ApiKey(String),
    OAuth(routecodex_v3_oauth::V3OAuthDeclaration),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderAuthHandle {
    pub alias: String,
    pub secret: V3ProviderAuthSecretHandle,
}

/// Convert one compiled provider auth declaration into the transport auth
/// handle. This function only carries declarations; it never reads a token or
/// calls OAuth refresh.
pub fn v3_provider_auth_handle_from_manifest_entry(
    alias: impl Into<String>,
    entry: &V3ProviderAuthEntryManifest,
) -> Result<V3ProviderAuthHandle, String> {
    let secret = v3_provider_auth_secret_handle_from_declaration_fields(
        entry.oauth_declaration.as_ref(),
        entry.env.as_deref(),
        entry.token_file.as_deref(),
        entry.secret_file.as_deref(),
        entry.secret_key.as_deref(),
        entry.api_key.as_deref(),
        &entry.alias,
    )?;
    Ok(V3ProviderAuthHandle {
        alias: alias.into(),
        secret,
    })
}

pub fn v3_provider_auth_secret_handle_from_declaration_fields(
    oauth_declaration: Option<&routecodex_v3_oauth::V3OAuthDeclaration>,
    env: Option<&str>,
    token_file: Option<&str>,
    secret_file: Option<&str>,
    secret_key: Option<&str>,
    api_key: Option<&str>,
    alias: &str,
) -> Result<V3ProviderAuthSecretHandle, String> {
    if let Some(declaration) = oauth_declaration {
        if env.is_some()
            || token_file.is_some()
            || secret_file.is_some()
            || secret_key.is_some()
            || api_key.is_some()
        {
            return Err(format!(
                "provider auth {} mixes OAuth with legacy secret handles",
                alias
            ));
        }
        return Ok(V3ProviderAuthSecretHandle::OAuth(declaration.clone()));
    }

    match (env, token_file, secret_file, secret_key, api_key) {
        (Some(name), None, None, None, None) => {
            Ok(V3ProviderAuthSecretHandle::Environment(name.to_string()))
        }
        (None, Some(path), None, None, None) => {
            Ok(V3ProviderAuthSecretHandle::TokenFile(path.to_string()))
        }
        (None, None, Some(path), Some(key), None) => Ok(V3ProviderAuthSecretHandle::SecretFile {
            path: path.to_string(),
            key: key.to_string(),
        }),
        (None, None, None, None, Some(value)) => {
            Ok(V3ProviderAuthSecretHandle::ApiKey(value.to_string()))
        }
        _ => Err(format!(
            "provider auth {} must define exactly one compiled secret handle",
            alias
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesProviderTarget {
    pub provider_id: String,
    pub interface_id: String,
    pub provider_type: String,
    pub base_url: String,
    pub canonical_model_id: String,
    pub wire_model: String,
    /// 配置声明的 provider 兼容契约（如 opencode-go 的
    /// `responses:deepseek-console-go`）；wire 层按契约能力分支，不按部署身份分支。
    pub compatibility_profile: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub auth: V3ProviderAuthHandle,
    pub responses_transport: V3ResponsesTransportKind,
    pub websocket_v2_url: Option<String>,
    pub provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig,
    /// 请求建立和非流式 body 超时（毫秒）。SSE 使用首帧与帧间空闲超时。
    pub request_timeout_ms: u64,
    /// provider SSE 首帧/帧间隔超时（毫秒）；None = 默认 30s。
    pub sse_first_frame_timeout_ms: Option<u64>,
    pub initial_concurrency_budget: u32,
    /// Retained for config compatibility only; business requests do not wait on concurrency.
    pub concurrency_acquire_timeout_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ResponsesStreamIntent {
    Json,
    Sse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ResponsesRequestEndpoint {
    Responses,
    Compact,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3Provider12ResponsesWirePayload {
    request_id: String,
    target: V3ResponsesProviderTarget,
    stream_intent: V3ResponsesStreamIntent,
    endpoint: V3ResponsesRequestEndpoint,
    body: Value,
    custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
    namespace_identities: NamespaceToolAliases,
}

impl V3Provider12ResponsesWirePayload {
    pub fn with_stream_intent(mut self, intent: V3ResponsesStreamIntent) -> Self {
        self.stream_intent = intent;
        self
    }
    pub fn namespace_identities(&self) -> &NamespaceToolAliases {
        &self.namespace_identities
    }
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn target(&self) -> &V3ResponsesProviderTarget {
        &self.target
    }

    pub fn stream_intent(&self) -> V3ResponsesStreamIntent {
        self.stream_intent
    }

    pub fn endpoint(&self) -> V3ResponsesRequestEndpoint {
        self.endpoint
    }

    pub fn body(&self) -> &Value {
        &self.body
    }

    pub fn body_mut(&mut self) -> &mut Value {
        &mut self.body
    }

    pub fn custom_tool_function_binding(
        &self,
    ) -> Option<&provider_compat_core::CustomToolFunctionBinding> {
        self.custom_tool_function_binding.as_ref()
    }

    pub fn with_custom_tool_function_binding(
        mut self,
        binding: Option<provider_compat_core::CustomToolFunctionBinding>,
    ) -> Self {
        self.custom_tool_function_binding = binding;
        self
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        String,
        V3ResponsesProviderTarget,
        V3ResponsesStreamIntent,
        V3ResponsesRequestEndpoint,
        Value,
    ) {
        (
            self.request_id,
            self.target,
            self.stream_intent,
            self.endpoint,
            self.body,
        )
    }
}

pub fn build_v3_provider_12_responses_wire_payload(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    current_request_body: Value,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_v3_provider_12_responses_wire_payload_for_endpoint(
        request_id,
        target,
        current_request_body,
        V3ResponsesRequestEndpoint::Responses,
    )
}

pub fn build_v3_provider_12_responses_compact_wire_payload(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    current_request_body: Value,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_v3_provider_12_responses_wire_payload_for_endpoint(
        request_id,
        target,
        current_request_body,
        V3ResponsesRequestEndpoint::Compact,
    )
}

fn build_v3_provider_12_responses_wire_payload_for_endpoint(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    current_request_body: Value,
    endpoint: V3ResponsesRequestEndpoint,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_responses_wire_payload_with_registry(
        request_id,
        target,
        current_request_body,
        endpoint,
        None,
        RequestCipherOwner::Provider12,
        true,
    )
}

/// Package a standard request after provider compat without rebuilding source identities.
pub fn build_v3_provider_12_responses_wire_payload_with_registry(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    body: Value,
    registry: NamespaceToolIdentityRegistry,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_v3_provider_12_responses_wire_payload_with_registry_and_image_gate(
        request_id, target, body, registry, true,
    )
}

/// Package a standard request after provider compat with explicit current-turn
/// inline data-image validation gating so multi-candidate failover validates once.
pub fn build_v3_provider_12_responses_wire_payload_with_registry_and_image_gate(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    body: Value,
    registry: NamespaceToolIdentityRegistry,
    validate_current_turn_data_images: bool,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_responses_wire_payload_with_registry(
        request_id,
        target,
        body,
        V3ResponsesRequestEndpoint::Responses,
        Some(registry),
        RequestCipherOwner::Provider12,
        validate_current_turn_data_images,
    )
}

pub fn build_v3_provider_12_responses_wire_payload_with_registry_for_endpoint(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    body: Value,
    registry: NamespaceToolIdentityRegistry,
    endpoint: V3ResponsesRequestEndpoint,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_responses_wire_payload_with_registry(
        request_id,
        target,
        body,
        endpoint,
        Some(registry),
        RequestCipherOwner::Provider12,
        true,
    )
}

enum RequestCipherOwner {
    Provider12,
    DirectTransport,
}

/// Intermediate Direct projection only. Transport13 applies the selected
/// route's cipher permission before the request can be dispatched.
pub fn project_v3_direct_responses_wire_before_transport(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    body: Value,
    registry: NamespaceToolIdentityRegistry,
    endpoint: V3ResponsesRequestEndpoint,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    build_responses_wire_payload_with_registry(
        request_id,
        target,
        body,
        endpoint,
        Some(registry),
        RequestCipherOwner::DirectTransport,
        true,
    )
}

fn build_responses_wire_payload_with_registry(
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    current_request_body: Value,
    endpoint: V3ResponsesRequestEndpoint,
    standard_registry: Option<NamespaceToolIdentityRegistry>,
    cipher_owner: RequestCipherOwner,
    validate_current_turn_data_images: bool,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    let request_id = request_id.into();
    let stream_intent = match current_request_body
        .as_object()
        .ok_or_else(|| V3ProviderError::InvalidWireBody {
            request_id: request_id.clone(),
        })?
        .get("stream")
    {
        None | Some(Value::Bool(false)) => V3ResponsesStreamIntent::Json,
        Some(Value::Bool(true)) => V3ResponsesStreamIntent::Sse,
        Some(_) => {
            return Err(V3ProviderError::InvalidStreamIntent {
                request_id: request_id.clone(),
            })
        }
    };
    if endpoint == V3ResponsesRequestEndpoint::Compact
        && stream_intent == V3ResponsesStreamIntent::Sse
    {
        return Err(V3ProviderError::InvalidStreamIntent { request_id });
    }
    WirePreSendOperator::from_config(WirePreSendConfig {
        validate_current_turn_data_images,
    })
    .apply(&request_id, &current_request_body)?;
    let actual_model = current_request_body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    if actual_model.as_deref() != Some(target.wire_model.as_str()) {
        return Err(V3ProviderError::ProviderModelBindingMismatch {
            request_id,
            provider_id: target.provider_id.clone(),
            expected_model: target.wire_model.clone(),
            actual_model,
        });
    }
    let already_projected = standard_registry.is_some();
    let registry = match standard_registry {
        Some(registry) => registry,
        None => NamespaceToolIdentityRegistry::from_request(
            &current_request_body,
            if target.provider_type == "openai_chat" {
                "openai-chat"
            } else {
                RESPONSES_WIRE_PROTOCOL_NAME
            },
        )
        .map_err(|detail| V3ProviderError::NamespaceToolFlattenFailed {
            request_id: request_id.clone(),
            detail,
        })?,
    };
    let namespace_identities = registry.restore_aliases();
    let mut body = if already_projected {
        current_request_body
    } else {
        expand_namespace_tools_in_responses_wire_body(
            &request_id,
            &target.provider_type,
            current_request_body,
            &registry,
        )?
    };
    normalize_cc_sol_empty_tool_search_results(&mut body, &target);
    normalize_deepseek_thinking_tool_choice(&mut body, &target);
    // Standalone and Relay callers retain the Provider12 model contract.
    // Direct runs its selected permission in Transport13 after shape conversion.
    if !is_v3_gpt_family_model(&target.canonical_model_id) {
        if matches!(cipher_owner, RequestCipherOwner::Provider12) {
            apply_v3_request_cipher_policy(&mut body, false);
        }
        let deepseek_compat = target.canonical_model_id == "deepseek-v4-flash"
            || target.wire_model == "deepseek-v4-flash";
        normalize_v3_request_reasoning_text(&mut body, deepseek_compat);
        // junction 合成 reasoning 只属于已证实的 opencode-go/Console Go 网关：
        // compatibility profile（responses:deepseek-console-go）锁网关契约
        // （请求侧 custom->function 工具映射 + 响应侧回射也按同一 profile
        // 门控），deepseek-v4-flash 额外锁 400 的已证实载体——该失败只在
        // deepseek thinking 模式下被证实，其他模型即使走同一网关也不追加
        // 未经证明的条目。
        if deepseek_compat
            && target.compatibility_profile.as_deref() == Some("responses:deepseek-console-go")
        {
            // 先做 call/output 配对归一（Console Go Chat 降级契约），再做
            // junction reasoning 合成；两者同属已证实的 opencode-go/Console Go
            // 网关契约。call/output 配对约束与 reasoning effort 无关；reasoning
            // junction 仍只在 thinking 模式开启。
            normalize_v3_deepseek_console_go_tool_output_pairing(&mut body);
            if v3_wire_payload_is_thinking_mode(&body) {
                insert_v3_deepseek_interleaved_tool_segment_reasoning(&mut body);
            }
        }
    }
    // 独立的 provider 私契约：DeepSeek 官方 Responses（`responses:deepseek-official`）
    // 在 thinking 模式下要求工具续接请求回传历史 reasoning 明文，否则上游 400
    // `The reasoning_text in the thinking mode must be passed back to the API.`。
    // 该契约按 provider 声明的 profile 门控，不能挂在 `is_v3_gpt_family_model`
    // 分支上：路由路径的 canonical/requested 模型是客户端模型（gpt 家族），而
    // wire_model 才是 deepseek-flash，挂错分支会让契约在真实路由上失效。
    ensure_v3_official_deepseek_reasoning_text(&mut body, &target);
    Ok(V3Provider12ResponsesWirePayload {
        namespace_identities,
        request_id,
        target,
        stream_intent,
        endpoint,
        body,
        custom_tool_function_binding: None,
    })
}

/// Direct 和 Relay 共用的响应密文清理算子。
/// `preserve_anthropic_signature=true` 仅由 typed Anthropic provider source
/// 派生，保留 Anthropic thinking/redacted thinking signature。其余场景递归删除
/// 非工具业务子树中的 `encrypted_content` 字段和 Responses `content` 数组中的
/// `type=encrypted_content` 协议 part，保证跨 provider 密文不进入客户端。
/// 工具调用与工具结果可能携带结构化参数或业务字段，必须完整保留。响应侧是密文
/// 治理的唯一入口；本 hook 只消费判定结果。
pub fn apply_v3_response_cipher_policy(payload: &mut Value, preserve_anthropic_signature: bool) {
    if preserve_anthropic_signature {
        strip_v3_response_anthropic_signature_excluding_protocol_cipher(payload);
    } else {
        strip_v3_response_encrypted_fields_recursive(payload, true);
    }
}

/// Chat wire（OpenAiChat/Gemini）的 reasoning 业务形状保留：只有 Codex 本地密文
/// 形状（`rsn_` / `gAAAA` 前缀）会删除，其他 `encrypted_content` 是 provider 业务
/// 数据，必须原样进入客户端（b878f6c 黑盒契约）。
pub fn apply_v3_chat_reasoning_cipher_policy(payload: &mut Value) {
    strip_v3_response_encrypted_fields_recursive(payload, false);
}

/// 请求侧密文防御（direct 与 relay 共用，仅用于 Responses wire）：
/// `retain_request_cipher=true`（仅 gpt 模型且路由只有单一 provider 候选时，
/// Direct 调用方用 `is_v3_retain_request_cipher` 算好传入）保留
/// `reasoning.encrypted_content`；非单 provider 路由（含 gpt 模型）与非 gpt
/// 模型均剥离无法跨 provider 解密的 `reasoning.encrypted_content`。不对 Responses
/// reasoning 注入合成 `text`。`agent_message` 的 opaque content 属于业务历史，
/// 只由选中目标的显式 provider compat profile 决定是否可表示。
pub fn apply_v3_request_cipher_policy(body: &mut Value, retain_request_cipher: bool) {
    if retain_request_cipher {
        return;
    }
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    for item in input.iter_mut() {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) == Some("reasoning") {
            obj.remove("encrypted_content");
        }
    }
}

/// 响应侧递归删除 reasoning 密文字段。`strip_all=true`（Responses wire）不按密文
/// 形状判定，删除所有非工具 `encrypted_content`；`strip_all=false`（Chat wire）
/// 只删除 Codex 本地密文前缀。工具调用与工具结果属于业务数据，必须原样保留。
fn strip_v3_response_encrypted_fields_recursive(value: &mut Value, strip_all: bool) {
    use CipherLocation::{Envelope, Root};
    // @table:decisions object=ResponseCipherLocation module=response-projection
    #[rustfmt::skip]
    const ROOTS: &[(Option<&str>, i32, CipherLocation)] = &[
        (Some("response.created"), 0, Envelope),
        (Some("response.queued"), 0, Envelope),
        (Some("response.in_progress"), 0, Envelope),
        (Some("response.completed"), 0, Envelope),
        (Some("response.done"), 0, Envelope),
        (Some("response.incomplete"), 0, Envelope),
        (Some("response.failed"), 0, Envelope),
        (None, 1, Root),
    ];
    let kind = value.get("type").and_then(Value::as_str);
    let location = routecodex_v3_config::table_fsm::precedence(ROOTS, |(event, rank, _)| {
        event
            .is_none_or(|event| strip_all && kind == Some(event))
            .then_some(*rank)
    })
    .expect("response envelope declarations must be unique")
    .expect("cipher projection requires a root for each protocol")
    .2;
    strip_v3_response_encrypted_fields(value, strip_all, location);
}

#[test]
fn response_cipher_output_uses_only_the_protocol_envelope() {
    let reasoning = json!({"type":"reasoning","id":"r","encrypted_content":"private"});
    let tool = json!({"type":"function_call_output","output":{"response":{"output":[reasoning]}}});
    for event in ["response.completed", "response.done", "response.incomplete"] {
        let mut payload = json!({
            "type":event,
            "response":{"output":[reasoning,tool]},
            "metadata":{"response":{"output":[reasoning]}}
        });
        apply_v3_response_cipher_policy(&mut payload, false);
        assert_eq!(payload["response"]["output"], json!([tool]));
        assert_eq!(payload["metadata"]["response"]["output"][0]["id"], "r");
    }
    let mut ordinary = json!({"type":"custom","response":{"output":[reasoning]}});
    apply_v3_response_cipher_policy(&mut ordinary, false);
    assert_eq!(ordinary["response"]["output"][0]["id"], "r");
}

/// 对 typed Anthropic source 只保留 `type=reasoning` 上的非空字符串签名载体；
/// 其余非工具对象上的 `encrypted_content` 字段和独立 `type=encrypted_content`
/// 协议 part 都删除。工具业务子树按现有 owner 边界完整保留。
fn strip_v3_response_anthropic_signature_excluding_protocol_cipher(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(is_v3_responses_tool_business_item)
            {
                return;
            }
            let is_reasoning = map.get("type").and_then(Value::as_str) == Some("reasoning");
            let keep_signature = is_reasoning
                && matches!(
                    map.get("encrypted_content"),
                    Some(Value::String(signature)) if !signature.trim().is_empty()
                );
            if !keep_signature {
                map.remove("encrypted_content");
            }
            for child in map.values_mut() {
                strip_v3_response_anthropic_signature_excluding_protocol_cipher(child);
            }
        }
        Value::Array(items) => {
            items.retain(|item| {
                item.get("type").and_then(Value::as_str) != Some("encrypted_content")
            });
            for item in items {
                strip_v3_response_anthropic_signature_excluding_protocol_cipher(item);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CipherLocation {
    Envelope,
    Root,
    Output,
    Content,
    Other,
}

fn has_reasoning_material(item: &Value) -> bool {
    item.as_object().is_some_and(|map| {
        map.iter().any(|(key, value)| match key.as_str() {
            "type" | "id" | "status" | "output_index" => false,
            "summary" | "content" => match value {
                Value::Null => false,
                Value::String(s) => !s.trim().is_empty(),
                Value::Array(parts) => parts.iter().any(|part| {
                    !matches!(
                        part.get("type").and_then(Value::as_str),
                        Some("summary_text" | "reasoning_text")
                    ) || !part
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.trim().is_empty())
                        || part.as_object().is_some_and(|obj| obj.len() > 2)
                }),
                _ => true,
            },
            _ => true,
        })
    })
}

fn keep_response_output(item: &Value, removed: bool) -> bool {
    use routecodex_v3_config::table_fsm::{decide, Mode};
    #[derive(Clone, Copy)]
    enum Action {
        Keep,
        Drop,
    }
    type ResponseCipherOutputRuleRow = (bool, (Option<bool>, Option<bool>), Action);
    use Action::*;
    // @table:decisions object=ResponseCipherOutput module=response-projection
    #[rustfmt::skip]
    const RULES: &[ResponseCipherOutputRuleRow] = &[
        (false, (None, None), Keep),
        (true, (Some(false), None), Keep),
        (true, (Some(true), Some(true)), Keep),
        (true, (Some(true), Some(false)), Drop),
    ];
    let reasoning = item.get("type").and_then(Value::as_str) == Some("reasoning");
    let has_material = std::cell::LazyCell::new(|| has_reasoning_material(item));
    let plan = decide(
        RULES,
        Mode::Unique,
        |(kind, (cipher, material), _)| {
            *kind == reasoning
                && cipher.is_none_or(|c| c == removed)
                && material.is_none_or(|m| m == *has_material)
        },
        |row| Ok(row.2),
    )
    .expect("response cipher output rules partition all cases");
    matches!(plan[0], Keep)
}

// Report only a direct field removal or a protocol part in this item's own content.
fn strip_v3_response_encrypted_fields(
    value: &mut Value,
    strip_all: bool,
    location: CipherLocation,
) -> bool {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str).is_some_and(|kind| {
                is_v3_responses_tool_business_item(kind) || (strip_all && kind == "compaction")
            }) {
                return false;
            }
            let remove = match map.get("encrypted_content") {
                None => false,
                Some(Value::String(cipher)) => {
                    strip_all || cipher.starts_with("rsn_") || cipher.starts_with("gAAAA")
                }
                Some(_) => strip_all,
            };
            if remove {
                map.remove("encrypted_content");
            }
            let mut removed = remove;
            for (key, child) in map.iter_mut() {
                let child_location = match key.as_str() {
                    "response" if location == CipherLocation::Envelope => CipherLocation::Root,
                    "content" if child.is_array() => CipherLocation::Content,
                    "output" if location == CipherLocation::Root && strip_all => {
                        CipherLocation::Output
                    }
                    _ => CipherLocation::Other,
                };
                let changed = strip_v3_response_encrypted_fields(child, strip_all, child_location);
                removed |= child_location == CipherLocation::Content && changed;
            }
            removed
        }
        Value::Array(items) => {
            let before = items.len();
            if strip_all && location == CipherLocation::Content {
                items.retain(|item| {
                    item.get("type").and_then(Value::as_str) != Some("encrypted_content")
                });
            }
            items.retain_mut(|item| {
                let removed =
                    strip_v3_response_encrypted_fields(item, strip_all, CipherLocation::Other);
                location != CipherLocation::Output || keep_response_output(item, removed)
            });
            before != items.len()
        }
        _ => false,
    }
}

// @table:decisions object=ResponsesToolBusinessItems module=response-projection
const RESPONSES_TOOL_BUSINESS_ITEMS: &[(&str, bool)] = &[
    ("function_call", true),
    ("function_call_output", true),
    ("custom_tool_call", true),
    ("custom_tool_call_output", true),
    ("local_shell_call", true),
    ("local_shell_call_output", true),
    ("web_search_call", true),
    ("file_search_call", true),
    ("code_interpreter_call", true),
    ("computer_call", true),
    ("computer_call_output", true),
    ("mcp_call", true),
    ("mcp_list_tools", true),
    ("mcp_approval_request", true),
    ("mcp_approval_response", true),
    ("tool_search_call", true),
    ("tool_search_output", true),
    ("apply_patch_call", true),
    ("apply_patch_call_output", true),
    ("image_generation_call", true),
];

fn is_v3_responses_tool_business_item(item_type: &str) -> bool {
    routecodex_v3_config::table_fsm::contains_key(RESPONSES_TOOL_BUSINESS_ITEMS, item_type)
}

/// DeepSeek 官方 Responses（provider 声明 profile `responses:deepseek-official`）
/// 的 reasoning 回传契约，唯一 owner。
///
/// 上游在 thinking 模式下要求工具续接请求把历史 reasoning 明文带回，否则 400
/// `The reasoning_text in the thinking mode must be passed back to the API.`
/// （实测：HTTP 400 invalid_request_error）。官方端点接受 `summary` 与 `content`
/// 并存，因此这里只补全明文表示，不删除 `summary`/`text`/`reasoning_content`；
/// 已有明文 content 时保持字节不变；无任何明文时使用既有确定性占位符（上游接受
/// 占位符，缺 `reasoning_text` 才 400）。密文对官方端点无效，统一剥离。
///
/// 门控只看 provider 声明的 profile：路由路径的 canonical/requested 模型是
/// 客户端模型（gpt 家族），provider 实际模型在 `wire_model`，按模型命名判定
/// 会让该契约在真实路由上失效。
fn ensure_v3_official_deepseek_reasoning_text(
    body: &mut Value,
    target: &V3ResponsesProviderTarget,
) {
    if target.compatibility_profile.as_deref() != Some("responses:deepseek-official") {
        return;
    }
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    for item in input.iter_mut() {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("reasoning") {
            continue;
        }
        obj.remove("encrypted_content");
        // 明文可用性由每个 content part 的真实 `text` 判定，而不是“至少一个
        // part 有文本”：`[{"type":"reasoning_text","text":""}]` 和缺 `text`
        // 的 part 都会被上游拒绝（实测缺 `text` 400 missing field `text`），
        // 只要出现一个不可回传 part 就重建为单条可用 `reasoning_text`。
        let content_has_only_usable_text = obj
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                !items.is_empty()
                    && items.iter().all(|item| {
                        item.get("text")
                            .and_then(Value::as_str)
                            .is_some_and(|text| !text.is_empty())
                    })
            });
        if !content_has_only_usable_text {
            let plain = join_v3_reasoning_plain_text(obj);
            let text = if plain.is_empty() {
                "[thinking redacted]".to_string()
            } else {
                plain
            };
            obj.insert(
                "content".to_string(),
                json!([{"type": "reasoning_text", "text": text}]),
            );
        }
    }
}

/// 非 GPT 目标的 reasoning 明文形状。DeepSeek/opencode 目标（deepseek_compat）
/// 额外做统一重写：opencode/DeepSeek 网关把 Responses reasoning 转 Chat 时只认
/// `content:[{type:"reasoning_text",text}]`（对应官方 `reasoning_content` 回传
/// 规则），`summary`、顶层 `text`、`encrypted_content` 形态都会让上游 400
/// （`reasoning_text must be passed back`）。重写确定性执行，同一请求反复构建
/// wire 输出字节不变，保证上游缓存前缀稳定。
fn normalize_v3_request_reasoning_text(body: &mut Value, deepseek_compat: bool) {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    for item in input.iter_mut() {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("reasoning") {
            continue;
        }
        if deepseek_compat {
            let plain = join_v3_reasoning_plain_text(obj);
            let text = if plain.is_empty() {
                "[thinking redacted]".to_string()
            } else {
                plain
            };
            obj.insert(
                "content".to_string(),
                json!([{"type": "reasoning_text", "text": text}]),
            );
            obj.remove("summary");
            obj.remove("text");
            obj.remove("reasoning_content");
        } else {
            // 无任何明文（summary/content/text/
            // reasoning_content 均缺失/空/null）时补 `[thinking redacted]`
            // 占位，保持该条 assistant reasoning 表示存在。
            let has_plain_content = ["summary", "content", "text", "reasoning_content"]
                .iter()
                .any(|key| {
                    obj.get(*key).is_some_and(|value| {
                        !(value.is_null()
                            || value.as_str().is_some_and(str::is_empty)
                            || (value.is_array() && value.as_array().is_some_and(Vec::is_empty)))
                    })
                });
            if !has_plain_content {
                obj.insert(
                    "text".to_string(),
                    Value::String("[thinking redacted]".to_string()),
                );
            }
        }
    }
}

/// 提取 reasoning 条目的明文表示；真实 content 优先，但不能覆盖历史 summary
/// 的确定性 `[thinking redacted]` 占位；全空返回空串。
fn join_v3_reasoning_plain_text(obj: &Map<String, Value>) -> String {
    if let Some(Value::Array(items)) = obj.get("content") {
        let joined = items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<String>();
        if !joined.is_empty() && joined != "[thinking redacted]" {
            return joined;
        }
    }
    for key in ["summary", "text", "reasoning_content"] {
        if let Some(Value::Array(items)) = obj.get(key) {
            let mut joined = String::new();
            for item in items {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    joined.push_str(text);
                }
            }
            if !joined.is_empty() {
                return joined;
            }
        }
    }
    if let Some(Value::Array(items)) = obj.get("content") {
        let joined = items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<String>();
        if !joined.is_empty() {
            return joined;
        }
    }
    for key in ["text", "reasoning_content"] {
        if let Some(text) = obj.get(key).and_then(Value::as_str) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

/// thinking 模式判定：`reasoning.effort` 或顶层 `reasoning_effort` 非空且
/// 非 "none" 才视为 thinking（`{"effort":"none"}` 显式关闭推理不是 thinking）。
fn v3_wire_payload_is_thinking_mode(body: &Value) -> bool {
    let effort = body
        .get("reasoning")
        .and_then(|reasoning| reasoning.get("effort"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "none");
    if effort.is_some() {
        return true;
    }
    body.get("reasoning_effort")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|value| !value.is_empty() && value != "none")
}

/// Console Go 网关把 Responses input 转 Chat 时按 `call -> 最近 output` 配对；
/// call 与其 output 之间的 assistant 文本消息会打断配对，导致上游 400
/// `No tool output found for tool call ...`（DeepSeek 原生 API 接受该交错，
/// 只有 Console Go 的 Chat 降级不接受）。把每个工具 run（一个或多个连续
/// calls + 其 outputs，窗口内只含 calls/outputs/assistant 文本消息）内的
/// assistant 文本消息和 reasoning 块移动到该 run 最后一个 output 之后，保持相对顺序；
/// calls 与 outputs 原序不动。Console Go 的 Chat 降级不接受 reasoning 插在
/// function_call 与 function_call_output 之间，否则仍会触发 400。
/// 纯函数、确定性，同一请求反复构建 wire 输出字节不变。
fn normalize_v3_deepseek_console_go_tool_output_pairing(body: &mut Value) {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let mut pending_calls = 0usize;
    let mut run_assistant: Vec<Value> = Vec::new();
    let mut index = 0usize;
    while index < input.len() {
        let kind = input[index].get("type").and_then(Value::as_str);
        match kind {
            Some("function_call" | "custom_tool_call") => {
                if pending_calls == 0 {
                    run_assistant.clear();
                }
                pending_calls += 1;
                index += 1;
            }
            Some("function_call_output" | "custom_tool_call_output") => {
                pending_calls = pending_calls.saturating_sub(1);
                index += 1;
                if pending_calls == 0 && !run_assistant.is_empty() {
                    let tail_len = run_assistant.len();
                    let insert_at = index;
                    for message in run_assistant.drain(..) {
                        input.insert(insert_at, message);
                    }
                    index += tail_len;
                }
            }
            Some("message" | "reasoning") => {
                let role = input[index]
                    .get("role")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let is_assistant_message =
                    kind == Some("message") && role.as_deref() == Some("assistant");
                let is_reasoning = kind == Some("reasoning");
                if pending_calls > 0 && (is_assistant_message || is_reasoning) {
                    let message = input.remove(index);
                    run_assistant.push(message);
                    // 索引不前进：后续条目前移，继续扫描同一位置。
                } else {
                    if role.as_deref() == Some("user") && !run_assistant.is_empty() {
                        // 未闭合 run 遇到轮边界：先放回已收集消息，不丢数据。
                        let tail_len = run_assistant.len();
                        let insert_at = index;
                        for message in run_assistant.drain(..) {
                            input.insert(insert_at, message);
                        }
                        index += tail_len;
                    }
                    if role.as_deref() == Some("user") {
                        pending_calls = 0;
                    }
                    index += 1;
                }
            }
            _ => {
                index += 1;
            }
        }
    }
    // 畸形输入：pending calls 未闭合时把 run 内 assistant 消息追加到末尾，
    // 不丢数据、确定性输出。
    if !run_assistant.is_empty() {
        input.append(&mut run_assistant);
    }
}

/// DeepSeek thinking mode 的交错工具段兼容：opencode-go Console Go 网关把
/// Responses input 转 Chat 时，`function_call_output/custom_tool_call_output`
/// 后直接跟随的 `function_call/custom_tool_call` 会生成新的 assistant tool_calls
/// 消息，thinking mode 下该消息必须附着 reasoning（官方 400
/// `reasoning_text must be passed back`）。在 output->call 交界插入继承最近一条
/// reasoning 明文（无前文时用确定性占位符）的 reasoning 条目；规则只依赖相邻
/// item 类型，纯函数、确定性，同一请求重复构建 wire 字节不变。
// @table:decisions object=DeepSeekReasoningContinuationOutputItems module=response-projection
const DEEPSEEK_REASONING_CONTINUATION_OUTPUT_ITEMS: &[(&str, bool)] = &[
    ("function_call_output", true),
    ("custom_tool_call_output", true),
];
// @table:decisions object=DeepSeekReasoningContinuationCallItems module=response-projection
const DEEPSEEK_REASONING_CONTINUATION_CALL_ITEMS: &[(&str, bool)] =
    &[("function_call", true), ("custom_tool_call", true)];

fn insert_v3_deepseek_interleaved_tool_segment_reasoning(body: &mut Value) {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let mut last_reasoning_text: Option<String> = None;
    let mut index = 0;
    while index < input.len() {
        // 跨轮边界不继承 reasoning：user 消息后的工具段属于新一轮，上一轮明文
        // 不能错配到当前轮（否则 provider 会把该工具段归因到旧 turn）。
        if input[index].get("type").and_then(Value::as_str) == Some("message")
            && input[index].get("role").and_then(Value::as_str) == Some("user")
        {
            last_reasoning_text = None;
        }
        if input[index].get("type").and_then(Value::as_str) == Some("reasoning") {
            if let Some(object) = input[index].as_object() {
                let text = join_v3_reasoning_plain_text(object);
                last_reasoning_text = if text.is_empty() { None } else { Some(text) };
            }
        }
        // 交错工具段（output -> call 交界）必须补 reasoning：thinking mode
        // 的 provider 要求后继 tool-call 段回传 reasoning；无前文明文时使用
        // 确定性占位符保持 wire 字节稳定。
        let is_output = input[index]
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| {
                routecodex_v3_config::table_fsm::contains_key(
                    DEEPSEEK_REASONING_CONTINUATION_OUTPUT_ITEMS,
                    kind,
                )
            });
        let next_is_call = input
            .get(index + 1)
            .and_then(|item| item.get("type"))
            .and_then(Value::as_str)
            .is_some_and(|kind| {
                routecodex_v3_config::table_fsm::contains_key(
                    DEEPSEEK_REASONING_CONTINUATION_CALL_ITEMS,
                    kind,
                )
            });
        if is_output && next_is_call {
            let text = last_reasoning_text
                .clone()
                .unwrap_or_else(|| "[thinking redacted]".to_string());
            input.insert(
                index + 1,
                json!({"type": "reasoning", "content": [{"type": "reasoning_text", "text": text}]}),
            );
        }
        // 新 user 轮次可能直接以 tool call 开始，客户端上一轮没有返回任何
        // reasoning item。Console Go 仍会把该 call 转成 thinking assistant turn，
        // 缺失 reasoning_text 会被 DeepSeek 400；单空格是该协议接受的最小非缺失
        // 表示，不伪造上一轮 reasoning，也不跨 user 边界继承旧文本。
        let is_user_message = input[index].get("type").and_then(Value::as_str) == Some("message")
            && input[index].get("role").and_then(Value::as_str) == Some("user");
        if is_user_message && next_is_call {
            input.insert(
                index + 1,
                json!({"type": "reasoning", "content": [{"type": "reasoning_text", "text": " "}]}),
            );
        }
        // assistant 文本后直接跟 call 时，reasoning 必须位于整个 assistant
        // message + tool-call 段之前。放在 message 与 call 之间仍会触发
        // `reasoning_text must be passed back`，放在 call 与 output 之间则会破坏
        // Console Go 的最近 output 配对。前一条不是 reasoning 时，在 message
        // 之前插入继承的明文；无前文时使用确定性占位符。
        let is_assistant_message = matches!(
            input[index].get("type").and_then(Value::as_str),
            Some("message")
        ) && input[index].get("role").and_then(Value::as_str)
            == Some("assistant");
        let previous_is_reasoning = index
            .checked_sub(1)
            .and_then(|previous| input.get(previous))
            .and_then(|item| item.get("type"))
            .and_then(Value::as_str)
            == Some("reasoning");
        if is_assistant_message && next_is_call && !previous_is_reasoning {
            let text = last_reasoning_text
                .clone()
                .unwrap_or_else(|| "[thinking redacted]".to_string());
            input.insert(
                index,
                json!({"type": "reasoning", "content": [{"type": "reasoning_text", "text": text}]}),
            );
            index += 2;
            continue;
        }
        index += 1;
    }
}

fn normalize_deepseek_thinking_tool_choice(body: &mut Value, target: &V3ResponsesProviderTarget) {
    let is_deepseek_target = matches!(
        target.compatibility_profile.as_deref(),
        Some("chat:deepseek-max" | "responses:deepseek-console-go")
    ) || is_v3_deepseek_v4_compat_model(&target.canonical_model_id)
        || is_v3_deepseek_v4_compat_model(&target.wire_model);
    if matches!(target.provider_type.as_str(), "openai_chat" | "responses") && is_deepseek_target {
        // The argument wrapper is provider-boundary compatibility and must not
        // depend on the unrelated thinking-mode gate.  In particular, the
        // configured DeepSeek profile covers deepseek-v4.1-flash targets.
        provider_compat_core::apply_deepseek_v4_request_compat(body);
    }
}

fn is_v3_deepseek_v4_compat_model(model_id: &str) -> bool {
    matches!(
        model_id.trim().to_ascii_lowercase().as_str(),
        "deepseek-v4-flash" | "deepseek-v4.1-flash"
    )
}

/// One configured Responses target rejects a native `tool_search_output` whose result is an empty array,
/// although the Responses shape permits an empty search result.  Preserve the
/// no-result meaning at this provider boundary by representing the completed
/// search as an ordinary function call/output pair with `[]` output.  This is
/// intentionally profile-gated; other Responses providers must retain the
/// original protocol items byte-for-byte.
fn normalize_cc_sol_empty_tool_search_results(
    body: &mut Value,
    target: &V3ResponsesProviderTarget,
) {
    if target.compatibility_profile.as_deref() != Some("responses:thinking-tags") {
        return;
    }
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let empty_call_ids = input
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("tool_search_output"))
        .filter(|item| {
            item.get("tools")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        })
        .filter_map(|item| item.get("call_id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect::<std::collections::HashSet<_>>();
    if empty_call_ids.is_empty() {
        return;
    }
    for item in input.iter_mut() {
        let call_id = item.get("call_id").and_then(Value::as_str);
        match item.get("type").and_then(Value::as_str) {
            Some("tool_search_call") if call_id.is_some_and(|id| empty_call_ids.contains(id)) => {
                let Some(call_id) = call_id else { continue };
                let arguments = item
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new()));
                *item = json!({
                    "type": "function_call",
                    "call_id": call_id,
                    "name": "tool_search",
                    "arguments": serde_json::to_string(&arguments)
                        .unwrap_or_else(|_| "{}".to_string())
                });
            }
            Some("tool_search_output")
                if item
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
                    && call_id.is_some_and(|id| empty_call_ids.contains(id)) =>
            {
                let Some(call_id) = call_id else { continue };
                *item = json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": "[]"
                });
            }
            _ => {}
        }
    }
}

/// Responses wire tools only support provider-native tool types; a Codex `type=namespace`
/// container (MCP tool discovery) is not a standard Responses tool and fails strict providers.
/// Project each namespace child from the shared bound identity, preserving
/// native Responses function/custom kinds and the declaration order.
///
/// The expanded `function` shape follows the target provider's native tool convention:
/// `responses` providers (OpenAI Responses standard) receive the flat form
/// (`{"type":"function","name":...}`), while `openai_chat` providers (Chat-style gateways
/// such as Console Go, whose `/v1/responses` endpoint reuses the Chat tool serde) receive
/// the nested form (`{"type":"function","function":{...}}`).
fn expand_namespace_tools_in_responses_wire_body(
    request_id: &str,
    provider_type: &str,
    mut body: Value,
    registry: &NamespaceToolIdentityRegistry,
) -> Result<Value, V3ProviderError> {
    let Some(tools) = body.get("tools").and_then(Value::as_array).cloned() else {
        return Ok(body);
    };
    let protocol = match provider_type {
        "openai_chat" => "openai-chat",
        _ => RESPONSES_WIRE_PROTOCOL_NAME,
    };
    let mut expanded = registry.project_tools(protocol, &tools).map_err(|detail| {
        V3ProviderError::NamespaceToolFlattenFailed {
            request_id: request_id.to_string(),
            detail,
        }
    })?;
    if provider_type == "openai_chat" {
        expanded = normalize_openai_chat_function_tools(request_id, expanded)?;
    }
    // Only a plain declaration that collides with a declared namespace identity
    // is renamed. Two plain declarations that share one name keep the existing
    // dedup/conflict behavior so a genuine client-side duplicate is still
    // reported instead of silently split.
    let mut expanded_tool_indexes = HashMap::new();
    let mut unique_expanded = Vec::with_capacity(expanded.len());
    for tool in expanded {
        push_unique_provider_function_tool(
            &mut unique_expanded,
            &mut expanded_tool_indexes,
            tool,
            protocol,
        )
        .map_err(|detail| V3ProviderError::NamespaceToolFlattenFailed {
            request_id: request_id.to_string(),
            detail,
        })?;
    }
    body["tools"] = Value::Array(unique_expanded);
    // Only the request declaration drives forward projection: a call, history,
    // or `tool_choice` name is rewritten when it matches a declared namespace
    // identity's client path. Undeclared dotted names are forwarded verbatim;
    // there is no convention or provider-name guess.
    registry.project_references(&mut body);
    Ok(body)
}

/// Console Go (`openai_chat`) 的 `/v1/responses` 端点使用 Chat 风格工具 serde 的变体：
/// 每个 function 工具必须**同时**携带顶层 `name` 与嵌套 `function`（双字段）。
/// 纯嵌套（缺顶层 `name`）报 `missing field 'name'`，标准 Responses 平铺（缺 `function`）
/// 报 `missing field 'function'`，二者都会让上游 400。
///
/// 归一化：为每个 function 工具补上顶层 `name`，并保证嵌套 `function` 存在且含 `name`，
/// 其余字段（description/parameters/strict）从已有 `function` 或顶层合并。
fn normalize_openai_chat_function_tools(
    request_id: &str,
    tools: Vec<Value>,
) -> Result<Vec<Value>, V3ProviderError> {
    let mut normalized = Vec::with_capacity(tools.len());
    for (index, tool) in tools.into_iter().enumerate() {
        let object = tool
            .as_object()
            .ok_or_else(|| V3ProviderError::FunctionToolShapeFailed {
                request_id: request_id.to_string(),
                detail: format!("tools[{index}] must be a JSON object"),
            })?;
        if object.get("type").and_then(Value::as_str) != Some("function") {
            return Err(V3ProviderError::FunctionToolShapeFailed {
                request_id: request_id.to_string(),
                detail: format!("tools[{index}].type must be function for openai_chat provider"),
            });
        }
        let top_level_name = object.get("name").and_then(Value::as_str);
        let nested_name = object
            .get("function")
            .and_then(Value::as_object)
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str);
        let name = top_level_name
            .or(nested_name)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| V3ProviderError::FunctionToolShapeFailed {
                request_id: request_id.to_string(),
                detail: format!("tools[{index}] requires a non-empty function name"),
            })?;
        let mut function = match object.get("function") {
            Some(Value::Object(function)) => function.clone(),
            _ => Map::new(),
        };
        function.insert("name".to_string(), Value::String(name.to_string()));
        for key in ["description", "parameters", "strict"] {
            if !function.contains_key(key) {
                if let Some(value) = object.get(key) {
                    function.insert(key.to_string(), value.clone());
                }
            }
        }
        let mut dual = Map::new();
        dual.insert("type".to_string(), Value::String("function".to_string()));
        dual.insert("name".to_string(), Value::String(name.to_string()));
        dual.insert("function".to_string(), Value::Object(function));
        normalized.push(Value::Object(dual));
    }
    Ok(normalized)
}

/// Configuration for pre-send wire operators executed by the wire skeleton.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WirePreSendConfig {
    validate_current_turn_data_images: bool,
}

impl Default for WirePreSendConfig {
    fn default() -> Self {
        Self {
            validate_current_turn_data_images: true,
        }
    }
}

/// Pre-send wire operator chain configured from `WirePreSendConfig`.
struct WirePreSendOperator {
    config: WirePreSendConfig,
}

impl WirePreSendOperator {
    fn from_config(config: WirePreSendConfig) -> Self {
        Self { config }
    }

    fn apply(&self, request_id: &str, body: &Value) -> Result<(), V3ProviderError> {
        if self.config.validate_current_turn_data_images {
            validate_current_responses_data_images(request_id, body)?;
        }
        Ok(())
    }
}

fn validate_current_responses_data_images(
    request_id: &str,
    body: &Value,
) -> Result<(), V3ProviderError> {
    let Some(input) = body.get("input").and_then(Value::as_array) else {
        return Ok(());
    };
    let Some(latest_user_index) = input.iter().rposition(is_responses_user_input_item) else {
        return Ok(());
    };
    for item in input.iter().skip(latest_user_index) {
        validate_data_image_urls_in_value(request_id, item)?;
    }
    Ok(())
}

fn is_responses_user_input_item(item: &Value) -> bool {
    item.as_object()
        .and_then(|object| object.get("role"))
        .and_then(Value::as_str)
        == Some("user")
}

fn validate_data_image_urls_in_value(
    request_id: &str,
    value: &Value,
) -> Result<(), V3ProviderError> {
    match value {
        Value::Object(object) => {
            if object.get("type").and_then(Value::as_str) == Some("input_image") {
                if let Some(image_url) = object.get("image_url").and_then(image_url_as_str) {
                    validate_data_image_url(request_id, image_url)?;
                }
            }
            for child in object.values() {
                validate_data_image_urls_in_value(request_id, child)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                validate_data_image_urls_in_value(request_id, item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn image_url_as_str(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value.as_object()?.get("url")?.as_str())
}

fn validate_data_image_url(request_id: &str, image_url: &str) -> Result<(), V3ProviderError> {
    if !image_url.starts_with("data:image/") {
        return Ok(());
    }
    let Some((header, encoded)) = image_url.split_once(',') else {
        return Err(invalid_data_image(
            request_id,
            "image/*",
            "missing base64 separator",
        ));
    };
    let header_lower = header.to_ascii_lowercase();
    let Some(media_type) = header_lower
        .strip_prefix("data:")
        .and_then(|rest| rest.split(';').next())
        .filter(|media_type| media_type.starts_with("image/"))
    else {
        return Ok(());
    };
    if !header_lower.split(';').any(|part| part == "base64") {
        return Err(invalid_data_image(
            request_id,
            media_type,
            "data image must use base64 encoding",
        ));
    }
    decode_and_validate_data_image_base64(request_id, media_type, encoded)
}

fn decode_and_validate_data_image_base64(
    request_id: &str,
    media_type: &str,
    encoded: &str,
) -> Result<(), V3ProviderError> {
    const ENCODED_CHUNK_LEN: usize = 4096;
    let raw = encoded.as_bytes();
    let mut decode_buf = [0u8; 3136];
    let mut magic_prefix = [0u8; 16];
    let mut magic_len = 0usize;
    let mut offset = 0usize;
    while offset < raw.len() {
        let end = (offset + ENCODED_CHUNK_LEN).min(raw.len());
        let chunk = &raw[offset..end];
        if end < raw.len() {
            if let Some(pad_rel) = chunk.iter().position(|&b| b == b'=') {
                return Err(invalid_data_image(
                    request_id,
                    media_type,
                    base64::DecodeError::InvalidByte(offset + pad_rel, b'=').to_string(),
                ));
            }
        }
        let written = match BASE64_STANDARD.decode_slice(chunk, &mut decode_buf) {
            Ok(written) => written,
            Err(base64::DecodeSliceError::DecodeError(error)) => {
                let adjusted = match error {
                    base64::DecodeError::InvalidByte(rel, byte) => {
                        base64::DecodeError::InvalidByte(offset + rel, byte)
                    }
                    base64::DecodeError::InvalidLastSymbol(rel, byte) => {
                        base64::DecodeError::InvalidLastSymbol(offset + rel, byte)
                    }
                    other => other,
                };
                return Err(invalid_data_image(
                    request_id,
                    media_type,
                    adjusted.to_string(),
                ));
            }
            Err(base64::DecodeSliceError::OutputSliceTooSmall) => {
                return Err(invalid_data_image(
                    request_id,
                    media_type,
                    "base64 chunk output buffer overflow",
                ));
            }
        };
        if magic_len < magic_prefix.len() && written > 0 {
            let copy_len = (magic_prefix.len() - magic_len).min(written);
            magic_prefix[magic_len..magic_len + copy_len].copy_from_slice(&decode_buf[..copy_len]);
            magic_len += copy_len;
        }
        offset = end;
    }
    validate_image_magic(request_id, media_type, &magic_prefix[..magic_len])
}

#[test]
fn chunked_zero_heap_data_image_decoder_validates_multi_chunk_payloads_and_rejects_mid_padding() {
    let mut png_bytes = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    png_bytes.resize(7000, 0x42u8);
    let encoded_png = BASE64_STANDARD.encode(&png_bytes);
    assert!(encoded_png.len() > 8192);
    let valid_url = format!("data:image/png;base64,{encoded_png}");
    validate_data_image_url("req-chunk-ok", &valid_url)
        .expect("multi-chunk valid PNG passes zero-heap decoder");

    let wrong_magic_url = format!("data:image/jpeg;base64,{encoded_png}");
    assert!(matches!(
        validate_data_image_url("req-chunk-magic", &wrong_magic_url),
        Err(V3ProviderError::InvalidDataImage { .. })
    ));

    let mut mid_padded = encoded_png.into_bytes();
    mid_padded[100] = b'=';
    let mid_padded_url = format!(
        "data:image/png;base64,{}",
        String::from_utf8(mid_padded).unwrap()
    );
    assert!(matches!(
        validate_data_image_url("req-chunk-pad", &mid_padded_url),
        Err(V3ProviderError::InvalidDataImage { .. })
    ));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageMagicKind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

fn image_bytes_match_magic(kind: ImageMagicKind, bytes: &[u8]) -> bool {
    match kind {
        ImageMagicKind::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        ImageMagicKind::Jpeg => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        ImageMagicKind::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        ImageMagicKind::Webp => {
            bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP"
        }
    }
}

// @table:decisions object=ImageMagicPredicate module=provider-wire
const IMAGE_MAGIC_RULES: &[(&str, ImageMagicKind)] = &[
    ("image/png", ImageMagicKind::Png),
    ("image/jpeg", ImageMagicKind::Jpeg),
    ("image/jpg", ImageMagicKind::Jpeg),
    ("image/gif", ImageMagicKind::Gif),
    ("image/webp", ImageMagicKind::Webp),
];

fn validate_image_magic(
    request_id: &str,
    media_type: &str,
    bytes: &[u8],
) -> Result<(), V3ProviderError> {
    let valid =
        routecodex_v3_config::table_fsm::select(IMAGE_MAGIC_RULES, |row| row.0 == media_type)
            .map_or_else(
                || !bytes.is_empty(),
                |row| image_bytes_match_magic(row.1, bytes),
            );
    if valid {
        Ok(())
    } else {
        Err(invalid_data_image(
            request_id,
            media_type,
            "decoded bytes do not match declared image type",
        ))
    }
}

fn invalid_data_image(
    request_id: &str,
    media_type: impl Into<String>,
    reason: impl Into<String>,
) -> V3ProviderError {
    V3ProviderError::InvalidDataImage {
        request_id: request_id.to_string(),
        media_type: media_type.into(),
        reason: reason.into(),
    }
}

include!("../tests/support/wire_unit.rs");
