//! Active key selection control. Provider health and business payloads have no
//! ownership here. Callers supply already eligible identities from one bucket.
use super::select_chip::{
    derive_active_key_member_state, enabled_active_key_operations, evaluate_active_key_transition,
    V3ActiveKeyEnabledOp, V3ActiveKeyOpContext, V3_ACTIVE_KEY_FAILURE_THRESHOLD,
};
use routecodex_v3_config::table_fsm::{decide_one as decide, ordered, position};
use routecodex_v3_config::{V3ActiveKeyFailureAction, V3ActiveKeyPolicy, V3SelectionStrategy};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ActiveKeyMemberOp {
    Select,
    RecordSuccess,
    RecordDeliveryFailure,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyStateTag {
    Unconfigured,
    Active,
    FailingStreak,
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum V3ActiveKeyMemberState {
    Unconfigured,
    Active,
    Degraded { consecutive_failures: u32 },
    Held,
}

impl V3ActiveKeyMemberState {
    pub const fn tag(self) -> V3ActiveKeyStateTag {
        match self {
            Self::Unconfigured => V3ActiveKeyStateTag::Unconfigured,
            Self::Active => V3ActiveKeyStateTag::Active,
            Self::Degraded { .. } => V3ActiveKeyStateTag::FailingStreak,
            Self::Held => V3ActiveKeyStateTag::Held,
        }
    }

    pub const fn with_consecutive_failures(consecutive_failures: u32) -> Self {
        Self::Degraded {
            consecutive_failures,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::Active => "active",
            Self::Degraded { .. } => "degraded",
            Self::Held => "held",
        }
    }

    pub fn consecutive_failures(self) -> u32 {
        match self {
            Self::Degraded {
                consecutive_failures,
            } => consecutive_failures,
            Self::Unconfigured | Self::Active | Self::Held => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyTransitionPlan {
    Select,
    ResetFailure,
    ResetFailureAndBindSession,
    IncrementFailure {
        next_failures: u32,
    },
    ThresholdTransition {
        action: V3ActiveKeyFailureAction,
        next_state: V3ActiveKeyMemberState,
        increment_generation: bool,
        invalidate_sessions: bool,
        persist_hold: bool,
    },
    ReleaseToTail {
        increment_generation: bool,
        reset_failures: bool,
    },
}

impl V3ActiveKeyTransitionPlan {
    pub const fn apply_to(self, state: V3ActiveKeyMemberState) -> V3ActiveKeyMemberState {
        match self {
            Self::Select => state,
            Self::ResetFailure | Self::ResetFailureAndBindSession => V3ActiveKeyMemberState::Active,
            Self::IncrementFailure { next_failures } => V3ActiveKeyMemberState::Degraded {
                consecutive_failures: next_failures,
            },
            Self::ThresholdTransition { next_state, .. } => next_state,
            Self::ReleaseToTail { .. } => V3ActiveKeyMemberState::Active,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3TargetSelectionStrategy {
    ActiveKeyQueue,
    RouteAffinitySticky,
    RouteAffinityHrw,
    DeterministicWeightedSample,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3TargetSchedulerState {
    #[default]
    ScanningBuckets,
    Selected {
        strategy: V3TargetSelectionStrategy,
    },
    TargetExhausted,
}

impl V3TargetSchedulerState {
    pub const fn is_scanning(self) -> bool {
        matches!(self, Self::ScanningBuckets)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3TargetSchedulerTransitionPlan {
    SelectCandidate { strategy: V3TargetSelectionStrategy },
    DropBucketAndContinue,
    ExhaustTarget,
}

impl V3TargetSchedulerTransitionPlan {
    pub const fn selected_strategy(self) -> Option<V3TargetSelectionStrategy> {
        match self {
            Self::SelectCandidate { strategy } => Some(strategy),
            Self::DropBucketAndContinue | Self::ExhaustTarget => None,
        }
    }

    pub const fn into_scheduler_state(self) -> V3TargetSchedulerState {
        match self {
            Self::SelectCandidate { strategy } => V3TargetSchedulerState::Selected { strategy },
            Self::DropBucketAndContinue => V3TargetSchedulerState::ScanningBuckets,
            Self::ExhaustTarget => V3TargetSchedulerState::TargetExhausted,
        }
    }

    pub const fn non_selected_lease_outcome(self) -> V3TargetSelectLeaseOutcome {
        match self {
            Self::DropBucketAndContinue => V3TargetSelectLeaseOutcome::drop_active_bucket(),
            Self::ExhaustTarget | Self::SelectCandidate { .. } => {
                V3TargetSelectLeaseOutcome::exhausted()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V3ScopedFactState {
    #[default]
    NotApplicable,
    Allowed,
    Blocked,
    Unknown,
}

impl V3ScopedFactState {
    pub const fn is_blocked(self) -> bool {
        matches!(self, Self::Blocked | Self::Unknown)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CandidateEligibilityVerdict {
    Eligible,
    ProviderDisabled,
    ProtocolCapabilityIncompatible,
    ProviderExcludedForRequest,
    ExcludedAttemptOrKey,
    SessionBlockedUntilCompact,
    TurnLimitExceeded,
    AccountRotationNotCurrent,
    ActivePoolUnselectable,
    AvailabilityInactive,
    ConcurrencySaturated,
    HealthBlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3DispatchAuthorization {
    dispatch: bool,
}

impl V3DispatchAuthorization {
    pub(crate) const fn reject() -> Self {
        Self { dispatch: false }
    }

    pub(crate) const fn dispatch() -> Self {
        Self { dispatch: true }
    }

    pub const fn allows_dispatch(self) -> bool {
        self.dispatch
    }

    pub const fn is_reject(self) -> bool {
        !self.dispatch
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3TargetSelectLeaseOutcome {
    kind: V3TargetSelectLeaseOutcomeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3TargetSelectLeaseOutcomeKind {
    SelectedAndLeased {
        strategy: V3TargetSelectionStrategy,
        chosen_slot: u16,
        candidate_idx: u16,
        dispatch_authorization: V3DispatchAuthorization,
    },
    DropActiveBucket,
    Exhausted,
}

impl V3TargetSelectLeaseOutcome {
    pub(crate) const fn selected_and_leased(
        strategy: V3TargetSelectionStrategy,
        chosen_slot: u16,
        candidate_idx: u16,
        dispatch_authorization: V3DispatchAuthorization,
    ) -> Self {
        Self {
            kind: V3TargetSelectLeaseOutcomeKind::SelectedAndLeased {
                strategy,
                chosen_slot,
                candidate_idx,
                dispatch_authorization,
            },
        }
    }

    pub(crate) const fn drop_active_bucket() -> Self {
        Self {
            kind: V3TargetSelectLeaseOutcomeKind::DropActiveBucket,
        }
    }

    pub(crate) const fn exhausted() -> Self {
        Self {
            kind: V3TargetSelectLeaseOutcomeKind::Exhausted,
        }
    }

    pub const fn strategy(&self) -> Option<V3TargetSelectionStrategy> {
        match self.kind {
            V3TargetSelectLeaseOutcomeKind::SelectedAndLeased { strategy, .. } => Some(strategy),
            V3TargetSelectLeaseOutcomeKind::DropActiveBucket
            | V3TargetSelectLeaseOutcomeKind::Exhausted => None,
        }
    }

    pub const fn chosen_slot(&self) -> Option<u16> {
        match self.kind {
            V3TargetSelectLeaseOutcomeKind::SelectedAndLeased { chosen_slot, .. } => {
                Some(chosen_slot)
            }
            V3TargetSelectLeaseOutcomeKind::DropActiveBucket
            | V3TargetSelectLeaseOutcomeKind::Exhausted => None,
        }
    }

    pub const fn candidate_idx(&self) -> Option<u16> {
        match self.kind {
            V3TargetSelectLeaseOutcomeKind::SelectedAndLeased { candidate_idx, .. } => {
                Some(candidate_idx)
            }
            V3TargetSelectLeaseOutcomeKind::DropActiveBucket
            | V3TargetSelectLeaseOutcomeKind::Exhausted => None,
        }
    }

    pub const fn dispatch_authorization(&self) -> Option<V3DispatchAuthorization> {
        match self.kind {
            V3TargetSelectLeaseOutcomeKind::SelectedAndLeased {
                dispatch_authorization,
                ..
            } => Some(dispatch_authorization),
            V3TargetSelectLeaseOutcomeKind::DropActiveBucket
            | V3TargetSelectLeaseOutcomeKind::Exhausted => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3ActiveKeyIdentityView {
    pub provider_id: String,
    pub interface_id: String,
    pub model_id: String,
    pub auth_alias: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyIdentityError {
    EmptyField(&'static str),
}

impl std::fmt::Display for V3ActiveKeyIdentityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyField(field) => {
                write!(
                    formatter,
                    "active key identity field `{field}` must not be empty"
                )
            }
        }
    }
}

impl std::error::Error for V3ActiveKeyIdentityError {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct V3ActiveKeyIdentity {
    view: V3ActiveKeyIdentityView,
}

impl std::ops::Deref for V3ActiveKeyIdentity {
    type Target = V3ActiveKeyIdentityView;

    fn deref(&self) -> &Self::Target {
        &self.view
    }
}

impl V3ActiveKeyIdentity {
    pub fn try_new(
        provider_id: impl Into<String>,
        interface_id: impl Into<String>,
        model_id: impl Into<String>,
        auth_alias: impl Into<String>,
    ) -> Result<Self, V3ActiveKeyIdentityError> {
        let view = V3ActiveKeyIdentityView {
            provider_id: provider_id.into(),
            interface_id: interface_id.into(),
            model_id: model_id.into(),
            auth_alias: auth_alias.into(),
        };
        for (field, value) in [
            ("provider_id", view.provider_id.as_str()),
            ("interface_id", view.interface_id.as_str()),
            ("model_id", view.model_id.as_str()),
            ("auth_alias", view.auth_alias.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(V3ActiveKeyIdentityError::EmptyField(field));
            }
        }
        Ok(Self { view })
    }

    pub fn new(
        provider_id: impl Into<String>,
        interface_id: impl Into<String>,
        model_id: impl Into<String>,
        auth_alias: impl Into<String>,
    ) -> Self {
        Self::try_new(provider_id, interface_id, model_id, auth_alias)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<'de> Deserialize<'de> for V3ActiveKeyIdentity {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let view = V3ActiveKeyIdentityView::deserialize(deserializer)?;
        Self::try_new(
            view.provider_id,
            view.interface_id,
            view.model_id,
            view.auth_alias,
        )
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3ActiveKeyScopeView {
    pub listener_id: String,
    pub routing_group_id: String,
    pub pool_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyScopeError {
    EmptyField(&'static str),
}

impl std::fmt::Display for V3ActiveKeyScopeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyField(field) => {
                write!(
                    formatter,
                    "active key scope field `{field}` must not be empty"
                )
            }
        }
    }
}

impl std::error::Error for V3ActiveKeyScopeError {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct V3ActiveKeyScope {
    view: V3ActiveKeyScopeView,
}

impl std::ops::Deref for V3ActiveKeyScope {
    type Target = V3ActiveKeyScopeView;

    fn deref(&self) -> &Self::Target {
        &self.view
    }
}

impl V3ActiveKeyScope {
    pub fn try_new(
        listener_id: impl Into<String>,
        routing_group_id: impl Into<String>,
        pool_id: impl Into<String>,
    ) -> Result<Self, V3ActiveKeyScopeError> {
        let view = V3ActiveKeyScopeView {
            listener_id: listener_id.into(),
            routing_group_id: routing_group_id.into(),
            pool_id: pool_id.into(),
        };
        for (field, value) in [
            ("listener_id", view.listener_id.as_str()),
            ("routing_group_id", view.routing_group_id.as_str()),
            ("pool_id", view.pool_id.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(V3ActiveKeyScopeError::EmptyField(field));
            }
        }
        Ok(Self { view })
    }

    pub fn new(
        listener_id: impl Into<String>,
        routing_group_id: impl Into<String>,
        pool_id: impl Into<String>,
    ) -> Self {
        Self::try_new(listener_id, routing_group_id, pool_id)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<'de> Deserialize<'de> for V3ActiveKeyScope {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let view = V3ActiveKeyScopeView::deserialize(deserializer)?;
        Self::try_new(view.listener_id, view.routing_group_id, view.pool_id)
            .map_err(serde::de::Error::custom)
    }
}

pub struct V3ActiveKeySelectionContext<'a> {
    pub listener_id: &'a str,
    pub session_id: Option<&'a str>,
    pub state: &'a V3ActiveKeySelectionState,
    pub excluded: &'a BTreeSet<V3ActiveKeyIdentity>,
}

pub(super) enum BucketAction {
    Active(V3ActiveKeySelection),
    Sticky(V3ActiveKeyIdentity),
    Hrw,
    Weighted,
    Drop,
    Exhaust,
}

/// Keep the snapshot, the scheduler's decision, and any permitted cursor or
/// cache mutation under one lock. No dispatch or persistence runs here.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_bucket(
    state: &mut super::V3TargetSchedulerState,
    context: Option<&V3ActiveKeySelectionContext<'_>>,
    routing_group: &str,
    pool_id: &str,
    active_pool: bool,
    eligible: &BTreeSet<V3ActiveKeyIdentity>,
    session: Option<&str>,
    now_ms: u64,
    preview: bool,
) -> BucketAction {
    use super::{V3TargetSchedulerTransitionPlan as Plan, V3TargetSelectionStrategy as Strategy};
    let mut store = context.map(|c| c.state.store.lock().expect("active key state lock"));
    let scope = context.filter(|_| active_pool).map(|c| {
        V3ActiveKeyScope::new(
            c.listener_id.to_owned(),
            routing_group.to_owned(),
            pool_id.to_owned(),
        )
    });
    let queue = store
        .as_ref()
        .zip(scope.as_ref())
        .and_then(|(s, key)| s.pools.get(key));
    let active_selection_available = queue.zip(context).is_some_and(|(pool, c)| {
        ordered(&pool.order, |id| pool.available(id, eligible, c.excluded)).is_some()
    });
    let affinity = store.as_ref().and_then(|s| s.route_affinity.as_ref());
    let affinity_plan = affinity
        .zip(context)
        .zip(session)
        .filter(|_| !active_pool)
        .and_then(|((a, c), id)| {
            a.plan_preferred(c.listener_id, routing_group, pool_id, id, eligible, now_ms)
        });
    let facts = super::V3TargetSchedulerOpContext {
        has_bucket: !eligible.is_empty(),
        is_active_pool: active_pool,
        active_selection_available,
        has_session_id: session.is_some(),
        route_affinity_enabled: affinity
            .is_some_and(super::affinity::V3RouteAffinityStore::is_enabled),
        sticky_affinity_hit: affinity_plan.as_ref().is_some_and(|a| a.selected.is_some()),
    };
    let plan = super::resolve_bucket_selection_action(*state, &facts);
    *state = super::apply_target_scheduler_transition(*state, &plan);
    let strategy = match plan {
        Plan::DropBucketAndContinue => return BucketAction::Drop,
        Plan::ExhaustTarget => return BucketAction::Exhaust,
        Plan::SelectCandidate { strategy } => strategy,
    };
    match strategy {
        Strategy::ActiveKeyQueue => {
            let context = context.expect("active queue has a listener store");
            let member = V3ActiveKeySelectionState::choose_member(
                store.as_deref_mut().unwrap(),
                scope.as_ref().unwrap(),
                eligible,
                context.excluded,
                context.session_id,
                preview,
            )
            .expect("configured active pool")
            .expect("member is still available under the selection lock");
            BucketAction::Active(member)
        }
        Strategy::RouteAffinitySticky | Strategy::RouteAffinityHrw => {
            let binding = affinity_plan.expect("affinity requires a session and enabled store");
            if !preview {
                store
                    .as_mut()
                    .unwrap()
                    .route_affinity
                    .as_mut()
                    .unwrap()
                    .apply_preferred(&binding);
            }
            match strategy {
                Strategy::RouteAffinitySticky => BucketAction::Sticky(binding.selected.unwrap().0),
                _ => BucketAction::Hrw,
            }
        }
        Strategy::DeterministicWeightedSample => BucketAction::Weighted,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ActiveKeySelection {
    pub scope: V3ActiveKeyScope,
    pub identity: V3ActiveKeyIdentity,
    transition: u64,
    session_id: Option<String>,
    session_revision: u64,
    retries: u32,
    on_failure: V3ActiveKeyFailureAction,
}

/// Request-local state. Reuse this object for same-key retries; do not choose
/// again or advance assignment cursors when sending another attempt.
#[derive(Debug)]
pub struct V3ActiveKeyEpisode {
    pub selection: V3ActiveKeySelection,
    sends: u64,
    completed_send: u64,
    closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ActiveKeyFailureFeedback {
    pub applied: bool,
    pub stale: bool,
    pub consecutive_failures: u32,
    pub transitioned: bool,
    pub durability_error: Option<String>,
}

impl V3ActiveKeyEpisode {
    pub fn new(selection: V3ActiveKeySelection) -> Self {
        Self {
            selection,
            sends: 0,
            completed_send: 0,
            closed: false,
        }
    }

    /// Call at the actual send boundary, after checking current health and
    /// cancellation. Selection/planning never consumes retry budget.
    pub fn begin_attempt(&mut self) -> Option<()> {
        if !self.can_begin_attempt() {
            return None;
        }
        self.sends += 1;
        Some(())
    }

    pub fn can_begin_attempt(&self) -> bool {
        !self.closed && self.sends <= u64::from(self.selection.retries)
    }

    pub fn can_retry(&self, still_eligible: bool) -> bool {
        !self.closed
            && self.sends > 0
            && self.sends <= u64::from(self.selection.retries)
            && still_eligible
    }

    /// Cancellation or request-local incompatibility closes only the episode.
    /// It must never hold an otherwise usable account.
    pub fn cancel(&mut self) {
        self.closed = true;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct V3ActiveKeyMemberProjection {
    pub identity: V3ActiveKeyIdentity,
    pub state: &'static str,
    pub consecutive_failures: u32,
    pub available_operations: Vec<V3ActiveKeyEnabledOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ActiveKeySnapshot {
    pub scope: V3ActiveKeyScope,
    pub policy: V3ActiveKeyPolicy,
    pub strategy: V3SelectionStrategy,
    pub order: Vec<V3ActiveKeyIdentity>,
    pub held: BTreeSet<V3ActiveKeyIdentity>,
    pub persistence_error: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum V3ActiveKeyStateError {
    #[error("active key scope is not configured")]
    UnknownScope,
    #[error("active key member is not configured in this scope")]
    UnknownMember,
    #[error("active key policy supports active_queue, round_robin, or sticky only")]
    InvalidStrategy,
    #[error("active key state persistence failed: {0}")]
    Persistence(String),
}

#[derive(Debug)]
pub struct V3ActiveKeySelectionState {
    store: Mutex<Store>,
    persistence: Mutex<()>,
    path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderModelFailoverRing {
    pub models: Vec<String>,
    pub active_index: usize,
    pub failed_in_cycle: usize,
    pub exhausted: bool,
}

#[derive(Debug, Default)]
struct Store {
    pools: BTreeMap<V3ActiveKeyScope, Pool>,
    provider_accounts: BTreeMap<String, super::account_rotation::ProviderAccount>,
    model_failovers: BTreeMap<String, V3ProviderModelFailoverRing>,
    retained: BTreeMap<V3ActiveKeyScope, BTreeSet<V3ActiveKeyIdentity>>,
    retained_account_rotations: BTreeMap<String, Vec<String>>,
    retained_model_failovers: BTreeMap<String, String>,
    route_affinity: Option<super::affinity::V3RouteAffinityStore>,
    tick: u64,
    persistence_error: Option<String>,
}

impl V3ActiveKeySelectionState {
    fn lock_store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().expect("active key state lock")
    }

    /// A diagnostic request may describe a different pool configuration. Keep
    /// its reconciliation off the live queue, including retained holds.
    pub(super) fn preview_copy(&self) -> Self {
        let store = self.lock_store();
        Self {
            store: Mutex::new(Store {
                pools: store.pools.clone(),
                retained: store.retained.clone(),
                route_affinity: store.route_affinity.clone(),
                tick: store.tick,
                ..Store::default()
            }),
            ..Self::default()
        }
    }

    pub fn enable_route_affinity(&self, config: super::affinity::V3RouteAffinityConfig) {
        self.lock_store().route_affinity = Some(super::affinity::V3RouteAffinityStore::new(config));
    }

    pub fn route_affinity_enabled(&self) -> bool {
        self.with_route_affinity(|a| a.is_enabled())
            .unwrap_or(false)
    }

    pub fn record_route_affinity_success(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        identity: &V3ActiveKeyIdentity,
        now_ms: u64,
    ) {
        self.with_route_affinity(|a| {
            a.record_success(
                listener_id,
                routing_group_id,
                pool_id,
                session_id,
                identity,
                now_ms,
            )
        });
    }

    pub(super) fn with_route_affinity<R>(
        &self,
        f: impl FnOnce(&mut super::affinity::V3RouteAffinityStore) -> R,
    ) -> Option<R> {
        self.lock_store().route_affinity.as_mut().map(f)
    }

    pub(crate) fn bound_session_counts(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        now_ms: u64,
    ) -> BTreeMap<V3ActiveKeyIdentity, usize> {
        self.with_route_affinity(|a| {
            a.bound_session_counts(listener_id, routing_group_id, pool_id, eligible, now_ms)
        })
        .unwrap_or_default()
    }

    pub(crate) fn bind_provisional_affinity(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        identity: &V3ActiveKeyIdentity,
        now_ms: u64,
    ) {
        self.with_route_affinity(|a| {
            a.bind_if_absent(
                listener_id,
                routing_group_id,
                pool_id,
                session_id,
                identity,
                now_ms,
            )
        });
    }
    pub fn configure_provider_accounts(
        &self,
        providers: &BTreeMap<String, routecodex_v3_config::V3ProviderManifest>,
    ) {
        let mut store = self.lock_store();
        let next: BTreeMap<_, _> = providers
            .iter()
            .filter_map(|(id, provider)| {
                let policy = provider.account_rotation.as_ref()?;
                if !provider.enabled {
                    return None;
                }
                let saved = store
                    .provider_accounts
                    .get(id)
                    .map(|a| a.order())
                    .or_else(|| store.retained_account_rotations.get(id).map(Vec::as_slice));
                let members = reconcile_rotation_order(&policy.members, saved);
                let mut next_policy = policy.clone();
                next_policy.members = members.clone();
                Some((
                    id.clone(),
                    (
                        super::account_rotation::ProviderAccount::new(next_policy),
                        members,
                    ),
                ))
            })
            .collect();
        store.provider_accounts.clear();
        for (id, (account, members)) in next {
            store.retained_account_rotations.insert(id.clone(), members);
            store.provider_accounts.insert(id, account);
        }
    }

    pub fn with_model_failovers<R>(
        &self,
        persist_after: bool,
        f: impl FnOnce(
            &mut BTreeMap<String, V3ProviderModelFailoverRing>,
            &mut BTreeMap<String, String>,
        ) -> (R, bool),
    ) -> R {
        let mut store = self.lock_store();
        let Store {
            model_failovers,
            retained_model_failovers,
            ..
        } = &mut *store;
        let (out, changed) = f(model_failovers, retained_model_failovers);
        drop(store);
        if persist_after && changed {
            let _ = self.persist();
        }
        out
    }

    pub fn preview_provider_accounts<'a>(
        &self,
        provider_ids: impl Iterator<Item = &'a String>,
        now: std::time::Instant,
    ) -> BTreeMap<String, super::V3ProviderAccountSelection> {
        let store = self.lock_store();
        provider_ids
            .filter_map(|id| {
                let account = store.provider_accounts.get(id)?;
                Some((id.clone(), account.preview(id, now)))
            })
            .collect()
    }

    pub fn begin_provider_account_dispatch(
        &self,
        selection: &super::V3ProviderAccountSelection,
        now: std::time::Instant,
    ) -> bool {
        let mut store = self.lock_store();
        let Some((began, expired)) = store
            .provider_accounts
            .get_mut(selection.provider_id())
            .map(|account| account.begin_and_collect_expired(selection, now))
        else {
            return false;
        };
        for alias in &expired {
            invalidate_provider_alias_in_store(&mut store, selection.provider_id(), alias);
        }
        let mutated = !expired.is_empty();
        drop(store);
        if mutated {
            let _ = self.persist();
        }
        began
    }

    pub fn advance_provider_account_after_failure(
        &self,
        selection: &super::V3ProviderAccountSelection,
    ) {
        let mut store = self.lock_store();
        let mutated = store
            .provider_accounts
            .get_mut(selection.provider_id())
            .is_some_and(|account| account.fail(selection));
        drop(store);
        if mutated {
            let _ = self.persist();
        }
    }

    pub fn evict_provider_account_to_tail(&self, provider_id: &str, auth_alias: &str) -> bool {
        let mut store = self.lock_store();
        let Some((evicted, expired)) = store
            .provider_accounts
            .get_mut(provider_id)
            .map(|a| a.evict_to_tail_at(auth_alias, std::time::Instant::now()))
        else {
            return false;
        };
        if evicted {
            invalidate_provider_alias_in_store(&mut store, provider_id, auth_alias);
        }
        expired
            .iter()
            .for_each(|a| invalidate_provider_alias_in_store(&mut store, provider_id, a));
        let mutated = evicted || !expired.is_empty();
        drop(store);
        if mutated {
            let _ = self.persist();
        }
        mutated
    }

    pub fn provider_account_selection_current(
        &self,
        selection: &super::V3ProviderAccountSelection,
        now: std::time::Instant,
    ) -> bool {
        self.lock_store()
            .provider_accounts
            .get(selection.provider_id())
            .is_some_and(|account| account.is_current(selection, now))
    }
}

fn invalidate_provider_alias_in_store(store: &mut Store, provider_id: &str, auth_alias: &str) {
    if let Some(affinity) = store.route_affinity.as_mut() {
        affinity.invalidate_provider_alias(provider_id, auth_alias);
    }
    for pool in store.pools.values_mut() {
        pool.sessions.retain(|_, aff| {
            aff.binding
                .as_ref()
                .is_none_or(|id| !(id.provider_id == provider_id && id.auth_alias == auth_alias))
        });
    }
}

#[derive(Debug, Clone)]
struct Pool {
    policy: V3ActiveKeyPolicy,
    strategy: V3SelectionStrategy,
    order: Vec<V3ActiveKeyIdentity>,
    held: BTreeSet<V3ActiveKeyIdentity>,
    transitions: BTreeMap<V3ActiveKeyIdentity, u64>,
    failures: BTreeMap<V3ActiveKeyIdentity, u32>,
    next: Option<V3ActiveKeyIdentity>,
    sessions: BTreeMap<String, SessionAffinity>,
}

impl Pool {
    fn available(
        &self,
        id: &V3ActiveKeyIdentity,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        excluded: &BTreeSet<V3ActiveKeyIdentity>,
    ) -> bool {
        eligible.contains(id) && !excluded.contains(id) && !self.held.contains(id)
    }
}

#[derive(Clone, Copy)]
enum MemberSource {
    Bound,
    Head,
    Cursor,
}

// @table:decisions object=ActiveKeyMember module=virtual-router-target
// Strategy, eligible binding (when relevant), member source, touch session.
const MEMBER_SELECTION: &[(V3SelectionStrategy, Option<bool>, MemberSource, bool)] = &[
    (
        V3SelectionStrategy::Sticky,
        Some(true),
        MemberSource::Bound,
        true,
    ),
    (
        V3SelectionStrategy::Sticky,
        Some(false),
        MemberSource::Cursor,
        true,
    ),
    (
        V3SelectionStrategy::ActiveQueue,
        None,
        MemberSource::Head,
        false,
    ),
    (
        V3SelectionStrategy::RoundRobin,
        None,
        MemberSource::Cursor,
        false,
    ),
];

struct MemberPlan {
    identity: V3ActiveKeyIdentity,
    next: Option<V3ActiveKeyIdentity>,
    touch_session: bool,
}

#[derive(Debug, Clone)]
struct SessionAffinity {
    binding: Option<V3ActiveKeyIdentity>,
    // A provisional choice must not supersede accepted business success.
    revision: u64,
    used: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Persisted {
    holds: Vec<PersistedPool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    account_rotations: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    model_failovers: BTreeMap<String, String>,
}

fn reconcile_rotation_order(declared: &[String], saved: Option<&[String]>) -> Vec<String> {
    let Some(saved) = saved.filter(|s| !s.is_empty()) else {
        return declared.to_vec();
    };
    let mut merged: Vec<String> = declared
        .iter()
        .filter(|m| !saved.contains(m))
        .cloned()
        .collect();
    for m in saved {
        if declared.contains(m) && !merged.contains(m) {
            merged.push(m.clone());
        }
    }
    merged
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedPool {
    scope: V3ActiveKeyScope,
    held: BTreeSet<V3ActiveKeyIdentity>,
}

impl Default for V3ActiveKeySelectionState {
    fn default() -> Self {
        Self {
            store: Mutex::new(Store::default()),
            persistence: Mutex::new(()),
            path: None,
        }
    }
}

impl V3ActiveKeySelectionState {
    /// Explicit state path supplied by listener construction. Never derive a
    /// production path or silently release holds after malformed state.
    pub fn from_file(path: impl Into<PathBuf>) -> Result<Self, V3ActiveKeyStateError> {
        let path = path.into();
        let (retained, retained_account_rotations, retained_model_failovers) =
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let state: Persisted = serde_json::from_slice(&bytes)
                        .map_err(|error| V3ActiveKeyStateError::Persistence(error.to_string()))?;
                    (
                        state
                            .holds
                            .into_iter()
                            .map(|entry| (entry.scope, entry.held))
                            .collect(),
                        state.account_rotations,
                        state.model_failovers,
                    )
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    (BTreeMap::new(), BTreeMap::new(), BTreeMap::new())
                }
                Err(error) => return Err(V3ActiveKeyStateError::Persistence(error.to_string())),
            };
        Ok(Self {
            store: Mutex::new(Store {
                retained,
                retained_account_rotations,
                retained_model_failovers,
                ..Store::default()
            }),
            persistence: Mutex::new(()),
            path: Some(path),
        })
    }

    /// Universe must be expanded from declared pool targets without request
    /// filters. Membership is intersected here again, never unioned into routes.
    pub fn configure(
        &self,
        scope: V3ActiveKeyScope,
        policy: V3ActiveKeyPolicy,
        strategy: V3SelectionStrategy,
        universe: &[V3ActiveKeyIdentity],
    ) -> Result<(), V3ActiveKeyStateError> {
        if !matches!(
            strategy,
            V3SelectionStrategy::ActiveQueue
                | V3SelectionStrategy::RoundRobin
                | V3SelectionStrategy::Sticky
        ) {
            return Err(V3ActiveKeyStateError::InvalidStrategy);
        }
        let mut order = Vec::new();
        for member in &policy.members {
            for identity in universe {
                if identity.provider_id == member.provider
                    && identity.auth_alias == member.alias
                    && !order.contains(identity)
                {
                    order.push(identity.clone());
                }
            }
        }
        let mut store = self.store.lock().expect("active key state lock");
        let retained = store.retained.get(&scope).cloned().unwrap_or_default();
        let previous = store.pools.remove(&scope);
        let mut pool = previous.unwrap_or_else(|| Pool {
            policy: policy.clone(),
            strategy: strategy.clone(),
            order: order.clone(),
            held: retained,
            transitions: BTreeMap::new(),
            failures: BTreeMap::new(),
            next: None,
            sessions: BTreeMap::new(),
        });
        pool.order.retain(|identity| order.contains(identity));
        for identity in &order {
            if !pool.order.contains(identity) {
                pool.order.push(identity.clone());
            }
            pool.transitions.entry(identity.clone()).or_insert(0);
            pool.failures.entry(identity.clone()).or_insert(0);
        }
        pool.held.retain(|identity| order.contains(identity));
        pool.transitions
            .retain(|identity, _| order.contains(identity));
        pool.failures.retain(|identity, _| order.contains(identity));
        for session in pool.sessions.values_mut() {
            if session
                .binding
                .as_ref()
                .is_some_and(|identity| !order.contains(identity) || pool.held.contains(identity))
            {
                session.binding = None;
            }
        }
        pool.policy = policy;
        pool.strategy = strategy;
        store.pools.insert(scope, pool);
        Ok(())
    }

    fn select_available_member(
        pool: &Pool,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        excluded: &BTreeSet<V3ActiveKeyIdentity>,
        session_id: Option<&str>,
    ) -> Option<MemberPlan> {
        let allowed = |identity: &V3ActiveKeyIdentity| pool.available(identity, eligible, excluded);
        let binding = session_id
            .and_then(|id| pool.sessions.get(id))
            .and_then(|session| session.binding.as_ref())
            .filter(|id| allowed(id));
        let (source, touch_session) = decide(
            MEMBER_SELECTION,
            |(strategy, hit, ..)| {
                *strategy == pool.strategy && hit.is_none_or(|v| v == binding.is_some())
            },
            |(_, _, source, touch)| (*source, *touch),
        )
        .expect("a configured active pool has exactly one member selection rule");
        let (identity, next) = match source {
            MemberSource::Bound => (binding?, None),
            MemberSource::Head => (ordered(&pool.order, allowed)?, None),
            MemberSource::Cursor => {
                let start = pool
                    .next
                    .as_ref()
                    .and_then(|next| position(&pool.order, |id| id == next))
                    .unwrap_or(0);
                let index = position(&pool.order[start..], allowed)
                    .map(|offset| start + offset)
                    .or_else(|| position(&pool.order[..start], allowed))?;
                let next = pool.order[(index + 1) % pool.order.len()].clone();
                (&pool.order[index], Some(next))
            }
        };
        Some(MemberPlan {
            identity: identity.clone(),
            next,
            touch_session,
        })
    }

    /// Read-only preview of `choose`: never mutates `tick`, `pool.next`, or `pool.sessions`.
    pub fn preview_choose(
        &self,
        scope: &V3ActiveKeyScope,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        excluded: &BTreeSet<V3ActiveKeyIdentity>,
        session_id: Option<&str>,
    ) -> Result<Option<V3ActiveKeySelection>, V3ActiveKeyStateError> {
        Self::choose_member(
            &mut self.store.lock().expect("active key state lock"),
            scope,
            eligible,
            excluded,
            session_id,
            true,
        )
    }

    /// `eligible` is one final existing tier/effective-priority bucket. Queue
    /// order and sticky preferences cannot promote a lower-priority candidate.
    pub fn choose(
        &self,
        scope: &V3ActiveKeyScope,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        excluded: &BTreeSet<V3ActiveKeyIdentity>,
        session_id: Option<&str>,
    ) -> Result<Option<V3ActiveKeySelection>, V3ActiveKeyStateError> {
        Self::choose_member(
            &mut self.store.lock().expect("active key state lock"),
            scope,
            eligible,
            excluded,
            session_id,
            false,
        )
    }

    fn choose_member(
        store: &mut Store,
        scope: &V3ActiveKeyScope,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        excluded: &BTreeSet<V3ActiveKeyIdentity>,
        session_id: Option<&str>,
        preview: bool,
    ) -> Result<Option<V3ActiveKeySelection>, V3ActiveKeyStateError> {
        let Store { tick, pools, .. } = store;
        let session_id = session_id.filter(|session| !session.is_empty());
        let pool = pools
            .get_mut(scope)
            .ok_or(V3ActiveKeyStateError::UnknownScope)?;
        let Some(MemberPlan {
            identity: chosen,
            next,
            touch_session,
        }) = Self::select_available_member(pool, eligible, excluded, session_id)
        else {
            return Ok(None);
        };
        if !preview {
            *tick = tick.wrapping_add(1);
            if let Some(next_member) = next {
                pool.next = Some(next_member);
            }
            if let Some(session_id) = session_id.filter(|_| touch_session) {
                let session =
                    pool.sessions
                        .entry(session_id.to_owned())
                        .or_insert(SessionAffinity {
                            binding: None,
                            revision: 0,
                            used: *tick,
                        });
                session.used = *tick;
                if pool.sessions.len() > 4096 {
                    let oldest = pool
                        .sessions
                        .iter()
                        .min_by_key(|(_, session)| session.used)
                        .map(|(id, _)| id.clone())
                        .expect("nonempty sessions");
                    pool.sessions.remove(&oldest);
                }
            }
        }
        Ok(Some(V3ActiveKeySelection {
            scope: scope.clone(),
            transition: pool.transitions[&chosen],
            identity: chosen,
            session_id: session_id.map(str::to_string),
            session_revision: *tick,
            retries: pool.policy.retries,
            on_failure: pool.policy.on_failure,
        }))
    }

    /// Call only after full attempt governance accepted a business result.
    /// A stale success never clears a hold or overwrites a post-release choice.
    pub fn accepted_success(
        &self,
        episode: &mut V3ActiveKeyEpisode,
    ) -> Result<bool, V3ActiveKeyStateError> {
        let episode_dispatch_active =
            !episode.closed && episode.sends > 0 && episode.completed_send != episode.sends;
        let mut store = self.store.lock().expect("active key state lock");
        let Store { tick, pools, .. } = &mut *store;
        let pool = pools
            .get_mut(&episode.selection.scope)
            .ok_or(V3ActiveKeyStateError::UnknownScope)?;
        let selection = &episode.selection;
        let configured = pool.transitions.contains_key(&selection.identity);
        let held = pool.held.contains(&selection.identity);
        let failures = pool.failures.get(&selection.identity).copied().unwrap_or(0);
        let stale = pool.transitions.get(&selection.identity) != Some(&selection.transition);
        let state = derive_active_key_member_state(configured, held, failures);
        let binding = selection
            .session_id
            .as_ref()
            .and_then(|id| pool.sessions.get_mut(id));
        let ctx = V3ActiveKeyOpContext {
            episode_dispatch_active,
            stale,
            on_failure: selection.on_failure,
            sticky: pool.strategy == V3SelectionStrategy::Sticky,
            binding_revision: binding.as_ref().map(|b| b.revision),
            selection_revision: selection.session_revision,
            ..V3ActiveKeyOpContext::default()
        };
        let plan = evaluate_active_key_transition(state, V3ActiveKeyMemberOp::RecordSuccess, &ctx);
        if episode_dispatch_active {
            episode.closed = true;
            episode.completed_send = episode.sends;
        }
        match plan {
            Err(_) => return Ok(false),
            Ok(V3ActiveKeyTransitionPlan::ResetFailure) => {}
            Ok(V3ActiveKeyTransitionPlan::ResetFailureAndBindSession) => {
                let binding = binding.expect("binding selected under the active key lock");
                binding.binding = Some(selection.identity.clone());
                binding.revision = selection.session_revision;
                binding.used = tick.wrapping_add(1);
            }
            _ => unreachable!("invalid success plan"),
        }
        *tick = tick.wrapping_add(1);
        pool.failures.insert(selection.identity.clone(), 0);
        Ok(true)
    }

    /// Consume one failed actual dispatch. The shared streak is independent of
    /// request retry budgets. A generation change makes late outcomes stale.
    pub fn record_delivery_failure(
        &self,
        episode: &mut V3ActiveKeyEpisode,
    ) -> Result<V3ActiveKeyFailureFeedback, V3ActiveKeyStateError> {
        let mut store = self.store.lock().expect("active key state lock");
        let selection = &episode.selection;
        let pool = store
            .pools
            .get_mut(&selection.scope)
            .ok_or(V3ActiveKeyStateError::UnknownScope)?;
        let configured = pool.transitions.contains_key(&selection.identity);
        let held = pool.held.contains(&selection.identity);
        let current_failures = pool.failures.get(&selection.identity).copied().unwrap_or(0);
        let stale = pool.transitions.get(&selection.identity) != Some(&selection.transition);
        let mut feedback = V3ActiveKeyFailureFeedback {
            applied: false,
            stale,
            consecutive_failures: current_failures,
            transitioned: false,
            durability_error: None,
        };
        let episode_dispatch_active =
            !episode.closed && episode.sends > 0 && episode.completed_send != episode.sends;
        let state = derive_active_key_member_state(configured, held, current_failures);
        let ctx = V3ActiveKeyOpContext {
            episode_dispatch_active,
            stale,
            on_failure: selection.on_failure,
            ..V3ActiveKeyOpContext::default()
        };
        let Ok(plan) =
            evaluate_active_key_transition(state, V3ActiveKeyMemberOp::RecordDeliveryFailure, &ctx)
        else {
            episode.closed |= stale;
            return Ok(feedback);
        };
        episode.completed_send = episode.sends;
        feedback.applied = true;
        match plan {
            V3ActiveKeyTransitionPlan::IncrementFailure { next_failures } => {
                pool.failures
                    .insert(selection.identity.clone(), next_failures);
                feedback.consecutive_failures = next_failures;
                Ok(feedback)
            }
            V3ActiveKeyTransitionPlan::ThresholdTransition {
                action,
                increment_generation,
                invalidate_sessions,
                persist_hold,
                ..
            } => {
                pool.failures.insert(selection.identity.clone(), 0);
                feedback.consecutive_failures = V3_ACTIVE_KEY_FAILURE_THRESHOLD;
                feedback.transitioned = true;
                episode.closed = true;
                if increment_generation {
                    *pool
                        .transitions
                        .get_mut(&selection.identity)
                        .expect("known transition") += 1;
                }
                match action {
                    V3ActiveKeyFailureAction::Hold => {
                        pool.held.insert(selection.identity.clone());
                    }
                    V3ActiveKeyFailureAction::Tail => {
                        move_to_tail(pool, &selection.identity);
                    }
                }
                if invalidate_sessions {
                    for session in pool.sessions.values_mut() {
                        if session.binding.as_ref() == Some(&selection.identity) {
                            session.binding = None;
                        }
                    }
                }
                drop(store);
                if persist_hold {
                    if let Err(error) = self.persist() {
                        feedback.durability_error = Some(error.to_string());
                    }
                }
                Ok(feedback)
            }
            _ => unreachable!("invalid delivery failure plan"),
        }
    }

    /// Close only this request's episode. Earlier failures stay counted until
    /// an accepted business success or the fourth-failure transition.
    pub fn close_failure(
        &self,
        episode: &mut V3ActiveKeyEpisode,
    ) -> Result<bool, V3ActiveKeyStateError> {
        let changed = !episode.closed && episode.sends > 0;
        episode.closed = true;
        Ok(changed)
    }

    pub fn release(
        &self,
        scope: &V3ActiveKeyScope,
        identity: &V3ActiveKeyIdentity,
    ) -> Result<bool, V3ActiveKeyStateError> {
        let mut store = self.store.lock().expect("active key state lock");
        let pool = store
            .pools
            .get_mut(scope)
            .ok_or(V3ActiveKeyStateError::UnknownScope)?;
        if !pool.transitions.contains_key(identity) {
            return Err(V3ActiveKeyStateError::UnknownMember);
        }
        let state = derive_active_key_member_state(
            true,
            pool.held.contains(identity),
            pool.failures.get(identity).copied().unwrap_or(0),
        );
        let ctx = V3ActiveKeyOpContext {
            on_failure: pool.policy.on_failure,
            ..V3ActiveKeyOpContext::default()
        };
        let changed =
            match evaluate_active_key_transition(state, V3ActiveKeyMemberOp::Release, &ctx) {
                Ok(V3ActiveKeyTransitionPlan::ReleaseToTail {
                    increment_generation,
                    reset_failures,
                }) => {
                    let removed = pool.held.remove(identity);
                    if removed {
                        if increment_generation {
                            *pool
                                .transitions
                                .get_mut(identity)
                                .expect("known transition") += 1;
                        }
                        if reset_failures {
                            pool.failures.insert(identity.clone(), 0);
                        }
                        move_to_tail(pool, identity);
                    }
                    removed
                }
                _ => false,
            };
        drop(store);
        // Retry persistence even for an idempotent release after a prior I/O error.
        self.persist()?;
        Ok(changed)
    }

    pub fn member_projections(
        &self,
        scope: &V3ActiveKeyScope,
    ) -> Result<Vec<V3ActiveKeyMemberProjection>, V3ActiveKeyStateError> {
        let store = self.store.lock().expect("active key state lock");
        let pool = store
            .pools
            .get(scope)
            .ok_or(V3ActiveKeyStateError::UnknownScope)?;
        let ctx = V3ActiveKeyOpContext {
            on_failure: pool.policy.on_failure,
            ..V3ActiveKeyOpContext::default()
        };
        Ok(pool
            .order
            .iter()
            .map(|identity| {
                let state = derive_active_key_member_state(
                    pool.transitions.contains_key(identity),
                    pool.held.contains(identity),
                    pool.failures.get(identity).copied().unwrap_or(0),
                );
                V3ActiveKeyMemberProjection {
                    identity: identity.clone(),
                    state: state.label(),
                    consecutive_failures: state.consecutive_failures(),
                    available_operations: enabled_active_key_operations(state, &ctx),
                }
            })
            .collect())
    }

    pub fn snapshot(
        &self,
        scope: &V3ActiveKeyScope,
    ) -> Result<V3ActiveKeySnapshot, V3ActiveKeyStateError> {
        let store = self.store.lock().expect("active key state lock");
        let pool = store
            .pools
            .get(scope)
            .ok_or(V3ActiveKeyStateError::UnknownScope)?;
        Ok(V3ActiveKeySnapshot {
            scope: scope.clone(),
            policy: pool.policy.clone(),
            strategy: pool.strategy.clone(),
            order: pool.order.clone(),
            held: pool.held.clone(),
            persistence_error: store.persistence_error.clone(),
        })
    }

    pub fn selectable(&self, scope: &V3ActiveKeyScope, identity: &V3ActiveKeyIdentity) -> bool {
        let store = self.store.lock().expect("active key state lock");
        store.pools.get(scope).is_some_and(|pool| {
            pool.transitions.contains_key(identity) && !pool.held.contains(identity)
        })
    }

    /// A tail member is eligible for a new request, but an old episode must not
    /// send another retry after a concurrent threshold or manual release.
    pub fn selection_current(&self, selection: &V3ActiveKeySelection) -> bool {
        let store = self.store.lock().expect("active key state lock");
        store.pools.get(&selection.scope).is_some_and(|pool| {
            pool.transitions.get(&selection.identity) == Some(&selection.transition)
                && !pool.held.contains(&selection.identity)
        })
    }

    fn persist(&self) -> Result<(), V3ActiveKeyStateError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        // Serialize disk writers, but never hold the selection lock over I/O.
        // Snapshot after acquiring this lock so older writes cannot undo release.
        let _writer = self
            .persistence
            .lock()
            .expect("active key persistence lock");
        let mut store = self.lock_store();
        let holds = store
            .pools
            .iter()
            .map(|(scope, pool)| (scope.clone(), pool.held.clone()))
            .collect::<Vec<_>>();
        for (scope, held) in holds {
            store.retained.insert(scope, held);
        }
        let rotations = store
            .provider_accounts
            .iter()
            .map(|(id, a)| (id.clone(), a.order().to_vec()))
            .collect::<Vec<_>>();
        for (id, order) in rotations {
            store.retained_account_rotations.insert(id, order);
        }
        let state = Persisted {
            holds: store
                .retained
                .iter()
                .map(|(scope, held)| PersistedPool {
                    scope: scope.clone(),
                    held: held.clone(),
                })
                .collect(),
            account_rotations: store.retained_account_rotations.clone(),
            model_failovers: store.retained_model_failovers.clone(),
        };
        drop(store);
        let result = write_state(path, &state);
        let mut store = self.lock_store();
        store.persistence_error = result.as_ref().err().map(ToString::to_string);
        result.map_err(|error| V3ActiveKeyStateError::Persistence(error.to_string()))
    }
}

fn move_to_tail(pool: &mut Pool, identity: &V3ActiveKeyIdentity) {
    let rotating = matches!(
        pool.strategy,
        V3SelectionStrategy::RoundRobin | V3SelectionStrategy::Sticky
    );
    if rotating {
        if let Some(start) = pool
            .next
            .as_ref()
            .and_then(|next| pool.order.iter().position(|member| member == next))
        {
            pool.order.rotate_left(start);
        }
    }
    pool.order.retain(|member| member != identity);
    pool.order.push(identity.clone());
    if rotating {
        pool.next = pool.order.first().cloned();
    }
}

fn write_state(path: &Path, state: &Persisted) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("active-keys.tmp");
    let result = (|| {
        std::fs::write(&temporary, serde_json::to_vec(state)?)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}
