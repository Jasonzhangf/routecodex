use serde_json::json;
use std::collections::HashMap;

#[test]
fn canonical_operation_graphs_precompile_all_declared_nodes_once() {
    let request = crate::operation_runner::compiled_graph_node_ids(
        crate::operation_runner::V3OperationGraph::Request,
    )
    .expect("request graph precompiles");
    let response = crate::operation_runner::compiled_graph_node_ids(
        crate::operation_runner::V3OperationGraph::Response,
    )
    .expect("response graph precompiles");
    let error = crate::operation_runner::compiled_graph_node_ids(
        crate::operation_runner::V3OperationGraph::Error,
    )
    .expect("error graph precompiles");

    assert_eq!(request.len(), 9, "{request:?}");
    assert_eq!(response.len(), 5, "{response:?}");
    assert_eq!(error.len(), 6, "{error:?}");
    assert_eq!(
        crate::operation_runner::precompiled_node_ids(
            crate::operation_runner::V3OperationGraph::Request
        )
        .unwrap()
        .len(),
        request.len()
    );
    assert_eq!(
        crate::operation_runner::precompiled_node_ids(
            crate::operation_runner::V3OperationGraph::Response
        )
        .unwrap()
        .len(),
        response.len()
    );
    assert_eq!(
        crate::operation_runner::precompiled_node_ids(
            crate::operation_runner::V3OperationGraph::Error
        )
        .unwrap()
        .len(),
        error.len()
    );
}

#[test]
fn capture_client_json_entry_preserves_exact_json_value() {
    let command = format!(
        "printf '%s' '{}{}'",
        "x".repeat(65_536),
        "NODE01_EXEC_COMMAND_FINAL_SENTINEL"
    );
    let command_arguments = json!({
        "cmd": command,
        "workdir": "/workspace/routecodex",
        "yield_time_ms": 1000
    })
    .to_string();
    let payload = json!({
        "model": "client-model",
        "input": {
            "role": "user",
            "content": "hello",
            "tool_call": {
                "call_id": "call_original",
                "name": "functions.exec",
                "arguments": {"opaque": [1, null, {"keep": true}]}
            }
        },
        "tool_calls": [
            {
                "namespace": "mcp__mcpx.workspace",
                "name": "read",
                "call_id": "call_mcp_read",
                "arguments": "{\"path\":\"docs/architecture/v3-function-map.yml\"}"
            },
            {
                "name": "exec_command",
                "call_id": "call_exec_command",
                "arguments": command_arguments
            }
        ],
        "tool_results": [
            {
                "namespace": "mcp__mcpx.workspace",
                "name": "read",
                "call_id": "call_mcp_read",
                "output": "function-map contents"
            },
            {
                "name": "exec_command",
                "call_id": "call_exec_command",
                "output": "command completed"
            }
        ],
        "stream": true,
        "tools": [
            {
                "type": "namespace",
                "name": "functions",
                "tools": [{
                    "type": "function",
                    "name": "functions.exec",
                    "parameters": {
                        "type": "object",
                        "properties": {"command": {"type": "string"}}
                    }
                }]
            },
            {
                "type": "namespace",
                "name": "mcp__mcpx.workspace",
                "tools": [{
                    "type": "function",
                    "name": "read",
                    "parameters": {
                        "type": "object",
                        "properties": {"path": {"type": "string"}}
                    }
                }]
            },
            {
                "type": "function",
                "name": "exec_command",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "cmd": {"type": "string"},
                        "workdir": {"type": "string"},
                        "yield_time_ms": {"type": "integer"}
                    }
                }
            }
        ],
        "extension": {"opaque_key": "preserve exactly"}
    });

    let output = crate::operation_runner::execute_v3_operation_runner_request_capture_client_json(
        payload.clone(),
    )
    .expect("capture client json RuntimeRequestGraphEntry must succeed");

    assert_eq!(output, payload);
    let captured_arguments = output["tool_calls"][1]["arguments"]
        .as_str()
        .expect("exec_command arguments remain the original JSON string");
    assert!(captured_arguments.len() > 65_536);
    assert!(captured_arguments.contains("NODE01_EXEC_COMMAND_FINAL_SENTINEL"));
}

#[test]
fn capture_client_json_passes_all_raw_json_shapes_to_the_protocol_owner() {
    for payload in [
        json!([]),
        json!([1, {"tool": "functions.exec"}]),
        json!(null),
        json!(false),
        json!("text"),
        json!(42),
    ] {
        let captured =
            crate::operation_runner::execute_v3_operation_runner_request_capture_client_json(
                payload.clone(),
            )
            .expect("capture accepts every valid JSON value");
        assert_eq!(captured, payload);
    }
}

#[test]
fn capture_client_json_entry_compile_fails_when_operator_not_registered() {
    let error = crate::operation_runner::compile_v3_operation_runner_request_capture_client_json(
        &pipeline_runtime::Registry::default(),
    )
    .expect_err("capture client json compile must fail when operator is absent");

    assert!(
        error
            .message
            .contains("missing operator `routecodex.v3.operation.capture_client_json@1`"),
        "unexpected compile error: {}",
        error.message
    );
}

#[test]
fn request_capture_graph_slice_preserves_the_canonical_node_contract() {
    let graph = super::request_capture_graph_slice().expect("canonical capture slice");

    assert_eq!(graph.id, "v3.operation_runner.request.capture_client_json");
    assert_eq!(graph.version, "1");
    assert_eq!(
        format!("{}@{}", graph.id, graph.version),
        "v3.operation_runner.request.capture_client_json@1"
    );
    assert_eq!(graph.inputs.len(), 1);
    assert_eq!(graph.inputs[0].id, "source-request");
    assert_eq!(graph.inputs[0].schema, pipeline_runtime::ValueType::Any);
    assert_eq!(graph.outputs, ["client-json"]);
    assert_eq!(graph.nodes.len(), 1);
    let node = &graph.nodes[0];
    assert_eq!(node.id, "capture_client_json");
    assert_eq!(node.operator, "routecodex.v3.operation.capture_client_json");
    assert_eq!(node.operator_version, "1");
    assert_eq!(node.inputs, ["source-request"]);
    assert_eq!(node.output.id, "client-json");
    assert_eq!(node.output.schema, pipeline_runtime::ValueType::Any);
    assert_eq!(node.input_selector.include.len(), 0);
    assert_eq!(node.input_selector.exclude.len(), 0);
    assert!(node.input_selector.predicate.is_none());
    assert_eq!(node.output_selector.include.len(), 0);
    assert_eq!(node.output_selector.exclude.len(), 0);
    assert!(node.output_selector.predicate.is_none());
    assert_eq!(node.iterator, pipeline_runtime::IteratorKind::Whole);
}

#[test]
fn standard_projection_compile_requires_its_registered_operator() {
    let error = super::compile_v3_operation_runner_request_project_standard_provider_request(
        &pipeline_runtime::Registry::default(),
    )
    .expect_err("standard projection must execute a registered operator");
    assert!(
        error.message.contains(
            "missing operator `routecodex.v3.operation.project_standard_provider_request@1`"
        ),
        "unexpected compile error: {}",
        error.message
    );
}

#[test]
fn runtime_identity_matches_the_derived_compiled_capture_slice() {
    let entry = super::RuntimeRequestGraphEntry::compile().expect("capture entry compiles");
    let identity = super::request_capture_identity(&entry.graph, "identity-test".to_string());
    let mut inputs = HashMap::new();
    inputs.insert(
        super::SOURCE_REQUEST_ARC.to_string(),
        json!({"opaque": ["client", 1, null]}),
    );

    let result = pipeline_runtime::Runtime::new(std::collections::BTreeSet::new())
        .run(
            &entry.graph,
            identity,
            inputs,
            &pipeline_runtime::Cancellation::default(),
        )
        .expect("capture slice Runtime::run succeeds");

    assert_eq!(
        result.identity.graph_id,
        "v3.operation_runner.request.capture_client_json"
    );
    assert_eq!(result.identity.graph_version, "1");
    assert_eq!(
        format!(
            "{}@{}",
            result.identity.graph_id, result.identity.graph_version
        ),
        "v3.operation_runner.request.capture_client_json@1"
    );
    assert_eq!(
        result.identity.graph_id,
        entry.graph.id(),
        "runtime identity graph_id must match the compiled capture-slice graph id"
    );
    assert_eq!(
        result.identity.graph_version,
        entry.graph.version(),
        "runtime identity graph_version must match the compiled capture-slice graph version"
    );
}

#[test]
fn runtime_identity_uses_deterministic_derived_slice_identity() {
    let entry = super::RuntimeRequestGraphEntry::compile().expect("capture entry compiles");
    let identity = super::request_capture_identity(&entry.graph, "identity-test".to_string());

    assert_eq!(
        identity.graph_id,
        super::derived_capture_slice_graph_id(super::CANONICAL_REQUEST_GRAPH_ID, super::CAPTURE_NODE_ID),
        "request graph slice identity must be canonical request graph ID plus selected capture node ID"
    );
    assert_eq!(identity.graph_id, entry.graph.id());
    assert_eq!(
        identity.graph_version,
        super::CANONICAL_REQUEST_GRAPH_VERSION,
        "request graph slice identity must inherit the canonical request graph version"
    );
}

#[test]
fn request_origin_kind_is_invocation_identity_not_payload_state() {
    let entry = super::RuntimeRequestGraphEntry::compile().expect("capture entry compiles");
    let payload = json!({"model": "client-model", "input": "opaque"});
    let origin = super::V3RequestOrigin::new(
        "request-origin-test",
        "retry-invocation",
        super::V3RequestOriginKind::Retry,
    )
    .unwrap();
    let captured = entry
        .capture_client_json_with_origin(payload.clone(), &origin)
        .expect("retry entry uses the request capture graph");
    assert_eq!(captured, payload);

    let identity = super::request_graph_identity_with_origin(
        &entry.graph,
        origin.invocation_id.clone(),
        origin.origin_kind,
    );
    assert_eq!(identity.attempt_id, "retry");
    assert_eq!(identity.execution_id, "retry-invocation");
}

#[test]
fn capture_slice_rejects_output_schema_that_mismatches_registry() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["nodes"][0]["output"]["schema"] = json!("String");

    let error = capture_slice_from_graph(graph).expect_err("schema mismatch must fail");
    assert!(error.message.contains("does not match"), "{error}");
}

#[test]
fn capture_slice_rejects_request_origin_kind_write_authority() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["nodes"][0]["resources"]["writes"] = json!(["v3.operation_runner.request_origin_kind"]);

    let error = capture_slice_from_graph(graph).expect_err("capture effects must be empty");
    assert!(error.message.contains("no resource writes"), "{error}");
}

fn capture_slice_from_graph(
    graph: serde_json::Value,
) -> Result<pipeline_runtime::Graph, super::OperationRunnerError> {
    let source = serde_json::to_string(&graph).expect("graph JSON serializes");
    super::request_capture_graph_slice_from_sources(&source, super::FIELD_PROFILES_YAML)
}

#[test]
fn capture_slice_compiles_from_request_graph_and_field_profile_registry_only() {
    let graph = super::request_capture_graph_slice_from_sources(
        super::REQUEST_GRAPH_JSON,
        super::FIELD_PROFILES_YAML,
    )
    .expect("capture slice uses only request graph plus field-profile schema registry");

    assert_eq!(graph.id, "v3.operation_runner.request.capture_client_json");
    assert_eq!(graph.version, "1");
}

#[test]
fn capture_slice_rejects_missing_input_schema_reference() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["inputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("schema_ref");

    let error = capture_slice_from_graph(graph).expect_err("missing schema reference must fail");
    assert!(error.message.contains("schema_ref"), "{error}");
}

#[test]
fn capture_slice_rejects_unknown_output_schema_reference() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["nodes"][0]["output"]["schema_ref"] = json!("v3.operation_runner.arc.unknown");

    let error = capture_slice_from_graph(graph).expect_err("unknown schema reference must fail");
    assert!(error.message.contains("unknown project schema"), "{error}");
}

#[test]
fn capture_slice_rejects_unknown_input_schema_reference() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["inputs"][0]["schema_ref"] = json!("v3.operation_runner.arc.unknown");

    let error = capture_slice_from_graph(graph).expect_err("unknown schema reference must fail");
    assert!(error.message.contains("unknown project schema"), "{error}");
}

#[test]
fn capture_slice_rejects_missing_output_schema_reference() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["nodes"][0]["output"]
        .as_object_mut()
        .unwrap()
        .remove("schema_ref");

    let error = capture_slice_from_graph(graph).expect_err("missing schema reference must fail");
    assert!(error.message.contains("schema_ref"), "{error}");
}

#[test]
fn capture_slice_rejects_inline_schema_that_disagrees_with_registry() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["inputs"][0]["schema"] = json!("String");

    let error = capture_slice_from_graph(graph).expect_err("schema mismatch must fail");
    assert!(error.message.contains("does not match"), "{error}");
}

#[test]
fn capture_slice_rejects_declared_resource_effects() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["nodes"][0]["resources"]["writes"] =
        json!(["v3.operation_runner.metadata_center_control"]);

    let error = capture_slice_from_graph(graph).expect_err("capture effects must be empty");
    assert!(error.message.contains("no resource writes"), "{error}");
}

#[test]
fn capture_slice_rejects_declared_resource_reads() {
    let mut graph: serde_json::Value = serde_json::from_str(super::REQUEST_GRAPH_JSON).unwrap();
    graph["nodes"][0]["resources"]["reads"] =
        json!(["v3.operation_runner.metadata_center_control"]);

    let error = capture_slice_from_graph(graph).expect_err("capture effects must be empty");
    assert!(error.message.contains("no resource reads"), "{error}");
}

struct WholeGraphTestOperator {
    name: &'static str,
    version: &'static str,
    input_type: pipeline_runtime::ValueType,
    output_type: pipeline_runtime::ValueType,
    stage: &'static str,
    trace: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
}

impl pipeline_runtime::Operator for WholeGraphTestOperator {
    fn name(&self) -> &'static str {
        self.name
    }

    fn version(&self) -> &'static str {
        self.version
    }

    fn input_type(&self) -> pipeline_runtime::ValueType {
        self.input_type.clone()
    }

    fn output_type(&self) -> pipeline_runtime::ValueType {
        self.output_type.clone()
    }

    fn execute(
        &self,
        mut input: serde_json::Value,
        _: &pipeline_runtime::OperatorContext,
    ) -> Result<serde_json::Value, String> {
        self.trace
            .lock()
            .map_err(|_| "trace poisoned".to_string())?
            .push(self.stage);
        if let Some(obj) = input.as_object_mut() {
            obj.insert(self.stage.to_string(), json!(true));
        }
        Ok(input)
    }
}

#[test]
fn precompiled_request_graph_executes_all_nine_nodes_in_one_runtime_run() {
    use pipeline_runtime::ValueType;
    let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let operators: Vec<Box<dyn pipeline_runtime::Operator>> = vec![
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.capture_client_json",
            version: "1",
            input_type: ValueType::Any,
            output_type: ValueType::Any,
            stage: "capture",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.normalize_request_losslessly",
            version: "1",
            input_type: ValueType::Any,
            output_type: ValueType::Object,
            stage: "normalize",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.resolve_target",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "resolve_target",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.plan_execution",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "plan_execution",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.govern_chat_request",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "govern_chat_request",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.project_standard_provider_request",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "project_standard",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.adjust_provider_private_request",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "adjust_private",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.encode_provider_wire",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "encode_wire",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.construct_transport_request",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "construct_transport",
            trace: std::sync::Arc::clone(&trace),
        }),
    ];
    let output = super::run_precompiled_request_graph(json!({"model": "gpt-5.5"}), operators)
        .expect("all 9 request nodes must run in one precompiled graph");
    assert_eq!(
        *trace.lock().unwrap(),
        vec![
            "capture",
            "normalize",
            "resolve_target",
            "plan_execution",
            "govern_chat_request",
            "project_standard",
            "adjust_private",
            "encode_wire",
            "construct_transport",
        ]
    );
    assert_eq!(output["construct_transport"], json!(true));
}

#[test]
fn precompiled_response_graph_executes_all_five_nodes_in_one_runtime_run() {
    use pipeline_runtime::ValueType;
    let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let operators: Vec<Box<dyn pipeline_runtime::Operator>> = vec![
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.adjust_provider_private_response",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "adjust_private_response",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.normalize_provider_response",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "normalize_provider_response",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.govern_chat_response",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "govern_chat_response",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.inverse_project_client_response",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "inverse_project_client_response",
            trace: std::sync::Arc::clone(&trace),
        }),
        Box::new(WholeGraphTestOperator {
            name: "routecodex.v3.operation.frame_committed_client_response",
            version: "1",
            input_type: ValueType::Object,
            output_type: ValueType::Object,
            stage: "frame_committed_client_response",
            trace: std::sync::Arc::clone(&trace),
        }),
    ];
    let output = super::run_precompiled_response_graph(json!({"id": "resp_1"}), operators)
        .expect("all 5 response nodes must run in one precompiled graph");
    assert_eq!(
        *trace.lock().unwrap(),
        vec![
            "adjust_private_response",
            "normalize_provider_response",
            "govern_chat_response",
            "inverse_project_client_response",
            "frame_committed_client_response",
        ]
    );
    assert_eq!(output["frame_committed_client_response"], json!(true));
}
