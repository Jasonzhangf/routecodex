use super::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
fn path(s: &str) -> CompatPath {
    CompatPath::new(s.to_owned()).unwrap()
}
fn context() -> CompatRequestContext<'static> {
    CompatRequestContext {
        provider_id: "p",
        model_id: "m",
        protocol: "openai-responses",
        learned_denylist: None,
    }
}
fn apply(value: &mut Value, spec: CompatProfileSpec) -> CompatRestorePlan {
    apply_request_compat(value, &spec.compile().unwrap(), &context()).unwrap()
}

#[test]
fn p5_ws3_passthrough_keeps_unknown_values_without_copying() {
    let mut value =
        json!({"unknown":{"content":"opaque","name":"unchanged"},"input":[],"tools":[]});
    let before = value.clone();
    let address = value["unknown"]["content"].as_str().unwrap().as_ptr();
    apply(&mut value, CompatProfileSpec::default());
    assert_eq!(value, before);
    assert_eq!(
        address,
        value["unknown"]["content"].as_str().unwrap().as_ptr()
    );
}
#[test]
fn p5_ws3_exact_paths_empty_tools_and_role_order() {
    let mut value = json!({"tools":[],"store":false,"extension":{"store":true,"keep":7},"messages":[{"role":"system","content":[{"text":"first"}]},{"role":"user","content":"second"}]});
    apply(
        &mut value,
        CompatProfileSpec {
            unsupported_request_paths: vec![path("/extension/store")],
            empty_tools_policy: EmptyToolsPolicy::Remove,
            system_role_policy: SystemRolePolicy::SystemToDeveloper,
            ..Default::default()
        },
    );
    assert!(value.get("tools").is_none());
    assert_eq!(value["store"], false);
    assert_eq!(value["extension"], json!({"keep":7}));
    assert_eq!(
        value["messages"],
        json!([{"role":"developer","content":[{"text":"first"}]},{"role":"user","content":"second"}])
    );
}
#[test]
fn p5_ws3_renames_are_explicit_and_conflicts_are_truthful() {
    let spec = CompatProfileSpec {
        field_renames: vec![FieldRename {
            from: path("/a"),
            to: path("/b"),
            response: None,
        }],
        ..Default::default()
    }
    .compile()
    .unwrap();
    let mut value = json!({"a":{"opaque":[1,null]}});
    let plan = apply_request_compat(&mut value, &spec, &context()).unwrap();
    assert_eq!(value, json!({"b":{"opaque":[1,null]}}));
    restore_response_compat(&mut value, &plan).unwrap();
    assert!(value.get("b").is_some());
    let mut conflict = json!({"a":1,"b":2});
    let before = conflict.clone();
    assert!(matches!(
        apply_request_compat(&mut conflict, &spec, &context()),
        Err(CompatError::RenameConflict(_))
    ));
    assert_eq!(conflict, before);
    let ancestor = CompatProfileSpec {
        field_renames: vec![FieldRename {
            from: path("/a"),
            to: path("/a/b"),
            response: None,
        }],
        ..Default::default()
    }
    .compile()
    .unwrap();
    assert!(apply_request_compat(&mut json!({"a":{}}), &ancestor, &context()).is_err());
}
#[test]
fn p5_ws3_explicit_response_mapping_and_scopes() {
    let spec = CompatProfileSpec {
        protocol: Some("openai-responses".into()),
        model_id: Some("m".into()),
        unsupported_request_paths: vec![path("/store")],
        field_renames: vec![FieldRename {
            from: path("/option"),
            to: path("/wire"),
            response: Some(ResponseFieldRename {
                from: path("/wire_result"),
                to: path("/result"),
            }),
        }],
        ..Default::default()
    }
    .compile()
    .unwrap();
    for (protocol, model) in [("gemini-chat", "m"), ("openai-responses", "other")] {
        let mut value = json!({"store":true,"option":1});
        apply_request_compat(
            &mut value,
            &spec,
            &CompatRequestContext {
                protocol,
                model_id: model,
                ..context()
            },
        )
        .unwrap();
        assert_eq!(value, json!({"store":true,"option":1}));
    }
    let plan = apply_request_compat(&mut json!({"option":1}), &spec, &context()).unwrap();
    let mut result = json!({"wire_result":{"unknown":true}});
    restore_response_compat(&mut result, &plan).unwrap();
    assert_eq!(result, json!({"result":{"unknown":true}}));
}
#[test]
fn p5_ws3_recognizer_patterns_and_safe_nested_leaf() {
    let payload = json!({"reasoning_effort":"high","store":true,"parallel_tool_calls":true,"extension":{"optional":1,"keep":2}});
    for status in [400, 422] {
        for (message, expected) in [
            ("Unknown parameter: 'reasoning_effort'", "/reasoning_effort"),
            ("Unrecognized request argument supplied: store", "/store"),
            (
                "parallel_tool_calls is not supported",
                "/parallel_tool_calls",
            ),
        ] {
            assert_eq!(
                recognize_unsupported_parameter(
                    status,
                    &json!({"error":{"message":message}}),
                    &payload
                ),
                Some(path(expected))
            );
        }
    }
    let error =
        json!({"detail":[{"type":"extra_forbidden","loc":["body","extension","optional"]}]});
    let p = recognize_unsupported_parameter(422, &error, &payload).unwrap();
    assert_eq!(p, path("/extension/optional"));
    let mut wire = payload.clone();
    assert!(p.remove(&mut wire));
    assert_eq!(wire["extension"], json!({"keep":2}));
    assert!(recognize_unsupported_parameter(500, &error, &payload).is_none());
}
#[test]
fn p5_ws3_missing_ambiguous_core_and_invalid_value_rejections_are_not_learned() {
    let payload = json!({"model":"m","messages":[{"content":"hello"}],"tools":[{"parameters":{"extra":1}}],"contents":[],"systemInstruction":{},"extension":{"a":1},"store":true,"other":{"store":false}});
    for rejected in [
        "missing",
        "model",
        "messages",
        "messages.0.content",
        "tools.0.parameters.extra",
        "contents",
        "systemInstruction",
        "extension",
        "a",
    ] {
        assert!(
            resolve_optional_path(&payload, rejected).is_none(),
            "{rejected}"
        );
    }
    for message in [
        "Invalid value for store",
        "Missing required field: store",
        "Context length exceeded",
        "Invalid tool arguments",
        "Invalid schema",
        "Authentication required",
        "Quota exhausted",
        "store",
        "store is not supported because it is an invalid type",
    ] {
        assert!(
            recognize_unsupported_parameter(400, &json!({"error":{"message":message}}), &payload)
                .is_none(),
            "{message}"
        );
    }
    let ambiguous = json!({"detail":[{"type":"extra_forbidden","loc":["body","store"]},{"type":"extra_forbidden","loc":["body","other","store"]}]});
    assert!(recognize_unsupported_parameter(422, &ambiguous, &payload).is_none());
}
#[test]
fn p5_ws3_cache_isolation_expiry_hits_and_overlay_order() {
    let now = Instant::now();
    let cache = LearnedCompatDenylist::default();
    let original = json!({"store":true});
    assert!(cache.learn_at("p", "m", &path("/store"), &original, now));
    for (provider, model) in [("p", "other"), ("other", "m")] {
        let mut wire = original.clone();
        assert_eq!(cache.apply(provider, model, &mut wire), 0);
        assert_eq!(wire, original);
    }
    assert_eq!(
        LearnedCompatDenylist::default().apply("p", "m", &mut original.clone()),
        0
    );
    let mut wire = original.clone();
    assert_eq!(cache.apply_at("p", "m", &mut wire, now), 1);
    assert_eq!(cache.paths("p", "m")[0].hits, 1);
    let mut wire = json!({"old_store":true});
    let profile = CompatProfileSpec {
        field_renames: vec![FieldRename {
            from: path("/old_store"),
            to: path("/store"),
            response: None,
        }],
        ..Default::default()
    }
    .compile()
    .unwrap();
    apply_request_compat(
        &mut wire,
        &profile,
        &CompatRequestContext {
            learned_denylist: Some(&cache),
            ..context()
        },
    )
    .unwrap();
    assert_eq!(wire, json!({}));
    let mut wire = original.clone();
    assert_eq!(
        cache.apply_at("p", "m", &mut wire, now + Duration::from_secs(3600)),
        0
    );
    assert_eq!(wire, original);
    assert!(cache.is_empty());
}
#[test]
fn p5_ws3_capacity_path_bounds_and_safe_cache_entries() {
    let cache = LearnedCompatDenylist::default();
    for i in 0..1025 {
        assert!(cache.learn(
            &format!("p{i}"),
            "m",
            &path("/store"),
            &json!({"store":true})
        ));
    }
    assert_eq!(cache.len(), 1024);
    assert!(cache.paths("p0", "m").is_empty());
    let mut payload = json!({});
    for i in 0..33 {
        payload[format!("opt{i}")] = json!(true);
    }
    for i in 0..32 {
        assert!(cache.learn("bounded", "m", &path(&format!("/opt{i}")), &payload));
    }
    assert!(!cache.learn("bounded", "m", &path("/opt32"), &payload));
    assert_eq!(cache.paths("bounded", "m").len(), 32);
    assert!(!cache.learn("bounded", "m", &path("/model"), &json!({"model":"m"})));
    assert!(CompatPath::new(format!("/{}", "x".repeat(512))).is_err());
}
#[test]
fn p5_ws3_custom_tool_history_json_and_sse_restoration() {
    let mut request = json!({"tools":[{"type":"custom","name":"exec","format":{"type":"text"}}],"input":[{"type":"custom_tool_call","name":"exec","call_id":"c1","input":"bad but representable"},{"type":"custom_tool_call_output","call_id":"c1","output":"client error"}]});
    let plan = apply(
        &mut request,
        CompatProfileSpec {
            tool_transport: ToolTransport::CustomFunction,
            ..Default::default()
        },
    );
    assert_eq!(request["input"][0]["call_id"], "c1");
    assert_eq!(request["input"][1]["call_id"], "c1");
    assert_eq!(request["input"][1]["output"], "client error");
    let item = json!({"type":"function_call","id":"item1","call_id":"c1","name":request["tools"][0]["name"],"arguments":"{\"input\":\"invalid code\"}"});
    let mut response = json!({"output":[item.clone()]});
    let mut event = json!({"type":"response.output_item.done","item":item});
    restore_response_compat(&mut response, &plan).unwrap();
    restore_sse_event_compat(&mut event, &plan).unwrap();
    assert_eq!(response["output"][0], event["item"]);
    assert_eq!(event["item"]["name"], "exec");
    assert_eq!(event["item"]["call_id"], "c1");
    assert_eq!(event["item"]["input"], "invalid code");
}
#[test]
fn p5_ws3_namespace_and_xml_alias_roundtrips_preserve_arguments() {
    let mut request = json!({"tools":[{"type":"namespace","name":"ns","tools":[{"type":"function","name":"run","parameters":{"type":"object"}}]}]});
    let plan = apply(
        &mut request,
        CompatProfileSpec {
            tool_transport: ToolTransport::Namespace,
            ..Default::default()
        },
    );
    let wire = request["tools"][0]["name"].clone();
    let item = json!({"type":"function_call","name":wire,"call_id":"c","arguments":"not json"});
    let mut response = json!({"output":[item.clone()]});
    let mut event = json!({"type":"response.output_item.done","item":item});
    restore_response_compat(&mut response, &plan).unwrap();
    restore_sse_event_compat(&mut event, &plan).unwrap();
    assert_eq!(event["item"], response["output"][0]);
    assert_eq!(event["item"]["namespace"], "ns");
    assert_eq!(event["item"]["name"], "run");
    assert_eq!(event["item"]["arguments"], "not json");
    let mut request = json!({"tools":[{"type":"function","name":"run"}],"input":[{"type":"function_call","name":"run","call_id":"c","arguments":{"name":"run"}}]});
    let plan = apply(
        &mut request,
        CompatProfileSpec {
            tool_transport: ToolTransport::Xml {
                aliases: vec![ToolNameAlias {
                    client_name: "run".into(),
                    wire_name: "xml_run".into(),
                }],
            },
            ..Default::default()
        },
    );
    assert_eq!(request["input"][0]["name"], "xml_run");
    assert_eq!(request["input"][0]["arguments"], json!({"name":"run"}));
    let mut response = json!({"output":[request["input"][0].clone()]});
    restore_response_compat(&mut response, &plan).unwrap();
    assert_eq!(response["output"][0]["name"], "run");
    assert_eq!(response["output"][0]["call_id"], "c");
}

#[test]
fn p5_ws3_provider_boundary_rejects_then_accepts_exact_removal() {
    // Minimal consumer of the public core API; Runtime owns the one-replay budget,
    // failure settlement, health, active keys and Flight Record integration.
    fn provider(wire: &Value) -> Result<Value, (u16, Value)> {
        if wire.get("store").is_some() {
            Err((
                400,
                json!({"error":{"message":"Unknown parameter: 'store'"}}),
            ))
        } else {
            assert_eq!(wire["input"][0]["content"], "hello");
            Ok(json!({"output":[{"type":"message","content":"accepted"}]}))
        }
    }
    let original = json!({"model":"m","input":[{"role":"user","content":"hello"}],"store":false});
    let mut wire = original.clone();
    let (status, error) = provider(&wire).unwrap_err();
    let rejected = recognize_unsupported_parameter(status, &error, &wire).unwrap();
    let cache = LearnedCompatDenylist::default();
    assert!(cache.learn("p", "m", &rejected, &wire));
    assert!(rejected.remove(&mut wire));
    assert!(provider(&wire).is_ok());
    let mut later = original.clone();
    apply_request_compat(
        &mut later,
        &CompiledCompatProfile::default(),
        &CompatRequestContext {
            learned_denylist: Some(&cache),
            ..context()
        },
    )
    .unwrap();
    assert!(provider(&later).is_ok());
    assert_eq!(original["store"], false);
    assert_eq!(original["input"], later["input"]);
}

#[test]
fn p5_ws3_owned_configuration_and_escaped_exact_paths_compile() {
    let declaration = json!({"unsupported_request_paths":["/extension/a~1b"],"empty_tools_policy":"keep","system_role_policy":"preserve","tool_transport":"native"});
    let spec: CompatProfileSpec = serde_json::from_value(declaration).unwrap();
    let mut value = json!({"extension":{"a/b":1,"a":{"b":2}},"tools":[]});
    apply(&mut value, spec);
    assert_eq!(value, json!({"extension":{"a":{"b":2}},"tools":[]}));
    for invalid in ["", "store", "/", "/a~2b", "/a/*"] {
        assert!(CompatPath::new(invalid.to_owned()).is_err());
    }
    let mut non_object = json!([1, 2]);
    let before = non_object.clone();
    assert!(apply_request_compat(
        &mut non_object,
        &CompatProfileSpec {
            tool_transport: ToolTransport::CustomFunction,
            ..Default::default()
        }
        .compile()
        .unwrap(),
        &context()
    )
    .is_err());
    assert_eq!(non_object, before);
}

#[test]
fn p5_ws3_array_elements_and_ambiguous_dotted_keys_are_not_optional_paths() {
    let payload = json!({"extension":{"flag":true},"extension.flag":false,"options":[true]});
    assert!(resolve_optional_path(&payload, "extension.flag").is_none());
    assert_eq!(
        resolve_optional_path(&payload, "/extension/flag"),
        Some(path("/extension/flag"))
    );
    assert!(resolve_optional_path(&payload, "/options/0").is_none());
}

#[test]
fn p5_ws3_sse_custom_deltas_and_invalid_arguments_remain_business_content() {
    let mut request = json!({"tools":[{"type":"custom","name":"exec","format":{"type":"text"}}]});
    let plan = apply(
        &mut request,
        CompatProfileSpec {
            tool_transport: ToolTransport::CustomFunction,
            ..Default::default()
        },
    );
    let mut added = json!({"type":"response.output_item.added","item":{"type":"function_call","id":"i","call_id":"c","name":request["tools"][0]["name"],"arguments":""}});
    restore_sse_event_compat(&mut added, &plan).unwrap();
    assert_eq!(added["item"]["type"], "custom_tool_call");
    let mut delta = json!({"type":"response.function_call_arguments.delta","item_id":"i","delta":"not valid json"});
    restore_sse_event_compat(&mut delta, &plan).unwrap();
    assert_eq!(delta["type"], "response.custom_tool_call_input.delta");
    let mut done = json!({"type":"response.function_call_arguments.done","item_id":"i","arguments":"not valid json"});
    restore_sse_event_compat(&mut done, &plan).unwrap();
    assert_eq!(done["type"], "response.custom_tool_call_input.done");
    assert_eq!(done["input"], "not valid json");
}
