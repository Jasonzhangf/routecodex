pub mod identity_policy;
pub use identity_policy::*;

use routecodex_v3_debug::V3Debug01NodeEventRegistered;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3InternalErrorLane {
    Request,
    Response,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3InternalErrorCode {
    V3Server03HttpRequestRaw,
    V3Req04StandardizedResponses,
    V3Req04StandardizedChat,
    V3Router05RequestClassified,
    V3Router06RoutePoolResolved,
    V3Router07OpaqueTargetHitOnce,
    V3Target08KindClassified,
    V3Target09CandidateSetExpanded,
    V3Target10ConcreteProviderSelected,
    V3ResponsesDirect11Policy,
    V3Provider12ResponsesWirePayload,
    V3Transport13ResponsesHttpRequest,
    V3ProviderResp14Raw,
    V3DirectResp14ProviderProjectionPrepared,
    V3DirectResp14UnharvestableToolMarkup,
    V3HubRelayResp03UnharvestableToolMarkup,
    V3HubRelayResp03Processing,
    V3RelayClientFrameProcessing,
    V3DirectResp15ClientPayloadReady,
    V3Server16HttpFrame,
    V3DebugArtifact,
    V3ConfigManifestRuntime,
    V3StaticHookRegistry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct V3InternalErrorRegistryEntry {
    pub code: &'static str,
    pub lane: V3InternalErrorLane,
    pub node_id: &'static str,
    pub owner_feature_id: &'static str,
    pub module_block: &'static str,
    pub title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3InternalErrorEnvelope {
    pub internal_code: &'static str,
    pub lane: V3InternalErrorLane,
    pub node_id: &'static str,
    pub owner_feature_id: &'static str,
    pub module_block: &'static str,
    pub stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_frame_store_cause: Option<V3AttemptStoreError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum V3AttemptStoreError {
    ResidenceDeadlineExceeded(String),
    LocalResourceExhausted(String),
    InvalidAttemptState(String),
    /// The committed transport cannot deliver the remaining governed tail.
    PostCommitGovernedTail(String),
}

impl std::fmt::Display for V3AttemptStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ResidenceDeadlineExceeded(message)
            | Self::LocalResourceExhausted(message)
            | Self::InvalidAttemptState(message)
            | Self::PostCommitGovernedTail(message) => formatter.write_str(message),
        }
    }
}

impl V3InternalErrorCode {
    pub const fn registry_entry(self) -> V3InternalErrorRegistryEntry {
        match self {
            V3InternalErrorCode::V3Server03HttpRequestRaw => V3InternalErrorRegistryEntry {
                code: "500-100",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Server03HttpRequestRaw",
                owner_feature_id: "v3.config_server_full_function",
                module_block: "500-10x",
                title: "server request adapter internal failure",
            },
            V3InternalErrorCode::V3Req04StandardizedResponses => V3InternalErrorRegistryEntry {
                code: "500-110",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Req04StandardizedResponses",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-11x",
                title: "responses request standardization internal failure",
            },
            V3InternalErrorCode::V3Req04StandardizedChat => V3InternalErrorRegistryEntry {
                code: "500-111",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Req04StandardizedChat",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-11x",
                title: "chat request standardization internal failure",
            },
            V3InternalErrorCode::V3Router05RequestClassified => V3InternalErrorRegistryEntry {
                code: "500-120",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Router05RequestClassified",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-12x",
                title: "router request classification internal failure",
            },
            V3InternalErrorCode::V3Router06RoutePoolResolved => V3InternalErrorRegistryEntry {
                code: "500-130",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Router06RoutePoolResolved",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-13x",
                title: "route pool resolution internal failure",
            },
            V3InternalErrorCode::V3Router07OpaqueTargetHitOnce => V3InternalErrorRegistryEntry {
                code: "500-131",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Router07OpaqueTargetHitOnce",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-13x",
                title: "opaque target hit internal failure",
            },
            V3InternalErrorCode::V3Target08KindClassified => V3InternalErrorRegistryEntry {
                code: "500-140",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Target08KindClassified",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "target kind classification internal failure",
            },
            V3InternalErrorCode::V3Target09CandidateSetExpanded => V3InternalErrorRegistryEntry {
                code: "500-141",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Target09CandidateSetExpanded",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "target candidate expansion internal failure",
            },
            V3InternalErrorCode::V3Target10ConcreteProviderSelected => {
                V3InternalErrorRegistryEntry {
                    code: "500-142",
                    lane: V3InternalErrorLane::Request,
                    node_id: "V3Target10ConcreteProviderSelected",
                    owner_feature_id: "v3.responses_direct_mvp_architecture",
                    module_block: "500-14x",
                    title: "concrete provider selection internal failure",
                }
            }
            V3InternalErrorCode::V3ResponsesDirect11Policy => V3InternalErrorRegistryEntry {
                code: "500-149",
                lane: V3InternalErrorLane::Request,
                node_id: "V3ResponsesDirect11Policy",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "direct policy internal failure",
            },
            V3InternalErrorCode::V3Provider12ResponsesWirePayload => V3InternalErrorRegistryEntry {
                code: "500-150",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Provider12ResponsesWirePayload",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-15x",
                title: "provider wire payload internal failure",
            },
            V3InternalErrorCode::V3Transport13ResponsesHttpRequest => {
                V3InternalErrorRegistryEntry {
                    code: "500-160",
                    lane: V3InternalErrorLane::Request,
                    node_id: "V3Transport13ResponsesHttpRequest",
                    owner_feature_id: "v3.debug_error_foundation",
                    module_block: "500-16x",
                    title: "provider transport request internal failure",
                }
            }
            V3InternalErrorCode::V3ProviderResp14Raw => V3InternalErrorRegistryEntry {
                code: "500-200",
                lane: V3InternalErrorLane::Response,
                node_id: "V3ProviderResp14Raw",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-20x",
                title: "provider raw response internal failure",
            },
            V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared => {
                V3InternalErrorRegistryEntry {
                    code: "500-210",
                    lane: V3InternalErrorLane::Response,
                    node_id: "V3DirectResp14ProviderProjectionPrepared",
                    owner_feature_id: "v3.responses_direct_mvp_architecture",
                    module_block: "500-21x",
                    title: "direct provider projection internal failure",
                }
            }
            V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup => {
                V3InternalErrorRegistryEntry {
                    code: "500-211",
                    lane: V3InternalErrorLane::Response,
                    node_id: "V3DirectResp14ProviderProjectionPrepared",
                    owner_feature_id: "v3.debug_error_foundation",
                    module_block: "500-21x",
                    title: "direct unharvestable tool markup internal failure",
                }
            }
            V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup => {
                V3InternalErrorRegistryEntry {
                    code: "500-231",
                    lane: V3InternalErrorLane::Response,
                    node_id: "V3HubRespChatProcess03Governed",
                    owner_feature_id: "v3.anthropic_control_text_resp03",
                    module_block: "500-23x",
                    title: "relay unharvestable tool markup internal failure",
                }
            }
            V3InternalErrorCode::V3HubRelayResp03Processing => V3InternalErrorRegistryEntry {
                code: "500-230",
                lane: V3InternalErrorLane::Response,
                node_id: "V3HubRespChatProcess03Governed",
                owner_feature_id: "v3.anthropic_control_text_resp03",
                module_block: "500-23x",
                title: "relay response governance processing failure",
            },
            V3InternalErrorCode::V3RelayClientFrameProcessing => V3InternalErrorRegistryEntry {
                code: "500-232",
                lane: V3InternalErrorLane::Response,
                node_id: "V3ServerRespOutbound06ClientFrame",
                owner_feature_id: "v3.unified_operation_runner_design",
                module_block: "500-23x",
                title: "relay client frame processing failure",
            },
            V3InternalErrorCode::V3DirectResp15ClientPayloadReady => V3InternalErrorRegistryEntry {
                code: "500-220",
                lane: V3InternalErrorLane::Response,
                node_id: "V3DirectResp15ClientPayloadReady",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-22x",
                title: "direct client payload projection internal failure",
            },
            V3InternalErrorCode::V3Server16HttpFrame => V3InternalErrorRegistryEntry {
                code: "500-240",
                lane: V3InternalErrorLane::Response,
                node_id: "V3Server16HttpFrame",
                owner_feature_id: "v3.config_server_full_function",
                module_block: "500-24x",
                title: "server HTTP frame internal failure",
            },
            V3InternalErrorCode::V3DebugArtifact => V3InternalErrorRegistryEntry {
                code: "500-300",
                lane: V3InternalErrorLane::Other,
                node_id: "V3DebugArtifact",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-30x",
                title: "debug artifact internal failure",
            },
            V3InternalErrorCode::V3ConfigManifestRuntime => V3InternalErrorRegistryEntry {
                code: "500-320",
                lane: V3InternalErrorLane::Other,
                node_id: "V3Config05ManifestPublished",
                owner_feature_id: "v3.config_server_full_function",
                module_block: "500-32x",
                title: "config manifest runtime internal failure",
            },
            V3InternalErrorCode::V3StaticHookRegistry => V3InternalErrorRegistryEntry {
                code: "500-330",
                lane: V3InternalErrorLane::Other,
                node_id: "V3StaticHookRegistry",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-33x",
                title: "static hook registry internal failure",
            },
        }
    }
}

pub fn build_v3_internal_error_envelope(
    code: V3InternalErrorCode,
    stage: &'static str,
) -> V3InternalErrorEnvelope {
    let entry = code.registry_entry();
    V3InternalErrorEnvelope {
        internal_code: entry.code,
        lane: entry.lane,
        node_id: entry.node_id,
        owner_feature_id: entry.owner_feature_id,
        module_block: entry.module_block,
        stage,
        client_frame_store_cause: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ExternalErrorKind {
    Provider,
    #[serde(rename = "provider")]
    ProviderApplicationEvent,
    Upstream,
    Client,
    Transport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ExternalErrorLink {
    pub kind: V3ExternalErrorKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl V3ExternalErrorLink {
    pub fn provider_http_status(&self) -> Option<u16> {
        if self.kind == V3ExternalErrorKind::Provider {
            self.status
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ErrorSourceKind {
    InvalidRequest,
    RequestConflict,
    UnsupportedMediaType,
    PayloadTooLarge,
    MethodNotAllowed,
    PathNotFound,
    PendingEndpoint,
    ProviderFailure,
    ProviderCompatPayloadBoundaryViolation,
    TargetPoolExhausted,
    RuntimeFailure,
    ClientDisconnect,
    SuccessControl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error01SourceRaised {
    pub source_kind: V3ErrorSourceKind,
    pub source_stage: &'static str,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub internal_error: Option<Box<V3InternalErrorEnvelope>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_error: Option<Box<V3ExternalErrorLink>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error02Classified {
    pub source: V3Error01SourceRaised,
    pub class: &'static str,
    pub terminal_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_global_cooldown_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_global_semantic_signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum V3ErrorActionScope {
    None,
    ProviderInstance {
        provider_id: String,
    },
    /// Complete provider identity for an automatic provider failure. The
    /// action must isolate the failed auth key and model; it never authorizes
    /// provider-wide or auth-key-wide exclusion.
    ProviderKeyModel {
        provider_id: String,
        auth_alias: String,
        model_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ErrorActionPlan {
    pub scope: V3ErrorActionScope,
    pub reason: String,
    pub duration_ms: Option<u64>,
    pub retry_eligible: bool,
    pub health_affecting: bool,
    pub exhaustion_effect: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error03TargetLocalAction {
    pub classified: V3Error02Classified,
    pub action: V3ErrorActionPlan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error04TargetExhaustionDecision {
    pub local_action: V3Error03TargetLocalAction,
    pub route_pool_remaining_after_exclusion: usize,
    pub default_pool_available: bool,
    pub same_provider_retry_available: bool,
    pub target_recovery_pending: bool,
    pub target_exhausted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderFailureSessionScope {
    server_id: String,
    routing_group: String,
    session_id: String,
    /// True when the session id came from a client control header and can
    /// therefore carry cross-request sticky selection. The request-local
    /// fallback (a synthesized `request-local-*` id) must not feed sticky
    /// state, because it is a fresh key per request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    client_session: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_runtime_generation: Option<u64>,
}

impl V3ProviderFailureSessionScope {
    pub fn new(
        server_id: impl Into<String>,
        routing_group: impl Into<String>,
        session_id: impl Into<String>,
    ) -> Result<Self, String> {
        fn required(value: String, field: &str) -> Result<String, String> {
            let value = value.trim();
            if value.is_empty() {
                return Err(format!(
                    "provider failure session scope {field} cannot be empty"
                ));
            }
            Ok(value.to_string())
        }

        Ok(Self {
            server_id: required(server_id.into(), "server_id")?,
            routing_group: required(routing_group.into(), "routing_group")?,
            session_id: required(session_id.into(), "session_id")?,
            client_session: true,
            transport_pipeline_id: None,
            transport_port: None,
            transport_runtime_generation: None,
        })
    }

    /// Marks this scope as a synthesized per-request fallback rather than a
    /// client session. Such a scope must not participate in sticky selection.
    pub fn as_request_local(mut self) -> Self {
        self.client_session = false;
        self
    }

    pub fn with_transport_handoff_scope(
        mut self,
        pipeline_id: impl Into<String>,
        port: u16,
        runtime_generation: u64,
    ) -> Result<Self, String> {
        let pipeline_id = pipeline_id.into();
        if pipeline_id.trim().is_empty() || runtime_generation == 0 {
            return Err("provider failure transport handoff scope is incomplete".to_string());
        }
        self.transport_pipeline_id = Some(pipeline_id);
        self.transport_port = Some(port);
        self.transport_runtime_generation = Some(runtime_generation);
        Ok(self)
    }

    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    pub fn routing_group(&self) -> &str {
        &self.routing_group
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// True when the session id came from a client control header. Only such a
    /// scope can carry sticky provider selection across requests.
    pub fn is_client_session(&self) -> bool {
        self.client_session
    }

    pub fn transport_handoff_scope(&self) -> Option<(&str, u16, u64)> {
        Some((
            self.transport_pipeline_id.as_deref()?,
            self.transport_port?,
            self.transport_runtime_generation?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error05RecoveryAdmissionWitness {
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_runtime_identity: String,
    normalized_error_family: String,
    generation: u64,
}

impl V3Error05RecoveryAdmissionWitness {
    pub fn new(
        failure_session_scope: V3ProviderFailureSessionScope,
        provider_runtime_identity: impl Into<String>,
        normalized_error_family: impl Into<String>,
        generation: u64,
    ) -> Result<Self, String> {
        fn required(value: String, field: &str) -> Result<String, String> {
            let value = value.trim();
            if value.is_empty() {
                return Err(format!("Error05 recovery witness {field} cannot be empty"));
            }
            Ok(value.to_string())
        }

        if generation == 0 {
            return Err("Error05 recovery witness generation must be positive".to_string());
        }
        Ok(Self {
            failure_session_scope,
            provider_runtime_identity: required(
                provider_runtime_identity.into(),
                "provider_runtime_identity",
            )?,
            normalized_error_family: required(
                normalized_error_family.into(),
                "normalized_error_family",
            )?,
            generation,
        })
    }

    pub fn server_id(&self) -> &str {
        self.failure_session_scope.server_id()
    }

    pub fn routing_group(&self) -> &str {
        self.failure_session_scope.routing_group()
    }

    pub fn session_id(&self) -> &str {
        self.failure_session_scope.session_id()
    }

    pub fn failure_session_scope(&self) -> &V3ProviderFailureSessionScope {
        &self.failure_session_scope
    }

    pub fn provider_runtime_identity(&self) -> &str {
        &self.provider_runtime_identity
    }

    pub fn normalized_error_family(&self) -> &str {
        &self.normalized_error_family
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3Error05ExecutionAction {
    ReevaluateTarget,
    WaitThenRetrySame {
        recovery: V3Error05RecoveryAdmissionWitness,
    },
    Reselect,
    ProjectTerminal,
    ClientDisconnected,
    RejectNonProviderError,
}

impl V3Error05ExecutionAction {
    pub const fn observability_label(&self) -> &'static str {
        match self {
            Self::ReevaluateTarget => "target_recovery_pending",
            Self::WaitThenRetrySame { .. } => "retry_same_provider",
            Self::Reselect => "target_local_reselect",
            Self::ProjectTerminal | Self::RejectNonProviderError => "project_client_error",
            Self::ClientDisconnected => "project_client_disconnect",
        }
    }

    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::ProjectTerminal | Self::ClientDisconnected | Self::RejectNonProviderError
        )
    }

    pub fn recovery_witness(&self) -> Option<&V3Error05RecoveryAdmissionWitness> {
        match self {
            Self::WaitThenRetrySame { recovery } => Some(recovery),
            Self::ReevaluateTarget
            | Self::Reselect
            | Self::ProjectTerminal
            | Self::ClientDisconnected
            | Self::RejectNonProviderError => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error05ExecutionDecision {
    pub exhaustion: V3Error04TargetExhaustionDecision,
    pub action: V3Error05ExecutionAction,
}

impl V3Error05ExecutionDecision {
    #[allow(clippy::result_large_err)]
    pub fn try_into_terminal(self) -> Result<V3Error05TerminalDecision, Self> {
        let source_kind = &self.exhaustion.local_action.classified.source.source_kind;
        let recoverable_response_processing = is_v3_recoverable_response_processing_source(
            &self.exhaustion.local_action.classified.source,
        );
        let valid_terminal = match source_kind {
            V3ErrorSourceKind::ProviderFailure => {
                self.action == V3Error05ExecutionAction::ProjectTerminal
                    && self.exhaustion.route_pool_remaining_after_exclusion == 0
                    && !self.exhaustion.default_pool_available
                    && !self.exhaustion.same_provider_retry_available
                    && self.exhaustion.target_exhausted
            }
            V3ErrorSourceKind::RuntimeFailure if recoverable_response_processing => {
                self.action == V3Error05ExecutionAction::ProjectTerminal
                    && self.exhaustion.route_pool_remaining_after_exclusion == 0
                    && !self.exhaustion.default_pool_available
                    && !self.exhaustion.same_provider_retry_available
                    && self.exhaustion.target_exhausted
            }
            V3ErrorSourceKind::ClientDisconnect => {
                self.action == V3Error05ExecutionAction::ClientDisconnected
            }
            _ => self.action == V3Error05ExecutionAction::RejectNonProviderError,
        };
        if valid_terminal {
            Ok(V3Error05TerminalDecision(self))
        } else {
            Err(self)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Error05TerminalDecision(V3Error05ExecutionDecision);

impl V3Error05TerminalDecision {
    pub fn execution(&self) -> &V3Error05ExecutionDecision {
        &self.0
    }

    fn into_execution(self) -> V3Error05ExecutionDecision {
        self.0
    }
}

/// The provider's real external HTTP response, retained across provider
/// attempts by the request owner. It keeps the status, headers, and original
/// body bytes; the body is never reformatted or truncated, and a failed body
/// read is recorded as such instead of being reported as a missing response.
///
/// The client *projection* eligibility rule (bug `705d624` keeps HTTP 502 out
/// of any client response) is deliberately not part of this type. A response
/// that is not eligible for client projection is still a real upstream
/// response, and recording it as evidence must not be blocked by the rule that
/// decides whether a client may see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ExternalHttpWitness {
    status: u16,
    headers: Vec<(String, Vec<u8>)>,
    body: Vec<u8>,
    body_read_failure: Option<String>,
}

impl V3ExternalHttpWitness {
    pub fn new(status: u16, headers: Vec<(String, Vec<u8>)>, body: Vec<u8>) -> Self {
        Self {
            status,
            headers,
            body,
            body_read_failure: None,
        }
    }

    /// Mark that the response head was received but its body could not be read
    /// to completion. The status and headers are still real; only the body is
    /// incomplete.
    pub fn with_body_read_failure(mut self, reason: impl Into<String>) -> Self {
        self.body_read_failure = Some(reason.into());
        self
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &[(String, Vec<u8>)] {
        &self.headers
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn body_read_failure(&self) -> Option<&str> {
        self.body_read_failure.as_deref()
    }

    pub fn is_session_turn_limit_rejection(&self) -> bool {
        self.status == 400
            && self.body_read_failure.is_none()
            && serde_json::from_slice::<serde_json::Value>(&self.body).is_ok_and(|body| {
                body.pointer("/error/code")
                    .or_else(|| body.get("code"))
                    .and_then(serde_json::Value::as_str)
                    == Some("session_turn_limit_exceeded")
            })
    }
}

/// The provider failure terminal carries either the real upstream HTTP response
/// as private evidence, a qualified final response that the client boundary may
/// project, or no HTTP response at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ProviderTerminalDisposition {
    /// A real upstream HTTP response was received and is recorded losslessly as
    /// provider-private evidence. This variant never authorizes client
    /// projection.
    ExternalHttp(V3ExternalHttpWitness),
    /// The current exhausted attempt returned a complete real non-2xx HTTP
    /// response. The Server may project it using the client entry protocol.
    ProjectExternalHttp(V3ExternalHttpWitness),
    /// No upstream HTTP response exists at all: the provider was never reached,
    /// or the transport failed before any response head arrived.
    NoResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct V3Error06ClientProjected {
    pub status: u16,
    pub body: serde_json::Value,
    pub chain: [&'static str; 6],
    #[serde(skip)]
    pub pool_exhausted: bool,
    /// Error02 classification projected as typed side-channel metadata; it is
    /// never merged into the normal client response body.
    pub error_class: &'static str,
    /// Stable source reason projected as typed side-channel metadata; it is
    /// never merged into the normal client response body.
    pub error_detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health_action: Option<V3ErrorActionPlan>,
    /// The complete Error01 source retained internally across the Error05 ->
    /// Error06 boundary. It is private diagnostic state, never serialized into
    /// the public client projection.
    #[serde(skip)]
    pub diagnostic_source: V3Error01SourceRaised,
}

fn internal_client_status(source: &V3Error01SourceRaised) -> u16 {
    if source.internal_error.as_ref().is_some_and(|error| {
        [
            V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup,
            V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup,
        ]
        .iter()
        .any(|code| error.internal_code == code.registry_entry().code)
    }) {
        return 502;
    }
    match source.internal_error.as_ref().map(|error| error.lane) {
        Some(V3InternalErrorLane::Response) => 599,
        Some(V3InternalErrorLane::Request | V3InternalErrorLane::Other) => 598,
        None if source.source_stage.contains("Resp")
            || source.source_stage.contains("Response") =>
        {
            599
        }
        None => 598,
    }
}

#[cfg(test)]
#[test]
fn issuee63d2f2_unharvestable_tool_is_502_while_processing_damage_stays_599() {
    for code in [
        V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup,
        V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup,
    ] {
        let source = build_v3_error_01_source_raised_internal(
            V3ErrorSourceKind::RuntimeFailure,
            code.registry_entry().node_id,
            "unharvestable",
            "recognized incomplete tool invocation",
            code,
        );
        assert_eq!(internal_client_status(&source), 502);
    }
    let damage = build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        "V3DirectResp14ProviderProjectionPrepared",
        "projection_damage",
        "genuine projection failure",
        V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared,
    );
    assert_eq!(internal_client_status(&damage), 599);
    let frame_damage = build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        "V3DirectResp15ClientPayloadReady",
        "direct_sse_frame_operator_failed",
        "direct response frame operator failed",
        V3InternalErrorCode::V3DirectResp15ClientPayloadReady,
    );
    assert_eq!(internal_client_status(&frame_damage), 599);
    assert!(is_v3_recoverable_response_processing_source(&frame_damage));
    let relay_damage = build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        "V3HubRespChatProcess03Governed",
        "relay_response_processing_failure",
        "genuine Relay processing failure",
        V3InternalErrorCode::V3HubRelayResp03Processing,
    );
    assert_eq!(internal_client_status(&relay_damage), 599);
    assert!(is_v3_recoverable_response_processing_source(&relay_damage));
}

fn client_error_message(source: &V3Error01SourceRaised) -> String {
    match source.source_kind {
        // Provider/runtime text is diagnostic side-channel data.  It may contain
        // provider identity, request IDs, URLs, or upstream response bodies;
        // Error06 exposes only the stable public reason code.
        V3ErrorSourceKind::ProviderFailure => source.code.clone(),
        _ => source.message.clone(),
    }
}

pub fn build_v3_error_01_source_raised(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3Error01SourceRaised {
    V3Error01SourceRaised {
        source_kind,
        source_stage,
        code: code.into(),
        message: message.into(),
        internal_error: None,
        external_error: None,
    }
}

pub fn build_v3_error_01_source_raised_internal(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    internal_code: V3InternalErrorCode,
) -> V3Error01SourceRaised {
    validate_internal_error_source_kind(&source_kind);
    V3Error01SourceRaised {
        source_kind,
        source_stage,
        code: code.into(),
        message: message.into(),
        internal_error: Some(Box::new(build_v3_internal_error_envelope(
            internal_code,
            source_stage,
        ))),
        external_error: None,
    }
}

pub fn build_v3_relay_client_frame_store_source(
    cause: V3AttemptStoreError,
) -> V3Error01SourceRaised {
    let mut envelope = build_v3_internal_error_envelope(
        V3InternalErrorCode::V3RelayClientFrameProcessing,
        "V3ServerRespOutbound06ClientFrame",
    );
    let message = format!("client SSE framing failed: {cause}");
    envelope.client_frame_store_cause = Some(cause);
    V3Error01SourceRaised {
        source_kind: V3ErrorSourceKind::RuntimeFailure,
        source_stage: envelope.stage,
        code: "relay_client_frame_failed".to_owned(),
        message,
        internal_error: Some(Box::new(envelope)),
        external_error: None,
    }
}

pub fn build_v3_error_01_source_raised_external(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    external_error: V3ExternalErrorLink,
) -> V3Error01SourceRaised {
    validate_external_error_source_kind(&source_kind);
    V3Error01SourceRaised {
        source_kind,
        source_stage,
        code: code.into(),
        message: message.into(),
        internal_error: None,
        external_error: Some(Box::new(external_error)),
    }
}

fn validate_internal_error_source_kind(source_kind: &V3ErrorSourceKind) {
    match source_kind {
        V3ErrorSourceKind::RuntimeFailure | V3ErrorSourceKind::SuccessControl => {}
        V3ErrorSourceKind::ProviderFailure => {
            panic!("ProviderFailure cannot carry a RouteCodex internal error code")
        }
        V3ErrorSourceKind::InvalidRequest
        | V3ErrorSourceKind::RequestConflict
        | V3ErrorSourceKind::UnsupportedMediaType
        | V3ErrorSourceKind::PayloadTooLarge
        | V3ErrorSourceKind::MethodNotAllowed
        | V3ErrorSourceKind::PathNotFound
        | V3ErrorSourceKind::PendingEndpoint
        | V3ErrorSourceKind::ProviderCompatPayloadBoundaryViolation
        | V3ErrorSourceKind::TargetPoolExhausted
        | V3ErrorSourceKind::ClientDisconnect => {
            panic!("client/route terminal errors cannot carry a RouteCodex internal error code")
        }
    }
}

fn validate_external_error_source_kind(source_kind: &V3ErrorSourceKind) {
    if matches!(
        source_kind,
        V3ErrorSourceKind::RuntimeFailure | V3ErrorSourceKind::SuccessControl
    ) {
        panic!("RouteCodex internal failures must use an internal error code, not an external link")
    }
}

pub fn build_v3_error_02_classified_from_v3_error_01(
    source: V3Error01SourceRaised,
) -> V3Error02Classified {
    if source.internal_error.is_some() {
        validate_internal_error_source_kind(&source.source_kind);
    }
    if source.external_error.is_some() {
        validate_external_error_source_kind(&source.source_kind);
    }
    let recoverable_response_processing = is_v3_recoverable_response_processing_source(&source);
    let (class, terminal_state) = match source.source_kind {
        V3ErrorSourceKind::InvalidRequest
        | V3ErrorSourceKind::RequestConflict
        | V3ErrorSourceKind::UnsupportedMediaType
        | V3ErrorSourceKind::PayloadTooLarge
        | V3ErrorSourceKind::MethodNotAllowed
        | V3ErrorSourceKind::PathNotFound => ("client_input", "already_terminal"),
        V3ErrorSourceKind::PendingEndpoint => ("pending_endpoint", "already_terminal"),
        V3ErrorSourceKind::ProviderFailure => {
            ("provider_failure", "non_terminal_if_candidates_remain")
        }
        V3ErrorSourceKind::ProviderCompatPayloadBoundaryViolation => (
            "provider_compat_payload_boundary_violation",
            "already_terminal",
        ),
        V3ErrorSourceKind::TargetPoolExhausted => ("target_pool_exhausted", "already_terminal"),
        V3ErrorSourceKind::RuntimeFailure if recoverable_response_processing => {
            ("runtime_failure", "non_terminal_if_candidates_remain")
        }
        V3ErrorSourceKind::RuntimeFailure => ("runtime_failure", "already_terminal"),
        V3ErrorSourceKind::ClientDisconnect => ("client_disconnect", "already_terminal"),
        V3ErrorSourceKind::SuccessControl => ("success_control_violation", "already_terminal"),
    };
    V3Error02Classified {
        source,
        class,
        terminal_state,
        provider_global_cooldown_ms: None,
        provider_global_semantic_signature: None,
    }
}

pub fn build_v3_error_02_classified_from_v3_error_01_with_provider_global_policy(
    source: V3Error01SourceRaised,
    cooldown_ms: Option<u64>,
    semantic_signature: String,
) -> V3Error02Classified {
    let mut classified = build_v3_error_02_classified_from_v3_error_01(source);
    classified.provider_global_cooldown_ms = cooldown_ms;
    classified.provider_global_semantic_signature = Some(semantic_signature);
    classified
}

/// 历史瞬态分类保留用于兼容旧诊断字段；provider failure production path
/// 不再据此 retry_same，SSE/transport failure 统一计入 provider health 并切换候选。
///
/// - SSE 流内阶段：ProviderFailure 一律视为瞬态（HTTP 2xx 后响应体/流内失败，
///   含裸 error 事件、response.failed/incomplete、空包、首事件超时、
///   malformed SSE、body 读取错误等）。
/// - transport 阶段：仅挂起（响应头等待超时，code=`provider_response_header_timeout`）
///   视为瞬态；其余 transport 错误（连接失败等）保持计 health 的原策略。
pub fn is_v3_retryable_transient_source(source: &V3Error01SourceRaised) -> bool {
    let _ = source;
    false
}

/// Returns whether provider request/response processing carries an exact
/// registered internal code that may recover by excluding the failed attempt
/// and reselecting a later eligible candidate. The diagnostic reason string is
/// never sufficient.
pub fn is_v3_recoverable_response_processing_source(source: &V3Error01SourceRaised) -> bool {
    source.source_kind == V3ErrorSourceKind::RuntimeFailure
        && [
            V3InternalErrorCode::V3Provider12ResponsesWirePayload,
            V3InternalErrorCode::V3Transport13ResponsesHttpRequest,
            V3InternalErrorCode::V3ProviderResp14Raw,
            V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup,
            V3InternalErrorCode::V3DirectResp15ClientPayloadReady,
            V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup,
            V3InternalErrorCode::V3HubRelayResp03Processing,
            V3InternalErrorCode::V3RelayClientFrameProcessing,
        ]
        .iter()
        .any(|code| {
            let expected = code.registry_entry();
            matches!(
            source.internal_error.as_ref(),
            Some(error)
                if error.internal_code == expected.code
                    && error.lane == expected.lane
                    && error.node_id == expected.node_id
            )
        })
}

/// Returns whether a provider failure is health-neutral and eligible for the
/// transient same-provider retry budget at the given pipeline stage.
pub fn is_v3_retryable_transient_stage_code(source_stage: &str, code: &str) -> bool {
    match source_stage {
        // direct 与 relay 两套阶段命名都覆盖。该阶段的 ProviderFailure 含两类：
        // - HTTP 状态错误（code=`provider_http_*`）：真实 provider 故障，计 health；
        // - 2xx 响应内容/流内失败（裸 error 事件、response.failed/incomplete、
        //   空包、首事件超时、malformed SSE、body/JSON 解码失败、SSE 事件内
        //   动态错误码等）：provider 内部瞬态问题，health-neutral 重试。
        "V3ProviderResp14Raw" | "V3ProviderRespInbound01Raw" => !code.starts_with("provider_http_"),
        // transport 阶段仅挂起（响应头等待超时，专属 code）为瞬态。
        "V3Transport13ResponsesHttpRequest" | "V3ProviderReqOutbound09TransportRequest" => {
            code == V3_TRANSIENT_TRANSPORT_HANG_CODE
        }
        _ => false,
    }
}

pub const V3_TRANSIENT_TRANSPORT_HANG_CODE: &str = "provider_response_header_timeout";

/// Canonical prefix for a provider response-header timeout. Direct and relay
/// policies classify any transport error carrying this reason prefix as the
/// health-neutral transient transport hang instead of an ordinary provider
/// transport failure.
pub const V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX: &str =
    "provider did not return response headers within configured SSE first-frame timeout";

/// Returns whether a provider transport reason denotes the canonical
/// response-header wait timeout shared by direct and relay failure policies.
pub fn is_v3_provider_response_header_timeout_reason(reason: &str) -> bool {
    reason.starts_with(V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX)
}

pub fn build_v3_error_03_target_local_action_from_v3_error_02(
    classified: V3Error02Classified,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
) -> V3Error03TargetLocalAction {
    let provider_failure = matches!(
        classified.source.source_kind,
        V3ErrorSourceKind::ProviderFailure
    );
    let recoverable_response_processing =
        is_v3_recoverable_response_processing_source(&classified.source);
    let client_disconnect = matches!(
        classified.source.source_kind,
        V3ErrorSourceKind::ClientDisconnect
    );
    let retry_eligible =
        (provider_failure || recoverable_response_processing) && candidates_remaining > 0;
    // Provider failures, including SSE/transport failures, affect provider health.
    let health_affecting = provider_failure && !matches!(scope, V3ErrorActionScope::None);
    let exhaustion_effect = if retry_eligible {
        "target_local_reselect"
    } else if client_disconnect {
        "health_neutral_client_disconnect"
    } else if candidates_remaining == 0 {
        "target_pool_exhausted"
    } else {
        "project_client_error"
    };
    V3Error03TargetLocalAction {
        action: V3ErrorActionPlan {
            scope,
            reason: classified.source.code.clone(),
            // Error03 is deliberately parameter-free at this crate boundary;
            // cooldown duration is supplied by the compiled disposition path
            // at the runtime health owner.
            duration_ms: None,
            retry_eligible,
            health_affecting,
            exhaustion_effect: exhaustion_effect.to_string(),
        },
        classified,
    }
}

pub fn build_v3_error_04_target_exhaustion_decision_with_provider_availability(
    local_action: V3Error03TargetLocalAction,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
) -> V3Error04TargetExhaustionDecision {
    build_v3_error_04_target_exhaustion_decision_with_target_recovery(
        local_action,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        false,
    )
}

pub fn build_v3_error_04_target_exhaustion_decision_with_target_recovery(
    local_action: V3Error03TargetLocalAction,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    target_recovery_pending: bool,
) -> V3Error04TargetExhaustionDecision {
    let provider_failure = matches!(
        local_action.classified.source.source_kind,
        V3ErrorSourceKind::ProviderFailure
    );
    let recoverable_response_processing =
        is_v3_recoverable_response_processing_source(&local_action.classified.source);
    let target_exhausted = if provider_failure || recoverable_response_processing {
        route_pool_remaining_after_exclusion == 0
            && !target_recovery_pending
            && !default_pool_available
            && !(same_provider_retry_available
                && local_action
                    .classified
                    .source
                    .external_error
                    .as_ref()
                    .and_then(|error| error.status)
                    == Some(429))
    } else {
        matches!(
            local_action.classified.source.source_kind,
            V3ErrorSourceKind::PendingEndpoint
                | V3ErrorSourceKind::InvalidRequest
                | V3ErrorSourceKind::RequestConflict
                | V3ErrorSourceKind::UnsupportedMediaType
                | V3ErrorSourceKind::PayloadTooLarge
                | V3ErrorSourceKind::MethodNotAllowed
                | V3ErrorSourceKind::PathNotFound
                | V3ErrorSourceKind::TargetPoolExhausted
                | V3ErrorSourceKind::RuntimeFailure
                | V3ErrorSourceKind::ClientDisconnect
                | V3ErrorSourceKind::SuccessControl
        )
    };
    V3Error04TargetExhaustionDecision {
        local_action,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        target_recovery_pending,
        target_exhausted,
    }
}

pub fn build_v3_error_05_execution_decision_from_v3_error_04(
    exhaustion: V3Error04TargetExhaustionDecision,
    recovery: Option<V3Error05RecoveryAdmissionWitness>,
) -> V3Error05ExecutionDecision {
    let recoverable_response_processing =
        is_v3_recoverable_response_processing_source(&exhaustion.local_action.classified.source);
    let alternatives_available =
        exhaustion.route_pool_remaining_after_exclusion > 0 || exhaustion.default_pool_available;
    let action = match exhaustion.local_action.classified.source.source_kind {
        V3ErrorSourceKind::ClientDisconnect => V3Error05ExecutionAction::ClientDisconnected,
        V3ErrorSourceKind::ProviderFailure if exhaustion.target_recovery_pending => {
            V3Error05ExecutionAction::ReevaluateTarget
        }
        V3ErrorSourceKind::RuntimeFailure
            if recoverable_response_processing && exhaustion.target_recovery_pending =>
        {
            V3Error05ExecutionAction::ReevaluateTarget
        }
        V3ErrorSourceKind::ProviderFailure
            if exhaustion.same_provider_retry_available
                && exhaustion
                    .local_action
                    .classified
                    .source
                    .external_error
                    .as_ref()
                    .and_then(|error| error.status)
                    == Some(429) =>
        {
            V3Error05ExecutionAction::WaitThenRetrySame {
                recovery: recovery.expect("429 retry requires global recovery admission"),
            }
        }
        V3ErrorSourceKind::ProviderFailure if alternatives_available => {
            V3Error05ExecutionAction::Reselect
        }
        V3ErrorSourceKind::ProviderFailure => V3Error05ExecutionAction::ProjectTerminal,
        V3ErrorSourceKind::RuntimeFailure
            if recoverable_response_processing && alternatives_available =>
        {
            V3Error05ExecutionAction::Reselect
        }
        V3ErrorSourceKind::RuntimeFailure if recoverable_response_processing => {
            V3Error05ExecutionAction::ProjectTerminal
        }
        _ => V3Error05ExecutionAction::RejectNonProviderError,
    };
    V3Error05ExecutionDecision { exhaustion, action }
}

pub fn is_v3_provider_pool_exhausted(exhaustion: &V3Error04TargetExhaustionDecision) -> bool {
    exhaustion.target_exhausted
        && matches!(
            exhaustion.local_action.classified.source.source_kind,
            V3ErrorSourceKind::ProviderFailure | V3ErrorSourceKind::TargetPoolExhausted
        )
}

pub fn build_v3_error_06_client_projected_from_v3_error_05(
    terminal: V3Error05TerminalDecision,
) -> V3Error06ClientProjected {
    let execution = terminal.into_execution();
    let error_class = execution.exhaustion.local_action.classified.class;
    let source = &execution.exhaustion.local_action.classified.source;
    let provider_pool_exhausted = is_v3_provider_pool_exhausted(&execution.exhaustion);
    let error_detail = if provider_pool_exhausted
        && source.source_kind == V3ErrorSourceKind::TargetPoolExhausted
    {
        source.message.clone()
    } else {
        client_error_message(source)
    };
    let status = if provider_pool_exhausted {
        502
    } else {
        match source.source_kind {
            V3ErrorSourceKind::InvalidRequest => 400,
            V3ErrorSourceKind::RequestConflict => 409,
            V3ErrorSourceKind::UnsupportedMediaType => 415,
            V3ErrorSourceKind::PayloadTooLarge => 413,
            V3ErrorSourceKind::MethodNotAllowed => 405,
            V3ErrorSourceKind::PathNotFound => 404,
            V3ErrorSourceKind::PendingEndpoint => 501,
            V3ErrorSourceKind::ProviderFailure => 502,
            V3ErrorSourceKind::ProviderCompatPayloadBoundaryViolation => 400,
            V3ErrorSourceKind::TargetPoolExhausted => 503,
            V3ErrorSourceKind::RuntimeFailure => internal_client_status(source),
            V3ErrorSourceKind::ClientDisconnect => 499,
            V3ErrorSourceKind::SuccessControl => 500,
        }
    };
    let health_action = execution
        .exhaustion
        .local_action
        .action
        .health_affecting
        .then(|| execution.exhaustion.local_action.action.clone());
    let public_code = if provider_pool_exhausted {
        "network_error"
    } else {
        source.code.as_str()
    };
    let public_message = if provider_pool_exhausted {
        "network error".to_owned()
    } else {
        client_error_message(source)
    };
    let error = serde_json::json!({
        "code": public_code,
        "message": public_message,
    });
    let body = routecodex_v3_debug::project_debug_value_verbatim(
        &routecodex_v3_debug::V3RedactionPolicy,
        serde_json::json!({ "error": error }),
    );
    V3Error06ClientProjected {
        status,
        body,
        chain: V3_ERROR_CHAIN_NODE_IDS,
        pool_exhausted: provider_pool_exhausted,
        error_class,
        error_detail,
        health_action,
        diagnostic_source: source.clone(),
    }
}

pub const V3_ERROR_CHAIN_NODE_IDS: [&str; 6] = [
    "V3Error01SourceRaised",
    "V3Error02Classified",
    "V3Error03TargetLocalAction",
    "V3Error04TargetExhaustionDecision",
    "V3Error05ExecutionDecision",
    "V3Error06ClientProjected",
];

#[derive(Debug, Clone)]
pub struct V3ErrorHandlingCenterInput {
    pub source: V3Error01SourceRaised,
    pub action_scope: V3ErrorActionScope,
    pub candidates_remaining: usize,
    pub source_status: Option<u16>,
}

pub struct V3ErrorHandlingCenter;

impl V3ErrorHandlingCenter {
    /// Classify the current provider terminal while keeping raw evidence
    /// separate from the client-projection qualification.
    pub fn provider_terminal_disposition_for_source(
        source: &V3Error01SourceRaised,
        target_exhausted: bool,
        witness: Option<V3ExternalHttpWitness>,
    ) -> V3ProviderTerminalDisposition {
        let Some(witness) = witness else {
            return V3ProviderTerminalDisposition::NoResponse;
        };
        let current_provider_status = source
            .external_error
            .as_deref()
            .and_then(V3ExternalErrorLink::provider_http_status);
        if target_exhausted
            && source.source_kind == V3ErrorSourceKind::ProviderFailure
            && current_provider_status == Some(witness.status)
            && witness.status >= 400
            && witness.body_read_failure.is_none()
        {
            V3ProviderTerminalDisposition::ProjectExternalHttp(witness)
        } else {
            V3ProviderTerminalDisposition::ExternalHttp(witness)
        }
    }

    pub fn provider_terminal_disposition(
        terminal: V3Error05TerminalDecision,
        witness: Option<V3ExternalHttpWitness>,
    ) -> V3ProviderTerminalDisposition {
        let target_exhausted = is_v3_provider_pool_exhausted(&terminal.execution().exhaustion);
        Self::provider_terminal_disposition_for_source(
            &terminal
                .execution()
                .exhaustion
                .local_action
                .classified
                .source,
            target_exhausted,
            witness,
        )
    }

    pub fn project_terminal_decision(
        terminal: V3Error05TerminalDecision,
    ) -> V3Error06ClientProjected {
        build_v3_error_06_client_projected_from_v3_error_05(terminal)
    }

    pub fn project_terminal(decision: V3Error05ExecutionDecision) -> V3Error06ClientProjected {
        let terminal = decision.try_into_terminal().unwrap_or_else(|decision| {
            panic!(
                "nonterminal {:?} Error05 cannot enter V3Error06ClientProjected",
                decision.action
            )
        });
        Self::project_terminal_decision(terminal)
    }

    pub fn decide_provider(
        input: V3ErrorHandlingCenterInput,
        default_pool_available: bool,
        same_provider_retry_available: bool,
        recovery: Option<V3Error05RecoveryAdmissionWitness>,
    ) -> V3Error05ExecutionDecision {
        let classified = build_v3_error_02_classified_from_v3_error_01(input.source);
        let action = build_v3_error_03_target_local_action_from_v3_error_02(
            classified,
            input.action_scope,
            input.candidates_remaining,
        );
        let exhaustion = build_v3_error_04_target_exhaustion_decision_with_provider_availability(
            action,
            input.candidates_remaining,
            default_pool_available,
            same_provider_retry_available,
        );
        build_v3_error_05_execution_decision_from_v3_error_04(exhaustion, recovery)
    }

    pub fn handle(input: V3ErrorHandlingCenterInput) -> V3Error06ClientProjected {
        assert!(
            input.source.source_kind != V3ErrorSourceKind::ProviderFailure,
            "provider failure projection requires caller-owned route/default availability proof"
        );
        let source_status = input.source_status;
        let internal_runtime_failure =
            input.source.source_kind == V3ErrorSourceKind::RuntimeFailure;
        let target_pool_exhausted =
            input.source.source_kind == V3ErrorSourceKind::TargetPoolExhausted;
        let execution = Self::decide_provider(input, false, false, None);
        let mut projected = Self::project_terminal(execution);
        let linked_status = projected
            .body
            .pointer("/error/external_error/status")
            .and_then(serde_json::Value::as_u64)
            .and_then(|status| u16::try_from(status).ok())
            .filter(|status| *status >= 400);
        if !internal_runtime_failure && !target_pool_exhausted {
            if let Some(status) = source_status
                .filter(|status| *status >= 400)
                .or(linked_status)
            {
                projected.status = status;
            }
        }
        debug_assert!(
            projected.status >= 400,
            "V3 ErrorHandlingCenter must never project an error as HTTP success"
        );
        projected
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HttpBoundaryErrorKind {
    MalformedJson,
    RequestInFlight,
    ContentTypeRequired,
    ContentTypeUnsupported,
    BodyTooLarge,
    MethodNotAllowed,
    PathNotFound,
    EndpointNotEnabled,
    WebSocketUpgradeRequired,
    WebSocketBetaRequired,
}

pub const fn v3_http_boundary_error_spec(
    kind: V3HttpBoundaryErrorKind,
) -> (V3ErrorSourceKind, &'static str, &'static str) {
    let (source_kind, code) = match kind {
        V3HttpBoundaryErrorKind::MalformedJson => {
            (V3ErrorSourceKind::InvalidRequest, "malformed_json")
        }
        V3HttpBoundaryErrorKind::RequestInFlight => {
            (V3ErrorSourceKind::RequestConflict, "request_in_flight")
        }
        V3HttpBoundaryErrorKind::ContentTypeRequired => (
            V3ErrorSourceKind::UnsupportedMediaType,
            "content_type_required",
        ),
        V3HttpBoundaryErrorKind::ContentTypeUnsupported => (
            V3ErrorSourceKind::UnsupportedMediaType,
            "content_type_unsupported",
        ),
        V3HttpBoundaryErrorKind::BodyTooLarge => {
            (V3ErrorSourceKind::PayloadTooLarge, "body_too_large")
        }
        V3HttpBoundaryErrorKind::MethodNotAllowed => {
            (V3ErrorSourceKind::MethodNotAllowed, "method_not_allowed")
        }
        V3HttpBoundaryErrorKind::PathNotFound => {
            (V3ErrorSourceKind::PathNotFound, "path_not_found")
        }
        V3HttpBoundaryErrorKind::EndpointNotEnabled => {
            (V3ErrorSourceKind::PendingEndpoint, "endpoint_not_enabled")
        }
        V3HttpBoundaryErrorKind::WebSocketUpgradeRequired => (
            V3ErrorSourceKind::InvalidRequest,
            "websocket_upgrade_required",
        ),
        V3HttpBoundaryErrorKind::WebSocketBetaRequired => {
            (V3ErrorSourceKind::InvalidRequest, "websocket_beta_required")
        }
    };
    (source_kind, "V3Server03HttpRequestRaw", code)
}

fn project_v3_server_boundary_error(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    detail: impl Into<String>,
    status: u16,
) -> V3Error06ClientProjected {
    let source = build_v3_error_01_source_raised(source_kind, source_stage, code, detail);
    V3ErrorHandlingCenter::handle(V3ErrorHandlingCenterInput {
        source,
        action_scope: V3ErrorActionScope::None,
        candidates_remaining: 0,
        source_status: Some(status),
    })
}

pub fn project_v3_server_invalid_request(
    source_stage: &'static str,
    code: impl Into<String>,
    detail: impl Into<String>,
    status: u16,
) -> V3Error06ClientProjected {
    project_v3_server_boundary_error(
        V3ErrorSourceKind::InvalidRequest,
        source_stage,
        code,
        detail,
        status,
    )
}

pub fn project_v3_server_runtime_failure(
    source_stage: &'static str,
    code: impl Into<String>,
    detail: impl Into<String>,
    status: u16,
) -> V3Error06ClientProjected {
    project_v3_server_boundary_error(
        V3ErrorSourceKind::RuntimeFailure,
        source_stage,
        code,
        detail,
        status,
    )
}

pub fn v3_server_websocket_error_spec(
    code: &'static str,
) -> (V3ErrorSourceKind, &'static str, u16) {
    if code == "invalid_client_event" {
        return (
            V3ErrorSourceKind::InvalidRequest,
            "V3ServerRespOutbound06ClientFrame",
            400,
        );
    }
    (
        V3ErrorSourceKind::RuntimeFailure,
        "V3ServerRespOutbound06ClientFrame",
        500,
    )
}

pub fn raise_v3_sse_provider_failure(
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3Error01SourceRaised {
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        code,
        message,
    )
}

pub fn raise_v3_sse_runtime_failure(
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3Error01SourceRaised {
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        source_stage,
        code,
        message,
    )
}

pub fn raise_v3_sse_client_disconnect() -> V3Error01SourceRaised {
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected before provider SSE stream completed",
    )
}

pub fn is_v3_client_disconnect_source(source: &V3Error01SourceRaised) -> bool {
    matches!(source.source_kind, V3ErrorSourceKind::ClientDisconnect)
}

/// A provider becoming unavailable after the client SSE response has been
/// committed is recoverable by the caller: close the stream at EOF so the
/// caller can replay the same entry. Internal response failures remain
/// explicit 599 terminals at the server boundary.
pub fn is_v3_sse_recoverable_disconnect_source(source: &V3Error01SourceRaised) -> bool {
    matches!(
        crate::sse_disposition::v3_sse_post_commit_disposition(source),
        crate::sse_disposition::V3SsePostCommitDisposition::CloseEof
    )
}

pub fn project_v3_post_commit_sse_source(
    source: V3Error01SourceRaised,
    status: u16,
) -> V3Error06ClientProjected {
    let projected_status = status;
    if matches!(source.source_kind, V3ErrorSourceKind::ProviderFailure) {
        // 例外证明：post-commit 阶段 SSE 事件已向客户端提交（200 + 已流出的
        // 帧），物理上无法 reroute/reselect；此处硬编码 0/false/false 走完整
        // Error01-06 链用于 post-commit console 观测与标准协议 error closeout；
        // 不允许把原始 Rust/Hyper body error 直接暴露给客户端。
        let classified = build_v3_error_02_classified_from_v3_error_01(source);
        let action = build_v3_error_03_target_local_action_from_v3_error_02(
            classified,
            V3ErrorActionScope::None,
            0,
        );
        let exhaustion = build_v3_error_04_target_exhaustion_decision_with_provider_availability(
            action, 0, false, false,
        );
        let decision = build_v3_error_05_execution_decision_from_v3_error_04(exhaustion, None);
        let terminal = decision
            .try_into_terminal()
            .expect("post-commit provider SSE source must project terminal Error05");
        let mut projected = V3ErrorHandlingCenter::project_terminal_decision(terminal);
        projected.status = projected_status;
        projected
    } else {
        let mut projected = V3ErrorHandlingCenter::handle(V3ErrorHandlingCenterInput {
            source,
            action_scope: V3ErrorActionScope::None,
            candidates_remaining: 0,
            source_status: Some(status),
        });
        projected.status = projected_status;
        projected
    }
}

pub fn project_v3_pending_endpoint_error(
    event: V3Debug01NodeEventRegistered,
) -> V3Error06ClientProjected {
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::PendingEndpoint,
        "V3Server03HttpRequestRaw",
        "not_implemented",
        format!(
            "V3 endpoint node is registered but not implemented: {} {} on {}",
            event.method, event.path, event.server_id
        ),
    );
    let mut projected = V3ErrorHandlingCenter::handle(V3ErrorHandlingCenterInput {
        source,
        action_scope: V3ErrorActionScope::None,
        candidates_remaining: 0,
        source_status: None,
    });
    projected.body["error"]["server_id"] = serde_json::Value::String(event.server_id);
    projected.body["error"]["method"] = serde_json::Value::String(event.method);
    projected.body["error"]["path"] = serde_json::Value::String(event.path);
    projected.body["error"]["debug_node"] = serde_json::Value::String(event.node_id.to_string());
    projected
}

mod active_keys;
pub use active_keys::{
    classify_v3_active_key_failure, is_v3_account_rotation_failure,
    normalize_v3_active_key_failure_source, plan_v3_active_key_recovery, V3ActiveKeyFailureClass,
    V3ActiveKeyRecoveryAction,
};
mod sse_disposition;
/// Consecutive real failures required by the shared recoverable provider
/// health policy.
pub const V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD: u32 = 10;

/// Fixed minimum exclusion committed by the shared provider health policy.
pub const V3_PROVIDER_HEALTH_COOLDOWN_MS: u64 = 60 * 60_000;

mod subscription;
#[cfg(test)]
mod tests;

pub use sse_disposition::{v3_sse_post_commit_disposition, V3SsePostCommitDisposition};
pub use subscription::{
    build_v3_provider_failure_action_from_v3_error_02, build_v3_provider_global_error_fingerprint,
    build_v3_provider_global_error_fingerprint_from_classified,
    build_v3_provider_global_failure_policy, v3_irrecoverable_provider_http_body_code,
    V3ProviderErrorFingerprint, V3ProviderFailureAction, V3ProviderHealthScope,
    V3ProviderRecoveryKind,
};

/// Provider compat payload boundary violation: provider request or response
/// payload carried a top-level RouteCodex control-like field (`semantics`,
/// `processed`, `processingMetadata`). This is the typed source classification
/// registered at the unique V3 error owner; the compat edge is the unique
/// source, and the typed Error01-06 chain is the unique projection.
pub const V3_PROVIDER_COMPAT_PAYLOAD_BOUNDARY_VIOLATION_CODE: &str =
    "provider_compat_payload_boundary_violation";

pub fn raise_v3_provider_compat_payload_boundary_violation(
    source_stage: &'static str,
    field: &'static str,
    reason: impl Into<String>,
) -> V3Error01SourceRaised {
    let message = format!(
        "{} field={} detail={}",
        V3_PROVIDER_COMPAT_PAYLOAD_BOUNDARY_VIOLATION_CODE,
        field,
        reason.into()
    );
    build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        source_stage,
        V3_PROVIDER_COMPAT_PAYLOAD_BOUNDARY_VIOLATION_CODE,
        message,
        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
    )
}
