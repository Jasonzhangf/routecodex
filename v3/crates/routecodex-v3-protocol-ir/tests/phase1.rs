use routecodex_v3_protocol_ir::{
    ConversionDiagnostic, DiagnosticKind, Direction, Extensions, HookRegistry, NodeKind,
    ProtocolId, ProtocolIrEngine, ProtocolRegistry, ResponseFormat, SharedHook, ToolDeclaration,
};
use serde_json::value::RawValue;
use std::sync::Arc;

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

#[test]
fn embedded_tables_cover_all_protocols_and_nodes() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    assert_eq!(registry.protocols().count(), ProtocolId::ALL.len());
    for protocol in ProtocolId::ALL {
        for direction in Direction::ALL {
            for node in NodeKind::ALL {
                registry
                    .node_rules(protocol, direction, node)
                    .unwrap_or_else(|error| panic!("{protocol} {direction} {node}: {error}"));
            }
        }
    }
    assert!(registry.supports_capability(ProtocolId::Responses, "streaming"));
    let _ = engine;
}

#[test]
fn responses_request_roundtrip_preserves_extensions_without_value_trees() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{"model":"gpt-5","stream":true,"reasoning":{"effort":"high"},"metadata":{"trace":"abc"},"unknown":{"nested":[1,2,3]}}"#;
    let decoded = engine
        .decode_request(ProtocolId::Responses, input)
        .expect("decode request");
    assert_eq!(decoded.value.model.as_deref(), Some("gpt-5"));
    assert_eq!(decoded.value.stream, Some(true));
    assert_eq!(
        decoded
            .value
            .reasoning
            .as_ref()
            .and_then(|reasoning| reasoning.effort.as_deref()),
        Some("high")
    );
    assert!(decoded.value.extensions.get("unknown").is_some());
    assert!(decoded.diagnostics.is_empty());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);
    assert_eq!(decoded.stats.nested_objects_decoded, 1);

    let encoded = engine
        .encode_request(ProtocolId::Responses, decoded.value)
        .expect("encode request");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    assert_eq!(encoded.stats.nested_objects_encoded, 1);
    let bytes = String::from_utf8(encoded.to_bytes().expect("bytes")).expect("utf8");
    assert!(bytes.contains("\"model\":\"gpt-5\""));
    assert!(bytes.contains("\"stream\":true"));
    assert!(bytes.contains("\"reasoning\":{\"effort\":\"high\"}"));
    assert!(bytes.contains("\"unknown\":{\"nested\":[1,2,3]}"));
}

#[test]
fn responses_response_roundtrip_enum_and_usage() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{"id":"resp_1","model":"gpt-5","status":"completed","usage":{"input_tokens":10,"output_tokens":4,"total_tokens":14,"input_tokens_details":{"cached_tokens":3}}}"#;
    let decoded = engine
        .decode_response(ProtocolId::Responses, input)
        .expect("decode response");
    assert_eq!(decoded.value.id.as_deref(), Some("resp_1"));
    assert_eq!(decoded.value.status.as_ir_name(), "completed");
    let usage = decoded.value.usage.as_ref().expect("usage");
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(4));
    assert_eq!(usage.total_tokens, Some(14));
    assert!(usage.extensions.get("input_tokens_details").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_response(ProtocolId::Responses, decoded.value)
        .expect("encode response");
    let bytes = String::from_utf8(encoded.to_bytes().expect("bytes")).expect("utf8");
    assert!(bytes.contains("\"status\":\"completed\""));
    assert!(bytes.contains("\"total_tokens\":14"));
    assert!(bytes.contains("\"input_tokens_details\":{\"cached_tokens\":3}"));
}

#[test]
fn unsupported_target_reports_explicit_dropped_diagnostics() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let request = routecodex_v3_protocol_ir::CanonicalRequest {
        model: Some("gpt-5".to_owned()),
        response_format: Some(ResponseFormat::JsonObject {
            extensions: Extensions::new(),
        }),
        tools: vec![ToolDeclaration {
            name: Some("lookup".to_owned()),
            ..ToolDeclaration::default()
        }],
        ..Default::default()
    };
    let encoded = engine
        .encode_request(ProtocolId::Anthropic, request)
        .expect("encode request");
    let dropped: Vec<&ConversionDiagnostic> = encoded
        .diagnostics
        .iter()
        .filter(|entry| entry.kind == DiagnosticKind::DroppedOnEncode)
        .collect();
    assert!(dropped.iter().any(|entry| entry.node == NodeKind::Request));
    assert!(dropped.iter().any(|entry| entry.field == "response_format"));
}

#[test]
fn missing_node_table_fails_fast_at_registry_load() {
    let mut tables = Vec::new();
    for source in [
        include_str!("../tables/openai_chat.adapter.json"),
        include_str!("../tables/responses.adapter.json"),
        include_str!("../tables/anthropic.adapter.json"),
        include_str!("../tables/gemini.adapter.json"),
    ] {
        let mut value: serde_json::Value = serde_json::from_str(source).expect("json");
        if value["protocol"] == "responses" {
            value["decode"]
                .as_object_mut()
                .expect("decode")
                .remove("message");
        }
        tables.push(serde_json::to_string(&value).expect("serialize"));
    }
    let hooks = HookRegistry::new();
    let error = ProtocolRegistry::from_json_tables(tables.iter().map(String::as_str), &hooks)
        .expect_err("missing node must fail");
    assert!(matches!(
        error,
        routecodex_v3_protocol_ir::ProtocolIrError::MissingNodeTable { .. }
    ));
}

struct EchoStringHook;

impl SharedHook for EchoStringHook {
    fn id(&self) -> &'static str {
        "echo_string"
    }

    fn decode(&self, mut inputs: Vec<(String, Box<RawValue>)>) -> Result<Box<RawValue>, String> {
        let (_, raw) = inputs.pop().ok_or_else(|| "missing input".to_owned())?;
        let text = serde_json::from_str::<String>(raw.get()).map_err(|error| error.to_string())?;
        serde_json::value::to_raw_value(&format!("hook:{text}")).map_err(|error| error.to_string())
    }

    fn encode(&self, input: Box<RawValue>) -> Result<Vec<(String, Box<RawValue>)>, String> {
        let text =
            serde_json::from_str::<String>(input.get()).map_err(|error| error.to_string())?;
        let stripped = text.strip_prefix("hook:").unwrap_or(&text);
        let raw = serde_json::value::to_raw_value(stripped).map_err(|error| error.to_string())?;
        Ok(vec![("effort".to_owned(), raw)])
    }
}

fn minimal_table(protocol: &str, request_rule: serde_json::Value) -> String {
    let nodes = NodeKind::ALL
        .into_iter()
        .map(|node| {
            let rule_set = if node == NodeKind::Request {
                request_rule.clone()
            } else {
                serde_json::json!({"unsupported_all": "test scaffold"})
            };
            (node.as_str().to_owned(), rule_set)
        })
        .collect::<serde_json::Map<String, serde_json::Value>>();
    serde_json::json!({
        "schema_version": 1,
        "table_id": format!("{protocol}.test"),
        "protocol": protocol,
        "capabilities": ["text"],
        "decode": nodes,
        "encode": nodes,
    })
    .to_string()
}

#[test]
fn shared_hook_is_resolved_by_id_and_counted() {
    let mut hooks = HookRegistry::new();
    hooks.register(Arc::new(EchoStringHook));
    let rule = serde_json::json!({
        "rules": [
            {"field": "model", "op": "hook", "hook_id": "echo_string", "wire": ["effort"]}
        ],
        "unsupported_all": "test scaffold"
    });
    let tables = [
        minimal_table(
            "openai_chat",
            serde_json::json!({"unsupported_all": "test scaffold"}),
        ),
        minimal_table("responses", rule),
        minimal_table(
            "anthropic",
            serde_json::json!({"unsupported_all": "test scaffold"}),
        ),
        minimal_table(
            "gemini",
            serde_json::json!({"unsupported_all": "test scaffold"}),
        ),
    ];
    let registry = ProtocolRegistry::from_json_tables(tables.iter().map(String::as_str), &hooks)
        .expect("registry");
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let decoded = engine
        .decode_request(
            ProtocolId::Responses,
            br#"{"model":"gpt-5","effort":"high"}"#,
        )
        .expect("decode");
    assert_eq!(decoded.stats.hooks_called, 1);
    assert_eq!(decoded.value.model.as_deref(), Some("hook:high"));
    let encoded = engine
        .encode_request(ProtocolId::Responses, decoded.value)
        .expect("encode");
    assert_eq!(encoded.stats.hooks_called, 1);
    let bytes = String::from_utf8(encoded.to_bytes().expect("bytes")).expect("utf8");
    assert!(bytes.contains("\"effort\":\"high\""));
}
