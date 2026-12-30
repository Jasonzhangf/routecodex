//! Direct Responses thinking-tag consumer transport driver.
//!
//! Pure text/JSON projection, attempt rewrite and the buffering state machine
//! live in `routecodex_v3_protocol_ir::direct_thinking_compat`. This adapter
//! only drives the provider attempt stream and maps errors into the runtime
//! source chain.

use crate::shared_parts::V3SharedProviderAttemptSseStream as V3ProviderAttemptSseStream;
use futures_util::{stream, StreamExt};
use routecodex_v3_protocol_ir::direct_thinking_compat::DirectThinkingTagConsumer;

pub(crate) use routecodex_v3_protocol_ir::direct_thinking_compat::rewrite_v3_direct_thinking_attempt;

pub(crate) fn runtime_source(
    stage: &'static str,
    error: impl std::fmt::Display,
) -> crate::shared_parts::V3DirectSourceError {
    crate::shared_parts::raise_v3_runtime_failure_source(
        stage,
        "v3_route_target_runtime_failure",
        error.to_string(),
    )
}

pub(crate) fn wrap_v3_direct_responses_thinking_tag_consumer_stream(
    source: V3ProviderAttemptSseStream,
) -> V3ProviderAttemptSseStream {
    struct V3DirectResponsesThinkingTagConsumerState {
        source: V3ProviderAttemptSseStream,
        consumer: DirectThinkingTagConsumer,
    }

    V3ProviderAttemptSseStream::new(Box::pin(stream::unfold(
        V3DirectResponsesThinkingTagConsumerState {
            source,
            consumer: DirectThinkingTagConsumer::new(),
        },
        |mut state| async move {
            loop {
                if state.consumer.is_done() {
                    return None;
                }
                match state.source.next().await {
                    Some(Ok(chunk)) if state.consumer.is_passthrough() => {
                        return Some((Ok(chunk), state))
                    }
                    Some(Ok(chunk)) => match state.consumer.push_chunk(&chunk) {
                        Ok(Some(rewritten)) => return Some((Ok(rewritten.into()), state)),
                        Ok(None) => {}
                        Err(error) => {
                            return Some((
                                Err(runtime_source(
                                    "V3DirectResp14ProviderProjectionPrepared",
                                    error,
                                )),
                                state,
                            ));
                        }
                    },
                    Some(Err(error)) => {
                        state.consumer.abort();
                        return Some((Err(error), state));
                    }
                    None => {
                        return match state.consumer.finish() {
                            Ok(Some(rewritten)) => Some((Ok(rewritten.into()), state)),
                            Ok(None) => None,
                            Err(error) => Some((
                                Err(runtime_source(
                                    "V3DirectResp14ProviderProjectionPrepared",
                                    error,
                                )),
                                state,
                            )),
                        };
                    }
                }
            }
        },
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_parts::V3DirectSourceError;
    use futures_util::stream;

    fn created_chunk() -> Vec<u8> {
        b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n"
            .to_vec()
    }

    fn terminal_chunk() -> Vec<u8> {
        b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"<thinking>x</thinking>\"}]}]}}\n\n"
            .to_vec()
    }

    async fn collect(
        stream: V3ProviderAttemptSseStream,
    ) -> Vec<Result<bytes::Bytes, V3DirectSourceError>> {
        let mut stream = stream;
        let mut items = Vec::new();
        while let Some(item) = stream.next().await {
            items.push(item);
        }
        items
    }

    #[tokio::test]
    async fn driver_rewrites_on_terminal_and_passes_through_following_chunks() {
        let passthrough =
            b"event: response.created\ndata: {\"type\":\"response.created\"}\n\n".to_vec();
        let source = V3ProviderAttemptSseStream::new(stream::iter(vec![
            Ok::<Vec<u8>, V3DirectSourceError>(created_chunk()),
            Ok::<Vec<u8>, V3DirectSourceError>(terminal_chunk()),
            Ok::<Vec<u8>, V3DirectSourceError>(passthrough.clone()),
        ]));
        let items = collect(wrap_v3_direct_responses_thinking_tag_consumer_stream(
            source,
        ))
        .await;
        assert_eq!(items.len(), 2);
        let rewritten = String::from_utf8_lossy(items[0].as_ref().expect("rewritten chunk"));
        assert!(rewritten.contains("\"type\":\"reasoning\""));
        assert!(!rewritten.contains("<thinking>"));
        assert_eq!(
            items[1].as_ref().expect("passthrough chunk").as_ref(),
            passthrough.as_slice()
        );
    }

    #[tokio::test]
    async fn driver_maps_eof_missing_terminal_and_preserves_source_errors() {
        let missing_terminal =
            V3ProviderAttemptSseStream::new(stream::iter(vec![
                Ok::<Vec<u8>, V3DirectSourceError>(created_chunk()),
            ]));
        let items = collect(wrap_v3_direct_responses_thinking_tag_consumer_stream(
            missing_terminal,
        ))
        .await;
        assert_eq!(items.len(), 1);
        assert!(items[0].is_err());

        let source_error = V3ProviderAttemptSseStream::new(stream::iter(vec![
            Ok::<Vec<u8>, V3DirectSourceError>(created_chunk()),
            Err(runtime_source("test_stage", "source failed")),
        ]));
        let items = collect(wrap_v3_direct_responses_thinking_tag_consumer_stream(
            source_error,
        ))
        .await;
        assert_eq!(items.len(), 1);
        assert!(items[0].is_err());

        let empty = V3ProviderAttemptSseStream::new(stream::iter(Vec::<
            Result<Vec<u8>, V3DirectSourceError>,
        >::new()));
        assert!(
            collect(wrap_v3_direct_responses_thinking_tag_consumer_stream(empty))
                .await
                .is_empty()
        );
    }
}
