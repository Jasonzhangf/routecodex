//! Provider credential resolution and upstream model-discovery parsing.
//!
//! Sibling of `transport.rs` for the WebUI onboarding model-discovery request.
//! `provider_auth.rs` keeps the secret-resolution policy (`resolve_secret`,
//! `${VAR}` / `${VAR:-default}` expansion) next to the discovery response parser,
//! while the `reqwest` GET stays in `transport.rs` — the transport surface the
//! boundary gate names as owning provider HTTP, and the module whose anchored
//! symbols (`is_v3_anthropic_provider_request_header_name`,
//! `V3Transport13ResponsesRequest`) the relay-parity closeout gate checks.
use crate::wire::{V3ProviderAuthHandle, V3ProviderAuthSecretHandle};
use crate::{V3ProviderCancellation, V3ProviderError};
use routecodex_v3_config::table_fsm;
use routecodex_v3_oauth::V3OAuthCredentialGeneration;
use std::time::Duration;

/// Provider-owned dispatch credentials. Debug never exposes the bearer.
#[derive(Clone)]
pub struct V3ResolvedProviderAuth {
    secret: String,
    pub is_oauth: bool,
    pub oauth_generation: Option<V3OAuthCredentialGeneration>,
}

impl std::fmt::Debug for V3ResolvedProviderAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("V3ResolvedProviderAuth")
            .field("is_oauth", &self.is_oauth)
            .field("oauth_generation", &self.oauth_generation)
            .finish_non_exhaustive()
    }
}

impl V3ResolvedProviderAuth {
    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }
}

pub(crate) async fn resolve_secret(
    request_id: &str,
    provider_id: &str,
    auth: &V3ProviderAuthHandle,
    request_budget: Option<Duration>,
    cancellation: Option<V3ProviderCancellation>,
) -> Result<String, V3ProviderError> {
    Ok(resolve_provider_auth(
        request_id,
        provider_id,
        auth,
        request_budget,
        cancellation,
        None,
    )
    .await?
    .secret)
}

pub(crate) async fn resolve_provider_auth(
    request_id: &str,
    provider_id: &str,
    auth: &V3ProviderAuthHandle,
    request_budget: Option<Duration>,
    cancellation: Option<V3ProviderCancellation>,
    rejected_generation: Option<&V3OAuthCredentialGeneration>,
) -> Result<V3ResolvedProviderAuth, V3ProviderError> {
    resolve_provider_auth_with_client(
        request_id,
        provider_id,
        auth,
        request_budget,
        cancellation,
        rejected_generation,
        &crate::shared::ReqwestOAuthRefreshClient { request_budget },
    )
    .await
}

pub(crate) async fn resolve_provider_auth_with_client<
    C: routecodex_v3_oauth::V3OAuthRefreshClient,
>(
    request_id: &str,
    provider_id: &str,
    auth: &V3ProviderAuthHandle,
    request_budget: Option<Duration>,
    cancellation: Option<V3ProviderCancellation>,
    rejected_generation: Option<&V3OAuthCredentialGeneration>,
    client: &C,
) -> Result<V3ResolvedProviderAuth, V3ProviderError> {
    let mut oauth_generation = None;
    let secret = match &auth.secret {
        V3ProviderAuthSecretHandle::Environment(name) => {
            std::env::var(name).map_err(|_| V3ProviderError::MissingAuthSecret {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                auth_alias: auth.alias.clone(),
            })?
        }
        V3ProviderAuthSecretHandle::TokenFile(path) => tokio::fs::read_to_string(path)
            .await
            .map_err(|error| V3ProviderError::AuthSecretRead {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                auth_alias: auth.alias.clone(),
                reason: error.to_string(),
            })?,
        V3ProviderAuthSecretHandle::SecretFile { path, key } => {
            let content = tokio::fs::read_to_string(path).await.map_err(|error| {
                V3ProviderError::AuthSecretRead {
                    request_id: request_id.to_string(),
                    provider_id: provider_id.to_string(),
                    auth_alias: auth.alias.clone(),
                    reason: error.to_string(),
                }
            })?;
            // 解析归 config 层（编译期已校验 key 存在），运行时只取值。
            routecodex_v3_config::resolve_v3_secret_file_key(&content, key).map_err(|reason| {
                V3ProviderError::AuthSecretRead {
                    request_id: request_id.to_string(),
                    provider_id: provider_id.to_string(),
                    auth_alias: auth.alias.clone(),
                    reason,
                }
            })?
        }
        V3ProviderAuthSecretHandle::ApiKey(value) => expand_env_vars(value),
        V3ProviderAuthSecretHandle::OAuth(declaration) => {
            let resolution = crate::shared::resolve_oauth_with_budget(
                declaration,
                request_budget,
                rejected_generation,
                client,
            );
            let result = match cancellation {
                Some(cancellation) => tokio::select! {
                    _ = cancellation.cancelled() => {
                        return Err(V3ProviderError::ClientDisconnect {
                            request_id: request_id.to_string(),
                            provider_id: provider_id.to_string(),
                        });
                    }
                    result = resolution => result,
                },
                None => resolution.await,
            };
            let resolved = result.map_err(|error| V3ProviderError::OAuthCredential {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                auth_alias: auth.alias.clone(),
                reason: error,
            })?;
            oauth_generation = Some(resolved.credential_generation().clone());
            resolved.access_token().to_owned()
        }
    };
    let secret = secret.trim().to_string();
    if secret.is_empty() {
        return Err(V3ProviderError::MissingAuthSecret {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            auth_alias: auth.alias.clone(),
        });
    }
    Ok(V3ResolvedProviderAuth {
        secret,
        is_oauth: oauth_generation.is_some(),
        oauth_generation,
    })
}

fn expand_env_vars(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut result = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j] != b'}' {
                j += 1;
            }
            if j < bytes.len() {
                let inner = &input[i + 2..j];
                let (var_name, default_val) = if let Some(dash_pos) = inner.find(":-") {
                    (&inner[..dash_pos], Some(&inner[dash_pos + 2..]))
                } else {
                    (inner, None)
                };
                let env_val = std::env::var(var_name).ok().unwrap_or_default();
                let replacement = if env_val.is_empty() {
                    default_val.unwrap_or("")
                } else {
                    &env_val
                };
                result.push_str(replacement);
                i = j + 1;
                continue;
            }
        }
        result.push(bytes[i] as char);
        i += 1;
    }
    result
}

/// 按 provider 协议拼模型发现地址；空 base_url 与未知 provider 类型显式失败。
// @table:decisions object=DiscoveryModelsUrlSuffix module=provider-auth
const DISCOVERY_MODELS_URL_SUFFIXES: &[(&str, &str)] = &[
    ("openai_chat", "/models"),
    ("responses", "/models"),
    ("anthropic", "/v1/models"),
    ("gemini", "/v1beta/models"),
];

pub(crate) fn discovery_models_url(
    provider_id: &str,
    provider_type: &str,
    base_url: &str,
) -> Result<String, V3ProviderError> {
    let base = base_url.trim_end_matches('/');
    if base.is_empty() {
        return Err(V3ProviderError::InvalidBaseUrl {
            request_id: crate::transport::DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: "base_url is empty; model discovery needs an absolute http(s) base URL"
                .to_string(),
        });
    }
    let Some(suffix) =
        table_fsm::select(DISCOVERY_MODELS_URL_SUFFIXES, |row| row.0 == provider_type)
            .map(|row| row.1)
    else {
        return Err(V3ProviderError::InvalidBaseUrl {
            request_id: crate::transport::DISCOVERY_REQUEST_ID.to_string(),
            provider_id: provider_id.to_string(),
            reason: format!("model discovery is not defined for provider type {provider_type}"),
        });
    };
    Ok(format!("{base}{suffix}"))
}

/// 发现条目里 capabilities 的来源：`detected` = provider 明确声明过，`default` = provider 只给了 id。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum V3DiscoveredModelSource {
    Detected,
    Default,
}

/// 上游发现返回的单个模型条目（`{name, capabilities, maxTokens?, maxContextTokens?, source}`）；
/// 能力与限额只在 provider 真的声明过时才有值，未声明时字段整体缺席。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct V3DiscoveredModel {
    pub name: String,
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    pub source: V3DiscoveredModelSource,
}

/// 解析模型发现响应体：只认 provider 声明的数组形状，去空白与重复，绝不猜测。
pub(crate) fn extract_discovered_models(
    provider_id: &str,
    provider_type: &str,
    url: &str,
    body: &serde_json::Value,
) -> Result<Vec<V3DiscoveredModel>, V3ProviderError> {
    let unrecognized = |detail: &str| V3ProviderError::ResponseBody {
        request_id: crate::transport::DISCOVERY_REQUEST_ID.to_string(),
        provider_id: provider_id.to_string(),
        reason: format!("model discovery GET {url} response shape is unrecognized: {detail}"),
    };
    let items = if provider_type == "gemini" {
        body.get("models")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| unrecognized("missing `models` array"))?
    } else {
        body.get("data")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| unrecognized("missing `data` array"))?
    };
    let mut models: Vec<V3DiscoveredModel> = Vec::new();
    for item in items {
        let raw_name = if provider_type == "gemini" {
            item.get("name")
                .and_then(serde_json::Value::as_str)
                .map(|name| name.trim_start_matches("models/"))
                .ok_or_else(|| unrecognized("`models[].name` is missing"))?
        } else {
            item.get("id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| unrecognized("`data[].id` is missing"))?
        };
        let name = raw_name.trim().to_string();
        if name.is_empty() || models.iter().any(|model| model.name == name) {
            continue;
        }
        let model = discovered_model(provider_type, name, item).map_err(|reason| {
            V3ProviderError::InternalTransport {
                request_id: crate::transport::DISCOVERY_REQUEST_ID.to_string(),
                provider_id: provider_id.to_string(),
                lane: crate::V3ProviderInternalTransportLane::Response,
                reason: reason.to_string(),
            }
        })?;
        models.push(model);
    }
    Ok(models)
}

enum CapabilityPlan {
    Emit(&'static [&'static str]),
    PreserveToken,
    Ignore,
}

use CapabilityPlan::{Emit, Ignore, PreserveToken};
type CapabilityRule = (i32, Option<&'static str>, Option<bool>, CapabilityPlan);

// Exact aliases and the empty token outrank source-specific policies for unknown tokens.
// @table:decisions object=CapabilityToken module=provider-discovery
#[rustfmt::skip]
const CAPABILITY_TOKENS: &[CapabilityRule] = &[
    (0, Some("text"), None, Emit(&["text"])),
    (0, Some("input_text"), None, Emit(&["text"])),
    (0, Some("generatecontent"), None, Emit(&["text"])),
    (0, Some("tools"), None, Emit(&["tools"])),
    (0, Some("tool_choice"), None, Emit(&["tools"])),
    (0, Some("function_calling"), None, Emit(&["tools"])),
    (0, Some("function_call"), None, Emit(&["tools"])),
    (0, Some("reasoning"), None, Emit(&["reasoning"])),
    (0, Some("thinking"), None, Emit(&["reasoning"])),
    (0, Some("reasoning_effort"), None, Emit(&["reasoning"])),
    (0, Some("include_reasoning"), None, Emit(&["reasoning"])),
    (0, Some("vision"), None, Emit(&["multimodal", "vision"])),
    (0, Some("image"), None, Emit(&["multimodal", "vision"])),
    (0, Some("image_url"), None, Emit(&["multimodal", "vision"])),
    (0, Some("input_image"), None, Emit(&["multimodal", "vision"])),
    (0, Some("imageinput"), None, Emit(&["multimodal", "vision"])),
    (0, Some("multimodal"), None, Emit(&["multimodal"])),
    (0, Some("web_search"), None, Emit(&["web_search"])),
    (0, Some("web_search_direct"), None, Emit(&["web_search"])),
    (0, Some("longcontext"), None, Emit(&["longcontext"])),
    (0, Some(""), None, Ignore),
    (1, None, Some(true), Ignore),
    (1, None, Some(false), PreserveToken),
];

/// 把 provider 声明映射成 runtime 已理解的 capability 词汇。
///
/// `strict` 用于 `supported_parameters` / `architecture.input_modalities` 这类
/// 参数名与模态名：未知 token 直接忽略。provider 显式给出的 `capabilities`
/// 数组走非 strict，未知 token 原样保留——那是 provider 自己的声明，不是本模块的推断。
fn map_capability_token(
    rules: &[CapabilityRule],
    token: &str,
    strict: bool,
) -> Result<Vec<String>, &'static str> {
    let lowered = token.trim().to_ascii_lowercase();
    let (_, _, _, plan) = table_fsm::precedence(rules, |(rank, name, source, _)| {
        (name.is_none_or(|key| key == lowered) && source.is_none_or(|s| s == strict))
            .then_some(*rank)
    })
    .map_err(|_| "ambiguous model discovery capability rules")?
    .ok_or("missing model discovery capability rule")?;
    Ok(match plan {
        Emit(values) => values.iter().map(|value| (*value).to_owned()).collect(),
        Ignore => Vec::new(),
        PreserveToken => vec![lowered],
    })
}

#[test]
fn capability_conflict_cannot_fall_through_to_preservation_or_ignore() {
    let rules = [
        (0, Some("a"), None, Emit(&["text"])),
        (0, Some("a"), None, Emit(&["tools"])),
        (1, None, Some(true), Ignore),
        (1, None, Some(false), PreserveToken),
    ];
    for strict in [false, true] {
        assert_eq!(
            map_capability_token(&rules, " A ", strict),
            Err("ambiguous model discovery capability rules")
        );
    }
}

fn declared_capabilities(
    provider_type: &str,
    item: &serde_json::Value,
) -> Result<Vec<String>, &'static str> {
    let mut capabilities: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut collect = |tokens: &serde_json::Value, strict: bool| -> Result<(), &'static str> {
        for token in tokens.as_array().into_iter().flatten() {
            if let Some(token) = token.as_str() {
                capabilities.extend(map_capability_token(CAPABILITY_TOKENS, token, strict)?);
            }
        }
        Ok(())
    };
    if let Some(declared) = item.get("capabilities") {
        collect(declared, false)?;
    }
    if let Some(parameters) = item.get("supported_parameters") {
        collect(parameters, true)?;
    }
    if let Some(modalities) = item
        .get("architecture")
        .and_then(|architecture| architecture.get("input_modalities"))
    {
        collect(modalities, true)?;
    }
    if provider_type == "gemini" {
        if let Some(methods) = item.get("supportedGenerationMethods") {
            collect(methods, true)?;
        }
    }
    Ok(capabilities.into_iter().collect())
}

fn declared_limit(item: &serde_json::Value, keys: &[&str]) -> Option<u64> {
    table_fsm::ordered(keys, |key| {
        item.get(*key).is_some_and(serde_json::Value::is_u64)
    })
    .and_then(|key| item.get(*key)?.as_u64())
    .filter(|limit| *limit > 0)
}

fn discovered_model(
    provider_type: &str,
    name: String,
    item: &serde_json::Value,
) -> Result<V3DiscoveredModel, &'static str> {
    let capabilities = declared_capabilities(provider_type, item)?;
    let max_context_tokens = declared_limit(
        item,
        &[
            "context_length",
            "max_context_tokens",
            "maxContextTokens",
            "max_context",
            "context_window",
            "inputTokenLimit",
        ],
    );
    let max_tokens = declared_limit(
        item,
        &[
            "max_tokens",
            "max_output_tokens",
            "maxOutputTokens",
            "max_completion_tokens",
            "outputTokenLimit",
        ],
    );
    let source = if capabilities.is_empty() && max_tokens.is_none() && max_context_tokens.is_none()
    {
        V3DiscoveredModelSource::Default
    } else {
        V3DiscoveredModelSource::Detected
    };
    Ok(V3DiscoveredModel {
        name,
        capabilities,
        max_tokens,
        max_context_tokens,
        source,
    })
}
