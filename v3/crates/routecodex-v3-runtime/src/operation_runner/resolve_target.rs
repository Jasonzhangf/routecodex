use crate::route_policy::{
    observe_route_turn, V3RoutePolicyPendingGuard, V3RoutePolicyRuntimeState, V3RoutePolicyScope,
};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::V3Error01SourceRaised;
use routecodex_v3_virtual_router::{V3Router07OpaqueTargetHitOnce, V3VirtualRouter};
use serde_json::Value;
use std::sync::Arc;

pub(crate) enum V3ResolveTargetExecutionMode {
    RelayFresh {
        manifest: Arc<V3Config05ManifestPublished>,
        server_id: String,
        entry_kind: String,
        endpoint_path: String,
        requested_model: Option<String>,
        source_estimated_turns: Option<u64>,
        is_compaction: bool,
        deterministic_sample: u64,
    },
    DirectFresh {
        manifest: Arc<V3Config05ManifestPublished>,
        server_id: String,
        endpoint_path: String,
        entry_protocol: String,
        request_id: String,
        session_id: String,
        conversation_id: String,
        port: String,
        longcontext_threshold_tokens: Option<u64>,
        is_compaction: bool,
        now_epoch_ms: u64,
    },
    CapturedHandoff {
        opaque_hit: V3Router07OpaqueTargetHitOnce,
        route_policy_pending: Option<V3RoutePolicyPendingGuard>,
        route_policy_scope: Option<V3RoutePolicyScope>,
    },
}

pub(crate) struct V3ResolveTargetSideOutput {
    pub(crate) opaque_hit: V3Router07OpaqueTargetHitOnce,
    pub(crate) route_policy_pending: Option<V3RoutePolicyPendingGuard>,
    pub(crate) route_policy_scope: Option<V3RoutePolicyScope>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum V3ResolveTargetOperatorError {
    Typed(V3Error01SourceRaised),
    OperatorFault(crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault),
}

impl std::fmt::Display for V3ResolveTargetOperatorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Typed(error) => formatter.write_str(&error.message),
            Self::OperatorFault(fault) => formatter.write_str(&fault.policy_failure.message),
        }
    }
}

impl std::error::Error for V3ResolveTargetOperatorError {}

fn resolve_target_from_value(
    input: &Value,
    mode: &V3ResolveTargetExecutionMode,
    has_unprojected_history_images: bool,
) -> Result<
    V3ResolveTargetSideOutput,
    Result<
        V3Error01SourceRaised,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
> {
    match mode {
        V3ResolveTargetExecutionMode::RelayFresh {
            manifest,
            server_id,
            entry_kind,
            endpoint_path,
            requested_model,
            source_estimated_turns,
            is_compaction,
            deterministic_sample,
        } => {
            let routing_view = routing_view_with_requested_model(input, requested_model.as_deref());
            let mut opaque_hit =
                crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_with_history_images(
                    manifest,
                    server_id,
                    entry_kind,
                    endpoint_path,
                    routing_view.as_ref(),
                    *deterministic_sample,
                    has_unprojected_history_images,
                    *is_compaction,
                )?;
            if let (Some(estimate), Some(source)) = (
                opaque_hit.estimated_history_turns.as_mut(),
                source_estimated_turns,
            ) {
                *estimate = *source;
            }
            Ok(V3ResolveTargetSideOutput {
                opaque_hit,
                route_policy_pending: None,
                route_policy_scope: None,
            })
        }
        V3ResolveTargetExecutionMode::DirectFresh {
            manifest,
            server_id,
            endpoint_path,
            entry_protocol,
            request_id,
            session_id,
            conversation_id,
            port,
            longcontext_threshold_tokens,
            is_compaction,
            now_epoch_ms,
        } => {
            let facts = crate::build_v3_router_request_facts_for_resolve_target(
                input,
                entry_protocol,
                endpoint_path,
                *longcontext_threshold_tokens,
                *is_compaction,
                manifest,
            );
            let router = V3VirtualRouter::process_shared();
            let classified = router
                .classify_request_with_facts(manifest, server_id, endpoint_path, facts)
                .map_err(|error| {
                    crate::shared_parts::raise_v3_runtime_failure_source(
                        "V3Router05RequestClassified",
                        "v3_route_target_runtime_failure",
                        error.to_string(),
                    )
                })?;
            let route_policy_scope = V3RoutePolicyScope::without_conversation(
                server_id,
                &classified.routing_group_id,
                session_id,
                port,
            )
            .with_conversation(conversation_id);
            let observation =
                observe_route_turn(input, &classified.facts.route_classification.route_name);
            let (classified, route_policy_pending) = V3RoutePolicyRuntimeState::process_shared()
                .evaluate_request(
                    manifest,
                    classified,
                    route_policy_scope.clone(),
                    request_id,
                    observation,
                    *now_epoch_ms,
                )
                .map_err(|error| {
                    crate::shared_parts::raise_v3_runtime_failure_source(
                        "V3Router05RequestClassified",
                        "v3_route_target_runtime_failure",
                        error,
                    )
                })?;
            let plan = router
                .resolve_route_pool_plan_with_history_images(
                    manifest,
                    classified,
                    has_unprojected_history_images,
                )
                .map_err(|error| {
                    crate::shared_parts::v3_route_plan_error_source(
                        "V3Router06RoutePoolResolved",
                        "v3_route_target_runtime_failure",
                        error,
                    )
                })?;
            let opaque_hit = router
                .hit_opaque_target_plan_once(plan, 0)
                .map_err(|error| {
                    crate::shared_parts::raise_v3_runtime_failure_source(
                        "V3Router07OpaqueTargetHitOnce",
                        "v3_route_target_runtime_failure",
                        error.to_string(),
                    )
                })?;
            Ok(V3ResolveTargetSideOutput {
                opaque_hit,
                route_policy_pending: Some(route_policy_pending),
                route_policy_scope: Some(route_policy_scope),
            })
        }
        V3ResolveTargetExecutionMode::CapturedHandoff {
            opaque_hit,
            route_policy_pending,
            route_policy_scope,
        } => Ok(V3ResolveTargetSideOutput {
            opaque_hit: opaque_hit.clone(),
            route_policy_pending: route_policy_pending.clone(),
            route_policy_scope: route_policy_scope.clone(),
        }),
    }
}

fn routing_view_with_requested_model<'a>(
    input: &'a Value,
    requested_model: Option<&str>,
) -> std::borrow::Cow<'a, Value> {
    let Some(requested_model) = requested_model else {
        return std::borrow::Cow::Borrowed(input);
    };
    let mut routing_view = input.clone();
    routing_view["model"] = Value::String(requested_model.to_string());
    std::borrow::Cow::Owned(routing_view)
}

pub(crate) fn run_v3_resolve_target_operator(
    canonical_request: Value,
    mode: V3ResolveTargetExecutionMode,
) -> Result<(Value, V3ResolveTargetSideOutput), V3ResolveTargetOperatorError> {
    run_v3_resolve_target_operator_with_history_images(canonical_request, mode, false)
}

pub(crate) fn run_v3_resolve_target_operator_with_history_images(
    canonical_request: Value,
    mode: V3ResolveTargetExecutionMode,
    has_unprojected_history_images: bool,
) -> Result<(Value, V3ResolveTargetSideOutput), V3ResolveTargetOperatorError> {
    super::provider_request::RequestStage::Resolve.run(
        canonical_request,
        None,
        move |request| resolve_request_target(request, mode, has_unprojected_history_images),
        |error| {
            V3ResolveTargetOperatorError::Typed(
                routecodex_v3_error::build_v3_error_01_source_raised(
                    routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
                    "V3Router05RequestClassified",
                    "resolve_target_operator_failed",
                    error,
                ),
            )
        },
    )
}

pub(super) fn resolve_request_target(
    canonical_request: Value,
    mode: V3ResolveTargetExecutionMode,
    has_unprojected_history_images: bool,
) -> Result<(Value, V3ResolveTargetSideOutput), V3ResolveTargetOperatorError> {
    match resolve_target_from_value(&canonical_request, &mode, has_unprojected_history_images) {
        Ok(side_output) => Ok((canonical_request, side_output)),
        Err(Ok(source)) => Err(V3ResolveTargetOperatorError::Typed(source)),
        Err(Err(fault)) => Err(V3ResolveTargetOperatorError::OperatorFault(fault)),
    }
}

#[cfg(test)]
mod tests;
