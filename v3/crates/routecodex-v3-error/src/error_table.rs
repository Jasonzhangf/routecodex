// @chip:circuit-pure
//! Err02 source facts. Internal recovery requires the exact registered code,
//! lane and node. Provider HTTP statuses never select a retry action.
use super::{
    V3Error01SourceRaised, V3ErrorSourceKind as Kind, V3InternalErrorCode as Code,
    V3InternalErrorLane as Lane,
};
use pipeline_runtime::operators::{cmp, mux};
use routecodex_v3_fsm::ordered;
use Kind::{RuntimeFailure, TargetPoolExhausted};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flow {
    Candidate,
    Reject,
    Compat,
    Disconnect,
}

// @table:decisions object=ErrorTerminalState module=error
const TERMINAL_STATES: &[(Flow, &str)] = &[
    (Flow::Candidate, "non_terminal_if_candidates_remain"),
    (Flow::Reject, "already_terminal"),
    (Flow::Compat, "already_terminal"),
    (Flow::Disconnect, "already_terminal"),
];

pub(crate) fn terminal_state(flow: Flow) -> &'static str {
    routecodex_v3_fsm::decide_one(TERMINAL_STATES, |row| row.0 == flow, |row| row.1)
        .expect("invalid Err02 state")
}

#[derive(Clone)]
pub(crate) struct SourceRule {
    kind: Kind,
    attachments: AttachmentRules,
    pub class: &'static str,
    status: Option<u16>,
    pub is_pool_source: bool,
    pub health_if_scoped: bool,
    flow: Flow,
}

impl SourceRule {
    const fn new(
        kind: Kind,
        attachments: AttachmentRules,
        flow: Flow,
        (class, status, is_pool_source, health_if_scoped): (&'static str, Option<u16>, bool, bool),
    ) -> Self {
        Self {
            kind,
            attachments,
            class,
            status,
            is_pool_source,
            health_if_scoped,
            flow,
        }
    }

    pub(crate) fn diagnostic_status(&self, source: &V3Error01SourceRaised) -> u16 {
        self.status
            .unwrap_or_else(|| internal_client_status(source))
    }
}

// @table:decisions object=ErrorSource module=error
#[rustfmt::skip]
const SOURCES: &[SourceRule] = &[
    SourceRule::new(Kind::InvalidRequest, CLIENT, Flow::Reject, ("client_input", Some(400), false, false)),
    SourceRule::new(Kind::RequestConflict, CLIENT, Flow::Reject, ("client_input", Some(409), false, false)),
    SourceRule::new(Kind::UnsupportedMediaType, CLIENT, Flow::Reject, ("client_input", Some(415), false, false)),
    SourceRule::new(Kind::PayloadTooLarge, CLIENT, Flow::Reject, ("client_input", Some(413), false, false)),
    SourceRule::new(Kind::MethodNotAllowed, CLIENT, Flow::Reject, ("client_input", Some(405), false, false)),
    SourceRule::new(Kind::PathNotFound, CLIENT, Flow::Reject, ("client_input", Some(404), false, false)),
    SourceRule::new(Kind::PendingEndpoint, CLIENT, Flow::Reject, ("pending_endpoint", Some(501), false, false)),
    SourceRule::new(Kind::ProviderFailure, PROVIDER, Flow::Candidate, ("provider_failure", Some(502), true, true)),
    SourceRule::new(Kind::ProviderCompatPayloadBoundaryViolation, CLIENT, Flow::Compat, ("provider_compat_payload_boundary_violation", Some(400), false, false)),
    SourceRule::new(Kind::TargetPoolExhausted, CLIENT, Flow::Reject, ("target_pool_exhausted", Some(503), true, false)),
    SourceRule::new(Kind::RuntimeFailure, INTERNAL, Flow::Reject, ("runtime_failure", None, false, false)),
    SourceRule::new(Kind::ClientDisconnect, CLIENT, Flow::Disconnect, ("client_disconnect", Some(499), false, false)),
    SourceRule::new(Kind::SuccessControl, INTERNAL, Flow::Reject, ("success_control_violation", Some(500), false, false)),
];

pub(crate) fn source_rule(kind: &Kind) -> SourceRule {
    routecodex_v3_fsm::decide_one(SOURCES, |row| &row.kind == kind, Clone::clone)
        .expect("invalid Err02 source rule")
}

type StatusRule = (Option<Kind>, std::ops::RangeInclusive<u16>, bool);
const MAX_STATUS: u16 = u16::MAX;
// @table:decisions object=ProtectedDiagnosticStatus module=error
const SOURCE_STATUS: &[StatusRule] = &[
    (Some(RuntimeFailure), 0..=MAX_STATUS, false),
    (Some(TargetPoolExhausted), 0..=MAX_STATUS, false),
    (None, 400..=MAX_STATUS, true),
    (None, 0..=399, false),
];

pub(crate) fn source_status(kind: &Kind, status: Option<u16>) -> Option<u16> {
    let value = status?;
    let row = ordered(SOURCE_STATUS, |row| {
        row.0.is_none_or(|k| k == *kind) && row.1.contains(&value)
    })
    .expect("missing source status rule");
    row.2.then_some(value)
}

// Code overrides precede typed lanes. A stage name only applies without a lane.
type InternalStatus = (Option<Code>, Option<Lane>, Option<bool>, u16);
// @table:decisions object=InternalDiagnosticStatus module=error
const INTERNAL_STATUS: &[InternalStatus] = &[
    (
        Some(Code::V3DirectResp14UnharvestableToolMarkup),
        None,
        None,
        502,
    ),
    (
        Some(Code::V3HubRelayResp03UnharvestableToolMarkup),
        None,
        None,
        502,
    ),
    (None, Some(Lane::Response), None, 599),
    (None, Some(Lane::Request), None, 598),
    (None, Some(Lane::Other), None, 598),
    (None, None, Some(true), 599),
    (None, None, Some(false), 598),
];

pub(crate) fn internal_client_status(source: &V3Error01SourceRaised) -> u16 {
    let error = source.internal_error.as_deref();
    let lane = error.map(|error| error.lane);
    let response = source.source_stage.contains("Resp");
    ordered(INTERNAL_STATUS, |row| {
        row.0
            .is_none_or(|code| error.is_some_and(|e| e.internal_code == code.registry_entry().code))
            && row.1.is_none_or(|expected| lane == Some(expected))
            && row.2.is_none_or(|expected| expected == response)
    })
    .expect("missing internal diagnostic status")
    .3
}

// @table:decisions object=RecoverableResponseProcessing module=error
#[rustfmt::skip]
const RECOVERABLE: &[(Kind, Code, Flow)] = &[
    (Kind::RuntimeFailure, Code::V3Provider12ResponsesWirePayload, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3Transport13ResponsesHttpRequest, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3ProviderResp14Raw, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3DirectResp14UnharvestableToolMarkup, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3DirectResp15ClientPayloadReady, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3HubRelayResp03UnharvestableToolMarkup, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3HubRelayResp03Processing, Flow::Candidate),
    (Kind::RuntimeFailure, Code::V3RelayClientFrameProcessing, Flow::Candidate),
];

pub(crate) fn recovery(source: &V3Error01SourceRaised) -> Option<Flow> {
    use routecodex_v3_fsm::DecisionError;
    let error = source.internal_error.as_deref()?;
    let identity = (
        &source.source_kind,
        error.internal_code,
        error.lane,
        error.node_id,
    );
    routecodex_v3_fsm::decide_one(
        RECOVERABLE,
        |(kind, code, _)| {
            let registered = code.registry_entry();
            identity == (kind, registered.code, registered.lane, registered.node_id)
        },
        |row| row.2,
    )
    .map(Some)
    .or_else(|err| {
        mux::select_result(
            cmp::eq(err, DecisionError::NoMatch),
            None,
            "ambiguous Err02 recovery identity",
        )
    })
    .expect("ambiguous Err02 recovery identity")
}

pub(crate) fn classify(
    source: &V3Error01SourceRaised,
) -> Result<(&'static str, Flow), &'static str> {
    let rule = validate_attachments(
        &source.source_kind,
        source.internal_error.is_some(),
        source.external_error.is_some(),
    )?;
    Ok((rule.class, recovery(source).unwrap_or(rule.flow)))
}

const CLIENT_INTERNAL: &str =
    "client/route terminal errors cannot carry a RouteCodex internal error code";
const PROVIDER_INTERNAL: &str = "ProviderFailure cannot carry a RouteCodex internal error code";
const RUNTIME_EXTERNAL: &str =
    "RouteCodex internal failures must use an internal error code, not an external link";

// Key is (internal envelope present, external link present).
type AttachmentRules = &'static [((bool, bool), Result<(), &'static str>)];

// @table:decisions object=ErrorSourceAttachment module=error
const CLIENT: AttachmentRules = &[
    ((false, false), Ok(())),
    ((false, true), Ok(())),
    ((true, false), Err(CLIENT_INTERNAL)),
    ((true, true), Err(CLIENT_INTERNAL)),
];
// @table:decisions object=ProviderSourceAttachment module=error
const PROVIDER: AttachmentRules = &[
    ((false, false), Ok(())),
    ((false, true), Ok(())),
    ((true, false), Err(PROVIDER_INTERNAL)),
    ((true, true), Err(PROVIDER_INTERNAL)),
];
// @table:decisions object=InternalSourceAttachment module=error
const INTERNAL: AttachmentRules = &[
    ((false, false), Ok(())),
    ((false, true), Err(RUNTIME_EXTERNAL)),
    ((true, false), Ok(())),
    ((true, true), Err(RUNTIME_EXTERNAL)),
];

pub(crate) fn validate_attachments(
    kind: &Kind,
    internal: bool,
    external: bool,
) -> Result<SourceRule, &'static str> {
    let rule = source_rule(kind);
    routecodex_v3_fsm::decide_one(
        rule.attachments,
        |row| row.0 == (internal, external),
        |row| row.1,
    )
    .expect("invalid Err01 attachment rule")?;
    Ok(rule)
}
