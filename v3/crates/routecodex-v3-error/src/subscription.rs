use routecodex_v3_fsm::{find_rule, matching_map, ordered};
use serde::{Deserialize, Serialize};

use crate::{V3Error02Classified, V3ErrorSourceKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderRecoveryKind {
    IrrecoverableGlobalCooldown,
    RecoverableCounted,
    HealthNeutralTransient,
    NotProviderHealth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum V3ProviderHealthScope {
    #[default]
    None,
    SessionProviderKey,
    GlobalProviderKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderFailureAction {
    pub class_code: String,
    /// Typed evidence for this failure. The shared provider health counter is
    /// keyed by the complete provider identity, not by this fingerprint.
    /// Different recoverable statuses can therefore share one streak while
    /// the original status and semantic cause remain available to diagnostics.
    pub failure_fingerprint: Option<V3ProviderErrorFingerprint>,
    pub recovery: V3ProviderRecoveryKind,
    pub scope: V3ProviderHealthScope,
    pub score_delta_milli: i32,
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
    /// Retained as a typed compatibility field; all provider classes now use
    /// the shared aggressive cooldown/probe ladder.
    pub long_probe_backoff: bool,
    /// Advisory recovery probe. A scheduled or in-flight probe is not an
    /// availability decision and a probe failure never advances the ladder.
    pub advisory_probe: bool,
}

#[derive(Clone, Copy)]
struct FailureSettings {
    recovery: V3ProviderRecoveryKind,
    scope: V3ProviderHealthScope,
    score: i32,
    policy: V3ProviderGlobalFailurePolicy,
    long_backoff: bool,
}

const RECOVERABLE: FailureSettings = FailureSettings {
    recovery: V3ProviderRecoveryKind::RecoverableCounted,
    scope: V3ProviderHealthScope::GlobalProviderKey,
    score: -5,
    policy: V3ProviderGlobalFailurePolicy {
        failure_threshold: crate::V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD,
        cooldown_ms: crate::V3_PROVIDER_HEALTH_COOLDOWN_MS,
        probe_interval_ms: 5_000,
    },
    long_backoff: false,
};

const RECOVERABLE_LONG_BACKOFF: FailureSettings = FailureSettings {
    long_backoff: true,
    ..RECOVERABLE
};

const ACCOUNT: FailureSettings = FailureSettings {
    recovery: V3ProviderRecoveryKind::IrrecoverableGlobalCooldown,
    score: -20,
    policy: V3ProviderGlobalFailurePolicy {
        failure_threshold: 1,
        ..RECOVERABLE.policy
    },
    long_backoff: true,
    ..RECOVERABLE
};

const NEUTRAL: FailureSettings = FailureSettings {
    recovery: V3ProviderRecoveryKind::NotProviderHealth,
    scope: V3ProviderHealthScope::None,
    score: 0,
    policy: V3ProviderGlobalFailurePolicy {
        failure_threshold: 0,
        cooldown_ms: 0,
        probe_interval_ms: 0,
    },
    long_backoff: false,
};

struct StatusRule {
    range: std::ops::RangeInclusive<u16>,
    class: &'static str,
    settings: FailureSettings,
    application_event_alias: Option<u16>,
    http_before_body: bool,
}

impl StatusRule {
    const fn new(
        range: std::ops::RangeInclusive<u16>,
        class: &'static str,
        settings: FailureSettings,
        application_event_alias: Option<u16>,
    ) -> Self {
        Self {
            range,
            class,
            settings,
            application_event_alias,
            http_before_body: false,
        }
    }

    const fn before_body(mut self) -> Self {
        self.http_before_body = true;
        self
    }

    fn event_alias(&self, link: &crate::V3ExternalErrorLink) -> Option<u16> {
        self.application_event_alias
            .filter(|_| link.kind == crate::V3ExternalErrorKind::ProviderApplicationEvent)
    }
}

// @table:decisions object=ProviderGlobalFailureStatus module=error
#[rustfmt::skip]
const STATUSES: &[StatusRule] = &[
    StatusRule::new(401..=401, "account_auth", ACCOUNT, None),
    StatusRule::new(402..=402, "account_billing", ACCOUNT, None),
    StatusRule::new(403..=403, "forbidden", RECOVERABLE_LONG_BACKOFF, Some(401)).before_body(),
    StatusRule::new(429..=429, "recoverable_upstream", RECOVERABLE, None),
    StatusRule::new(500..=502, "recoverable_upstream", RECOVERABLE, None),
    StatusRule::new(503..=503, "recoverable_upstream", RECOVERABLE_LONG_BACKOFF, None),
    StatusRule::new(504..=599, "recoverable_upstream", RECOVERABLE, None),
];

fn status_rule(rows: &[StatusRule], status: u16) -> Result<Option<&StatusRule>, &'static str> {
    find_rule(rows, |row| row.range.contains(&status))
}

impl V3ProviderFailureAction {
    fn from_settings(
        class_code: &str,
        failure_fingerprint: Option<V3ProviderErrorFingerprint>,
        settings: FailureSettings,
    ) -> Self {
        Self {
            class_code: class_code.to_string(),
            failure_fingerprint,
            recovery: settings.recovery,
            scope: settings.scope,
            score_delta_milli: settings.score,
            failure_threshold: settings.policy.failure_threshold,
            cooldown_ms: settings.policy.cooldown_ms,
            long_probe_backoff: settings.long_backoff,
            advisory_probe: false,
        }
    }

    pub fn recoverable(class_code: &str) -> Self {
        Self::from_settings(class_code, class_code_fingerprint(class_code), RECOVERABLE)
    }

    pub fn recoverable_session(class_code: &str) -> Self {
        let mut action = Self::recoverable(class_code);
        action.scope = V3ProviderHealthScope::SessionProviderKey;
        action
    }
}

pub fn build_v3_provider_failure_action_from_v3_error_02(
    classified: &V3Error02Classified,
) -> V3ProviderFailureAction {
    provider_failure_action(classified, STATUSES)
        .expect("invalid static provider failure declaration")
}

fn provider_failure_action(
    classified: &V3Error02Classified,
    statuses: &[StatusRule],
) -> Result<V3ProviderFailureAction, &'static str> {
    let external = classified.source.external_error.as_ref();
    let status = external.and_then(|error| error.status);
    let provider = classified.source.source_kind == V3ErrorSourceKind::ProviderFailure;
    let code = &classified.source.code;
    let registered = status
        .map(|value| status_rule(statuses, value))
        .transpose()?
        .flatten();
    let alias = registered
        .zip(external)
        .and_then(|(row, link)| row.event_alias(link));
    let registered = match alias {
        Some(status) => {
            Some(status_rule(statuses, status)?.ok_or("missing application event alias")?)
        }
        None => registered,
    };
    let http_rule = registered.filter(|row| {
        row.http_before_body
            && external
                .and_then(|error| error.provider_http_status())
                .is_some()
    });
    // @table:decisions object=ProviderFailurePrecedence module=error
    #[rustfmt::skip]
    let precedence = [
        (!provider, classified.class, Some(NEUTRAL)),
        (http_rule.is_some(), code.as_str(), http_rule.map(|row| row.settings)),
        (is_irrecoverable_provider_failure_code(code), code.as_str(), Some(ACCOUNT)),
        (registered.is_some(), code.as_str(), registered.map(|row| row.settings)),
        (status.is_some() && registered.is_none(), code.as_str(), Some(RECOVERABLE)),
        (status.is_none(), code.as_str(), Some(RECOVERABLE)),
    ];
    let (_, class, settings) = ordered(&precedence, |row| row.0).ok_or("missing failure policy")?;
    let settings = settings.ok_or("missing registered failure settings")?;
    let fingerprint = provider
        .then(|| build_v3_provider_failure_identity_from_classified(classified))
        .flatten();
    Ok(V3ProviderFailureAction::from_settings(
        class,
        fingerprint,
        settings,
    ))
}

pub(crate) fn is_irrecoverable_provider_failure_code(code: &str) -> bool {
    let normalized = code.trim().to_ascii_lowercase();
    // @table:decisions object=IrrecoverableProviderCode module=error
    const MARKERS: &[(&str, bool)] = &[
        ("account_disabled", true),
        ("account_suspended", true),
        ("billing_disabled", true),
        ("insufficient_quota", true),
        ("invalid_api_key", true),
        ("permission_error", true),
        ("quota_exceeded", true),
        ("unauthorized", true),
    ];
    ordered(MARKERS, |(marker, _)| normalized.contains(*marker)).is_some_and(|row| row.1)
}

pub fn v3_irrecoverable_provider_http_body_code(body: &serde_json::Value) -> Option<&str> {
    type CodePath = (&'static str, fn(&str) -> bool);
    // @table:decisions object=ProviderBodyCodePriority module=error
    const PATHS: &[CodePath] = &[
        ("/error/code", is_irrecoverable_provider_failure_code),
        ("/error/type", is_irrecoverable_provider_failure_code),
    ];
    matching_map(PATHS, |(path, accepts)| {
        body.pointer(path)?.as_str().filter(|value| accepts(value))
    })
    .next()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3ProviderErrorFingerprint {
    pub reason_code: String,
    pub provider_code: String,
    pub http_status: u16,
    pub semantic_signature: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ProviderGlobalFailurePolicy {
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
    pub probe_interval_ms: u64,
}

impl V3ProviderErrorFingerprint {
    pub fn new(
        reason_code: impl Into<String>,
        provider_code: impl Into<String>,
        http_status: u16,
        semantic_signature: impl Into<String>,
    ) -> Result<Self, String> {
        let fingerprint = Self {
            reason_code: reason_code.into(),
            provider_code: provider_code.into(),
            http_status,
            semantic_signature: semantic_signature.into(),
        };
        if fingerprint.reason_code.trim().is_empty()
            || fingerprint.provider_code.trim().is_empty()
            || fingerprint.semantic_signature.trim().is_empty()
        {
            return Err("provider error fingerprint fields must be non-empty".to_string());
        }
        Ok(fingerprint)
    }
}

pub fn build_v3_provider_global_error_fingerprint(
    status: u16,
) -> Result<Option<V3ProviderErrorFingerprint>, String> {
    status_rule(STATUSES, status)?
        .map(|row| V3ProviderErrorFingerprint::new(row.class, row.class, status, row.class))
        .transpose()
}

/// Provider health policy per upstream status.
///
/// The Store owns the counter and recovery state for the exact identity.
pub fn build_v3_provider_global_failure_policy(
    status: u16,
) -> Option<V3ProviderGlobalFailurePolicy> {
    status_rule(STATUSES, status)
        .expect("invalid static provider status declaration")
        .map(|row| row.settings.policy)
}

pub fn build_v3_provider_global_error_fingerprint_from_classified(
    classified: &V3Error02Classified,
) -> Result<Option<V3ProviderErrorFingerprint>, String> {
    let Some(external) = classified.source.external_error.as_ref() else {
        return Ok(None);
    };
    let Some(status) = external.status else {
        return Ok(None);
    };
    let alias = status_rule(STATUSES, status)?.and_then(|row| row.event_alias(external));
    let signature = classified.provider_global_semantic_signature.as_deref();
    // @table:decisions object=ProviderFingerprintPriority module=error
    let priority = [
        (alias.is_some(), (alias.unwrap_or(status), None)),
        (signature.is_some(), (status, signature)),
        (true, (status, None)),
    ];
    let (effective_status, semantic) = ordered(&priority, |row| row.0)
        .expect("total provider fingerprint priority")
        .1;
    semantic.map_or_else(
        || build_v3_provider_global_error_fingerprint(effective_status),
        |signature| {
            V3ProviderErrorFingerprint::new(
                "provider_semantic",
                classified.source.code.as_str(),
                effective_status,
                signature,
            )
            .map(Some)
        },
    )
}

/// A provider failure without an upstream status (a local decode failure, a
/// mid-stream break, a request-local compatibility error) carries no typed
/// fingerprint. Its failure class code is still a stable identity, so it is
/// promoted into the fingerprint instead of degrading to `None`: an empty
/// identity would make two unrelated classes count as one streak.
fn class_code_fingerprint(class_code: &str) -> Option<V3ProviderErrorFingerprint> {
    let class = class_code.trim();
    if class.is_empty() {
        return None;
    }
    V3ProviderErrorFingerprint::new("provider_class", class.to_string(), 0, class.to_string()).ok()
}

/// Typed identity of a provider failure for the health streak. The upstream
/// status/semantics win when present; otherwise the failure class code
/// identifies it.
fn build_v3_provider_failure_identity_from_classified(
    classified: &V3Error02Classified,
) -> Option<V3ProviderErrorFingerprint> {
    build_v3_provider_global_error_fingerprint_from_classified(classified)
        .ok()
        .flatten()
        .or_else(|| class_code_fingerprint(&classified.source.code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        build_v3_error_01_source_raised_external, V3ErrorSourceKind, V3ExternalErrorKind,
        V3ExternalErrorLink,
    };

    fn classified(stage: &'static str, code: &str, status: u16) -> V3Error02Classified {
        crate::build_v3_error_02_classified_from_v3_error_01(
            build_v3_error_01_source_raised_external(
                V3ErrorSourceKind::ProviderFailure,
                stage,
                code,
                "provider failure",
                V3ExternalErrorLink {
                    kind: V3ExternalErrorKind::Provider,
                    status: Some(status),
                    code: Some(code.to_string()),
                    provider_id: Some("provider-a".to_string()),
                    upstream_request_id: None,
                    message: Some("provider failure".to_string()),
                },
            ),
        )
    }

    #[test]
    fn overlapping_status_fails_before_any_recovery_action_is_published() {
        let rows = [
            StatusRule::new(500..=503, "upstream", RECOVERABLE, None),
            StatusRule::new(503..=503, "overlap", ACCOUNT, None),
        ];
        let input = classified("V3ProviderResp14Raw", "ordinary", 503);
        let mut published = Vec::new();
        let result = provider_failure_action(&input, &rows).map(|action| published.push(action));
        assert_eq!(result, Err("TABLE_RULE_AMBIGUOUS"));
        assert!(published.is_empty());
    }

    #[test]
    fn unmatched_and_absent_status_have_explicit_provider_actions_only() {
        let mut input = classified("V3ProviderResp14Raw", "ordinary", 400);
        for status in [Some(400), None] {
            let external = input.source.external_error.as_mut().unwrap();
            external.status = status;
            if status.is_none() {
                external.kind = V3ExternalErrorKind::Transport;
            }
            let action = build_v3_provider_failure_action_from_v3_error_02(&input);
            assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
            assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
            assert_eq!(action.failure_threshold, 10);
        }
        input.source.source_kind = V3ErrorSourceKind::RuntimeFailure;
        input.source.code = "invalid_api_key".into();
        let action = build_v3_provider_failure_action_from_v3_error_02(&input);
        assert_eq!(action.recovery, V3ProviderRecoveryKind::NotProviderHealth);
        assert_eq!(action.scope, V3ProviderHealthScope::None);
        assert!(action.failure_fingerprint.is_none());
    }

    #[test]
    fn changing_403_status_row_changes_the_http_decision_before_the_body() {
        let input = classified("V3ProviderRespInbound01Raw", "insufficient_quota", 403);
        let rows = [StatusRule::new(403..=403, "mutated", NEUTRAL, None).before_body()];
        let action = provider_failure_action(&input, &rows).unwrap();
        assert_eq!(action.recovery, V3ProviderRecoveryKind::NotProviderHealth);
        assert_eq!(action.failure_threshold, 0);
    }

    #[test]
    fn real_403_overrides_confirmed_account_code_but_websocket_event_does_not() {
        for code in [
            "unauthorized",
            "permission_error",
            "account_disabled",
            "insufficient_quota",
        ] {
            let mut input = classified("V3ProviderRespInbound01Raw", code, 403);
            let http = build_v3_provider_failure_action_from_v3_error_02(&input);
            assert_eq!(http.recovery, V3ProviderRecoveryKind::RecoverableCounted);
            assert_eq!(http.failure_threshold, 10);
            assert_eq!(http.failure_fingerprint.unwrap().http_status, 403);
            input.source.external_error.as_mut().unwrap().kind =
                V3ExternalErrorKind::ProviderApplicationEvent;
            let event = build_v3_provider_failure_action_from_v3_error_02(&input);
            assert_eq!(
                event.recovery,
                V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
            );
            assert_eq!(event.failure_threshold, 1);
            assert_eq!(event.failure_fingerprint.unwrap().http_status, 401);
        }
    }

    #[test]
    fn application_event_alias_precedes_semantic_and_plain_status() {
        let mut input = classified("V3ProviderRespInbound01Raw", "upstream", 403);
        input.provider_global_semantic_signature = Some("account".to_string());
        let fingerprint = |input: &V3Error02Classified| {
            build_v3_provider_global_error_fingerprint_from_classified(input)
                .unwrap()
                .unwrap()
        };
        assert_eq!(fingerprint(&input).reason_code, "provider_semantic");
        input.source.external_error.as_mut().unwrap().kind =
            V3ExternalErrorKind::ProviderApplicationEvent;
        let aliased = fingerprint(&input);
        assert_eq!(aliased.http_status, 401);
        assert_eq!(aliased.reason_code, "account_auth");
    }

    #[test]
    fn fingerprint_and_policy_use_the_same_registered_status_domain() {
        for status in 100..=600 {
            let fingerprint = build_v3_provider_global_error_fingerprint(status).unwrap();
            let policy = build_v3_provider_global_failure_policy(status);
            assert_eq!(fingerprint.is_some(), policy.is_some(), "{status}");
            if let Some(policy) = policy {
                assert_eq!(fingerprint.unwrap().http_status, status);
                let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
                    "V3ProviderRespInbound01Raw",
                    "upstream",
                    status,
                ));
                assert_eq!(action.failure_threshold, policy.failure_threshold);
                assert_eq!(action.cooldown_ms, policy.cooldown_ms);
                assert_eq!(policy.probe_interval_ms, 5_000);
            }
        }
    }

    #[test]
    fn classified_provider_error_has_one_typed_health_action() {
        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "provider_connect_failed",
            503,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
        assert_eq!(action.failure_threshold, 10);
        assert_eq!(action.cooldown_ms, 60 * 60_000);
        assert!(action.long_probe_backoff);

        let ordinary = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "provider_connect_failed",
            500,
        ));
        assert_eq!(ordinary.failure_threshold, 10);
        assert_eq!(ordinary.cooldown_ms, 60 * 60_000);
        assert!(!ordinary.long_probe_backoff);

        let payment_required = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "payment_required",
            402,
        ));
        assert_eq!(
            payment_required.recovery,
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
        );
        assert_eq!(payment_required.failure_threshold, 1);
        assert_eq!(payment_required.cooldown_ms, 60 * 60_000);
        assert!(payment_required.long_probe_backoff);
        let fingerprint = build_v3_provider_global_error_fingerprint(402)
            .expect("402 fingerprint classification must not fail")
            .expect("402 must reach global health");
        assert_eq!(fingerprint.http_status, 402);

        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "invalid_api_key",
            401,
        ));
        assert_eq!(
            action.recovery,
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
        );
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
        assert_eq!(action.failure_threshold, 1);

        for code in ["insufficient_quota", "rate_limit_error"] {
            let rate_limited = build_v3_provider_failure_action_from_v3_error_02(&classified(
                "V3ProviderReqOutbound09TransportRequest",
                code,
                429,
            ));
            if code == "insufficient_quota" {
                assert_eq!(
                    rate_limited.recovery,
                    V3ProviderRecoveryKind::IrrecoverableGlobalCooldown,
                    "{code}: typed unrecoverable classification wins"
                );
                assert_eq!(rate_limited.failure_threshold, 1);
            } else {
                assert_eq!(
                    rate_limited.recovery,
                    V3ProviderRecoveryKind::RecoverableCounted,
                    "{code}: real 429 is counted"
                );
                assert_eq!(rate_limited.scope, V3ProviderHealthScope::GlobalProviderKey);
                assert_eq!(rate_limited.failure_threshold, 10);
            }
            assert_eq!(rate_limited.cooldown_ms, 60 * 60_000);
        }
        assert_eq!(
            build_v3_provider_global_failure_policy(429)
                .expect("429 shares the recoverable policy")
                .failure_threshold,
            10
        );

        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "account_disabled",
            401,
        ));
        assert_eq!(
            action.recovery,
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
        );
        assert_eq!(action.failure_threshold, 1);

        for code in ["provider_http_403", "permission_error", "account_disabled"] {
            let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
                "V3ProviderReqOutbound09TransportRequest",
                code,
                403,
            ));
            assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
            assert_eq!(action.failure_threshold, 10);
            assert_eq!(action.failure_fingerprint.unwrap().http_status, 403);
        }

        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderRespInbound01Raw",
            "provider_response_sse_stream",
            200,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
        assert_eq!(action.failure_threshold, 10);
        assert_eq!(action.score_delta_milli, -5);

        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderRespInbound01Raw",
            "provider_response_sse_stream",
            502,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
        assert_eq!(action.failure_threshold, 10);
        assert_eq!(action.score_delta_milli, -5);

        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "rate_limit_error",
            429,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
        assert_eq!(action.failure_threshold, 10);
        assert_eq!(action.cooldown_ms, 60 * 60_000);

        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "provider_connect_failed",
            502,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.failure_threshold, 10);
    }

    #[test]
    fn every_provider_failure_class_counts_global_health() {
        // 400（客户端请求错误）也计入全局健康：同一 key 连续失败必须冷却，
        // 由后台探活恢复，而不是永远保持可选（P0 风暴根因之一）。
        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderReqOutbound09TransportRequest",
            "provider_http_400",
            400,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);

        // 瞬态重试来源不再豁免健康计数：连续瞬态失败同样进入冷却+探活。
        let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
            "V3ProviderResp14Raw",
            "provider.sse_decode",
            200,
        ));
        assert_eq!(action.recovery, V3ProviderRecoveryKind::RecoverableCounted);
        assert_eq!(action.scope, V3ProviderHealthScope::GlobalProviderKey);
    }

    #[test]
    fn recoverable_failure_identity_keeps_distinct_status_and_class() {
        // 5xx 保留真实上游状态作为证据；共享健康计数不按该指纹分区。
        let server_error = build_v3_provider_global_error_fingerprint(500)
            .expect("500 fingerprint classification must not fail")
            .expect("500 must reach global health");
        let gateway_error = build_v3_provider_global_error_fingerprint(502)
            .expect("502 fingerprint classification must not fail")
            .expect("502 must reach global health");
        assert_ne!(server_error, gateway_error);
        assert_eq!(server_error.http_status, 500);
        assert_eq!(gateway_error.http_status, 502);

        // 没有上游状态的 provider 失败落到失败类别：不同类别仍是不同身份，
        // 空身份不能把两类失败合并成一条 streak。
        let action_a = build_v3_provider_failure_action_from_v3_error_02(
            &crate::build_v3_error_02_classified_from_v3_error_01(
                crate::build_v3_error_01_source_raised(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider.sse_decode",
                    "provider local decode failure",
                ),
            ),
        );
        let action_b = build_v3_provider_failure_action_from_v3_error_02(
            &crate::build_v3_error_02_classified_from_v3_error_01(
                crate::build_v3_error_01_source_raised(
                    V3ErrorSourceKind::ProviderFailure,
                    "ProviderReqCompat06ProviderCompat",
                    "provider_request_compat_error",
                    "provider request compat failure",
                ),
            ),
        );
        let (fingerprint_a, fingerprint_b) = (
            action_a
                .failure_fingerprint
                .expect("no-status class identity"),
            action_b
                .failure_fingerprint
                .expect("no-status class identity"),
        );
        assert_eq!(fingerprint_a.http_status, 0);
        assert_ne!(fingerprint_a, fingerprint_b);
    }

    #[test]
    fn registered_irrecoverable_code_keeps_account_threshold_over_http_status() {
        for (code, status) in [
            ("insufficient_quota", 503),
            ("invalid_api_key", 503),
            ("quota_exceeded", 503),
            ("account_disabled", 503),
        ] {
            let action = build_v3_provider_failure_action_from_v3_error_02(&classified(
                "V3ProviderReqOutbound09TransportRequest",
                code,
                status,
            ));
            assert_eq!(
                action.recovery,
                V3ProviderRecoveryKind::IrrecoverableGlobalCooldown,
                "code={code} status={status}"
            );
            assert_eq!(action.failure_threshold, 1, "code={code} status={status}");
        }
    }
}
