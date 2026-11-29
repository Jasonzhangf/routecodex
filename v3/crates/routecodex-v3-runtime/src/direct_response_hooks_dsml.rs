//! Complete Responses Direct tool-envelope projection. No routing or error policy.

pub(crate) use crate::tool_markup_harvest::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use crate::direct_response_hooks::V3DirectResponseHookFailure;
    use super::*;
    use crate::tool_markup_parser::{ASCII_TOOL_CALLS, CLOSE, END_INVOKE, END_PARAM, OPEN};
    fn sample(text: &str) -> Value {
        json!({"status":"completed","output_text":text,"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}],"usage":{"output_tokens":42},"extension":{"keep":true}})
    }
    fn context() -> V3DirectDsmlContext {
        V3DirectDsmlContext::from_request(
            &json!({"tools":[{"type":"function","name":"read_image"}]}),
            &HashMap::new(),
        )
    }
    fn call(value: &str) -> String {
        format!("{OPEN}<｜｜DSML｜｜ invoke name=\"read_image\"><｜｜DSML｜｜ parameter name=\"file_path\" string=\"true\">{value}{END_PARAM}{END_INVOKE}{CLOSE}")
    }

    #[test]
    fn direct_dsml_empty_logprobs_convert_but_values_remain_opaque() {
        let mut part = json!({"type":"output_text","text":call("x"),"logprobs":[]});
        assert!(known_text_part(&part));
        part["logprobs"] = json!([{"token":"x","logprob":-1.0}]);
        assert!(!known_text_part(&part));
        let mut event = json!({"type":"response.output_text.delta","delta":"x","logprobs":[]});
        assert!(!event_has_unrepresentable_extension(&event));
        event["logprobs"] = part["logprobs"].clone();
        assert!(event_has_unrepresentable_extension(&event));
    }

    #[test]
    fn direct_dsml_preserves_values_text_and_native_content() {
        let block = call(" /tmp/图像.png\n ");
        let text = format!("Before\n{block}\nAfter");
        let mut payload = sample(&text);
        payload["output"].as_array_mut().unwrap().push(json!({"id":"native","type":"function_call","call_id":"original","name":"other","arguments":"invalid but model owned"}));
        let native = payload["output"][1].clone();
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        assert_eq!(payload["output"][0]["content"][0]["text"], "Before\n");
        assert_eq!(
            serde_json::from_str::<Value>(payload["output"][1]["arguments"].as_str().unwrap())
                .unwrap(),
            json!({"file_path":" /tmp/图像.png\n "})
        );
        assert_eq!(payload["output"][2]["content"][0]["text"], "\nAfter");
        assert_eq!(payload["output"][3], native);
        assert_eq!(payload["usage"]["output_tokens"], 42);
        assert_eq!(payload["extension"], json!({"keep":true}));
        assert_eq!(payload["output_text"], "Before\n\nAfter");
    }

    #[test]
    fn direct_dsml_literal_incomplete_unknown_and_duplicate_are_unchanged() {
        let block = call("x");
        let duplicate = block.replace(END_INVOKE, &format!("<｜｜DSML｜｜ parameter name=\"file_path\" string=\"true\">y{END_PARAM}{END_INVOKE}"));
        for text in [
            format!("```xml\n{block}\n```"),
            format!("`{block}`"),
            format!("``{block}``"),
            format!("“{block}”"),
            format!("「{block}」"),
            format!("    {block}"),
            format!("> quoted example\n{block}"),
            format!("\"quoted {block}\""),
            format!("'{block}'"),
            format!("> {block}"),
            block.replace("name=\"read_image\"", "name=\"undeclared\""),
            block.replace(
                "name=\"read_image\"",
                "name=\"read_image\" unknown=\"keep\"",
            ),
            duplicate,
        ] {
            let mut payload = sample(&text);
            let original = payload.clone();
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            assert_eq!(payload, original, "must preserve literal: {text}");
        }
    }

    #[test]
    fn direct_dsml_truncated_declared_invocation_is_rejected_not_preserved() {
        // The complete outer envelope is missing, but the declared function
        // invocation and its delimited parameter are recognized executable
        // leakage rather than literal text.
        let text = call("x").replace(CLOSE, "");
        let mut payload = sample(&text);
        let error = normalize_v3_direct_dsml_response(&mut payload, &context())
            .expect_err("a truncated declared invocation must reject the attempt");
        assert!(matches!(
            error,
            V3DirectResponseHookFailure::UnharvestableToolMarkup
        ));
    }

    #[test]
    fn direct_dsml_truncated_invocation_beside_complete_call_rejects_whole_attempt() {
        let complete = call("keep");
        let truncated_fullwidth = call("lost").replace(CLOSE, "");
        let text = format!("{complete}\n{truncated_fullwidth}");
        let mut payload = sample(&text);
        let error = normalize_v3_direct_dsml_response(&mut payload, &context())
            .expect_err("a truncated sibling invocation must reject the attempt");
        assert!(matches!(
            error,
            V3DirectResponseHookFailure::UnharvestableToolMarkup
        ));
    }

    #[test]
    fn direct_dsml_multiple_calls_restore_declared_namespace_and_preserve_ids() {
        let request = json!({"tools":[{"type":"namespace","name":"functions","tools":[{"type":"function","name":"read_image"}]}]});
        let inverse = HashMap::from([(
            "functions__read_image".into(),
            ("functions".into(), "read_image".into()),
        )]);
        let context = V3DirectDsmlContext::from_request(&request, &inverse);
        let first = call("first").replace(
            "name=\"read_image\"",
            "name=\"read_image\" call_id=\"upstream_call\"",
        );
        let second =
            call("second").replace("name=\"read_image\"", "name=\"functions__read_image\"");
        let mut payload = sample(&format!("{first}\n{second}"));
        normalize_v3_direct_dsml_response(&mut payload, &context).unwrap();
        let calls: Vec<_> = payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == "function_call")
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["namespace"], "functions");
        assert_eq!(calls[1]["namespace"], "functions");
        assert_eq!(calls[0]["call_id"], "upstream_call");
        assert_ne!(calls[0]["call_id"], calls[1]["call_id"]);
        let mut literal = sample(&call("x"));
        let original = literal.clone();
        let mut disabled = request;
        disabled["tool_choice"] = "none".into();
        normalize_v3_direct_dsml_response(
            &mut literal,
            &V3DirectDsmlContext::from_request(&disabled, &inverse),
        )
        .unwrap();
        assert_eq!(literal, original);
    }

    fn dispatch_context(request: &Value) -> V3DirectDsmlContext {
        V3DirectDsmlContext::from_request(
            request,
            &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
                request,
                "openai-responses",
            )
            .unwrap()
            .restore_identities(),
        )
    }

    fn function_call(payload: &Value) -> &Value {
        payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "function_call")
            .expect("DSML must become a native call")
    }

    fn message(id: &str, text: &str) -> Value {
        json!({
            "id": id,
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type":"output_text","text":text,"annotations":[]}]
        })
    }

    fn sse_frame(event: Value) -> Vec<u8> {
        format!(
            "event: {}\ndata: {event}\n\n",
            event["type"].as_str().unwrap()
        )
        .into_bytes()
    }

    fn sse_events(frames: &[Vec<u8>]) -> Vec<Value> {
        String::from_utf8(frames.concat())
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    #[test]
    fn direct_dsml_native_invalid_business_fields_do_not_trigger_markup_failure() {
        let native = json!({"type":"function_call","name":"","call_id":"invalid_call","arguments":{"model_generated":"invalid"}});
        let mut payload = sample(ASCII_TOOL_CALLS);
        payload["output"]
            .as_array_mut()
            .unwrap()
            .push(native.clone());
        normalize_v3_direct_dsml_response(&mut payload, &context())
            .expect("native business result must remain available for client correction");
        assert_eq!(payload["output"], json!([native]));
    }

    #[test]
    fn direct_dsml_calls_close_residue_keeps_native_calls_and_literals() {
        let native = json!({"type":"function_call","id":"native","name":"exec_command","call_id":"native_call","arguments":"{\"cmd\":\"printf 42\"}","status":"completed"});
        for text in [
            " calls>",
            "Before\n calls>\nAfter",
            "Before\r\n calls>\r\nAfter",
        ] {
            let mut payload = sample(text);
            payload["output"]
                .as_array_mut()
                .unwrap()
                .push(native.clone());
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            assert_eq!(payload["output"].as_array().unwrap().last(), Some(&native));
            assert!(
                !joined_text(payload["output"].as_array().unwrap()).contains(" calls>"),
                "residue leaked: {payload}"
            );
        }
        for text in [
            "The token calls> is discussed here.",
            "\" calls>\"",
            "` calls>`",
            "```text\n calls>\n```",
            "    calls>",
            "> calls>",
        ] {
            let mut payload = sample(text);
            payload["output"]
                .as_array_mut()
                .unwrap()
                .push(native.clone());
            let original = payload.clone();
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            assert_eq!(payload, original, "literal changed");
        }
    }

    #[test]
    fn direct_dsml_exact_standalone_closing_fragments() {
        for text in [" calls>", "｜｜DSML｜｜ calls>"] {
            let mut payload = sample(text);
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            assert_eq!(
                payload["output"],
                json!([]),
                "standalone closing fragment must be removed: {text:?}"
            );
            assert_eq!(payload["output_text"], "");
        }
        for (text, expected) in [
            ("Before\n calls>\nAfter", "Before\nAfter"),
            ("Before\r\n calls>\r\nAfter", "Before\r\nAfter"),
            ("Before\n｜｜DSML｜｜ calls>\nAfter", "Before\nAfter"),
        ] {
            let mut payload = sample(text);
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            let actual = payload["output"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["type"] == "message")
                .flat_map(|item| item["content"].as_array().unwrap())
                .filter_map(|part| part["text"].as_str())
                .collect::<String>();
            assert_eq!(actual, expected);
        }
        let native = json!({"type":"function_call","id":"native","name":"exec_command","call_id":"native_call","arguments":"not-json","status":"completed"});
        for text in [
            "The token calls> is discussed here.",
            "\" calls>\"",
            "\"｜｜DSML｜｜ calls>\"",
            "` calls>`",
            "```text\n calls>\n｜｜DSML｜｜ calls>\n```",
            "    calls>",
            "> ｜｜DSML｜｜ calls>",
        ] {
            let mut payload = sample(text);
            payload["output"]
                .as_array_mut()
                .unwrap()
                .push(native.clone());
            let original = payload.clone();
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            assert_eq!(
                payload, original,
                "literal closing fragment changed: {text:?}"
            );
        }
    }

    #[test]
    fn direct_dsml_ambiguous_native_raw_items_are_not_reserialized() {
        let wire = concat!(
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[",
            "{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\" calls>\"}]},",
            "{\"id\":\"duplicate\",\"type\":\"function_call\",\"call_id\":\"duplicate\",\"name\":\"\",\"arguments\":{},\"opaque\":123456789012345678901234567890,\"vendor\":1,\"vendor\":2},",
            "{\"id\":\"duplicate\",\"type\":\"function_call\",\"call_id\":\"duplicate\",\"name\":\"\",\"arguments\":{},\"opaque\":987654321098765432109876543210,\"vendor\":3,\"vendor\":4}",
            "]}}\n\n"
        );
        assert!(
            rewrite_v3_direct_dsml_attempt(&[wire.as_bytes().to_vec()], 0, &context())
                .unwrap()
                .is_none(),
            "ambiguous original items must keep their raw values and duplicate fields"
        );
    }

    #[test]
    fn direct_dsml_reordered_index_only_opaque_event_protects_its_message() {
        let message = message("stable_message", CLOSE);
        let native = json!({"id":"native_terminal","type":"function_call","call_id":"stable_call","name":"read_image","arguments":"{}"});
        let frames = vec![
            sse_frame(
                json!({"type":"response.output_item.added","output_index":0,"item":{"id":"native_wire","type":"function_call","call_id":"stable_call","name":"read_image","arguments":""}}),
            ),
            sse_frame(
                json!({"type":"response.output_item.added","output_index":1,"item":message.clone()}),
            ),
            sse_frame(
                json!({"type":"response.vendor.association","output_index":1,"opaque":"preserve message association"}),
            ),
            sse_frame(
                json!({"type":"response.completed","response":{"status":"completed","output":[message,native]}}),
            ),
        ];
        assert!(
            rewrite_v3_direct_dsml_attempt(&frames, 0, &context())
                .unwrap()
                .is_none(),
            "index-only opaque event lost its associated original message"
        );
    }

    #[test]
    fn direct_dsml_demonstrated_close_sequence_and_tool_prefix_are_removed() {
        let native =
            json!({"type":"function_call","name":"read_image","call_id":"keep","arguments":"{}"});
        let mut payload = sample("Before\n\n>\n>\n</｜｜DSML｜｜ calls>");
        payload["output"]
            .as_array_mut()
            .unwrap()
            .push(native.clone());
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        assert_eq!(
            joined_text(payload["output"].as_array().unwrap()),
            "Before\n\n"
        );
        assert_eq!(payload["output"].as_array().unwrap().last(), Some(&native));

        let mut payload = sample("Before\n calls><tool_call>read_image<arg_key>file_path</arg_key><arg_value>x</arg_value></tool_call>\nAfter");
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        assert_eq!(
            joined_text(payload["output"].as_array().unwrap()),
            "Before\n\nAfter"
        );
        assert!(payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "function_call"));
    }

    #[test]
    fn direct_dsml_tool_call_arg_key_value_grammar_uses_declared_types() {
        let request = json!({"tools":[
            {
                "type":"function",
                "name":"exec_command",
                "parameters":{"type":"object","properties":{
                    "cmd":{"type":"string"},
                    "max_output_tokens":{"type":"integer"},
                    "yield_time_ms":{"type":"integer"}
                }}
            },
            {
                "type":"function",
                "name":"write_stdin",
                "parameters":{"type":"object","properties":{
                    "chars":{"type":"string"},
                    "session_id":{"type":"integer"},
                    "yield_time_ms":{"type":"integer"}
                }}
            }
        ]});
        let context = dispatch_context(&request);
        let text = concat!(
            "Run it.\n",
            "<tool_call>exec_command",
            "<arg_key>cmd</arg_key><arg_value>printf 42</arg_value>",
            "</tool_call>\n",
            "<tool_call>write_stdin",
            "<arg_key>chars</arg_key><arg_value></arg_value>",
            "<arg_key>session_id</arg_key><arg_value>123456789012345678901234567890</arg_value>",
            "<arg_key>yield_time_ms</arg_key><arg_value>30000</arg_value>",
            "</tool_call>\nDone."
        );
        let mut payload = sample(text);
        normalize_v3_direct_dsml_response(&mut payload, &context).unwrap();
        let calls: Vec<_> = payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "function_call")
            .collect();
        assert_eq!(calls.len(), 2, "{payload}");
        assert_eq!(calls[0]["name"], "exec_command");
        assert_eq!(
            serde_json::from_str::<Value>(calls[0]["arguments"].as_str().unwrap()).unwrap(),
            json!({"cmd":"printf 42"})
        );
        assert_eq!(calls[1]["name"], "write_stdin");
        let write_stdin = calls[1]["arguments"].as_str().unwrap();
        assert_eq!(
            write_stdin,
            "{\"chars\":\"\",\"session_id\":123456789012345678901234567890,\"yield_time_ms\":30000}"
        );
        assert!(!payload.to_string().contains("<tool_call>"));
        assert!(!payload.to_string().contains("<arg_key>"));
    }

    #[test]
    fn direct_dsml_unharvestable_tool_call_rejects_beside_prose_and_native_sibling() {
        let native = json!({"type":"function_call","id":"native","name":"exec_command","call_id":"native_call","arguments":"not-json","status":"completed"});
        for text in [
            "Continue.\n<tool_call>exec_command<arg_key>cmd</arg_key><arg_value>printf 42</arg_value>",
        ] {
            let mut payload = sample(text);
            payload["output"].as_array_mut().unwrap().push(native.clone());
            let error = normalize_v3_direct_dsml_response(
                &mut payload,
                &dispatch_context(&json!({"tools":[{"type":"function","name":"exec_command"}]})),
            )
            .expect_err("recognized unharvestable tool_call must reject the attempt");
            assert!(matches!(
                error,
                V3DirectResponseHookFailure::UnharvestableToolMarkup
            ));
        }
    }

    #[test]
    fn direct_dsml_complete_opaque_and_unknown_calls_preserve_native_sibling() {
        let native = json!({"type":"function_call","id":"native","name":"exec_command","call_id":"native_call","arguments":"not-json","status":"completed"});
        for text in [
            "Continue.\n<tool_call>undeclared<arg_key>cmd</arg_key><arg_value>printf 42</arg_value></tool_call>",
            "Continue.\n<tool_call>exec_command<arg_key>cmd</arg_key><arg_value>printf 42</arg_value><arg_key>cmd</arg_key><arg_value>x</arg_value></tool_call>",
            "<|exec_command\">\n<cmd>a</cmd>\n<cmd>b</cmd>\n</exec_command>",
        ] {
            let mut payload = sample(text);
            payload["output"].as_array_mut().unwrap().push(native.clone());
            let original = payload.clone();
            normalize_v3_direct_dsml_response(
                &mut payload,
                &dispatch_context(&json!({"tools":[{"type":"function","name":"exec_command"}]})),
            ).expect("unknown and complete opaque calls remain business data");
            assert_eq!(payload, original);
        }
    }

    #[test]
    fn direct_dsml_tool_call_literal_counterexamples_remain_text() {
        let invocation = "<tool_call>exec_command<arg_key>cmd</arg_key><arg_value>printf 42</arg_value></tool_call>";
        let context =
            dispatch_context(&json!({"tools":[{"type":"function","name":"exec_command"}]}));
        let native = json!({"type":"function_call","id":"native","name":"exec_command","call_id":"native_call","arguments":"not-json","status":"completed"});
        for text in [
            format!("\"{invocation}\""),
            format!("`{invocation}`"),
            format!("```text\n{invocation}\n```"),
            format!("    {invocation}"),
            format!("> {invocation}"),
        ] {
            let mut payload = sample(&text);
            payload["output"]
                .as_array_mut()
                .unwrap()
                .push(native.clone());
            let original = payload.clone();
            normalize_v3_direct_dsml_response(&mut payload, &context).unwrap();
            assert_eq!(payload, original, "literal invocation changed: {text}");
        }
    }

    #[test]
    fn direct_dsml_sse_reordered_native_association_uses_stable_identity() {
        let reasoning_terminal = json!({
            "id":"reasoning_terminal",
            "type":"reasoning",
            "summary":[{"type":"summary_text","text":"keep reasoning"}]
        });
        let message_terminal = message("message_stable", CLOSE);
        let native_terminal = json!({
            "id":"fc_terminal",
            "type":"function_call",
            "call_id":"call_stable",
            "name":"exec_command",
            "arguments":"{\"cmd\":\"printf 42\"}",
            "status":"completed"
        });
        let response = json!({
            "id":"resp_reordered",
            "object":"response",
            "status":"completed",
            "output_text":CLOSE,
            "output":[
                reasoning_terminal.clone(),
                message_terminal.clone(),
                native_terminal.clone()
            ],
            "usage":{"output_tokens":3}
        });
        let opaque_number = "123456789012345678901234567890";
        let frames = vec![
            sse_frame(json!({
                "type":"response.created",
                "response":{
                    "id":"resp_reordered",
                    "status":"in_progress",
                    "output":[
                        {"id":"reasoning_wire","type":"reasoning","summary":[]},
                        {"id":"fc_wire","type":"function_call","call_id":"call_stable","name":"exec_command","arguments":"","status":"in_progress"},
                        {"id":"message_stable","type":"message","role":"assistant","content":[]}
                    ]
                }
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":0,
                "item":{"id":"reasoning_wire","type":"reasoning","summary":[]}
            })),
            sse_frame(json!({
                "type":"response.reasoning_summary_text.delta",
                "output_index":0,
                "item_id":"reasoning_wire",
                "summary_index":0,
                "delta":"retained reasoning prefix"
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":1,
                "item":{
                    "id":"fc_wire",
                    "type":"function_call",
                    "call_id":"call_stable",
                    "name":"exec_command",
                    "arguments":"",
                    "status":"in_progress",
                    "vendor_data":{"business":"native-carrier-kept"}
                }
            })),
            format!(
                "event: response.vendor.native\ndata: {{\"type\":\"response.vendor.native\",\"output_index\":1,\"item_id\":\"fc_wire\",\"call_id\":\"call_stable\",\"opaque_number\":{opaque_number}}}\n\n"
            )
            .into_bytes(),
            sse_frame(json!({
                "type":"response.function_call_arguments.delta",
                "output_index":1,
                "item_id":"fc_wire",
                "call_id":"call_stable",
                "delta":"{\"cmd\":\"printf 42\"}"
            })),
            sse_frame(json!({
                "type":"response.function_call_arguments.done",
                "output_index":1,
                "item_id":"fc_wire",
                "call_id":"call_stable",
                "arguments":"{\"cmd\":\"printf 42\"}"
            })),
            sse_frame(json!({
                "type":"response.output_item.done",
                "output_index":1,
                "item":{
                    "id":"fc_wire",
                    "type":"function_call",
                    "call_id":"call_stable",
                    "name":"exec_command",
                    "arguments":"{\"cmd\":\"printf 42\"}",
                    "status":"completed",
                    "vendor_data":{"business":"native-done-kept"}
                }
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":2,
                "item":{"id":"message_stable","type":"message","role":"assistant","content":[]}
            })),
            sse_frame(json!({
                "type":"response.output_text.delta",
                "output_index":2,
                "content_index":0,
                "item_id":"message_stable",
                "delta":CLOSE
            })),
            sse_frame(json!({
                "type":"response.output_text.done",
                "output_index":2,
                "content_index":0,
                "item_id":"message_stable",
                "text":CLOSE
            })),
            sse_frame(json!({
                "type":"response.output_item.done",
                "output_index":2,
                "item":message_terminal.clone()
            })),
            sse_frame(json!({"type":"response.completed","response":response})),
        ];
        let (rewritten, _) = rewrite_v3_direct_dsml_attempt(&frames, 0, &context())
            .unwrap()
            .expect("reordered native and message identities must be rewritten");
        let wire = String::from_utf8(rewritten.concat()).unwrap();
        assert!(!wire.contains(CLOSE), "known CLOSE leaked: {wire}");
        assert!(wire.contains("native-carrier-kept"), "{wire}");
        assert!(wire.contains("native-done-kept"), "{wire}");
        assert!(
            wire.contains(&format!("\"opaque_number\":{opaque_number}")),
            "opaque raw number changed: {wire}"
        );
        let events = sse_events(&rewritten);
        let terminal = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert_eq!(
            terminal["response"]["output"],
            json!([reasoning_terminal, native_terminal])
        );
        let native_added: Vec<_> = events
            .iter()
            .filter(|event| {
                event["type"] == "response.output_item.added"
                    && event["item"]["type"] == "function_call"
            })
            .collect();
        assert_eq!(native_added.len(), 1, "{wire}");
        assert_eq!(native_added[0]["output_index"], 1, "{wire}");
        assert!(events.iter().all(|event| {
            event["type"] != "response.output_text.delta"
                || !event["delta"].as_str().unwrap().contains(CLOSE)
        }));
    }

    #[test]
    fn direct_dsml_sse_reordered_expansion_shifts_native_and_snapshots() {
        let native_terminal = json!({
            "id":"fc_terminal",
            "type":"function_call",
            "call_id":"call_stable",
            "name":"exec_command",
            "arguments":"{\"cmd\":\"printf 42\"}",
            "status":"completed"
        });
        let expanded_text = format!("Before\n{}\nAfter", call("owned.png"));
        let message_terminal = message("message_stable", &expanded_text);
        let response = json!({
            "id":"resp_expand",
            "object":"response",
            "status":"completed",
            "output_text":expanded_text,
            "output":[native_terminal.clone(), message_terminal.clone()],
            "usage":{"output_tokens":4}
        });
        let frames = vec![
            sse_frame(json!({
                "type":"response.created",
                "response":{
                    "id":"resp_expand",
                    "status":"in_progress",
                    "output":[
                        {"id":"message_stable","type":"message","role":"assistant","content":[]},
                        {"id":"fc_wire","type":"function_call","call_id":"call_stable","name":"exec_command","arguments":"","status":"in_progress"}
                    ]
                }
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":0,
                "item":{"id":"message_stable","type":"message","role":"assistant","content":[]}
            })),
            sse_frame(json!({
                "type":"response.output_text.delta",
                "output_index":0,
                "content_index":0,
                "item_id":"message_stable",
                "delta":expanded_text
            })),
            sse_frame(json!({
                "type":"response.output_text.done",
                "output_index":0,
                "content_index":0,
                "item_id":"message_stable",
                "text":expanded_text
            })),
            sse_frame(json!({
                "type":"response.output_item.done",
                "output_index":0,
                "item":message_terminal
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":1,
                "item":{"id":"fc_wire","type":"function_call","call_id":"call_stable","name":"exec_command","arguments":""}
            })),
            sse_frame(json!({
                "type":"response.function_call_arguments.delta",
                "output_index":1,
                "item_id":"fc_wire",
                "call_id":"call_stable",
                "delta":"{\"cmd\":\"printf 42\"}"
            })),
            sse_frame(json!({
                "type":"response.function_call_arguments.done",
                "output_index":1,
                "item_id":"fc_wire",
                "call_id":"call_stable",
                "arguments":"{\"cmd\":\"printf 42\"}"
            })),
            sse_frame(json!({
                "type":"response.output_item.done",
                "output_index":1,
                "item":native_terminal.clone()
            })),
            sse_frame(json!({"type":"response.completed","response":response})),
        ];
        let (rewritten, _) = rewrite_v3_direct_dsml_attempt(&frames, 0, &context())
            .unwrap()
            .expect("reordered expansion must rewrite every associated carrier");
        let events = sse_events(&rewritten);
        let terminal = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert_eq!(terminal["response"]["output"][0], native_terminal);
        assert_eq!(terminal["response"]["output"][1]["type"], "message");
        assert_eq!(
            terminal["response"]["output"][1]["content"][0]["text"],
            "Before\n"
        );
        assert_eq!(terminal["response"]["output"][2]["type"], "function_call");
        assert_eq!(terminal["response"]["output"][3]["type"], "message");
        let native_added = events
            .iter()
            .find(|event| {
                event["type"] == "response.output_item.added"
                    && event["item"]["type"] == "function_call"
                    && event["item"]["call_id"] == "call_stable"
            })
            .unwrap();
        assert_eq!(native_added["output_index"], 0);
        let created = events
            .iter()
            .find(|event| event["type"] == "response.created")
            .unwrap();
        assert_eq!(created["response"]["output"][0]["call_id"], "call_stable");
        assert_eq!(created["response"]["output"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn direct_dsml_red_orphan_labels_are_removed_and_native_items_preserved() {
        let reasoning = json!({
            "id": "reasoning_keep",
            "type": "reasoning",
            "summary": [{"type":"summary_text","text":"native reasoning"}]
        });
        let native_call = json!({
            "id": "fc_keep",
            "type": "function_call",
            "call_id": "call_keep",
            "name": "read_image",
            "arguments": "{\"file_path\":\"owned.png\"}",
            "status": "completed"
        });
        let label_messages = [
            message("open_only", OPEN),
            message("close_only", CLOSE),
            message("close_residue", ">\n</｜｜DSML｜｜ calls>"),
            message("bare_marker", "<｜｜DSML｜｜>"),
        ];
        let mut output = vec![label_messages[0].clone(), reasoning.clone()];
        output.push(label_messages[1].clone());
        output.push(native_call.clone());
        output.extend(label_messages[2..].iter().cloned());
        let mut payload = json!({
            "status": "completed",
            "output_text": label_messages
                .iter()
                .map(|item| item["content"][0]["text"].as_str().unwrap())
                .collect::<String>(),
            "output": output,
            "usage": {"output_tokens": 8},
            "extension": {"keep": true}
        });

        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();

        let survivors: Vec<_> = payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] != "message")
            .cloned()
            .collect();
        assert_eq!(
            survivors,
            vec![reasoning, native_call],
            "orphan labels changed native reasoning or native tool items: {payload}"
        );
        assert!(
            payload["output"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["type"] != "message"),
            "text-only orphan labels must leave zero output messages: {payload}"
        );
        assert_eq!(payload["output_text"], "");
        assert_eq!(payload["usage"]["output_tokens"], 8);
        assert_eq!(payload["extension"], json!({"keep":true}));
    }

    #[test]
    fn direct_dsml_red_ascii_labels_and_analysis_lines_are_removed_from_prose() {
        for text in [
            "<|DSML|tool_calls>",
            "<|end▁of▁analysis|>",
            "<|end_of_analysis|>",
        ] {
            let mut payload = sample(text);
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            assert!(
                payload["output"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|item| item["type"] != "message"),
                "label-only text must leave zero messages: {payload}"
            );
            assert_eq!(payload["output_text"], "");
        }
        for (name, text, expected) in [
            (
                "observed-analysis-spelling",
                "Observed.\n<|end▁of▁analysis|>\n",
                "Observed.\n",
            ),
            (
                "screenshot-analysis-spelling",
                "Earlier screenshot.\n<|end_of_analysis|>\n",
                "Earlier screenshot.\n",
            ),
        ] {
            let mut payload = sample(text);
            normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
            let message = payload["output"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["type"] == "message")
                .unwrap_or_else(|| panic!("{name}: prose must survive"));
            assert_eq!(message["content"][0]["text"], expected, "{name}");
        }
        for text in [
            "Business text.\n<|DSML|tool_calls>\n".to_owned(),
            "Continue.\n<|end▁of▁analysis|>\n<|DSML|tool_calls>\n".to_owned(),
            format!("Business text.\n{OPEN}\n"),
        ] {
            let mut payload = sample(&text);
            let error = normalize_v3_direct_dsml_response(&mut payload, &context())
                .expect_err("tool intent without a complete call must reject");
            assert!(matches!(
                error,
                V3DirectResponseHookFailure::UnharvestableToolMarkup
            ));
        }

        let native = json!({
            "id": "fc_keep",
            "type": "function_call",
            "call_id": "call_keep",
            "name": "read_image",
            "arguments": "{\"file_path\":\"owned.png\"}",
            "status": "completed"
        });
        let mut payload = sample("Business text.\n<|DSML|tool_calls>\n");
        payload["output"]
            .as_array_mut()
            .unwrap()
            .push(native.clone());
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        assert_eq!(
            payload["output"][0]["content"][0]["text"],
            "Business text.\n"
        );
        assert_eq!(payload["output"][1], native);
    }

    #[test]
    fn direct_dsml_red_screenshot_exec_command_shape_is_harvested() {
        let request = json!({"tools":[{
            "type":"function",
            "name":"exec_command",
            "parameters":{
                "type":"object",
                "properties":{
                    "cmd":{"type":"string"},
                    "max_output_tokens":{"type":"integer"},
                    "yield_time_ms":{"type":"integer"}
                },
                "required":["cmd","max_output_tokens","yield_time_ms"]
            }
        }]});
        let text = "Continue.\n<|DSML|tool_calls>\n<|exec_command\">\n<cmd>printf 42</cmd>\n<max_output_tokens>4000</max_output_tokens>\n<yield_time_ms>30000</yield_time_ms>\n</exec_command>\n_command>";
        let mut payload = sample(text);
        payload["finish_reason"] = "stop".into();

        normalize_v3_direct_dsml_response(&mut payload, &dispatch_context(&request)).unwrap();

        let call = payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "function_call")
            .unwrap_or_else(|| {
                panic!("safe screenshot shape must become a native call: {payload}")
            });
        assert_eq!(call["name"], "exec_command");
        assert_eq!(
            serde_json::from_str::<Value>(call["arguments"].as_str().unwrap()).unwrap(),
            json!({
                "cmd":"printf 42",
                "max_output_tokens":4000,
                "yield_time_ms":30000
            })
        );
        let prose = payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "message")
            .and_then(|item| item["content"][0]["text"].as_str());
        assert_eq!(prose, Some("Continue.\n"));
        let serialized = payload.to_string();
        for residue in [
            "<|DSML|tool_calls>",
            "<|exec_command\">",
            "<cmd>",
            "</cmd>",
            "<max_output_tokens>",
            "<yield_time_ms>",
            "</exec_command>",
            "_command>",
        ] {
            assert!(
                !serialized.contains(residue),
                "harvested screenshot residue {residue:?} leaked: {payload}"
            );
        }
        assert_eq!(
            payload["finish_reason"], "tool_calls",
            "an explicit stop terminal must follow the harvested call"
        );
    }

    #[test]
    fn direct_dsml_only_declared_incomplete_alternate_rejects_attempt() {
        let context =
            dispatch_context(&json!({"tools":[{"type":"function","name":"exec_command"}]}));
        let mut unknown = sample("Continue.\n<|undeclared_tool\">");
        let original = unknown.clone();
        normalize_v3_direct_dsml_response(&mut unknown, &context).unwrap();
        assert_eq!(unknown, original, "unknown opener remains business text");
        for text in [
            "Continue.\n<|exec_command\">".to_owned(),
            "Continue.\n<|exec_command\">\n<cmd>printf 42</cmd>".to_owned(),
        ] {
            let mut payload = sample(&text);
            let error = normalize_v3_direct_dsml_response(&mut payload, &context)
                .expect_err("an unharvestable alternate invocation must reject");
            assert!(matches!(
                error,
                V3DirectResponseHookFailure::UnharvestableToolMarkup
            ));
        }
    }

    #[test]
    fn direct_dsml_harvest_finish_reason_rewrites_stop_to_tool_calls() {
        let request = json!({"tools":[{"type":"function","name":"exec_command","parameters":{"type":"object","properties":{"cmd":{"type":"string"},"n":{"type":"integer"}}}}]});
        let context = dispatch_context(&request);
        let text = "Done.\n<|exec_command\">\n<cmd>printf 42</cmd>\n<n>123456789012345678901234567890</n>\n</exec_command>";

        let mut json_payload = sample(text);
        json_payload["finish_reason"] = "stop".into();
        normalize_v3_direct_dsml_response(&mut json_payload, &context).unwrap();
        assert_eq!(json_payload["finish_reason"], "tool_calls");
        let arguments = function_call(&json_payload)["arguments"].as_str().unwrap();
        assert!(
            arguments.contains("123456789012345678901234567890"),
            "numeric argument changed: {arguments}"
        );

        let mut response = sample(text);
        response["finish_reason"] = "stop".into();
        let frames = vec![
            sse_frame(json!({
                "type":"response.created",
                "response":{"id":"resp_finish","status":"in_progress","output":[]}
            })),
            sse_frame(json!({"type":"response.completed","response":response})),
        ];
        let (rewritten, _) = rewrite_v3_direct_dsml_attempt(&frames, 0, &context)
            .unwrap()
            .expect("complete alternate harvest must rewrite the SSE terminal");
        let terminal = sse_events(&rewritten)
            .into_iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert!(
            terminal["response"]["output"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["type"] == "function_call"),
            "{terminal}"
        );
        assert_eq!(terminal["response"]["finish_reason"], "tool_calls");
    }

    #[test]
    fn direct_dsml_red_sse_deletion_before_native_item_keeps_index_and_terminal() {
        let residue = ">\n</｜｜DSML｜｜ calls>";
        let native = json!({
            "id": "fc_keep",
            "type": "function_call",
            "call_id": "call_keep",
            "name": "read_image",
            "arguments": "{\"file_path\":\"owned.png\"}",
            "status": "completed"
        });
        let residue_message = message("message_remove", residue);
        let response = json!({
            "id": "resp_residue",
            "object": "response",
            "status": "completed",
            "output_text": residue,
            "output": [residue_message.clone(), native.clone()],
            "usage": {"output_tokens": 2}
        });
        let frames = vec![
            sse_frame(json!({
                "type":"response.created",
                "response":{"id":"resp_residue","status":"in_progress","output":[
                    residue_message.clone(),
                    native.clone()
                ]}
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":0,
                "item":{"id":"message_remove","type":"message","role":"assistant","content":[]}
            })),
            sse_frame(json!({
                "type":"response.content_part.added",
                "output_index":0,
                "item_id":"message_remove",
                "content_index":0,
                "part":{"type":"output_text","text":"","annotations":[]}
            })),
            sse_frame(json!({
                "type":"response.output_text.delta",
                "output_index":0,
                "item_id":"message_remove",
                "content_index":0,
                "delta":residue
            })),
            sse_frame(json!({
                "type":"response.output_text.done",
                "output_index":0,
                "item_id":"message_remove",
                "content_index":0,
                "text":residue
            })),
            sse_frame(json!({
                "type":"response.content_part.done",
                "output_index":0,
                "item_id":"message_remove",
                "content_index":0,
                "part":residue_message["content"][0]
            })),
            sse_frame(json!({
                "type":"response.output_item.done",
                "output_index":0,
                "item":residue_message
            })),
            sse_frame(json!({
                "type":"response.output_item.added",
                "output_index":1,
                "item":{"id":"fc_keep","type":"function_call","call_id":"call_keep","name":"read_image","arguments":""}
            })),
            sse_frame(json!({
                "type":"response.function_call_arguments.delta",
                "output_index":1,
                "item_id":"fc_keep",
                "call_id":"call_keep",
                "delta":native["arguments"]
            })),
            sse_frame(json!({
                "type":"response.function_call_arguments.done",
                "output_index":1,
                "item_id":"fc_keep",
                "call_id":"call_keep",
                "arguments":native["arguments"]
            })),
            sse_frame(json!({
                "type":"response.output_item.done",
                "output_index":1,
                "item":native.clone()
            })),
            sse_frame(json!({"type":"response.completed","response":response})),
        ];

        let (rewritten, _) = rewrite_v3_direct_dsml_attempt(&frames, 0, &context())
            .unwrap()
            .expect("deletion-only SSE normalization must preserve the surviving native item");
        let wire = String::from_utf8(rewritten.concat()).unwrap();
        assert!(!wire.contains("DSML"), "deleted SSE residue leaked: {wire}");
        let events = sse_events(&rewritten);
        assert!(
            events.iter().any(|event| {
                event["type"] == "response.output_item.added"
                    && event["item"]["type"] == "function_call"
                    && event["output_index"] == 0
            }),
            "native item was not shifted into index zero: {wire}"
        );
        let terminal = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert_eq!(terminal["response"]["output"], json!([native]));
        assert_eq!(terminal["response"]["output_text"], "");
        for snapshot in events.iter().filter(|event| {
            matches!(
                event["type"].as_str(),
                Some("response.created" | "response.in_progress" | "response.queued")
            )
        }) {
            assert_eq!(snapshot["response"]["output"], json!([native]));
        }
    }

    #[test]
    fn direct_dsml_red_inline_and_code_marker_counterexamples_remain_text() {
        let text = "Inline <|DSML|tool_calls> mention.\n`<|end▁of▁analysis|>`\n```text\n<｜｜DSML｜｜>\n<|end_of_analysis|>\n```\n> </｜｜DSML｜｜ calls>";
        let mut payload = sample(text);
        let original = payload.clone();
        normalize_v3_direct_dsml_response(&mut payload, &dispatch_context(&json!({"tools":[]})))
            .unwrap();
        assert_eq!(
            payload, original,
            "inline and code marker counterexamples must remain text"
        );
    }

    #[test]
    fn direct_dsml_nested_namespace_declared_identity_dispatches() {
        let request = json!({"tools":[{"type":"namespace","name":"mcp__mcpx","tools":[
            {"type":"namespace","name":"workspace","tools":[
                {"type":"function","name":"read","parameters":{"type":"object"}}
            ]}
        ]}]});
        let text = call("note.md").replace("name=\"read_image\"", "name=\"read\"");
        let mut payload = sample(&text);
        let context = dispatch_context(&request);
        normalize_v3_direct_dsml_response(&mut payload, &context).unwrap();
        let call_item = function_call(&payload);
        assert_eq!(call_item["namespace"], "mcp__mcpx.workspace");
        assert_eq!(call_item["name"], "read");
        assert_eq!(
            serde_json::from_str::<Value>(call_item["arguments"].as_str().unwrap()).unwrap(),
            json!({"file_path":"note.md"})
        );
    }

    #[test]
    fn direct_dsml_discovered_declaration_channels_dispatch() {
        let discovered = json!([
            {"type":"namespace","name":"search_ns","tools":[
                {"type":"function","name":"found","parameters":{"type":"object"}}
            ]}
        ]);
        for request in [
            json!({"tools":[{"type":"function","name":"read_image"}],"input":[
                {"type":"additional_tools","tools":discovered.clone()}
            ]}),
            json!({"tools":[{"type":"function","name":"read_image"}],"input":[
                {"type":"tool_search_output","call_id":"discovery_1","tools":discovered.clone()}
            ]}),
            json!({"tools":[{"type":"function","name":"read_image"}],"messages":[
                {
                    "role":"tool",
                    "content":discovered.to_string(),
                    "routecodex_chat_extension":{"responses_tool_output_type":"tool_search_output"}
                }
            ]}),
        ] {
            let text = call("found.txt").replace("name=\"read_image\"", "name=\"found\"");
            let mut payload = sample(&text);
            let context = dispatch_context(&request);
            normalize_v3_direct_dsml_response(&mut payload, &context).unwrap();
            let call_item = function_call(&payload);
            assert_eq!(call_item["namespace"], "search_ns");
            assert_eq!(call_item["name"], "found");
            assert_eq!(
                serde_json::from_str::<Value>(call_item["arguments"].as_str().unwrap()).unwrap(),
                json!({"file_path":"found.txt"})
            );
        }
    }

    #[test]
    fn direct_dsml_custom_kind_is_not_misreported_as_a_function_call() {
        let request = json!({"tools":[{"type":"custom","name":"shell"}]});
        let text = call("x").replace("name=\"read_image\"", "name=\"shell\"");
        let mut payload = sample(&text);
        let original = payload.clone();
        normalize_v3_direct_dsml_response(&mut payload, &dispatch_context(&request)).unwrap();
        assert_eq!(payload, original);
    }

    #[test]
    fn direct_dsml_keeps_large_json_numbers_without_float_rounding() {
        let number = "123456789012345678901234567890";
        let text = call(number).replace("string=\"true\"", "string=\"false\"");
        let mut payload = sample(&text);
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        let arguments = payload["output"][0]["arguments"]
            .as_str()
            .expect("native tool call");
        assert!(arguments.contains(number), "number changed: {arguments}");
    }

    #[test]
    fn direct_dsml_opaque_output_text_is_not_assumed_to_be_an_aggregate() {
        let mut payload = sample(&call("x"));
        payload["output_text"] = "provider-specific supplemental text".into();
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        assert_eq!(payload["output"][0]["type"], "function_call");
        assert_eq!(
            payload["output_text"],
            "provider-specific supplemental text"
        );
    }

    #[test]
    fn direct_dsml_opaque_sse_numbers_and_transport_fields_survive() {
        let number = "123456789012345678901234567890";
        let body = sample(&call("x")).to_string();
        let body = format!("{{\"opaque_number\":{number},{}", &body[1..]);
        let wire = format!("event: response.completed\nid: provider-terminal\nretry: 25\n: keep this comment\ndata: {{\"type\":\"response.completed\",\"response\":{body},\"opaque_event\":{number}}}\n\n");
        let added = "event: response.output_item.added\nid: original-added\n: original added comment\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n";
        let (frames, _) = rewrite_v3_direct_dsml_attempt(
            &[added.as_bytes().to_vec(), wire.into_bytes()],
            0,
            &context(),
        )
        .unwrap()
        .unwrap();
        let wire = String::from_utf8(frames.concat()).unwrap();
        assert!(
            wire.contains(&format!("\"opaque_number\":{number}")),
            "response extension changed: {wire}"
        );
        assert!(
            wire.contains(&format!("\"opaque_event\":{number}")),
            "event extension changed: {wire}"
        );
        assert!(wire.contains("id: provider-terminal"), "SSE id was lost");
        assert!(wire.contains("retry: 25"), "SSE retry was lost");
        assert!(wire.contains("keep this comment"), "SSE comment was lost");
        assert!(
            wire.contains("id: original-added"),
            "replaced item lost its opaque transport id"
        );
        assert!(
            wire.contains("original added comment"),
            "replaced item lost its transport comment"
        );
    }

    #[test]
    fn direct_dsml_opaque_json_frames_are_untouched() {
        for data in ["[1,2,3]", "{\"vendor\":\"opaque\"}"] {
            let opaque = format!("data: {data}\n\n");
            let terminal = format!("event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{}}}\n\n", sample(&call("x")));
            let (frames, _) = rewrite_v3_direct_dsml_attempt(
                &[opaque.as_bytes().to_vec(), terminal.into_bytes()],
                0,
                &context(),
            )
            .unwrap()
            .unwrap();
            assert!(String::from_utf8(frames.concat())
                .unwrap()
                .contains(&opaque));
        }
    }

    #[test]
    fn direct_dsml_argument_fences_do_not_change_following_envelope_scope() {
        let text = format!(
            "{}\n{}",
            call("first\n```\ninside argument"),
            call("second")
        );
        let mut payload = sample(&text);
        normalize_v3_direct_dsml_response(&mut payload, &context()).unwrap();
        let calls: Vec<_> = payload["output"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == "function_call")
            .collect();
        assert_eq!(
            calls.len(),
            2,
            "argument content contaminated lexical scope: {payload}"
        );
        assert_eq!(
            serde_json::from_str::<Value>(calls[0]["arguments"].as_str().unwrap()).unwrap(),
            json!({"file_path":"first\n```\ninside argument"})
        );
        assert_eq!(
            serde_json::from_str::<Value>(calls[1]["arguments"].as_str().unwrap()).unwrap(),
            json!({"file_path":"second"})
        );
    }

    #[test]
    fn direct_dsml_replaced_sse_carrier_event_extensions_survive() {
        let keep = "opaque-carrier-value-0123456789".repeat(24);
        let source = sample(&format!("Before\n{}\nAfter", call("x")));
        let data = |event: Value| -> String {
            let mut event = event;
            event["vendor_data"] = json!({"business":"kept","raw":keep});
            format!(
                "event: {}\ndata: {}\n\n",
                event["type"].as_str().unwrap(),
                event
            )
        };
        let frames = vec![
            data(json!({"type":"response.output_item.added","output_index":0,"item":{"id":"m","type":"message","role":"assistant","content":[]}})).into_bytes(),
            data(json!({"type":"response.content_part.added","output_index":0,"item_id":"m","content_index":0,"part":{"type":"output_text","text":""}})).into_bytes(),
            data(json!({"type":"response.output_text.delta","output_index":0,"item_id":"m","content_index":0,"delta":"Before\n"})).into_bytes(),
            data(json!({"type":"response.output_text.done","output_index":0,"item_id":"m","content_index":0,"text":"Before\n"})).into_bytes(),
            data(json!({"type":"response.content_part.done","output_index":0,"item_id":"m","content_index":0,"part":{"type":"output_text","text":"Before\n","annotations":[]}})).into_bytes(),
            data(json!({"type":"response.output_item.done","output_index":0,"item":{"id":"m","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Before\n<｜｜DSML｜｜ calls><｜｜DSML｜｜ invoke name=\"read_image\"><｜｜DSML｜｜ parameter name=\"file_path\" string=\"true\">x</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke></｜｜DSML｜｜ calls>\nAfter","annotations":[]}]}})).into_bytes(),
            data(json!({"type":"response.completed","response":source})).into_bytes(),
        ];
        // An event-level extension has no defined association with the
        // synthesized tool events, so the complete attempt keeps provider text.
        let output = rewrite_v3_direct_dsml_attempt(&frames, 0, &context())
            .unwrap()
            .map(|(frames, _)| frames)
            .unwrap_or_else(|| frames.clone());
        let wire = String::from_utf8(output.concat()).unwrap();
        assert_eq!(
            wire.matches("\"vendor_data\"").count(),
            frames.len(),
            "an event-level extension was dropped: {wire}"
        );
        let terminal = wire
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert_eq!(terminal["response"]["output"][0]["type"], "message");
        assert!(terminal["response"]["output"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(OPEN));
    }

    #[test]
    fn direct_dsml_flushed_prefix_is_preserved_and_harvest_continues() {
        // A provider that streams bare text deltas (no item/part added frames)
        // and commits before the markup arrives. The flushed delta must stay
        // byte-identical, the harvested item must not repeat it, and the
        // terminal must keep the full planned output.
        let full = format!("Before\n{}\nAfter", call("x"));
        let rest = full.strip_prefix("Before\n").unwrap().to_owned();
        let frames = vec![
            format!(
                "data: {}\n\n",
                json!({"type":"response.output_text.delta","output_index":0,"item_id":"m","content_index":0,"delta":"Before\n"})
            )
            .into_bytes(),
            format!(
                "data: {}\n\n",
                json!({"type":"response.output_text.delta","output_index":0,"item_id":"m","content_index":0,"delta":rest})
            )
            .into_bytes(),
            format!(
                "data: {}\n\n",
                json!({"type":"response.output_text.done","output_index":0,"item_id":"m","content_index":0,"text":full})
            )
            .into_bytes(),
            format!(
                "data: {}\n\n",
                json!({"type":"response.completed","response":sample(&full)})
            )
            .into_bytes(),
        ];
        let (output, _) = rewrite_v3_direct_dsml_attempt(&frames, 1, &context())
            .unwrap()
            .unwrap();
        assert_eq!(
            output[0], frames[0],
            "the already-flushed frame was rewritten"
        );
        let events: Vec<Value> = output
            .iter()
            .skip(1)
            .filter_map(|frame| {
                String::from_utf8_lossy(frame)
                    .lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .and_then(|data| serde_json::from_str(data).ok())
            })
            .collect();
        assert!(
            !events
                .iter()
                .any(|event| event["type"] == "response.output_text.delta"
                    && event["item_id"] == "m"),
            "the flushed text was re-emitted: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event["type"] == "response.output_item.added"
                    && event["item"]["id"] == "m"),
            "the continuation re-added the delivered item: {events:?}"
        );
        let terminal = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .expect("terminal event");
        let terminal_output = terminal["response"]["output"].as_array().unwrap();
        assert_eq!(terminal_output.len(), 3, "{terminal}");
        assert_eq!(terminal_output[0]["type"], "message");
        assert_eq!(terminal_output[0]["content"][0]["text"], "Before\n");
        assert_eq!(terminal_output[1]["type"], "function_call");
        assert_eq!(terminal_output[1]["name"], "read_image");
        assert_eq!(terminal_output[2]["type"], "message");
        assert_eq!(terminal_output[2]["content"][0]["text"], "\nAfter");
        let wire = String::from_utf8(output.concat()).unwrap();
        assert!(!wire.contains(OPEN), "harvest markup leaked: {wire}");
        assert!(!wire.contains(END_INVOKE), "harvest markup leaked: {wire}");
    }

    #[test]
    fn direct_dsml_snapshot_extensions_keep_original_association() {
        for (kind, field, snapshot) in [
            (
                "response.output_item.added",
                "item",
                json!({"id":"m","type":"message","role":"assistant","content":[],"vendor_data":{"business":"snapshot-kept"}}),
            ),
            (
                "response.content_part.added",
                "part",
                json!({"type":"output_text","text":"","vendor_data":{"business":"snapshot-kept"}}),
            ),
        ] {
            let mut event = json!({"type":kind,"output_index":0});
            event[field] = snapshot;
            let frames = vec![
                format!("data: {event}\n\n").into_bytes(),
                format!(
                    "data: {}\n\n",
                    json!({"type":"response.completed","response":sample(&call("x"))})
                )
                .into_bytes(),
            ];
            let output = rewrite_v3_direct_dsml_attempt(&frames, 0, &context())
                .unwrap()
                .map(|(frames, _)| frames)
                .unwrap_or_else(|| frames.clone());
            let wire = String::from_utf8(output.concat()).unwrap();
            assert!(
                wire.contains("snapshot-kept"),
                "{kind} lost its opaque snapshot field"
            );
            assert!(
                wire.contains(OPEN),
                "{kind} changed an unrepresentable association"
            );
        }
    }

    #[test]
    fn direct_dsml_all_exact_attempt_aliases_dispatch() {
        let request = json!({"tools":[{"type":"namespace","name":"workspace","tools":[{"type":"function","name":"read_image","parameters":{"type":"object"}}]}]});
        let inverse = HashMap::from([
            (
                "provider_alias_a".into(),
                ("workspace".into(), "read_image".into()),
            ),
            (
                "provider_alias_b".into(),
                ("workspace".into(), "read_image".into()),
            ),
        ]);
        let context = V3DirectDsmlContext::from_request(&request, &inverse);
        for name in ["provider_alias_a", "provider_alias_b"] {
            let text = call("x").replacen("name=\"read_image\"", &format!("name=\"{name}\""), 1);
            let mut payload = sample(&text);
            normalize_v3_direct_dsml_response(&mut payload, &context).unwrap();
            assert_eq!(
                payload["output"][0]["type"], "function_call",
                "exact attempt binding {name} was lost"
            );
            assert_eq!(payload["output"][0]["namespace"], "workspace");
            assert_eq!(payload["output"][0]["name"], "read_image");
        }
    }
}
