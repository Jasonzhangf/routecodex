//! Single declarative route decision table for the V3 virtual router.
//!
//! Every request maps through exactly one prioritized table row to a pool plan:
//! openai_images direct/image pool, route policy pool, compaction pool, direct
//! `provider.model` pool, or classified pool tiers. The table replaces the
//! previous parallel path/tier/compaction tables and the shadow
//! transition/cold-chip implementation.

use routecodex_v3_config::table_fsm::{ordered, select};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RoutePlanKind {
    ImageDirect,
    ImagePool,
    RoutePolicyPool,
    CompactionPool,
    DirectModelPool,
    ClassifiedPool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RouteTierSpec {
    FirstNonDefault { signal_slot: Option<u8> },
    Default,
}

const ANY_NON_DEFAULT_THEN_DEFAULT: &[V3RouteTierSpec] = &[
    V3RouteTierSpec::FirstNonDefault { signal_slot: None },
    V3RouteTierSpec::Default,
];
const IMAGE_TIERS: &[V3RouteTierSpec] = &[
    V3RouteTierSpec::FirstNonDefault {
        signal_slot: Some(1),
    },
    V3RouteTierSpec::Default,
];
const ONLY_DEFAULT_TIER: &[V3RouteTierSpec] = &[V3RouteTierSpec::Default];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3RouteTableContext {
    pub is_openai_images: bool,
    pub is_compaction: bool,
    pub has_image: bool,
    pub has_unprojected_history_images: bool,
    pub has_route_policy_pool: bool,
    pub has_direct_model_match: bool,
    pub turn_route_split: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteTableRow {
    pub openai_images: Option<bool>,
    pub compaction: Option<bool>,
    pub has_image: Option<bool>,
    pub history_images: Option<bool>,
    pub route_policy_pool: Option<bool>,
    pub direct_model_match: Option<bool>,
    pub turn_route_split: Option<bool>,
    pub kind: V3RoutePlanKind,
    pub tiers: &'static [V3RouteTierSpec],
}

// @table:decisions object=RoutePoolPlan module=virtual-router
pub const V3_ROUTE_TABLE: &[V3RouteTableRow] = &[
    V3RouteTableRow {
        openai_images: Some(true),
        compaction: None,
        has_image: None,
        history_images: None,
        route_policy_pool: None,
        direct_model_match: Some(true),
        turn_route_split: None,
        kind: V3RoutePlanKind::ImageDirect,
        tiers: &[],
    },
    V3RouteTableRow {
        openai_images: Some(true),
        compaction: None,
        has_image: None,
        history_images: None,
        route_policy_pool: None,
        direct_model_match: Some(false),
        turn_route_split: None,
        kind: V3RoutePlanKind::ImagePool,
        tiers: &[],
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(false),
        has_image: Some(false),
        history_images: Some(false),
        route_policy_pool: Some(true),
        direct_model_match: None,
        turn_route_split: None,
        kind: V3RoutePlanKind::RoutePolicyPool,
        tiers: &[],
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(true),
        has_image: None,
        history_images: None,
        route_policy_pool: None,
        direct_model_match: None,
        turn_route_split: None,
        kind: V3RoutePlanKind::CompactionPool,
        tiers: &[],
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(false),
        has_image: None,
        history_images: None,
        route_policy_pool: None,
        direct_model_match: Some(true),
        turn_route_split: None,
        kind: V3RoutePlanKind::DirectModelPool,
        tiers: &[],
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(false),
        has_image: None,
        history_images: None,
        route_policy_pool: None,
        direct_model_match: Some(false),
        turn_route_split: Some(false),
        kind: V3RoutePlanKind::ClassifiedPool,
        tiers: ONLY_DEFAULT_TIER,
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(false),
        has_image: Some(false),
        history_images: Some(false),
        route_policy_pool: None,
        direct_model_match: Some(false),
        turn_route_split: Some(true),
        kind: V3RoutePlanKind::ClassifiedPool,
        tiers: ANY_NON_DEFAULT_THEN_DEFAULT,
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(false),
        has_image: Some(false),
        history_images: Some(true),
        route_policy_pool: None,
        direct_model_match: Some(false),
        turn_route_split: Some(true),
        kind: V3RoutePlanKind::ClassifiedPool,
        tiers: ONLY_DEFAULT_TIER,
    },
    V3RouteTableRow {
        openai_images: Some(false),
        compaction: Some(false),
        has_image: Some(true),
        history_images: None,
        route_policy_pool: None,
        direct_model_match: Some(false),
        turn_route_split: Some(true),
        kind: V3RoutePlanKind::ClassifiedPool,
        tiers: IMAGE_TIERS,
    },
];

fn condition(required: Option<bool>, actual: bool) -> bool {
    required.is_none_or(|expected| expected == actual)
}

fn row_matches(row: &V3RouteTableRow, ctx: &V3RouteTableContext) -> bool {
    condition(row.openai_images, ctx.is_openai_images)
        && condition(row.compaction, ctx.is_compaction)
        && condition(row.has_image, ctx.has_image)
        && condition(row.history_images, ctx.has_unprojected_history_images)
        && condition(row.route_policy_pool, ctx.has_route_policy_pool)
        && condition(row.direct_model_match, ctx.has_direct_model_match)
        && condition(row.turn_route_split, ctx.turn_route_split)
}

pub fn resolve_route_table_row(ctx: &V3RouteTableContext) -> &'static V3RouteTableRow {
    ordered(V3_ROUTE_TABLE, |row| row_matches(row, ctx))
        .expect("route table covers every routing context")
}

// Legacy classification signal aliases kept as a lookup after explicit pool matching.
const SIMPLIFIED_ROUTE_POOL_RULES: &[(&str, &str)] = &[
    ("thinking", "main"),
    ("coding", "main"),
    ("tools", "sub"),
    ("search", "sub"),
    ("web_search", "sub"),
];

pub(crate) fn simplified_pool_for_signal(signal: &str) -> Option<&'static str> {
    select(SIMPLIFIED_ROUTE_POOL_RULES, |(key, _)| *key == signal).map(|(_, pool)| *pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_table_covers_policy_compaction_direct_and_classified_precedence() {
        let ctx = V3RouteTableContext {
            has_route_policy_pool: true,
            has_direct_model_match: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::RoutePolicyPool
        );
        let ctx = V3RouteTableContext {
            has_route_policy_pool: true,
            has_image: true,
            turn_route_split: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::ClassifiedPool
        );
        assert_eq!(resolve_route_table_row(&ctx).tiers, IMAGE_TIERS);
        let ctx = V3RouteTableContext {
            has_image: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::ClassifiedPool
        );
        assert_eq!(resolve_route_table_row(&ctx).tiers, ONLY_DEFAULT_TIER);
        let ctx = V3RouteTableContext {
            is_compaction: true,
            has_route_policy_pool: true,
            has_direct_model_match: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::CompactionPool
        );
        let ctx = V3RouteTableContext {
            has_direct_model_match: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::DirectModelPool
        );
        let ctx = V3RouteTableContext {
            has_unprojected_history_images: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(resolve_route_table_row(&ctx).tiers, ONLY_DEFAULT_TIER);
        let ctx = V3RouteTableContext {
            is_openai_images: true,
            has_direct_model_match: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::ImageDirect
        );
        let ctx = V3RouteTableContext {
            is_openai_images: true,
            ..V3RouteTableContext::default()
        };
        assert_eq!(
            resolve_route_table_row(&ctx).kind,
            V3RoutePlanKind::ImagePool
        );
    }
}
