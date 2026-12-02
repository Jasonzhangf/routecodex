use super::*;

#[tokio::test]
async fn relay_request_executes_provider_operators_before_sending_once() {
    let _home = LOCK.lock().await;
    for (protocol, responses_relay) in [("responses", true), ("openai_chat", false)] {
        let entry = Entry::start_with_protocol_and_pools_mode(
            "active_queue",
            0,
            "tail",
            protocol,
            &["A", "B"],
            None,
            responses_relay,
            FixtureOptions {
                snapshots: true,
                ..FixtureOptions::default()
            },
        )
        .await;
        let reply = entry.request("provider-operator-public").await;
        let snapshots: Value = reqwest::get(format!("{}/_routecodex/debug/snapshots", entry.base))
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let calls = entry.state.script.lock().unwrap().calls.clone();
        entry.stop().await;

        assert_eq!(text(&reply), "A");
        assert_eq!(calls.len(), 1, "{protocol}");
        assert_eq!(calls[0].0, "A");
        assert_eq!(calls[0].1["model"], "wire");
        let tools = calls[0].1["tools"].as_array().expect("provider tools");
        assert_eq!(tools.len(), 1);
        assert!(tools[0].to_string().contains("calculate"));

        let provider_nodes = [
            "adjust_provider_private_request",
            "encode_provider_wire",
            "construct_transport_request",
        ];
        let observed: Vec<_> = snapshots["snapshots"]
            .as_array()
            .expect("public snapshot list")
            .iter()
            .filter_map(|snapshot| snapshot["node_id"].as_str())
            .filter(|node| provider_nodes.contains(node))
            .collect();
        assert_eq!(observed, provider_nodes, "{protocol}: {snapshots}");
    }
}
