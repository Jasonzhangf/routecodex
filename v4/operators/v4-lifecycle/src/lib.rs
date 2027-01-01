// @chip:circuit-pure
//! RouteCodex V4 supervisor and handoff lease domain owner crate (M3).
//!
//! Exports the pure `routecodex.v4.lifecycle.step` circuit alongside the
//! single-writer supervisor process and atomic state-file shell.

pub mod step_circuit;
pub mod supervisor;

pub use step_circuit::{
    v4_lifecycle_step_circuit, LifecycleStepInput, LifecycleStepOutput, RestartGateDecision,
    V4LifecycleStepColdPolicy, DEFAULT_LIFECYCLE_STEP_POLICY, LIFECYCLE_GATE_PLA,
};
pub use supervisor::{
    is_pid_alive, query_status, read_state, request_restart, request_stop, run_supervisor_loop,
    run_supervisor_loop_multi, spawn_detached_supervisor, state_file_path,
    wait_for_generation_health, write_state_atomic, ListenerEndpoint, SupervisorStateRecord,
};
pub use v4_ontology::states::{
    HandoffLeaseAction, HandoffLeaseEvent, HandoffLeaseState, ServerSupervisorAction,
    ServerSupervisorEvent, ServerSupervisorState, HANDOFF_LEASE_TRANSITIONS,
    SERVER_SUPERVISOR_TRANSITIONS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use std::path::PathBuf;

    fn run_step(input: LifecycleStepInput) -> Result<LifecycleStepOutput, String> {
        v4_lifecycle_step_circuit()
            .run(&DEFAULT_LIFECYCLE_STEP_POLICY, input)
            .and_then(|inner| inner)
    }

    #[test]
    fn serving_restart_drain_serving_increments_generation() {
        let s1 = run_step(LifecycleStepInput {
            supervisor_state: ServerSupervisorState::Serving,
            event: ServerSupervisorEvent::RequestRestart,
            generation: 1,
            has_healthy_child: true,
        })
        .expect("restart step ok");
        assert_eq!(s1.next_state, ServerSupervisorState::Restarting);
        assert_eq!(s1.action, ServerSupervisorAction::SwapChild);
        assert_eq!(s1.next_generation, 2);
        assert_eq!(s1.lease_event, HandoffLeaseEvent::Checkpoint);

        let s2 = run_step(LifecycleStepInput {
            supervisor_state: s1.next_state,
            event: ServerSupervisorEvent::BeginDrain,
            generation: s1.next_generation,
            has_healthy_child: true,
        })
        .expect("drain step ok");
        assert_eq!(s2.next_state, ServerSupervisorState::Draining);
        assert_eq!(s2.action, ServerSupervisorAction::DrainInFlight);
        assert_eq!(s2.next_generation, 2);
        assert_eq!(s2.lease_event, HandoffLeaseEvent::Detach);

        let s3 = run_step(LifecycleStepInput {
            supervisor_state: s2.next_state,
            event: ServerSupervisorEvent::DrainComplete,
            generation: s2.next_generation,
            has_healthy_child: true,
        })
        .expect("complete step ok");
        assert_eq!(s3.next_state, ServerSupervisorState::Serving);
        assert_eq!(s3.action, ServerSupervisorAction::ServeTraffic);
        assert_eq!(s3.next_generation, 2);
        assert_eq!(s3.lease_event, HandoffLeaseEvent::Resume);
    }

    #[test]
    fn restart_without_healthy_child_keeps_generation() {
        let out = run_step(LifecycleStepInput {
            supervisor_state: ServerSupervisorState::Serving,
            event: ServerSupervisorEvent::RequestRestart,
            generation: 7,
            has_healthy_child: false,
        })
        .expect("step ok");
        assert_eq!(out.next_state, ServerSupervisorState::Restarting);
        assert_eq!(out.next_generation, 7);
    }

    #[test]
    fn illegal_supervisor_transition_is_rejected() {
        let err = run_step(LifecycleStepInput {
            supervisor_state: ServerSupervisorState::Stopped,
            event: ServerSupervisorEvent::RequestRestart,
            generation: 1,
            has_healthy_child: true,
        })
        .expect_err("illegal transition must fail");
        assert_eq!(err, "FSM_TRANSITION_NO_MATCH");
    }

    #[test]
    fn supervisor_state_atomic_roundtrip_and_query_status() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build-control/temp")
            .join(format!("v4-lifecycle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = SupervisorStateRecord {
            supervisor_pid: std::process::id(),
            child_pid: u32::MAX,
            generation: 3,
            bind: "127.0.0.1".to_string(),
            port: 14444,
            listeners: vec![ListenerEndpoint {
                server_id: "main".to_string(),
                bind: "127.0.0.1".to_string(),
                port: 14444,
            }],
            config_path: "/example/config.toml".to_string(),
            state: "Serving".to_string(),
        };
        write_state_atomic(&dir, &rec).expect("atomic write ok");
        assert!(state_file_path(&dir).exists());

        let loaded = read_state(&dir).expect("read state ok");
        assert_eq!(loaded, rec);

        let status = query_status(&dir).expect("query status ok");
        assert_eq!(status["generation"], 3);
        assert_eq!(status["state"], "Serving");
        assert_eq!(status["alive"], true);
        assert_eq!(status["child_alive"], false);
        assert_eq!(status["listeners"][0]["server_id"], "main");
        assert_eq!(status["listeners"][0]["port"], 14444);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listener_endpoint_serialization_and_legacy_default() {
        let ep = ListenerEndpoint {
            server_id: "secondary".to_string(),
            bind: "0.0.0.0".to_string(),
            port: 17777,
        };
        let raw_ep = serde_json::to_string(&ep).expect("serialize endpoint");
        let parsed_ep: ListenerEndpoint =
            serde_json::from_str(&raw_ep).expect("deserialize endpoint");
        assert_eq!(parsed_ep, ep);

        let legacy_json = r#"{
            "supervisor_pid": 123,
            "child_pid": 456,
            "generation": 2,
            "bind": "127.0.0.1",
            "port": 14444,
            "config_path": "/example/config.toml",
            "state": "Serving"
        }"#;
        let legacy: SupervisorStateRecord =
            serde_json::from_str(legacy_json).expect("deserialize legacy record");
        assert!(legacy.listeners.is_empty());
        assert_eq!(legacy.bind, "127.0.0.1");
        assert_eq!(legacy.port, 14444);
    }
}
