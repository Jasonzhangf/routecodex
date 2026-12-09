//! Pure zero-IO FSM operator for managed runtime lifecycle instances.
//!
//! Single source of truth shared by `routecodex-v3-lifecycle` and
//! `routecodex-v3-admin` for `V3ManagedRunState`, operation enablement
//! (`enabled_lifecycle_operations`), transition evaluation
//! (`evaluate_lifecycle_transition`), display-state derivation
//! (`derive_managed_display_state`), and deterministic state folding
//! (`apply_lifecycle_transition`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum V3ManagedRunState {
    Starting,
    Running,
    Stopping,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ManagedLifecycleOp {
    Status,
    Start,
    Restart,
    ReleasePorts,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3ManagedLifecycleEnabledOp {
    pub op: V3ManagedLifecycleOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3ManagedLifecycleEnabledOp {
    pub fn allow(op: V3ManagedLifecycleOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3ManagedLifecycleOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ManagedLifecycleOpContext {
    pub pid_alive: Option<bool>,
    pub config_match: bool,
}

impl Default for V3ManagedLifecycleOpContext {
    fn default() -> Self {
        Self {
            pid_alive: None,
            config_match: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ManagedLifecycleTransitionPlan {
    ReadStatus,
    StartInstance { next_state: V3ManagedRunState },
    RestartInstance { next_state: V3ManagedRunState },
    ReleasePorts { next_state: V3ManagedRunState },
    StopInstance { next_state: V3ManagedRunState },
}

pub fn parse_managed_run_state(raw: Option<&str>) -> Option<V3ManagedRunState> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "starting" => Some(V3ManagedRunState::Starting),
        "running" => Some(V3ManagedRunState::Running),
        "stopping" => Some(V3ManagedRunState::Stopping),
        "stopped" => Some(V3ManagedRunState::Stopped),
        "failed" => Some(V3ManagedRunState::Failed),
        _ => None,
    }
}

pub fn managed_run_state_label(state: V3ManagedRunState) -> &'static str {
    match state {
        V3ManagedRunState::Starting => "starting",
        V3ManagedRunState::Running => "running",
        V3ManagedRunState::Stopping => "stopping",
        V3ManagedRunState::Stopped => "stopped",
        V3ManagedRunState::Failed => "failed",
    }
}

pub fn derive_managed_display_state(
    state: Option<V3ManagedRunState>,
    pid_alive: Option<bool>,
) -> &'static str {
    match state {
        Some(V3ManagedRunState::Running) if pid_alive == Some(true) => "running",
        Some(V3ManagedRunState::Running) => "stopped",
        Some(other) => managed_run_state_label(other),
        None => "stopped",
    }
}

pub fn enabled_lifecycle_operations(
    state: Option<V3ManagedRunState>,
    ctx: &V3ManagedLifecycleOpContext,
) -> Vec<V3ManagedLifecycleEnabledOp> {
    let process_confirmed_dead = ctx.pid_alive == Some(false);
    let process_live = !process_confirmed_dead
        && matches!(
            state,
            Some(
                V3ManagedRunState::Starting
                    | V3ManagedRunState::Running
                    | V3ManagedRunState::Stopping
            )
        );

    let status = V3ManagedLifecycleEnabledOp::allow(V3ManagedLifecycleOp::Status);

    let start = if process_live {
        V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::Start,
            "managed instance is already active",
        )
    } else {
        V3ManagedLifecycleEnabledOp::allow(V3ManagedLifecycleOp::Start)
    };

    let restart = match state {
        Some(V3ManagedRunState::Running) if !ctx.config_match => V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::Restart,
            "managed instance config does not match served config",
        ),
        Some(V3ManagedRunState::Running) if process_confirmed_dead => {
            V3ManagedLifecycleEnabledOp::deny(
                V3ManagedLifecycleOp::Restart,
                "managed process is not alive",
            )
        }
        Some(V3ManagedRunState::Running) => {
            V3ManagedLifecycleEnabledOp::allow(V3ManagedLifecycleOp::Restart)
        }
        Some(V3ManagedRunState::Starting) => V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::Restart,
            "managed instance is still starting",
        ),
        Some(V3ManagedRunState::Stopping) => V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::Restart,
            "managed instance is stopping",
        ),
        Some(V3ManagedRunState::Stopped | V3ManagedRunState::Failed) | None => {
            V3ManagedLifecycleEnabledOp::deny(
                V3ManagedLifecycleOp::Restart,
                "managed instance is not running",
            )
        }
    };

    let release_ports = match state {
        Some(V3ManagedRunState::Running | V3ManagedRunState::Stopping)
            if !process_confirmed_dead =>
        {
            V3ManagedLifecycleEnabledOp::allow(V3ManagedLifecycleOp::ReleasePorts)
        }
        _ => V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::ReleasePorts,
            "managed instance has no live listener ports to release",
        ),
    };

    let stop = match state {
        Some(V3ManagedRunState::Starting | V3ManagedRunState::Running)
            if !process_confirmed_dead =>
        {
            V3ManagedLifecycleEnabledOp::allow(V3ManagedLifecycleOp::Stop)
        }
        Some(V3ManagedRunState::Stopping) => V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::Stop,
            "managed instance is already stopping",
        ),
        _ => V3ManagedLifecycleEnabledOp::deny(
            V3ManagedLifecycleOp::Stop,
            "managed instance is not running",
        ),
    };

    vec![status, start, restart, release_ports, stop]
}

pub fn evaluate_lifecycle_transition(
    state: Option<V3ManagedRunState>,
    op: V3ManagedLifecycleOp,
    ctx: &V3ManagedLifecycleOpContext,
) -> Result<V3ManagedLifecycleTransitionPlan, String> {
    let ops = enabled_lifecycle_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }

    Ok(match op {
        V3ManagedLifecycleOp::Status => V3ManagedLifecycleTransitionPlan::ReadStatus,
        V3ManagedLifecycleOp::Start => V3ManagedLifecycleTransitionPlan::StartInstance {
            next_state: V3ManagedRunState::Starting,
        },
        V3ManagedLifecycleOp::Restart => V3ManagedLifecycleTransitionPlan::RestartInstance {
            next_state: V3ManagedRunState::Starting,
        },
        V3ManagedLifecycleOp::ReleasePorts => V3ManagedLifecycleTransitionPlan::ReleasePorts {
            next_state: state.unwrap_or(V3ManagedRunState::Stopping),
        },
        V3ManagedLifecycleOp::Stop => V3ManagedLifecycleTransitionPlan::StopInstance {
            next_state: V3ManagedRunState::Stopping,
        },
    })
}

pub fn apply_lifecycle_transition(
    state: Option<V3ManagedRunState>,
    plan: &V3ManagedLifecycleTransitionPlan,
) -> Option<V3ManagedRunState> {
    match *plan {
        V3ManagedLifecycleTransitionPlan::ReadStatus => state,
        V3ManagedLifecycleTransitionPlan::StartInstance { next_state }
        | V3ManagedLifecycleTransitionPlan::RestartInstance { next_state }
        | V3ManagedLifecycleTransitionPlan::ReleasePorts { next_state }
        | V3ManagedLifecycleTransitionPlan::StopInstance { next_state } => Some(next_state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_live_matching_instance_allows_restart_stop_and_forbids_start() {
        let ctx = V3ManagedLifecycleOpContext {
            pid_alive: Some(true),
            config_match: true,
        };
        let state = Some(V3ManagedRunState::Running);
        assert_eq!(derive_managed_display_state(state, Some(true)), "running");
        assert!(evaluate_lifecycle_transition(state, V3ManagedLifecycleOp::Start, &ctx).is_err());
        let restart = evaluate_lifecycle_transition(state, V3ManagedLifecycleOp::Restart, &ctx)
            .expect("running live instance must allow restart");
        assert_eq!(
            apply_lifecycle_transition(state, &restart),
            Some(V3ManagedRunState::Starting)
        );
        let stop = evaluate_lifecycle_transition(state, V3ManagedLifecycleOp::Stop, &ctx)
            .expect("running live instance must allow stop");
        assert_eq!(
            apply_lifecycle_transition(state, &stop),
            Some(V3ManagedRunState::Stopping)
        );
    }

    #[test]
    fn dead_or_stopped_instance_forbids_restart_and_allows_start() {
        let dead_ctx = V3ManagedLifecycleOpContext {
            pid_alive: Some(false),
            config_match: true,
        };
        let stale_running = Some(V3ManagedRunState::Running);
        assert_eq!(
            derive_managed_display_state(stale_running, Some(false)),
            "stopped"
        );
        assert!(
            evaluate_lifecycle_transition(stale_running, V3ManagedLifecycleOp::Restart, &dead_ctx)
                .is_err()
        );
        assert!(
            evaluate_lifecycle_transition(stale_running, V3ManagedLifecycleOp::Stop, &dead_ctx)
                .is_err()
        );
        let start =
            evaluate_lifecycle_transition(stale_running, V3ManagedLifecycleOp::Start, &dead_ctx)
                .expect("dead process must allow start");
        assert_eq!(
            apply_lifecycle_transition(stale_running, &start),
            Some(V3ManagedRunState::Starting)
        );
    }

    #[test]
    fn config_mismatch_blocks_restart_with_explicit_reason() {
        let ctx = V3ManagedLifecycleOpContext {
            pid_alive: Some(true),
            config_match: false,
        };
        let err = evaluate_lifecycle_transition(
            Some(V3ManagedRunState::Running),
            V3ManagedLifecycleOp::Restart,
            &ctx,
        )
        .unwrap_err();
        assert!(err.contains("config does not match"));
    }
}
