//! Pure zero-IO FSM operator for managed runtime lifecycle instances.
//!
//! Single source of truth shared by `routecodex-v3-lifecycle` and
//! `routecodex-v3-admin` for `V3ManagedRunState`, operation enablement
//! (`enabled_lifecycle_operations`), transition evaluation
//! (`evaluate_lifecycle_transition`), display-state derivation
//! (`derive_managed_display_state`), and deterministic state folding
//! (`apply_lifecycle_transition`).

use crate::table_fsm::{TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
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

pub type V3ManagedLifecycleEnabledOp = TableFsmEnabledOp<V3ManagedLifecycleOp>;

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

const LIFECYCLE_FSM: TableFsmSpec<
    Option<V3ManagedRunState>,
    V3ManagedLifecycleOp,
    V3ManagedLifecycleOpContext,
    V3ManagedLifecycleTransitionPlan,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3ManagedLifecycleOp::Status,
            guard: |_, _| Ok(()),
            plan: |_, _| V3ManagedLifecycleTransitionPlan::ReadStatus,
        },
        TableFsmOpRule {
            op: V3ManagedLifecycleOp::Start,
            guard: |s, c| {
                let process_live = c.pid_alive != Some(false)
                    && matches!(
                        s,
                        Some(
                            V3ManagedRunState::Starting
                                | V3ManagedRunState::Running
                                | V3ManagedRunState::Stopping
                        )
                    );
                if process_live {
                    Err("managed instance is already active".into())
                } else {
                    Ok(())
                }
            },
            plan: |_, _| V3ManagedLifecycleTransitionPlan::StartInstance {
                next_state: V3ManagedRunState::Starting,
            },
        },
        TableFsmOpRule {
            op: V3ManagedLifecycleOp::Restart,
            guard: |s, c| match s {
                Some(V3ManagedRunState::Running) if !c.config_match => {
                    Err("managed instance config does not match served config".into())
                }
                Some(V3ManagedRunState::Running) if c.pid_alive == Some(false) => {
                    Err("managed process is not alive".into())
                }
                Some(V3ManagedRunState::Running) => Ok(()),
                Some(V3ManagedRunState::Starting) => {
                    Err("managed instance is still starting".into())
                }
                Some(V3ManagedRunState::Stopping) => Err("managed instance is stopping".into()),
                Some(V3ManagedRunState::Stopped | V3ManagedRunState::Failed) | None => {
                    Err("managed instance is not running".into())
                }
            },
            plan: |_, _| V3ManagedLifecycleTransitionPlan::RestartInstance {
                next_state: V3ManagedRunState::Starting,
            },
        },
        TableFsmOpRule {
            op: V3ManagedLifecycleOp::ReleasePorts,
            guard: |s, c| match s {
                Some(V3ManagedRunState::Running | V3ManagedRunState::Stopping)
                    if c.pid_alive != Some(false) =>
                {
                    Ok(())
                }
                _ => Err("managed instance has no live listener ports to release".into()),
            },
            plan: |s, _| V3ManagedLifecycleTransitionPlan::ReleasePorts {
                next_state: s.unwrap_or(V3ManagedRunState::Stopping),
            },
        },
        TableFsmOpRule {
            op: V3ManagedLifecycleOp::Stop,
            guard: |s, c| match s {
                Some(V3ManagedRunState::Starting | V3ManagedRunState::Running)
                    if c.pid_alive != Some(false) =>
                {
                    Ok(())
                }
                Some(V3ManagedRunState::Stopping) => {
                    Err("managed instance is already stopping".into())
                }
                _ => Err("managed instance is not running".into()),
            },
            plan: |_, _| V3ManagedLifecycleTransitionPlan::StopInstance {
                next_state: V3ManagedRunState::Stopping,
            },
        },
    ],
    apply: |state, plan| match *plan {
        V3ManagedLifecycleTransitionPlan::ReadStatus => state,
        V3ManagedLifecycleTransitionPlan::StartInstance { next_state }
        | V3ManagedLifecycleTransitionPlan::RestartInstance { next_state }
        | V3ManagedLifecycleTransitionPlan::ReleasePorts { next_state }
        | V3ManagedLifecycleTransitionPlan::StopInstance { next_state } => Some(next_state),
    },
};

pub fn enabled_lifecycle_operations(
    state: Option<V3ManagedRunState>,
    ctx: &V3ManagedLifecycleOpContext,
) -> Vec<V3ManagedLifecycleEnabledOp> {
    LIFECYCLE_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_lifecycle_transition(
    state: Option<V3ManagedRunState>,
    op: V3ManagedLifecycleOp,
    ctx: &V3ManagedLifecycleOpContext,
) -> Result<V3ManagedLifecycleTransitionPlan, String> {
    LIFECYCLE_FSM.evaluate(state, op, ctx)
}

pub fn apply_lifecycle_transition(
    state: Option<V3ManagedRunState>,
    plan: &V3ManagedLifecycleTransitionPlan,
) -> Option<V3ManagedRunState> {
    LIFECYCLE_FSM.apply(state, plan)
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
        assert!(evaluate_lifecycle_transition(
            stale_running,
            V3ManagedLifecycleOp::Restart,
            &dead_ctx
        )
        .is_err());
        assert!(evaluate_lifecycle_transition(
            stale_running,
            V3ManagedLifecycleOp::Stop,
            &dead_ctx
        )
        .is_err());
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
