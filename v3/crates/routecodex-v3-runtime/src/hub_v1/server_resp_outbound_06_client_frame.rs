use super::V3ResponsesRelayClientStream;
use crate::operation_runner::response::ResponseStage;
use routecodex_v3_sse::{
    build_v3_sse_transport_in_02_from_fields,
    build_v3_sse_transport_in_03_from_v3_sse_transport_in_02,
    build_v3_sse_transport_out_04_from_v3_sse_transport_in_03, SseField,
    SseTransportIn03ValidatedFrameStream,
};
use serde_json::Value;

const OPERATOR_NAME: &str = "routecodex.v3.operation.frame_committed_client_response";

crate::operation_runner::define_graph_callback_operator!(
    FrameCommittedClientResponseJsonOperator,
    OPERATOR_NAME
);

pub(crate) fn execute_v3_operation_runner_response_frame_committed_client_sse<F>(
    client_semantic_response: Value,
    frame_sse_fn: F,
) -> Result<(Value, V3ResponsesRelayClientStream), String>
where
    F: FnOnce(Value) -> Result<(Value, V3ResponsesRelayClientStream), String>
        + Send
        + Sync
        + 'static,
{
    ResponseStage::Frame.run(client_semantic_response, frame_sse_fn, |error| error)
}

/// 用 `routecodex-v3-sse` 的单一字段编码器产出单 `data` 帧字节。
///
/// `NamedSeparated` 复刻 Hub 既有 wire 形态（冒号后恒写一个空格），
/// 因此 `data: [DONE]\n\n` / `data: {payload}\n\n` 逐字节不变。
fn encode_single_data_frame(value: &str) -> Vec<u8> {
    let decoded = build_v3_sse_transport_in_02_from_fields(vec![SseField::NamedSeparated {
        name: "data".to_owned(),
        value: value.to_owned(),
    }])
    .expect("a synthetic single NamedSeparated data field is always a valid SSE frame");
    let validated = build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(decoded)
        .expect("a synthetic single NamedSeparated data field always validates");
    build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(&validated).into_bytes()
}

impl FrameCommittedClientResponseJsonOperator<fn(Value) -> Result<Value, String>> {
    /// OpenAI Chat / Direct 客户端协议 `[DONE]` 终帧字节的唯一真源。
    ///
    /// 所有需要向客户端补发 SSE `[DONE]` 终结帧的路径（OpenAI Chat relay、
    /// Direct chat relay）都必须通过本关联函数取字节，禁止再手写该帧字面量。
    /// 字节由 `routecodex-v3-sse` 的单一字段编码器产出。
    pub(crate) fn seal_done_sentinel() -> Vec<u8> {
        encode_single_data_frame("[DONE]")
    }

    pub(crate) fn encode_sse_data(payload: &Value) -> Vec<u8> {
        encode_single_data_frame(&payload.to_string())
    }

    pub(crate) fn encode_sse_event(
        frame: &SseTransportIn03ValidatedFrameStream,
        payload: &Value,
    ) -> Result<Vec<u8>, String> {
        let mut fields = Vec::with_capacity(frame.frame().fields().len());
        let mut written = false;
        for field in frame.frame().fields() {
            if matches!(field, SseField::Named { name, .. } if name == "data") {
                if !written {
                    fields.push(SseField::Named {
                        name: "data".into(),
                        value: payload.to_string(),
                    });
                    written = true;
                }
            } else {
                fields.push(field.clone());
            }
        }
        let decoded =
            build_v3_sse_transport_in_02_from_fields(fields).map_err(|error| error.to_string())?;
        let validated = build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(decoded)
            .map_err(|error| error.to_string())?;
        Ok(build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(&validated).into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use serde_json::json;

    async fn collect_response_frames(response: Value) -> Vec<Value> {
        let stream =
            super::super::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(
                response,
            )
            .expect("valid Responses input must produce a committed stream");
        stream
            .map(|frame| {
                let text = String::from_utf8(frame.to_vec()).expect("SSE frame must be UTF-8");
                let data = text
                    .lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .expect("SSE frame must carry a data line");
                serde_json::from_str(data).expect("SSE data must be JSON")
            })
            .collect()
            .await
    }

    fn event<'a>(frames: &'a [Value], event_type: &str) -> &'a Value {
        frames
            .iter()
            .find(|frame| frame["type"] == event_type)
            .unwrap_or_else(|| panic!("missing {event_type} frame"))
    }

    fn assert_no_client_failure(frames: &[Value]) {
        assert!(
            frames
                .iter()
                .all(|frame| frame["type"] != "response.failed" && frame["type"] != "error"),
            "legal business terminals must not fabricate a client failure: {frames:?}"
        );
    }

    #[tokio::test]
    async fn frame_committed_client_response_completed_preserves_usage_and_opaque_fields() {
        let frames = collect_response_frames(json!({
            "id": "resp_completed_frame",
            "status": "completed",
            "opaque_provider_field": {"keep": [null, true]},
            "output": [{"type": "output_text", "text": "complete"}]
        }))
        .await;
        assert_no_client_failure(&frames);
        let terminal = event(&frames, "response.completed");
        assert_eq!(terminal["response"]["status"], "completed");
        assert_eq!(
            terminal["response"]["opaque_provider_field"]["keep"][1],
            true
        );
        assert_eq!(terminal["response"]["usage"]["input_tokens"], 0);
        assert_eq!(terminal["response"]["usage"]["output_tokens"], 0);
        assert_eq!(terminal["response"]["usage"]["total_tokens"], 0);
        assert_eq!(
            frames.last().map(|frame| frame["type"].clone()),
            Some(json!("response.completed"))
        );
    }

    #[tokio::test]
    async fn frame_committed_client_response_content_filter_is_legal_incomplete() {
        let frames = collect_response_frames(json!({
            "id": "resp_content_filter_frame",
            "status": "incomplete",
            "incomplete_details": {"reason": "content_filter"},
            "usage": {"input_tokens": 2, "output_tokens": 1},
            "output": []
        }))
        .await;
        assert_no_client_failure(&frames);
        let terminal = event(&frames, "response.incomplete");
        assert_eq!(terminal["response"]["status"], "incomplete");
        assert_eq!(
            terminal["response"]["incomplete_details"]["reason"],
            "content_filter"
        );
        assert_eq!(terminal["response"]["usage"]["input_tokens"], 2);
        assert_eq!(terminal["response"]["usage"]["output_tokens"], 1);
        assert_eq!(terminal["response"]["usage"]["total_tokens"], 3);
        assert_eq!(
            frames.last().map(|frame| frame["type"].clone()),
            Some(json!("response.incomplete"))
        );
    }

    #[tokio::test]
    async fn frame_committed_client_response_preserves_paired_invalid_tool_arguments() {
        let arguments = json!({"command": ["not", "valid"], "nested": {"keep": null}});
        let frames = collect_response_frames(json!({
            "id": "resp_invalid_tool_frame",
            "status": "completed",
            "output": [
                {
                    "type": "function_call",
                    "id": "fc_invalid",
                    "call_id": "call_invalid",
                    "name": "shell",
                    "arguments": arguments
                },
                {
                    "type": "function_call_output",
                    "call_id": "call_invalid",
                    "output": {"observed": "invalid arguments"}
                }
            ]
        }))
        .await;
        assert_no_client_failure(&frames);
        let progress = event(&frames, "response.function_call_arguments.done");
        let progress_arguments: Value = serde_json::from_str(
            progress["arguments"]
                .as_str()
                .expect("function-call progress arguments must be a string"),
        )
        .expect("structured arguments must serialize as complete JSON");
        assert_eq!(progress_arguments, arguments);
        assert_eq!(progress["call_id"], "call_invalid");

        let terminal = event(&frames, "response.completed");
        assert_eq!(terminal["response"]["output"][0]["arguments"], arguments);
        assert_eq!(terminal["response"]["output"][0]["call_id"], "call_invalid");
        assert_eq!(terminal["response"]["output"][1]["call_id"], "call_invalid");
        assert_eq!(
            terminal["response"]["output"][1]["output"]["observed"],
            "invalid arguments"
        );
    }

    #[tokio::test]
    async fn frame_committed_client_response_reports_framing_failure() {
        let error =
            super::super::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(
                json!({
                    "id": "resp_missing_call_id",
                    "status": "completed",
                    "output": [{
                        "type": "function_call",
                        "name": "shell",
                        "arguments": {"command": "pwd"}
                    }]
                }),
            )
            .expect_err("a function call without call_id cannot be framed");
        assert!(error.contains("missing call_id"), "{error}");
    }

    /// Hub 客户端帧的字节金标准：改后必须与改前的 `b"data: [DONE]\n\n"`
    /// 和 `format!("data: {payload}\n\n")` 逐字节相同。
    #[test]
    fn hub_client_frames_are_encoded_by_the_shared_sse_encoder() {
        assert_eq!(
            FrameCommittedClientResponseJsonOperator::seal_done_sentinel(),
            b"data: [DONE]\n\n".to_vec()
        );
        assert_eq!(
            FrameCommittedClientResponseJsonOperator::encode_sse_data(&json!({"a":1})),
            b"data: {\"a\":1}\n\n".to_vec()
        );
        assert_eq!(
            FrameCommittedClientResponseJsonOperator::encode_sse_data(&json!("x")),
            b"data: \"x\"\n\n".to_vec()
        );
        assert_eq!(
            FrameCommittedClientResponseJsonOperator::encode_sse_data(&json!({})),
            b"data: {}\n\n".to_vec()
        );
    }

    /// event 帧同样必须与改前 `format!("event: {e}\ndata: {d}\n\n")` 逐字节相同。
    #[test]
    fn hub_client_event_frames_keep_their_existing_bytes() {
        let payload = json!({"type":"response.completed"});
        let frame = build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(
            build_v3_sse_transport_in_02_from_fields(vec![
                SseField::Named {
                    name: "event".into(),
                    value: "response.completed".into(),
                },
                SseField::Named {
                    name: "data".into(),
                    value: String::new(),
                },
            ])
            .expect("synthetic event frame fields must build"),
        )
        .expect("synthetic event frame fields must validate");
        assert_eq!(
            FrameCommittedClientResponseJsonOperator::encode_sse_event(&frame, &payload)
                .expect("event frame must encode"),
            format!("event: response.completed\ndata: {payload}\n\n").into_bytes()
        );
    }
}
