use super::*;
use futures_util::{Stream, StreamExt};

#[tokio::test]
async fn relay_planning_timeout_keeps_the_source_and_terminates_without_a_prior_witness() {
    use crate::operation_runner::plan_execution::{
        await_v3_plan_execution_with_deadline, tests::test_manifest,
    };
    use routecodex_v3_error::{V3ExternalHttpWitness, V3ProviderTerminalDisposition};

    let manifest = test_manifest("test-provider");
    let mut control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "test")
            .unwrap();
    let before = crate::operation_runner::err01_execution_count_for_test();
    let Err(V3PlanExecutionStop::Failed(source)) = await_v3_plan_execution_with_deadline(
        std::time::Instant::now(),
        std::future::pending::<Result<(), V3PlanExecutionStop>>(),
    )
    .await
    else {
        panic!("expired planning must return the original timeout");
    };
    let prior = V3ExternalHttpWitness::new(429, vec![], b"prior provider response".to_vec());
    let (failure, _obs) = map_relay_plan_stop_to_failure::<V3GeminiRelayCodec>(
        V3PlanExecutionStop::Failed(source.clone()),
        &mut control,
        Some(&prior),
        V3HubTransportIntent::Sse,
        1,
    )
    .expect("the Relay adapter must consume the typed timeout");
    let output = V3GeminiRelayCodec::assemble_failure_output(failure, Vec::new(), Vec::new());
    assert_eq!(output.status, 598);
    assert_eq!(output.diagnostic_source, Some(source));
    assert_eq!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::NoResponse)
    );
    assert_eq!(
        crate::operation_runner::err01_execution_count_for_test() - before,
        1,
        "the adapter must not raise the deadline failure again"
    );
}

fn provider_sse_bytes<S>(source: S) -> routecodex_v3_provider_responses::V3ProviderSseStream
where
    S: Stream<Item = Result<bytes::Bytes, V3ProviderError>> + Send + 'static,
{
    Box::pin(source)
}

/// provider SSE 空流：guard 必须 fail-fast 返回 Transport 错误（进入错误链切 provider），
/// 而不是让客户端收到 200 后流立即结束的半截响应。
#[tokio::test]
async fn guard_rejects_empty_sse_stream() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        Box::pin(futures_util::stream::empty());
    let result = guard_relay_sse_first_frame(
        "req-empty",
        "provider-1",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(30_000),
        false,
    )
    .await;
    assert!(result.is_err(), "empty SSE stream must fail the guard");
}

/// provider 首帧正常：guard 必须保真重放首帧后继续 provider 流（语义不变）。
#[tokio::test]
async fn guard_accepts_first_frame_and_replays_it() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
            provider_sse_bytes(futures_util::stream::iter(vec![
                Ok(b"data: {\"type\":\"response.created\",\"response\":{}}\n\n".to_vec().into()),
                Ok(
                    b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n"
                        .to_vec().into(),
                ),
                Ok(b"data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}]}}\n\n".to_vec().into()),
            ]));
    let mut guarded = guard_relay_sse_first_frame(
        "req-ok",
        "provider-1",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(30_000),
        false,
    )
    .await
    .expect("non-empty stream must pass the guard");
    let first = guarded
        .next()
        .await
        .expect("replayed first frame")
        .expect("frame is ok");
    assert_eq!(
        first,
        b"data: {\"type\":\"response.created\",\"response\":{}}\n\n".to_vec()
    );
    let second = guarded
        .next()
        .await
        .expect("provider stream continues")
        .expect("frame is ok");
    assert_eq!(
        second,
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n".to_vec()
    );
    assert!(guarded.next().await.is_some(), "terminal frame is replayed");
    assert!(
        guarded.next().await.is_none(),
        "stream must end after provider frames"
    );
}

/// provider 首帧错误：guard 必须原样上抛（错误链切 provider），不吞错。
#[tokio::test]
async fn guard_propagates_first_frame_provider_error() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream = Box::pin(
        futures_util::stream::iter(vec![Err(V3ProviderError::Transport {
            request_id: "req-err".to_string(),
            provider_id: "provider-1".to_string(),
            reason: "upstream reset".to_string(),
        })]),
    );
    let result = guard_relay_sse_first_frame(
        "req-err",
        "provider-1",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(30_000),
        false,
    )
    .await;
    assert!(result.is_err(), "first frame error must propagate");
}

/// 响应头等待超时是 health-neutral 瞬态 transport hang；OpenAI Chat/Gemini
/// 共享 relay 的失败构造必须保留 canonical code 供下游策略识别，不能降成
/// 通用 provider_error 后触发全局 provider cooldown。
#[test]
fn shared_relay_header_wait_timeout_keeps_health_neutral_hang_code() {
    let reason = format!(
        "{} {}",
        routecodex_v3_error::V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX,
        "after 120000ms"
    );
    let failure = provider_runtime_failure(
        V3ProviderError::Transport {
            request_id: "req-header-timeout".to_string(),
            provider_id: "provider-1".to_string(),
            reason,
        },
        "provider-1",
    );

    assert_eq!(
        crate::hub_v1::relay_runtime_shared::failure_error_type(&failure).as_deref(),
        Some(routecodex_v3_error::V3_TRANSIENT_TRANSPORT_HANG_CODE)
    );
}

/// 35aa0d1：openai_chat relay 收到真实上游 HTTP 400 时，外部分类必须来自该
/// HTTP status（provider_http_400），不能改用响应体里的 error.type；body 原样保留。
#[test]
fn openai_chat_relay_provider_http_400_derives_external_code_from_status() {
    let body = br#"{"error":{"type":"invalid_request_error","message":"bad input","upstream_extra":"kept"}}"#;
    let failure = <V3OpenAiChatRelayCodec as V3RelayProtocolCodec>::provider_http_failure(
        400,
        body,
        "provider-a",
    );

    assert_eq!(failure.provider_status, Some(400));
    assert_eq!(
        crate::hub_v1::relay_runtime_shared::failure_error_type(&failure).as_deref(),
        Some("invalid_request_error"),
        "the body-derived type stays the policy/health input",
    );
    assert_eq!(
        failure.client_response["error"]["upstream_extra"], "kept",
        "upstream body must stay lossless in the typed failure",
    );
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(400, vec![], body.to_vec());
    let terminal = crate::hub_v1::relay_runtime_shared::terminalize_provider_failure(
        failure,
        Some(witness.clone()),
    );
    assert_eq!(
        terminal.terminal_disposition,
        Some(routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(witness)),
        "the complete final upstream body stays internal after passthrough retirement",
    );
    let projection = terminal
        .terminal_projection
        .expect("terminalized provider failure must carry Error06 projection");
    assert_eq!(projection.diagnostic_source.code, "provider_http_400");
    let external = projection
        .diagnostic_source
        .external_error
        .expect("a real upstream HTTP status must stay linked in Error01");
    assert_eq!(
        external.kind,
        routecodex_v3_error::V3ExternalErrorKind::Provider
    );
    assert_eq!(external.status, Some(400));
    assert_eq!(external.code.as_deref(), Some("HTTP_400"));
}

#[tokio::test]
async fn guard_keeps_client_disconnect_out_of_provider_failure_policy() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream = Box::pin(
        futures_util::stream::iter(vec![Err(V3ProviderError::ClientDisconnect {
            request_id: "req-client-disconnect".to_string(),
            provider_id: "provider-1".to_string(),
        })]),
    );
    let result = guard_relay_sse_first_frame(
        "req-client-disconnect",
        "provider-1",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(30_000),
        false,
    )
    .await;
    assert!(matches!(
        result,
        Err(V3ProviderError::ClientDisconnect { .. })
    ));
}

#[tokio::test]
async fn guard_honors_configured_first_frame_timeout() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        Box::pin(futures_util::stream::pending());
    let result = guard_relay_sse_first_frame(
        "req-timeout",
        "provider-1",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(1),
        false,
    )
    .await;
    assert!(
        result.is_err(),
        "configured first-frame timeout must fail pending SSE"
    );
}

#[tokio::test]
async fn guard_rejects_zero_first_frame_timeout() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        Box::pin(futures_util::stream::pending());
    let result = guard_relay_sse_first_frame(
        "req-zero-timeout",
        "provider-1",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(0),
        false,
    )
    .await;
    assert!(result.is_err(), "zero first-frame timeout must fail fast");
}

#[tokio::test]
async fn guard_rejects_chat_shape_from_responses_provider_before_client_commit() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::iter(vec![Ok(
            b"data: {\"id\":\"chatcmpl_1\",\"choices\":[]}\n\n"
                .to_vec()
                .into(),
        )]));
    let result = guard_relay_sse_first_frame(
        "req-protocol-mismatch",
        "cc-sol",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(30_000),
        false,
    )
    .await;
    let error = match result {
        Ok(_) => panic!("a Chat-shaped event must not enter a Responses relay stream"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("type"));
}

#[tokio::test]
async fn guard_rejects_late_malformed_responses_frame_before_client_output() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::iter(vec![
            Ok(b"data: {\"type\":\"response.created\",\"response\":{}}\n\n"
                .to_vec()
                .into()),
            Ok(b"data: {\"choices\":[]}\n\n".to_vec().into()),
        ]));
    let result = guard_relay_sse_first_frame(
        "req-late-protocol-mismatch",
        "cc-sol",
        V3HubProviderWireProtocol::Responses,
        stream,
        Some(30_000),
        false,
    )
    .await;
    assert!(
        result.is_err(),
        "a malformed Responses frame before first output must reselect before client commit"
    );
}

/// 空闲守卫：正常 provider 流逐帧透传、EOF 原样结束（不改变语义）。
#[tokio::test]
async fn guard_idle_passes_through_chunks_until_eof() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::iter(vec![
            Ok(b"data: a\n\n".to_vec().into()),
            Ok(b"data: b\n\n".to_vec().into()),
        ]));
    let mut guarded = guard_v3_provider_sse_idle(
        "req-idle-ok",
        "provider-1",
        stream,
        std::time::Duration::from_secs(5),
    );
    let first = guarded
        .next()
        .await
        .expect("first frame")
        .expect("frame ok");
    assert_eq!(first, b"data: a\n\n".to_vec());
    let second = guarded
        .next()
        .await
        .expect("second frame")
        .expect("frame ok");
    assert_eq!(second, b"data: b\n\n".to_vec());
    assert!(
        guarded.next().await.is_none(),
        "stream must end after provider frames"
    );
}

/// 空闲守卫：provider 流数据挂起（无新帧）超过窗口 -> 产出 Transport 错误并终止
/// （进入 provider 失败链切 provider），而不是无限等待。
#[tokio::test]
async fn guard_idle_times_out_on_hung_stream() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        Box::pin(futures_util::stream::pending());
    let mut guarded = guard_v3_provider_sse_idle(
        "req-idle-hung",
        "provider-1",
        stream,
        std::time::Duration::from_millis(50),
    );
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), guarded.next()).await;
    match outcome {
        Ok(Some(Err(V3ProviderError::Transport { reason, .. }))) => {
            assert!(
                reason.contains("idle timeout"),
                "hung stream must produce idle timeout transport error, got {reason}"
            );
            assert!(
                reason.contains("50ms"),
                "idle timeout error must report the configured window, got {reason}"
            );
        }
        other => panic!("hung stream must produce Transport error, got {other:?}"),
    }
    assert!(
        guarded.next().await.is_none(),
        "guard must terminate stream after idle timeout"
    );
}

/// 首帧已提交后 provider 再挂起：后续 idle guard 仍必须生效，避免客户端
/// 在已收到部分响应后无限等待。
#[tokio::test]
async fn guard_idle_times_out_after_first_frame() {
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream = Box::pin(
        futures_util::stream::iter(vec![Ok(b"data: first\n\n".to_vec().into())])
            .chain(futures_util::stream::pending()),
    );
    let mut guarded = guard_v3_provider_sse_idle(
        "req-idle-after-first",
        "provider-1",
        stream,
        std::time::Duration::from_millis(50),
    );
    assert_eq!(
        guarded
            .next()
            .await
            .expect("first frame")
            .expect("first frame must pass"),
        b"data: first\n\n".to_vec()
    );
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), guarded.next()).await;
    match outcome {
        Ok(Some(Err(V3ProviderError::Transport { reason, .. }))) => {
            assert!(
                reason.contains("idle timeout"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("post-first-frame hang must produce Transport error, got {other:?}"),
    }
}

#[tokio::test]
async fn relay_attempt_deadline_only_guards_first_frame() {
    let first = b"data: response.created\n\n".to_vec();
    let terminal = b"data: response.completed\n\n".to_vec();
    let delayed_terminal = terminal.clone();
    let stream = Box::pin(
        futures_util::stream::iter([Ok(bytes::Bytes::from(first.clone()))]).chain(
            futures_util::stream::once(async move {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                Ok(bytes::Bytes::from(delayed_terminal))
            }),
        ),
    );
    let mut stream = guard_v3_provider_sse_attempt_deadline(
        "req-residence-deadline",
        "provider-1",
        stream,
        std::time::Instant::now() + std::time::Duration::from_millis(50),
    );
    assert_eq!(stream.next().await.unwrap().unwrap(), first);
    assert_eq!(stream.next().await.unwrap().unwrap(), terminal);
    assert!(stream.next().await.is_none());

    let mut pending = guard_v3_provider_sse_attempt_deadline(
        "req-residence-deadline",
        "provider-1",
        Box::pin(futures_util::stream::pending()),
        std::time::Instant::now() + std::time::Duration::from_millis(50),
    );
    assert!(matches!(
        pending.next().await,
        Some(Err(V3ProviderError::Transport { reason, .. }))
            if reason.contains("residence deadline before the first frame")
    ));
    assert!(pending.next().await.is_none());
}

#[tokio::test]
async fn provider_raw_sse_observation_is_preserved_on_side_channel() {
    let observation = V3RuntimeStreamObservation::default();
    let stream: routecodex_v3_provider_responses::V3ProviderSseStream =
        Box::pin(futures_util::stream::iter(vec![Ok(
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"semantic\"}\n\n"
                .to_vec()
                .into(),
        )]));
    let mut observed = observe_v3_provider_sse(
        stream,
        observation.clone(),
        V3HubProviderWireProtocol::Responses,
        "req-observation".into(),
        "provider-observation".into(),
    );

    assert_eq!(
        observed.next().await.unwrap().unwrap().as_ref(),
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"semantic\"}\n\n"
    );
    assert_eq!(
        observation.snapshot().unwrap().provider_raw_sse,
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"semantic\"}\n\n"
    );
    assert_eq!(observation.snapshot().unwrap().observation_error, None);
}

fn exhausted_relay_after_decode_failure(
    local_failure: Option<routecodex_v3_error::V3Error01SourceRaised>,
) -> V3RuntimeObservability {
    use crate::operation_runner::plan_execution::tests::test_manifest;
    use crate::provider_failure_runtime_policy::{
        expand_v3_relay_target_candidates_from_opaque_hit, resolve_v3_relay_opaque_target_once,
    };
    use routecodex_v3_error::{V3ExternalHttpWitness, V3ProviderTerminalDisposition};
    use routecodex_v3_target::{V3Target10ConcreteProviderSelected, V3TargetExhaustion};

    let manifest = test_manifest("exhausted-provider");
    let mut control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "test")
            .unwrap();
    let request = serde_json::json!({"model": "client-model", "input": "x"});
    let hit = resolve_v3_relay_opaque_target_once(
        &manifest,
        "test",
        "responses",
        "/v1/responses",
        &request,
        0,
    )
    .unwrap();
    let expanded = expand_v3_relay_target_candidates_from_opaque_hit(&manifest, hit, 0).unwrap();
    let candidate = &expanded.candidates[0];
    let selected = V3Target10ConcreteProviderSelected {
        route: expanded.route.clone(),
        candidate: candidate.clone(),
        candidate_count: expanded.candidates.len(),
        unavailable_candidates: Vec::new(),
        attempts: 1,
        default_floor_protected: false,
        active_selection: None,
        account_rotation: None,
        occurrence: candidate.occurrences[0].clone(),
        selected_via_auto_cooldown_revival: false,
    };
    let witness = V3ExternalHttpWitness::new(200, vec![], b"{".to_vec());
    let error = serde_json::from_slice::<Value>(witness.body()).unwrap_err();
    let decode = provider_runtime_failure(
        V3ProviderError::ResponseBody {
            request_id: "req-exhausted".into(),
            provider_id: candidate.provider_id.clone(),
            reason: format!("provider JSON response decode failed: {error}"),
        },
        &candidate.provider_id,
    )
    .attempt_source
    .expect("body decode Error01");
    assert_eq!(decode.code, "provider_response_body_error");
    assert!(decode.message.contains("decode failed"));
    assert_eq!(decode.external_error.as_ref().unwrap().status, None);
    control.record_failure(&selected, &decode, Some(&witness), true);

    // An unsent local failure supersedes the dispatch even if the loop still holds its head.
    let (source, last_http, disposition) = if let Some(local) = local_failure {
        control.record_failure(&selected, &local, None, false);
        (
            local,
            Some(&witness),
            V3ProviderTerminalDisposition::NoResponse,
        )
    } else {
        (
            decode,
            None,
            V3ProviderTerminalDisposition::ExternalHttp(witness.clone()),
        )
    };
    let exhaustion = V3TargetExhaustion {
        route: Box::new(expanded.route.clone()),
        attempted_candidates: vec![candidate.provider_id.clone()],
    };
    let (failure, observation) = map_relay_plan_stop_to_failure::<V3OpenAiChatRelayCodec>(
        V3PlanExecutionStop::Exhausted {
            expanded: Box::new(expanded),
            exhaustion: Box::new(exhaustion),
            source: None,
        },
        &mut control,
        last_http,
        V3HubTransportIntent::Json,
        1,
    )
    .expect("relay exhaustion");
    assert_eq!(
        failure.terminal_projection.unwrap().diagnostic_source,
        source
    );
    assert_eq!(failure.terminal_disposition, Some(disposition));
    observation.expect("terminal observation")
}

#[test]
fn exhausted_relay_carries_same_dispatched_body_decode_http_200_status() {
    let observation = exhausted_relay_after_decode_failure(None);
    assert_eq!(observation.provider_status, Some(200));
}

#[test]
fn exhausted_relay_does_not_reuse_old_http_status_for_local_terminal_source() {
    let local = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
        "V3OperationRunnerPlanExecution",
        "planning_failed",
        "current terminal planning failure",
    );
    let observation = exhausted_relay_after_decode_failure(Some(local));
    assert_eq!(observation.provider_status, None);
}
