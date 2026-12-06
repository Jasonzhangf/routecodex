use super::super::error_decision::ErrorStage;
use crate::operation_runner::OperationRunnerError;
use routecodex_v3_error::{
    build_v3_error_04_target_exhaustion_decision_with_target_recovery, V3Error03TargetLocalAction,
    V3Error04TargetExhaustionDecision,
};
use serde_json::Value;

pub(crate) fn run_v3_error_04_target_exhaustion_operator(
    input: Value,
    local_action: V3Error03TargetLocalAction,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
) -> Result<(Value, V3Error04TargetExhaustionDecision), OperationRunnerError> {
    run_v3_error_04_target_exhaustion_operator_with_target_recovery(
        input,
        local_action,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        false,
    )
}

pub(crate) fn run_v3_error_04_target_exhaustion_operator_with_target_recovery(
    input: Value,
    local_action: V3Error03TargetLocalAction,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    target_recovery_pending: bool,
) -> Result<(Value, V3Error04TargetExhaustionDecision), OperationRunnerError> {
    ErrorStage::Exhaustion.run(input, move |_| {
        let typed = build_v3_error_04_target_exhaustion_decision_with_target_recovery(
            local_action,
            route_pool_remaining_after_exclusion,
            default_pool_available,
            same_provider_retry_available,
            target_recovery_pending,
        );
        let output = serde_json::to_value(&typed)
            .map_err(|error| OperationRunnerError::new(error.to_string()))?;
        Ok((output, typed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_error::{
        build_v3_error_01_source_raised, build_v3_error_02_classified_from_v3_error_01,
        build_v3_error_03_target_local_action_from_v3_error_02, V3ErrorActionScope,
        V3ErrorSourceKind,
    };

    fn provider_action(candidates_remaining: usize) -> V3Error03TargetLocalAction {
        let classified =
            build_v3_error_02_classified_from_v3_error_01(build_v3_error_01_source_raised(
                V3ErrorSourceKind::ProviderFailure,
                "V3Error04OperatorTest",
                "provider_http_503",
                "test provider failure",
            ));
        build_v3_error_03_target_local_action_from_v3_error_02(
            classified,
            V3ErrorActionScope::ProviderKeyModel {
                provider_id: "provider-a".to_string(),
                auth_alias: "auth-a".to_string(),
                model_id: "model-a".to_string(),
            },
            candidates_remaining,
        )
    }

    fn client_disconnect_action() -> V3Error03TargetLocalAction {
        let classified =
            build_v3_error_02_classified_from_v3_error_01(build_v3_error_01_source_raised(
                V3ErrorSourceKind::ClientDisconnect,
                "V3Error04OperatorTest",
                "client_disconnect",
                "test client disconnect",
            ));
        build_v3_error_03_target_local_action_from_v3_error_02(
            classified,
            V3ErrorActionScope::None,
            0,
        )
    }

    #[test]
    fn provider_failure_exhaustion_tracks_route_pool_and_default_availability() {
        let action = provider_action(1);
        let action_input = serde_json::to_value(&action).unwrap();

        let (projection, typed) = run_v3_error_04_target_exhaustion_operator(
            action_input.clone(),
            action.clone(),
            1,
            false,
            false,
        )
        .unwrap();
        assert!(!typed.target_exhausted);
        assert_eq!(projection["target_exhausted"], false);
        assert_eq!(projection["route_pool_remaining_after_exclusion"], 1);
        assert_eq!(projection["default_pool_available"], false);
        assert_eq!(projection["same_provider_retry_available"], false);

        let (exhausted_projection, exhausted) = run_v3_error_04_target_exhaustion_operator(
            action_input.clone(),
            action.clone(),
            0,
            false,
            false,
        )
        .unwrap();
        assert!(exhausted.target_exhausted);
        assert_eq!(exhausted_projection["target_exhausted"], true);

        let (default_pool_projection, default_pool) =
            run_v3_error_04_target_exhaustion_operator(action_input, action, 0, true, true)
                .unwrap();
        assert!(!default_pool.target_exhausted);
        assert!(default_pool.default_pool_available);
        assert!(default_pool.same_provider_retry_available);
        assert_eq!(default_pool_projection["target_exhausted"], false);
        assert_eq!(default_pool_projection["default_pool_available"], true);
        assert_eq!(
            default_pool_projection["same_provider_retry_available"],
            true
        );
    }

    #[test]
    fn non_provider_exhaustion_preserves_original_chain() {
        let action = client_disconnect_action();
        let action_input = serde_json::to_value(&action).unwrap();
        let (projection, typed) =
            run_v3_error_04_target_exhaustion_operator(action_input, action, 3, true, false)
                .unwrap();

        assert!(typed.target_exhausted);
        assert_eq!(
            typed.local_action.classified.source.source_kind,
            V3ErrorSourceKind::ClientDisconnect
        );
        assert_eq!(typed.local_action.action.reason, "client_disconnect");
        assert_eq!(projection["target_exhausted"], true);
        assert_eq!(
            projection["local_action"]["classified"]["source"]["source_kind"],
            "client_disconnect"
        );
        assert_eq!(
            projection["local_action"]["action"]["reason"],
            "client_disconnect"
        );
    }
}
