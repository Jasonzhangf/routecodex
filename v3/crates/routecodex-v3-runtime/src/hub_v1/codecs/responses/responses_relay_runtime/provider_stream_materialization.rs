use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use crate::hub_v1::SseStreamTransducer;
use routecodex_v3_protocol_ir::relay_provider_sse::{
    AnthropicProviderSseMaterializer, GeminiProviderSseMaterializer,
    OpenAiChatProviderSseMaterializer, ResponsesProviderSseMaterializer,
};

pub(super) async fn build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;

    let _owner = V3_RESPONSES_RELAY_PROVIDER_EVENT_CODEC_OWNER;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Responses,
        false,
    );
    let mut materializer = ResponsesProviderSseMaterializer::new();
    while let Some(chunk) = provider.next().await {
        let chunk = chunk?;
        for frame in decoder.push_bytes(chunk).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })? {
            let mut hook = V3ResponsesRelayTypedSemanticHook {
                observation,
                catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
            };
            if materializer
                .push_frame(&frame, Some(observation), &mut hook)?
                .is_some()
            {
                decoder.terminal_seen = true;
                break;
            }
        }
        if decoder.terminal_seen {
            break;
        }
    }
    if materializer.terminal_response().is_none() {
        let trailing = decoder.finish_with_trailing_frame().map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        if let Some(trailing) = trailing {
            let mut hook = V3ResponsesRelayTypedSemanticHook {
                observation,
                catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
            };
            materializer.finish_trailing_frame(&trailing, Some(observation), &mut hook)?;
        }
    }
    materializer.terminal_response().cloned().ok_or_else(|| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            V3_RESPONSES_RELAY_PROVIDER_EVENT_EOF_WITHOUT_TERMINAL_MESSAGE.to_string(),
        )
    })
}

pub async fn materialize_v3_responses_provider_sse_as_canonical_response(
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Responses,
        provider,
    )
    .await
}

pub async fn materialize_v3_provider_sse_as_canonical_response(
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        provider_protocol,
        provider,
        &V3RuntimeStreamObservation::default(),
    )
    .await
}

pub(crate) async fn materialize_v3_provider_sse_as_canonical_response_with_observation(
    entry_protocol: V3HubEntryProtocol,
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    let mut anthropic_context = V3AnthropicResponsesProjectionContext::default()
        .with_projection_drop_context(observation.projection_drop_context().clone());
    if entry_protocol == V3HubEntryProtocol::Anthropic {
        anthropic_context = anthropic_context.with_native_search_blocks();
    }
    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
        provider_protocol,
        provider,
        observation,
        &anthropic_context,
    )
    .await
}

pub(super) async fn build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
        provider_protocol,
        provider,
        observation,
        &V3AnthropicResponsesProjectionContext::default(),
    )
    .await
}

pub(super) async fn build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
    provider_protocol: V3HubProviderWireProtocol,
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
    anthropic_context: &V3AnthropicResponsesProjectionContext,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    // upstream 200 + body 0 字节（如 glmrelay_anthropic / glmrelay_openai 在
    // /v1/responses 上声明 text/event-stream 但不发帧）：先把 stream 的第一个
    // chunk 抽出判定；零 chunk 必须在 contract 边界区分成 ProviderResponseEmpty，
    // 而不是走 codec EOF-WITHOUT-TERMINAL，避免被误归类为协议缺陷，并允许
    // Error05 policy 把它当 provider_runtime_error 立即切 provider。
    let Some(first_chunk) = futures_util::StreamExt::next(&mut provider).await else {
        let provider_id = format!("{provider_protocol:?}");
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEmpty { provider_id });
    };
    let replayed = merge_first_chunk_back_into_provider_stream(first_chunk, provider);
    let response = match provider_protocol {
        V3HubProviderWireProtocol::Responses => {
            build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(
                replayed,
                observation,
            )
            .await?
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            let mut hook = V3OpenAiChatMaterializationHook {
                observation,
                catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
            };
            build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
                replayed,
                observation,
                &mut hook,
            )
            .await?
        }
        V3HubProviderWireProtocol::Anthropic => {
            build_v3_hub_resp_inbound_02_from_anthropic_provider_stream_events_with_context(
                replayed,
                observation,
                anthropic_context,
            )
            .await?
        }
        V3HubProviderWireProtocol::Gemini => {
            materialize_gemini_provider_events(replayed, observation).await?
        }
        V3HubProviderWireProtocol::OpenAiImages => {
            return Err(V3ResponsesRelayRuntimeError::Target(
                "openai_images is Direct-only and cannot enter SSE Relay materialization"
                    .to_string(),
            ));
        }
    };
    // Complete-attempt success acceptance: a fully materialized attempt that
    // carries no deliverable business content is an internal 502 for the Error
    // chain, never a normal empty completion. The judgment is shared across
    // protocols and reads the whole accumulated response, not the last frame.
    // An Anthropic attempt is materialized into the canonical Responses shape
    // before this judgment, which consumes the native `stop_reason`. The source
    // protocol keeps a provider-declared output-cap truncation deliverable.
    let semantic_protocol = if provider_protocol == V3HubProviderWireProtocol::Anthropic {
        V3HubProviderWireProtocol::Responses
    } else {
        provider_protocol
    };
    let has_business_content =
        routecodex_v3_protocol_ir::provider_business_content::provider_attempt_has_deliverable_business_content_for_source(
            provider_protocol.into(),
            semantic_protocol.into(),
            &response,
        ) || (provider_protocol == V3HubProviderWireProtocol::Anthropic
            && anthropic_context.preserves_native_search_blocks()
            && crate::hub_v1::anthropic_response_has_native_search_result(&response));
    if !has_business_content {
        return Err(crate::hub_v1::empty_provider_attempt_failure_with_response(
            provider_protocol,
            Some(&response),
        ));
    }
    Ok(response)
}

async fn materialize_gemini_provider_events(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Gemini,
        false,
    );
    let mut materializer = GeminiProviderSseMaterializer::new();
    // A Gemini attempt may stream several candidates. Each candidate index
    // keeps its own terminal, so a terminal for one candidate can never
    // truncate later candidate content, usage or an error frame.
    while let Some(chunk) = provider.next().await {
        let frames = decoder.push_bytes(chunk?).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        for frame in frames {
            materializer.push_frame(&frame, Some(observation))?;
        }
    }
    decoder
        .finish()
        .map_err(|error| V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string()))?;
    materializer.finish().map_err(Into::into)
}

fn merge_first_chunk_back_into_provider_stream(
    first_chunk: Result<bytes::Bytes, routecodex_v3_provider_responses::V3ProviderError>,
    tail: routecodex_v3_provider_responses::V3ProviderSseStream,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    use futures_util::stream;
    let head = stream::once(async move { first_chunk });
    Box::pin(head.chain(tail))
}

pub(crate) async fn build_v3_hub_resp_inbound_02_from_anthropic_provider_stream_events_with_context(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
    anthropic_context: &V3AnthropicResponsesProjectionContext,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;

    let _owner = V3_RESPONSES_RELAY_PROVIDER_EVENT_CODEC_OWNER;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Anthropic,
        false,
    );
    let mut materializer = AnthropicProviderSseMaterializer::new();
    while let Some(chunk) = provider.next().await {
        let chunk = chunk?;
        let frames = decoder.push_bytes(chunk).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        for frame in frames {
            if materializer.push_frame(&frame, Some(observation))? {
                decoder.terminal_seen = true;
                break;
            }
        }
        if decoder.terminal_seen {
            break;
        }
    }
    if !decoder.terminal_seen {
        decoder.finish().map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
    }
    materializer
        .finish(Some(observation), anthropic_context)
        .map_err(Into::into)
}

struct V3OpenAiChatMaterializationHook<'a> {
    observation: &'a V3RuntimeStreamObservation,
    catalog: V3RelaySseHookCatalog,
}

impl V3OpenAiChatSseSemanticHook for V3OpenAiChatMaterializationHook<'_> {
    fn notify(&mut self, input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String> {
        self.observation
            .record_typed_object_type("openai_chat", &input.protocol.object)?;
        self.catalog.notify_chat(input);
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        self.catalog.rewrite_chat(semantic)
    }
}

pub(super) async fn build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
    hook: &mut impl V3OpenAiChatSseSemanticHook,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;

    let _owner = V3_RESPONSES_RELAY_PROVIDER_EVENT_CODEC_OWNER;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::OpenAiChat,
        false,
    );
    let mut materializer = OpenAiChatProviderSseMaterializer::new();

    while let Some(chunk) = provider.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(_) if materializer.terminal_seen() => break,
            Err(error) => return Err(error.into()),
        };
        let frames = decoder.push_bytes(chunk).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        for frame in frames {
            if !materializer.push_frame(&frame, Some(observation), &mut *hook)? {
                break;
            }
        }
        if materializer.should_stop() {
            break;
        }
    }
    if materializer.needs_transport_finish() {
        std::mem::take(&mut decoder).finish().map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
    }
    materializer.finish().map_err(Into::into)
}
