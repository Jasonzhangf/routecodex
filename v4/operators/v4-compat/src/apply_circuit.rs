// @chip:circuit-pure
//! SESE 2-chip typed circuit applying declarative RFC 6901 compat profiles.

use crate::profiles::{CompatOp, CompatRule, COMPAT_PROFILES};
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::{cmp, identity, logic, lut, mux};
use serde_json::{Map, Value};
use v4_ontology::l0::{l0_decide_flag_pla, V4L0FlagPlaPolicy};

/// Input payload handed to `routecodex.v4.compat.apply`.
#[derive(Debug, Clone, PartialEq)]
pub struct CompatApplyInput {
    pub profile: Option<String>,
    pub body: Value,
}

/// Output payload returned by `routecodex.v4.compat.apply`.
#[derive(Debug, Clone, PartialEq)]
pub struct CompatApplyOutput {
    pub applied_profile: &'static str,
    pub body: Value,
}

// Fact vector order: [has_profile_name, is_known_profile].
// Covers all 2^2 = 4 combinations with mutually exclusive rows.
// True selects the named profile; false falls back transparently to `"default"`.
// @table:decisions id=v4.decisions.compat_profile_select object=ProviderHealth hit=unique
pub const COMPAT_PROFILE_PLA: &[FlagRow<bool, 2>] = &[
    FlagRow {
        when: [NOT, ANY],
        out: false,
    },
    FlagRow {
        when: [IS, NOT],
        out: false,
    },
    FlagRow {
        when: [IS, IS],
        out: true,
    },
];

/// Cold policy owning the profile-selection PLA table and declarative compat profile table.
#[derive(Debug, Clone, Copy)]
pub struct V4CompatApplyColdPolicy {
    pub pla_rows: &'static [FlagRow<bool, 2>],
    pub profiles: &'static [(&'static str, &'static [CompatRule])],
}

pub const DEFAULT_COMPAT_APPLY_POLICY: V4CompatApplyColdPolicy = V4CompatApplyColdPolicy {
    pla_rows: COMPAT_PROFILE_PLA,
    profiles: COMPAT_PROFILES,
};

impl V4L0FlagPlaPolicy<2> for V4CompatApplyColdPolicy {
    type Decision = bool;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 2>] {
        self.pla_rows
    }
}

struct ResolvedCompatPlan {
    applied_profile: &'static str,
    rules: &'static [CompatRule],
    body: Value,
}

const BOOL_LITERALS: &[(&str, bool)] = &[("true", true), ("false", false)];

type CompatOpHandler = fn(Value, &CompatRule) -> Result<Value, String>;

const COMPAT_OP_DISPATCH: &[(CompatOp, CompatOpHandler)] = &[
    (CompatOp::DropField, apply_drop_field),
    (CompatOp::RenameField, apply_rename_field),
    (CompatOp::SetDefaultBool, apply_set_default_bool),
    (CompatOp::SetDefaultStr, apply_set_default_str),
];

fn lookup_profile<'a>(
    profiles: &'a [(&'static str, &'static [CompatRule])],
    name: &str,
) -> Result<&'a (&'static str, &'static [CompatRule]), &'static str> {
    lut::lookup_unique(profiles, |(label, _)| identity::key_eq(*label, name))
}

fn parse_pointer(pointer: &str) -> Result<Vec<String>, String> {
    let stripped = pointer.strip_prefix('/').ok_or_else(|| {
        format!("COMPAT_INVALID_POINTER: pointer must start with `/`: `{pointer}`")
    })?;
    let segments: Vec<String> = stripped
        .split('/')
        .map(|seg| seg.replace("~1", "/").replace("~0", "~"))
        .collect();
    mux::require(
        logic::not(segments.is_empty()),
        "COMPAT_INVALID_POINTER: empty pointer",
    )
    .map_err(str::to_owned)?;
    Ok(segments)
}

fn parent_object_mut<'a>(root: &'a mut Value, parent_path: &[String]) -> Option<&'a mut Map<String, Value>> {
    parent_path
        .iter()
        .try_fold(root, |node, seg| node.as_object_mut()?.get_mut(seg))
        .and_then(Value::as_object_mut)
}

fn ensure_parent_object_mut<'a>(
    root: &'a mut Value,
    parent_path: &[String],
) -> Option<&'a mut Map<String, Value>> {
    parent_path
        .iter()
        .try_fold(root, |node, seg| {
            node.as_object_mut().map(|map| {
                map.entry(seg.clone())
                    .or_insert_with(|| Value::Object(Map::new()))
            })
        })
        .and_then(Value::as_object_mut)
}

fn remove_pointer(mut body: Value, segments: &[String]) -> (Value, Option<Value>) {
    let removed = segments.split_last().and_then(|(key, parent)| {
        parent_object_mut(&mut body, parent).and_then(|map| map.remove(key))
    });
    (body, removed)
}

fn insert_if_absent(mut body: Value, segments: &[String], value: Value) -> Value {
    segments.split_last().into_iter().for_each(|(key, parent)| {
        ensure_parent_object_mut(&mut body, parent).into_iter().for_each(|map| {
            map.entry(key.clone()).or_insert(value.clone());
        });
    });
    body
}

fn set_default_at(body: Value, pointer: &str, value: Value) -> Result<Value, String> {
    let segments = parse_pointer(pointer)?;
    Ok(insert_if_absent(body, &segments, value))
}

fn apply_drop_field(body: Value, rule: &CompatRule) -> Result<Value, String> {
    let segments = parse_pointer(rule.from)?;
    Ok(remove_pointer(body, &segments).0)
}

fn apply_rename_field(body: Value, rule: &CompatRule) -> Result<Value, String> {
    let from = parse_pointer(rule.from)?;
    let to = parse_pointer(rule.to)?;
    let (next, removed) = remove_pointer(body, &from);
    Ok(removed
        .into_iter()
        .fold(next, |acc, val| insert_if_absent(acc, &to, val)))
}

fn apply_set_default_bool(body: Value, rule: &CompatRule) -> Result<Value, String> {
    let (_, parsed) = lut::lookup_unique(BOOL_LITERALS, |(label, _)| identity::key_eq(*label, rule.to))
        .map_err(|_| format!("COMPAT_INVALID_BOOL_DEFAULT: `{}`", rule.to))?;
    set_default_at(body, rule.from, Value::Bool(*parsed))
}

fn apply_set_default_str(body: Value, rule: &CompatRule) -> Result<Value, String> {
    set_default_at(body, rule.from, Value::String(rule.to.to_owned()))
}

fn apply_rule(body: Value, rule: &CompatRule) -> Result<Value, String> {
    let (_, handler) = lut::lookup_unique(COMPAT_OP_DISPATCH, |(op, _)| cmp::eq(*op, rule.op))
        .map_err(str::to_owned)?;
    handler(body, rule)
}

fn step_select_profile(
    policy: &V4CompatApplyColdPolicy,
    input: CompatApplyInput,
) -> Result<ResolvedCompatPlan, String> {
    let requested = input
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|name| logic::not(name.is_empty()));
    let has_profile_name = cmp::is_some(&requested);
    let is_known_profile = requested.is_some_and(|name| lookup_profile(policy.profiles, name).is_ok());
    let requested_owned = requested.map(str::to_owned).unwrap_or_default();
    let decision = l0_decide_flag_pla(
        policy,
        Tagged {
            value: [has_profile_name, is_known_profile],
            payload: input.body,
        },
    )?;
    let chosen_name = mux::mux2_owned(decision.value, requested_owned, "default".to_owned());
    let (applied_profile, rules) = lookup_profile(policy.profiles, &chosen_name)
        .map_err(str::to_owned)
        .copied()?;
    Ok(ResolvedCompatPlan {
        applied_profile,
        rules,
        body: decision.payload,
    })
}

fn step_apply_rules(
    _policy: &V4CompatApplyColdPolicy,
    plan: ResolvedCompatPlan,
) -> Result<CompatApplyOutput, String> {
    let body = plan.rules.iter().try_fold(plan.body, apply_rule)?;
    Ok(CompatApplyOutput {
        applied_profile: plan.applied_profile,
        body,
    })
}

/// SESE 2-chip circuit selecting and applying one declarative compat profile.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_compat_apply_circuit(
) -> impl CompositeChip<V4CompatApplyColdPolicy, CompatApplyInput, CompatApplyOutput> {
    StaticChain::bind_chips(
        "routecodex.v4.compat.apply",
        "compat-apply-input",
        "compat-apply-output",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "compat-apply-input",
                "compat-profile-resolved",
                Effect::Pure,
                step_select_profile,
            ),
            Chip::new(
                "routecodex.v4.compat.apply_rules",
                "compat-profile-resolved",
                "compat-apply-output",
                Effect::Pure,
                step_apply_rules,
            ),
        ],
    )
}
