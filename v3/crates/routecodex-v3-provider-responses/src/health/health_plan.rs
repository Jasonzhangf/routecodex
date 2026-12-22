//! Typed decision-plan ports for `routecodex.v3.health.record_and_schedule_probe`.
//!
//! The pure chip adjudicates the failure action once and returns these plan
//! values; the host shell only applies the operation key and never re-derives
//! the streak kind or episode binding from raw facts.

use super::health_types::V3HealthStreakKind;

/// Disjoint tag of [`V3HealthStreakKind`] that strips the policy slot payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthStreakTag {
    None,
    RateLimit,
    PolicySlot,
    Http403,
    ImmediateAuth,
    GenericRecoverable,
}

impl V3HealthStreakKind {
    /// Disjoint tag without the matched policy slot payload.
    pub const fn tag(self) -> V3HealthStreakTag {
        match self {
            Self::None => V3HealthStreakTag::None,
            Self::RateLimit => V3HealthStreakTag::RateLimit,
            Self::PolicySlot(_) => V3HealthStreakTag::PolicySlot,
            Self::Http403 => V3HealthStreakTag::Http403,
            Self::ImmediateAuth => V3HealthStreakTag::ImmediateAuth,
            Self::GenericRecoverable => V3HealthStreakTag::GenericRecoverable,
        }
    }

    /// The resolved kind is the HTTP 429 rate-limit streak.
    pub const fn is_rate_limit(self) -> bool {
        matches!(self, Self::RateLimit)
    }
}

/// Which counted streak a counted failure advances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthStreakCounter {
    PolicySlot,
    Http403,
    ImmediateAuth,
    GenericRecoverable,
}

/// Disjoint kind of streak mutation the pure chip adjudicated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3StreakMutationKind {
    Leave,
    PolicySlot,
    Counted,
    RateLimit,
}

/// Typed streak-mutation plan returned by the pure health circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3StreakMutationPlan {
    /// No history counter mutation.
    Leave,
    /// Retain only the matched policy slot and advance it to `next`.
    PolicySlot { next: u32 },
    /// Clear the other counted streaks, advance `counter` to `next`, and record
    /// the incoming failure fingerprint.
    Counted {
        counter: V3HealthStreakCounter,
        next: u32,
    },
    /// Zero the 403 / auth-quota streaks; drop the fingerprint when the shared
    /// failure streak is already zero.
    RateLimit,
}

impl V3StreakMutationPlan {
    /// Assemble the concrete mutation plan from the adjudicated kind, the counted
    /// counter (when the kind is counted), and the next active streak.
    pub fn from_parts(
        kind: V3StreakMutationKind,
        counter: Option<V3HealthStreakCounter>,
        next: u32,
    ) -> Self {
        match kind {
            V3StreakMutationKind::Leave => Self::Leave,
            V3StreakMutationKind::PolicySlot => Self::PolicySlot { next },
            V3StreakMutationKind::Counted => Self::Counted {
                counter: counter.unwrap_or(V3HealthStreakCounter::GenericRecoverable),
                next,
            },
            V3StreakMutationKind::RateLimit => Self::RateLimit,
        }
    }
}

/// Episode streak binding for the counted failure kinds: the shared episode's
/// failure counter records the same counted streak next value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3EpisodeStreakBinding {
    pub counter: V3HealthStreakCounter,
    pub next: u32,
}
