use super::precompiled::{run_precompiled_node, V3OperationGraph};
use super::OperationRunnerError;
use pipeline_runtime::{Graph, Operator};
use serde_json::{json, Value};

pub(super) struct SingleNodeSlice {
    pub(super) graph: Graph,
    pub(super) input_id: String,
    pub(super) output_id: String,
}

pub(super) fn extract_single_node_slice(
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
    let slice = json!({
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

/// Runs one canonical node. Request/response edges carry business values;
/// Error edges carry error-chain projections. Live typed control stays owned
/// by the operator instance and is never reconstructed from those projections.
pub(crate) fn run_v3_single_node_operator(
    source: V3OperationGraph,
    node_id: &str,
    input: Value,
    operator: impl Operator + 'static,
) -> Result<Value, OperationRunnerError> {
    run_precompiled_node(source, node_id, input, operator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::{OperatorContext, ValueType};
    use serde_json::json;

    struct ResponseTransform;

    impl Operator for ResponseTransform {
        fn name(&self) -> &'static str {
            "routecodex.v3.operation.adjust_provider_private_response"
        }
        fn version(&self) -> &'static str {
            "1"
        }
        fn input_type(&self) -> ValueType {
            ValueType::Object
        }
        fn output_type(&self) -> ValueType {
            ValueType::Object
        }
        fn execute(&self, mut input: Value, _: &OperatorContext) -> Result<Value, String> {
            input["observed"] = json!(true);
            Ok(input)
        }
    }

    #[test]
    fn response_entry_executes_the_registered_transform_on_its_canonical_edge() {
        let output = run_v3_single_node_operator(
            V3OperationGraph::Response,
            "adjust_provider_private_response",
            json!({"opaque": [null, {"keep": true}]}),
            ResponseTransform,
        )
        .unwrap();
        assert_eq!(
            output,
            json!({"opaque": [null, {"keep": true}], "observed": true})
        );
        let error = run_v3_single_node_operator(
            V3OperationGraph::Request,
            "adjust_provider_private_request",
            json!({}),
            ResponseTransform,
        )
        .unwrap_err();
        assert!(
            error.message.contains("prepared node expects operator"),
            "{error}"
        );
    }
}
