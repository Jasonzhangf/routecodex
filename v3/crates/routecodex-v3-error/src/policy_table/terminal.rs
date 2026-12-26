//! Err06. Only rows in this allowlist may publish a real HTTP witness.
use crate::{
    error_table, V3Error01SourceRaised, V3ErrorSourceKind, V3ExternalErrorLink,
    V3ExternalHttpWitness, V3ProviderTerminalDisposition as Disposition,
};

pub(crate) struct Diagnostic<'a> {
    pub status: u16,
    pub code: &'a str,
    pub message: &'a str,
    pub detail: &'a str,
}

// Diagnostics never authorize publishing a provider response. Provider text
// can contain private upstream request and identity data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagnosticDetailField {
    Code,
    Message,
}

type DiagnosticRow = (
    Option<V3ErrorSourceKind>,
    bool,
    DiagnosticDetailField,
    Option<(u16, &'static str, &'static str)>,
);
const NETWORK: Option<(u16, &str, &str)> = Some((502, "network_error", "network error"));
// @table:decisions object=PoolDiagnostic module=error
const DIAGNOSTICS: &[DiagnosticRow] = &[
    (
        Some(V3ErrorSourceKind::ProviderFailure),
        true,
        DiagnosticDetailField::Code,
        NETWORK,
    ),
    (
        Some(V3ErrorSourceKind::ProviderFailure),
        false,
        DiagnosticDetailField::Code,
        None,
    ),
    (None, true, DiagnosticDetailField::Message, NETWORK),
    (None, false, DiagnosticDetailField::Message, None),
];

pub(crate) fn diagnostic(source: &V3Error01SourceRaised, pool: bool) -> Diagnostic<'_> {
    let row = routecodex_v3_fsm::ordered(DIAGNOSTICS, |r| {
        r.0.is_none_or(|kind| kind == source.source_kind) && r.1 == pool
    })
    .expect("missing diagnostic rule");
    let detail = match row.2 {
        DiagnosticDetailField::Code => &source.code,
        DiagnosticDetailField::Message => &source.message,
    };
    let (status, code, message) = row.3.unwrap_or_else(|| {
        (
            error_table::source_rule(&source.source_kind).diagnostic_status(source),
            &source.code,
            detail,
        )
    });
    Diagnostic {
        status,
        code,
        message,
        detail,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WitnessDispositionRule {
    ProjectApplicationEvent,
    ProjectExternalHttp,
    ExternalHttp,
}

struct ProjectionRule {
    source: Option<V3ErrorSourceKind>,
    exhausted: Option<bool>,
    current_status: Option<bool>,
    statuses: std::ops::RangeInclusive<u16>,
    complete: Option<bool>,
    kind: Option<crate::V3ExternalErrorKind>,
    disposition: WitnessDispositionRule,
}

// @table:decisions object=ExternalHttpProjection module=error
const PROJECT_HTTP: &[ProjectionRule] = &[
    ProjectionRule {
        source: Some(V3ErrorSourceKind::ProviderFailure),
        exhausted: Some(true),
        current_status: Some(true),
        statuses: 400..=u16::MAX,
        complete: Some(true),
        kind: Some(crate::V3ExternalErrorKind::Provider),
        disposition: WitnessDispositionRule::ProjectExternalHttp,
    },
    ProjectionRule {
        source: Some(V3ErrorSourceKind::ProviderFailure),
        exhausted: Some(true),
        current_status: Some(true),
        statuses: 200..=299,
        complete: Some(true),
        kind: Some(crate::V3ExternalErrorKind::ProviderApplicationEvent),
        disposition: WitnessDispositionRule::ProjectApplicationEvent,
    },
    ProjectionRule {
        source: None,
        exhausted: None,
        current_status: None,
        statuses: 0..=u16::MAX,
        complete: None,
        kind: None,
        disposition: WitnessDispositionRule::ExternalHttp,
    },
];

// Only Err06 translates a provider subcode to a client category. Attempt
// policy and external evidence continue to use the original provider code.
// @table:decisions object=ApplicationEventCategory module=error
const APPLICATION_EVENT_CATEGORIES: &[(&str, &str)] =
    &[("gateway_concurrency_limit", "rate_limit_error")];

pub(crate) fn disposition(
    source: &V3Error01SourceRaised,
    exhausted: bool,
    witness: Option<V3ExternalHttpWitness>,
) -> Disposition {
    project(PROJECT_HTTP, source, exhausted, witness)
}

fn project(
    rules: &[ProjectionRule],
    source: &V3Error01SourceRaised,
    exhausted: bool,
    witness: Option<V3ExternalHttpWitness>,
) -> Disposition {
    let Some(witness) = witness else {
        return Disposition::NoResponse;
    };
    let external = source.external_error.as_deref();
    let status = external.and_then(|link| link.status);
    let rule = routecodex_v3_fsm::ordered(rules, |row| {
        row.source.is_none_or(|kind| kind == source.source_kind)
            && row.exhausted.is_none_or(|value| value == exhausted)
            && row.statuses.contains(&witness.status())
            && row
                .current_status
                .is_none_or(|value| value == (status == Some(witness.status())))
            && row
                .complete
                .is_none_or(|value| value == witness.body_read_failure().is_none())
            && row
                .kind
                .as_ref()
                .is_none_or(|kind| external.is_some_and(|link| &link.kind == kind))
    })
    .expect("missing HTTP witness disposition");
    match rule.disposition {
        WitnessDispositionRule::ProjectApplicationEvent => {
            let link: &V3ExternalErrorLink = external.expect("application event row requires link");
            let mut witness = witness;
            let code = link.code.as_deref().unwrap_or(&source.code);
            let category =
                routecodex_v3_fsm::ordered(APPLICATION_EVENT_CATEGORIES, |row| row.0 == code)
                    .map_or(code, |row| row.1);
            let mut detail = serde_json::json!({"type": category, "message": link.message});
            if category != code {
                detail["code"] = serde_json::json!(code);
            }
            let response = V3ExternalHttpWitness::new(
                502,
                vec![("content-type".into(), b"application/json".to_vec())],
                serde_json::to_vec(&serde_json::json!({
                    "type": "error",
                    "error": detail
                }))
                .expect("typed provider stream error body"),
            );
            witness.client_projection = Some(Box::new(crate::V3ApplicationEventProjection {
                code: category.to_owned(),
                response,
            }));
            Disposition::ProjectExternalHttp(witness)
        }
        WitnessDispositionRule::ProjectExternalHttp => Disposition::ProjectExternalHttp(witness),
        WitnessDispositionRule::ExternalHttp => Disposition::ExternalHttp(witness),
    }
}

#[cfg(test)]
#[test]
fn removing_projection_row_keeps_the_same_final_witness_private() {
    use crate::{
        build_v3_error_01_source_raised_external, V3ErrorHandlingCenter, V3ExternalErrorKind,
    };
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_http_429",
        "limited",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(429),
            code: None,
            provider_id: Some("provider-a".into()),
            upstream_request_id: None,
            message: None,
        },
    );
    let witness = V3ExternalHttpWitness::new(429, vec![], b"limited".to_vec());
    let decide = |exhausted, value| {
        V3ErrorHandlingCenter::provider_terminal_disposition_for_source(&source, exhausted, value)
    };
    assert_eq!(
        decide(true, Some(witness.clone())),
        Disposition::ProjectExternalHttp(witness.clone())
    );
    assert_eq!(
        project(&PROJECT_HTTP[1..], &source, true, Some(witness.clone())),
        Disposition::ExternalHttp(witness.clone())
    );
    assert_eq!(
        decide(false, Some(witness.clone())),
        Disposition::ExternalHttp(witness.clone())
    );
    for private in [
        witness.with_body_read_failure("truncated"),
        V3ExternalHttpWitness::new(503, vec![], vec![]),
    ] {
        assert_eq!(
            decide(true, Some(private.clone())),
            Disposition::ExternalHttp(private)
        );
    }
    assert_eq!(decide(true, None), Disposition::NoResponse);
}
