use super::*;

pub(super) fn compile_error(
    authoring: V3ErrorAuthoringConfig,
) -> Result<V3ErrorManifest, V3ConfigError> {
    let policies = authoring
        .policies
        .into_iter()
        .map(|(id, policy)| {
            require_id("error policy", &id)?;
            if policy.action.trim().is_empty() {
                return Err(validation(format!("error policy {id} action is empty")));
            }
            Ok((id, policy))
        })
        .collect::<Result<_, V3ConfigError>>()?;
    Ok(V3ErrorManifest { policies })
}

pub(super) fn validate_selection_weight(
    owner: &str,
    policy: &V3SelectionPolicy,
    priority: Option<i32>,
    weight: Option<u32>,
) -> Result<(), V3ConfigError> {
    match policy.strategy {
        V3SelectionStrategy::Priority if priority.is_none() => Err(validation(format!(
            "{owner} priority selection target missing priority"
        ))),
        V3SelectionStrategy::Weighted if weight.unwrap_or(0) == 0 => Err(validation(format!(
            "{owner} weighted selection target needs positive weight"
        ))),
        V3SelectionStrategy::RoundRobin => Ok(()),
        _ => Ok(()),
    }
}
