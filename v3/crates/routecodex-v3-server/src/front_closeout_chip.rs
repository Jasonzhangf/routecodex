// @chip:circuit-pure
//! Pure zero-branch `StaticChain` closeout decision circuit
//! (`routecodex.v3.server.front_closeout`) driven by `@table:decisions`,
//! shared `L0` PLA chip `routecodex.v3.l0.decide_flag_pla`, and AppSDK
//! combinational operators (`cmp`, `logic`, `lut`, `mux`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_config::table_fsm::decide_one;
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_decide_flag_pla, V3L0FlagPlaPolicy, V3L0FlagPlaRow,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum V3FrontCloseoutCyclePhase {
    #[default]
    Idle,
    RequestActive,
    ResponseActive,
    SuppressedOpen,
    DeferredExecClose,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3FrontCloseoutCycleOp {
    StartRequest,
    StartResponse,
    SuppressRestartFrame,
    CloseForExec,
    CommitDeferredExecClose,
    AbortWithoutResponse,
    ForceClose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3FrontCloseoutHotInput {
    pub phase: V3FrontCloseoutCyclePhase,
    pub op: V3FrontCloseoutCycleOp,
    pub closed: bool,
    pub transport_wrote: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3FrontCloseoutTransition {
    pub next_phase: V3FrontCloseoutCyclePhase,
    pub mark_closed_atomic: bool,
    pub accepted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrontCloseoutIngressGuardAction {
    Proceed,
    RejectKeepPhase,
    RollbackToSuppressedOpen,
}

pub(crate) type FrontCloseoutExecDeferralRow = (
    V3FrontCloseoutCycleOp,
    Option<bool>,
    Option<V3FrontCloseoutTransition>,
);

pub(crate) type FrontCloseoutPhaseSettleRow = (
    V3FrontCloseoutCycleOp,
    Option<bool>,
    Option<V3FrontCloseoutCyclePhase>,
);

// @table:decisions object=FrontCloseoutIngressPla module=server
#[rustfmt::skip]
const DEFAULT_FRONT_CLOSEOUT_INGRESS_PLA_ROWS: &[V3L0FlagPlaRow<FrontCloseoutIngressGuardAction>] = &[
    (&[Some(true),  None,        None       ], FrontCloseoutIngressGuardAction::RejectKeepPhase),
    (&[Some(false), Some(true),  None       ], FrontCloseoutIngressGuardAction::RejectKeepPhase),
    (&[Some(false), Some(false), Some(true) ], FrontCloseoutIngressGuardAction::RollbackToSuppressedOpen),
    (&[Some(false), Some(false), Some(false)], FrontCloseoutIngressGuardAction::Proceed),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrontCloseoutIngressProjection {
    Proceed,
    RejectKeepPhase,
    RollbackToSuppressedOpen,
}

// @table:decisions object=FrontCloseoutIngressProjection module=server
const FRONT_CLOSEOUT_INGRESS_ACTION_TABLE: &[(
    FrontCloseoutIngressGuardAction,
    FrontCloseoutIngressProjection,
)] = &[
    (
        FrontCloseoutIngressGuardAction::Proceed,
        FrontCloseoutIngressProjection::Proceed,
    ),
    (
        FrontCloseoutIngressGuardAction::RejectKeepPhase,
        FrontCloseoutIngressProjection::RejectKeepPhase,
    ),
    (
        FrontCloseoutIngressGuardAction::RollbackToSuppressedOpen,
        FrontCloseoutIngressProjection::RollbackToSuppressedOpen,
    ),
];

// @table:decisions object=FrontCloseoutExecDeferral module=server
const DEFAULT_FRONT_CLOSEOUT_EXEC_DEFERRAL_ROWS: &[FrontCloseoutExecDeferralRow] = &[
    (
        V3FrontCloseoutCycleOp::CloseForExec,
        Some(true),
        Some(V3FrontCloseoutTransition {
            next_phase: V3FrontCloseoutCyclePhase::DeferredExecClose,
            mark_closed_atomic: false,
            accepted: false,
        }),
    ),
    (
        V3FrontCloseoutCycleOp::CloseForExec,
        Some(false),
        Some(V3FrontCloseoutTransition {
            next_phase: V3FrontCloseoutCyclePhase::Closed,
            mark_closed_atomic: true,
            accepted: true,
        }),
    ),
    (
        V3FrontCloseoutCycleOp::CommitDeferredExecClose,
        None,
        Some(V3FrontCloseoutTransition {
            next_phase: V3FrontCloseoutCyclePhase::Closed,
            mark_closed_atomic: true,
            accepted: true,
        }),
    ),
    (V3FrontCloseoutCycleOp::StartRequest, None, None),
    (V3FrontCloseoutCycleOp::StartResponse, None, None),
    (V3FrontCloseoutCycleOp::SuppressRestartFrame, None, None),
    (V3FrontCloseoutCycleOp::AbortWithoutResponse, None, None),
    (V3FrontCloseoutCycleOp::ForceClose, None, None),
];

// @table:decisions object=FrontCloseoutPhaseSettle module=server
const DEFAULT_FRONT_CLOSEOUT_PHASE_SETTLE_ROWS: &[FrontCloseoutPhaseSettleRow] = &[
    (
        V3FrontCloseoutCycleOp::StartRequest,
        None,
        Some(V3FrontCloseoutCyclePhase::RequestActive),
    ),
    (V3FrontCloseoutCycleOp::StartResponse, Some(true), None),
    (
        V3FrontCloseoutCycleOp::StartResponse,
        Some(false),
        Some(V3FrontCloseoutCyclePhase::ResponseActive),
    ),
    (
        V3FrontCloseoutCycleOp::SuppressRestartFrame,
        None,
        Some(V3FrontCloseoutCyclePhase::SuppressedOpen),
    ),
    (
        V3FrontCloseoutCycleOp::AbortWithoutResponse,
        None,
        Some(V3FrontCloseoutCyclePhase::Closed),
    ),
    (
        V3FrontCloseoutCycleOp::ForceClose,
        None,
        Some(V3FrontCloseoutCyclePhase::Closed),
    ),
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3FrontCloseoutColdPolicy {
    pub ingress_pla_rows: &'static [V3L0FlagPlaRow<FrontCloseoutIngressGuardAction>],
    pub exec_deferral_rows: &'static [FrontCloseoutExecDeferralRow],
    pub phase_settle_rows: &'static [FrontCloseoutPhaseSettleRow],
}

pub(crate) const DEFAULT_FRONT_CLOSEOUT_COLD_POLICY: V3FrontCloseoutColdPolicy =
    V3FrontCloseoutColdPolicy {
        ingress_pla_rows: DEFAULT_FRONT_CLOSEOUT_INGRESS_PLA_ROWS,
        exec_deferral_rows: DEFAULT_FRONT_CLOSEOUT_EXEC_DEFERRAL_ROWS,
        phase_settle_rows: DEFAULT_FRONT_CLOSEOUT_PHASE_SETTLE_ROWS,
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrontCloseoutGuardedPort {
    hot: V3FrontCloseoutHotInput,
    short_circuit: Option<V3FrontCloseoutTransition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrontCloseoutActiveOpPort {
    hot: V3FrontCloseoutHotInput,
    short_circuit: Option<V3FrontCloseoutTransition>,
}

const _: () = assert!(std::mem::size_of::<V3FrontCloseoutHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<FrontCloseoutGuardedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<FrontCloseoutActiveOpPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3FrontCloseoutTransition>() <= 128);

impl V3L0FlagPlaPolicy<V3FrontCloseoutHotInput, FrontCloseoutGuardedPort>
    for V3FrontCloseoutColdPolicy
{
    type Decision = FrontCloseoutIngressGuardAction;
    type Flags = [bool; 3];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        self.ingress_pla_rows
    }

    fn extract_flags(&self, input: &V3FrontCloseoutHotInput) -> Self::Flags {
        let suppress_when_closed = logic::and(
            cmp::eq(input.op, V3FrontCloseoutCycleOp::SuppressRestartFrame),
            input.closed,
        );
        let commit_outside_deferred = logic::and(
            cmp::eq(input.op, V3FrontCloseoutCycleOp::CommitDeferredExecClose),
            cmp::ne(input.phase, V3FrontCloseoutCyclePhase::DeferredExecClose),
        );
        let commit_after_transport_write = logic::and3(
            cmp::eq(input.op, V3FrontCloseoutCycleOp::CommitDeferredExecClose),
            cmp::eq(input.phase, V3FrontCloseoutCyclePhase::DeferredExecClose),
            input.transport_wrote,
        );
        [
            suppress_when_closed,
            commit_outside_deferred,
            commit_after_transport_write,
        ]
    }

    fn project_pla_output(
        &self,
        hot: V3FrontCloseoutHotInput,
        action: Self::Decision,
    ) -> Result<FrontCloseoutGuardedPort, String> {
        let projection = decide_one(
            FRONT_CLOSEOUT_INGRESS_ACTION_TABLE,
            |(candidate, _)| cmp::eq(*candidate, action),
            |(_, projection)| *projection,
        )
        .map_err(|_| "front closeout ingress action table incomplete".to_string())?;
        let is_proceed = cmp::eq(projection, FrontCloseoutIngressProjection::Proceed);
        let is_keep_phase = cmp::eq(projection, FrontCloseoutIngressProjection::RejectKeepPhase);
        let next_phase = mux::mux2(
            is_keep_phase,
            V3FrontCloseoutCyclePhase::SuppressedOpen,
            hot.phase,
        );
        let short_circuit = mux::mux2(
            is_proceed,
            None,
            Some(V3FrontCloseoutTransition {
                next_phase,
                mark_closed_atomic: false,
                accepted: false,
            }),
        );
        Ok(FrontCloseoutGuardedPort { hot, short_circuit })
    }

    fn pla_error(&self) -> &'static str {
        "front closeout ingress PLA table incomplete or ambiguous"
    }
}

fn chip_front_evaluate_exec_deferral(
    cold: &V3FrontCloseoutColdPolicy,
    port: FrontCloseoutGuardedPort,
) -> Result<FrontCloseoutActiveOpPort, String> {
    let short_circuit = mux::mux_opt_lazy(
        port.short_circuit,
        |existing| Ok(Some(existing)),
        || {
            let can_defer = logic::and(
                logic::or(
                    cmp::eq(port.hot.phase, V3FrontCloseoutCyclePhase::SuppressedOpen),
                    cmp::eq(port.hot.phase, V3FrontCloseoutCyclePhase::DeferredExecClose),
                ),
                logic::not(port.hot.transport_wrote),
            );
            decide_one(
                cold.exec_deferral_rows,
                |(op, defer_cell, _)| {
                    logic::and(
                        cmp::eq(*op, port.hot.op),
                        lut::cell_eq(*defer_cell, can_defer),
                    )
                },
                |(_, _, outcome)| *outcome,
            )
            .map_err(|_| "front closeout exec deferral table incomplete or ambiguous".to_string())
        },
    )?;
    Ok(FrontCloseoutActiveOpPort {
        hot: port.hot,
        short_circuit,
    })
}

fn chip_front_settle_phase(
    cold: &V3FrontCloseoutColdPolicy,
    port: FrontCloseoutActiveOpPort,
) -> Result<V3FrontCloseoutTransition, String> {
    mux::mux_opt_lazy(port.short_circuit, Ok, || {
        let protected_phase = logic::or3(
            cmp::eq(port.hot.phase, V3FrontCloseoutCyclePhase::SuppressedOpen),
            cmp::eq(port.hot.phase, V3FrontCloseoutCyclePhase::DeferredExecClose),
            cmp::eq(port.hot.phase, V3FrontCloseoutCyclePhase::Closed),
        );
        let phase_override = decide_one(
            cold.phase_settle_rows,
            |(op, protected_cell, _)| {
                logic::and(
                    cmp::eq(*op, port.hot.op),
                    lut::cell_eq(*protected_cell, protected_phase),
                )
            },
            |(_, _, next)| *next,
        )
        .map_err(|_| "front closeout phase settle table incomplete or ambiguous".to_string())?;
        let next_phase = mux::mux_opt(phase_override, port.hot.phase);
        Ok(V3FrontCloseoutTransition {
            next_phase,
            mark_closed_atomic: cmp::eq(next_phase, V3FrontCloseoutCyclePhase::Closed),
            accepted: true,
        })
    })
}

#[compile_chips(typed)]
pub(crate) fn v3_server_front_closeout_circuit(
) -> impl CompositeChip<V3FrontCloseoutColdPolicy, V3FrontCloseoutHotInput, V3FrontCloseoutTransition>
{
    StaticChain::bind_chips(
        "routecodex.v3.server.front_closeout",
        "front-closeout-op",
        "front-closeout-decision",
        [
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "front-closeout-op",
                "front-closeout-guarded",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
            Chip::new(
                "evaluate_exec_deferral",
                "front-closeout-guarded",
                "front-closeout-active-op",
                Effect::Pure,
                chip_front_evaluate_exec_deferral,
            ),
            Chip::new(
                "settle_closeout_phase",
                "front-closeout-active-op",
                "front-closeout-decision",
                Effect::Pure,
                chip_front_settle_phase,
            ),
        ],
    )
}
