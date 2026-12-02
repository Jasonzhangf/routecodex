#[cfg(test)]
use crate::operation_runner::OperationRunnerError;
#[cfg(test)]
use routecodex_v3_error::{
    build_v3_error_03_target_local_action_from_v3_error_02, V3Error02Classified,
    V3Error03TargetLocalAction, V3ErrorActionScope,
};
#[cfg(test)]
use serde_json::Value;

#[cfg(test)]
pub(crate) fn run_v3_error_03_target_local_action_operator(
    input: Value,
    classified: V3Error02Classified,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
) -> Result<(Value, V3Error03TargetLocalAction), OperationRunnerError> {
    let _upstream_projection = input;
    let typed = build_v3_error_03_target_local_action_from_v3_error_02(
        classified,
        scope,
        candidates_remaining,
    );
    let output = serde_json::to_value(&typed)
        .map_err(|error| OperationRunnerError::new(error.to_string()))?;
    Ok((output, typed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_error::{
        build_v3_error_01_source_raised, build_v3_error_02_classified_from_v3_error_01,
        V3ErrorSourceKind,
    };

    fn classified(source_kind: V3ErrorSourceKind, code: &str) -> V3Error02Classified {
        build_v3_error_02_classified_from_v3_error_01(build_v3_error_01_source_raised(
            source_kind,
            "V3Error03OperatorTest",
            code,
            "test source",
        ))
    }

    fn provider_scope() -> V3ErrorActionScope {
        V3ErrorActionScope::ProviderKeyModel {
            provider_id: "provider-a".to_string(),
            auth_alias: "auth-a".to_string(),
            model_id: "model-a".to_string(),
        }
    }

    #[test]
    fn provider_failure_action_tracks_candidate_budget() {
        let code = "provider_http_500";
        let classified = classified(V3ErrorSourceKind::ProviderFailure, code);
        let classified_input = serde_json::to_value(&classified).unwrap();
        let (projection, typed) = run_v3_error_03_target_local_action_operator(
            classified_input.clone(),
            classified.clone(),
            provider_scope(),
            2,
        )
        .unwrap();

        assert!(typed.action.retry_eligible);
        assert!(typed.action.health_affecting);
        assert_eq!(typed.action.exhaustion_effect, "target_local_reselect");
        assert_eq!(projection["action"]["retry_eligible"], true);
        assert_eq!(projection["action"]["health_affecting"], true);
        assert_eq!(
            projection["action"]["exhaustion_effect"],
            "target_local_reselect"
        );

        let (exhausted_projection, exhausted) = run_v3_error_03_target_local_action_operator(
            classified_input,
            classified,
            provider_scope(),
            0,
        )
        .unwrap();

        assert!(!exhausted.action.retry_eligible);
        assert!(exhausted.action.health_affecting);
        assert_eq!(exhausted.action.exhaustion_effect, "target_pool_exhausted");
        assert_eq!(exhausted_projection["action"]["retry_eligible"], false);
        assert_eq!(
            exhausted_projection["action"]["exhaustion_effect"],
            "target_pool_exhausted"
        );
    }

    #[test]
    fn non_provider_and_client_disconnect_actions_stay_health_neutral() {
        for (source_kind, code, expected_effect) in [
            (
                V3ErrorSourceKind::RuntimeFailure,
                "runtime_failure",
                "project_client_error",
            ),
            (
                V3ErrorSourceKind::ClientDisconnect,
                "client_disconnect",
                "health_neutral_client_disconnect",
            ),
        ] {
            let classified = classified(source_kind, code);
            let classified_input = serde_json::to_value(&classified).unwrap();
            let (projection, typed) = run_v3_error_03_target_local_action_operator(
                classified_input,
                classified,
                provider_scope(),
                1,
            )
            .unwrap();

            assert!(!typed.action.retry_eligible);
            assert!(!typed.action.health_affecting);
            assert_eq!(typed.action.exhaustion_effect, expected_effect);
            assert_eq!(projection["action"]["retry_eligible"], false);
            assert_eq!(projection["action"]["health_affecting"], false);
            assert_eq!(projection["action"]["exhaustion_effect"], expected_effect);
        }
    }

    #[test]
    fn provider_failure_projection_preserves_exact_scope_and_reason() {
        let code = "provider_stream_failed";
        let classified = classified(V3ErrorSourceKind::ProviderFailure, code);
        let classified_input = serde_json::to_value(&classified).unwrap();
        let scope = provider_scope();
        let (projection, typed) = run_v3_error_03_target_local_action_operator(
            classified_input,
            classified,
            scope.clone(),
            1,
        )
        .unwrap();

        assert_eq!(typed.action.reason, code);
        assert_eq!(typed.action.scope, scope);
        assert_eq!(projection["action"]["reason"], code);
        assert_eq!(projection["action"]["scope"]["scope"], "provider_key_model");
        assert_eq!(projection["action"]["scope"]["provider_id"], "provider-a");
        assert_eq!(projection["action"]["scope"]["auth_alias"], "auth-a");
        assert_eq!(projection["action"]["scope"]["model_id"], "model-a");
    }
}
