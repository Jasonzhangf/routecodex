use routecodex_v3_config::table_fsm::{decide_one, DecisionError};
use routecodex_v3_config::V3ProviderAccountRotation;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct V3ProviderAccountSelection {
    provider_id: String,
    alias: String,
    generation: u64,
}

impl V3ProviderAccountSelection {
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }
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
        has_multiple_members: None,
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "alias_mismatch",
        op: "Noop",
        generation_matches: Some(true),
        alias_matches: Some(false),
        has_multiple_members: None,
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "single_member",
        op: "Noop",
        generation_matches: Some(true),
        alias_matches: Some(true),
        has_multiple_members: Some(false),
        action: AccountRotationFailAction::Noop,
    },
    AccountRotationFailRule {
        state: "Active",
        fact: "current_member_failed",
        op: "AdvanceAndReset",
        generation_matches: Some(true),
        alias_matches: Some(true),
        has_multiple_members: Some(true),
        action: AccountRotationFailAction::AdvanceAndReset,
    },
];

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ProviderAccount {
    policy: V3ProviderAccountRotation,
    index: usize,
    generation: u64,
    started: Option<Instant>,
}

impl ProviderAccount {
    pub(super) fn new(policy: V3ProviderAccountRotation) -> Self {
        Self {
            policy,
            index: 0,
            generation: 0,
            started: None,
        }
    }

    pub(super) fn preview(&self, provider_id: &str, now: Instant) -> V3ProviderAccountSelection {
        self.preview_with_rules(ACCOUNT_ROTATION_PREVIEW_RULES, provider_id, now)
            .expect("account rotation preview table must resolve uniquely")
    }

    fn preview_with_rules(
        &self,
        rules: &[AccountRotationPreviewRule],
        provider_id: &str,
        now: Instant,
    ) -> Result<V3ProviderAccountSelection, DecisionError> {
        let has_multiple_members = self.policy.members.len() > 1;
        let window_expired =
            self.started
                .zip(self.policy.period_ms)
                .is_some_and(|(started, period)| {
                    now.saturating_duration_since(started) >= Duration::from_millis(period)
                });
        let action = decide_one(
            rules,
            |row| {
                row.has_multiple_members
                    .is_none_or(|required| required == has_multiple_members)
                    && row
                        .window_expired
                        .is_none_or(|required| required == window_expired)
            },
            |row| row.action,
        )?;
        let expires = action == AccountRotationPreviewAction::AdvanceToNext;
        Ok(V3ProviderAccountSelection {
            provider_id: provider_id.to_string(),
            alias: self.policy.members[if expires {
                self.next_index()
            } else {
                self.index
            }]
            .clone(),
            generation: self.generation.wrapping_add(u64::from(expires)),
        })
    }

    pub(super) fn begin(&mut self, selection: &V3ProviderAccountSelection, now: Instant) -> bool {
        self.begin_with_rules(ACCOUNT_ROTATION_BEGIN_RULES, selection, now)
            .expect("account rotation begin table must resolve uniquely")
    }

    fn begin_with_rules(
        &mut self,
        rules: &[AccountRotationBeginRule],
        selection: &V3ProviderAccountSelection,
        now: Instant,
    ) -> Result<bool, DecisionError> {
        let preview_matches = self.preview(selection.provider_id(), now) == *selection;
        let generation_changed = self.generation != selection.generation;
        let action = decide_one(
            rules,
            |row| {
                row.preview_matches
                    .is_none_or(|required| required == preview_matches)
                    && row
                        .generation_changed
                        .is_none_or(|required| required == generation_changed)
            },
            |row| row.action,
        )?;
        match action {
            AccountRotationBeginAction::Reject => Ok(false),
            AccountRotationBeginAction::RotateAndStart => {
                self.index = self.next_index();
                self.generation = selection.generation;
                self.started = Some(now);
                Ok(true)
            }
            AccountRotationBeginAction::KeepAndStart => {
                self.started.get_or_insert(now);
                Ok(true)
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
        let alias_matches = self.policy.members[self.index] == selection.alias;
        let has_multiple_members = self.policy.members.len() > 1;
        let action = decide_one(
            rules,
            |row| {
                row.generation_matches
                    .is_none_or(|required| required == generation_matches)
                    && row
                        .alias_matches
                        .is_none_or(|required| required == alias_matches)
                    && row
                        .has_multiple_members
                        .is_none_or(|required| required == has_multiple_members)
            },
            |row| row.action,
        )?;
        match action {
            AccountRotationFailAction::Noop => {}
            AccountRotationFailAction::AdvanceAndReset => {
                self.index = self.next_index();
                self.generation = self.generation.wrapping_add(1);
                self.started = None;
            }
        }
        Ok(())
    }

    fn next_index(&self) -> usize {
        (self.index + 1) % self.policy.members.len()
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
    fn account_rotation_tables_support_row_mutation_and_reject_conflicts_without_writes() {
        let period = Duration::from_secs(60);
        let start = Instant::now();
        let policy = V3ProviderAccountRotation {
            members: ["a", "b"].map(str::to_owned).to_vec(),
            period_ms: Some(period.as_millis() as u64),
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
        assert_eq!(account.index, 0);
        assert_eq!(account.generation, 0);

        // Conflicting rules in preview/begin/fail return Ambiguous and leave state untouched.
        let snapshot_index = account.index;
        let snapshot_generation = account.generation;
        let snapshot_started = account.started;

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
        conflict_fail.push(conflict_fail[3]);
        assert_eq!(
            account.fail_with_rules(&conflict_fail, &first),
            Err(DecisionError::Ambiguous)
        );
        assert_eq!(account.index, snapshot_index);
        assert_eq!(account.generation, snapshot_generation);
        assert_eq!(account.started, snapshot_started);
    }
}
