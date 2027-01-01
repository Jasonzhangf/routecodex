// @chip:circuit-pure
//! SESE 2-chip cross-protocol request projection circuit (Direct lossless / Relay).

use crate::chat_settle::{insert_if_present, is_non_empty_str};
use crate::proto_tables::{ExecutionMode, WireProtocol, EXECUTION_MODE_PLA};
use crate::relay_codec::relay_project;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Value};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    RequestExecutionAction, RequestExecutionEvent, RequestExecutionState,
    REQUEST_EXECUTION_TRANSITIONS,
};

/// Inbound request envelope passed into `routecodex.v4.protocol.project_request`.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestProjectInput {
    pub entry_protocol: WireProtocol,
    pub target_protocol: WireProtocol,
    pub body: Value,
    pub model: String,
}

/// Outbound wire request emitted by `routecodex.v4.protocol.project_request`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedWireRequest {
    pub mode: ExecutionMode,
    pub path: String,
    pub body: Value,
}

/// Typed cold policy owning `EXECUTION_MODE_PLA` and `RequestExecution` FSM table.
#[derive(Debug, Clone, Copy)]
pub struct V4ProtocolProjectColdPolicy {
    pub mode_pla: &'static [FlagRow<ExecutionMode, 1>],
    pub exec_transitions: &'static [TransitionRow<
        RequestExecutionState,
        RequestExecutionEvent,
        RequestExecutionAction,
    >],
}

pub const DEFAULT_PROTOCOL_PROJECT_POLICY: V4ProtocolProjectColdPolicy =
    V4ProtocolProjectColdPolicy {
        mode_pla: EXECUTION_MODE_PLA,
        exec_transitions: REQUEST_EXECUTION_TRANSITIONS,
    };

impl V4L0FlagPlaPolicy<1> for V4ProtocolProjectColdPolicy {
    type Decision = ExecutionMode;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 1>] {
        self.mode_pla
    }
}

impl
    V4L0FsmTransitionPolicy<
        RequestExecutionState,
        RequestExecutionEvent,
        RequestExecutionAction,
    > for V4ProtocolProjectColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<
        RequestExecutionState,
        RequestExecutionEvent,
        RequestExecutionAction,
    >] {
        self.exec_transitions
    }
}

fn project_direct_body(input: &RequestProjectInput) -> Value {
    let mut body = input.body.clone();
    let should_fill_model = logic::and(
        cmp::ne(input.target_protocol, WireProtocol::GeminiChat),
        is_non_empty_str(&input.model),
    );
    let _ = body.as_object_mut().map(|obj| {
        let missing = obj
            .get("model")
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        insert_if_present(
            obj,
            "model",
            mux::gate_opt(logic::and(should_fill_model, missing), json!(input.model)),
        );
    });
    body
}

fn step_decide_mode(
    cold: &V4ProtocolProjectColdPolicy,
    input: RequestProjectInput,
) -> Result<Tagged<ExecutionMode, RequestProjectInput>, String> {
    let is_same = cmp::eq(input.entry_protocol, input.target_protocol);
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: [is_same],
            payload: input,
        },
    )
}

fn step_normalize_and_project(
    cold: &V4ProtocolProjectColdPolicy,
    verdict: Tagged<ExecutionMode, RequestProjectInput>,
) -> Result<ProjectedWireRequest, String> {
    let s0 = SealedState::<RequestExecutionState>::init();
    let (_s1, _) = l0_fsm_transition(cold, s0, RequestExecutionEvent::Normalize)?;
    let input = verdict.payload;
    let stream = input
        .body
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let path = input.target_protocol.upstream_path(&input.model, stream);
    let is_direct = cmp::eq(verdict.value, ExecutionMode::Direct);
    let body = mux::mux2_lazy(
        is_direct,
        input,
        |req| Ok::<Value, String>(project_direct_body(&req)),
        |req| relay_project(req.entry_protocol, req.target_protocol, &req.body, &req.model),
    )?;
    Ok(ProjectedWireRequest {
        mode: verdict.value,
        path,
        body,
    })
}

/// Acyclic SESE 2-chip circuit projecting inbound wire requests to target protocol.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_protocol_project_request_circuit(
) -> impl CompositeChip<V4ProtocolProjectColdPolicy, RequestProjectInput, ProjectedWireRequest> {
    StaticChain::bind_chips(
        "routecodex.v4.protocol.project_request",
        "request-project-input",
        "request-project-output",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "request-project-input",
                "execution-mode-verdict",
                Effect::Pure,
                step_decide_mode,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "execution-mode-verdict",
                "request-project-output",
                Effect::Pure,
                step_normalize_and_project,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_mode_preserves_body_losslessly() {
        let inbound = json!({
            "messages": [{ "role": "user", "content": "hi" }],
            "custom_ext": { "keep": true },
            "temperature": 0.4
        });
        let proj = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::OpenAiChat,
                    target_protocol: WireProtocol::OpenAiChat,
                    body: inbound,
                    model: "m1".to_owned(),
                },
            )
            .expect("direct projection succeeds");
        assert_eq!(proj.mode, ExecutionMode::Direct);
        assert_eq!(proj.path, "/v1/chat/completions");
        assert_eq!(proj.body["custom_ext"]["keep"], true);
        assert_eq!(proj.body["model"], "m1");
    }

    #[test]
    fn relay_mode_across_all_four_protocols() {
        let to_chat = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::OpenAiResponses,
                    target_protocol: WireProtocol::OpenAiChat,
                    body: json!({
                        "instructions": "be concise",
                        "input": "hello responses",
                        "max_output_tokens": 256,
                        "tools": [{ "type": "function", "name": "lookup", "parameters": { "type": "object" } }]
                    }),
                    model: "gpt-4o".to_owned(),
                },
            )
            .expect("responses -> chat");
        assert_eq!(to_chat.mode, ExecutionMode::Relay);
        assert_eq!(to_chat.body["messages"][0]["role"], "system");
        assert_eq!(to_chat.body["messages"][0]["content"], "be concise");
        assert_eq!(to_chat.body["messages"][1]["content"], "hello responses");
        assert_eq!(to_chat.body["max_tokens"], 256);
        assert_eq!(to_chat.body["tools"][0]["function"]["name"], "lookup");

        let to_gemini = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::AnthropicMessages,
                    target_protocol: WireProtocol::GeminiChat,
                    body: json!({
                        "system": "sys prompt",
                        "messages": [{ "role": "user", "content": [{ "type": "text", "text": "hi claude" }] }],
                        "max_tokens": 128
                    }),
                    model: "gemini-2.0".to_owned(),
                },
            )
            .expect("anthropic -> gemini");
        assert_eq!(to_gemini.path, "/v1beta/models/gemini-2.0:generateContent");
        assert_eq!(to_gemini.body["systemInstruction"]["parts"][0]["text"], "sys prompt");
        assert_eq!(to_gemini.body["generationConfig"]["maxOutputTokens"], 128);

        let to_ant = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::GeminiChat,
                    target_protocol: WireProtocol::AnthropicMessages,
                    body: json!({
                        "contents": [{ "role": "user", "parts": [{ "text": "hi gemini" }] }],
                        "generationConfig": { "temperature": 0.5, "maxOutputTokens": 64 }
                    }),
                    model: "claude-3".to_owned(),
                },
            )
            .expect("gemini -> anthropic");
        assert_eq!(to_ant.path, "/v1/messages");
        assert_eq!(to_ant.body["messages"][0]["content"][0]["text"], "hi gemini");
        assert_eq!(to_ant.body["max_tokens"], 64);

        let to_resp = v4_protocol_project_request_circuit()
            .run(
                &DEFAULT_PROTOCOL_PROJECT_POLICY,
                RequestProjectInput {
                    entry_protocol: WireProtocol::OpenAiChat,
                    target_protocol: WireProtocol::OpenAiResponses,
                    body: json!({
                        "messages": [
                            { "role": "system", "content": "sys" },
                            { "role": "user", "content": "hi chat" }
                        ],
                        "stream": true
                    }),
                    model: "gpt-4.1".to_owned(),
                },
            )
            .expect("chat -> responses");
        assert_eq!(to_resp.path, "/v1/responses");
        assert_eq!(to_resp.body["instructions"], "sys");
        assert_eq!(to_resp.body["stream"], true);
    }
}
