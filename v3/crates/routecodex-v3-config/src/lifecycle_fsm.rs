// @chip:circuit-pure
//! Pure zero-IO FSM operator for managed runtime lifecycle instances.
//!
//! Single source of truth shared by `routecodex-v3-lifecycle` and
//! `routecodex-v3-admin` for `V3ManagedRunState`, operation enablement
//! (`enabled_lifecycle_operations`), transition evaluation
//! (`evaluate_lifecycle_transition`), display-state derivation
//! (`derive_managed_display_state`), and deterministic state folding
//! (`apply_lifecycle_transition`).

use crate::table_fsm::{decide_one, select, TableFsmEnabledOp};
use pipeline_runtime::operators::{cmp, logic, mux};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleTableState {
    Absent,
    Starting,
    Running,
    Stopping,
    Stopped,
    Failed,
}

const STATE_ROWS: &[(Option<V3ManagedRunState>, LifecycleTableState)] = &[
    (None, LifecycleTableState::Absent),
    (
        Some(V3ManagedRunState::Starting),
        LifecycleTableState::Starting,
    ),
    (
        Some(V3ManagedRunState::Running),
        LifecycleTableState::Running,
    ),
    (
        Some(V3ManagedRunState::Stopping),
        LifecycleTableState::Stopping,
    ),
    (
        Some(V3ManagedRunState::Stopped),
        LifecycleTableState::Stopped,
    ),
    (Some(V3ManagedRunState::Failed), LifecycleTableState::Failed),
];

fn to_table_state(state: Option<V3ManagedRunState>) -> LifecycleTableState {
    select(STATE_ROWS, |row| row.0 == state).map_or(LifecycleTableState::Absent, |row| row.1)
}

fn from_table_state(state: LifecycleTableState) -> Option<V3ManagedRunState> {
    select(STATE_ROWS, |row| row.1 == state).and_then(|row| row.0)
}

// @table:decisions object=ManagedRunStateLabel module=lifecycle-fsm
const MANAGED_RUN_STATE_TABLE: &[(V3ManagedRunState, &str)] = &[
    (V3ManagedRunState::Starting, "starting"),
    (V3ManagedRunState::Running, "running"),
    (V3ManagedRunState::Stopping, "stopping"),
    (V3ManagedRunState::Stopped, "stopped"),
    (V3ManagedRunState::Failed, "failed"),
];

pub fn parse_managed_run_state(raw: Option<&str>) -> Option<V3ManagedRunState> {
    let normalized = raw?.trim().to_ascii_lowercase();
    select(MANAGED_RUN_STATE_TABLE, |row| row.1 == normalized).map(|row| row.0)
}

pub fn managed_run_state_label(state: V3ManagedRunState) -> &'static str {
    select(MANAGED_RUN_STATE_TABLE, |row| row.0 == state).map_or("stopped", |row| row.1)
}

pub fn derive_managed_display_state(
    state: Option<V3ManagedRunState>,
    pid_alive: Option<bool>,
) -> &'static str {
    let running = state == Some(V3ManagedRunState::Running);
    let live = logic::and(running, pid_alive == Some(true));
    let stale_running = logic::and(running, pid_alive != Some(true));
    let other = state.map_or("stopped", managed_run_state_label);
    mux::mux2(live, "running", mux::mux2(stale_running, "stopped", other))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleGuard {
    Always,
    PidDead,
    PidNotDead,
    RestartReady,
}

#[derive(Debug, Clone, Copy)]
struct LifecycleTransition {
    from: LifecycleTableState,
    op: V3ManagedLifecycleOp,
    guard: LifecycleGuard,
    to: LifecycleTableState,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

fn lifecycle_guard_allows(guard: LifecycleGuard, ctx: &V3ManagedLifecycleOpContext) -> bool {
    let is_always = cmp::eq(guard, LifecycleGuard::Always);
    let is_pid_dead = cmp::eq(guard, LifecycleGuard::PidDead);
    let is_pid_not_dead = cmp::eq(guard, LifecycleGuard::PidNotDead);
    mux::mux2(
        is_always,
        true,
        mux::mux2(
            is_pid_dead,
            cmp::eq(ctx.pid_alive, Some(false)),
            mux::mux2(
                is_pid_not_dead,
                cmp::ne(ctx.pid_alive, Some(false)),
                logic::and(ctx.config_match, cmp::ne(ctx.pid_alive, Some(false))),
            ),
        ),
    )
}

// @table:transitions object=ManagedRuntimeInstance module=lifecycle-fsm initial=Absent terminal=Stopped,Failed
const LIFECYCLE_TRANSITIONS: &[LifecycleTransition] = &[
    LifecycleTransition {
        from: LifecycleTableState::Absent,
        op: V3ManagedLifecycleOp::Status,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Absent,
        emit: "lifecycle.status",
    },
    LifecycleTransition {
        from: LifecycleTableState::Starting,
        op: V3ManagedLifecycleOp::Status,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.status",
    },
    LifecycleTransition {
        from: LifecycleTableState::Running,
        op: V3ManagedLifecycleOp::Status,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Running,
        emit: "lifecycle.status",
    },
    LifecycleTransition {
        from: LifecycleTableState::Stopping,
        op: V3ManagedLifecycleOp::Status,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Stopping,
        emit: "lifecycle.status",
    },
    LifecycleTransition {
        from: LifecycleTableState::Stopped,
        op: V3ManagedLifecycleOp::Status,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Stopped,
        emit: "lifecycle.status",
    },
    LifecycleTransition {
        from: LifecycleTableState::Failed,
        op: V3ManagedLifecycleOp::Status,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Failed,
        emit: "lifecycle.status",
    },
    LifecycleTransition {
        from: LifecycleTableState::Absent,
        op: V3ManagedLifecycleOp::Start,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.starting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Stopped,
        op: V3ManagedLifecycleOp::Start,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.starting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Failed,
        op: V3ManagedLifecycleOp::Start,
        guard: LifecycleGuard::Always,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.starting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Starting,
        op: V3ManagedLifecycleOp::Start,
        guard: LifecycleGuard::PidDead,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.starting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Running,
        op: V3ManagedLifecycleOp::Start,
        guard: LifecycleGuard::PidDead,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.starting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Stopping,
        op: V3ManagedLifecycleOp::Start,
        guard: LifecycleGuard::PidDead,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.starting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Running,
        op: V3ManagedLifecycleOp::Restart,
        guard: LifecycleGuard::RestartReady,
        to: LifecycleTableState::Starting,
        emit: "lifecycle.restarting",
    },
    LifecycleTransition {
        from: LifecycleTableState::Running,
        op: V3ManagedLifecycleOp::ReleasePorts,
        guard: LifecycleGuard::PidNotDead,
        to: LifecycleTableState::Running,
        emit: "lifecycle.ports_released",
    },
    LifecycleTransition {
        from: LifecycleTableState::Stopping,
        op: V3ManagedLifecycleOp::ReleasePorts,
        guard: LifecycleGuard::PidNotDead,
        to: LifecycleTableState::Stopping,
        emit: "lifecycle.ports_released",
    },
    LifecycleTransition {
        from: LifecycleTableState::Starting,
        op: V3ManagedLifecycleOp::Stop,
        guard: LifecycleGuard::PidNotDead,
        to: LifecycleTableState::Stopping,
        emit: "lifecycle.stopping",
    },
    LifecycleTransition {
        from: LifecycleTableState::Running,
        op: V3ManagedLifecycleOp::Stop,
        guard: LifecycleGuard::PidNotDead,
        to: LifecycleTableState::Stopping,
        emit: "lifecycle.stopping",
    },
];

const LIFECYCLE_OPS: &[V3ManagedLifecycleOp] = &[
    V3ManagedLifecycleOp::Status,
    V3ManagedLifecycleOp::Start,
    V3ManagedLifecycleOp::Restart,
    V3ManagedLifecycleOp::ReleasePorts,
    V3ManagedLifecycleOp::Stop,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecyclePlanKind {
    Status,
    Start,
    Restart,
    ReleasePorts,
    Stop,
}

const PLAN_KINDS: &[(V3ManagedLifecycleOp, LifecyclePlanKind)] = &[
    (V3ManagedLifecycleOp::Status, LifecyclePlanKind::Status),
    (V3ManagedLifecycleOp::Start, LifecyclePlanKind::Start),
    (V3ManagedLifecycleOp::Restart, LifecyclePlanKind::Restart),
    (
        V3ManagedLifecycleOp::ReleasePorts,
        LifecyclePlanKind::ReleasePorts,
    ),
    (V3ManagedLifecycleOp::Stop, LifecyclePlanKind::Stop),
];

fn plan_for(
    op: V3ManagedLifecycleOp,
    next_state: Option<V3ManagedRunState>,
) -> V3ManagedLifecycleTransitionPlan {
    let kind = select(PLAN_KINDS, |row| row.0 == op).map_or(LifecyclePlanKind::Status, |row| row.1);
    let is_status = cmp::eq(kind, LifecyclePlanKind::Status);
    let is_start = cmp::eq(kind, LifecyclePlanKind::Start);
    let is_restart = cmp::eq(kind, LifecyclePlanKind::Restart);
    let is_release_ports = cmp::eq(kind, LifecyclePlanKind::ReleasePorts);
    mux::mux2(
        is_status,
        V3ManagedLifecycleTransitionPlan::ReadStatus,
        mux::mux2(
            is_start,
            V3ManagedLifecycleTransitionPlan::StartInstance {
                next_state: mux::mux_opt(next_state, V3ManagedRunState::Starting),
            },
            mux::mux2(
                is_restart,
                V3ManagedLifecycleTransitionPlan::RestartInstance {
                    next_state: mux::mux_opt(next_state, V3ManagedRunState::Starting),
                },
                mux::mux2(
                    is_release_ports,
                    V3ManagedLifecycleTransitionPlan::ReleasePorts {
                        next_state: mux::mux_opt(next_state, V3ManagedRunState::Stopping),
                    },
                    V3ManagedLifecycleTransitionPlan::StopInstance {
                        next_state: mux::mux_opt(next_state, V3ManagedRunState::Stopping),
                    },
                ),
            ),
        ),
    )
}

fn transition_row<'a>(
    rows: &'a [LifecycleTransition],
    state: Option<V3ManagedRunState>,
    op: V3ManagedLifecycleOp,
    ctx: &V3ManagedLifecycleOpContext,
) -> Option<&'a LifecycleTransition> {
    let table_state = to_table_state(state);
    select(rows, |row| {
        logic::and3(
            cmp::eq(row.from, table_state),
            cmp::eq(row.op, op),
            lifecycle_guard_allows(row.guard, ctx),
        )
    })
}

fn deny_reason(
    state: Option<V3ManagedRunState>,
    op: V3ManagedLifecycleOp,
    ctx: &V3ManagedLifecycleOpContext,
) -> String {
    let running = cmp::eq(state, Some(V3ManagedRunState::Running));
    let starting = cmp::eq(state, Some(V3ManagedRunState::Starting));
    let stopping = cmp::eq(state, Some(V3ManagedRunState::Stopping));
    let config_error = logic::and(running, logic::not(ctx.config_match));
    let dead_error = logic::and3(
        running,
        ctx.config_match,
        cmp::eq(ctx.pid_alive, Some(false)),
    );
    let restart_message = mux::mux2(
        config_error,
        "managed instance config does not match served config",
        mux::mux2(
            dead_error,
            "managed process is not alive",
            mux::mux2(
                starting,
                "managed instance is still starting",
                mux::mux2(
                    stopping,
                    "managed instance is stopping",
                    "managed instance is not running",
                ),
            ),
        ),
    );
    let stop_message = mux::mux2(
        stopping,
        "managed instance is already stopping",
        "managed instance is not running",
    );
    let op_status = cmp::eq(op, V3ManagedLifecycleOp::Status);
    let op_start = cmp::eq(op, V3ManagedLifecycleOp::Start);
    let op_restart = cmp::eq(op, V3ManagedLifecycleOp::Restart);
    let op_release = cmp::eq(op, V3ManagedLifecycleOp::ReleasePorts);
    let message = mux::mux2(
        op_status,
        "",
        mux::mux2(
            op_start,
            "managed instance is already active",
            mux::mux2(
                op_restart,
                restart_message,
                mux::mux2(
                    op_release,
                    "managed instance has no live listener ports to release",
                    stop_message,
                ),
            ),
        ),
    );
    message.to_owned()
}

fn plan_next_state(plan: &V3ManagedLifecycleTransitionPlan) -> Option<V3ManagedRunState> {
    let (V3ManagedLifecycleTransitionPlan::StartInstance { next_state }
    | V3ManagedLifecycleTransitionPlan::RestartInstance { next_state }
    | V3ManagedLifecycleTransitionPlan::ReleasePorts { next_state }
    | V3ManagedLifecycleTransitionPlan::StopInstance { next_state }) = plan
    else {
        return None;
    };
    Some(*next_state)
}

pub fn enabled_lifecycle_operations(
    state: Option<V3ManagedRunState>,
    ctx: &V3ManagedLifecycleOpContext,
) -> Vec<V3ManagedLifecycleEnabledOp> {
    LIFECYCLE_OPS
        .iter()
        .map(|&op| {
            let allowed = transition_row(LIFECYCLE_TRANSITIONS, state, op, ctx).is_some();
            V3ManagedLifecycleEnabledOp {
                op,
                enabled: allowed,
                reason: (!allowed).then(|| deny_reason(state, op, ctx)),
            }
        })
        .collect()
}

pub fn evaluate_lifecycle_transition(
    state: Option<V3ManagedRunState>,
    op: V3ManagedLifecycleOp,
    ctx: &V3ManagedLifecycleOpContext,
) -> Result<V3ManagedLifecycleTransitionPlan, String> {
    let table_state = to_table_state(state);
    let row = decide_one(
        LIFECYCLE_TRANSITIONS,
        |row| {
            logic::and3(
                cmp::eq(row.from, table_state),
                cmp::eq(row.op, op),
                lifecycle_guard_allows(row.guard, ctx),
            )
        },
        |row| *row,
    )
    .map_err(|_| deny_reason(state, op, ctx))?;
    Ok(plan_for(op, from_table_state(row.to)))
}

pub fn apply_lifecycle_transition(
    state: Option<V3ManagedRunState>,
    plan: &V3ManagedLifecycleTransitionPlan,
) -> Option<V3ManagedRunState> {
    plan_next_state(plan).or(state)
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

    #[test]
    fn declared_transition_table_drives_enabled_operations() {
        let rows = LIFECYCLE_TRANSITIONS;
        assert!(rows.iter().any(|row| {
            row.from == LifecycleTableState::Running
                && row.op == V3ManagedLifecycleOp::Restart
                && row.to == LifecycleTableState::Starting
        }));
        let ctx = V3ManagedLifecycleOpContext {
            pid_alive: Some(true),
            config_match: true,
        };
        let ops = enabled_lifecycle_operations(Some(V3ManagedRunState::Running), &ctx);
        assert_eq!(ops.len(), LIFECYCLE_OPS.len());
        assert!(ops
            .iter()
            .find(|op| op.op == V3ManagedLifecycleOp::Restart)
            .is_some_and(|op| op.enabled));
        assert!(ops
            .iter()
            .find(|op| op.op == V3ManagedLifecycleOp::Start)
            .is_some_and(|op| !op.enabled));
    }
}
