use bytes::Bytes;
use futures_util::Stream;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};

use super::stream_idle_budget::V3DirectSourceResult;

pub(crate) struct V3SharedProviderAttemptSseStream {
    inner: Pin<Box<dyn Stream<Item = V3DirectSourceResult<Bytes>> + Send>>,
}

impl V3SharedProviderAttemptSseStream {
    pub(crate) fn new<S, B>(inner: S) -> Self
    where
        S: Stream<Item = V3DirectSourceResult<B>> + Send + 'static,
        B: Into<Bytes> + 'static,
    {
        use futures_util::StreamExt;
        Self {
            inner: Box::pin(inner.map(|item| item.map(Into::into))),
        }
    }
}

impl Stream for V3SharedProviderAttemptSseStream {
    type Item = V3DirectSourceResult<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

impl fmt::Debug for V3SharedProviderAttemptSseStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("V3SharedProviderAttemptSseStream(<provider-attempt>)")
    }
}
