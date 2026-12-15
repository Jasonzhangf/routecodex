//! RouteCodex 内部配置层（internal）：集中承载 RouteCodex 内部控制特判与
//! 内部模型清单（模型家族判定、内置目录模型、隐藏未来模型等）。
//!
//! 分层约束：
//! - 判定数据全部来自编译期嵌入的 `internal.toml`（`INTERNAL_CONFIG_TOML`），
//!   代码本身只查表，不内联具体模型名 / 前缀 / 清单。
//! - 用户配置面（`types` / `validate` / `defaults` / `store`）不承载任何特判；
//!   用户写配置时无需关心 family / builtin / hidden 等内部语义。
//! - 路由层（target）、流水线 compat（runtime）、能力面（server models catalog）
//!   只消费本层判定结果，禁止内联具体模型名或自行实现等价判定。
//! - 本层只持有纯函数判定与静态清单，不持有运行时状态。

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// 编译期嵌入的内部配置资产（随包发布，无效即 fail-fast）。
pub const INTERNAL_CONFIG_TOML: &str = include_str!("internal.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InternalConfig {
    #[serde(default)]
    user_config_base_toml: String,
    #[serde(default)]
    model_families: BTreeMap<String, ModelFamily>,
    #[serde(default)]
    builtin_catalog_models: BuiltinCatalogModels,
    #[serde(default)]
    hidden_models: HiddenModels,
    #[serde(default)]
    debug_samples: DebugSamples,
    #[serde(default)]
    error_handling: ErrorHandling,
    #[serde(default)]
    observability: Observability,
    #[serde(default)]
    chat_process: ChatProcess,
    #[serde(default)]
    health_policy: V3InternalHealthPolicy,
}

pub fn v3_internal_user_config_authoring() -> crate::V3Config02AuthoringParsed {
    static AUTHORING: LazyLock<crate::V3Config02AuthoringParsed> = LazyLock::new(|| {
        let authoring = crate::parse_v3_config_02_authoring(&INTERNAL_CONFIG.user_config_base_toml)
            .expect("internal.toml user_config_base_toml must be valid V3 Config02 authoring");
        assert_eq!(authoring.version, 3);
        assert!(
            authoring.providers.is_empty(),
            "internal user-config base must not contain provider truth"
        );
        assert!(
            authoring.forwarders.is_empty(),
            "internal user-config base must not contain provider forwarders"
        );
        assert!(
            authoring.servers.is_empty(),
            "internal.toml must not declare servers or listener ports"
        );
        authoring
    });
    AUTHORING.clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3InternalErrorCategory {
    Transient,
    Recoverable,
    Unrecoverable,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ErrorHandling {
    #[serde(default)]
    transient_stages: Vec<String>,
    #[serde(default)]
    recoverable_http_statuses: Vec<u16>,
    #[serde(default)]
    unrecoverable_http_statuses: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3InternalErrorHandlingPolicy {
    pub transient_stages: Vec<String>,
    pub recoverable_http_statuses: Vec<u16>,
    pub unrecoverable_http_statuses: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3InternalHealthPolicy {
    pub http_403_streak_threshold: u32,
    pub auth_quota_cooldown_ms: u64,
    pub auth_quota_score_delta_milli: i32,
    pub recoverable_streak_threshold: u32,
    pub recoverable_cooldown_ms: u64,
    pub recoverable_score_delta_milli: i32,
    pub rate_limit_429_score_delta_milli: i32,
    pub success_recovery_delta_milli: i32,
    pub score_clamp_milli: [u32; 2],
    pub rate_limit_short_cooldown_ms: u64,
    pub rate_limit_burst_threshold: u32,
    pub rate_limit_window_ms: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatProcess {
    #[serde(default)]
    refill: ChatProcessRefill,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatProcessRefill {
    #[serde(default)]
    max_consecutive_refills: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3InternalChatProcessRefillPolicy {
    pub max_consecutive_refills: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelFamily {
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    exact: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct BuiltinCatalogModels {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    defaults: Vec<V3BuiltinModelDefaults>,
}

/// 内置目录模型默认元数据（内部配置真源，来自 `internal.toml`
/// `[builtin_catalog_models.defaults]`）：能力面（/v1/models 目录）用它构建
/// 内置条目的能力 / 上下文窗口 / 描述 / reasoning 级别预设。必填字段缺失
/// 或未知字段漂移一律反序列化失败 fail-fast（禁消费侧缺省补偿）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3BuiltinModelDefaults {
    pub model_id: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    pub description: String,
    pub default_reasoning_level: String,
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    pub minimal_client_version: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugSamples {
    #[serde(default = "default_error_samples_only")]
    error_samples_only: bool,
    #[serde(default)]
    error_sample_skip_statuses: Vec<u16>,
}

fn default_error_samples_only() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HiddenModels {
    #[serde(default)]
    exact: Vec<String>,
    #[serde(default)]
    prefixes: Vec<String>,
    #[serde(default)]
    future_family_prefix: Option<String>,
    #[serde(default)]
    future_min_version: Option<[u64; 2]>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observability {
    #[serde(default = "default_max_record_bytes")]
    max_record_bytes: u64,
}

fn default_max_record_bytes() -> u64 {
    100 * 1024 * 1024
}

static INTERNAL_CONFIG: LazyLock<InternalConfig> = LazyLock::new(|| {
    let config: InternalConfig = toml::from_str(INTERNAL_CONFIG_TOML)
        .expect("internal.toml must be valid TOML: compile-time embedded internal config asset");
    validate_internal_config(&config);
    config
});

pub fn v3_internal_error_handling() -> &'static V3InternalErrorHandlingPolicy {
    static POLICY: LazyLock<V3InternalErrorHandlingPolicy> = LazyLock::new(|| {
        let config = &INTERNAL_CONFIG.error_handling;
        assert!(!config.transient_stages.is_empty());
        V3InternalErrorHandlingPolicy {
            transient_stages: config.transient_stages.clone(),
            recoverable_http_statuses: config.recoverable_http_statuses.clone(),
            unrecoverable_http_statuses: config.unrecoverable_http_statuses.clone(),
        }
    });
    &POLICY
}

pub fn v3_internal_health_policy() -> &'static V3InternalHealthPolicy {
    &INTERNAL_CONFIG.health_policy
}

pub fn v3_internal_chat_process_refill_policy() -> &'static V3InternalChatProcessRefillPolicy {
    static POLICY: LazyLock<V3InternalChatProcessRefillPolicy> =
        LazyLock::new(|| V3InternalChatProcessRefillPolicy {
            max_consecutive_refills: INTERNAL_CONFIG.chat_process.refill.max_consecutive_refills,
        });
    &POLICY
}

/// Test-only injection of the typed refill limit.
///
/// The hook and its backing atomic are compiled only for this crate's own unit
/// tests or when the `test-hooks` cargo feature is enabled. The feature is
/// requested solely from dev-dependencies, so a shipped binary still has one
/// source: the compiled `internal.toml` value. It is not a user config, server
/// override, environment variable or dynamic API in a production binary.
/// `u32::MAX` means "no override".
#[cfg(any(test, feature = "test-hooks"))]
static CHAT_PROCESS_REFILL_MAX_TEST_OVERRIDE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(u32::MAX);

#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn v3_test_only_set_chat_process_refill_max_override(value: Option<u32>) {
    CHAT_PROCESS_REFILL_MAX_TEST_OVERRIDE.store(
        value.unwrap_or(u32::MAX),
        std::sync::atomic::Ordering::SeqCst,
    );
}

/// Effective compiled limit.
///
/// Production builds read only the compiled policy. Unit tests and `test-hooks`
/// builds may exercise public-entry tests with a process-wide override.
pub fn v3_effective_chat_process_refill_max() -> u32 {
    #[cfg(any(test, feature = "test-hooks"))]
    {
        let override_value =
            CHAT_PROCESS_REFILL_MAX_TEST_OVERRIDE.load(std::sync::atomic::Ordering::SeqCst);
        if override_value != u32::MAX {
            return override_value;
        }
    }
    v3_internal_chat_process_refill_policy().max_consecutive_refills
}

pub fn classify_v3_internal_provider_error(
    stage: &str,
    status: u16,
    code: &str,
) -> V3InternalErrorCategory {
    v3_internal_error_handling().classify(stage, status, code)
}

impl V3InternalErrorHandlingPolicy {
    fn classify(&self, stage: &str, status: u16, code: &str) -> V3InternalErrorCategory {
        use crate::table_fsm::ordered;
        use V3InternalErrorCategory::{Recoverable, Transient, Unrecoverable};

        // HTTP status outranks a stream-stage match. A header timeout has
        // no provider_http_ prefix and needs no separate transport exception.
        let status_in = |codes: &[u16]| ordered(codes, |value| *value == status).is_some();
        let transient_stage = ordered(&self.transient_stages, |value| value == stage).is_some();
        // @table:decisions object=ProviderErrorCategory module=config
        let rules = [
            (status_in(&self.unrecoverable_http_statuses), Unrecoverable),
            (status_in(&self.recoverable_http_statuses), Recoverable),
            (
                transient_stage && !code.starts_with("provider_http_"),
                Transient,
            ),
            (true, Recoverable),
        ];
        ordered(&rules, |row| row.0)
            .expect("the last category row is unconditional")
            .1
    }
}

/// 内部配置资产语义校验：必选 section 缺失、空清单、未归一化（含空白/大写）
/// 条目、重复条目、builtin id 无对应 defaults、defaults 缺关键元数据，一律
/// 视为无效资产 fail-fast panic（编译期资产不可能在运行时被修复，静默降级
/// 违反控制面规则；查找层按 trim+lowercase 归一化匹配，资产值必须已归一化，
/// 否则合法资产会静默 miss 落到消费方降级）。
fn validate_internal_config(config: &InternalConfig) {
    let gpt_family = config
        .model_families
        .get(GPT_FAMILY_KEY)
        .unwrap_or_else(|| panic!("internal.toml must define [model_families.{GPT_FAMILY_KEY}]"));
    assert!(
        gpt_family.prefix.is_some() || !gpt_family.exact.is_empty(),
        "internal.toml [model_families.{GPT_FAMILY_KEY}] must define prefix or exact"
    );
    if let Some(prefix) = &gpt_family.prefix {
        assert!(
            !prefix.trim().is_empty(),
            "internal.toml [model_families.{GPT_FAMILY_KEY}].prefix must be non-empty"
        );
        assert_eq!(
            &normalized_model_id(prefix),
            prefix,
            "internal.toml [model_families.{GPT_FAMILY_KEY}].prefix must be normalized (trimmed lowercase)"
        );
    }
    for id in &gpt_family.exact {
        assert!(
            !id.trim().is_empty(),
            "internal.toml [model_families.{GPT_FAMILY_KEY}].exact entries must be non-empty"
        );
        assert_eq!(
            &normalized_model_id(id),
            id,
            "internal.toml [model_families.{GPT_FAMILY_KEY}].exact entries must be normalized (trimmed lowercase)"
        );
    }

    assert!(
        !config.builtin_catalog_models.ids.is_empty(),
        "internal.toml [builtin_catalog_models].ids must be non-empty"
    );
    assert!(
        !config.builtin_catalog_models.defaults.is_empty(),
        "internal.toml [builtin_catalog_models].defaults must be non-empty"
    );
    for id in &config.builtin_catalog_models.ids {
        assert!(
            !id.trim().is_empty(),
            "internal.toml [builtin_catalog_models].ids entries must be non-empty"
        );
        assert_eq!(
            &normalized_model_id(id),
            id,
            "internal.toml [builtin_catalog_models].ids entries must be normalized (trimmed lowercase)"
        );
        assert!(
            config
                .builtin_catalog_models
                .defaults
                .iter()
                .any(|defaults| &defaults.model_id == id),
            "internal.toml builtin catalog model {id} must have a matching defaults entry"
        );
    }
    let mut seen_ids = std::collections::BTreeSet::new();
    for defaults in &config.builtin_catalog_models.defaults {
        assert!(
            !defaults.model_id.trim().is_empty(),
            "internal.toml builtin defaults model_id must be non-empty"
        );
        assert_eq!(
            &normalized_model_id(&defaults.model_id),
            &defaults.model_id,
            "internal.toml builtin defaults model_id must be normalized (trimmed lowercase)"
        );
        assert!(
            seen_ids.insert(defaults.model_id.clone()),
            "internal.toml builtin defaults model_id must not repeat: {}",
            defaults.model_id
        );
        assert!(
            !defaults.capabilities.is_empty(),
            "internal.toml builtin defaults {} must define capabilities",
            defaults.model_id
        );
        assert!(
            !defaults.reasoning_efforts.is_empty(),
            "internal.toml builtin defaults {} must define reasoning_efforts",
            defaults.model_id
        );
    }

    assert!(
        !config.hidden_models.exact.is_empty() || !config.hidden_models.prefixes.is_empty(),
        "internal.toml [hidden_models] must define exact or prefixes"
    );
    for id in &config.hidden_models.exact {
        assert!(
            !id.trim().is_empty(),
            "internal.toml [hidden_models].exact entries must be non-empty"
        );
        assert_eq!(
            &normalized_model_id(id),
            id,
            "internal.toml [hidden_models].exact entries must be normalized (trimmed lowercase)"
        );
    }
    for prefix in &config.hidden_models.prefixes {
        assert!(
            !prefix.trim().is_empty(),
            "internal.toml [hidden_models].prefixes entries must be non-empty"
        );
        assert_eq!(
            &normalized_model_id(prefix),
            prefix,
            "internal.toml [hidden_models].prefixes entries must be normalized (trimmed lowercase)"
        );
    }
    match (
        config.hidden_models.future_family_prefix.as_deref(),
        config.hidden_models.future_min_version.as_ref(),
    ) {
        (Some(prefix), Some(_)) => {
            assert!(
                !prefix.trim().is_empty(),
                "internal.toml [hidden_models].future_family_prefix must be non-empty"
            );
            assert_eq!(
                &normalized_model_id(prefix),
                prefix,
                "internal.toml [hidden_models].future_family_prefix must be normalized (trimmed lowercase)"
            );
        }
        (None, None) => {}
        _ => panic!(
            "internal.toml [hidden_models] future_family_prefix and future_min_version must be declared together"
        ),
    }
    let health = &config.health_policy;
    assert!(health.http_403_streak_threshold > 0);
    assert!(health.recoverable_streak_threshold > 0);
    assert!(health.auth_quota_cooldown_ms > 0);
    assert!(health.rate_limit_short_cooldown_ms > 0);
    assert!(health.rate_limit_burst_threshold > 0);
    assert!(health.rate_limit_window_ms > 0);
    assert!(health.rate_limit_short_cooldown_ms < health.recoverable_cooldown_ms);
    assert!(health.auth_quota_score_delta_milli < 0);
    assert!(health.recoverable_score_delta_milli < 0);
    assert!(health.rate_limit_429_score_delta_milli <= -30);
    assert!(health.rate_limit_429_score_delta_milli <= health.recoverable_score_delta_milli);
    assert!(health.success_recovery_delta_milli > 0);
    assert_eq!(health.score_clamp_milli, [10, 150]);
}

/// 家族名 key（对应 `internal.toml` `[model_families]` 的 key）。
const GPT_FAMILY_KEY: &str = "gpt";

/// 模型 id 归一化：trim + 小写（配置资产统一存小写）。
fn normalized_model_id(model_id: &str) -> String {
    model_id.trim().to_ascii_lowercase()
}

/// 内置 Codex 目录模型清单（内部配置真源，来自 `internal.toml`）：路由组内
/// 存在对应模型引用时以 builtin 目录入口暴露（能力面构建内置条目元数据）；
/// 路由候选展开对 builtin 模型跳过 requested-model 过滤。
pub fn v3_builtin_catalog_model_ids() -> &'static [String] {
    &INTERNAL_CONFIG.builtin_catalog_models.ids
}

/// 内置 Codex 目录模型判定（`internal.toml` `[builtin_catalog_models]` 成员判定）。
pub fn is_v3_builtin_catalog_model(model_id: &str) -> bool {
    let normalized = normalized_model_id(model_id);
    crate::table_fsm::select(v3_builtin_catalog_model_ids(), |id| *id == normalized).is_some()
}

/// 内置目录模型的默认元数据查询（按 model_id 精确匹配，命中即内置预设）。
pub fn v3_builtin_model_defaults(model_id: &str) -> Option<&'static V3BuiltinModelDefaults> {
    let normalized = normalized_model_id(model_id);
    crate::table_fsm::select(
        &INTERNAL_CONFIG.builtin_catalog_models.defaults,
        |defaults| defaults.model_id == normalized,
    )
}

/// 隐藏的 Codex 未来模型判定（`internal.toml` `[hidden_models]`）：不在任何
/// 模型目录 / 能力面暴露。
pub fn is_v3_hidden_codex_future_model(model_id: &str) -> bool {
    let normalized = normalized_model_id(model_id);
    crate::table_fsm::select(&INTERNAL_CONFIG.hidden_models.exact, |id| *id == normalized).is_some()
        || crate::table_fsm::ordered(&INTERNAL_CONFIG.hidden_models.prefixes, |prefix| {
            normalized.starts_with(prefix)
        })
        .is_some()
        || is_hidden_future_codex_gpt_version(&normalized)
}

/// Codex GPT 未来版本判定（`internal.toml` `[hidden_models]`
/// `future_family_prefix` + `future_min_version`）：归一化 id 去掉族前缀后必须是
/// `<major>[.<minor>]`，且版本号后紧邻合法边界（结尾、`-`、`.`、`/`、`_`）；
/// `(major, minor)` 字典序 >= 声明下限即隐藏。族前缀不匹配、无版本号或边界非法
/// （如 `gpt-5.6x`）一律不隐藏，避免误伤无关模型。
fn is_hidden_future_codex_gpt_version(normalized: &str) -> bool {
    let hidden = &INTERNAL_CONFIG.hidden_models;
    let (Some(prefix), Some(min)) = (
        hidden.future_family_prefix.as_deref(),
        hidden.future_min_version.as_ref(),
    ) else {
        return false;
    };
    let Some(rest) = normalized.strip_prefix(prefix) else {
        return false;
    };
    let Some((version, boundary_ok)) = parse_codex_gpt_version(rest) else {
        return false;
    };
    boundary_ok && version >= (min[0], min[1])
}

/// 解析 `<major>[.<minor>]`，返回版本与版本段后边界是否合法。
fn parse_codex_gpt_version(rest: &str) -> Option<((u64, u64), bool)> {
    let (major, tail) = split_leading_digits(rest)?;
    let (minor, after) = match tail.strip_prefix('.') {
        Some(remainder) => {
            let (minor, after) = split_leading_digits(remainder)?;
            (minor, after)
        }
        None => (0, tail),
    };
    let boundary_ok = matches!(after.chars().next(), None | Some('-' | '.' | '/' | '_'));
    Some(((major, minor), boundary_ok))
}

fn split_leading_digits(value: &str) -> Option<(u64, &str)> {
    let end = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    if end == 0 {
        return None;
    }
    value[..end]
        .parse()
        .ok()
        .map(|number| (number, &value[end..]))
}

/// gpt 家族模型判定（`internal.toml` `[model_families.gpt]`）：路由层特殊场景
/// （requested-model 过滤豁免）与 provider compat 面（hosted web_search 保留、
/// 响应密文保留）与配置校验面（gpt 系列自动补 text 能力）共用。判定数据真源
/// 在本层，路由 / 流水线 / 能力面节点只消费判定结果、不感知具体模型名。
/// Whether ordinary debug samples are suppressed unless explicitly forced by error evidence.
pub fn v3_error_samples_only() -> bool {
    INTERNAL_CONFIG.debug_samples.error_samples_only
}

/// HTTP statuses whose forced error evidence should not be persisted.
pub fn v3_error_sample_skip_statuses() -> &'static [u16] {
    &INTERNAL_CONFIG.debug_samples.error_sample_skip_statuses
}

/// Maximum serialized bytes for one persisted WebUI observability record.
pub fn v3_observability_max_record_bytes() -> u64 {
    INTERNAL_CONFIG.observability.max_record_bytes
}

pub fn is_v3_gpt_family_model(model_id: &str) -> bool {
    let normalized = normalized_model_id(model_id);
    let Some(family) = INTERNAL_CONFIG.model_families.get(GPT_FAMILY_KEY) else {
        return false;
    };
    crate::table_fsm::select(&family.exact, |id| *id == normalized).is_some()
        || family
            .prefix
            .as_deref()
            .is_some_and(|prefix| normalized.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_sample_policy_is_internal_and_defaulted() {
        assert!(v3_error_samples_only());
        assert_eq!(v3_error_sample_skip_statuses(), &[401, 402, 403, 429, 503]);
        assert_eq!(v3_observability_max_record_bytes(), 100 * 1024 * 1024);
    }

    #[test]
    fn internal_toml_is_valid_and_non_empty() {
        let config: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        validate_internal_config(&config);
        assert!(config.model_families.contains_key(GPT_FAMILY_KEY));
        assert!(!config.builtin_catalog_models.ids.is_empty());
        assert!(
            !config.hidden_models.exact.is_empty() || !config.hidden_models.prefixes.is_empty()
        );
    }

    // 503 使用共享可恢复计数，403 使用独立可恢复计数。
    #[test]
    fn upstream_unavailable_status_is_recoverable_with_the_declared_threshold() {
        let policy = v3_internal_error_handling();
        assert!(!policy.unrecoverable_http_statuses.contains(&503));
        assert!(policy.recoverable_http_statuses.contains(&503));
        assert_eq!(
            classify_v3_internal_provider_error(
                "V3ProviderReqOutbound09TransportRequest",
                503,
                "provider_http_503"
            ),
            V3InternalErrorCategory::Recoverable
        );
        assert!(!policy.unrecoverable_http_statuses.contains(&403));
        assert!(policy.recoverable_http_statuses.contains(&403));
        for status in [401_u16, 402] {
            assert_eq!(
                classify_v3_internal_provider_error(
                    "V3ProviderReqOutbound09TransportRequest",
                    status,
                    "provider_auth_failure"
                ),
                V3InternalErrorCategory::Unrecoverable,
                "status={status}"
            );
        }
    }

    #[test]
    fn invalid_internal_assets_fail_fast() {
        fn parse(raw: &str) -> InternalConfig {
            let mut config: InternalConfig = toml::from_str(raw).expect("syntactically valid");
            // Keep the health section valid so only the selected catalog defect can fail.
            config.health_policy = v3_internal_health_policy().clone();
            config
        }
        let missing_family = parse("[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[hidden_models]\nexact = [\"gpt-5.6\"]\n");
        let missing_builtin_defaults = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[hidden_models]\nexact = [\"gpt-5.6\"]\n");
        let empty_ids = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = []\n[hidden_models]\nexact = [\"gpt-5.6\"]\n");
        let missing_hidden = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n");
        let unnormalized_builtin_id = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\" GPT-5.5 \"]\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\ndescription = \"x\"\ndefault_reasoning_level = \"medium\"\nreasoning_efforts = [\"low\"]\nminimal_client_version = \"0.98.0\"\n[hidden_models]\nexact = [\"gpt-5.6\"]\n");
        let empty_reasoning_defaults = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\ndescription = \"x\"\ndefault_reasoning_level = \"medium\"\nreasoning_efforts = []\nminimal_client_version = \"0.98.0\"\n[hidden_models]\nexact = [\"gpt-5.6\"]\n");
        let duplicate_builtin_defaults = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\ndescription = \"x\"\ndefault_reasoning_level = \"medium\"\nreasoning_efforts = [\"low\"]\nminimal_client_version = \"0.98.0\"\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\ndescription = \"x\"\ndefault_reasoning_level = \"medium\"\nreasoning_efforts = [\"low\"]\nminimal_client_version = \"0.98.0\"\n[hidden_models]\nexact = [\"gpt-5.6\"]\n");
        let empty_hidden_prefix = parse("[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\ndescription = \"x\"\ndefault_reasoning_level = \"medium\"\nreasoning_efforts = [\"low\"]\nminimal_client_version = \"0.98.0\"\n[hidden_models]\nprefixes = [\"\"]\n");
        for invalid in [
            missing_family,
            missing_builtin_defaults,
            empty_ids,
            missing_hidden,
            unnormalized_builtin_id,
            empty_reasoning_defaults,
            duplicate_builtin_defaults,
            empty_hidden_prefix,
        ] {
            let result = std::panic::catch_unwind(|| validate_internal_config(&invalid));
            assert!(
                result.is_err(),
                "semantically invalid internal asset must fail fast"
            );
        }
    }

    #[test]
    fn unknown_fields_and_missing_required_metadata_rejected() {
        let unknown_field = "[model_families.gpt]\nprefix = \"gpt-\"\nunknown_section = 1\n";
        assert!(
            toml::from_str::<InternalConfig>(unknown_field).is_err(),
            "unknown fields must be rejected"
        );
        for legacy_probe_field in [
            "[error_handling]\nrecoverable_probe_interval_ms = 900000\n",
            "[error_handling]\nunrecoverable_probe_interval_ms = 1800000\n",
        ] {
            assert!(
                toml::from_str::<InternalConfig>(legacy_probe_field).is_err(),
                "retired error_handling probe interval field must be rejected: {legacy_probe_field}"
            );
        }
        let mut invalid_auth_delta: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        invalid_auth_delta
            .health_policy
            .auth_quota_score_delta_milli = 0;
        let mut invalid_recoverable_delta: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        invalid_recoverable_delta
            .health_policy
            .recoverable_score_delta_milli = 1;
        let mut invalid_rate_limit_delta: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        invalid_rate_limit_delta
            .health_policy
            .rate_limit_429_score_delta_milli = -10;
        let mut invalid_burst_threshold: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        invalid_burst_threshold
            .health_policy
            .rate_limit_burst_threshold = 0;
        let mut invalid_rate_limit_window: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        invalid_rate_limit_window.health_policy.rate_limit_window_ms = 0;
        for invalid in [
            invalid_auth_delta,
            invalid_recoverable_delta,
            invalid_rate_limit_delta,
            invalid_burst_threshold,
            invalid_rate_limit_window,
        ] {
            assert!(
                std::panic::catch_unwind(|| validate_internal_config(&invalid)).is_err(),
                "invalid health_policy score delta must fail fast"
            );
        }
        let missing_description = "[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\nreasoning_efforts = [\"low\"]\n[hidden_models]\nexact = [\"gpt-5.6\"]\n";
        assert!(
            toml::from_str::<InternalConfig>(missing_description).is_err(),
            "defaults without description must fail deserialization"
        );
        let missing_client_version = "[model_families.gpt]\nprefix = \"gpt-\"\n[builtin_catalog_models]\nids = [\"gpt-5.5\"]\n[[builtin_catalog_models.defaults]]\nmodel_id = \"gpt-5.5\"\ncapabilities = [\"text\"]\ndescription = \"x\"\ndefault_reasoning_level = \"medium\"\nreasoning_efforts = [\"low\"]\n[hidden_models]\nexact = [\"gpt-5.6\"]\n";
        assert!(
            toml::from_str::<InternalConfig>(missing_client_version).is_err(),
            "defaults without minimal_client_version must fail deserialization"
        );
    }

    #[test]
    fn builtin_catalog_model_positive_and_negative() {
        assert!(is_v3_builtin_catalog_model("gpt-5.5"));
        assert!(is_v3_builtin_catalog_model(" gpt-5.5 "));
        assert!(is_v3_builtin_catalog_model("GPT-5.5"));
        assert!(!is_v3_builtin_catalog_model("gpt-5.6-sol"));
        assert!(!is_v3_builtin_catalog_model("gpt-4o"));
        assert!(!is_v3_builtin_catalog_model("deepseek-v4-flash"));
    }

    #[test]
    fn hidden_future_model_positive_and_negative() {
        assert!(is_v3_hidden_codex_future_model("gpt-5.6"));
        assert!(is_v3_hidden_codex_future_model("gpt-5.6-sol"));
        assert!(is_v3_hidden_codex_future_model("GPT-5.6-SOL"));
        assert!(is_v3_hidden_codex_future_model("gpt-5.7"));
        assert!(is_v3_hidden_codex_future_model("gpt-6"));
        assert!(is_v3_hidden_codex_future_model("gpt-6.1-terra"));
        assert!(is_v3_hidden_codex_future_model("gpt-6-astra"));
        assert!(!is_v3_hidden_codex_future_model("gpt-5.5"));
        assert!(!is_v3_hidden_codex_future_model("gpt-4o"));
        assert!(!is_v3_hidden_codex_future_model("deepseek-v4-flash"));
        assert!(!is_v3_hidden_codex_future_model("gpt-5.6x"));
    }

    #[test]
    fn gpt_family_model_positive_and_negative() {
        assert!(is_v3_gpt_family_model("gpt-5.5"));
        assert!(is_v3_gpt_family_model("gpt-5.6-sol"));
        assert!(is_v3_gpt_family_model(" gpt-4o "));
        assert!(is_v3_gpt_family_model("gpt"));
        assert!(is_v3_gpt_family_model("GPT-5.5"));
        assert!(!is_v3_gpt_family_model("deepseek-v4-flash"));
        assert!(!is_v3_gpt_family_model("minimax-m3"));
    }

    #[test]
    fn provider_error_disposition_tracks_the_configured_status_table() {
        let mut policy = v3_internal_error_handling().clone();
        let classify = |table: &V3InternalErrorHandlingPolicy| {
            table.classify(
                "V3ProviderRespInbound01Raw",
                502,
                "provider_response_sse_stream",
            )
        };
        assert_eq!(classify(&policy), V3InternalErrorCategory::Recoverable);
        policy
            .recoverable_http_statuses
            .retain(|status| *status != 502);
        assert_eq!(classify(&policy), V3InternalErrorCategory::Transient);
        policy.unrecoverable_http_statuses.push(502);
        assert_eq!(classify(&policy), V3InternalErrorCategory::Unrecoverable);
    }

    #[test]
    fn http_403_uses_the_status_row_even_for_auth_failure_bodies() {
        let mut policy = v3_internal_error_handling().clone();
        let classify = |table: &V3InternalErrorHandlingPolicy| {
            table.classify("V3ProviderRespInbound01Raw", 403, "provider_auth_failure")
        };
        assert_eq!(classify(&policy), V3InternalErrorCategory::Recoverable);
        policy
            .recoverable_http_statuses
            .retain(|status| *status != 403);
        assert_eq!(classify(&policy), V3InternalErrorCategory::Transient);
    }

    #[test]
    fn provider_http_status_precedes_response_stage_transient_classification() {
        assert_eq!(
            classify_v3_internal_provider_error(
                "V3ProviderRespInbound01Raw",
                502,
                "provider_response_sse_stream"
            ),
            V3InternalErrorCategory::Recoverable
        );
        assert_eq!(
            classify_v3_internal_provider_error(
                "V3ProviderRespInbound01Raw",
                200,
                "provider_response_sse_stream"
            ),
            V3InternalErrorCategory::Transient
        );
        assert_eq!(
            classify_v3_internal_provider_error(
                "V3ProviderReqOutbound09TransportRequest",
                0,
                "provider_response_header_timeout"
            ),
            V3InternalErrorCategory::Transient
        );
        assert_eq!(
            classify_v3_internal_provider_error(
                "V3ProviderReqOutbound09TransportRequest",
                429,
                "rate_limit_error"
            ),
            V3InternalErrorCategory::Recoverable
        );
    }

    #[test]
    fn chat_process_refill_policy_parses_shipped_internal_toml() {
        let config: InternalConfig =
            toml::from_str(INTERNAL_CONFIG_TOML).expect("embedded internal.toml must parse");
        assert_eq!(config.chat_process.refill.max_consecutive_refills, 1);
        assert_eq!(
            v3_internal_chat_process_refill_policy().max_consecutive_refills,
            1
        );
    }

    #[test]
    fn chat_process_refill_rejects_negative_float_and_string_values() {
        for raw in [
            "[chat_process.refill]\nmax_consecutive_refills = -1\n",
            "[chat_process.refill]\nmax_consecutive_refills = 1.5\n",
            "[chat_process.refill]\nmax_consecutive_refills = \"1\"\n",
        ] {
            assert!(
                toml::from_str::<InternalConfig>(raw).is_err(),
                "invalid refill value must fail deserialization: {raw}"
            );
        }
    }

    static REFILL_OVERRIDE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct RefillOverrideGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl RefillOverrideGuard {
        fn acquire() -> Self {
            let lock = REFILL_OVERRIDE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            v3_test_only_set_chat_process_refill_max_override(None);
            Self { _lock: lock }
        }

        fn set(&self, value: Option<u32>) {
            v3_test_only_set_chat_process_refill_max_override(value);
        }
    }

    impl Drop for RefillOverrideGuard {
        fn drop(&mut self) {
            v3_test_only_set_chat_process_refill_max_override(None);
        }
    }

    #[test]
    fn effective_refill_max_defaults_to_compiled_policy() {
        let _guard = RefillOverrideGuard::acquire();
        assert_eq!(v3_effective_chat_process_refill_max(), 1);
        assert_eq!(
            v3_effective_chat_process_refill_max(),
            v3_internal_chat_process_refill_policy().max_consecutive_refills
        );
    }

    #[test]
    fn effective_refill_max_honors_test_override_zero_and_three() {
        let guard = RefillOverrideGuard::acquire();
        guard.set(Some(0));
        assert_eq!(v3_effective_chat_process_refill_max(), 0);
        guard.set(Some(3));
        assert_eq!(v3_effective_chat_process_refill_max(), 3);
    }

    #[test]
    fn effective_refill_max_clearing_override_restores_compiled_policy() {
        let guard = RefillOverrideGuard::acquire();
        guard.set(Some(3));
        assert_eq!(v3_effective_chat_process_refill_max(), 3);
        guard.set(None);
        assert_eq!(v3_effective_chat_process_refill_max(), 1);
    }
}
