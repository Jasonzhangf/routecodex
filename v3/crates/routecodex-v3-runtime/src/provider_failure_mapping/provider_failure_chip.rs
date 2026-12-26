// @chip:circuit-pure
//! Pure provider-failure mapping circuit (`v3.runtime.provider_failure_mapping`)
//! composing shared `L0` chip `routecodex.v3.l0.match_ordered_rule` (zero handwritten if/match).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::cmp;
use routecodex_v3_config::table_fsm;
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_match_ordered_rule, V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use routecodex_v3_error::{
    V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink, V3InternalErrorCode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderFailureClass {
    InvalidRequestPayload,
    ModelBindingMismatch,
    LocalRuntimeConfigOrAuth,
    RequestNotSent,
    InternalTransportRequest,
    InternalTransportResponse,
    ConcurrencyBusy,
    ClientDisconnect,
    ExternalHttpStatus,
    ExternalTransport,
    ExternalEmptyBeforeFirstFrame,
    ExternalResponseBodyUnreadable,
    ExternalWebSocketProtocol,
    ExternalWebSocketApplicationEvent,
    ExternalUnexpectedContentType,
    ExternalResponseBody,
    ExternalMalformedSse,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StageKind {
    Caller,
    TransportRequest,
    ProviderRespRaw,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeKind {
    InvalidReq,
    ModelMismatch,
    LocalRuntime,
    NotSent,
    InternalTransport,
    Concurrency,
    ClientDisconnect,
    TransportError,
    Empty,
    RecoverableHttp,
    WsProtocol,
    ContentType,
    ResponseBody,
    MalformedSse,
    ResponsesError,
    WsEvent,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum AttachKind {
    Plain,
    Internal,
    Http,
    Transport,
    WsProtocol,
    WsEvent,
    ContentType,
    ResponseBody,
    MalformedSse,
}

// @table:decisions object=StageInternalErrorCode module=runtime
const STAGE_INTERNAL_ERROR_CODE_TABLE: &[(&str, V3InternalErrorCode)] = &[
    (
        "V3Provider12ResponsesWirePayload",
        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
    ),
    (
        "V3Transport13ResponsesHttpRequest",
        V3InternalErrorCode::V3Transport13ResponsesHttpRequest,
    ),
    (
        "V3ProviderResp14Raw",
        V3InternalErrorCode::V3ProviderResp14Raw,
    ),
];

fn internal_error_code_for_stage(stage: &str) -> V3InternalErrorCode {
    table_fsm::select(STAGE_INTERNAL_ERROR_CODE_TABLE, |(s, _)| cmp::eq(*s, stage))
        .map_or(V3InternalErrorCode::V3StaticHookRegistry, |(_, code)| *code)
}

#[derive(Clone)]
pub(super) struct ProviderFailureFacts {
    pub(super) caller_stage: &'static str,
    pub(super) class: ProviderFailureClass,
    pub(super) display_message: String,
    pub(super) provider_id: Option<String>,
    pub(super) http_status: Option<u16>,
    pub(super) event_code: Option<String>,
    pub(super) irrecoverable_http_code: Option<String>,
    pub(super) upstream_request_id: Option<String>,
    pub(super) external_detail_message: String,
}

impl ProviderFailureFacts {
    pub(super) fn local(
        caller_stage: &'static str,
        class: ProviderFailureClass,
        msg: String,
        provider_id: Option<String>,
    ) -> Self {
        Self {
            caller_stage,
            class,
            display_message: msg,
            provider_id,
            http_status: None,
            event_code: None,
            irrecoverable_http_code: None,
            upstream_request_id: None,
            external_detail_message: String::new(),
        }
    }
    pub(super) fn external(
        caller_stage: &'static str,
        class: ProviderFailureClass,
        msg: String,
        provider_id: String,
        detail: String,
    ) -> Self {
        Self {
            caller_stage,
            class,
            display_message: msg,
            provider_id: Some(provider_id),
            http_status: None,
            event_code: None,
            irrecoverable_http_code: None,
            upstream_request_id: None,
            external_detail_message: detail,
        }
    }
}

pub(crate) enum ProviderFailurePlannedAttachment {
    Plain,
    Internal(V3InternalErrorCode),
    External(V3ExternalErrorLink),
}

pub(crate) struct ProviderFailureMappedPlan {
    pub(crate) source_kind: V3ErrorSourceKind,
    pub(crate) effective_stage: &'static str,
    pub(crate) direct_code: String,
    pub(crate) external_code: String,
    pub(crate) display_message: String,
    pub(crate) attachment: ProviderFailurePlannedAttachment,
}

fn code_http(facts: &ProviderFailureFacts) -> String {
    facts
        .irrecoverable_http_code
        .clone()
        .unwrap_or_else(|| format!("provider_http_{}", facts.http_status.unwrap_or(502)))
}
fn code_ws(facts: &ProviderFailureFacts) -> String {
    facts
        .event_code
        .clone()
        .or_else(|| facts.http_status.map(|v| format!("provider_http_{v}")))
        .unwrap_or_else(|| "provider_websocket_event_error".to_string())
}
fn external_link(
    facts: &ProviderFailureFacts,
    kind: V3ExternalErrorKind,
    status: Option<u16>,
    code: Option<String>,
) -> ProviderFailurePlannedAttachment {
    ProviderFailurePlannedAttachment::External(V3ExternalErrorLink {
        kind,
        status,
        code,
        provider_id: facts.provider_id.clone(),
        upstream_request_id: facts.upstream_request_id.clone(),
        message: Some(facts.external_detail_message.clone()),
    })
}
fn attach_plain(_: &ProviderFailureFacts, _: &'static str) -> ProviderFailurePlannedAttachment {
    ProviderFailurePlannedAttachment::Plain
}
fn attach_internal(
    _: &ProviderFailureFacts,
    stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    ProviderFailurePlannedAttachment::Internal(internal_error_code_for_stage(stage))
}
fn attach_http(facts: &ProviderFailureFacts, _: &'static str) -> ProviderFailurePlannedAttachment {
    let code = facts.http_status.map(|s| format!("HTTP_{s}"));
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        facts.http_status,
        code,
    )
}
fn attach_transport(
    facts: &ProviderFailureFacts,
    _: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Transport,
        None,
        Some("TRANSPORT_ERROR".to_string()),
    )
}
fn attach_ws_protocol(
    facts: &ProviderFailureFacts,
    _: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("WEBSOCKET_PROTOCOL_ERROR".to_string()),
    )
}
fn attach_ws_event(
    facts: &ProviderFailureFacts,
    _: &'static str,
) -> ProviderFailurePlannedAttachment {
    let code = facts
        .event_code
        .clone()
        .or_else(|| facts.http_status.map(|s| format!("HTTP_{s}")));
    external_link(
        facts,
        V3ExternalErrorKind::ProviderApplicationEvent,
        facts.http_status,
        code,
    )
}
fn attach_content_type(
    facts: &ProviderFailureFacts,
    _: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("UNEXPECTED_CONTENT_TYPE".to_string()),
    )
}
fn attach_response_body(
    facts: &ProviderFailureFacts,
    _: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("provider_response_body_error".to_string()),
    )
}
fn attach_malformed_sse(
    facts: &ProviderFailureFacts,
    _: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("PROVIDER_MALFORMED_SSE".to_string()),
    )
}

// @table:decisions object=ProviderFailureMapping module=runtime
pub(super) struct MappingRow {
    class: ProviderFailureClass,
    source: V3ErrorSourceKind,
    stage: StageKind,
    direct: CodeKind,
    external: CodeKind,
    attach: AttachKind,
}

const ROWS: &[MappingRow] = &[
    MappingRow {
        class: ProviderFailureClass::InvalidRequestPayload,
        source: V3ErrorSourceKind::InvalidRequest,
        stage: StageKind::Caller,
        direct: CodeKind::InvalidReq,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Plain,
    },
    MappingRow {
        class: ProviderFailureClass::ModelBindingMismatch,
        source: V3ErrorSourceKind::RuntimeFailure,
        stage: StageKind::Caller,
        direct: CodeKind::ModelMismatch,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Internal,
    },
    MappingRow {
        class: ProviderFailureClass::LocalRuntimeConfigOrAuth,
        source: V3ErrorSourceKind::RuntimeFailure,
        stage: StageKind::Caller,
        direct: CodeKind::LocalRuntime,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Internal,
    },
    MappingRow {
        class: ProviderFailureClass::RequestNotSent,
        source: V3ErrorSourceKind::RuntimeFailure,
        stage: StageKind::Caller,
        direct: CodeKind::LocalRuntime,
        external: CodeKind::NotSent,
        attach: AttachKind::Internal,
    },
    MappingRow {
        class: ProviderFailureClass::InternalTransportRequest,
        source: V3ErrorSourceKind::RuntimeFailure,
        stage: StageKind::TransportRequest,
        direct: CodeKind::InternalTransport,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Internal,
    },
    MappingRow {
        class: ProviderFailureClass::InternalTransportResponse,
        source: V3ErrorSourceKind::RuntimeFailure,
        stage: StageKind::ProviderRespRaw,
        direct: CodeKind::InternalTransport,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Internal,
    },
    MappingRow {
        class: ProviderFailureClass::ConcurrencyBusy,
        source: V3ErrorSourceKind::TargetPoolExhausted,
        stage: StageKind::Caller,
        direct: CodeKind::Concurrency,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Plain,
    },
    MappingRow {
        class: ProviderFailureClass::ClientDisconnect,
        source: V3ErrorSourceKind::ClientDisconnect,
        stage: StageKind::Caller,
        direct: CodeKind::ClientDisconnect,
        external: CodeKind::ResponsesError,
        attach: AttachKind::Plain,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalHttpStatus,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::RecoverableHttp,
        external: CodeKind::RecoverableHttp,
        attach: AttachKind::Http,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalTransport,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::TransportError,
        external: CodeKind::TransportError,
        attach: AttachKind::Transport,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalEmptyBeforeFirstFrame,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::Empty,
        external: CodeKind::Empty,
        attach: AttachKind::Plain,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalResponseBodyUnreadable,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::TransportError,
        external: CodeKind::TransportError,
        attach: AttachKind::Transport,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalWebSocketProtocol,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::WsProtocol,
        external: CodeKind::WsProtocol,
        attach: AttachKind::WsProtocol,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalWebSocketApplicationEvent,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::WsEvent,
        external: CodeKind::WsEvent,
        attach: AttachKind::WsEvent,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalUnexpectedContentType,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::ContentType,
        external: CodeKind::ContentType,
        attach: AttachKind::ContentType,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalResponseBody,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::ResponseBody,
        external: CodeKind::ResponseBody,
        attach: AttachKind::ResponseBody,
    },
    MappingRow {
        class: ProviderFailureClass::ExternalMalformedSse,
        source: V3ErrorSourceKind::ProviderFailure,
        stage: StageKind::Caller,
        direct: CodeKind::MalformedSse,
        external: CodeKind::MalformedSse,
        attach: AttachKind::MalformedSse,
    },
];

const STAGE_TABLE: &[(StageKind, fn(&ProviderFailureFacts) -> &'static str)] = &[
    (StageKind::Caller, |facts| facts.caller_stage),
    (StageKind::TransportRequest, |_| {
        "V3Transport13ResponsesHttpRequest"
    }),
    (StageKind::ProviderRespRaw, |_| "V3ProviderResp14Raw"),
];
const SPECIAL_CODES: &[(CodeKind, fn(&ProviderFailureFacts) -> String)] = &[
    (CodeKind::RecoverableHttp, code_http),
    (CodeKind::WsEvent, code_ws),
];
const LITERAL_CODES: &[(CodeKind, &str)] = &[
    (CodeKind::InvalidReq, "invalid_provider_request_payload"),
    (CodeKind::ModelMismatch, "provider_model_binding_mismatch"),
    (CodeKind::LocalRuntime, "provider_local_runtime_error"),
    (CodeKind::NotSent, "provider_not_sent"),
    (
        CodeKind::InternalTransport,
        "provider_internal_transport_error",
    ),
    (CodeKind::Concurrency, "provider_concurrency_busy"),
    (CodeKind::ClientDisconnect, "client_disconnect"),
    (CodeKind::TransportError, "provider_transport_error"),
    (CodeKind::Empty, "provider_response_empty"),
    (CodeKind::WsProtocol, "provider_websocket_protocol_error"),
    (CodeKind::ContentType, "provider_content_type_unexpected"),
    (CodeKind::ResponseBody, "provider_response_body_error"),
    (CodeKind::MalformedSse, "provider_malformed_sse"),
    (CodeKind::ResponsesError, "provider_responses_error"),
];
const ATTACH_TABLE: &[(
    AttachKind,
    fn(&ProviderFailureFacts, &'static str) -> ProviderFailurePlannedAttachment,
)] = &[
    (AttachKind::Plain, attach_plain),
    (AttachKind::Internal, attach_internal),
    (AttachKind::Http, attach_http),
    (AttachKind::Transport, attach_transport),
    (AttachKind::WsProtocol, attach_ws_protocol),
    (AttachKind::WsEvent, attach_ws_event),
    (AttachKind::ContentType, attach_content_type),
    (AttachKind::ResponseBody, attach_response_body),
    (AttachKind::MalformedSse, attach_malformed_sse),
];

fn resolve_code(kind: CodeKind, facts: &ProviderFailureFacts) -> String {
    table_fsm::select(SPECIAL_CODES, |(candidate, _)| cmp::eq(*candidate, kind))
        .map(|(_, resolve)| resolve(facts))
        .unwrap_or_else(|| {
            table_fsm::select(LITERAL_CODES, |(candidate, _)| cmp::eq(*candidate, kind))
                .map_or_else(String::new, |(_, literal)| (*literal).to_string())
        })
}

pub(super) struct V3ProviderFailureMappingColdPolicy {
    rows: &'static [MappingRow],
}

const DEFAULT_PROVIDER_FAILURE_MAPPING_COLD: V3ProviderFailureMappingColdPolicy =
    V3ProviderFailureMappingColdPolicy { rows: ROWS };

pub(super) type ProviderFailureFactsPort = Box<ProviderFailureFacts>;
pub(super) type ProviderFailurePlanPort = Box<ProviderFailureMappedPlan>;
type ProviderFailureMatchedPort = V3L0MatchedRulePort<ProviderFailureFactsPort, MappingRow>;

const _: () = assert!(std::mem::size_of::<ProviderFailureFactsPort>() <= 128);
const _: () = assert!(std::mem::size_of::<ProviderFailureMatchedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<ProviderFailurePlanPort>() <= 128);

impl V3L0OrderedRulePolicy<ProviderFailureFactsPort, MappingRow>
    for V3ProviderFailureMappingColdPolicy
{
    fn ordered_rules(&self) -> &'static [MappingRow] {
        self.rows
    }

    fn rule_accepts(&self, row: &MappingRow, hot: &ProviderFailureFactsPort) -> bool {
        cmp::eq(row.class, hot.class)
    }

    fn no_match_error(&self) -> &'static str {
        "closed provider failure mapping table covers all V3ProviderError variants"
    }
}

fn chip_project_provider_failure_plan(
    _cold: &V3ProviderFailureMappingColdPolicy,
    matched: ProviderFailureMatchedPort,
) -> Result<ProviderFailurePlanPort, String> {
    let row = matched.rule;
    let facts = matched.hot;
    let effective_stage = table_fsm::select(STAGE_TABLE, |(kind, _)| cmp::eq(*kind, row.stage))
        .map_or(facts.caller_stage, |(_, resolve)| resolve(&facts));
    let attachment = table_fsm::select(ATTACH_TABLE, |(kind, _)| cmp::eq(*kind, row.attach))
        .map_or(ProviderFailurePlannedAttachment::Plain, |(_, resolve)| {
            resolve(&facts, effective_stage)
        });
    Ok(Box::new(ProviderFailureMappedPlan {
        source_kind: row.source,
        effective_stage,
        direct_code: resolve_code(row.direct, &facts),
        external_code: resolve_code(row.external, &facts),
        display_message: facts.display_message.clone(),
        attachment,
    }))
}

#[compile_chips(typed)]
pub(super) fn v3_runtime_provider_failure_mapping_circuit() -> impl CompositeChip<
    V3ProviderFailureMappingColdPolicy,
    ProviderFailureFactsPort,
    ProviderFailurePlanPort,
> {
    StaticChain::bind_chips(
        "v3.runtime.provider_failure_mapping",
        "provider-failure-facts",
        "provider-failure-mapped-plan",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "provider-failure-facts",
                "provider-failure-matched-row",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "project_provider_failure_plan",
                "provider-failure-matched-row",
                "provider-failure-mapped-plan",
                Effect::Pure,
                chip_project_provider_failure_plan,
            ),
        ],
    )
}

pub(super) fn run_provider_failure_mapping(
    facts: ProviderFailureFacts,
) -> ProviderFailureMappedPlan {
    *v3_runtime_provider_failure_mapping_circuit()
        .run(&DEFAULT_PROVIDER_FAILURE_MAPPING_COLD, Box::new(facts))
        .expect("closed provider failure mapping table covers all V3ProviderError variants")
}
