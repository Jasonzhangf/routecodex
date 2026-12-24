// @chip:circuit-pure
//! Pure zero-branch provider-failure mapping circuit
//! (`v3.error.map_provider_failure`).
//!
//! Every classification decision is declared through table rows holding
//! function-pointer resolvers; the circuit itself contains no `if`/`match`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, mux};
use routecodex_v3_config::table_fsm;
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
    table_fsm::select(STAGE_INTERNAL_ERROR_CODE_TABLE, |(s, _)| *s == stage)
        .map_or(V3InternalErrorCode::V3StaticHookRegistry, |(_, code)| *code)
}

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
            external_detail_message: msg.clone(),
            display_message: msg,
            provider_id,
            http_status: None,
            event_code: None,
            irrecoverable_http_code: None,
            upstream_request_id: None,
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

impl Clone for ProviderFailureFacts {
    fn clone(&self) -> Self {
        Self {
            caller_stage: self.caller_stage,
            class: self.class,
            display_message: self.display_message.clone(),
            provider_id: self.provider_id.clone(),
            http_status: self.http_status,
            event_code: self.event_code.clone(),
            irrecoverable_http_code: self.irrecoverable_http_code.clone(),
            upstream_request_id: self.upstream_request_id.clone(),
            external_detail_message: self.external_detail_message.clone(),
        }
    }
}

pub(crate) struct ProviderFailureMappedPlan {
    pub(crate) source_kind: V3ErrorSourceKind,
    pub(crate) effective_stage: &'static str,
    pub(crate) direct_code: String,
    pub(crate) external_code: String,
    pub(crate) display_message: String,
    pub(crate) attachment: ProviderFailurePlannedAttachment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderFailureStageKind {
    Caller,
    TransportRequest,
    ProviderRespRaw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderFailureCodeKind {
    InvalidProviderRequestPayload,
    ProviderModelBindingMismatch,
    ProviderLocalRuntimeError,
    ProviderNotSent,
    ProviderInternalTransportError,
    ProviderConcurrencyBusy,
    ClientDisconnect,
    ProviderTransportError,
    ProviderResponseEmpty,
    RecoverableHttpStatus,
    ProviderWebsocketProtocolError,
    ProviderContentTypeUnexpected,
    ProviderResponseBodyError,
    ProviderMalformedSse,
    ProviderResponsesError,
    ProviderWebsocketEventOrStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderFailureAttachmentKind {
    Plain,
    StageInternal,
    ExternalHttpStatus,
    ExternalTransport,
    ExternalWsProtocol,
    ExternalWsAppEvent,
    ExternalUnexpectedContentType,
    ExternalResponseBody,
    ExternalMalformedSse,
}

pub(super) type ProviderFailureMappingRow = (
    ProviderFailureClass,
    V3ErrorSourceKind,
    ProviderFailureStageKind,
    ProviderFailureCodeKind,
    ProviderFailureCodeKind,
    ProviderFailureAttachmentKind,
);

fn stage_caller(facts: &ProviderFailureFacts) -> &'static str {
    facts.caller_stage
}

fn stage_transport_request(_facts: &ProviderFailureFacts) -> &'static str {
    "V3Transport13ResponsesHttpRequest"
}

fn stage_provider_resp_raw(_facts: &ProviderFailureFacts) -> &'static str {
    "V3ProviderResp14Raw"
}

fn code_http_irrecoverable_or_status(facts: &ProviderFailureFacts) -> String {
    facts
        .irrecoverable_http_code
        .clone()
        .unwrap_or_else(|| format!("provider_http_{}", facts.http_status.unwrap_or(502)))
}

fn code_websocket_event_or_status(facts: &ProviderFailureFacts) -> String {
    facts
        .event_code
        .clone()
        .or_else(|| facts.http_status.map(|v| format!("provider_http_{v}")))
        .unwrap_or_else(|| "provider_websocket_event_error".to_string())
}

fn attach_plain(
    _facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    ProviderFailurePlannedAttachment::Plain
}

fn attach_stage_internal(
    _facts: &ProviderFailureFacts,
    effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    ProviderFailurePlannedAttachment::Internal(internal_error_code_for_stage(effective_stage))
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

fn attach_external_http_status(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    let code = facts.http_status.map(|s| format!("HTTP_{s}"));
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        facts.http_status,
        code,
    )
}

fn attach_external_transport(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Transport,
        None,
        Some("TRANSPORT_ERROR".to_string()),
    )
}

fn attach_external_ws_protocol(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("WEBSOCKET_PROTOCOL_ERROR".to_string()),
    )
}

fn attach_external_ws_app_event(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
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

fn attach_external_unexpected_content_type(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("UNEXPECTED_CONTENT_TYPE".to_string()),
    )
}

fn attach_external_response_body(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    // The external link code is the same error identity as the Error01 source
    // code, so it is resolved from the shared contract literal table instead of
    // a second hand-written alias.
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some(resolve_provider_failure_code(
            ProviderFailureCodeKind::ProviderResponseBodyError,
            facts,
        )),
    )
}

fn attach_external_malformed_sse(
    facts: &ProviderFailureFacts,
    _effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("PROVIDER_MALFORMED_SSE".to_string()),
    )
}

// @table:decisions object=ProviderFailureMapping module=runtime
const PROVIDER_FAILURE_MAPPING_TABLE: &[ProviderFailureMappingRow] = &[
    (
        ProviderFailureClass::InvalidRequestPayload,
        V3ErrorSourceKind::InvalidRequest,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::InvalidProviderRequestPayload,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::Plain,
    ),
    (
        ProviderFailureClass::ModelBindingMismatch,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderModelBindingMismatch,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::StageInternal,
    ),
    (
        ProviderFailureClass::LocalRuntimeConfigOrAuth,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderLocalRuntimeError,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::StageInternal,
    ),
    (
        ProviderFailureClass::RequestNotSent,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderLocalRuntimeError,
        ProviderFailureCodeKind::ProviderNotSent,
        ProviderFailureAttachmentKind::StageInternal,
    ),
    (
        ProviderFailureClass::InternalTransportRequest,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageKind::TransportRequest,
        ProviderFailureCodeKind::ProviderInternalTransportError,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::StageInternal,
    ),
    (
        ProviderFailureClass::InternalTransportResponse,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageKind::ProviderRespRaw,
        ProviderFailureCodeKind::ProviderInternalTransportError,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::StageInternal,
    ),
    (
        ProviderFailureClass::ConcurrencyBusy,
        V3ErrorSourceKind::TargetPoolExhausted,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderConcurrencyBusy,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::Plain,
    ),
    (
        ProviderFailureClass::ClientDisconnect,
        V3ErrorSourceKind::ClientDisconnect,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ClientDisconnect,
        ProviderFailureCodeKind::ProviderResponsesError,
        ProviderFailureAttachmentKind::Plain,
    ),
    (
        ProviderFailureClass::ExternalHttpStatus,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::RecoverableHttpStatus,
        ProviderFailureCodeKind::RecoverableHttpStatus,
        ProviderFailureAttachmentKind::ExternalHttpStatus,
    ),
    (
        ProviderFailureClass::ExternalTransport,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderTransportError,
        ProviderFailureCodeKind::ProviderTransportError,
        ProviderFailureAttachmentKind::ExternalTransport,
    ),
    (
        ProviderFailureClass::ExternalEmptyBeforeFirstFrame,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderResponseEmpty,
        ProviderFailureCodeKind::ProviderResponseEmpty,
        ProviderFailureAttachmentKind::Plain,
    ),
    (
        ProviderFailureClass::ExternalResponseBodyUnreadable,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderTransportError,
        ProviderFailureCodeKind::ProviderTransportError,
        ProviderFailureAttachmentKind::ExternalTransport,
    ),
    (
        ProviderFailureClass::ExternalWebSocketProtocol,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderWebsocketProtocolError,
        ProviderFailureCodeKind::ProviderWebsocketProtocolError,
        ProviderFailureAttachmentKind::ExternalWsProtocol,
    ),
    (
        ProviderFailureClass::ExternalWebSocketApplicationEvent,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderWebsocketEventOrStatus,
        ProviderFailureCodeKind::ProviderWebsocketEventOrStatus,
        ProviderFailureAttachmentKind::ExternalWsAppEvent,
    ),
    (
        ProviderFailureClass::ExternalUnexpectedContentType,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderContentTypeUnexpected,
        ProviderFailureCodeKind::ProviderContentTypeUnexpected,
        ProviderFailureAttachmentKind::ExternalUnexpectedContentType,
    ),
    (
        ProviderFailureClass::ExternalResponseBody,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderResponseBodyError,
        ProviderFailureCodeKind::ProviderResponseBodyError,
        ProviderFailureAttachmentKind::ExternalResponseBody,
    ),
    (
        ProviderFailureClass::ExternalMalformedSse,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageKind::Caller,
        ProviderFailureCodeKind::ProviderMalformedSse,
        ProviderFailureCodeKind::ProviderMalformedSse,
        ProviderFailureAttachmentKind::ExternalMalformedSse,
    ),
];

// @table:decisions object=ProviderFailureCodeLiteral module=runtime
const PROVIDER_FAILURE_CODE_LITERAL_TABLE: &[(ProviderFailureCodeKind, &str)] = &[
    (
        ProviderFailureCodeKind::InvalidProviderRequestPayload,
        "invalid_provider_request_payload",
    ),
    (
        ProviderFailureCodeKind::ProviderModelBindingMismatch,
        "provider_model_binding_mismatch",
    ),
    (
        ProviderFailureCodeKind::ProviderLocalRuntimeError,
        "provider_local_runtime_error",
    ),
    (
        ProviderFailureCodeKind::ProviderNotSent,
        "provider_not_sent",
    ),
    (
        ProviderFailureCodeKind::ProviderInternalTransportError,
        "provider_internal_transport_error",
    ),
    (
        ProviderFailureCodeKind::ProviderConcurrencyBusy,
        "provider_concurrency_busy",
    ),
    (
        ProviderFailureCodeKind::ClientDisconnect,
        "client_disconnect",
    ),
    (
        ProviderFailureCodeKind::ProviderTransportError,
        "provider_transport_error",
    ),
    (
        ProviderFailureCodeKind::ProviderResponseEmpty,
        "provider_response_empty",
    ),
    (
        ProviderFailureCodeKind::ProviderWebsocketProtocolError,
        "provider_websocket_protocol_error",
    ),
    (
        ProviderFailureCodeKind::ProviderContentTypeUnexpected,
        "provider_content_type_unexpected",
    ),
    (
        ProviderFailureCodeKind::ProviderResponseBodyError,
        "provider_response_body_error",
    ),
    (
        ProviderFailureCodeKind::ProviderMalformedSse,
        "provider_malformed_sse",
    ),
    (
        ProviderFailureCodeKind::ProviderResponsesError,
        "provider_responses_error",
    ),
];

fn resolve_provider_failure_stage(
    kind: ProviderFailureStageKind,
    facts: &ProviderFailureFacts,
) -> &'static str {
    mux::mux2(
        cmp::eq(kind, ProviderFailureStageKind::Caller),
        stage_caller(facts),
        mux::mux2(
            cmp::eq(kind, ProviderFailureStageKind::TransportRequest),
            stage_transport_request(facts),
            stage_provider_resp_raw(facts),
        ),
    )
}

fn resolve_provider_failure_code(
    kind: ProviderFailureCodeKind,
    facts: &ProviderFailureFacts,
) -> String {
    mux::mux2_lazy(
        cmp::eq(kind, ProviderFailureCodeKind::RecoverableHttpStatus),
        (),
        |_| code_http_irrecoverable_or_status(facts),
        |_| {
            mux::mux2_lazy(
                cmp::eq(
                    kind,
                    ProviderFailureCodeKind::ProviderWebsocketEventOrStatus,
                ),
                (),
                |_| code_websocket_event_or_status(facts),
                |_| {
                    table_fsm::select(PROVIDER_FAILURE_CODE_LITERAL_TABLE, |(candidate, _)| {
                        cmp::eq(*candidate, kind)
                    })
                    .map_or_else(String::new, |(_, literal)| (*literal).to_string())
                },
            )
        },
    )
}

fn resolve_provider_failure_attachment(
    kind: ProviderFailureAttachmentKind,
    facts: &ProviderFailureFacts,
    effective_stage: &'static str,
) -> ProviderFailurePlannedAttachment {
    mux::mux2_lazy(
        cmp::eq(kind, ProviderFailureAttachmentKind::Plain),
        (),
        |_| attach_plain(facts, effective_stage),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, ProviderFailureAttachmentKind::StageInternal),
                (),
                |_| attach_stage_internal(facts, effective_stage),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, ProviderFailureAttachmentKind::ExternalHttpStatus),
                        (),
                        |_| attach_external_http_status(facts, effective_stage),
                        |_| {
                            mux::mux2_lazy(
                                cmp::eq(kind, ProviderFailureAttachmentKind::ExternalTransport),
                                (),
                                |_| attach_external_transport(facts, effective_stage),
                                |_| {
                                    mux::mux2_lazy(
                                        cmp::eq(
                                            kind,
                                            ProviderFailureAttachmentKind::ExternalWsProtocol,
                                        ),
                                        (),
                                        |_| attach_external_ws_protocol(facts, effective_stage),
                                        |_| {
                                            mux::mux2_lazy(
                                                cmp::eq(
                                                    kind,
                                                    ProviderFailureAttachmentKind::ExternalWsAppEvent,
                                                ),
                                                (),
                                                |_| {
                                                    attach_external_ws_app_event(
                                                        facts,
                                                        effective_stage,
                                                    )
                                                },
                                                |_| {
                                                    mux::mux2_lazy(
                                                        cmp::eq(
                                                            kind,
                                                            ProviderFailureAttachmentKind::ExternalUnexpectedContentType,
                                                        ),
                                                        (),
                                                        |_| {
                                                            attach_external_unexpected_content_type(
                                                                facts,
                                                                effective_stage,
                                                            )
                                                        },
                                                        |_| {
                                                            mux::mux2_lazy(
                                                                cmp::eq(
                                                                    kind,
                                                                    ProviderFailureAttachmentKind::ExternalResponseBody,
                                                                ),
                                                                (),
                                                                |_| {
                                                                    attach_external_response_body(
                                                                        facts,
                                                                        effective_stage,
                                                                    )
                                                                },
                                                                |_| {
                                                                    attach_external_malformed_sse(
                                                                        facts,
                                                                        effective_stage,
                                                                    )
                                                                },
                                                            )
                                                        },
                                                    )
                                                },
                                            )
                                        },
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    )
}

#[derive(Clone, Copy)]
pub(super) struct ProviderFailureMappingPolicy {
    pub(super) rows: &'static [ProviderFailureMappingRow],
}

fn chip_validate_provider_failure_facts(
    _ctx: &ProviderFailureMappingPolicy,
    facts: ProviderFailureFacts,
) -> Result<ProviderFailureFacts, String> {
    pipeline_runtime::ontology::gate::require(
        !facts.caller_stage.is_empty(),
        "PROVIDER_FAILURE_STAGE_EMPTY",
    )?;
    Ok(facts)
}

impl table_fsm::l0_chips::V3L0OrderedRulePolicy<ProviderFailureFacts, ProviderFailureMappingRow>
    for ProviderFailureMappingPolicy
{
    fn ordered_rules(&self) -> &'static [ProviderFailureMappingRow] {
        self.rows
    }

    fn rule_accepts(&self, row: &ProviderFailureMappingRow, facts: &ProviderFailureFacts) -> bool {
        row.0 == facts.class
    }

    fn no_match_error(&self) -> &'static str {
        "PROVIDER_FAILURE_MAPPING_DECISION_ERROR"
    }
}

fn chip_project_provider_failure_plan(
    _ctx: &ProviderFailureMappingPolicy,
    table_fsm::l0_chips::V3L0MatchedRulePort {
        hot: facts,
        rule: row,
    }: table_fsm::l0_chips::V3L0MatchedRulePort<
        ProviderFailureFacts,
        ProviderFailureMappingRow,
    >,
) -> Result<ProviderFailureMappedPlan, String> {
    let (_, source_kind, stage_kind, direct_kind, external_kind, attachment_kind) = *row;
    let effective_stage = resolve_provider_failure_stage(stage_kind, &facts);
    let direct_code = resolve_provider_failure_code(direct_kind, &facts);
    let external_code = resolve_provider_failure_code(external_kind, &facts);
    let attachment = resolve_provider_failure_attachment(attachment_kind, &facts, effective_stage);
    Ok(ProviderFailureMappedPlan {
        source_kind,
        effective_stage,
        direct_code,
        external_code,
        display_message: facts.display_message.clone(),
        attachment,
    })
}

#[compile_chips(typed)]
pub(super) fn provider_failure_mapping_circuit(
) -> impl CompositeChip<ProviderFailureMappingPolicy, ProviderFailureFacts, ProviderFailureMappedPlan>
{
    StaticChain::bind_chips(
        "v3.error.map_provider_failure",
        "provider-failure-facts",
        "provider-failure-source-plan",
        [
            Chip::new(
                "validate_provider_failure_facts",
                "provider-failure-facts",
                "validated-provider-failure-facts",
                Effect::Pure,
                chip_validate_provider_failure_facts,
            ),
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "validated-provider-failure-facts",
                "matched-provider-failure-rule",
                Effect::Pure,
                table_fsm::l0_chips::l0_match_ordered_rule,
            ),
            Chip::new(
                "project_provider_failure_plan",
                "matched-provider-failure-rule",
                "provider-failure-source-plan",
                Effect::Pure,
                chip_project_provider_failure_plan,
            ),
        ],
    )
}

pub(crate) fn provider_failure_mapping_chain_descriptor() -> serde_json::Value {
    routecodex_v3_config::ontology::describe_chip_inspection(
        &provider_failure_mapping_circuit().inspect(),
    )
}

pub(super) fn run_provider_failure_mapping(
    facts: ProviderFailureFacts,
) -> ProviderFailureMappedPlan {
    let policy = ProviderFailureMappingPolicy {
        rows: PROVIDER_FAILURE_MAPPING_TABLE,
    };
    provider_failure_mapping_circuit()
        .run(&policy, facts)
        .expect("closed provider failure mapping table covers all V3ProviderError variants")
}
