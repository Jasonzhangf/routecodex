// @chip:circuit-pure
//! SESE 2-chip typed circuit classifying an inbound request into a routing pool
//! class, ordered fallback chain, vision requirement, and token estimate.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::Value;
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    RequestExecutionAction, RequestExecutionEvent, RequestExecutionState,
    REQUEST_EXECUTION_TRANSITIONS,
};

const LONG_CONTEXT_TOKEN_THRESHOLD: usize = 100_000;
const MESSAGE_CONTAINER_KEYS: &[&str] = &["messages", "input", "contents"];
const IMAGE_KEYS: &[&str] = &["image_url", "input_image", "inlineData", "inline_data"];
const IMAGE_TYPE_VALUES: &[&str] = &["image", "image_url", "input_image"];
const THINKING_KEYS: &[&str] = &["thinking", "reasoning", "reasoning_effort"];
const WEB_SEARCH_TYPES: &[&str] = &["web_search", "web_search_preview", "googleSearch"];
const WEB_SEARCH_KEYS: &[&str] = &["googleSearch", "google_search"];

/// Routing pool class selected by `ROUTE_POOL_CLASSIFY_PLA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutePoolClass {
    Multimodal,
    LongContext,
    Thinking,
    CodingTools,
    WebSearch,
    Default,
}

/// Input payload for `routecodex.v4.router.classify_route`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteClassifyInput {
    pub entry_protocol: &'static str,
    pub body: Value,
    pub available_pools: Vec<String>,
}

/// Output payload from `routecodex.v4.router.classify_route`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteClassifyOutput {
    pub primary_pool: String,
    pub fallback_pools: Vec<String>,
    pub requires_vision: bool,
    pub estimated_tokens: usize,
}

// Fact vector: [has_image_input, is_long_context, has_thinking_hint, has_tool_or_coding_hint, has_web_search_hint].
// Priority order: image > long_context > thinking > coding > web_search > default.
// Covers all 2^5 = 32 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.route_pool_classify object=ProviderHealth hit=unique
pub const ROUTE_POOL_CLASSIFY_PLA: &[FlagRow<RoutePoolClass, 5>] = &[
    FlagRow {
        when: [IS, ANY, ANY, ANY, ANY],
        out: RoutePoolClass::Multimodal,
    },
    FlagRow {
        when: [NOT, IS, ANY, ANY, ANY],
        out: RoutePoolClass::LongContext,
    },
    FlagRow {
        when: [NOT, NOT, IS, ANY, ANY],
        out: RoutePoolClass::Thinking,
    },
    FlagRow {
        when: [NOT, NOT, NOT, IS, ANY],
        out: RoutePoolClass::CodingTools,
    },
    FlagRow {
        when: [NOT, NOT, NOT, NOT, IS],
        out: RoutePoolClass::WebSearch,
    },
    FlagRow {
        when: [NOT, NOT, NOT, NOT, NOT],
        out: RoutePoolClass::Default,
    },
];

pub const POOL_FALLBACK_CHAINS: &[(RoutePoolClass, &[&str])] = &[
    (
        RoutePoolClass::Multimodal,
        &["multimodal", "image", "default", "main", "sub"],
    ),
    (
        RoutePoolClass::LongContext,
        &["longcontext", "main", "default", "sub"],
    ),
    (
        RoutePoolClass::Thinking,
        &["thinking", "main", "default", "sub"],
    ),
    (
        RoutePoolClass::CodingTools,
        &["coding", "tools", "main", "default", "sub"],
    ),
    (
        RoutePoolClass::WebSearch,
        &["web_search", "search", "main", "default", "sub"],
    ),
    (RoutePoolClass::Default, &["default", "main", "sub"]),
];

/// Cold policy owning the route-pool classification PLA, fallback chains, and execution FSM table.
#[derive(Debug, Clone, Copy)]
pub struct V4RouteClassifyColdPolicy {
    pub pla_rows: &'static [FlagRow<RoutePoolClass, 5>],
    pub pool_chains: &'static [(RoutePoolClass, &'static [&'static str])],
    pub execution_transitions: &'static [TransitionRow<
        RequestExecutionState,
        RequestExecutionEvent,
        RequestExecutionAction,
    >],
}

pub const DEFAULT_ROUTE_CLASSIFY_POLICY: V4RouteClassifyColdPolicy = V4RouteClassifyColdPolicy {
    pla_rows: ROUTE_POOL_CLASSIFY_PLA,
    pool_chains: POOL_FALLBACK_CHAINS,
    execution_transitions: REQUEST_EXECUTION_TRANSITIONS,
};

impl V4L0FlagPlaPolicy<5> for V4RouteClassifyColdPolicy {
    type Decision = RoutePoolClass;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 5>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<RequestExecutionState, RequestExecutionEvent, RequestExecutionAction>
    for V4RouteClassifyColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<
        RequestExecutionState,
        RequestExecutionEvent,
        RequestExecutionAction,
    >] {
        self.execution_transitions
    }
}

struct ClassifiedFacts {
    available_pools: Vec<String>,
    requires_vision: bool,
    estimated_tokens: usize,
}

fn object_matches_keys_or_type(
    map: &serde_json::Map<String, Value>,
    keys: &[&str],
    type_values: &[&str],
) -> bool {
    let key_hit = keys
        .iter()
        .fold(false, |acc, key| logic::or(acc, map.contains_key(*key)));
    let type_hit = map
        .get("type")
        .and_then(Value::as_str)
        .map_or(false, |t| type_values.contains(&t));
    logic::or(key_hit, type_hit)
}

fn value_has_image(value: &Value) -> bool {
    let in_obj = value.as_object().map_or(false, |map| {
        let direct = object_matches_keys_or_type(map, IMAGE_KEYS, IMAGE_TYPE_VALUES);
        let nested = map
            .values()
            .fold(false, |acc, child| logic::or(acc, value_has_image(child)));
        logic::or(direct, nested)
    });
    let in_arr = value.as_array().map_or(false, |items| {
        items
            .iter()
            .fold(false, |acc, child| logic::or(acc, value_has_image(child)))
    });
    logic::or(in_obj, in_arr)
}

fn body_has_image(body: &Value) -> bool {
    body.as_object().map_or(false, |map| {
        MESSAGE_CONTAINER_KEYS.iter().fold(false, |acc, key| {
            let hit = map.get(*key).map_or(false, value_has_image);
            logic::or(acc, hit)
        })
    })
}

fn body_has_thinking(body: &Value) -> bool {
    body.as_object().map_or(false, |map| {
        THINKING_KEYS.iter().fold(false, |acc, key| {
            let present = map.get(*key).map_or(false, |v| logic::not(v.is_null()));
            logic::or(acc, present)
        })
    })
}

fn tool_is_web_search(tool: &Value) -> bool {
    tool.as_object()
        .map_or(false, |map| object_matches_keys_or_type(map, WEB_SEARCH_KEYS, WEB_SEARCH_TYPES))
}

fn body_tool_hints(body: &Value) -> (bool, bool) {
    body.get("tools")
        .and_then(Value::as_array)
        .map_or((false, false), |tools| {
            let has_web_search = tools
                .iter()
                .fold(false, |acc, item| logic::or(acc, tool_is_web_search(item)));
            let has_non_search = tools.iter().fold(false, |acc, item| {
                logic::or(acc, logic::not(tool_is_web_search(item)))
            });
            (has_non_search, has_web_search)
        })
}

fn estimate_tokens(body: &Value) -> usize {
    serde_json::to_string(body).unwrap_or_default().len() / 4
}

fn pool_list_contains(pools: &[String], target: &str) -> bool {
    pools
        .iter()
        .fold(false, |acc, item| logic::or(acc, cmp::eq(item.as_str(), target)))
}

fn resolve_pool_chain(chain: &[&str], available_pools: &[String]) -> (String, Vec<String>) {
    let matched: Vec<String> = chain
        .iter()
        .copied()
        .filter(|pool| pool_list_contains(available_pools, pool))
        .map(str::to_owned)
        .collect();
    let default_chain = || chain.iter().copied().map(str::to_owned).collect::<Vec<_>>();
    let resolved = mux::mux2_owned(
        available_pools.is_empty(),
        default_chain(),
        mux::mux2_owned(matched.is_empty(), available_pools.to_vec(), matched),
    );
    let mut iter = resolved.into_iter();
    let primary_pool = iter.next().unwrap_or_else(|| "default".to_owned());
    let fallback_pools = iter.collect();
    (primary_pool, fallback_pools)
}

fn step_classify_pool(
    cold: &V4RouteClassifyColdPolicy,
    input: RouteClassifyInput,
) -> Result<Tagged<RoutePoolClass, ClassifiedFacts>, String> {
    let has_image = body_has_image(&input.body);
    let estimated_tokens = estimate_tokens(&input.body);
    let is_long_context = cmp::ge(estimated_tokens, LONG_CONTEXT_TOKEN_THRESHOLD);
    let has_thinking = body_has_thinking(&input.body);
    let (has_coding_tools, has_web_search) = body_tool_hints(&input.body);
    let flags = [
        has_image,
        is_long_context,
        has_thinking,
        has_coding_tools,
        has_web_search,
    ];
    let payload = ClassifiedFacts {
        available_pools: input.available_pools,
        requires_vision: has_image,
        estimated_tokens,
    };
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: flags,
            payload,
        },
    )
}

fn step_transition_and_resolve_pools(
    cold: &V4RouteClassifyColdPolicy,
    input: Tagged<RoutePoolClass, ClassifiedFacts>,
) -> Result<RouteClassifyOutput, String> {
    let received = SealedState::<RequestExecutionState>::init();
    let (normalized, _) = l0_fsm_transition(cold, received, RequestExecutionEvent::Normalize)?;
    let (_routed, _) = l0_fsm_transition(cold, normalized, RequestExecutionEvent::Route)?;
    let (_, chain) = lut::lookup_unique(cold.pool_chains, |(cls, _)| cmp::eq(*cls, input.value))?;
    let (primary_pool, fallback_pools) =
        resolve_pool_chain(chain, &input.payload.available_pools);
    Ok(RouteClassifyOutput {
        primary_pool,
        fallback_pools,
        requires_vision: input.payload.requires_vision,
        estimated_tokens: input.payload.estimated_tokens,
    })
}

/// SESE 2-chip circuit classifying a request into a pool chain and advancing
/// `RequestExecutionState` from `Normalized` to `Routed`.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_router_classify_route_circuit(
) -> impl CompositeChip<V4RouteClassifyColdPolicy, RouteClassifyInput, RouteClassifyOutput> {
    StaticChain::bind_chips(
        "routecodex.v4.router.classify_route",
        "route-classify-input",
        "route-classify-output",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "route-classify-input",
                "route-pool-class",
                Effect::Pure,
                step_classify_pool,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "route-pool-class",
                "route-classify-output",
                Effect::Pure,
                step_transition_and_resolve_pools,
            ),
        ],
    )
}
