use routecodex_v3_config::table_fsm::{decide_one, DecisionError};
use routecodex_v3_config::V3ProviderAccountRotation;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct V3ProviderAccountSelection {
    provider_id: String,
    alias: String,
    active_aliases: Vec<String>,
    active_size: usize,
    generation: u64,
}

impl V3ProviderAccountSelection {
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn active_aliases(&self) -> &[String] {
        &self.active_aliases
    }

    pub fn active_size(&self) -> usize {
        self.active_size
    }

    pub fn contains(&self, alias: &str) -> bool {
        self.active_aliases.iter().any(|item| item == alias)
    }

    pub fn for_alias(&self, alias: &str) -> Option<Self> {
        self.contains(alias).then(|| {
            let mut next = self.clone();
            next.alias = alias.to_string();
            next
        })
    }
}

fn opt_eq(required: Option<bool>, value: bool) -> bool {
    required.is_none_or(|r| r == value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountRotationPreviewAction {
    KeepCurrent,
    AdvanceToNext,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct AccountRotationPreviewRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    has_multiple_members: Option<bool>,
    window_expired: Option<bool>,
    action: AccountRotationPreviewAction,
}

// @table:decisions object=AccountRotationPreview module=virtual-router-target
const ACCOUNT_ROTATION_PREVIEW_RULES: &[AccountRotationPreviewRule] = &[
    AccountRotationPreviewRule {
        state: "Active",
        fact: "single_member",
        op: "KeepCurrent",
        has_multiple_members: Some(false),
        window_expired: None,
        action: AccountRotationPreviewAction::KeepCurrent,
    },
    AccountRotationPreviewRule {
        state: "Active",
        fact: "multi_member_within_window",
        op: "KeepCurrent",
        has_multiple_members: Some(true),
        window_expired: Some(false),
        action: AccountRotationPreviewAction::KeepCurrent,
    },
    AccountRotationPreviewRule {
        state: "Active",
        fact: "multi_member_window_expired",
        op: "AdvanceToNext",
        has_multiple_members: Some(true),
        window_expired: Some(true),
        action: AccountRotationPreviewAction::AdvanceToNext,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountRotationBeginAction {
    Reject,
    RotateAndStart,
    KeepAndStart,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct AccountRotationBeginRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    preview_matches: Option<bool>,
    generation_changed: Option<bool>,
    action: AccountRotationBeginAction,
}

// @table:decisions object=AccountRotationBegin module=virtual-router-target
const ACCOUNT_ROTATION_BEGIN_RULES: &[AccountRotationBeginRule] = &[
    AccountRotationBeginRule {
        state: "Dispatching",
        fact: "stale_selection_preview_mismatch",
        op: "Reject",
        preview_matches: Some(false),
        generation_changed: None,
        action: AccountRotationBeginAction::Reject,
    },
    AccountRotationBeginRule {
        state: "Dispatching",
        fact: "generation_advanced",
        op: "RotateAndStart",
        preview_matches: Some(true),
        generation_changed: Some(true),
        action: AccountRotationBeginAction::RotateAndStart,
    },
    AccountRotationBeginRule {
        state: "Dispatching",
        fact: "current_generation",
        op: "KeepAndStart",
        preview_matches: Some(true),
        generation_changed: Some(false),
        action: AccountRotationBeginAction::KeepAndStart,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountRotationFailAction {
    Noop,
    AdvanceAndReset,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct AccountRotationFailRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    generation_matches: Option<bool>,
    alias_matches: Option<bool>,
    single_active_slot: Option<bool>,
    has_multiple_members: Option<bool>,
    action: AccountRotationFailAction,
}

// @table:decisions object=AccountRotationFail module=virtual-router-target
const ACCOUNT_ROTATION_FAIL_RULES: &[AccountRotationFailRule] = &[
    AccountRotationFailRule {
        state: "Active",
        fact: "stale_generation",
        op: "Noop",
        generation_matches: Some(false),
        alias_matches: None,
        single_active_slot: None,
        has_multiple_members: None,
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "alias_mismatch",
        op: "Noop",
        generation_matches: Some(true),
        alias_matches: Some(false),
        single_active_slot: None,
        has_multiple_members: None,
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "sliding_window_ignores_single_failure",
        op: "Noop",
        generation_matches: Some(true),
        alias_matches: Some(true),
        single_active_slot: Some(false),
        has_multiple_members: None,
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "single_member",
        op: "Noop",
        generation_matches: Some(true),
        alias_matches: Some(true),
        single_active_slot: Some(true),
        has_multiple_members: Some(false),
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "current_member_failed",
        op: "AdvanceAndReset",
        generation_matches: Some(true),
        alias_matches: Some(true),
        single_active_slot: Some(true),
        has_multiple_members: Some(true),
        action: AccountRotationFailAction::AdvanceAndReset,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountRotationEvictAction {
    Noop,
    MoveToTailAndPromote,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct AccountRotationEvictRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    in_active_window: Option<bool>,
    has_standby: Option<bool>,
    action: AccountRotationEvictAction,
}

// @table:decisions object=AccountRotationEvict module=virtual-router-target
const ACCOUNT_ROTATION_EVICT_RULES: &[AccountRotationEvictRule] = &[
    AccountRotationEvictRule {
        state: "Active",
        fact: "alias_outside_active_window",
        op: "Noop",
        in_active_window: Some(false),
        has_standby: None,
        action: AccountRotationEvictAction::Noop,
    },
    AccountRotationEvictRule {
        state: "Active",
        fact: "no_standby_members",
        op: "Noop",
        in_active_window: Some(true),
        has_standby: Some(false),
        action: AccountRotationEvictAction::Noop,
    },
    AccountRotationEvictRule {
        state: "Active",
        fact: "evict_active_key_to_tail",
        op: "MoveToTailAndPromote",
        in_active_window: Some(true),
        has_standby: Some(true),
        action: AccountRotationEvictAction::MoveToTailAndPromote,
    },
];

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ProviderAccount {
    order: Vec<String>,
    active_size: usize,
    period_ms: Option<u64>,
    generation: u64,
    started: BTreeMap<String, Instant>,
}

impl ProviderAccount {
    pub(super) fn new(policy: V3ProviderAccountRotation) -> Self {
        let active_size = policy
            .active_size
            .unwrap_or(1)
            .clamp(1, policy.members.len().max(1));
        Self {
            order: policy.members,
            active_size,
            period_ms: policy.period_ms,
            generation: 0,
            started: BTreeMap::new(),
        }
    }

    pub(super) fn preview(&self, provider_id: &str, now: Instant) -> V3ProviderAccountSelection {
        self.preview_with_rules(ACCOUNT_ROTATION_PREVIEW_RULES, provider_id, now)
            .expect("account rotation preview table must resolve uniquely")
    }

    fn rotate_expired(&mut self, now: Instant) -> Vec<String> {
        let expired = self.expired_in_window(now);
        if self.order.len() > self.active_size && !expired.is_empty() {
            self.order = self.rotated_order(&expired);
            expired.iter().for_each(|a| {
                self.started.remove(a);
            });
            self.generation = self.generation.wrapping_add(1);
            return expired;
        }
        Vec::new()
    }

    fn expired_in_window(&self, now: Instant) -> Vec<String> {
        let Some(p) = self.period_ms.map(Duration::from_millis) else {
            return Vec::new();
        };
        let n = self.active_size.min(self.order.len());
        self.order[..n]
            .iter()
            .filter(|a| {
                self.started
                    .get(a.as_str())
                    .is_some_and(|s| now.saturating_duration_since(*s) >= p)
            })
            .cloned()
            .collect()
    }

    fn rotated_order(&self, expired: &[String]) -> Vec<String> {
        self.order
            .iter()
            .filter(|a| !expired.contains(a))
            .chain(expired)
            .cloned()
            .collect()
    }

    fn preview_with_rules(
        &self,
        rules: &[AccountRotationPreviewRule],
        provider_id: &str,
        now: Instant,
    ) -> Result<V3ProviderAccountSelection, DecisionError> {
        let has_multiple_members = self.order.len() > self.active_size;
        let expired = self.expired_in_window(now);
        let window_expired = !expired.is_empty();
        let action = decide_one(
            rules,
            |r| {
                opt_eq(r.has_multiple_members, has_multiple_members)
                    && opt_eq(r.window_expired, window_expired)
            },
            |row| row.action,
        )?;
        let expires = action == AccountRotationPreviewAction::AdvanceToNext;
        let simulated = if expires {
            self.rotated_order(&expired)
        } else {
            self.order.clone()
        };
        let window_len = self.active_size.min(simulated.len());
        let active_aliases = simulated[..window_len].to_vec();
        let alias = active_aliases.first().cloned().unwrap_or_default();
        Ok(V3ProviderAccountSelection {
            provider_id: provider_id.to_string(),
            alias,
            active_aliases,
            active_size: self.active_size,
            generation: self.generation.wrapping_add(u64::from(expires)),
        })
    }

    pub(super) fn is_current(&self, selection: &V3ProviderAccountSelection, now: Instant) -> bool {
        let preview = self.preview(selection.provider_id(), now);
        preview.generation == selection.generation && preview.contains(selection.alias())
    }

    pub(super) fn begin_and_collect_expired(
        &mut self,
        selection: &V3ProviderAccountSelection,
        now: Instant,
    ) -> (bool, Vec<String>) {
        self.begin_with_rules(ACCOUNT_ROTATION_BEGIN_RULES, selection, now)
            .expect("account rotation begin table must resolve uniquely")
    }

    #[cfg(test)]
    pub(super) fn begin(&mut self, selection: &V3ProviderAccountSelection, now: Instant) -> bool {
        self.begin_and_collect_expired(selection, now).0
    }

    fn begin_with_rules(
        &mut self,
        rules: &[AccountRotationBeginRule],
        selection: &V3ProviderAccountSelection,
        now: Instant,
    ) -> Result<(bool, Vec<String>), DecisionError> {
        let preview_matches = self.is_current(selection, now);
        let generation_changed = self.generation != selection.generation;
        let action = decide_one(
            rules,
            |r| {
                opt_eq(r.preview_matches, preview_matches)
                    && opt_eq(r.generation_changed, generation_changed)
            },
            |row| row.action,
        )?;
        match action {
            AccountRotationBeginAction::Reject => Ok((false, Vec::new())),
            AccountRotationBeginAction::RotateAndStart => {
                let expired = self.rotate_expired(now);
                self.generation = selection.generation;
                self.started.entry(selection.alias.clone()).or_insert(now);
                Ok((true, expired))
            }
            AccountRotationBeginAction::KeepAndStart => {
                self.started.entry(selection.alias.clone()).or_insert(now);
                Ok((true, Vec::new()))
            }
        }
    }

    pub(super) fn fail(&mut self, selection: &V3ProviderAccountSelection) {
        self.fail_with_rules(ACCOUNT_ROTATION_FAIL_RULES, selection)
            .expect("account rotation fail table must resolve uniquely");
    }

    fn fail_with_rules(
        &mut self,
        rules: &[AccountRotationFailRule],
        selection: &V3ProviderAccountSelection,
    ) -> Result<(), DecisionError> {
        let generation_matches = self.generation == selection.generation;
        let window_len = self.active_size.min(self.order.len());
        let alias_matches = self.order[..window_len]
            .iter()
            .any(|alias| alias == &selection.alias);
        let single_active_slot = self.active_size == 1;
        let has_multiple_members = self.order.len() > self.active_size;
        let action = decide_one(
            rules,
            |r| {
                opt_eq(r.generation_matches, generation_matches)
                    && opt_eq(r.alias_matches, alias_matches)
                    && opt_eq(r.single_active_slot, single_active_slot)
                    && opt_eq(r.has_multiple_members, has_multiple_members)
            },
            |row| row.action,
        )?;
        match action {
            AccountRotationFailAction::Noop => {}
            AccountRotationFailAction::AdvanceAndReset => {
                if !self.order.is_empty() {
                    let moved = self.order.remove(0);
                    self.started.remove(&moved);
                    self.order.push(moved);
                }
                self.generation = self.generation.wrapping_add(1);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn evict_to_tail(&mut self, alias: &str) -> bool {
        self.evict_to_tail_with_rules(ACCOUNT_ROTATION_EVICT_RULES, alias)
            .expect("account rotation evict table must resolve uniquely")
    }
    pub(super) fn evict_to_tail_at(&mut self, alias: &str, now: Instant) -> (bool, Vec<String>) {
        let expired = self.rotate_expired(now);
        let evicted = self
            .evict_to_tail_with_rules(ACCOUNT_ROTATION_EVICT_RULES, alias)
            .expect("account rotation evict table must resolve uniquely");
        (evicted, expired)
    }

    fn evict_to_tail_with_rules(
        &mut self,
        rules: &[AccountRotationEvictRule],
        alias: &str,
    ) -> Result<bool, DecisionError> {
        let window_len = self.active_size.min(self.order.len());
        let window_pos = self.order[..window_len]
            .iter()
            .position(|member| member == alias);
        let in_active_window = window_pos.is_some();
        let has_standby = self.order.len() > self.active_size;
        let action = decide_one(
            rules,
            |r| opt_eq(r.in_active_window, in_active_window) && opt_eq(r.has_standby, has_standby),
            |row| row.action,
        )?;
        match action {
            AccountRotationEvictAction::Noop => Ok(false),
            AccountRotationEvictAction::MoveToTailAndPromote => {
                let pos = window_pos.expect("MoveToTailAndPromote requires active member");
                let moved = self.order.remove(pos);
                self.order.push(moved);
                self.started.remove(alias);
                self.generation = self.generation.wrapping_add(1);
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_accounts_get_full_four_hour_windows_even_after_idle_time() {
        let period = Duration::from_secs(4 * 60 * 60);
        let mut account = ProviderAccount::new(V3ProviderAccountRotation {
            members: ["a", "b", "c", "d", "e", "f"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
            active_size: None,
        });
        let mut now = Instant::now();
        for alias in ["a", "b", "c", "d", "e", "f", "a"] {
            let choice = account.preview("provider", now);
            assert_eq!(choice.alias(), alias);
            assert!(account.begin(&choice, now));
            let before_expiry = now + period - Duration::from_millis(1);
            assert_eq!(account.preview("provider", before_expiry), choice);
            now += period * 2;
            assert!(!account.begin(&choice, now));
        }
    }

    #[test]
    fn current_failure_advances_once_and_starts_a_full_new_window() {
        let period = Duration::from_secs(4 * 60 * 60);
        let start = Instant::now();
        let mut account = ProviderAccount::new(V3ProviderAccountRotation {
            members: ["a", "b", "c"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
            active_size: None,
        });
        let a = account.preview("provider", start);
        assert!(account.begin(&a, start));
        account.fail(&a);
        account.fail(&a);
        let later = start + Duration::from_secs(60);
        let b = account.preview("provider", later);
        assert_eq!(b.alias(), "b");
        assert!(account.begin(&b, later));
        assert!(!account.begin(&a, later));
        assert_eq!(account.preview("provider", start + period), b);
        assert_eq!(account.preview("provider", later + period).alias(), "c");
    }

    #[test]
    fn sliding_window_five_of_twenty_six_keeps_window_on_single_fail_evicts_and_rotates_period() {
        let period = Duration::from_secs(4 * 60 * 60);
        let start = Instant::now();
        let members: Vec<String> = (1..=26).map(|idx| format!("k{idx}")).collect();
        let mut account = ProviderAccount::new(V3ProviderAccountRotation {
            members,
            period_ms: Some(period.as_millis() as u64),
            active_size: Some(5),
        });

        let initial = account.preview("provider", start);
        assert_eq!(initial.active_size(), 5);
        assert_eq!(initial.active_aliases(), &["k1", "k2", "k3", "k4", "k5"]);

        let k2 = initial.for_alias("k2").expect("k2 is active");
        let (ok, expired) = account.begin_and_collect_expired(&k2, start);
        assert!(ok);
        assert!(expired.is_empty());

        // Single-request fail must not shift the sliding window when active_size > 1.
        account.fail(&k2);
        assert_eq!(
            account.preview("provider", start).active_aliases(),
            &["k1", "k2", "k3", "k4", "k5"]
        );

        // Cooldown eviction moves k2 to tail and promotes k6 without disturbing k1/k3/k4/k5.
        assert!(account.evict_to_tail("k2"));
        assert!(!account.evict_to_tail("k2"));
        let after_evict = account.preview("provider", start);
        assert_eq!(
            after_evict.active_aliases(),
            &["k1", "k3", "k4", "k5", "k6"]
        );

        // Start k1 at start+10s and k3 at start+100s; when only k1 expires at start+10s+period,
        // only k1 moves to tail and k7 enters while k3 stays active.
        let k1 = after_evict.for_alias("k1").unwrap();
        let k3 = after_evict.for_alias("k3").unwrap();
        assert!(account.begin(&k1, start + Duration::from_secs(10)));
        assert!(account.begin(&k3, start + Duration::from_secs(100)));

        let when_k1_expires = start + Duration::from_secs(10) + period;
        let preview_rot = account.preview("provider", when_k1_expires);
        assert_eq!(
            preview_rot.active_aliases(),
            &["k3", "k4", "k5", "k6", "k7"]
        );
        let k3_next = preview_rot.for_alias("k3").unwrap();
        let (began, expired) = account.begin_and_collect_expired(&k3_next, when_k1_expires);
        assert!(began);
        assert_eq!(expired, vec!["k1".to_string()]);
    }

    #[test]
    fn account_rotation_tables_support_row_mutation_and_reject_conflicts_without_writes() {
        let period = Duration::from_secs(60);
        let start = Instant::now();
        let policy = V3ProviderAccountRotation {
            members: ["a", "b"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
            active_size: None,
        };
        let mut account = ProviderAccount::new(policy.clone());
        let first = account.preview("provider", start);
        assert!(account.begin(&first, start));

        // Mutate preview rule so expiry keeps current member instead of advancing.
        let mut mutated_preview = ACCOUNT_ROTATION_PREVIEW_RULES.to_vec();
        mutated_preview
            .iter_mut()
            .find(|r| r.fact == "multi_member_window_expired")
            .unwrap()
            .action = AccountRotationPreviewAction::KeepCurrent;
        let expired = start + period;
        assert_eq!(
            account
                .preview_with_rules(&mutated_preview, "provider", expired)
                .unwrap()
                .alias(),
            "a"
        );

        // Mutate fail rule so matching failure becomes Noop.
        let mut mutated_fail = ACCOUNT_ROTATION_FAIL_RULES.to_vec();
        mutated_fail
            .iter_mut()
            .find(|r| r.fact == "current_member_failed")
            .unwrap()
            .action = AccountRotationFailAction::Noop;
        account.fail_with_rules(&mutated_fail, &first).unwrap();
        assert_eq!(account.order, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(account.generation, 0);

        // Conflicting rules in preview/begin/fail/evict return Ambiguous and leave state untouched.
        let snapshot_order = account.order.clone();
        let snapshot_generation = account.generation;
        let snapshot_started = account.started.clone();

        let mut conflict_preview = ACCOUNT_ROTATION_PREVIEW_RULES.to_vec();
        conflict_preview.push(conflict_preview[2]);
        assert_eq!(
            account.preview_with_rules(&conflict_preview, "provider", expired),
            Err(DecisionError::Ambiguous)
        );

        let mut conflict_begin = ACCOUNT_ROTATION_BEGIN_RULES.to_vec();
        conflict_begin.push(conflict_begin[2]);
        assert_eq!(
            account.begin_with_rules(&conflict_begin, &first, start),
            Err(DecisionError::Ambiguous)
        );

        let mut conflict_fail = ACCOUNT_ROTATION_FAIL_RULES.to_vec();
        conflict_fail.push(conflict_fail[4]);
        assert_eq!(
            account.fail_with_rules(&conflict_fail, &first),
            Err(DecisionError::Ambiguous)
        );

        let mut conflict_evict = ACCOUNT_ROTATION_EVICT_RULES.to_vec();
        conflict_evict.push(conflict_evict[2]);
        assert_eq!(
            account.evict_to_tail_with_rules(&conflict_evict, "a"),
            Err(DecisionError::Ambiguous)
        );
        assert_eq!(account.order, snapshot_order);
        assert_eq!(account.generation, snapshot_generation);
        assert_eq!(account.started, snapshot_started);
    }

    #[test]
    fn evict_to_tail_at_commits_expired_rollover_and_evicts_rotated_in_dead_alias() {
        let period = Duration::from_secs(4 * 60 * 60);
        let start = Instant::now();
        let mut account = ProviderAccount::new(V3ProviderAccountRotation {
            members: ["g1", "g2", "d1", "d2"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
            active_size: Some(2),
        });
        let initial = account.preview("provider", start);
        assert!(account.begin(&initial.for_alias("g1").unwrap(), start));
        assert!(account.begin(&initial.for_alias("g2").unwrap(), start));

        let (evicted, expired) = account.evict_to_tail_at("d1", start + period);
        assert!(evicted);
        assert_eq!(expired, vec!["g1".to_string(), "g2".to_string()]);
        assert_eq!(account.order, ["d2", "g1", "g2", "d1"]);
    }
}
