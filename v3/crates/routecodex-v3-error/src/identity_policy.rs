/// Request-local recovery selected before settling a candidate failure.
/// Executing the action belongs to Provider, never to this pure policy module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3AttemptRecoveryAction {
    None,
    StripUnsupportedOptionalParameter { path: String },
    RefreshOAuth,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p5_ws3_recovery_actions_preserve_optional_parameter_path() {
        let action = V3AttemptRecoveryAction::StripUnsupportedOptionalParameter {
            path: "reasoning.effort".to_string(),
        };
        assert_eq!(action.clone(), action);
        assert_ne!(action, V3AttemptRecoveryAction::RefreshOAuth);
        assert_ne!(
            V3AttemptRecoveryAction::None,
            V3AttemptRecoveryAction::RefreshOAuth
        );
    }
}
