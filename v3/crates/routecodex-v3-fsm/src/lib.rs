//! Generic zero-IO table-driven FSM engine shared across V3 pipeline and policy state machines.
//!
//! Single source of truth for:
//! - Operation enablement (`TableFsmSpec::enabled_operations`)
//! - Zero-side-effect transition evaluation (`TableFsmSpec::evaluate`)
//! - Deterministic state folding (`TableFsmSpec::apply`)
//! - Declarative guard-list evaluation (`eval_guards`)
//! - Thin stateful driver (`TableFsmDriver`).

use serde::{Deserialize, Serialize};
use std::fmt::Debug;

mod table;
pub use table::{authorize, execute, find_rule, transition, Step, TransitionRule};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableFsmEnabledOp<O> {
    pub op: O,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl<O> TableFsmEnabledOp<O> {
    pub fn allow(op: O) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: O, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

pub type DenyGuard<C> = (fn(&C) -> bool, &'static str);

/// Evaluate a declarative ordered list of `(disallow_predicate, reason)` guards.
pub fn eval_deny_guards<C>(ctx: &C, guards: &[DenyGuard<C>]) -> Result<(), String> {
    for &(deny_if, reason) in guards {
        if deny_if(ctx) {
            return Err(reason.to_string());
        }
    }
    Ok(())
}

pub struct TableFsmOpRule<S, O, C, P> {
    pub op: O,
    pub guard: fn(S, &C) -> Result<(), String>,
    pub plan: fn(S, &C) -> P,
}

pub struct TableFsmSpec<S: 'static, O: 'static, C: 'static, P: 'static> {
    pub is_terminal: fn(S) -> bool,
    pub terminal_reason: &'static str,
    pub rules: &'static [TableFsmOpRule<S, O, C, P>],
    pub apply: fn(S, &P) -> S,
}

impl<S: Copy, O: Copy + PartialEq + Debug, C, P> TableFsmSpec<S, O, C, P> {
    pub fn enabled_operations(&self, state: S, ctx: &C) -> Vec<TableFsmEnabledOp<O>> {
        if (self.is_terminal)(state) {
            return self
                .rules
                .iter()
                .map(|r| TableFsmEnabledOp::deny(r.op, self.terminal_reason))
                .collect();
        }
        self.rules
            .iter()
            .map(|r| match self.allowed_rule(state, r.op, ctx) {
                Ok(_) => TableFsmEnabledOp::allow(r.op),
                Err(reason) => TableFsmEnabledOp::deny(r.op, reason),
            })
            .collect()
    }

    fn allowed_rule(
        &self,
        state: S,
        op: O,
        ctx: &C,
    ) -> Result<&TableFsmOpRule<S, O, C, P>, String> {
        if (self.is_terminal)(state) {
            return Err(self.terminal_reason.to_string());
        }
        let rule = find_rule(self.rules, |r| r.op == op)?
            .ok_or_else(|| format!("operation {op:?} is not declared in FSM table"))?;
        (rule.guard)(state, ctx)?;
        Ok(rule)
    }

    pub fn evaluate(&self, state: S, op: O, ctx: &C) -> Result<P, String> {
        let rule = self.allowed_rule(state, op, ctx)?;
        Ok((rule.plan)(state, ctx))
    }

    pub fn apply(&self, state: S, plan: &P) -> S {
        (self.apply)(state, plan)
    }
}

pub struct TableFsmDriver<S: 'static, O: 'static, C: 'static, P: 'static> {
    spec: &'static TableFsmSpec<S, O, C, P>,
    ctx: C,
    state: S,
    trace: Vec<&'static str>,
    trace_label: Option<fn(O) -> Option<&'static str>>,
}

impl<
        S: Copy + Debug + 'static,
        O: Copy + PartialEq + Debug + 'static,
        C: Clone + Debug + 'static,
        P: 'static,
    > Debug for TableFsmDriver<S, O, C, P>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableFsmDriver")
            .field("ctx", &self.ctx)
            .field("state", &self.state)
            .field("trace", &self.trace)
            .finish()
    }
}

impl<S: Copy + 'static, O: Copy + PartialEq + Debug + 'static, C: Clone + 'static, P: 'static> Clone
    for TableFsmDriver<S, O, C, P>
{
    fn clone(&self) -> Self {
        Self {
            spec: self.spec,
            ctx: self.ctx.clone(),
            state: self.state,
            trace: self.trace.clone(),
            trace_label: self.trace_label,
        }
    }
}

impl<S: Copy + 'static, O: Copy + PartialEq + Debug + 'static, C: 'static, P: 'static>
    TableFsmDriver<S, O, C, P>
{
    pub fn new(
        spec: &'static TableFsmSpec<S, O, C, P>,
        initial_state: S,
        ctx: C,
        trace_label: Option<fn(O) -> Option<&'static str>>,
    ) -> Self {
        Self {
            spec,
            ctx,
            state: initial_state,
            trace: Vec::new(),
            trace_label,
        }
    }

    pub fn ctx(&self) -> &C {
        &self.ctx
    }

    pub fn state(&self) -> S {
        self.state
    }

    pub fn trace(&self) -> &[&'static str] {
        &self.trace
    }

    pub fn advance(&mut self, op: O) -> Result<S, String> {
        let plan = self.spec.evaluate(self.state, op, &self.ctx)?;
        self.state = self.spec.apply(self.state, &plan);
        if let Some(label_fn) = self.trace_label {
            if let Some(stage) = label_fn(op) {
                self.trace.push(stage);
            }
        }
        Ok(self.state)
    }

    pub fn mark_terminal(&mut self, terminal_op: O) {
        if !(self.spec.is_terminal)(self.state) {
            if let Ok(plan) = self.spec.evaluate(self.state, terminal_op, &self.ctx) {
                self.state = self.spec.apply(self.state, &plan);
            }
        }
    }
}

mod decision;
pub use decision::{decide, decide_json, Mode};
