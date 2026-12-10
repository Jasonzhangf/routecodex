use pipeline_runtime::{
    ArcId, Cancellation, CompiledGraph, Graph, Identity, Registry, Runtime, ValueType,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

mod error_decision;
pub use routecodex_v3_config::table_fsm;
pub use table_fsm::{TableFsmDriver, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
mod error_pipeline_fsm;
pub use error_pipeline_fsm::{
    apply_error_pipeline_transition, enabled_error_pipeline_operations,
    evaluate_error_pipeline_transition, V3ErrorPipelineDriver, V3ErrorPipelineEnabledOp,
    V3ErrorPipelineOp, V3ErrorPipelineOpContext, V3ErrorPipelineSlice, V3ErrorPipelineState,
    V3ErrorPipelineTransitionPlan,
};
pub(crate) mod field_walker;
mod lifecycle;
pub use lifecycle::{
    V3AttemptCleanupReason, V3AttemptCleanupReceipt, V3AttemptScopedResource,
    V3MetadataCenterControl, V3RequestFinalizeReason, V3RequestFinalizeReceipt, V3RequestOrigin,
    V3RequestOriginKind, V3RequestScopedResource,
};
mod operators;
pub(crate) mod provider_request;
#[cfg(test)]
pub(crate) use operators::err01_execution_count_for_test;
pub(crate) mod plan_execution;
mod plan_mode_fsm;
pub use plan_mode_fsm::{
    apply_execution_mode_transition, enabled_execution_mode_operations,
    evaluate_execution_mode_transition, resolve_execution_mode_plan, V3ExecutionModeEnabledOp,
    V3ExecutionModePlanContext, V3ExecutionModePlanOp, V3ExecutionModePlanState,
    V3ExecutionModeRejection, V3ExecutionModeTransitionPlan,
};
mod precompiled;
mod refill_fsm;
pub use refill_fsm::{
    apply_refill_transition, enabled_refill_operations, evaluate_refill_round,
    evaluate_refill_transition, V3RefillChainState, V3RefillEnabledOp, V3RefillOp,
    V3RefillOpContext, V3RefillTransitionPlan,
};
mod request_fsm;
pub use request_fsm::{
    apply_request_execution_transition, attempt_cleanup_reason_for_finalize,
    derive_request_finalize_reason, enabled_request_execution_operations,
    evaluate_request_error_step, evaluate_request_execution_transition,
    resolve_request_error_step, V3RequestErrorStepDirective, V3RequestExecutionDriver,
    V3RequestExecutionEnabledOp, V3RequestExecutionOp, V3RequestExecutionOpContext,
    V3RequestExecutionState, V3RequestExecutionTransitionPlan,
};
mod request_ingress;
pub(crate) use request_ingress::{run_v3_relay_request_ingress, V3RelayRequestIngressError};
mod request_pipeline_fsm;
pub use request_pipeline_fsm::{
    apply_request_pipeline_transition, enabled_request_pipeline_operations,
    evaluate_request_pipeline_transition, V3RequestPipelineDriver, V3RequestPipelineEnabledOp,
    V3RequestPipelineOp, V3RequestPipelineOpContext, V3RequestPipelineSlice,
    V3RequestPipelineState, V3RequestPipelineTransitionPlan,
};
mod resolve_target;
pub(crate) mod response;
mod response_pipeline_fsm;
pub use response_pipeline_fsm::{
    apply_response_pipeline_transition, enabled_response_pipeline_operations,
    evaluate_response_pipeline_transition, V3ResponsePipelineDriver, V3ResponsePipelineEnabledOp,
    V3ResponsePipelineOp, V3ResponsePipelineOpContext, V3ResponsePipelineRoute,
    V3ResponsePipelineState, V3ResponsePipelineTransitionPlan,
};
pub(crate) use error_decision::{
    run_v3_error_02_to_05_decision_operators,
    run_v3_error_02_to_05_decision_operators_with_target_recovery,
    run_v3_error_06_terminal_projection_operator,
};
use operators::CaptureClientJsonOperator;
pub(crate) use operators::{
    execute_v3_operation_runner_error_err05_execution_decision,
    run_v3_err01_source_raised_operator, run_v3_err02_classified_operator,
    run_v3_error_04_target_exhaustion_operator, V3Err01SourceInput,
};
macro_rules! define_graph_callback_operator {
    ($name:ident, $operator_name:expr) => {
        $crate::operation_runner::define_graph_callback_operator!($name, $operator_name, Object);
    };
    ($name:ident, $operator_name:expr, $input:ident) => {
        pub(crate) struct $name<F> {
            callback: std::sync::Mutex<Option<F>>,
        }

        impl<F> $name<F> {
            pub(crate) fn new(callback: F) -> Self {
                Self {
                    callback: std::sync::Mutex::new(Some(callback)),
                }
            }
        }

        impl<F> pipeline_runtime::Operator for $name<F>
        where
            F: FnOnce(serde_json::Value) -> Result<serde_json::Value, String> + Send,
        {
            fn name(&self) -> &'static str {
                $operator_name
            }

            fn version(&self) -> &'static str {
                "1"
            }

            fn input_type(&self) -> pipeline_runtime::ValueType {
                pipeline_runtime::ValueType::$input
            }

            fn output_type(&self) -> pipeline_runtime::ValueType {
                pipeline_runtime::ValueType::Object
            }

            fn execute(
                &self,
                payload: serde_json::Value,
                _: &pipeline_runtime::OperatorContext,
            ) -> Result<serde_json::Value, String> {
                let callback = self
                    .callback
                    .lock()
                    .map_err(|_| format!("{} operator lock poisoned", $operator_name))?
                    .take()
                    .ok_or_else(|| format!("{} operator already consumed", $operator_name))?;
                callback(payload)
            }
        }
    };
}
pub(crate) use define_graph_callback_operator;
#[cfg(feature = "test-hooks")]
pub use precompiled::v3_test_error_operator_executions;
pub use precompiled::{
    compiled_graph_node_ids, initialize as initialize_v3_operation_runner_graphs,
    precompiled_node_ids, run_precompiled_request_graph, run_precompiled_response_graph,
    V3OperationGraph,
};
pub(crate) use precompiled::{
    run_precompiled_normalized_response_graph, run_precompiled_response_projection_graph,
};
pub(crate) use request_ingress::{
    normalize_v3_direct_request, run_v3_direct_request_ingress, V3DirectRequestIngressError,
};
pub(crate) use resolve_target::{
    V3ResolveTargetExecutionMode, V3ResolveTargetOperatorError, V3ResolveTargetSideOutput,
};
#[cfg(feature = "test-hooks")]
pub use response::v3_test_set_response_frame_fault;

const REQUEST_GRAPH_JSON: &str =
    include_str!("../../../../../docs/architecture/dagpipe/v3.operation_runner.request.graph.json");
const FIELD_PROFILES_YAML: &str = include_str!(
    "../../../../../docs/architecture/manifests/v3.operation_runner.field_profiles.v1.yml"
);
const CANONICAL_REQUEST_GRAPH_ID: &str = "v3.operation_runner.request";
const CANONICAL_REQUEST_GRAPH_VERSION: &str = "1";
const CAPTURE_NODE_ID: &str = "capture_client_json";
const SOURCE_REQUEST_ARC: &str = "source-request";
const CLIENT_JSON_ARC: &str = "client-json";
#[cfg(test)]
const GOVERNED_REQUEST_ARC: &str = "governed-request";
#[cfg(test)]
const STANDARD_PROVIDER_REQUEST_ARC: &str = "standard-provider-request";
#[cfg(test)]
const PROJECT_STANDARD_NODE_ID: &str = "project_standard_provider_request";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationRunnerError {
    pub message: String,
}

impl OperationRunnerError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for OperationRunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OperationRunnerError {}

impl From<pipeline_runtime::CompileError> for OperationRunnerError {
    fn from(error: pipeline_runtime::CompileError) -> Self {
        Self::new(error.message)
    }
}

impl From<pipeline_runtime::ExecutionFailure> for OperationRunnerError {
    fn from(error: pipeline_runtime::ExecutionFailure) -> Self {
        Self::new(error.to_string())
    }
}

/// The only request-graph entry. It compiles the canonical capture slice and
/// executes it through the shared DAGpipe Runtime.
pub struct RuntimeRequestGraphEntry {
    graph: CompiledGraph,
}

impl RuntimeRequestGraphEntry {
    pub fn compile() -> Result<Self, OperationRunnerError> {
        let mut registry = Registry::default();
        registry.register(CaptureClientJsonOperator)?;
        let graph = compile_v3_operation_runner_request_capture_client_json(&registry)?;
        Ok(Self { graph })
    }
}

#[cfg(test)]
fn derived_capture_slice_graph_id(canonical_graph_id: &str, selected_node_id: &str) -> String {
    format!("{canonical_graph_id}.{selected_node_id}")
}

impl RuntimeRequestGraphEntry {
    pub fn capture_client_json(&self, payload: Value) -> Result<Value, OperationRunnerError> {
        let origin = V3RequestOrigin::new(
            "client-request",
            "client-entry",
            V3RequestOriginKind::ClientEntry,
        )?;
        self.capture_client_json_with_origin(payload, &origin)
    }

    pub fn capture_client_json_with_origin(
        &self,
        payload: Value,
        origin: &V3RequestOrigin,
    ) -> Result<Value, OperationRunnerError> {
        static EXECUTION_SEQUENCE: AtomicU64 = AtomicU64::new(1);
        let execution_id = EXECUTION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let identity = request_graph_identity_with_origin(
            &self.graph,
            format!("{}-{execution_id}", origin.invocation_id),
            origin.origin_kind,
        );
        let mut inputs = HashMap::<ArcId, Value>::new();
        inputs.insert(SOURCE_REQUEST_ARC.to_string(), payload);
        let result = Runtime::new(BTreeSet::new()).run(
            &self.graph,
            identity,
            inputs,
            &Cancellation::default(),
        )?;
        result
            .outputs
            .get(CLIENT_JSON_ARC)
            .map(|output| output.payload.clone())
            .ok_or_else(|| OperationRunnerError::new("capture graph omitted `client-json` output"))
    }
}

#[cfg(test)]
fn request_graph_identity(graph: &CompiledGraph, execution_id: String) -> Identity {
    request_graph_identity_with_origin(graph, execution_id, V3RequestOriginKind::ClientEntry)
}

fn request_graph_identity_with_origin(
    graph: &CompiledGraph,
    execution_id: String,
    origin_kind: V3RequestOriginKind,
) -> Identity {
    Identity {
        project_id: "routecodex-v3".to_string(),
        graph_id: graph.id().to_string(),
        graph_version: graph.version().to_string(),
        execution_id,
        attempt_id: origin_kind.as_str().to_string(),
    }
}

#[cfg(test)]
fn request_capture_identity(graph: &CompiledGraph, execution_id: String) -> Identity {
    request_graph_identity(graph, execution_id)
}

#[derive(Deserialize)]
struct FieldProfileManifest {
    arc_schema_registry: ArcSchemaRegistry,
}

#[derive(Deserialize)]
struct ArcSchemaRegistry {
    schemas: Vec<ArcSchemaEntry>,
}

#[derive(Deserialize)]
struct ArcSchemaEntry {
    id: String,
    schema: String,
}

fn project_arc_schema_registry(
    source: &str,
) -> Result<HashMap<String, String>, OperationRunnerError> {
    let manifest: FieldProfileManifest = serde_yaml::from_str(source).map_err(|error| {
        OperationRunnerError::new(format!(
            "invalid field-profile ARC schema registry: {error}"
        ))
    })?;
    if manifest.arc_schema_registry.schemas.is_empty() {
        return Err(OperationRunnerError::new(
            "field-profile ARC schema registry is empty",
        ));
    }

    let mut schemas = HashMap::new();
    for entry in manifest.arc_schema_registry.schemas {
        let id = entry.id;
        if schemas.insert(id.clone(), entry.schema).is_some() {
            return Err(OperationRunnerError::new(format!(
                "field-profile ARC schema registry contains duplicate `{id}`"
            )));
        }
    }
    Ok(schemas)
}

fn project_value_type(name: &str) -> Result<ValueType, OperationRunnerError> {
    match name {
        "Any" => Ok(ValueType::Any),
        "null" | "Null" => Ok(ValueType::Null),
        "Boolean" => Ok(ValueType::Boolean),
        "Number" => Ok(ValueType::Number),
        "String" => Ok(ValueType::String),
        "Array" => Ok(ValueType::Array),
        "Object" => Ok(ValueType::Object),
        other => Err(OperationRunnerError::new(format!(
            "unsupported DAGpipe ARC ValueType `{other}` in project schema registry"
        ))),
    }
}

fn required_string<'a>(
    value: &'a Value,
    key: &str,
    context: &str,
) -> Result<&'a str, OperationRunnerError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OperationRunnerError::new(format!("{context} omitted string `{key}`")))
}

fn validate_arc_schema(
    arc: &Value,
    expected_arc_id: &str,
    registry: &HashMap<String, String>,
) -> Result<ValueType, OperationRunnerError> {
    let context = format!("ARC `{expected_arc_id}`");
    let arc_id = required_string(arc, "id", &context)?;
    if arc_id != expected_arc_id {
        return Err(OperationRunnerError::new(format!(
            "{context} resolved to unexpected ARC id `{arc_id}`"
        )));
    }
    let schema_ref = required_string(arc, "schema_ref", &context)?;
    let registered_schema = registry.get(schema_ref).ok_or_else(|| {
        OperationRunnerError::new(format!(
            "{context} references unknown project schema `{schema_ref}`"
        ))
    })?;
    let inline_schema = required_string(arc, "schema", &context)?;
    let registered_type = project_value_type(registered_schema)?;
    let inline_type = project_value_type(inline_schema)?;
    if inline_type != registered_type {
        return Err(OperationRunnerError::new(format!(
            "{context} inline schema `{inline_schema}` does not match `{schema_ref}` schema `{registered_schema}`"
        )));
    }
    Ok(registered_type)
}

fn parse_canonical_request_graph(
    graph_source: &str,
    field_profiles_source: &str,
) -> Result<(Value, HashMap<String, String>), OperationRunnerError> {
    let graph: Value = serde_json::from_str(graph_source).map_err(|error| {
        OperationRunnerError::new(format!("invalid request graph JSON: {error}"))
    })?;
    let registry = project_arc_schema_registry(field_profiles_source)?;
    let canonical_graph_id = required_string(&graph, "id", "request graph")?;
    if canonical_graph_id != CANONICAL_REQUEST_GRAPH_ID {
        return Err(OperationRunnerError::new(format!(
            "request graph ID must be `{CANONICAL_REQUEST_GRAPH_ID}`, got `{canonical_graph_id}`"
        )));
    }
    let graph_version = required_string(&graph, "version", "request graph")?;
    if graph_version != CANONICAL_REQUEST_GRAPH_VERSION {
        return Err(OperationRunnerError::new(format!(
            "request graph version must be `{CANONICAL_REQUEST_GRAPH_VERSION}`, got `{graph_version}`"
        )));
    }
    Ok((graph, registry))
}

fn validate_single_node_arc_schemas(
    graph: &Value,
    node_id: &str,
    expected_input_arc: &str,
    expected_output_arc: &str,
    expected_type: ValueType,
    registry: &HashMap<String, String>,
) -> Result<Value, OperationRunnerError> {
    let nodes = graph
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| OperationRunnerError::new("request graph omitted node array"))?;
    let node = nodes
        .iter()
        .find(|node| node.get("id").and_then(Value::as_str) == Some(node_id))
        .ok_or_else(|| OperationRunnerError::new(format!("request graph omitted `{node_id}`")))?;
    let output = node
        .get("output")
        .ok_or_else(|| OperationRunnerError::new(format!("`{node_id}` omitted output ARC")))?;
    if required_string(output, "id", &format!("`{node_id}` output ARC"))? != expected_output_arc {
        return Err(OperationRunnerError::new(format!(
            "`{node_id}` output ARC must be `{expected_output_arc}`"
        )));
    }
    let input_arc = graph
        .get("inputs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .chain(nodes.iter().filter_map(|node| node.get("output")))
        .find(|arc| arc.get("id").and_then(Value::as_str) == Some(expected_input_arc))
        .ok_or_else(|| {
            OperationRunnerError::new(format!(
                "request graph omitted `{expected_input_arc}` ARC definition"
            ))
        })?;
    let input_schema = validate_arc_schema(input_arc, expected_input_arc, registry)?;
    let output_schema = validate_arc_schema(output, expected_output_arc, registry)?;
    if input_schema != expected_type || output_schema != expected_type {
        return Err(OperationRunnerError::new(format!(
            "`{node_id}` input and output ARCs must use {expected_type:?} schemas"
        )));
    }
    Ok(node.clone())
}

struct SingleNodeSlice {
    graph: Graph,
    input_id: String,
    output_id: String,
}

fn extract_single_node_slice(
    source: &Value,
    node_id: &str,
) -> Result<SingleNodeSlice, OperationRunnerError> {
    let nodes = source["nodes"]
        .as_array()
        .ok_or_else(|| OperationRunnerError::new("canonical graph has no nodes"))?;
    let node = nodes
        .iter()
        .find(|node| node["id"].as_str() == Some(node_id))
        .ok_or_else(|| OperationRunnerError::new(format!("unknown canonical node {node_id}")))?;
    let input_id = node["inputs"]
        .as_array()
        .filter(|inputs| inputs.len() == 1)
        .and_then(|inputs| inputs[0].as_str())
        .ok_or_else(|| OperationRunnerError::new("single-node entry requires one data input"))?;
    let input_contract = source["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(nodes.iter().map(|node| &node["output"]))
        .find(|arc| arc["id"].as_str() == Some(input_id))
        .ok_or_else(|| OperationRunnerError::new("canonical input ARC has no producer"))?;
    let output_id = node["output"]["id"]
        .as_str()
        .ok_or_else(|| OperationRunnerError::new("canonical node has no output ARC"))?;
    let graph_id = source["id"]
        .as_str()
        .ok_or_else(|| OperationRunnerError::new("canonical graph has no id"))?;
    let slice = serde_json::json!({
        "id": format!("{graph_id}.{node_id}"),
        "version": source["version"],
        "inputs": [input_contract],
        "nodes": [node],
        "edges": [],
        "outputs": [output_id],
    });
    let graph = pipeline_runtime::parse_graph_json(&slice.to_string())?;
    Ok(SingleNodeSlice {
        graph,
        input_id: input_id.to_string(),
        output_id: output_id.to_string(),
    })
}

fn request_capture_graph_slice_from_sources(
    graph_source: &str,
    field_profiles_source: &str,
) -> Result<Graph, OperationRunnerError> {
    let (graph, registry) = parse_canonical_request_graph(graph_source, field_profiles_source)?;
    let capture_node = validate_single_node_arc_schemas(
        &graph,
        CAPTURE_NODE_ID,
        SOURCE_REQUEST_ARC,
        CLIENT_JSON_ARC,
        ValueType::Any,
        &registry,
    )?;
    let capture_resources = capture_node
        .get("resources")
        .and_then(Value::as_object)
        .ok_or_else(|| OperationRunnerError::new("capture node omitted resource effects"))?;
    for effect in ["reads", "writes"] {
        let resources = capture_resources
            .get(effect)
            .and_then(Value::as_array)
            .ok_or_else(|| {
                OperationRunnerError::new(format!("capture node omitted resource `{effect}` array"))
            })?;
        if !resources.is_empty() {
            return Err(OperationRunnerError::new(format!(
                "pure capture node must declare no resource {effect}"
            )));
        }
    }
    let slice = extract_single_node_slice(&graph, CAPTURE_NODE_ID)?;
    if slice.input_id != SOURCE_REQUEST_ARC || slice.output_id != CLIENT_JSON_ARC {
        return Err(OperationRunnerError::new(
            "capture delivery slice must map `source-request` -> `client-json`",
        ));
    }
    Ok(slice.graph)
}

#[cfg(test)]
fn request_project_standard_graph_slice_from_sources(
    graph_source: &str,
    field_profiles_source: &str,
) -> Result<Graph, OperationRunnerError> {
    let (graph, registry) = parse_canonical_request_graph(graph_source, field_profiles_source)?;
    validate_single_node_arc_schemas(
        &graph,
        PROJECT_STANDARD_NODE_ID,
        GOVERNED_REQUEST_ARC,
        STANDARD_PROVIDER_REQUEST_ARC,
        ValueType::Object,
        &registry,
    )?;
    let slice = extract_single_node_slice(&graph, PROJECT_STANDARD_NODE_ID)?;
    if slice.input_id != GOVERNED_REQUEST_ARC || slice.output_id != STANDARD_PROVIDER_REQUEST_ARC {
        return Err(OperationRunnerError::new(
            "standard projection slice must map `governed-request` -> `standard-provider-request`",
        ));
    }
    Ok(slice.graph)
}

#[cfg(test)]
fn request_project_standard_graph_slice() -> Result<Graph, OperationRunnerError> {
    request_project_standard_graph_slice_from_sources(REQUEST_GRAPH_JSON, FIELD_PROFILES_YAML)
}

#[cfg(test)]
pub(crate) fn compile_v3_operation_runner_request_project_standard_provider_request(
    registry: &Registry,
) -> Result<CompiledGraph, OperationRunnerError> {
    let graph = request_project_standard_graph_slice()?;
    Ok(pipeline_runtime::compile(
        graph,
        registry,
        &BTreeSet::new(),
    )?)
}

fn request_capture_graph_slice() -> Result<Graph, OperationRunnerError> {
    request_capture_graph_slice_from_sources(REQUEST_GRAPH_JSON, FIELD_PROFILES_YAML)
}

pub fn compile_v3_operation_runner_request_capture_client_json(
    registry: &Registry,
) -> Result<CompiledGraph, OperationRunnerError> {
    let graph = request_capture_graph_slice()?;
    Ok(pipeline_runtime::compile(
        graph,
        registry,
        &BTreeSet::new(),
    )?)
}

fn request_graph_entry() -> Result<&'static RuntimeRequestGraphEntry, OperationRunnerError> {
    precompiled::initialize()?;
    static ENTRY: OnceLock<Result<RuntimeRequestGraphEntry, OperationRunnerError>> =
        OnceLock::new();
    match ENTRY.get_or_init(RuntimeRequestGraphEntry::compile) {
        Ok(entry) => Ok(entry),
        Err(error) => Err(error.clone()),
    }
}

pub fn execute_v3_operation_runner_request_capture_client_json(
    payload: Value,
) -> Result<Value, OperationRunnerError> {
    request_graph_entry()?.capture_client_json(payload)
}

pub fn execute_v3_operation_runner_request_capture_client_json_with_origin(
    payload: Value,
    origin: &V3RequestOrigin,
) -> Result<Value, OperationRunnerError> {
    request_graph_entry()?.capture_client_json_with_origin(payload, origin)
}

pub(crate) fn capture_refill_client_json(
    payload: Value,
    request_id: &str,
    round: u32,
) -> Result<(Value, V3RequestOriginKind), OperationRunnerError> {
    let origin = V3RequestOrigin::new(
        request_id,
        format!("{request_id}-refill-{round}"),
        V3RequestOriginKind::InternalFollowup,
    )?;
    let captured =
        execute_v3_operation_runner_request_capture_client_json_with_origin(payload, &origin)?;
    Ok((captured, origin.origin_kind))
}

#[cfg(test)]
mod tests;
