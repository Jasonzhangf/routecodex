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
const ERROR_GRAPH_INPUT_ARC: &str = "source-failure";
const ERROR_GRAPH_OUTPUT_ARC: &str = "internal-error-outcome";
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
    response: CompiledGraph,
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

        let request = pipeline_runtime::compile(request_graph, &registry, &BTreeSet::new())?;
        let response = pipeline_runtime::compile(response_graph, &registry, &BTreeSet::new())?;
        let error = pipeline_runtime::compile(error_graph, &registry, &BTreeSet::new())?;

        Ok(Self {
            request,
            response,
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

#[cfg(test)]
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

#[cfg(test)]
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

fn chip_precompiled_err02_classify(
    ctx: &V3PrecompiledErrorDecisionContext,
    source: routecodex_v3_error::V3Error01SourceRaised,
) -> Result<routecodex_v3_error::V3Error02Classified, String> {
    let prepared = precompiled_runner()
        .map_err(|error| error.to_string())?
        .nodes
        .get(&(V3OperationGraph::Error, "error_err02_classified".to_owned()))
        .ok_or_else(|| "unknown error node error_err02_classified".to_owned())?;
    pipeline_runtime::ontology::gate::require(
        value_type_accepts(&prepared.input_type, &ctx.source_projection),
        "ERROR_SOURCE_SCHEMA_MISMATCH",
    )
    .map_err(|_| format!("graph input ARC `{}` violates schema", prepared.input_arc))?;
    let classified = (ctx.classify)(source)?;
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err02_classified");
    Ok(classified)
}

fn chip_precompiled_err03_local_action(
    ctx: &V3PrecompiledErrorDecisionContext,
    classified: routecodex_v3_error::V3Error02Classified,
) -> Result<routecodex_v3_error::V3Error03TargetLocalAction, String> {
    let local = (ctx.local_action)(
        classified,
        ctx.scope.clone(),
        ctx.route_pool_remaining_after_exclusion,
    );
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err03_target_local_action");
    Ok(local)
}

fn chip_precompiled_err04_exhaustion(
    ctx: &V3PrecompiledErrorDecisionContext,
    local: routecodex_v3_error::V3Error03TargetLocalAction,
) -> Result<routecodex_v3_error::V3Error04TargetExhaustionDecision, String> {
    let exhaustion = (ctx.exhaustion)(
        local,
        ctx.route_pool_remaining_after_exclusion,
        ctx.default_pool_available,
    );
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err04_target_exhaustion");
    Ok(exhaustion)
}

fn chip_precompiled_err05_decision(
    ctx: &V3PrecompiledErrorDecisionContext,
    exhaustion: routecodex_v3_error::V3Error04TargetExhaustionDecision,
) -> Result<(Value, routecodex_v3_error::V3Error05ExecutionDecision), String> {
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
    pipeline_runtime::ontology::gate::require(
        value_type_accepts(&prepared.output_type, &projection),
        "ERROR_DECISION_SCHEMA_MISMATCH",
    )
    .map_err(|_| {
        format!(
            "operator `{}` output violates ARC `{}` schema",
            prepared.name, prepared.output_arc
        )
    })?;
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err05_execution_decision");
    Ok((projection, decision))
}

#[appsdk_chip_compiler::compile_chips(typed)]
pub(super) fn precompiled_error_02_to_05_circuit() -> impl pipeline_runtime::ontology::CompositeChip<
    V3PrecompiledErrorDecisionContext,
    routecodex_v3_error::V3Error01SourceRaised,
    (Value, routecodex_v3_error::V3Error05ExecutionDecision),
> {
    pipeline_runtime::ontology::StaticChain::bind_chips(
        "v3.operation_runner.error.error_err02_to_error_err05",
        "error-source",
        "error-execution-decision",
        [
            pipeline_runtime::ontology::Chip::new(
                "error_err02_classified",
                "error-source",
                "error-classified",
                pipeline_runtime::ontology::Effect::Read,
                chip_precompiled_err02_classify,
            ),
            pipeline_runtime::ontology::Chip::new(
                "error_err03_target_local_action",
                "error-classified",
                "error-target-local-action",
                pipeline_runtime::ontology::Effect::Pure,
                chip_precompiled_err03_local_action,
            ),
            pipeline_runtime::ontology::Chip::new(
                "error_err04_target_exhaustion",
                "error-target-local-action",
                "error-target-exhaustion",
                pipeline_runtime::ontology::Effect::Read,
                chip_precompiled_err04_exhaustion,
            ),
            pipeline_runtime::ontology::Chip::new(
                "error_err05_execution_decision",
                "error-target-exhaustion",
                "error-execution-decision",
                pipeline_runtime::ontology::Effect::Read,
                chip_precompiled_err05_decision,
            ),
        ],
    )
}

pub(super) fn run_precompiled_error_02_to_05(
    ctx: &V3PrecompiledErrorDecisionContext,
    source: routecodex_v3_error::V3Error01SourceRaised,
) -> Result<(Value, routecodex_v3_error::V3Error05ExecutionDecision), OperationRunnerError> {
    use pipeline_runtime::ontology::CompositeChip;
    precompiled_runner()?;
    precompiled_error_02_to_05_circuit()
        .run(ctx, source)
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

pub(crate) fn validate_prepared_node_input(
    kind: V3OperationGraph,
    node_id: &'static str,
    input: &Value,
) -> Result<(), String> {
    let prepared = precompiled_runner()
        .map_err(|error| error.to_string())?
        .nodes
        .get(&(kind, node_id.to_owned()))
        .ok_or_else(|| format!("unknown {} node {node_id}", kind.label()))?;
    if !prepared.selector_free {
        return Err(format!(
            "operation node `{node_id}` must declare an empty selector and whole-value iteration"
        ));
    }
    if !value_type_accepts(&prepared.input_type, input) {
        return Err(format!(
            "graph input ARC `{}` violates schema",
            prepared.input_arc
        ));
    }
    Ok(())
}

pub(crate) fn validate_prepared_node_output(
    kind: V3OperationGraph,
    node_id: &'static str,
    output: &Value,
) -> Result<(), String> {
    let prepared = precompiled_runner()
        .map_err(|error| error.to_string())?
        .nodes
        .get(&(kind, node_id.to_owned()))
        .ok_or_else(|| format!("unknown {} node {node_id}", kind.label()))?;
    if !value_type_accepts(&prepared.output_type, output) {
        return Err(format!(
            "operator `{}` output violates ARC `{}` schema",
            prepared.name, prepared.output_arc
        ));
    }
    Ok(())
}

pub(super) fn run_direct_typed_graph_stage<T, E>(
    kind: V3OperationGraph,
    node_id: &'static str,
    input: Value,
    trace: Option<&mut Vec<&'static str>>,
    operation: impl FnOnce(Value) -> Result<(Value, T), E>,
    runner_error: impl FnOnce(String) -> E,
) -> Result<(Value, T), E> {
    if let Err(err) = validate_prepared_node_input(kind, node_id, &input) {
        return Err(runner_error(err));
    }
    let (output, typed) =
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(input))) {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(err),
            Err(panic) => {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(|message| (*message).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "non-string panic payload".to_owned());
                return Err(runner_error(format!(
                    "operator execute panicked: {message}"
                )));
            }
        };
    if let Err(err) = validate_prepared_node_output(kind, node_id, &output) {
        return Err(runner_error(err));
    }
    #[cfg(feature = "test-hooks")]
    if kind == V3OperationGraph::Error {
        record_error_completion(node_id);
    }
    if let Some(trace) = trace {
        trace.push(node_id);
    }
    Ok((output, typed))
}

#[allow(clippy::type_complexity)]
enum RequestIngressChipState<N, Out, Err, FNorm, FRes> {
    Raw {
        input: Value,
        normalize: FNorm,
        resolve: FRes,
        map_runner_err: fn(&'static str, OperationRunnerError) -> Err,
    },
    Normalized {
        payload: Value,
        normalized: N,
        resolve: FRes,
        map_runner_err: fn(&'static str, OperationRunnerError) -> Err,
        _marker: std::marker::PhantomData<(Out, Err)>,
    },
}

#[allow(clippy::type_complexity)]
type RequestIngressStepResult<N, Out, Err, FNorm, FRes> = Result<
    std::ops::ControlFlow<
        Result<(Value, Out), Err>,
        RequestIngressChipState<N, Out, Err, FNorm, FRes>,
    >,
    String,
>;

fn chip_request_ingress_normalize<N, Out, Err, FNorm, FRes>(
    _: &(),
    state: RequestIngressChipState<N, Out, Err, FNorm, FRes>,
) -> RequestIngressStepResult<N, Out, Err, FNorm, FRes>
where
    FNorm: FnOnce(Value) -> Result<(Value, N), Err>,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RequestIngressChipState::Raw {
        input,
        normalize,
        resolve,
        map_runner_err,
    } = state
    else {
        return Err("REQUEST_INGRESS_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = validate_prepared_node_input(
        V3OperationGraph::Request,
        "normalize_request_losslessly",
        &input,
    ) {
        return Ok(Break(Err(map_runner_err(
            "normalize_request_losslessly",
            OperationRunnerError::new(err),
        ))));
    }
    let (payload, normalized) = match normalize(input) {
        Ok(pair) => pair,
        Err(err) => return Ok(Break(Err(err))),
    };
    if let Err(err) = validate_prepared_node_output(
        V3OperationGraph::Request,
        "normalize_request_losslessly",
        &payload,
    ) {
        return Ok(Break(Err(map_runner_err(
            "normalize_request_losslessly",
            OperationRunnerError::new(err),
        ))));
    }
    Ok(Continue(RequestIngressChipState::Normalized {
        payload,
        normalized,
        resolve,
        map_runner_err,
        _marker: std::marker::PhantomData,
    }))
}

fn chip_request_ingress_resolve<N, Out, Err, FNorm, FRes>(
    _: &(),
    state: RequestIngressChipState<N, Out, Err, FNorm, FRes>,
) -> RequestIngressStepResult<N, Out, Err, FNorm, FRes>
where
    FRes: FnOnce(Value, N) -> Result<(Value, Out), Err>,
{
    use std::ops::ControlFlow::Break;
    let RequestIngressChipState::Normalized {
        payload,
        normalized,
        resolve,
        map_runner_err,
        ..
    } = state
    else {
        return Err("REQUEST_INGRESS_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) =
        validate_prepared_node_input(V3OperationGraph::Request, "resolve_target", &payload)
    {
        return Ok(Break(Err(map_runner_err(
            "resolve_target",
            OperationRunnerError::new(err),
        ))));
    }
    let (resolved_payload, out) = match resolve(payload, normalized) {
        Ok(pair) => pair,
        Err(err) => return Ok(Break(Err(err))),
    };
    if let Err(err) = validate_prepared_node_output(
        V3OperationGraph::Request,
        "resolve_target",
        &resolved_payload,
    ) {
        return Ok(Break(Err(map_runner_err(
            "resolve_target",
            OperationRunnerError::new(err),
        ))));
    }
    Ok(Break(Ok((resolved_payload, out))))
}

pub(crate) type StatelessChipStep<S, O> = fn(&(), S) -> Result<std::ops::ControlFlow<O, S>, String>;

fn bind_request_ingress_chain<S, O>(
    step_normalize: StatelessChipStep<S, O>,
    step_resolve: StatelessChipStep<S, O>,
) -> Result<pipeline_runtime::ontology::CompiledChain<(), S, O, 2>, pipeline_runtime::CompileError>
{
    use pipeline_runtime::ontology::{Chip, Effect, FixedChips};
    static SLOT: FixedChips<2> = FixedChips::new();
    SLOT.bind_chips(
        "v3.operation_runner.request.ingress",
        super::CLIENT_JSON_ARC,
        REQUEST_INGRESS_OUTPUT_ARC,
        [
            Chip::new(
                "normalize_request_losslessly",
                super::CLIENT_JSON_ARC,
                "canonical-request",
                Effect::Pure,
                step_normalize,
            ),
            Chip::new(
                "resolve_target",
                "canonical-request",
                REQUEST_INGRESS_OUTPUT_ARC,
                Effect::Read,
                step_resolve,
            ),
        ],
    )
}

pub(super) fn run_precompiled_request_ingress<N, Out, Err, FNorm, FRes>(
    input: Value,
    normalize: FNorm,
    resolve: FRes,
    map_runner_err: fn(&'static str, OperationRunnerError) -> Err,
) -> Result<(Value, Out), Err>
where
    FNorm: FnOnce(Value) -> Result<(Value, N), Err>,
    FRes: FnOnce(Value, N) -> Result<(Value, Out), Err>,
{
    let chain = bind_request_ingress_chain(
        chip_request_ingress_normalize::<N, Out, Err, FNorm, FRes>,
        chip_request_ingress_resolve::<N, Out, Err, FNorm, FRes>,
    )
    .map_err(|err| {
        map_runner_err(
            "normalize_request_losslessly",
            OperationRunnerError::from(err),
        )
    })?;
    let initial = RequestIngressChipState::Raw {
        input,
        normalize,
        resolve,
        map_runner_err,
    };
    chain
        .run(&(), initial)
        .map_err(|err| map_runner_err("resolve_target", OperationRunnerError::new(err)))?
}

#[allow(clippy::type_complexity)]
enum RequestPlanningChipState<P, T, E, FPlan, FGov, FMapErr> {
    Start {
        input: Value,
        plan: FPlan,
        govern: FGov,
        runner_error: FMapErr,
    },
    Planned {
        body: Value,
        planned: P,
        govern: FGov,
        runner_error: FMapErr,
        _marker: std::marker::PhantomData<(T, E)>,
    },
}

#[allow(clippy::type_complexity)]
type RequestPlanningStepResult<P, T, E, FPlan, FGov, FMapErr> = Result<
    std::ops::ControlFlow<
        Result<(Value, T), E>,
        RequestPlanningChipState<P, T, E, FPlan, FGov, FMapErr>,
    >,
    String,
>;

fn chip_request_planning_plan<P, T, E, FPlan, FGov, FMapErr>(
    _: &(),
    state: RequestPlanningChipState<P, T, E, FPlan, FGov, FMapErr>,
) -> RequestPlanningStepResult<P, T, E, FPlan, FGov, FMapErr>
where
    FPlan: FnOnce(Value) -> Result<(Value, P), E>,
    FMapErr: Fn(String) -> E,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RequestPlanningChipState::Start {
        input,
        plan,
        govern,
        runner_error,
    } = state
    else {
        return Err("REQUEST_PLANNING_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) =
        validate_prepared_node_input(V3OperationGraph::Request, "plan_execution", &input)
    {
        return Ok(Break(Err(runner_error(err))));
    }
    let (body, planned) = match plan(input) {
        Ok(pair) => pair,
        Err(err) => return Ok(Break(Err(err))),
    };
    if let Err(err) =
        validate_prepared_node_output(V3OperationGraph::Request, "plan_execution", &body)
    {
        return Ok(Break(Err(runner_error(err))));
    }
    Ok(Continue(RequestPlanningChipState::Planned {
        body,
        planned,
        govern,
        runner_error,
        _marker: std::marker::PhantomData,
    }))
}

fn chip_request_planning_govern<P, T, E, FPlan, FGov, FMapErr>(
    _: &(),
    state: RequestPlanningChipState<P, T, E, FPlan, FGov, FMapErr>,
) -> RequestPlanningStepResult<P, T, E, FPlan, FGov, FMapErr>
where
    FGov: FnOnce(Value, P) -> Result<(Value, T), E>,
    FMapErr: Fn(String) -> E,
{
    use std::ops::ControlFlow::Break;
    let RequestPlanningChipState::Planned {
        body,
        planned,
        govern,
        runner_error,
        ..
    } = state
    else {
        return Err("REQUEST_PLANNING_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) =
        validate_prepared_node_input(V3OperationGraph::Request, "govern_chat_request", &body)
    {
        return Ok(Break(Err(runner_error(err))));
    }
    let (governed_body, governed) = match govern(body, planned) {
        Ok(pair) => pair,
        Err(err) => return Ok(Break(Err(err))),
    };
    if let Err(err) = validate_prepared_node_output(
        V3OperationGraph::Request,
        "govern_chat_request",
        &governed_body,
    ) {
        return Ok(Break(Err(runner_error(err))));
    }
    Ok(Break(Ok((governed_body, governed))))
}

fn bind_request_planning_chain<S, O>(
    step_plan: StatelessChipStep<S, O>,
    step_govern: StatelessChipStep<S, O>,
) -> Result<pipeline_runtime::ontology::CompiledChain<(), S, O, 2>, pipeline_runtime::CompileError>
{
    use pipeline_runtime::ontology::{Chip, Effect, FixedChips};
    static SLOT: FixedChips<2> = FixedChips::new();
    SLOT.bind_chips(
        "v3.operation_runner.request.planning",
        REQUEST_INGRESS_OUTPUT_ARC,
        "governed-request",
        [
            Chip::new(
                "plan_execution",
                REQUEST_INGRESS_OUTPUT_ARC,
                "execution-planned-request",
                Effect::Write,
                step_plan,
            ),
            Chip::new(
                "govern_chat_request",
                "execution-planned-request",
                "governed-request",
                Effect::Pure,
                step_govern,
            ),
        ],
    )
}

pub(super) fn run_precompiled_request_planning<P, T, E, FPlan, FGov, FMapErr>(
    input: Value,
    plan: FPlan,
    govern: FGov,
    runner_error: FMapErr,
) -> Result<(Value, T), E>
where
    FPlan: FnOnce(Value) -> Result<(Value, P), E>,
    FGov: FnOnce(Value, P) -> Result<(Value, T), E>,
    FMapErr: Fn(String) -> E + Copy,
{
    let chain = bind_request_planning_chain(
        chip_request_planning_plan::<P, T, E, FPlan, FGov, FMapErr>,
        chip_request_planning_govern::<P, T, E, FPlan, FGov, FMapErr>,
    )
    .map_err(|err| runner_error(err.to_string()))?;
    let initial = RequestPlanningChipState::Start {
        input,
        plan,
        govern,
        runner_error,
    };
    chain.run(&(), initial).map_err(runner_error)?
}

struct RequestOutboundChipOutcome<T, E> {
    completed_trace: Vec<&'static str>,
    result: Result<(Value, T), E>,
}

#[allow(clippy::type_complexity)]
enum RequestOutboundChipState<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr> {
    Governed {
        body: Value,
        project: FProj,
        compat: FCompat,
        encode: FEnc,
        construct: FConst,
        runner_error: FMapErr,
        completed_trace: Vec<&'static str>,
    },
    Projected {
        body: Value,
        projected: P,
        compat: FCompat,
        encode: FEnc,
        construct: FConst,
        runner_error: FMapErr,
        completed_trace: Vec<&'static str>,
    },
    Compatible {
        body: Value,
        compatible: C,
        encode: FEnc,
        construct: FConst,
        runner_error: FMapErr,
        completed_trace: Vec<&'static str>,
    },
    Encoded {
        body: Value,
        wire: W,
        construct: FConst,
        runner_error: FMapErr,
        completed_trace: Vec<&'static str>,
        _marker: std::marker::PhantomData<(T, E)>,
    },
}

#[allow(clippy::type_complexity)]
type RequestOutboundStepResult<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr> = Result<
    std::ops::ControlFlow<
        RequestOutboundChipOutcome<T, E>,
        RequestOutboundChipState<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
    >,
    String,
>;

fn chip_outbound_project<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>(
    _: &(),
    state: RequestOutboundChipState<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
) -> RequestOutboundStepResult<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>
where
    FProj: FnOnce(Value) -> Result<(Value, P), E>,
    FMapErr: Fn(String) -> E,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RequestOutboundChipState::Governed {
        body,
        project,
        compat,
        encode,
        construct,
        runner_error,
        mut completed_trace,
    } = state
    else {
        return Err("REQUEST_OUTBOUND_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = validate_prepared_node_input(
        V3OperationGraph::Request,
        "project_standard_provider_request",
        &body,
    ) {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    let (body, projected) = match project(body) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok(Break(RequestOutboundChipOutcome {
                completed_trace,
                result: Err(err),
            }))
        }
    };
    if let Err(err) = validate_prepared_node_output(
        V3OperationGraph::Request,
        "project_standard_provider_request",
        &body,
    ) {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    completed_trace.push("project_standard_provider_request");
    Ok(Continue(RequestOutboundChipState::Projected {
        body,
        projected,
        compat,
        encode,
        construct,
        runner_error,
        completed_trace,
    }))
}

fn chip_outbound_compat<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>(
    _: &(),
    state: RequestOutboundChipState<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
) -> RequestOutboundStepResult<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>
where
    FCompat: FnOnce(Value, P) -> Result<(Value, C), E>,
    FMapErr: Fn(String) -> E,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RequestOutboundChipState::Projected {
        body,
        projected,
        compat,
        encode,
        construct,
        runner_error,
        mut completed_trace,
    } = state
    else {
        return Err("REQUEST_OUTBOUND_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = validate_prepared_node_input(
        V3OperationGraph::Request,
        "adjust_provider_private_request",
        &body,
    ) {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    let (body, compatible) = match compat(body, projected) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok(Break(RequestOutboundChipOutcome {
                completed_trace,
                result: Err(err),
            }))
        }
    };
    if let Err(err) = validate_prepared_node_output(
        V3OperationGraph::Request,
        "adjust_provider_private_request",
        &body,
    ) {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    completed_trace.push("adjust_provider_private_request");
    Ok(Continue(RequestOutboundChipState::Compatible {
        body,
        compatible,
        encode,
        construct,
        runner_error,
        completed_trace,
    }))
}

fn chip_outbound_encode<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>(
    _: &(),
    state: RequestOutboundChipState<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
) -> RequestOutboundStepResult<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>
where
    FEnc: FnOnce(Value, C) -> Result<(Value, W), E>,
    FMapErr: Fn(String) -> E,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RequestOutboundChipState::Compatible {
        body,
        compatible,
        encode,
        construct,
        runner_error,
        mut completed_trace,
    } = state
    else {
        return Err("REQUEST_OUTBOUND_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) =
        validate_prepared_node_input(V3OperationGraph::Request, "encode_provider_wire", &body)
    {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    let (body, wire) = match encode(body, compatible) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok(Break(RequestOutboundChipOutcome {
                completed_trace,
                result: Err(err),
            }))
        }
    };
    if let Err(err) =
        validate_prepared_node_output(V3OperationGraph::Request, "encode_provider_wire", &body)
    {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    completed_trace.push("encode_provider_wire");
    Ok(Continue(RequestOutboundChipState::Encoded {
        body,
        wire,
        construct,
        runner_error,
        completed_trace,
        _marker: std::marker::PhantomData,
    }))
}

fn chip_outbound_construct<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>(
    _: &(),
    state: RequestOutboundChipState<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
) -> RequestOutboundStepResult<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>
where
    FConst: FnOnce(Value, W) -> Result<(Value, T), E>,
    FMapErr: Fn(String) -> E,
{
    use std::ops::ControlFlow::Break;
    let RequestOutboundChipState::Encoded {
        body,
        wire,
        construct,
        runner_error,
        mut completed_trace,
        ..
    } = state
    else {
        return Err("REQUEST_OUTBOUND_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = validate_prepared_node_input(
        V3OperationGraph::Request,
        "construct_transport_request",
        &body,
    ) {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    let (body, transport) = match construct(body, wire) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok(Break(RequestOutboundChipOutcome {
                completed_trace,
                result: Err(err),
            }))
        }
    };
    if let Err(err) = validate_prepared_node_output(
        V3OperationGraph::Request,
        "construct_transport_request",
        &body,
    ) {
        return Ok(Break(RequestOutboundChipOutcome {
            completed_trace,
            result: Err(runner_error(err)),
        }));
    }
    completed_trace.push("construct_transport_request");
    completed_trace.push(REQUEST_OUTBOUND_GRAPH_ID);
    Ok(Break(RequestOutboundChipOutcome {
        completed_trace,
        result: Ok((body, transport)),
    }))
}

fn bind_request_outbound_chain<S, O>(
    step_project: StatelessChipStep<S, O>,
    step_compat: StatelessChipStep<S, O>,
    step_encode: StatelessChipStep<S, O>,
    step_construct: StatelessChipStep<S, O>,
) -> Result<pipeline_runtime::ontology::CompiledChain<(), S, O, 4>, pipeline_runtime::CompileError>
{
    use pipeline_runtime::ontology::{Chip, Effect, FixedChips};
    static SLOT: FixedChips<4> = FixedChips::new();
    SLOT.bind_chips(
        REQUEST_OUTBOUND_GRAPH_ID,
        "governed-request",
        REQUEST_GRAPH_OUTPUT_ARC,
        [
            Chip::new(
                "project_standard_provider_request",
                "governed-request",
                "standard-provider-request",
                Effect::Pure,
                step_project,
            ),
            Chip::new(
                "adjust_provider_private_request",
                "standard-provider-request",
                "provider-compatible-request",
                Effect::Write,
                step_compat,
            ),
            Chip::new(
                "encode_provider_wire",
                "provider-compatible-request",
                "provider-wire",
                Effect::Pure,
                step_encode,
            ),
            Chip::new(
                "construct_transport_request",
                "provider-wire",
                REQUEST_GRAPH_OUTPUT_ARC,
                Effect::Read,
                step_construct,
            ),
        ],
    )
}

pub(crate) fn run_precompiled_request_outbound<P, C, W, T, E>(
    input: Value,
    project: impl FnOnce(Value) -> Result<(Value, P), E>,
    compat: impl FnOnce(Value, P) -> Result<(Value, C), E>,
    encode: impl FnOnce(Value, C) -> Result<(Value, W), E>,
    construct: impl FnOnce(Value, W) -> Result<(Value, T), E>,
    runner_error: impl Fn(String) -> E + Copy,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<(Value, T), E> {
    fn invoke_outbound_with_types<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>(
        input: Value,
        project: FProj,
        compat: FCompat,
        encode: FEnc,
        construct: FConst,
        runner_error: FMapErr,
    ) -> Result<RequestOutboundChipOutcome<T, E>, E>
    where
        FProj: FnOnce(Value) -> Result<(Value, P), E>,
        FCompat: FnOnce(Value, P) -> Result<(Value, C), E>,
        FEnc: FnOnce(Value, C) -> Result<(Value, W), E>,
        FConst: FnOnce(Value, W) -> Result<(Value, T), E>,
        FMapErr: Fn(String) -> E + Copy,
    {
        let chain = bind_request_outbound_chain(
            chip_outbound_project::<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
            chip_outbound_compat::<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
            chip_outbound_encode::<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
            chip_outbound_construct::<P, C, W, T, E, FProj, FCompat, FEnc, FConst, FMapErr>,
        )
        .map_err(|err| runner_error(err.to_string()))?;
        let initial = RequestOutboundChipState::Governed {
            body: input,
            project,
            compat,
            encode,
            construct,
            runner_error,
            completed_trace: Vec::with_capacity(5),
        };
        chain.run(&(), initial).map_err(runner_error)
    }
    let outcome =
        invoke_outbound_with_types(input, project, compat, encode, construct, runner_error)?;

    if let Some(trace) = trace {
        trace.extend(outcome.completed_trace);
    }
    outcome.result
}

pub fn run_precompiled_response_graph(
    input: Value,
    operators: Vec<Box<dyn Operator>>,
) -> Result<Value, OperationRunnerError> {
    precompiled_runner()?.run_whole_graph(V3OperationGraph::Response, input, operators)
}

pub(crate) fn bind_relay_response_chain<S, O>(
    step_compat: StatelessChipStep<S, O>,
    step_normalize: StatelessChipStep<S, O>,
    step_govern: StatelessChipStep<S, O>,
    step_project: StatelessChipStep<S, O>,
    step_frame: StatelessChipStep<S, O>,
) -> Result<pipeline_runtime::ontology::CompiledChain<(), S, O, 5>, pipeline_runtime::CompileError>
{
    use pipeline_runtime::ontology::{Chip, Effect, FixedChips};
    static SLOT: FixedChips<5> = FixedChips::new();
    SLOT.bind_chips(
        "v3.operation_runner.response.relay",
        RESPONSE_GRAPH_INPUT_ARC,
        RESPONSE_GRAPH_OUTPUT_ARC,
        [
            Chip::new(
                "adjust_provider_private_response",
                RESPONSE_GRAPH_INPUT_ARC,
                "provider-compatible-response",
                Effect::Pure,
                step_compat,
            ),
            Chip::new(
                "normalize_provider_response",
                "provider-compatible-response",
                "canonical-response",
                Effect::Pure,
                step_normalize,
            ),
            Chip::new(
                "govern_chat_response",
                "canonical-response",
                "governed-response",
                Effect::Pure,
                step_govern,
            ),
            Chip::new(
                "inverse_project_client_response",
                "governed-response",
                "client-semantic-response",
                Effect::Pure,
                step_project,
            ),
            Chip::new(
                "frame_committed_client_response",
                "client-semantic-response",
                RESPONSE_GRAPH_OUTPUT_ARC,
                Effect::Pure,
                step_frame,
            ),
        ],
    )
}

fn fixed_layout_probe_continue(_: &(), _: ()) -> Result<std::ops::ControlFlow<(), ()>, String> {
    Ok(std::ops::ControlFlow::Continue(()))
}

fn fixed_layout_probe_break(_: &(), _: ()) -> Result<std::ops::ControlFlow<(), ()>, String> {
    Ok(std::ops::ControlFlow::Break(()))
}

pub(super) fn native_request_response_chain_descriptors(
) -> Result<Vec<serde_json::Value>, OperationRunnerError> {
    use routecodex_v3_config::ontology::describe_chip_inspection;
    let ingress = bind_request_ingress_chain(fixed_layout_probe_continue, fixed_layout_probe_break)
        .map_err(OperationRunnerError::from)?;
    let planning =
        bind_request_planning_chain(fixed_layout_probe_continue, fixed_layout_probe_break)
            .map_err(OperationRunnerError::from)?;
    let outbound = bind_request_outbound_chain(
        fixed_layout_probe_continue,
        fixed_layout_probe_continue,
        fixed_layout_probe_continue,
        fixed_layout_probe_break,
    )
    .map_err(OperationRunnerError::from)?;
    let response_relay = bind_relay_response_chain(
        fixed_layout_probe_continue,
        fixed_layout_probe_continue,
        fixed_layout_probe_continue,
        fixed_layout_probe_continue,
        fixed_layout_probe_break,
    )
    .map_err(OperationRunnerError::from)?;
    Ok(vec![
        describe_chip_inspection(&ingress.inspect()),
        describe_chip_inspection(&planning.inspect()),
        describe_chip_inspection(&outbound.inspect()),
        describe_chip_inspection(&response_relay.inspect()),
    ])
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

    #[test]
    fn fixed_chip_slots_share_compiled_topology_across_invocations() {
        let ing1 =
            bind_request_ingress_chain(fixed_layout_probe_continue, fixed_layout_probe_break)
                .unwrap();
        let ing2 =
            bind_request_ingress_chain(fixed_layout_probe_continue, fixed_layout_probe_break)
                .unwrap();
        assert!(std::ptr::eq(ing1.graph(), ing2.graph()));

        let plan1 =
            bind_request_planning_chain(fixed_layout_probe_continue, fixed_layout_probe_break)
                .unwrap();
        let plan2 =
            bind_request_planning_chain(fixed_layout_probe_continue, fixed_layout_probe_break)
                .unwrap();
        assert!(std::ptr::eq(plan1.graph(), plan2.graph()));

        let out1 = bind_request_outbound_chain(
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_break,
        )
        .unwrap();
        let out2 = bind_request_outbound_chain(
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_break,
        )
        .unwrap();
        assert!(std::ptr::eq(out1.graph(), out2.graph()));

        let resp1 = bind_relay_response_chain(
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_break,
        )
        .unwrap();
        let resp2 = bind_relay_response_chain(
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_continue,
            fixed_layout_probe_break,
        )
        .unwrap();
        assert!(std::ptr::eq(resp1.graph(), resp2.graph()));
    }
}
