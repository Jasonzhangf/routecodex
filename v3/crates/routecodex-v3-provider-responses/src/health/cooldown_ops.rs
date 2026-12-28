//! Operator cooldown-pool transition table. Health state itself is owned by
//! `single_state`; this module only validates manual admin operations.

use super::{
    V3CooldownEntryKind, V3CooldownLifecycleState, V3CooldownTransitionPlan,
    V3_COOLDOWN_MANUAL_MAX_MS,
};
use routecodex_v3_config::table_fsm::{ordered, select, TableFsmEnabledOp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3CooldownOp {
    Add,
    Release,
    EnableNextTrial,
    PaidDiagnostic,
}

pub type V3CooldownEnabledOp = TableFsmEnabledOp<V3CooldownOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3CooldownOpContext {
    pub kind: Option<V3CooldownEntryKind>,
    pub has_auth_alias: bool,
    pub has_model_id: bool,
    pub duration_ms: Option<u64>,
}

const COOLDOWN_OPERATIONS: [V3CooldownOp; 4] = [
    V3CooldownOp::Add,
    V3CooldownOp::Release,
    V3CooldownOp::EnableNextTrial,
    V3CooldownOp::PaidDiagnostic,
];

type GuardFn = fn(V3CooldownLifecycleState, &V3CooldownOpContext) -> Result<(), String>;
type PlanFn = fn(V3CooldownLifecycleState, &V3CooldownOpContext) -> V3CooldownTransitionPlan;

struct CooldownOpRow {
    op: V3CooldownOp,
    guard: GuardFn,
    plan: PlanFn,
}

// @table:decisions object=CooldownOpDispatch module=provider-health
const COOLDOWN_OP_TABLE: &[CooldownOpRow] = &[
    CooldownOpRow {
        op: V3CooldownOp::Add,
        guard: guard_add,
        plan: plan_add,
    },
    CooldownOpRow {
        op: V3CooldownOp::Release,
        guard: guard_release,
        plan: plan_release,
    },
    CooldownOpRow {
        op: V3CooldownOp::EnableNextTrial,
        guard: guard_enable_next_trial,
        plan: plan_enable_next_trial,
    },
    CooldownOpRow {
        op: V3CooldownOp::PaidDiagnostic,
        guard: guard_paid_diagnostic,
        plan: plan_paid_diagnostic,
    },
];

fn guard_add(_: V3CooldownLifecycleState, ctx: &V3CooldownOpContext) -> Result<(), String> {
    let Some(kind) = ctx.kind else {
        return Err("manual cooldown kind must be auth_key or probe".to_string());
    };
    if kind == V3CooldownEntryKind::Session {
        return Err("manual cooldown only supports auth_key or probe".to_string());
    }
    let Some(duration_ms) = ctx.duration_ms else {
        return Err("manual cooldown requires duration_ms".to_string());
    };
    if !(1..=V3_COOLDOWN_MANUAL_MAX_MS).contains(&duration_ms) {
        return Err(format!(
            "duration_ms must be within 1..={V3_COOLDOWN_MANUAL_MAX_MS}"
        ));
    }
    Ok(())
}

fn plan_add(_: V3CooldownLifecycleState, ctx: &V3CooldownOpContext) -> V3CooldownTransitionPlan {
    let kind = ctx.kind.unwrap_or(V3CooldownEntryKind::Probe);
    let next_state = if kind == V3CooldownEntryKind::AuthKey {
        V3CooldownLifecycleState::AuthKeyCooldown
    } else {
        V3CooldownLifecycleState::Blocked
    };
    V3CooldownTransitionPlan::AddCooldown {
        kind,
        duration_ms: ctx.duration_ms.unwrap_or(0),
        next_state,
    }
}

fn guard_release(state: V3CooldownLifecycleState, ctx: &V3CooldownOpContext) -> Result<(), String> {
    if state == V3CooldownLifecycleState::Routable {
        return Err("entry is not in cooldown".to_string());
    }
    if ctx.kind.is_none() {
        return Err("invalid cooldown entry kind".to_string());
    }
    Ok(())
}

fn plan_release(
    _: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    V3CooldownTransitionPlan::ReleaseCooldown {
        kind: ctx.kind.unwrap_or(V3CooldownEntryKind::Probe),
        next_state: V3CooldownLifecycleState::Routable,
    }
}

fn guard_enable_next_trial(
    state: V3CooldownLifecycleState,
    _: &V3CooldownOpContext,
) -> Result<(), String> {
    if state == V3CooldownLifecycleState::Routable {
        return Err("entry is not in cooldown".to_string());
    }
    Ok(())
}

fn plan_enable_next_trial(
    _: V3CooldownLifecycleState,
    _: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    V3CooldownTransitionPlan::ScheduleNextTrial {
        next_state: V3CooldownLifecycleState::Probing,
    }
}

fn guard_paid_diagnostic(
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> Result<(), String> {
    if state == V3CooldownLifecycleState::Routable {
        return Err("paid diagnostic requires a cooled or blocked entry".to_string());
    }
    if ctx.kind != Some(V3CooldownEntryKind::Probe) {
        return Err("paid diagnostic requires probe kind".to_string());
    }
    if !ctx.has_auth_alias || !ctx.has_model_id {
        return Err("paid diagnostic requires auth_alias and model_id".to_string());
    }
    Ok(())
}

fn plan_paid_diagnostic(
    state: V3CooldownLifecycleState,
    _: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    V3CooldownTransitionPlan::RunPaidDiagnostic {
        preserve_state: state,
    }
}

fn resolve_guard(
    state: V3CooldownLifecycleState,
    op: V3CooldownOp,
    ctx: &V3CooldownOpContext,
) -> Result<&'static CooldownOpRow, String> {
    let row = ordered(COOLDOWN_OP_TABLE, |row| row.op == op)
        .ok_or_else(|| format!("cooldown operation {op:?} is not declared"))?;
    (row.guard)(state, ctx)?;
    Ok(row)
}

pub fn evaluate_cooldown_transition(
    state: V3CooldownLifecycleState,
    op: V3CooldownOp,
    ctx: &V3CooldownOpContext,
) -> Result<V3CooldownTransitionPlan, String> {
    let row = resolve_guard(state, op, ctx)?;
    Ok((row.plan)(state, ctx))
}

pub fn apply_cooldown_transition(
    _state: V3CooldownLifecycleState,
    plan: &V3CooldownTransitionPlan,
) -> V3CooldownLifecycleState {
    plan.target_state()
}

pub fn enabled_cooldown_operations(
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> Vec<V3CooldownEnabledOp> {
    COOLDOWN_OPERATIONS
        .iter()
        .map(|op| {
            let guard = select(COOLDOWN_OP_TABLE, |row| row.op == *op)
                .ok_or_else(|| "cooldown operation is not declared".to_string())
                .and_then(|row| (row.guard)(state, ctx));
            V3CooldownEnabledOp {
                op: *op,
                enabled: guard.is_ok(),
                reason: guard.err(),
            }
        })
        .collect()
}
