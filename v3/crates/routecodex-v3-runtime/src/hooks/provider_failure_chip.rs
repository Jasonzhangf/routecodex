// @chip:circuit-pure
//! Pure zero-branch provider-failure mapping circuit
//! (`v3.error.map_provider_failure`).
//!
//! Every classification decision is declared through table rows holding
//! function-pointer resolvers; the circuit itself contains no `if`/`match`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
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

pub(super) enum ProviderFailurePlannedAttachment {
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

pub(super) struct ProviderFailureMappedPlan {
    pub(super) source_kind: V3ErrorSourceKind,
    pub(super) effective_stage: &'static str,
    pub(super) direct_code: String,
    pub(super) external_code: String,
    pub(super) display_message: String,
    pub(super) attachment: ProviderFailurePlannedAttachment,
}

type StageResolver = fn(&ProviderFailureFacts) -> &'static str;
type CodeResolver = fn(&ProviderFailureFacts) -> String;
type AttachmentResolver =
    fn(&ProviderFailureFacts, &'static str) -> ProviderFailurePlannedAttachment;

pub(super) type ProviderFailureMappingRow = (
    ProviderFailureClass,
    V3ErrorSourceKind,
    StageResolver,
    CodeResolver,
    CodeResolver,
    AttachmentResolver,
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

macro_rules! static_code_resolver {
    ($($name:ident => $code:literal),* $(,)?) => {
        $(fn $name(_facts: &ProviderFailureFacts) -> String {
            $code.to_string()
        })*
    };
}

static_code_resolver! {
    code_invalid_provider_request_payload => "invalid_provider_request_payload",
    code_provider_model_binding_mismatch => "provider_model_binding_mismatch",
    code_provider_local_runtime_error => "provider_local_runtime_error",
    code_provider_not_sent => "provider_not_sent",
    code_provider_internal_transport_error => "provider_internal_transport_error",
    code_provider_concurrency_busy => "provider_concurrency_busy",
    code_client_disconnect => "client_disconnect",
    code_provider_transport_error => "provider_transport_error",
    code_provider_websocket_protocol_error => "provider_websocket_protocol_error",
    code_provider_content_type_unexpected => "provider_content_type_unexpected",
    code_provider_response_body_error => "provider_response_body_error",
    code_provider_malformed_sse => "provider_malformed_sse",
    code_provider_responses_error => "provider_responses_error",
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
    external_link(
        facts,
        V3ExternalErrorKind::Provider,
        None,
        Some("PROVIDER_RESPONSE_BODY".to_string()),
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
        stage_caller,
        code_invalid_provider_request_payload,
        code_provider_responses_error,
        attach_plain,
    ),
    (
        ProviderFailureClass::ModelBindingMismatch,
        V3ErrorSourceKind::RuntimeFailure,
        stage_caller,
        code_provider_model_binding_mismatch,
        code_provider_responses_error,
        attach_stage_internal,
    ),
    (
        ProviderFailureClass::LocalRuntimeConfigOrAuth,
        V3ErrorSourceKind::RuntimeFailure,
        stage_caller,
        code_provider_local_runtime_error,
        code_provider_responses_error,
        attach_stage_internal,
    ),
    (
        ProviderFailureClass::RequestNotSent,
        V3ErrorSourceKind::RuntimeFailure,
        stage_caller,
        code_provider_local_runtime_error,
        code_provider_not_sent,
        attach_stage_internal,
    ),
    (
        ProviderFailureClass::InternalTransportRequest,
        V3ErrorSourceKind::RuntimeFailure,
        stage_transport_request,
        code_provider_internal_transport_error,
        code_provider_responses_error,
        attach_stage_internal,
    ),
    (
        ProviderFailureClass::InternalTransportResponse,
        V3ErrorSourceKind::RuntimeFailure,
        stage_provider_resp_raw,
        code_provider_internal_transport_error,
        code_provider_responses_error,
        attach_stage_internal,
    ),
    (
        ProviderFailureClass::ConcurrencyBusy,
        V3ErrorSourceKind::TargetPoolExhausted,
        stage_caller,
        code_provider_concurrency_busy,
        code_provider_responses_error,
        attach_plain,
    ),
    (
        ProviderFailureClass::ClientDisconnect,
        V3ErrorSourceKind::ClientDisconnect,
        stage_caller,
        code_client_disconnect,
        code_provider_responses_error,
        attach_plain,
    ),
    (
        ProviderFailureClass::ExternalHttpStatus,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_http_irrecoverable_or_status,
        code_http_irrecoverable_or_status,
        attach_external_http_status,
    ),
    (
        ProviderFailureClass::ExternalTransport,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_provider_transport_error,
        code_provider_transport_error,
        attach_external_transport,
    ),
    (
        ProviderFailureClass::ExternalResponseBodyUnreadable,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_provider_transport_error,
        code_provider_transport_error,
        attach_external_transport,
    ),
    (
        ProviderFailureClass::ExternalWebSocketProtocol,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_provider_websocket_protocol_error,
        code_provider_websocket_protocol_error,
        attach_external_ws_protocol,
    ),
    (
        ProviderFailureClass::ExternalWebSocketApplicationEvent,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_websocket_event_or_status,
        code_websocket_event_or_status,
        attach_external_ws_app_event,
    ),
    (
        ProviderFailureClass::ExternalUnexpectedContentType,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_provider_content_type_unexpected,
        code_provider_content_type_unexpected,
        attach_external_unexpected_content_type,
    ),
    (
        ProviderFailureClass::ExternalResponseBody,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_provider_response_body_error,
        code_provider_response_body_error,
        attach_external_response_body,
    ),
    (
        ProviderFailureClass::ExternalMalformedSse,
        V3ErrorSourceKind::ProviderFailure,
        stage_caller,
        code_provider_malformed_sse,
        code_provider_malformed_sse,
        attach_external_malformed_sse,
    ),
];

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
    let (_, source_kind, resolve_stage, resolve_direct, resolve_external, resolve_attachment) =
        *row;
    let effective_stage = resolve_stage(&facts);
    let direct_code = resolve_direct(&facts);
    let external_code = resolve_external(&facts);
    let attachment = resolve_attachment(&facts, effective_stage);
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
