use super::persistence::V3WebuiObservability;
use super::types::*;
// feature_id: v3.webui_request_observability
// Typed request-observability projection owner (contract-as-code).
// This is a typed side-channel projection host: it merges lifecycle events
// from existing V3 runtime observability sources into one row per request and
// appends that row to the per-listener JSONL store. Admin reads the same store
// directly; there is no loopback snapshot/event transport.
//
// P0 boundary: NO control semantics enter business payload, and the projection
// does not own routing/retry/provider-health/error-policy truth. It only
// projects already-typed observability data. Store IO errors remain explicit
// and are never recovered into success.

use serde_json::Value;

/// The transport-cancel path holds a typed Error01 `ClientDisconnect` source
/// but no `V3Error06ClientProjected`. This source names that actual fact instead
/// of claiming Error06 exposure or describing only its absence.
pub(crate) const V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT: &str = "error01_client_disconnect";

/// Unique request key: `<port>:<requestId>`.
pub(crate) fn build_v3_obs_request_key(port: u16, request_id: &str) -> String {
    format!("{port}:{request_id}")
}

/// Single server-side ingress for the typed request-observability projection.
/// Console/runtime/Error06 callers must not call V3WebuiObservability methods directly.
pub(crate) fn record_v3_observability_event(
    observability: &V3WebuiObservability,
    event_type: V3ObsEventType,
    request_key: &str,
    scope: V3ObsScope,
    meta: V3ObsRequestMeta,
    runtime_observability: &crate::V3RuntimeObservability,
) -> Result<u64, String> {
    observability.record_observed(event_type, request_key, scope, meta, runtime_observability)
}

/// Record the terminal Error06 projection for the WebUI request ledger.
/// This is the single error-to-WebUI projection owner; callers provide only
/// the already-projected client status/body plus the typed Error06 truth their
/// lane exposes (`V3ObsErrorProjection`). Nothing is re-classified here.
pub(crate) fn record_v3_webui_error_projection(
    observability: &V3WebuiObservability,
    port: u16,
    request_id: &str,
    endpoint: &str,
    entry_protocol: &str,
    project_path: Option<&str>,
    session: Option<&str>,
    status: u16,
    body: Option<&Value>,
    typed: V3ObsErrorProjection<'_>,
) -> Result<u64, String> {
    // `provider_status` and `error_category` come from the typed terminal facts,
    // never from the client-facing projected status. A NoResponse terminal
    // (body decode/operation timeout, transport break, client cancel) has no
    // upstream HTTP status; only a real upstream witness (or a typed external
    // error status) may set `provider_status`.
    let terminal_provider_status =
        typed
            .terminal_disposition
            .and_then(|disposition| match disposition {
                routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness) => {
                    Some(witness.status())
                }
                routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(
                    witness,
                ) => Some(witness.status()),
                routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse => None,
            });
    let external_error_status = typed
        .diagnostic_source
        .and_then(|source| source.external_error.as_ref())
        .and_then(|external| external.status);
    // Lanes that expose no typed terminal facts keep the legacy projection:
    // the already-projected client status stands in for `provider_status`. Only
    // a lane that carries a typed provider terminal may report `None`.
    let provider_status =
        if typed.terminal_disposition.is_some() || typed.diagnostic_source.is_some() {
            terminal_provider_status.or(external_error_status)
        } else {
            Some(status)
        };
    let event_code = typed
        .terminal_disposition
        .and_then(|terminal| terminal.application_event_code());
    let typed_http200_body_failure = typed.diagnostic_source.filter(|source| {
        source.code == "provider_response_body_error"
            && source
                .external_error
                .as_ref()
                .and_then(|external| external.status)
                .is_some_and(|status| (200..300).contains(&status))
    });
    let typed_network_collapsed = typed.diagnostic_source.filter(|source| {
        super::provider_terminal_source_is_observable(source)
            && source.code != "network_error"
            && body
                .and_then(|value| value.pointer("/error/code"))
                .and_then(Value::as_str)
                == Some("network_error")
    });
    let terminal_cause = typed
        .diagnostic_source
        .map(super::provider_terminal_cause)
        .filter(|cause| *cause != super::V3ProviderTerminalCause::Other);
    let (error_category, error_detail) = match (
        event_code,
        typed_http200_body_failure,
        typed_network_collapsed,
    ) {
        (Some(code), _, _) => (
            code.to_owned(),
            typed
                .diagnostic_source
                .map_or_else(|| code.to_owned(), |source| source.message.clone()),
        ),
        (None, Some(source), _) => (source.code.clone(), source.message.clone()),
        (None, None, Some(source)) => (source.code.clone(), source.message.clone()),
        (None, None, None) => match (body, typed.terminal_disposition) {
            // A real upstream error HTTP status owns the terminal category even
            // when the internal Error06 projection also carries a proxy status.
            (
                _,
                Some(routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness)),
            ) if witness.status() >= 400 => (
                format!("http_{}", witness.status()),
                format!("HTTP status {}", witness.status()),
            ),
            (
                _,
                Some(routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(
                    witness,
                )),
            ) if witness.status() >= 400 => (
                format!("provider_http_{}", witness.status()),
                format!("HTTP status {}", witness.status()),
            ),
            (Some(body), _) => crate::v3_error_body_code_message(body),
            (None, typed_terminal) => match (typed.diagnostic_source, typed_terminal) {
                // NoResponse (timeout, transport break, client cancel) or a 2xx
                // provider head that failed later: the typed source names the
                // cause.
                (Some(source), _) => (source.code.clone(), source.message.clone()),
                (
                    None,
                    Some(routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness)),
                ) => (
                    format!("http_{}", witness.status()),
                    format!("HTTP status {}", witness.status()),
                ),
                (
                    None,
                    Some(routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(
                        witness,
                    )),
                ) => (
                    format!("provider_http_{}", witness.status()),
                    format!("HTTP status {}", witness.status()),
                ),
                (None, _) => (format!("http_{status}"), format!("HTTP status {status}")),
            },
        },
    };
    let client_disconnect = typed.diagnostic_source.is_some_and(|source| {
        source.source_kind == routecodex_v3_error::V3ErrorSourceKind::ClientDisconnect
    });
    let request_key = build_v3_obs_request_key(port, request_id);
    let scope = V3ObsScope {
        port,
        workdir: project_path.map(str::to_string),
        session: session.map(str::to_string),
    };
    let observed_error = V3ObsErrorTruth {
        source: typed
            .observed_source
            .unwrap_or(if typed.exposed {
                "error06_projection"
            } else {
                "error06_projection_not_exposed"
            })
            .to_string(),
        error_class: typed.error_class.map(str::to_string),
        chain: build_v3_obs_error_chain(typed.error_chain, typed.error_class, status),
        source_stage: typed
            .diagnostic_source
            .map(|source| source.source_stage.to_owned()),
        internal_code: typed
            .diagnostic_source
            .and_then(|source| source.internal_error.as_ref())
            .map(|internal| internal.internal_code.to_string()),
        external_error_kind: typed
            .diagnostic_source
            .and_then(|source| source.external_error.as_ref())
            .map(|external| format!("{:?}", external.kind).to_ascii_lowercase()),
        external_error_code: typed
            .diagnostic_source
            .and_then(|source| source.external_error.as_ref())
            .and_then(|external| external.code.clone()),
        external_error_status,
        upstream_request_id: typed.upstream_request_id.map(str::to_string).or_else(|| {
            typed
                .diagnostic_source
                .and_then(|source| source.external_error.as_ref())
                .and_then(|external| external.upstream_request_id.clone())
        }),
        health_action: match typed.health_action {
            Some(plan) => Some(v3_obs_health_action_from_plan(plan)?),
            None => None,
        },
        terminal_cause,
        ..Default::default()
    };
    let meta = V3ObsRequestMeta {
        request_id: request_id.to_string(),
        endpoint: endpoint.to_string(),
        entry_protocol: Some(entry_protocol.to_string()),
        execution_mode: typed.execution_mode.map(str::to_string),
        provider_status,
        terminal_typed_status_cleared: typed.terminal_typed_status_cleared
            || matches!(
                typed.terminal_disposition,
                Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse)
            ),
        response_status: Some("error".to_string()),
        finish_reason: Some("error".to_string()),
        route: Some("-".to_string()),
        error_category: Some(error_category),
        error_detail: Some(error_detail),
        observed_error: Some(observed_error),
        ..Default::default()
    };
    record_v3_observability_event(
        observability,
        if client_disconnect {
            V3ObsEventType::Cancelled
        } else {
            V3ObsEventType::Failed
        },
        &request_key,
        scope,
        meta,
        &crate::V3RuntimeObservability::default(),
    )
}

/// `true` when this lane ran the typed Error path in-process and therefore holds
/// the typed `V3Error06ClientProjected`: the direct lane, stamped by
/// `build_v3_direct_runtime_observability`.
///
/// The relay lane genuinely cannot carry the typed projection (`plan §9.4`
/// boundary A), so only a lane that does *not* hold it may record the explicit
/// `error06_projection_not_exposed` absence marker. An unknown or empty mode
/// reports `false` so an unfamiliar lane keeps the marker rather than silently
/// losing its observed_error.
pub(crate) fn v3_obs_lane_holds_typed_error06(lane: &crate::V3RuntimeObservability) -> bool {
    lane.execution_mode == V3_OBS_EXECUTION_MODE_DIRECT
}

/// Execution mode string stamped by the direct runtime lane.
const V3_OBS_EXECUTION_MODE_DIRECT: &str = "direct";

/// Typed-error projection for the direct lane.
///
/// A direct `V3Server16HttpFrame` was projected from the typed
/// `V3Error06ClientProjected`, so a non-empty `error_chain` IS real typed truth:
/// the chain and the client status are forwarded verbatim. A frame without a
/// chain has no typed truth to expose, so it records the honest absence marker
/// instead of an empty chain that would read as "no error chain". `error_class`
/// and `health_action` are not carried by the frame, so they stay unobserved
/// here rather than being re-derived.
pub(crate) fn v3_obs_error_projection_for_direct_frame<'a>(
    error_chain: &'a [&'static str],
) -> V3ObsErrorProjection<'a> {
    V3ObsErrorProjection {
        exposed: !error_chain.is_empty(),
        error_chain,
        ..Default::default()
    }
}

pub(super) fn merge_v3_obs_request_meta(
    previous: V3ObsRequestMeta,
    incoming: V3ObsRequestMeta,
    incoming_establishes_completed_terminal: bool,
    established_result_is_success: bool,
) -> V3ObsRequestMeta {
    let route = incoming
        .route
        .filter(|value| !value.trim().is_empty() && value != "-")
        .or(previous.route);
    // The typed Error06 projection lane distinguishes "the current typed
    // terminal has no provider HTTP status" from "this event supplies no
    // provider-status update". Only the former clears the row's inherited
    // status: `record_v3_webui_error_projection` derives a typed NoResponse as
    // `provider_status: None` while also carrying a typed terminal/disposition
    // fact, so a later terminal on candidate B must not keep candidate A's real
    // 502. A legacy lane with no typed terminal facts keeps the existing
    // incoming-or-previous behavior. A row that already established success has
    // delivered its real provider status: a later post-commit failure may add
    // error truth but must not erase that status.
    let provider_status =
        if established_result_is_success && !incoming_establishes_completed_terminal {
            previous.provider_status
        } else if incoming.terminal_typed_status_cleared && !established_result_is_success {
            None
        } else {
            incoming.provider_status.or(previous.provider_status)
        };
    let (finish_reason, error_category, error_detail, observed_error) =
        if incoming_establishes_completed_terminal {
            (
                incoming.finish_reason,
                incoming.error_category,
                incoming.error_detail,
                incoming.observed_error,
            )
        } else if established_result_is_success {
            (
                previous.finish_reason,
                incoming.error_category.or(previous.error_category),
                incoming.error_detail.or(previous.error_detail),
                merge_v3_obs_error_truth(previous.observed_error, incoming.observed_error),
            )
        } else {
            (
                incoming.finish_reason.or(previous.finish_reason),
                incoming.error_category.or(previous.error_category),
                incoming.error_detail.or(previous.error_detail),
                merge_v3_obs_error_truth(previous.observed_error, incoming.observed_error),
            )
        };
    V3ObsRequestMeta {
        request_id: if incoming.request_id.is_empty() {
            previous.request_id
        } else {
            incoming.request_id
        },
        endpoint: if incoming.endpoint.is_empty() {
            previous.endpoint
        } else {
            incoming.endpoint
        },
        model: incoming.model.or(previous.model),
        route,
        route_reason: incoming.route_reason.or(previous.route_reason),
        routing_group: incoming.routing_group.or(previous.routing_group),
        pool: incoming.pool.or(previous.pool),
        provider_id: incoming.provider_id.or(previous.provider_id),
        auth_alias: incoming.auth_alias.or(previous.auth_alias),
        provider_type: incoming.provider_type.or(previous.provider_type),
        wire_model: incoming.wire_model.or(previous.wire_model),
        provider: incoming.provider.or(previous.provider),
        entry_protocol: incoming.entry_protocol.or(previous.entry_protocol),
        execution_mode: incoming.execution_mode.or(previous.execution_mode),
        transport: incoming.transport.or(previous.transport),
        provider_status,
        response_status: if established_result_is_success
            && !incoming_establishes_completed_terminal
        {
            previous.response_status
        } else {
            incoming.response_status.or(previous.response_status)
        },
        finish_reason,
        error_category,
        error_detail,
        terminal_typed_status_cleared: incoming.terminal_typed_status_cleared
            || previous.terminal_typed_status_cleared,
        observed_error,
    }
}

enum ObsErrorChainCodeSource {
    None,
    ErrorClass,
    Status,
}

struct ObsErrorChainNodeSpec {
    node: &'static str,
    state: &'static str,
    code: ObsErrorChainCodeSource,
}

// @table:decisions object=ObsErrorChainNodeSpec module=webui-observability
const OBS_ERROR_CHAIN_NODE_SPECS: &[ObsErrorChainNodeSpec] = &[
    ObsErrorChainNodeSpec {
        node: "V3Error01SourceRaised",
        state: "raised",
        code: ObsErrorChainCodeSource::None,
    },
    ObsErrorChainNodeSpec {
        node: "V3Error02Classified",
        state: "classified",
        code: ObsErrorChainCodeSource::ErrorClass,
    },
    ObsErrorChainNodeSpec {
        node: "V3Error03TargetLocalAction",
        state: "action_planned",
        code: ObsErrorChainCodeSource::None,
    },
    ObsErrorChainNodeSpec {
        node: "V3Error04TargetExhaustionDecision",
        state: "exhaustion_decided",
        code: ObsErrorChainCodeSource::None,
    },
    ObsErrorChainNodeSpec {
        node: "V3Error05ExecutionDecision",
        state: "execution_decided",
        code: ObsErrorChainCodeSource::None,
    },
    ObsErrorChainNodeSpec {
        node: "V3Error06ClientProjected",
        state: "projected",
        code: ObsErrorChainCodeSource::Status,
    },
];

fn v3_obs_error_chain_node_spec(node: &str) -> Option<&'static ObsErrorChainNodeSpec> {
    routecodex_v3_config::table_fsm::select(OBS_ERROR_CHAIN_NODE_SPECS, |row| row.node == node)
}

fn v3_obs_error_chain_node_state(node: &str) -> &'static str {
    v3_obs_error_chain_node_spec(node).map_or("unknown", |spec| spec.state)
}

pub(crate) fn build_v3_obs_error_chain(
    chain: &[&'static str],
    error_class: Option<&str>,
    status: u16,
) -> Vec<V3ObsErrorChainNode> {
    chain
        .iter()
        .map(|node| {
            let code = match v3_obs_error_chain_node_spec(node).map(|spec| &spec.code) {
                Some(ObsErrorChainCodeSource::ErrorClass) => error_class.map(str::to_string),
                Some(ObsErrorChainCodeSource::Status) => Some(status.to_string()),
                Some(ObsErrorChainCodeSource::None) | None => None,
            };
            V3ObsErrorChainNode {
                node: (*node).to_string(),
                state: v3_obs_error_chain_node_state(node).to_string(),
                code,
            }
        })
        .collect()
}

/// Project `V3ErrorActionPlan` into the row's typed side-channel shape.
///
/// The error crate owns the action-plan wire form, so this reads the already
/// serialized plan back instead of matching its enum: the server stays purely
/// projective and never classifies or rebuilds an Error node.
fn v3_obs_health_action_from_plan(
    plan: &routecodex_v3_error::V3ErrorActionPlan,
) -> Result<V3ObsHealthAction, String> {
    let value = serde_json::to_value(plan)
        .map_err(|error| format!("encode V3ErrorActionPlan failed: {error}"))?;
    let scope = value
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let scope_target = ["provider_id", "auth_alias", "model_id"]
        .iter()
        .filter_map(|key| value.get(*key).and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(":");
    Ok(V3ObsHealthAction {
        scope,
        scope_target: (!scope_target.is_empty()).then_some(scope_target),
        reason: plan.reason.clone(),
        duration_ms: plan.duration_ms,
        retry_eligible: plan.retry_eligible,
        health_affecting: plan.health_affecting,
        exhaustion_effect: plan.exhaustion_effect.clone(),
    })
}

/// Precedence rank for `observed_error.source`.
///
/// `observed_error` has more than one writer (the provider-attempt snapshot, the
/// terminal Error06 projection, and the "typed truth not exposed on this lane"
/// marker), so the merge below needs one explicit monotonic rule instead of
/// "whoever arrives first wins". Higher rank wins; equal rank keeps the incoming
/// (fresher) observation:
///
/// * `""` — nothing observed yet.
/// * `provider_attempt_failure` — one provider attempt: diagnostic, not terminal.
/// * `error06_projection_not_exposed` — the terminal Error06 projection happened
///   but this lane cannot carry its typed form (relay lane, plan §9.4 boundary A).
///   This is a statement about the *carrier*, not about the request.
/// * `error01_client_disconnect` — the transport-cancel lane holds the typed
///   Error01 `ClientDisconnect` source but no `V3Error06ClientProjected`.
/// * `error06_projection` — the terminal typed `V3Error06ClientProjected`.
///
/// The ladder is what makes the merge order-independent: the absence marker can
/// never replace real typed truth whichever is merged first, and real typed truth
/// always replaces the marker. Add any new source here explicitly.
fn v3_obs_error_source_rank(source: &str) -> u8 {
    match source {
        "" => 0,
        "provider_attempt_failure" => 1,
        "error06_projection_not_exposed" => 2,
        V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT => 2,
        "error06_projection" => 3,
        // An unlisted source is a real observation of unknown provenance; rank it
        // at terminal level so the absence marker can never erase it silently.
        _ => 2,
    }
}

/// Merge two observed-at-attempt snapshots into the row's single `observed_error`.
///
/// This is the ONLY owner of `observed_error` precedence, and the rule is
/// monotonic and order-independent:
/// * `source` — the highest [`v3_obs_error_source_rank`] wins, so a genuinely
///   typed observation (`error06_projection` with a real chain) always beats the
///   `error06_projection_not_exposed` absence marker, in either arrival order;
/// * every other field — an incoming fact wins, and an absent incoming fact never
///   erases an observed one;
/// * `chain` — a non-empty chain always beats an empty one, so a later marker can
///   never clear a real chain and a later real chain always replaces a marker.
///   When both are non-empty the later (fresher) observation wins.
pub(super) fn merge_v3_obs_error_truth(
    previous: Option<V3ObsErrorTruth>,
    incoming: Option<V3ObsErrorTruth>,
) -> Option<V3ObsErrorTruth> {
    match (previous, incoming) {
        (None, None) => None,
        (Some(previous), None) => Some(previous),
        (None, Some(incoming)) => Some(incoming),
        (Some(previous), Some(incoming)) => {
            if previous.source == "provider_attempt_failure"
                && incoming.source == "provider_attempt_failure"
            {
                return Some(incoming);
            }
            Some(V3ObsErrorTruth {
                source: if v3_obs_error_source_rank(&incoming.source)
                    >= v3_obs_error_source_rank(&previous.source)
                {
                    incoming.source
                } else {
                    previous.source
                },
                error_class: incoming.error_class.or(previous.error_class),
                chain: if incoming.chain.is_empty() {
                    previous.chain
                } else {
                    incoming.chain
                },
                internal_code: incoming.internal_code.or(previous.internal_code),
                source_stage: incoming.source_stage.or(previous.source_stage),
                external_error_kind: incoming
                    .external_error_kind
                    .or(previous.external_error_kind),
                external_error_code: incoming
                    .external_error_code
                    .or(previous.external_error_code),
                external_error_status: incoming
                    .external_error_status
                    .or(previous.external_error_status),
                upstream_request_id: incoming
                    .upstream_request_id
                    .or(previous.upstream_request_id),
                health_action: incoming.health_action.or(previous.health_action),
                terminal_cause: incoming.terminal_cause.or(previous.terminal_cause),
                health_state: incoming.health_state.or(previous.health_state),
                action: incoming.action.or(previous.action),
                failure_count: incoming.failure_count.or(previous.failure_count),
                cooldown_until_ms: incoming.cooldown_until_ms.or(previous.cooldown_until_ms),
                next_provider_key: incoming.next_provider_key.or(previous.next_provider_key),
                wait_ms: incoming.wait_ms.or(previous.wait_ms),
                attempt_index: incoming.attempt_index.or(previous.attempt_index),
            })
        }
    }
}

pub(super) fn v3_runtime_usage_is_zero_issue(usage: &crate::V3RuntimeUsageSummary) -> bool {
    usage.input_tokens == Some(0) && usage.output_tokens == Some(0) && usage.total_tokens == Some(0)
}

/// Resolve the debug sample directory for one request into a controlled
/// reference. The directory layout is owned by
/// `routecodex_v3_debug::v3_codex_sample_request_dir`; this function only adds
/// the existence check. Returns `None` when HOME is unavailable, the layout
/// cannot be derived, or the directory does not exist.
pub(super) fn resolve_v3_obs_raw_artifact_ref(
    port: u16,
    entry_protocol: Option<&str>,
    endpoint: Option<&str>,
    request_id: &str,
) -> Option<String> {
    let root = routecodex_v3_debug::resolve_v3_codex_samples_root().ok()?;
    resolve_v3_obs_raw_artifact_ref_in(&root, port, entry_protocol, endpoint, request_id)
}

/// Same resolution against a caller supplied samples root, so the existence
/// rule is testable without depending on the process `HOME`.
pub(crate) fn resolve_v3_obs_raw_artifact_ref_in(
    samples_root: &std::path::Path,
    port: u16,
    entry_protocol: Option<&str>,
    endpoint: Option<&str>,
    request_id: &str,
) -> Option<String> {
    let entry_protocol = entry_protocol.filter(|value| !value.trim().is_empty())?;
    let endpoint = endpoint.filter(|value| !value.trim().is_empty())?;
    if request_id.trim().is_empty() {
        return None;
    }
    let dir = routecodex_v3_debug::v3_codex_sample_request_dir_in(
        samples_root,
        port,
        entry_protocol,
        endpoint,
        request_id,
    );
    dir.is_dir().then(|| dir.display().to_string())
}
