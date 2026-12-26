// @chip:circuit-pure
//! Pure zero-branch virtual-router classification and candidate-hit circuit
//! (`routecodex.v3.route.classify_and_hit`) backed by `@table:decisions` rows
//! and shared `L0` operator chips (`routecodex.v3.l0.match_ordered_rule` and
//! `routecodex.v3.l0.weighted_candidate_pick`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_match_ordered_rule, l0_weighted_candidate_pick, V3L0CandidateLane, V3L0CandidatePickPolicy,
    V3L0MatchedRulePort, V3L0OrderedRulePolicy, V3L0PickRequest, V3L0PickResult, V3L0PickStrategy,
};
use routecodex_v3_config::table_fsm::{precedence, select};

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

#[derive(Debug, Clone, Copy)]
pub struct V3RouteClassifyColdPolicy {
    pub route_rows: &'static [V3RouteTableRow],
}

pub const DEFAULT_ROUTE_CLASSIFY_COLD_POLICY: V3RouteClassifyColdPolicy =
    V3RouteClassifyColdPolicy {
        route_rows: V3_ROUTE_TABLE,
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteClassifyAndHitInput {
    pub ctx: V3RouteTableContext,
    pub pick_strategy: V3L0PickStrategy,
    pub candidate_count: u16,
    pub rr_cursor: u32,
    pub sample: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteClassifyAndHitOutput {
    pub rule: &'static V3RouteTableRow,
    pub chosen_index: Option<usize>,
}

type V3RouteMatchedPort = V3L0MatchedRulePort<V3RouteClassifyAndHitInput, V3RouteTableRow>;

const _: () = assert!(std::mem::size_of::<V3RouteClassifyAndHitInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3RouteMatchedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3RouteClassifyAndHitOutput>() <= 128);

impl V3L0OrderedRulePolicy<V3RouteClassifyAndHitInput, V3RouteTableRow>
    for V3RouteClassifyColdPolicy
{
    fn ordered_rules(&self) -> &'static [V3RouteTableRow] {
        self.route_rows
    }

    fn rule_accepts(&self, row: &V3RouteTableRow, hot: &V3RouteClassifyAndHitInput) -> bool {
        let ctx = &hot.ctx;
        logic::all(&[
            lut::cell_eq(row.openai_images, ctx.is_openai_images),
            lut::cell_eq(row.compaction, ctx.is_compaction),
            lut::cell_eq(row.has_image, ctx.has_image),
            lut::cell_eq(row.history_images, ctx.has_unprojected_history_images),
            lut::cell_eq(row.route_policy_pool, ctx.has_route_policy_pool),
            lut::cell_eq(row.direct_model_match, ctx.has_direct_model_match),
            lut::cell_eq(row.turn_route_split, ctx.turn_route_split),
        ])
    }

    fn no_match_error(&self) -> &'static str {
        "route table covers every routing context"
    }
}

impl V3L0CandidatePickPolicy<V3RouteMatchedPort, V3RouteClassifyAndHitOutput>
    for V3RouteClassifyColdPolicy
{
    fn prepare_pick(&self, input: &V3RouteMatchedPort) -> Result<V3L0PickRequest, String> {
        Ok(V3L0PickRequest {
            strategy: input.hot.pick_strategy,
            candidate_count: usize::from(input.hot.candidate_count),
            direct_slot: None,
            rr_cursor: input.hot.rr_cursor,
            sample: input.hot.sample,
            session_seed: 0,
        })
    }

    fn candidate_lane(&self, _input: &V3RouteMatchedPort, index: usize) -> V3L0CandidateLane {
        V3L0CandidateLane {
            eligible: true,
            priority: 0,
            weight: 1,
            identity_hash: index as u64,
        }
    }

    fn finalize_pick(
        &self,
        input: V3RouteMatchedPort,
        picked: V3L0PickResult,
    ) -> Result<V3RouteClassifyAndHitOutput, String> {
        Ok(V3RouteClassifyAndHitOutput {
            rule: input.rule,
            chosen_index: picked.chosen_index,
        })
    }
}

#[compile_chips(typed)]
pub fn v3_route_classify_and_hit_circuit(
) -> impl CompositeChip<V3RouteClassifyColdPolicy, V3RouteClassifyAndHitInput, V3RouteClassifyAndHitOutput>
{
    StaticChain::bind_chips(
        "routecodex.v3.route.classify_and_hit",
        "route-classify-facts",
        "route-classify-hit-plan",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "route-classify-facts",
                "route-matched-rule-port",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "routecodex.v3.l0.weighted_candidate_pick",
                "route-matched-rule-port",
                "route-classify-hit-plan",
                Effect::Pure,
                l0_weighted_candidate_pick,
            ),
        ],
    )
}

pub fn resolve_route_table_row(ctx: &V3RouteTableContext) -> &'static V3RouteTableRow {
    v3_route_classify_and_hit_circuit()
        .run(
            &DEFAULT_ROUTE_CLASSIFY_COLD_POLICY,
            V3RouteClassifyAndHitInput {
                ctx: *ctx,
                pick_strategy: V3L0PickStrategy::PassthroughNone,
                candidate_count: 0,
                rr_cursor: 0,
                sample: 0,
            },
        )
        .expect("route table covers every routing context")
        .rule
}

pub(crate) fn resolve_round_robin_start(candidate_count: usize, cursor: usize) -> usize {
    let denom = mux::mux2(cmp::gt(candidate_count, 0), candidate_count, 1);
    let bounded_count = u16::try_from(candidate_count).unwrap_or(u16::MAX);
    v3_route_classify_and_hit_circuit()
        .run(
            &DEFAULT_ROUTE_CLASSIFY_COLD_POLICY,
            V3RouteClassifyAndHitInput {
                ctx: V3RouteTableContext::default(),
                pick_strategy: V3L0PickStrategy::RoundRobin,
                candidate_count: bounded_count,
                rr_cursor: (cursor % denom) as u32,
                sample: 0,
            },
        )
        .ok()
        .and_then(|out| out.chosen_index)
        .unwrap_or(0)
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
    select(SIMPLIFIED_ROUTE_POOL_RULES, |(key, _)| {
        cmp::eq(*key, signal)
    })
    .map(|(_, pool)| *pool)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EndpointPatternKind {
    Exact,
    GeminiModelAction,
    Any,
}

type EndpointRow = (EndpointPatternKind, &'static str, i32, Option<&'static str>);

// @table:decisions object=RouterEndpoint module=virtual-router
const ENDPOINTS: &[EndpointRow] = &[
    (
        EndpointPatternKind::Exact,
        "/v1/responses",
        0,
        Some("responses"),
    ),
    (
        EndpointPatternKind::Exact,
        "/v1/responses/compact",
        0,
        Some("responses"),
    ),
    (
        EndpointPatternKind::Exact,
        "/v1/messages",
        0,
        Some("anthropic"),
    ),
    (
        EndpointPatternKind::Exact,
        "/v1beta/models",
        0,
        Some("gemini"),
    ),
    (
        EndpointPatternKind::Exact,
        "/v1/chat/completions",
        0,
        Some("openai_chat"),
    ),
    (
        EndpointPatternKind::Exact,
        "/v1/images/generations",
        0,
        Some("openai_images"),
    ),
    (
        EndpointPatternKind::Exact,
        "/v1/images/edits",
        0,
        Some("openai_images"),
    ),
    (
        EndpointPatternKind::GeminiModelAction,
        "/generateContent",
        0,
        Some("gemini"),
    ),
    (
        EndpointPatternKind::GeminiModelAction,
        ":generateContent",
        0,
        Some("gemini"),
    ),
    (
        EndpointPatternKind::GeminiModelAction,
        ":streamGenerateContent",
        0,
        Some("gemini"),
    ),
    (EndpointPatternKind::Any, "", 1, None),
];

fn endpoint_row_matches(kind: EndpointPatternKind, pat: &str, endpoint: &str) -> bool {
    let exact = logic::and(
        cmp::eq(kind, EndpointPatternKind::Exact),
        cmp::eq(endpoint, pat),
    );
    let model_action = logic::and3(
        cmp::eq(kind, EndpointPatternKind::GeminiModelAction),
        endpoint.starts_with("/v1beta/models/"),
        endpoint.ends_with(pat),
    );
    let any = cmp::eq(kind, EndpointPatternKind::Any);
    logic::or(logic::or(exact, model_action), any)
}

pub(crate) fn protocol_from_endpoint(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    precedence(ENDPOINTS, |(kind, pat, rank, _)| {
        mux::gate_opt(endpoint_row_matches(*kind, pat, trimmed), *rank)
    })
    .ok()
    .flatten()
    .map(|(_, _, _, named)| {
        mux::mux_opt_lazy(
            *named,
            |protocol| protocol.to_owned(),
            || trimmed.trim_matches('/').replace('/', "_"),
        )
    })
    .unwrap_or_default()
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
        assert_eq!(resolve_round_robin_start(3, 5), 2);
        assert_eq!(protocol_from_endpoint("/v1/messages"), "anthropic");
        assert_eq!(
            protocol_from_endpoint("/v1beta/models/gemini-2.5-pro:streamGenerateContent"),
            "gemini"
        );
    }
}
