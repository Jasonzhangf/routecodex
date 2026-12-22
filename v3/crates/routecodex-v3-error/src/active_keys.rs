use crate::{
    build_v3_error_02_classified_from_v3_error_01,
    build_v3_provider_failure_action_from_v3_error_02, V3Error01SourceRaised, V3ErrorSourceKind,
    V3ExternalErrorKind, V3InternalErrorLane, V3ProviderRecoveryKind,
};
use serde::Serialize;
use std::ops::RangeInclusive;

// A status in the first two ranges is sufficient evidence even if the body
// was truncated. Other errors require a complete, irrecoverable body.
// @table:decisions object=ActiveKeyRotationHttpRule module=error
const ROTATION_HTTP_RULES: &[(RangeInclusive<u16>, bool)] =
    &[(401..=403, false), (502..=504, false), (400..=599, true)];

// @table:decisions object=ActiveKeyResponseCodecNormalization module=error
const ACTIVE_KEY_RESPONSE_CODEC_NORMALIZATIONS: &[(V3ErrorSourceKind, &str, V3ErrorSourceKind)] = &[
    (
        V3ErrorSourceKind::ProviderFailure,
        "provider_response_json_invalid",
        V3ErrorSourceKind::RuntimeFailure,
    ),
    (
        V3ErrorSourceKind::ProviderFailure,
        "provider_response_body_error",
        V3ErrorSourceKind::RuntimeFailure,
    ),
    (
        V3ErrorSourceKind::ProviderFailure,
        "provider_response_event_codec_failure",
        V3ErrorSourceKind::RuntimeFailure,
    ),
    (
        V3ErrorSourceKind::ProviderFailure,
        "provider_malformed_sse",
        V3ErrorSourceKind::RuntimeFailure,
    ),
    (
        V3ErrorSourceKind::ProviderFailure,
        "provider_response_sse_event_invalid",
        V3ErrorSourceKind::RuntimeFailure,
    ),
    (
        V3ErrorSourceKind::ProviderFailure,
        "provider_response_empty",
        V3ErrorSourceKind::RuntimeFailure,
    ),
];

/// Classifies an already-dispatched attempt for Provider account rotation.
/// The network flag is reserved for a connection or upstream wait that
/// actually began. A request-local build or response processing error is
/// not evidence about account availability.
pub fn is_v3_account_rotation_failure(
    http: Option<&crate::V3ExternalHttpWitness>,
    application_code: Option<&str>,
    external_network_failure: bool,
) -> bool {
    if external_network_failure
        || application_code.is_some_and(crate::subscription::is_irrecoverable_provider_failure_code)
    {
        return true;
    }
    http.is_some_and(|http| {
        routecodex_v3_fsm::ordered(ROTATION_HTTP_RULES, |(range, _)| {
            range.contains(&http.status())
        })
        .is_some_and(|&(_, requires_body)| {
            !requires_body
                || (http.body_read_failure().is_none()
                    && serde_json::from_slice::<serde_json::Value>(http.body()).is_ok_and(|body| {
                        crate::v3_irrecoverable_provider_http_body_code(&body).is_some()
                    }))
        })
    })
}

/// In an opt-in active episode, a dispatched response codec failure is a local
/// processing cause. The actual HTTP response stays in Runtime's separate
/// attempt witness; an internal Error source cannot carry an external link.
pub fn normalize_v3_active_key_failure_source(
    source: V3Error01SourceRaised,
    dispatched: bool,
) -> V3Error01SourceRaised {
    let response_codec_normalization = routecodex_v3_fsm::select(
        ACTIVE_KEY_RESPONSE_CODEC_NORMALIZATIONS,
        |(from_kind, code, _)| *from_kind == source.source_kind && *code == source.code,
    );
    if dispatched
        && response_codec_normalization
            .is_some_and(|(_, _, to_kind)| *to_kind == V3ErrorSourceKind::RuntimeFailure)
        && source.external_error.as_ref().is_none_or(|external| {
            external.kind != V3ExternalErrorKind::Transport
                && external
                    .provider_http_status()
                    .is_none_or(|status| status < 400)
        })
    {
        crate::build_v3_error_01_source_raised_internal(
            V3ErrorSourceKind::RuntimeFailure,
            source.source_stage,
            &source.code,
            &source.message,
            crate::V3InternalErrorCode::V3ProviderResp14Raw,
        )
    } else {
        source
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyFailureClass {
    Neutral,
    RetryableDelivery,
    NonretryableDelivery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ActiveKeyRecoveryAction {
    Neutral,
    RetrySelectedActiveKey,
    Reselect,
}

enum DeliveryFact {
    Undispatched,
    OutsideDelivery,
    Transport,
    Processing,
    Irrecoverable,
    HttpStatus(RangeInclusive<u16>),
    Remaining,
}

// @table:decisions object=ActiveKeyDeliverySource module=error
const DELIVERY_SOURCES: &[(V3ErrorSourceKind, bool)] = &[
    (V3ErrorSourceKind::ProviderFailure, true),
    (V3ErrorSourceKind::RuntimeFailure, true),
    (
        V3ErrorSourceKind::ProviderCompatPayloadBoundaryViolation,
        true,
    ),
];

// @table:decisions object=ActiveKeyFailureDelivery module=error
const DELIVERY_RULES: &[(DeliveryFact, V3ActiveKeyFailureClass)] = {
    use DeliveryFact::*;
    use V3ActiveKeyFailureClass::*;
    &[
        (Undispatched, Neutral),
        (OutsideDelivery, Neutral),
        (Transport, RetryableDelivery),
        (Processing, NonretryableDelivery),
        (Irrecoverable, NonretryableDelivery),
        (HttpStatus(429..=429), RetryableDelivery),
        (HttpStatus(400..=499), NonretryableDelivery),
        (Remaining, RetryableDelivery),
    ]
};

/// Selection reliability is separate from Provider health. The caller supplies
/// actual dispatch evidence and invokes this only before business commit.
pub fn classify_v3_active_key_failure(
    source: &V3Error01SourceRaised,
    dispatched: bool,
) -> V3ActiveKeyFailureClass {
    use DeliveryFact::*;
    routecodex_v3_fsm::ordered(DELIVERY_RULES, |(fact, _)| match fact {
        Undispatched => !dispatched,
        OutsideDelivery => routecodex_v3_fsm::select(DELIVERY_SOURCES, |(kind, in_delivery)| {
            *kind == source.source_kind && *in_delivery
        })
        .is_none(),
        Transport => source
            .external_error
            .as_ref()
            .is_some_and(|link| link.kind == V3ExternalErrorKind::Transport),
        Processing => {
            source.source_kind != V3ErrorSourceKind::ProviderFailure
                || source
                    .internal_error
                    .as_ref()
                    .is_some_and(|error| error.lane == V3InternalErrorLane::Response)
        }
        Irrecoverable => {
            let classified = build_v3_error_02_classified_from_v3_error_01(source.clone());
            build_v3_provider_failure_action_from_v3_error_02(&classified).recovery
                == V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
        }
        HttpStatus(range) => source
            .external_error
            .as_ref()
            .and_then(|link| link.provider_http_status())
            .is_some_and(|status| range.contains(&status)),
        Remaining => true,
    })
    .expect("delivery rules include remaining dispatched attempts")
    .1
}

// @table:decisions object=ActiveKeyFailureRecovery module=error
const RECOVERY_RULES: &[(
    V3ActiveKeyFailureClass,
    Option<bool>,
    V3ActiveKeyRecoveryAction,
)] = {
    use V3ActiveKeyFailureClass::*;
    use V3ActiveKeyRecoveryAction as Action;
    &[
        (Neutral, None, Action::Neutral),
        (
            RetryableDelivery,
            Some(true),
            Action::RetrySelectedActiveKey,
        ),
        (RetryableDelivery, Some(false), Action::Reselect),
        (NonretryableDelivery, None, Action::Reselect),
    ]
};

/// The eligibility input combines request budget, current selection generation,
/// health, cancellation and route restrictions. This creates no recovery wait.
pub fn plan_v3_active_key_recovery(
    class: V3ActiveKeyFailureClass,
    retry_allowed: bool,
) -> V3ActiveKeyRecoveryAction {
    routecodex_v3_fsm::select(RECOVERY_RULES, |&(kind, allowed, _)| {
        class == kind && allowed.is_none_or(|required| required == retry_allowed)
    })
    .expect("each active-key failure class has a unique recovery action")
    .2
}
