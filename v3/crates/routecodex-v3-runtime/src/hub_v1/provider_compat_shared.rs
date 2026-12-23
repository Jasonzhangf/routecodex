use super::V3HubProviderWireProtocol;
use routecodex_v3_config::table_fsm::{decide_one, DecisionError};
use routecodex_v3_provider_responses::{
    build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency,
    build_v3_transport_13_responses_request_from_wire_parts,
    v3_provider_auth_secret_handle_from_declaration_fields, V3Provider12ResponsesWirePayload,
    V3ProviderAuthHandle, V3ProviderRequestHeader, V3ResponsesProviderTarget,
    V3ResponsesRequestEndpoint, V3ResponsesStreamIntent, V3Transport13ResponsesHttpRequest,
};
use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::time::Duration;

pub(crate) fn build_v3_direct_provider_target(
    selected: &routecodex_v3_target::V3TargetCandidate,
) -> Result<V3ResponsesProviderTarget, String> {
    let auth = V3ProviderAuthHandle {
        alias: selected.auth_alias.clone(),
        secret: v3_provider_auth_secret_handle_from_declaration_fields(
            selected.oauth_declaration.as_ref(),
            selected.env_name.as_deref(),
            selected.token_file.as_deref(),
            selected.secret_file.as_deref(),
            selected.secret_key.as_deref(),
            selected.api_key.as_deref(),
            &selected.auth_alias,
        )?,
    };
    Ok(build_v3_selected_provider_target(
        selected,
        auth,
        selected.headers.clone(),
    ))
}

pub(super) fn build_v3_selected_provider_target(
    selected: &routecodex_v3_target::V3TargetCandidate,
    auth: V3ProviderAuthHandle,
    headers: std::collections::BTreeMap<String, String>,
) -> V3ResponsesProviderTarget {
    V3ResponsesProviderTarget {
        provider_id: selected.provider_id.clone(),
        interface_id: selected.interface_id.clone(),
        provider_type: selected.provider_type.clone(),
        base_url: selected.base_url.clone(),
        canonical_model_id: selected.model_id.clone(),
        wire_model: selected.wire_model.clone(),
        compatibility_profile: selected.compatibility_profile.clone(),
        headers,
        auth,
        responses_transport: selected.responses_transport,
        websocket_v2_url: selected.websocket_v2_url.clone(),
        provider_request_cleanup: selected.provider_request_cleanup.clone(),
        request_timeout_ms: selected.request_timeout_ms,
        sse_first_frame_timeout_ms: selected.sse_first_frame_timeout_ms,
        initial_concurrency_budget: selected.initial_concurrency_budget,
        concurrency_acquire_timeout_ms: selected.concurrency_acquire_timeout_ms,
    }
}

/// OpenCode Zen 免费层只接受 OpenCode 客户端的流式请求：非流式请求会直接
/// 返回 403 `FreeTierError`。该契约声明在上游必须始终走 SSE；客户端响应格式仍由
/// 客户端 transport intent 决定，因此非流式客户端得到的是缓冲后的 JSON。
pub(crate) fn v3_provider_profile_requires_upstream_sse(
    compatibility_profile: Option<&str>,
) -> bool {
    compatibility_profile.is_some_and(|profile| {
        profile
            .trim()
            .eq_ignore_ascii_case(provider_compat_core::opencode_zen_tcm::PROFILE)
    })
}

pub(crate) fn provider_protocol_compat_id(protocol: V3HubProviderWireProtocol) -> String {
    match protocol {
        V3HubProviderWireProtocol::Responses => "openai-responses",
        V3HubProviderWireProtocol::Anthropic => "anthropic-messages",
        V3HubProviderWireProtocol::Gemini => "gemini-chat",
        V3HubProviderWireProtocol::OpenAiChat => "openai-chat",
    }
    .to_string()
}

// @table:decisions object=ProviderWireProtocolAlias module=provider-compat
// columns: alias, wire protocol, accepted as entry protocol, accepted as provider type
const PROVIDER_WIRE_PROTOCOL_ALIASES: &[(&str, V3HubProviderWireProtocol, bool, bool)] = &[
    (
        "responses",
        V3HubProviderWireProtocol::Responses,
        true,
        true,
    ),
    (
        "openai_responses",
        V3HubProviderWireProtocol::Responses,
        true,
        true,
    ),
    (
        "openai-responses",
        V3HubProviderWireProtocol::Responses,
        true,
        true,
    ),
    (
        "anthropic",
        V3HubProviderWireProtocol::Anthropic,
        true,
        true,
    ),
    (
        "anthropic_messages",
        V3HubProviderWireProtocol::Anthropic,
        true,
        true,
    ),
    (
        "anthropic-messages",
        V3HubProviderWireProtocol::Anthropic,
        true,
        true,
    ),
    (
        "openai_chat",
        V3HubProviderWireProtocol::OpenAiChat,
        true,
        true,
    ),
    (
        "openai-chat",
        V3HubProviderWireProtocol::OpenAiChat,
        true,
        true,
    ),
    (
        "openai_chat_completions",
        V3HubProviderWireProtocol::OpenAiChat,
        false,
        true,
    ),
    (
        "openai-chat-completions",
        V3HubProviderWireProtocol::OpenAiChat,
        false,
        true,
    ),
    (
        "chat_completions",
        V3HubProviderWireProtocol::OpenAiChat,
        true,
        true,
    ),
    (
        "chat-completions",
        V3HubProviderWireProtocol::OpenAiChat,
        true,
        true,
    ),
    ("gemini", V3HubProviderWireProtocol::Gemini, true, true),
    ("gemini_chat", V3HubProviderWireProtocol::Gemini, true, true),
    ("gemini-chat", V3HubProviderWireProtocol::Gemini, true, true),
];

fn lookup_provider_wire_protocol_alias(
    alias: &str,
    entry_protocol_scope: bool,
) -> Option<V3HubProviderWireProtocol> {
    let alias = alias.trim();
    routecodex_v3_config::table_fsm::select(
        PROVIDER_WIRE_PROTOCOL_ALIASES,
        |&(candidate, _, accepted_entry, accepted_provider_type)| {
            candidate == alias
                && if entry_protocol_scope {
                    accepted_entry
                } else {
                    accepted_provider_type
                }
        },
    )
    .map(|&(_, protocol, _, _)| protocol)
}

pub(crate) fn provider_wire_protocol_for_entry_protocol(
    entry_protocol: &str,
) -> Option<V3HubProviderWireProtocol> {
    lookup_provider_wire_protocol_alias(entry_protocol, true)
}

pub(crate) fn provider_wire_protocol_for_provider_type(
    provider_id: &str,
    provider_type: &str,
) -> Result<V3HubProviderWireProtocol, String> {
    let provider_type = provider_type.trim();
    lookup_provider_wire_protocol_alias(provider_type, false).ok_or_else(|| {
        format!(
            "selected unsupported provider wire protocol: provider={provider_id} type={provider_type}"
        )
    })
}

pub(crate) fn provider_wire_protocol_for_selected_candidate(
    selected: &routecodex_v3_target::V3TargetCandidate,
) -> Result<V3HubProviderWireProtocol, String> {
    provider_wire_protocol_for_provider_type(&selected.provider_id, &selected.provider_type)
}

pub(crate) fn anthropic_messages_url(base_url: &str) -> String {
    format!("{}/v1/messages?beta=true", base_url.trim_end_matches('/'))
}

#[cfg(test)]
fn build_v3_provider_transport_request_for_protocol(
    provider_protocol: V3HubProviderWireProtocol,
    wire: V3Provider12ResponsesWirePayload,
    retain_request_cipher: bool,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    build_v3_provider_transport_request(provider_protocol, wire, Vec::new(), retain_request_cipher)
}

pub(super) fn build_v3_provider_transport_request(
    provider_protocol: V3HubProviderWireProtocol,
    mut wire: V3Provider12ResponsesWirePayload,
    provider_headers: Vec<V3ProviderRequestHeader>,
    retain_request_cipher: bool,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    use crate::operation_runner::provider_request::RequestStage;

    let context = V3ProviderWireTransportContext::from_wire(&wire);
    let (body, mut transport) = RequestStage::Transport.run(
        std::mem::take(wire.body_mut()),
        None,
        move |body| {
            let mut transport = construct_provider_transport_request(
                provider_protocol,
                context,
                body,
                provider_headers,
                retain_request_cipher,
            )?;
            Ok((std::mem::take(transport.body_mut()), transport))
        },
        |error| error,
    )?;
    *transport.body_mut() = body;
    Ok(transport)
}

pub(crate) fn construct_provider_transport_request(
    provider_protocol: V3HubProviderWireProtocol,
    context: V3ProviderWireTransportContext,
    mut body: serde_json::Value,
    provider_headers: Vec<V3ProviderRequestHeader>,
    retain_request_cipher: bool,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    routecodex_v3_provider_responses::wire::apply_v3_request_cipher_policy(
        &mut body,
        retain_request_cipher,
    );
    build_v3_provider_transport_request_from_parts(
        provider_protocol,
        context,
        body,
        provider_headers,
    )
}

pub(crate) fn construct_direct_provider_transport(
    provider_protocol: V3HubProviderWireProtocol,
    mut wire: V3Provider12ResponsesWirePayload,
    retain_request_cipher: bool,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    let context = V3ProviderWireTransportContext::from_wire(&wire);
    construct_provider_transport_request(
        provider_protocol,
        context,
        std::mem::take(wire.body_mut()),
        Vec::new(),
        retain_request_cipher,
    )
}

#[derive(Clone)]
pub(crate) struct V3ProviderWireTransportContext {
    request_id: String,
    target: V3ResponsesProviderTarget,
    stream_intent: V3ResponsesStreamIntent,
    endpoint: V3ResponsesRequestEndpoint,
}

impl V3ProviderWireTransportContext {
    pub(crate) fn from_wire(wire: &V3Provider12ResponsesWirePayload) -> Self {
        Self {
            request_id: wire.request_id().to_string(),
            target: wire.target().clone(),
            stream_intent: wire.stream_intent(),
            endpoint: wire.endpoint(),
        }
    }
}

pub(crate) fn build_v3_provider_transport_request_from_parts(
    provider_protocol: V3HubProviderWireProtocol,
    context: V3ProviderWireTransportContext,
    body: serde_json::Value,
    provider_headers: Vec<V3ProviderRequestHeader>,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    let V3ProviderWireTransportContext {
        request_id,
        target,
        stream_intent,
        endpoint,
    } = context;
    match provider_protocol {
        V3HubProviderWireProtocol::Responses => {
            build_v3_transport_13_responses_request_from_wire_parts(
                request_id,
                target,
                stream_intent,
                endpoint,
                body,
            )
            .map_err(|error| error.to_string())
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            let mut target = target;
            routecodex_v3_provider_responses::stamp_opencode_zen_dynamic_request_headers(
                &target.provider_type,
                target.compatibility_profile.as_deref(),
                &mut target.headers,
            );
            let mut stream_intent = stream_intent;
            let mut body = body;
            if v3_provider_profile_requires_upstream_sse(target.compatibility_profile.as_deref()) {
                body["stream"] = serde_json::Value::Bool(true);
                stream_intent = V3ResponsesStreamIntent::Sse;
            }
            if is_v3_deepseek_reasoning_target(&target.canonical_model_id) {
                provider_compat_core::apply_deepseek_v4_thinking_chat_compat(&mut body);
            }
            if is_v3_deepseek_v4_compat_target(&target) {
                provider_compat_core::apply_deepseek_function_call_arguments_compat(&mut body);
            }
            let url = format!("{}/chat/completions", target.base_url.trim_end_matches('/'));
            let headers = target
                .headers
                .iter()
                .map(|(name, value)| V3ProviderRequestHeader::new(name, value))
                .collect();
            build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
                request_id,
                target.provider_id,
                url,
                target.auth,
                stream_intent,
                body,
                headers,
                Some(Duration::from_millis(target.request_timeout_ms)),
                target.concurrency_acquire_timeout_ms,
                target.sse_first_frame_timeout_ms,
            )
            .map(|request| request.with_compatibility_profile(target.compatibility_profile))
            .map_err(|error| error.to_string())
        }
        V3HubProviderWireProtocol::Anthropic => {
            let url = anthropic_messages_url(&target.base_url);
            build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
                request_id,
                target.provider_id,
                url,
                target.auth,
                stream_intent,
                body,
                provider_headers,
                Some(Duration::from_millis(target.request_timeout_ms)),
                target.concurrency_acquire_timeout_ms,
                target.sse_first_frame_timeout_ms,
            )
            .map(|request| request.with_compatibility_profile(target.compatibility_profile))
            .map_err(|error| error.to_string())
        }
        V3HubProviderWireProtocol::Gemini => {
            let transport_intent = match stream_intent {
                routecodex_v3_provider_responses::V3ResponsesStreamIntent::Sse => {
                    super::V3HubTransportIntent::Sse
                }
                routecodex_v3_provider_responses::V3ResponsesStreamIntent::Json => {
                    super::V3HubTransportIntent::Json
                }
            };
            super::build_v3_gemini_transport_09(&request_id, target, transport_intent, body)
                .map_err(|error| error.to_string())
        }
    }
}

/// opencode 对 DeepSeek 系模型的标准 reasoning 回传处理（transform.ts interleaved）：
/// DeepSeek 上游要求**每条 assistant 消息都必须携带 `reasoning_content`**——即使本轮没有
/// 明文 reasoning 也要回传空字符串（"DeepSeek may return empty reasoning_content which
/// still needs to be sent back"）。缺失该字段会触发上游 400：
/// `The reasoning_content in the thinking mode must be passed back to the API`。
/// 只补缺失字段：已有 reasoning_content（明文或空占位）的消息保持不变。
fn is_v3_deepseek_reasoning_target(canonical_model_id: &str) -> bool {
    canonical_model_id.to_ascii_lowercase().contains("deepseek")
}

// @table:decisions object=DeepseekV4CompatProfiles module=provider-compat-shared
const DEEPSEEK_V4_COMPAT_PROFILES: &[(&str, bool)] = &[
    ("chat:deepseek-max", true),
    ("responses:deepseek-console-go", true),
];

fn is_v3_deepseek_v4_compat_target(target: &V3ResponsesProviderTarget) -> bool {
    target
        .compatibility_profile
        .as_deref()
        .is_some_and(|profile| {
            routecodex_v3_config::table_fsm::select(DEEPSEEK_V4_COMPAT_PROFILES, |&(row, _)| {
                row == profile
            })
            .is_some()
        })
        || target.canonical_model_id == "deepseek-v4-flash"
        || target.wire_model == "deepseek-v4-flash"
}

/// gpt 目标判定（请求侧路由决策）：canonical model id 以 `gpt-` 开头（OpenAI 官方
/// gpt-5.x，Codex 客户端用自己的密文重建 reasoning 历史）。判定真源委托
/// config 内部配置层模型家族判定，compat 只保留语义包装不重复实现。
pub(crate) fn is_v3_gpt_canonical_model(model_id: &str) -> bool {
    routecodex_v3_config::internal::is_v3_gpt_family_model(model_id)
}

// @table:decisions object=DirectRequestCipher module=provider-compat
#[rustfmt::skip]
const DIRECT_REQUEST_CIPHER: &[(Option<Ordering>, bool, bool)] = &[
    (None, false, false),
    (None, true, false),
    (Some(Less), false, false),
    (Some(Less), true, false),
    (Some(Equal), false, false),
    (Some(Equal), true, true),
    (Some(Greater), false, false),
    (Some(Greater), true, false),
];

pub(crate) fn is_v3_retain_request_cipher(
    expanded_candidate_count: Option<usize>,
    model_id: &str,
) -> Result<bool, DecisionError> {
    request_cipher_decision(DIRECT_REQUEST_CIPHER, expanded_candidate_count, model_id)
}

fn request_cipher_decision(
    rules: &[(Option<Ordering>, bool, bool)],
    expanded_candidate_count: Option<usize>,
    model_id: &str,
) -> Result<bool, DecisionError> {
    let cardinality = expanded_candidate_count.map(|count| count.cmp(&1));
    let gpt = is_v3_gpt_canonical_model(model_id);
    decide_one(
        rules,
        |row| (row.0, row.1) == (cardinality, gpt),
        |row| row.2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_config::V3ResponsesTransportKind;
    use routecodex_v3_provider_responses::{
        build_v3_provider_12_responses_wire_payload, V3ProviderAuthHandle,
        V3ProviderAuthSecretHandle,
    };
    use serde_json::json;

    #[test]
    fn direct_request_cipher_requires_unique_permission_before_wire_and_capture() {
        use crate::refill_history::{V3RefillHistory, V3RefillScope};
        use routecodex_v3_provider_responses::wire::apply_v3_request_cipher_policy;
        let model = "gpt-5.6-sol";
        for family in [model, "minimax-m3"] {
            for count in [None, Some(0), Some(usize::MAX)] {
                assert_eq!(is_v3_retain_request_cipher(count, family), Ok(false));
            }
        }
        let identity = routecodex_v3_target::V3ActiveKeyIdentity {
            provider_id: "provider".into(),
            interface_id: "responses".into(),
            model_id: model.into(),
            auth_alias: "account".into(),
        };
        let item = json!({"type":"reasoning","id":"rs","encrypted_content":"private"});
        let source = json!({"output":[item]});
        let original = json!({"input":[item]});
        let mut rows = DIRECT_REQUEST_CIPHER.to_vec();
        let single = rows
            .iter_mut()
            .find(|r| (r.0, r.1) == (Some(Equal), true))
            .unwrap();
        single.2 = false;
        let mut request = original.clone();
        let consume = |retain_request_cipher| {
            let scope = V3RefillScope::Direct {
                retain_request_cipher,
            };
            V3RefillHistory::capture(identity.clone(), &source, scope)
        };
        let retain = request_cipher_decision(&rows, Some(1), model).unwrap();
        apply_v3_request_cipher_policy(&mut request, retain);
        assert_eq!(request, json!({"input":[{"type":"reasoning","id":"rs"}]}));
        let history = consume(retain);
        let replay = V3RefillScope::Direct {
            retain_request_cipher: true,
        };
        assert_eq!(
            history.items(&identity, replay).next().unwrap().1,
            &request["input"][0]
        );

        rows.push((Some(Equal), true, true));
        let mut unchanged = original.clone();
        let mut captured = None;
        let decision = request_cipher_decision(&rows, Some(1), model).map(|retain| {
            apply_v3_request_cipher_policy(&mut unchanged, retain);
            captured = Some(consume(retain));
        });
        assert_eq!(decision, Err(DecisionError::Ambiguous));
        assert_eq!(unchanged, original);
        assert!(captured.is_none());
        assert_eq!(
            request_cipher_decision(&[], Some(1), model),
            Err(DecisionError::NoMatch)
        );
    }

    #[test]
    fn direct_request_cipher_preserves_single_gpt_history_only() {
        for (candidate_count, model, keep) in [
            (1, "gpt-5.6-sol", true),
            (2, "gpt-5.6-sol", false),
            (1, "deepseek-v4-flash", false),
            (1, "minimax-m3", false),
        ] {
            let mut body = json!({"input":[
                {"type":"reasoning","encrypted_content":"history","summary":[{"text":"plain"}]},
                {"type":"function_call_output","call_id":"call_1","output":{"encrypted_content":"business"}}
            ]});
            let original = body.clone();
            routecodex_v3_provider_responses::wire::apply_v3_request_cipher_policy(
                &mut body,
                is_v3_retain_request_cipher(Some(candidate_count), model).unwrap(),
            );
            let mut expected = original;
            if !keep {
                expected["input"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("encrypted_content");
            }
            assert_eq!(body, expected, "{model}, {candidate_count} candidates");
        }
    }

    #[test]
    fn opencode_zen_chat_transport_stamps_dynamic_session_and_request_headers() {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-opencode-zen-dynamic-headers",
            V3ResponsesProviderTarget {
                provider_id: "opencode-go-zen".into(),
                interface_id: "default".into(),
                provider_type: "openai_chat".into(),
                base_url: "https://opencode.ai/zen/v1".into(),
                canonical_model_id: "deepseek-v4.1-flash-free".into(),
                wire_model: "deepseek-v4.1-flash-free".into(),
                compatibility_profile: Some(
                    provider_compat_core::opencode_zen_tcm::PROFILE.to_string(),
                ),
                headers: [
                    (
                        "User-Agent".to_string(),
                        "opencode/latest/1.18.23/cli".to_string(),
                    ),
                    ("x-opencode-client".to_string(), "cli".to_string()),
                    ("x-opencode-project".to_string(), "global".to_string()),
                    ("x-opencode-session".to_string(), "ses_static".to_string()),
                    ("x-opencode-request".to_string(), "msg_static".to_string()),
                ]
                .into_iter()
                .collect(),
                auth: V3ProviderAuthHandle {
                    alias: "key5".into(),
                    secret: V3ProviderAuthSecretHandle::ApiKey("secret-value".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: None,
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({
                "model": "deepseek-v4.1-flash-free",
                "stream": true,
                "tools": [{"type":"function","function":{"name":"read","parameters":{"type":"object","properties":{"filePath":{"type":"string"}}}}}]
            }),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::OpenAiChat,
            wire,
            true,
        )
        .unwrap();
        let headers = request
            .provider_headers()
            .iter()
            .map(|header| (header.name(), header.value()))
            .collect::<std::collections::BTreeMap<_, _>>();

        assert_eq!(
            headers.get("user-agent").copied(),
            Some("opencode/latest/1.18.23/cli")
        );
        assert_eq!(headers.get("x-opencode-client").copied(), Some("cli"));
        assert_eq!(headers.get("x-opencode-project").copied(), Some("global"));
        assert_ne!(
            headers.get("x-opencode-session").copied(),
            Some("ses_static")
        );
        assert_ne!(
            headers.get("x-opencode-request").copied(),
            Some("msg_static")
        );
        assert!(headers
            .get("x-opencode-session")
            .is_some_and(|value| value.starts_with("ses_") && value.len() == 30));
        assert!(headers
            .get("x-opencode-request")
            .is_some_and(|value| value.starts_with("msg_") && value.len() == 30));
        assert_eq!(request.body()["model"], "deepseek-v4.1-flash-free");
        assert_eq!(request.body()["stream"], true);
        assert_eq!(request.body()["tools"][0]["function"]["name"], "read");
    }

    fn zen_chat_wire(
        request_id: &str,
        compatibility_profile: Option<&str>,
        stream: bool,
    ) -> V3Provider12ResponsesWirePayload {
        build_v3_provider_12_responses_wire_payload(
            request_id,
            V3ResponsesProviderTarget {
                provider_id: "opencode-go-zen".into(),
                interface_id: "default".into(),
                provider_type: "openai_chat".into(),
                base_url: "https://opencode.ai/zen/v1".into(),
                canonical_model_id: "deepseek-v4.1-flash-free".into(),
                wire_model: "deepseek-v4.1-flash-free".into(),
                compatibility_profile: compatibility_profile.map(|value| value.to_string()),
                headers: Default::default(),
                auth: V3ProviderAuthHandle {
                    alias: "key5".into(),
                    secret: V3ProviderAuthSecretHandle::ApiKey("secret-value".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: None,
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({
                "model": "deepseek-v4.1-flash-free",
                "stream": stream,
                "tools": [{"type":"function","function":{"name":"read","parameters":{"type":"object","properties":{"filePath":{"type":"string"}}}}}]
            }),
        )
        .unwrap()
    }

    #[test]
    fn opencode_zen_chat_transport_forces_upstream_sse_for_json_client() {
        let wire = zen_chat_wire(
            "req-opencode-zen-json-client",
            Some(provider_compat_core::opencode_zen_tcm::PROFILE),
            false,
        );
        assert_eq!(wire.stream_intent(), V3ResponsesStreamIntent::Json);
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::OpenAiChat,
            wire,
            true,
        )
        .unwrap();
        assert_eq!(
            request.body()["stream"],
            true,
            "the chat:opencode-zen-tcm contract must force the upstream body to stream even for a JSON client"
        );
        assert_eq!(request.stream_intent(), V3ResponsesStreamIntent::Sse);
    }

    #[test]
    fn opencode_zen_chat_transport_keeps_json_intent_for_non_zen_profile() {
        let wire = zen_chat_wire("req-non-zen-json-client", None, false);
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::OpenAiChat,
            wire,
            true,
        )
        .unwrap();
        assert_eq!(request.body()["stream"], false);
        assert_eq!(request.stream_intent(), V3ResponsesStreamIntent::Json);
    }

    #[test]
    fn unrelated_deepseek_model_keeps_malformed_arguments_at_openai_chat_transport() {
        let target = V3ResponsesProviderTarget {
            provider_id: "unrelated-deepseek".into(),
            provider_type: "openai_chat".into(),
            interface_id: "default".into(),
            base_url: "http://upstream.invalid/v1".into(),
            canonical_model_id: "deepseek-v5-preview".into(),
            wire_model: "deepseek-v5-preview".into(),
            compatibility_profile: None,
            headers: Default::default(),
            auth: V3ProviderAuthHandle {
                alias: "primary".into(),
                secret: V3ProviderAuthSecretHandle::Environment("DEEPSEEK_KEY".into()),
            },
            responses_transport: V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: Default::default(),
            request_timeout_ms: 300_000,
            sse_first_frame_timeout_ms: None,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms: 60_000,
        };
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-unrelated-deepseek-arguments",
            target,
            json!({
                "model": "deepseek-v5-preview",
                "messages": [{
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "exec_command", "arguments": "{\"cmd\":\"pwd\""}
                    }]
                }]
            }),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::OpenAiChat,
            wire,
            true,
        )
        .unwrap();
        assert_eq!(
            request.body()["messages"][0]["tool_calls"][0]["function"]["arguments"],
            "{\"cmd\":\"pwd\""
        );
    }

    #[test]
    fn protocol_transport_request_keeps_provider_sse_first_frame_timeout() {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-sse-first-frame-timeout",
            V3ResponsesProviderTarget {
                provider_id: "kdns-test".into(),
                provider_type: "openai_chat".into(),
                interface_id: "default".into(),
                base_url: "http://upstream.invalid/v1".into(),
                canonical_model_id: "deepseek-v4.1-flash".into(),
                wire_model: "deepseek-v4.1-flash".into(),
                compatibility_profile: None,
                headers: Default::default(),
                auth: V3ProviderAuthHandle {
                    alias: "key1".into(),
                    secret: V3ProviderAuthSecretHandle::Environment("K1".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: Some(123_000),
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({"model": "deepseek-v4.1-flash"}),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::OpenAiChat,
            wire,
            true,
        )
        .unwrap();
        assert_eq!(
            request.sse_first_frame_timeout_ms(),
            Some(123_000),
            "the configured SSE first-frame timeout must reach the HTTP transport request"
        );
    }

    #[test]
    fn provider_headers_config_emits_actor_authorization_header() {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-inferai-direct-compat-header",
            V3ResponsesProviderTarget {
                provider_id: "inferai-openai".into(),
                provider_type: "responses".into(),
                interface_id: "default".into(),
                base_url: "https://inferaiapi.com/v1".into(),
                canonical_model_id: "deepseek-v4.1-flash".into(),
                wire_model: "deepseek-v4.1-flash".into(),
                compatibility_profile: None,
                headers: [(
                    "x-openai-actor-authorization".to_string(),
                    "local-image-extension".to_string(),
                )]
                .into_iter()
                .collect(),
                auth: V3ProviderAuthHandle {
                    alias: "key1".into(),
                    secret: V3ProviderAuthSecretHandle::ApiKey("secret-value".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: None,
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({"model": "deepseek-v4.1-flash", "input": "hello"}),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::Responses,
            wire,
            true,
        )
        .unwrap();
        let headers = request
            .provider_headers()
            .iter()
            .map(|header| (header.name().to_string(), header.value().to_string()))
            .collect::<Vec<_>>();
        assert_eq!(
            headers,
            vec![(
                "x-openai-actor-authorization".to_string(),
                "local-image-extension".to_string()
            )]
        );
    }

    #[test]
    fn openai_chat_transport_carries_provider_headers_from_selected_target() {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-openai-chat-provider-headers",
            V3ResponsesProviderTarget {
                provider_id: "opencode-zen-free".into(),
                interface_id: "default".into(),
                provider_type: "openai_chat".into(),
                base_url: "https://opencode.ai/zen/v1".into(),
                canonical_model_id: "step-5-preview-free".into(),
                wire_model: "step-5-preview-free".into(),
                compatibility_profile: None,
                headers: [
                    ("x-opencode-client".to_string(), "cli".to_string()),
                    ("x-opencode-session".to_string(), "ses_test".to_string()),
                ]
                .into_iter()
                .collect(),
                auth: V3ProviderAuthHandle {
                    alias: "key3".into(),
                    secret: V3ProviderAuthSecretHandle::ApiKey("secret-value".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: None,
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({"model":"step-5-preview-free","stream":true,"tools":[{"type":"function","function":{"name":"bash"}}]}),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::OpenAiChat,
            wire,
            true,
        )
        .unwrap();
        let headers = request
            .provider_headers()
            .iter()
            .map(|header| (header.name().to_string(), header.value().to_string()))
            .collect::<Vec<_>>();
        assert_eq!(
            headers,
            vec![
                ("x-opencode-client".to_string(), "cli".to_string()),
                ("x-opencode-session".to_string(), "ses_test".to_string()),
            ]
        );
    }

    #[test]
    fn anthropic_transport_request_keeps_provider_sse_first_frame_timeout() {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-sse-first-frame-timeout-anthropic",
            V3ResponsesProviderTarget {
                provider_id: "anthropic-test".into(),
                provider_type: "anthropic".into(),
                interface_id: "default".into(),
                base_url: "http://upstream.invalid".into(),
                canonical_model_id: "claude-sonnet-5".into(),
                wire_model: "claude-sonnet-5".into(),
                compatibility_profile: None,
                headers: Default::default(),
                auth: V3ProviderAuthHandle {
                    alias: "key1".into(),
                    secret: V3ProviderAuthSecretHandle::Environment("A1".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: Some(456_000),
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({"model": "claude-sonnet-5", "max_tokens": 100}),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::Anthropic,
            wire,
            true,
        )
        .unwrap();
        assert_eq!(
            request.sse_first_frame_timeout_ms(),
            Some(456_000),
            "the configured SSE first-frame timeout must reach the Anthropic HTTP transport request"
        );
    }

    #[test]
    fn gemini_transport_request_keeps_provider_sse_first_frame_timeout() {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-sse-first-frame-timeout-gemini",
            V3ResponsesProviderTarget {
                provider_id: "gemini-test".into(),
                provider_type: "gemini".into(),
                interface_id: "default".into(),
                base_url: "http://upstream.invalid".into(),
                canonical_model_id: "gemini-2.5-flash".into(),
                wire_model: "gemini-2.5-flash".into(),
                compatibility_profile: None,
                headers: Default::default(),
                auth: V3ProviderAuthHandle {
                    alias: "key1".into(),
                    secret: V3ProviderAuthSecretHandle::Environment("G1".into()),
                },
                responses_transport: V3ResponsesTransportKind::Http,
                websocket_v2_url: None,
                provider_request_cleanup: Default::default(),
                request_timeout_ms: 300_000,
                sse_first_frame_timeout_ms: Some(789_000),
                initial_concurrency_budget: 8,
                concurrency_acquire_timeout_ms: 60_000,
            },
            json!({"model": "gemini-2.5-flash", "contents": []}),
        )
        .unwrap();
        let request = build_v3_provider_transport_request_for_protocol(
            V3HubProviderWireProtocol::Gemini,
            wire,
            true,
        )
        .unwrap();
        assert_eq!(
            request.sse_first_frame_timeout_ms(),
            Some(789_000),
            "the configured SSE first-frame timeout must reach the Gemini HTTP transport request"
        );
    }
    #[test]
    fn provider_wire_protocol_alias_table_covers_entries_and_provider_types() {
        for (alias, protocol) in [
            ("responses", V3HubProviderWireProtocol::Responses),
            ("openai_responses", V3HubProviderWireProtocol::Responses),
            ("openai-responses", V3HubProviderWireProtocol::Responses),
            ("anthropic", V3HubProviderWireProtocol::Anthropic),
            ("anthropic_messages", V3HubProviderWireProtocol::Anthropic),
            ("anthropic-messages", V3HubProviderWireProtocol::Anthropic),
            ("openai_chat", V3HubProviderWireProtocol::OpenAiChat),
            ("openai-chat", V3HubProviderWireProtocol::OpenAiChat),
            ("chat_completions", V3HubProviderWireProtocol::OpenAiChat),
            ("chat-completions", V3HubProviderWireProtocol::OpenAiChat),
            ("gemini", V3HubProviderWireProtocol::Gemini),
            ("gemini_chat", V3HubProviderWireProtocol::Gemini),
            ("gemini-chat", V3HubProviderWireProtocol::Gemini),
        ] {
            assert_eq!(
                provider_wire_protocol_for_entry_protocol(alias),
                Some(protocol)
            );
            assert_eq!(
                provider_wire_protocol_for_provider_type("provider", alias),
                Ok(protocol)
            );
        }
        for provider_only in ["openai_chat_completions", "openai-chat-completions"] {
            assert_eq!(
                provider_wire_protocol_for_entry_protocol(provider_only),
                None
            );
            assert_eq!(
                provider_wire_protocol_for_provider_type("provider", provider_only),
                Ok(V3HubProviderWireProtocol::OpenAiChat)
            );
        }
        assert_eq!(
            provider_wire_protocol_for_provider_type("provider", "unsupported"),
            Err(
                "selected unsupported provider wire protocol: provider=provider type=unsupported"
                    .to_string()
            )
        );
    }
}
