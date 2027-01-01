// @chip:circuit-pure
//! `ProviderHealth` and `ActiveKeySlot` cyclic routing state machines.

use crate::sealed::ObjectStateSpec;
use pipeline_runtime::operators::fsm::TransitionRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderHealthState {
    Healthy,
    Degraded,
    CoolingDown,
    HalfOpenProbe,
    Disabled,
}

impl ObjectStateSpec for ProviderHealthState {
    const INITIAL: Self = Self::Healthy;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderHealthEvent {
    RecordSuccess,
    RecordTransientError,
    TripCooldown,
    ProbeElapsed,
    ProbeSuccess,
    ProbeFail,
    Disable,
    Enable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderHealthAction {
    KeepHealthy,
    MarkDegraded,
    EnterCooldown,
    AllowProbe,
    RecoverHealthy,
    DisableProvider,
    ReenableProvider,
}

// @table:transitions id=v4.transitions.provider_health object=ProviderHealth initial=Healthy terminal=Disabled
pub const PROVIDER_HEALTH_TRANSITIONS: &[TransitionRow<
    ProviderHealthState,
    ProviderHealthEvent,
    ProviderHealthAction,
>] = &[
    TransitionRow {
        from: ProviderHealthState::Healthy,
        on: ProviderHealthEvent::RecordSuccess,
        to: ProviderHealthState::Healthy,
        action: ProviderHealthAction::KeepHealthy,
    },
    TransitionRow {
        from: ProviderHealthState::Healthy,
        on: ProviderHealthEvent::RecordTransientError,
        to: ProviderHealthState::Degraded,
        action: ProviderHealthAction::MarkDegraded,
    },
    TransitionRow {
        from: ProviderHealthState::Healthy,
        on: ProviderHealthEvent::TripCooldown,
        to: ProviderHealthState::CoolingDown,
        action: ProviderHealthAction::EnterCooldown,
    },
    TransitionRow {
        from: ProviderHealthState::Healthy,
        on: ProviderHealthEvent::Disable,
        to: ProviderHealthState::Disabled,
        action: ProviderHealthAction::DisableProvider,
    },
    TransitionRow {
        from: ProviderHealthState::Degraded,
        on: ProviderHealthEvent::RecordSuccess,
        to: ProviderHealthState::Healthy,
        action: ProviderHealthAction::RecoverHealthy,
    },
    TransitionRow {
        from: ProviderHealthState::Degraded,
        on: ProviderHealthEvent::TripCooldown,
        to: ProviderHealthState::CoolingDown,
        action: ProviderHealthAction::EnterCooldown,
    },
    TransitionRow {
        from: ProviderHealthState::Degraded,
        on: ProviderHealthEvent::Disable,
        to: ProviderHealthState::Disabled,
        action: ProviderHealthAction::DisableProvider,
    },
    TransitionRow {
        from: ProviderHealthState::CoolingDown,
        on: ProviderHealthEvent::TripCooldown,
        to: ProviderHealthState::CoolingDown,
        action: ProviderHealthAction::EnterCooldown,
    },
    TransitionRow {
        from: ProviderHealthState::CoolingDown,
        on: ProviderHealthEvent::ProbeElapsed,
        to: ProviderHealthState::HalfOpenProbe,
        action: ProviderHealthAction::AllowProbe,
    },
    TransitionRow {
        from: ProviderHealthState::CoolingDown,
        on: ProviderHealthEvent::Disable,
        to: ProviderHealthState::Disabled,
        action: ProviderHealthAction::DisableProvider,
    },
    TransitionRow {
        from: ProviderHealthState::HalfOpenProbe,
        on: ProviderHealthEvent::ProbeSuccess,
        to: ProviderHealthState::Healthy,
        action: ProviderHealthAction::RecoverHealthy,
    },
    TransitionRow {
        from: ProviderHealthState::HalfOpenProbe,
        on: ProviderHealthEvent::ProbeFail,
        to: ProviderHealthState::CoolingDown,
        action: ProviderHealthAction::EnterCooldown,
    },
    TransitionRow {
        from: ProviderHealthState::HalfOpenProbe,
        on: ProviderHealthEvent::TripCooldown,
        to: ProviderHealthState::CoolingDown,
        action: ProviderHealthAction::EnterCooldown,
    },
    TransitionRow {
        from: ProviderHealthState::HalfOpenProbe,
        on: ProviderHealthEvent::Disable,
        to: ProviderHealthState::Disabled,
        action: ProviderHealthAction::DisableProvider,
    },
    TransitionRow {
        from: ProviderHealthState::Disabled,
        on: ProviderHealthEvent::Enable,
        to: ProviderHealthState::Healthy,
        action: ProviderHealthAction::ReenableProvider,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveKeySlotState {
    Idle,
    Leased,
    CoolingDown,
}

impl ObjectStateSpec for ActiveKeySlotState {
    const INITIAL: Self = Self::Idle;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveKeySlotEvent {
    Lease,
    Release,
    TripCooldown,
    CooldownElapsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveKeySlotAction {
    GrantLease,
    ReturnIdle,
    HoldCooldown,
    ResetIdle,
}

// @table:transitions id=v4.transitions.active_key_slot object=ActiveKeySlot initial=Idle terminal=Idle
pub const ACTIVE_KEY_SLOT_TRANSITIONS: &[TransitionRow<
    ActiveKeySlotState,
    ActiveKeySlotEvent,
    ActiveKeySlotAction,
>] = &[
    TransitionRow {
        from: ActiveKeySlotState::Idle,
        on: ActiveKeySlotEvent::Lease,
        to: ActiveKeySlotState::Leased,
        action: ActiveKeySlotAction::GrantLease,
    },
    TransitionRow {
        from: ActiveKeySlotState::Idle,
        on: ActiveKeySlotEvent::TripCooldown,
        to: ActiveKeySlotState::CoolingDown,
        action: ActiveKeySlotAction::HoldCooldown,
    },
    TransitionRow {
        from: ActiveKeySlotState::Leased,
        on: ActiveKeySlotEvent::Release,
        to: ActiveKeySlotState::Idle,
        action: ActiveKeySlotAction::ReturnIdle,
    },
    TransitionRow {
        from: ActiveKeySlotState::Leased,
        on: ActiveKeySlotEvent::TripCooldown,
        to: ActiveKeySlotState::CoolingDown,
        action: ActiveKeySlotAction::HoldCooldown,
    },
    TransitionRow {
        from: ActiveKeySlotState::CoolingDown,
        on: ActiveKeySlotEvent::CooldownElapsed,
        to: ActiveKeySlotState::Idle,
        action: ActiveKeySlotAction::ResetIdle,
    },
];
