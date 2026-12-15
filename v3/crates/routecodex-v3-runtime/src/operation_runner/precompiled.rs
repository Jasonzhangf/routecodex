use super::{OperationRunnerError, V3RequestOriginKind, REQUEST_GRAPH_JSON};
use pipeline_runtime::{
    ArcId, Cancellation, CompiledGraph, Event, Graph, Identity, Operator, OperatorContext,
    Registry, Runtime, ValueType,
};
use routecodex_v3_config::table_fsm;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

const RESPONSE_GRAPH_JSON: &str = include_str!(
    "../../../../../docs/architecture/dagpipe/v3.operation_runner.response.graph.json"
);
const ERROR_GRAPH_JSON: &str =
    include_str!("../../../../../docs/architecture/dagpipe/v3.operation_runner.error.graph.json");

const REQUEST_GRAPH_INPUT_ARC: &str = "source-request";
const REQUEST_GRAPH_OUTPUT_ARC: &str = "transport-request";
const REQUEST_INGRESS_OUTPUT_ARC: &str = "target-resolved-request";
const REQUEST_OUTBOUND_GRAPH_ID: &str = "v3.operation_runner.request.outbound";
const RESPONSE_GRAPH_INPUT_ARC: &str = "provider-raw";
const RESPONSE_GRAPH_OUTPUT_ARC: &str = "client-frame-candidate";
const RESPONSE_PROJECTION_OUTPUT_ARC: &str = "client-semantic-response";
const ERROR_GRAPH_INPUT_ARC: &str = "source-failure";
const ERROR_GRAPH_OUTPUT_ARC: &str = "internal-error-outcome";
const ERROR_SOURCE_ARC: &str = "error-source";
const ERROR_DECISION_ARC: &str = "error-execution-decision";
const OPERATOR_NAMES: &[&str] = &[
    "routecodex.v3.error.err01_source_raised",
    "routecodex.v3.error.err02_classified",
    "routecodex.v3.error.err03_target_local_action",
    "routecodex.v3.error.err04_target_exhaustion",
    "routecodex.v3.error.err05_execution_decision",
    "routecodex.v3.error.err06_client_projected",
    "routecodex.v3.operation.adjust_provider_private_request",
    "routecodex.v3.operation.adjust_provider_private_response",
    "routecodex.v3.operation.capture_client_json",
    "routecodex.v3.operation.construct_transport_request",
    "routecodex.v3.operation.encode_provider_wire",
    "routecodex.v3.operation.frame_committed_client_response",
    "routecodex.v3.operation.govern_chat_request",
    "routecodex.v3.operation.govern_chat_response",
    "routecodex.v3.operation.inverse_project_client_response",
    "routecodex.v3.operation.normalize_provider_response",
    "routecodex.v3.operation.normalize_request_losslessly",
    "routecodex.v3.operation.plan_execution",
    "routecodex.v3.operation.project_standard_provider_request",
    "routecodex.v3.operation.resolve_target",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum V3OperationGraph {
    Request,
    Response,
    Error,
}

impl V3OperationGraph {
    fn label(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Error => "error",
        }
    }
}

struct PreparedNode {
    graph_id: String,
    graph_version: String,
    name: &'static str,
    operator_version: &'static str,
    input_type: ValueType,
    output_type: ValueType,
    input_arc: ArcId,
    output_arc: ArcId,
    selector_free: bool,
}

struct ScopedOperatorSlot {
    name: &'static str,
    version: &'static str,
    input_type: ValueType,
    output_type: ValueType,
    operators: Mutex<HashMap<String, Box<dyn Operator>>>,
}

impl ScopedOperatorSlot {
    fn new(
        name: &'static str,
        version: &'static str,
        input_type: ValueType,
        output_type: ValueType,
    ) -> Self {
        Self {
            name,
            version,
            input_type,
            output_type,
            operators: Mutex::new(HashMap::new()),
        }
    }

    fn bind(
        &self,
        execution_id: &str,
        operator: Box<dyn Operator>,
    ) -> Result<(), OperationRunnerError> {
        if operator.name() != self.name || operator.version() != self.version {
            return Err(OperationRunnerError::new(format!(
                "prepared node expects operator `{}@{}`, got `{}@{}`",
                self.name,
                self.version,
                operator.name(),
                operator.version()
            )));
        }
        self.operators
            .lock()
            .map_err(|_| OperationRunnerError::new("prepared operator binding is poisoned"))?
            .insert(execution_id.to_string(), operator);
        Ok(())
    }

    fn clear(&self, execution_id: &str) {
        if let Ok(mut operators) = self.operators.lock() {
            operators.remove(execution_id);
        }
    }
}

impl Operator for ScopedOperatorSlot {
    fn name(&self) -> &'static str {
        self.name
    }

    fn version(&self) -> &'static str {
        self.version
    }

    fn input_type(&self) -> ValueType {
        self.input_type.clone()
    }

    fn output_type(&self) -> ValueType {
        self.output_type.clone()
    }

    fn execute(&self, input: Value, context: &OperatorContext) -> Result<Value, String> {
        let operator = self
            .operators
            .lock()
            .map_err(|_| "prepared operator binding is poisoned".to_string())?
            .remove(&context.identity.execution_id)
            .ok_or_else(|| {
                format!(
                    "prepared operator `{}@{}` has no live binding for execution `{}`",
                    self.name, self.version, context.identity.execution_id
                )
            })?;
        operator.execute(input, context)
    }
}

struct PreparedOperationRunner {
    request: CompiledGraph,
    request_ingress: CompiledGraph,
    request_planning: CompiledGraph,
    request_outbound: CompiledGraph,
    response: CompiledGraph,
    response_after_normalization: CompiledGraph,
    response_projection: CompiledGraph,
    normalized_response_projection: CompiledGraph,
    error: CompiledGraph,
    slots: BTreeMap<(String, String), Arc<ScopedOperatorSlot>>,
    nodes: HashMap<(V3OperationGraph, String), PreparedNode>,
}

struct BoundSlots {
    execution_id: String,
    slots: Vec<Arc<ScopedOperatorSlot>>,
}

impl Drop for BoundSlots {
    fn drop(&mut self) {
        for slot in &self.slots {
            slot.clear(&self.execution_id);
        }
    }
}

impl PreparedOperationRunner {
    fn compile() -> Result<Self, OperationRunnerError> {
        let request_graph = pipeline_runtime::parse_graph_json(REQUEST_GRAPH_JSON)?;
        let response_graph = pipeline_runtime::parse_graph_json(RESPONSE_GRAPH_JSON)?;
        let error_graph = pipeline_runtime::parse_graph_json(ERROR_GRAPH_JSON)?;

        let mut slots = BTreeMap::<(String, String), Arc<ScopedOperatorSlot>>::new();
        let mut nodes = HashMap::new();
        for (kind, graph) in [
            (V3OperationGraph::Request, &request_graph),
            (V3OperationGraph::Response, &response_graph),
            (V3OperationGraph::Error, &error_graph),
        ] {
            let arc_schemas = graph_arc_schemas(graph)?;
            for node in &graph.nodes {
                if node.inputs.len() != 1 {
                    return Err(OperationRunnerError::new(format!(
                        "operation node `{}` must expose one graph input",
                        node.id
                    )));
                }
                let input_type = arc_schemas
                    .get(&node.inputs[0])
                    .ok_or_else(|| {
                        OperationRunnerError::new(format!(
                            "operation node `{}` has no schema for input ARC `{}`",
                            node.id, node.inputs[0]
                        ))
                    })?
                    .clone();
                let key = (node.operator.clone(), node.operator_version.clone());
                let slot = match slots.get(&key) {
                    Some(slot) => Arc::clone(slot),
                    None => Arc::new(ScopedOperatorSlot::new(
                        operator_name(&node.operator)?,
                        operator_version(&node.operator_version)?,
                        input_type.clone(),
                        node.output.schema.clone(),
                    )),
                };
                if slot.input_type != input_type || slot.output_type != node.output.schema {
                    return Err(OperationRunnerError::new(format!(
                        "operator `{}@{}` has incompatible graph ARC schemas",
                        node.operator, node.operator_version
                    )));
                }
                slots.entry(key).or_insert(slot);
                nodes.insert(
                    (kind, node.id.clone()),
                    PreparedNode {
                        graph_id: format!("{}.{}", graph.id, node.id),
                        graph_version: graph.version.clone(),
                        name: operator_name(&node.operator)?,
                        operator_version: operator_version(&node.operator_version)?,
                        input_type,
                        output_type: node.output.schema.clone(),
                        input_arc: node.inputs[0].clone(),
                        output_arc: node.output.id.clone(),
                        selector_free: node.iterator == pipeline_runtime::IteratorKind::Whole
                            && node.input_selector.predicate.is_none()
                            && node.input_selector.include.is_empty()
                            && node.input_selector.exclude.is_empty()
                            && node.output_selector.predicate.is_none()
                            && node.output_selector.include.is_empty()
                            && node.output_selector.exclude.is_empty(),
                    },
                );
            }
        }

        let mut registry = Registry::default();
        for slot in slots.values() {
            registry.register(ArcOperator(Arc::clone(slot)))?;
        }

        let request =
            pipeline_runtime::compile(request_graph.clone(), &registry, &BTreeSet::new())?;
        let request_ingress = pipeline_runtime::compile(
            prepare_graph_range(
                &request_graph,
                request.node_ids(),
                "normalize_request_losslessly",
                Some("resolve_target"),
                &format!("{}.ingress", request_graph.id),
            )?,
            &registry,
            &BTreeSet::new(),
        )?;
        let request_planning = pipeline_runtime::compile(
            prepare_graph_range(
                &request_graph,
                request.node_ids(),
                "plan_execution",
                Some("govern_chat_request"),
                &format!("{}.planning", request_graph.id),
            )?,
            &registry,
            &BTreeSet::new(),
        )?;
        let request_outbound = pipeline_runtime::compile(
            prepare_graph_range(
                &request_graph,
                request.node_ids(),
                "project_standard_provider_request",
                None,
                REQUEST_OUTBOUND_GRAPH_ID,
            )?,
            &registry,
            &BTreeSet::new(),
        )?;
        let response =
            pipeline_runtime::compile(response_graph.clone(), &registry, &BTreeSet::new())?;
        let response_projection = pipeline_runtime::compile(
            prepare_graph_range(
                &response_graph,
                response.node_ids(),
                "adjust_provider_private_response",
                Some("inverse_project_client_response"),
                &format!("{}.project", response_graph.id),
            )?,
            &registry,
            &BTreeSet::new(),
        )?;
        let response_after_normalization = pipeline_runtime::compile(
            prepare_graph_range(
                &response_graph,
                response.node_ids(),
                "govern_chat_response",
                None,
                &format!("{}.govern_chat_response", response_graph.id),
            )?,
            &registry,
            &BTreeSet::new(),
        )?;
        let normalized_response_projection = pipeline_runtime::compile(
            prepare_graph_range(
                &response_graph,
                response.node_ids(),
                "govern_chat_response",
                Some("inverse_project_client_response"),
                &format!("{}.normalized_project", response_graph.id),
            )?,
            &registry,
            &BTreeSet::new(),
        )?;
        let error = pipeline_runtime::compile(error_graph.clone(), &registry, &BTreeSet::new())?;

        Ok(Self {
            request,
            request_ingress,
            request_planning,
            request_outbound,
            response,
            response_after_normalization,
            response_projection,
            normalized_response_projection,
            error,
            slots,
            nodes,
        })
    }

    fn node_id_for_operator(
        &self,
        kind: V3OperationGraph,
        name: &str,
        version: &str,
    ) -> Option<String> {
        self.nodes.iter().find_map(|((node_kind, node_id), node)| {
            (*node_kind == kind && node.name == name && node.operator_version == version)
                .then(|| node_id.clone())
        })
    }

    /// Runs one complete canonical graph in a single Runtime::run invocation.
    ///
    /// Every node must be bound to exactly one operator. Typed control that a
    /// later node needs is carried by the operator instances themselves (for
    /// example through shared Arc<Mutex<..>> slots), so the caller never
    /// returns to the outer Rust loop between graph nodes.
    fn run_whole_graph(
        &self,
        kind: V3OperationGraph,
        input: Value,
        operators: Vec<Box<dyn Operator>>,
    ) -> Result<Value, OperationRunnerError> {
        let (graph, input_arc, output_arc) = match kind {
            V3OperationGraph::Request => (
                &self.request,
                REQUEST_GRAPH_INPUT_ARC,
                REQUEST_GRAPH_OUTPUT_ARC,
            ),
            V3OperationGraph::Response => (
                &self.response,
                RESPONSE_GRAPH_INPUT_ARC,
                RESPONSE_GRAPH_OUTPUT_ARC,
            ),
            V3OperationGraph::Error => (&self.error, ERROR_GRAPH_INPUT_ARC, ERROR_GRAPH_OUTPUT_ARC),
        };
        self.run_graph(
            kind,
            graph,
            (input_arc, output_arc),
            input,
            operators,
            None,
            None,
        )
    }

    fn run_graph(
        &self,
        kind: V3OperationGraph,
        graph: &CompiledGraph,
        (input_arc, output_arc): (&str, &str),
        input: Value,
        operators: Vec<Box<dyn Operator>>,
        origin_kind: Option<V3RequestOriginKind>,
        observe: Option<&mut dyn FnMut(&[Event])>,
    ) -> Result<Value, OperationRunnerError> {
        let execution_id = next_execution_id(kind, graph.id());
        let mut bound_slots = BoundSlots {
            execution_id: execution_id.clone(),
            slots: Vec::new(),
        };
        let mut bound_nodes = BTreeSet::new();
        for operator in operators {
            let name = operator.name();
            let version = operator.version();
            let node_id = self
                .node_id_for_operator(kind, name, version)
                .ok_or_else(|| {
                    OperationRunnerError::new(format!(
                        "operator {name}@{version} is not a canonical {} graph node",
                        kind.label()
                    ))
                })?;
            if !bound_nodes.insert(node_id.clone()) {
                return Err(OperationRunnerError::new(format!(
                    "{} graph node {node_id} received more than one operator binding",
                    kind.label()
                )));
            }
            let node = self.nodes.get(&(kind, node_id.clone())).ok_or_else(|| {
                OperationRunnerError::new(format!("unknown canonical node {node_id}"))
            })?;
            let slot = self
                .slots
                .get(&(node.name.to_string(), node.operator_version.to_string()))
                .ok_or_else(|| {
                    OperationRunnerError::new(format!(
                        "precompiled graph omitted operator `{}@{}`",
                        node.name, node.operator_version
                    ))
                })?;
            slot.bind(&execution_id, operator)?;
            bound_slots.slots.push(Arc::clone(slot));
        }
        let expected: BTreeSet<String> = graph.node_ids().map(str::to_string).collect();
        if bound_nodes != expected {
            let missing = expected
                .difference(&bound_nodes)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            return Err(OperationRunnerError::new(format!(
                "{} graph is missing operator bindings for nodes: {missing}",
                kind.label()
            )));
        }
        let identity = graph_identity(graph.id(), graph.version(), execution_id, origin_kind);
        let result = Runtime::new(BTreeSet::new()).run(
            graph,
            identity,
            HashMap::from([(input_arc.to_string(), input)]),
            &Cancellation::default(),
        );
        #[cfg(feature = "test-hooks")]
        if kind == V3OperationGraph::Error {
            record_error_completions(match &result {
                Ok(result) => &result.journal,
                Err(failure) => &failure.journal,
            });
        }
        if let Some(observe) = observe {
            observe(match &result {
                Ok(result) => &result.journal,
                Err(failure) => &failure.journal,
            });
        }
        result?
            .outputs
            .remove(output_arc)
            .map(|output| output.payload)
            .ok_or_else(|| {
                OperationRunnerError::new(format!(
                    "{} graph did not produce sink {output_arc}",
                    kind.label()
                ))
            })
    }
}

struct ArcOperator(Arc<ScopedOperatorSlot>);

impl Operator for ArcOperator {
    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn version(&self) -> &'static str {
        self.0.version()
    }

    fn input_type(&self) -> ValueType {
        self.0.input_type()
    }

    fn output_type(&self) -> ValueType {
        self.0.output_type()
    }

    fn execute(&self, input: Value, context: &OperatorContext) -> Result<Value, String> {
        self.0.execute(input, context)
    }
}

fn graph_arc_schemas(graph: &Graph) -> Result<BTreeMap<ArcId, ValueType>, OperationRunnerError> {
    let mut schemas = BTreeMap::new();
    for input in &graph.inputs {
        schemas.insert(input.id.clone(), input.schema.clone());
    }
    for node in &graph.nodes {
        schemas.insert(node.output.id.clone(), node.output.schema.clone());
    }
    Ok(schemas)
}

fn prepare_node_slice(
    graph: &Graph,
    node: &pipeline_runtime::Node,
) -> Result<Graph, OperationRunnerError> {
    if node.inputs.len() != 1 {
        return Err(OperationRunnerError::new(format!(
            "node `{}` has multiple input ARCs",
            node.id
        )));
    }
    let input_arc = &node.inputs[0];
    let input = graph
        .inputs
        .iter()
        .chain(graph.nodes.iter().map(|node| &node.output))
        .find(|arc| &arc.id == input_arc)
        .cloned()
        .ok_or_else(|| {
            OperationRunnerError::new(format!(
                "node `{}` input ARC `{input_arc}` has no producer",
                node.id
            ))
        })?;
    let graph_id = format!("{}.{}", graph.id, node.id);
    Ok(Graph {
        id: graph_id,
        version: graph.version.clone(),
        inputs: vec![input],
        nodes: vec![node.clone()],
        edges: Vec::new(),
        outputs: vec![node.output.id.clone()],
    })
}

fn prepare_graph_range<'a>(
    graph: &Graph,
    topological_order: impl Iterator<Item = &'a str>,
    first_node: &str,
    last_node: Option<&str>,
    id: &str,
) -> Result<Graph, OperationRunnerError> {
    let first = graph
        .nodes
        .iter()
        .find(|node| node.id == first_node)
        .ok_or_else(|| {
            OperationRunnerError::new(format!("graph {} omitted {first_node}", graph.id))
        })?;
    let mut selected = BTreeSet::new();
    for node in topological_order.skip_while(|id| *id != first.id) {
        selected.insert(node);
        if last_node == Some(node) {
            break;
        }
    }
    let mut suffix = prepare_node_slice(graph, first)?;
    suffix.id = id.to_string();
    suffix.nodes = graph
        .nodes
        .iter()
        .filter(|node| selected.contains(node.id.as_str()))
        .cloned()
        .collect();
    suffix.edges = graph
        .edges
        .iter()
        .filter(|edge| selected.contains(edge.from.as_str()) && selected.contains(edge.to.as_str()))
        .cloned()
        .collect();
    suffix.outputs = match last_node {
        Some(last_node) => vec![suffix
            .nodes
            .iter()
            .find(|node| node.id == last_node)
            .ok_or_else(|| {
                OperationRunnerError::new(format!("graph {} omitted {last_node}", graph.id))
            })?
            .output
            .id
            .clone()],
        None => graph.outputs.clone(),
    };
    Ok(suffix)
}

fn operator_name(name: &str) -> Result<&'static str, OperationRunnerError> {
    table_fsm::select(OPERATOR_NAMES, |candidate| *candidate == name)
        .copied()
        .ok_or_else(|| {
            OperationRunnerError::new(format!("unsupported canonical operator `{name}`"))
        })
}

fn operator_version(version: &str) -> Result<&'static str, OperationRunnerError> {
    match version {
        "1" => Ok("1"),
        _ => Err(OperationRunnerError::new(format!(
            "unsupported canonical operator version `{version}`"
        ))),
    }
}

fn graph_identity(
    graph_id: &str,
    graph_version: &str,
    execution_id: String,
    origin_kind: Option<V3RequestOriginKind>,
) -> Identity {
    Identity {
        project_id: "routecodex-v3".to_string(),
        graph_id: graph_id.to_string(),
        graph_version: graph_version.to_string(),
        execution_id,
        attempt_id: origin_kind
            .map_or("operation-slice", V3RequestOriginKind::as_str)
            .to_owned(),
    }
}

fn next_execution_id(kind: V3OperationGraph, node_id: &str) -> String {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "{}-{node_id}-{}",
        kind.label(),
        SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn precompiled_runner() -> Result<&'static PreparedOperationRunner, OperationRunnerError> {
    static RUNNER: OnceLock<Result<PreparedOperationRunner, OperationRunnerError>> =
        OnceLock::new();
    RUNNER
        .get_or_init(PreparedOperationRunner::compile)
        .as_ref()
        .map_err(Clone::clone)
}

pub fn run_precompiled_request_graph(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
) -> Result<Value, OperationRunnerError> {
    precompiled_runner()?.run_whole_graph(V3OperationGraph::Request, input, operators)
}

pub(super) struct V3PrecompiledErrorDecisionContext {
    pub source_projection: Value,
    pub scope: routecodex_v3_error::V3ErrorActionScope,
    pub route_pool_remaining_after_exclusion: usize,
    pub default_pool_available: bool,
    pub classify: fn(
        routecodex_v3_error::V3Error01SourceRaised,
    ) -> Result<routecodex_v3_error::V3Error02Classified, String>,
    pub local_action: fn(
        routecodex_v3_error::V3Error02Classified,
        routecodex_v3_error::V3ErrorActionScope,
        usize,
    ) -> routecodex_v3_error::V3Error03TargetLocalAction,
    pub exhaustion: fn(
        routecodex_v3_error::V3Error03TargetLocalAction,
        usize,
        bool,
    ) -> routecodex_v3_error::V3Error04TargetExhaustionDecision,
    pub decide: fn(
        routecodex_v3_error::V3Error04TargetExhaustionDecision,
    ) -> routecodex_v3_error::V3Error05ExecutionDecision,
}

pub(super) enum V3PrecompiledErrorDecisionState {
    Source(routecodex_v3_error::V3Error01SourceRaised),
    Classified(routecodex_v3_error::V3Error02Classified),
    LocalAction(routecodex_v3_error::V3Error03TargetLocalAction),
    Exhaustion(routecodex_v3_error::V3Error04TargetExhaustionDecision),
}

type V3PrecompiledErrorDecisionChain = pipeline_runtime::ontology::CompiledChain<
    V3PrecompiledErrorDecisionContext,
    V3PrecompiledErrorDecisionState,
    (Value, routecodex_v3_error::V3Error05ExecutionDecision),
    4,
>;

fn chip_precompiled_err02_classify(
    ctx: &V3PrecompiledErrorDecisionContext,
    state: V3PrecompiledErrorDecisionState,
) -> Result<
    std::ops::ControlFlow<
        (Value, routecodex_v3_error::V3Error05ExecutionDecision),
        V3PrecompiledErrorDecisionState,
    >,
    String,
> {
    let V3PrecompiledErrorDecisionState::Source(source) = state else {
        return Err("ERROR_DECISION_CHIP_INVALID_STEP_ORDER".into());
    };
    let prepared = precompiled_runner()
        .map_err(|error| error.to_string())?
        .nodes
        .get(&(V3OperationGraph::Error, "error_err02_classified".to_owned()))
        .ok_or_else(|| "unknown error node error_err02_classified".to_owned())?;
    if !value_type_accepts(&prepared.input_type, &ctx.source_projection) {
        return Err(format!(
            "graph input ARC `{}` violates schema",
            prepared.input_arc
        ));
    }
    let classified = (ctx.classify)(source)?;
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err02_classified");
    Ok(std::ops::ControlFlow::Continue(
        V3PrecompiledErrorDecisionState::Classified(classified),
    ))
}

fn chip_precompiled_err03_local_action(
    ctx: &V3PrecompiledErrorDecisionContext,
    state: V3PrecompiledErrorDecisionState,
) -> Result<
    std::ops::ControlFlow<
        (Value, routecodex_v3_error::V3Error05ExecutionDecision),
        V3PrecompiledErrorDecisionState,
    >,
    String,
> {
    let V3PrecompiledErrorDecisionState::Classified(classified) = state else {
        return Err("ERROR_DECISION_CHIP_INVALID_STEP_ORDER".into());
    };
    let local = (ctx.local_action)(
        classified,
        ctx.scope.clone(),
        ctx.route_pool_remaining_after_exclusion,
    );
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err03_target_local_action");
    Ok(std::ops::ControlFlow::Continue(
        V3PrecompiledErrorDecisionState::LocalAction(local),
    ))
}

fn chip_precompiled_err04_exhaustion(
    ctx: &V3PrecompiledErrorDecisionContext,
    state: V3PrecompiledErrorDecisionState,
) -> Result<
    std::ops::ControlFlow<
        (Value, routecodex_v3_error::V3Error05ExecutionDecision),
        V3PrecompiledErrorDecisionState,
    >,
    String,
> {
    let V3PrecompiledErrorDecisionState::LocalAction(local) = state else {
        return Err("ERROR_DECISION_CHIP_INVALID_STEP_ORDER".into());
    };
    let exhaustion = (ctx.exhaustion)(
        local,
        ctx.route_pool_remaining_after_exclusion,
        ctx.default_pool_available,
    );
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err04_target_exhaustion");
    Ok(std::ops::ControlFlow::Continue(
        V3PrecompiledErrorDecisionState::Exhaustion(exhaustion),
    ))
}

fn chip_precompiled_err05_decision(
    ctx: &V3PrecompiledErrorDecisionContext,
    state: V3PrecompiledErrorDecisionState,
) -> Result<
    std::ops::ControlFlow<
        (Value, routecodex_v3_error::V3Error05ExecutionDecision),
        V3PrecompiledErrorDecisionState,
    >,
    String,
> {
    let V3PrecompiledErrorDecisionState::Exhaustion(exhaustion) = state else {
        return Err("ERROR_DECISION_CHIP_INVALID_STEP_ORDER".into());
    };
    let decision = (ctx.decide)(exhaustion);
    let projection = serde_json::to_value(&decision).map_err(|error| error.to_string())?;
    let prepared = precompiled_runner()
        .map_err(|error| error.to_string())?
        .nodes
        .get(&(
            V3OperationGraph::Error,
            "error_err05_execution_decision".to_owned(),
        ))
        .ok_or_else(|| "unknown error node error_err05_execution_decision".to_owned())?;
    if !value_type_accepts(&prepared.output_type, &projection) {
        return Err(format!(
            "operator `{}` output violates ARC `{}` schema",
            prepared.name, prepared.output_arc
        ));
    }
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err05_execution_decision");
    Ok(std::ops::ControlFlow::Break((projection, decision)))
}

pub(super) fn precompiled_error_02_to_05_chain(
) -> Result<&'static V3PrecompiledErrorDecisionChain, OperationRunnerError> {
    use pipeline_runtime::ontology::{bind_chips, Chip, Effect};
    static CHAIN: OnceLock<Result<V3PrecompiledErrorDecisionChain, OperationRunnerError>> =
        OnceLock::new();
    CHAIN
        .get_or_init(|| {
            bind_chips(
                "v3.operation_runner.error.error_err02_to_error_err05",
                ERROR_SOURCE_ARC,
                ERROR_DECISION_ARC,
                [
                    Chip::new(
                        "error_err02_classified",
                        "error-source",
                        "error-classified",
                        Effect::Pure,
                        chip_precompiled_err02_classify,
                    ),
                    Chip::new(
                        "error_err03_target_local_action",
                        "error-classified",
                        "error-target-local-action",
                        Effect::Pure,
                        chip_precompiled_err03_local_action,
                    ),
                    Chip::new(
                        "error_err04_target_exhaustion",
                        "error-target-local-action",
                        "error-target-exhaustion",
                        Effect::Read,
                        chip_precompiled_err04_exhaustion,
                    ),
                    Chip::new(
                        "error_err05_execution_decision",
                        "error-target-exhaustion",
                        "error-execution-decision",
                        Effect::Pure,
                        chip_precompiled_err05_decision,
                    ),
                ],
            )
            .map_err(OperationRunnerError::from)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(super) fn run_precompiled_error_02_to_05(
    ctx: &V3PrecompiledErrorDecisionContext,
    source: routecodex_v3_error::V3Error01SourceRaised,
) -> Result<(Value, routecodex_v3_error::V3Error05ExecutionDecision), OperationRunnerError> {
    precompiled_runner()?;
    precompiled_error_02_to_05_chain()?
        .run(ctx, V3PrecompiledErrorDecisionState::Source(source))
        .map_err(OperationRunnerError::new)
}

pub(super) fn run_direct_typed_error_stage<T>(
    node_id: &'static str,
    input: Value,
    operation: impl FnOnce(Value) -> Result<(Value, T), OperationRunnerError>,
) -> Result<(Value, T), OperationRunnerError> {
    let prepared = precompiled_runner()?
        .nodes
        .get(&(V3OperationGraph::Error, node_id.to_owned()))
        .ok_or_else(|| OperationRunnerError::new(format!("unknown error node {node_id}")))?;
    if !prepared.selector_free {
        return Err(OperationRunnerError::new(format!(
            "operation node `{node_id}` must declare an empty selector and whole-value iteration"
        )));
    }
    if !value_type_accepts(&prepared.input_type, &input) {
        return Err(OperationRunnerError::new(format!(
            "graph input ARC `{}` violates schema",
            prepared.input_arc
        )));
    }
    let (output, typed) = operation(input)?;
    if !value_type_accepts(&prepared.output_type, &output) {
        return Err(OperationRunnerError::new(format!(
            "operator `{}` output violates ARC `{}` schema",
            prepared.name, prepared.output_arc
        )));
    }
    #[cfg(feature = "test-hooks")]
    record_error_completion(node_id);
    Ok((output, typed))
}

#[cfg(feature = "test-hooks")]
static ERROR_COMPLETIONS: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

#[cfg(feature = "test-hooks")]
pub(super) fn record_error_completion(node_id: &str) {
    if let Some(index) = [
        "error_err01_source_raised",
        "error_err02_classified",
        "error_err03_target_local_action",
        "error_err04_target_exhaustion",
        "error_err05_execution_decision",
        "error_err06_client_projected",
    ]
    .iter()
    .position(|stage| *stage == node_id)
    {
        ERROR_COMPLETIONS[index].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(feature = "test-hooks")]
fn record_error_completions(journal: &[Event]) {
    for event in journal {
        let Event::NodeCompleted { node_id, .. } = event else {
            continue;
        };
        record_error_completion(node_id);
    }
}

#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn v3_test_error_operator_executions() -> [u64; 6] {
    ERROR_COMPLETIONS
        .each_ref()
        .map(|count| count.load(std::sync::atomic::Ordering::Relaxed))
}

pub(super) type NodeCallback = Box<dyn FnOnce(Value) -> Result<Value, String> + Send>;

fn value_type_accepts(schema: &ValueType, value: &Value) -> bool {
    match schema {
        ValueType::Any => true,
        ValueType::Null => value.is_null(),
        ValueType::Boolean => value.is_boolean(),
        ValueType::Number => value.is_number(),
        ValueType::String => value.is_string(),
        ValueType::Array => value.is_array(),
        ValueType::ArrayOf(item_type) => value
            .as_array()
            .is_some_and(|items| items.iter().all(|item| value_type_accepts(item_type, item))),
        ValueType::Object => value.is_object(),
    }
}

pub(super) fn run_typed_precompiled_node<T: Send + 'static, E: Send + 'static>(
    kind: V3OperationGraph,
    input: Value,
    origin_kind: Option<V3RequestOriginKind>,
    trace: Option<&mut Vec<&'static str>>,
    operation: impl FnOnce(Value) -> Result<(Value, T), E> + Send + 'static,
    bind: impl FnOnce(NodeCallback) -> (&'static str, Box<dyn Operator>),
    runner_error: impl FnOnce(String) -> E,
) -> Result<(Value, T), E> {
    let outcome: Arc<Mutex<Option<Result<T, E>>>> = Arc::new(Mutex::new(None));
    let carrier = Arc::clone(&outcome);
    let callback = Box::new(move |input: Value| {
        let (typed, payload) = match operation(input) {
            Ok((payload, typed)) => (Ok(typed), Ok(payload)),
            Err(error) => (Err(error), Err("typed operation failed".to_owned())),
        };
        *carrier
            .lock()
            .map_err(|_| "typed operation outcome is poisoned".to_owned())? = Some(typed);
        payload
    });
    let (node_id, operator) = bind(callback);
    let executed: Result<Value, String> = (move || {
        let prepared = precompiled_runner()
            .map_err(|error| error.to_string())?
            .nodes
            .get(&(kind, node_id.to_owned()))
            .ok_or_else(|| format!("unknown {} node {node_id}", kind.label()))?;
        if operator.name() != prepared.name || operator.version() != prepared.operator_version {
            return Err(format!(
                "prepared node expects operator `{}@{}`, got `{}@{}`",
                prepared.name,
                prepared.operator_version,
                operator.name(),
                operator.version()
            ));
        }
        if !prepared.selector_free {
            // The direct entry bypasses DAGpipe selectors and item iteration, so a
            // node that relied on them would silently change meaning.
            return Err(format!(
                "operation node `{node_id}` must declare an empty selector and whole-value iteration"
            ));
        }
        if !value_type_accepts(&prepared.input_type, &input) {
            return Err(format!(
                "graph input ARC `{}` violates schema",
                prepared.input_arc
            ));
        }
        if !value_type_accepts(&operator.input_type(), &input) {
            return Err(format!(
                "selected input violates operator `{}` input contract",
                operator.name()
            ));
        }
        let execution_id = next_execution_id(kind, node_id);
        let context = OperatorContext {
            identity: graph_identity(
                &prepared.graph_id,
                &prepared.graph_version,
                execution_id,
                origin_kind,
            ),
            node_id: node_id.to_owned(),
        };
        let output = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            operator.execute(input, &context)
        }))
        .map_err(|panic| {
            let message = panic
                .downcast_ref::<&str>()
                .map(|message| (*message).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string panic payload".to_owned());
            format!("operator execute panicked: {message}")
        })??;
        if !value_type_accepts(&operator.output_type(), &output) {
            return Err(format!(
                "operator `{}` output violates its declared output contract",
                operator.name()
            ));
        }
        if !value_type_accepts(&prepared.output_type, &output) {
            return Err(format!(
                "operator `{}` output violates ARC `{}` schema",
                operator.name(),
                prepared.output_arc
            ));
        }
        Ok(output)
    })();
    if executed.is_ok() {
        #[cfg(feature = "test-hooks")]
        if kind == V3OperationGraph::Error {
            record_error_completion(node_id);
        }
        if let Some(trace) = trace {
            trace.push(node_id);
        }
    }
    let typed = outcome.lock().ok().and_then(|mut value| value.take());
    match (executed, typed) {
        (Ok(payload), Some(Ok(typed))) => Ok((payload, typed)),
        (_, Some(Err(error))) => Err(error),
        (Err(error), _) => Err(runner_error(error)),
        (Ok(_), None) => Err(runner_error(format!("{node_id} omitted its typed outcome"))),
    }
}

pub(super) fn run_precompiled_request_ingress(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
    origin_kind: Option<V3RequestOriginKind>,
) -> Result<Value, OperationRunnerError> {
    let runner = precompiled_runner()?;
    runner.run_graph(
        V3OperationGraph::Request,
        &runner.request_ingress,
        (super::CLIENT_JSON_ARC, REQUEST_INGRESS_OUTPUT_ARC),
        input,
        operators,
        origin_kind,
        None,
    )
}

pub(super) fn run_precompiled_request_planning(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
) -> Result<Value, OperationRunnerError> {
    let runner = precompiled_runner()?;
    runner.run_graph(
        V3OperationGraph::Request,
        &runner.request_planning,
        (REQUEST_INGRESS_OUTPUT_ARC, "governed-request"),
        input,
        operators,
        None,
        None,
    )
}

pub(crate) fn run_precompiled_request_outbound(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<Value, OperationRunnerError> {
    let runner = precompiled_runner()?;
    let mut observe = trace.map(|trace| {
        move |journal: &[Event]| {
            let stages = [
                "project_standard_provider_request",
                "adjust_provider_private_request",
                "encode_provider_wire",
                "construct_transport_request",
            ];
            for event in journal {
                match event {
                    Event::NodeCompleted { node_id, .. } => {
                        trace.extend(
                            table_fsm::select(&stages, |stage| *stage == node_id.as_str()).copied(),
                        );
                    }
                    Event::ExecutionCompleted => trace.push(REQUEST_OUTBOUND_GRAPH_ID),
                    _ => {}
                }
            }
        }
    });
    runner.run_graph(
        V3OperationGraph::Request,
        &runner.request_outbound,
        ("governed-request", REQUEST_GRAPH_OUTPUT_ARC),
        input,
        operators,
        None,
        observe
            .as_mut()
            .map(|observe| observe as &mut dyn FnMut(&[Event])),
    )
}

pub fn run_precompiled_response_graph(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
) -> Result<Value, OperationRunnerError> {
    precompiled_runner()?.run_whole_graph(V3OperationGraph::Response, input, operators)
}

pub(crate) fn run_precompiled_normalized_response_graph(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
) -> Result<Value, OperationRunnerError> {
    let runner = precompiled_runner()?;
    runner.run_graph(
        V3OperationGraph::Response,
        &runner.response_after_normalization,
        ("canonical-response", RESPONSE_GRAPH_OUTPUT_ARC),
        input,
        operators,
        None,
        None,
    )
}

pub(crate) fn run_precompiled_response_projection_graph(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
    is_raw: bool,
) -> Result<Value, OperationRunnerError> {
    let runner = precompiled_runner()?;
    let (graph, input_arc) = if is_raw {
        (&runner.response_projection, RESPONSE_GRAPH_INPUT_ARC)
    } else {
        (&runner.normalized_response_projection, "canonical-response")
    };
    runner.run_graph(
        V3OperationGraph::Response,
        graph,
        (input_arc, RESPONSE_PROJECTION_OUTPUT_ARC),
        input,
        operators,
        None,
        None,
    )
}

pub fn initialize() -> Result<(), OperationRunnerError> {
    precompiled_runner()?;
    Ok(())
}

pub fn precompiled_node_ids(kind: V3OperationGraph) -> Result<Vec<String>, OperationRunnerError> {
    let runner = precompiled_runner()?;
    let mut nodes = runner
        .nodes
        .keys()
        .filter(|(graph, _)| *graph == kind)
        .map(|(_, node)| node.clone())
        .collect::<Vec<_>>();
    nodes.sort();
    Ok(nodes)
}

pub fn compiled_graph_node_ids(
    kind: V3OperationGraph,
) -> Result<Vec<String>, OperationRunnerError> {
    let runner = precompiled_runner()?;
    let graph = match kind {
        V3OperationGraph::Request => &runner.request,
        V3OperationGraph::Response => &runner.response,
        V3OperationGraph::Error => &runner.error,
    };
    Ok(graph.node_ids().map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_closeout_suffix_follows_graph_edges_after_reordering_declarations() {
        let mut graph = pipeline_runtime::parse_graph_json(RESPONSE_GRAPH_JSON).unwrap();
        graph.nodes.reverse();
        let order = pipeline_runtime::graph_topology(&graph).unwrap().order;
        let suffix = prepare_graph_range(
            &graph,
            order.iter().map(String::as_str),
            "govern_chat_response",
            None,
            "test.response.suffix",
        )
        .unwrap();
        assert_eq!(
            pipeline_runtime::graph_topology(&suffix).unwrap().order,
            [
                "govern_chat_response",
                "inverse_project_client_response",
                "frame_committed_client_response",
            ],
        );
    }
}
