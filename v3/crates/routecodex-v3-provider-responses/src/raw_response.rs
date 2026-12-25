use crate::V3ProviderError;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use std::fmt;
use std::pin::Pin;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderResponseHeader {
    pub name: String,
    pub value: Vec<u8>,
}

pub type V3ProviderSseStream = Pin<Box<dyn Stream<Item = Result<Bytes, V3ProviderError>> + Send>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderResponseBodyKind {
    Json,
    Sse,
}

pub enum V3ProviderResponseBody {
    Json(Bytes),
    Sse(V3ProviderSseStream),
}

impl fmt::Debug for V3ProviderResponseBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(body) => formatter
                .debug_struct("Json")
                .field("byte_len", &body.len())
                .finish(),
            Self::Sse(_) => formatter.write_str("Sse(<raw-event-stream>)"),
        }
    }
}

#[derive(Debug)]
pub struct V3ProviderResp14Raw {
    request_id: String,
    provider_id: String,
    /// 该 provider target 声明并编译出的 compatibility profile（如
    /// `responses:deepseek-console-go`）；响应侧能力回射按契约门控，
    /// 不得按 provider_id 部署身份分支。
    compatibility_profile: Option<String>,
    /// provider SSE 首帧/帧间隔超时（毫秒）；None = 默认 30s。
    sse_first_frame_timeout_ms: Option<u64>,
    /// Elapsed milliseconds spent peeking response headers/prefix before SSE handoff.
    sse_first_frame_elapsed_ms: u64,
    status: u16,
    headers: Vec<V3ProviderResponseHeader>,
    body: V3ProviderResponseBody,
}

impl V3ProviderResp14Raw {
    pub fn from_json(
        request_id: impl Into<String>,
        provider_id: impl Into<String>,
        status: u16,
        headers: Vec<V3ProviderResponseHeader>,
        body: Vec<u8>,
    ) -> Self {
        Self::from_json_bytes(request_id, provider_id, status, headers, Bytes::from(body))
    }

    pub fn from_json_bytes(
        request_id: impl Into<String>,
        provider_id: impl Into<String>,
        status: u16,
        headers: Vec<V3ProviderResponseHeader>,
        body: Bytes,
    ) -> Self {
        Self {
            request_id: request_id.into(),
            provider_id: provider_id.into(),
            compatibility_profile: None,
            sse_first_frame_timeout_ms: None,
            sse_first_frame_elapsed_ms: 0,
            status,
            headers,
            body: V3ProviderResponseBody::Json(body),
        }
    }

    pub fn from_sse(
        request_id: String,
        provider_id: String,
        status: u16,
        headers: Vec<V3ProviderResponseHeader>,
        body: V3ProviderSseStream,
    ) -> Self {
        Self {
            request_id,
            provider_id,
            compatibility_profile: None,
            sse_first_frame_timeout_ms: None,
            sse_first_frame_elapsed_ms: 0,
            status,
            headers,
            body: V3ProviderResponseBody::Sse(body),
        }
    }

    pub fn with_compatibility_profile(mut self, profile: Option<String>) -> Self {
        self.compatibility_profile = profile;
        self
    }

    pub fn with_sse_first_frame_timeout_ms(mut self, timeout_ms: Option<u64>) -> Self {
        self.sse_first_frame_timeout_ms = timeout_ms;
        self
    }

    pub fn with_sse_first_frame_elapsed_ms(mut self, elapsed_ms: u64) -> Self {
        self.sse_first_frame_elapsed_ms = elapsed_ms;
        self
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn sse_first_frame_timeout_ms(&self) -> Option<u64> {
        self.sse_first_frame_timeout_ms
    }

    pub fn sse_first_frame_elapsed_ms(&self) -> u64 {
        self.sse_first_frame_elapsed_ms
    }

    pub fn compatibility_profile(&self) -> Option<&str> {
        self.compatibility_profile.as_deref()
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &[V3ProviderResponseHeader] {
        &self.headers
    }

    pub fn header_text(&self, name: &str) -> Result<Option<&str>, V3ProviderError> {
        self.headers
            .iter()
            .find(|header| header.name.eq_ignore_ascii_case(name))
            .map(|header| {
                std::str::from_utf8(&header.value).map_err(|error| V3ProviderError::ResponseBody {
                    request_id: self.request_id.clone(),
                    provider_id: self.provider_id.clone(),
                    reason: format!("response header {name} is not UTF-8: {error}"),
                })
            })
            .transpose()
    }

    pub fn body_kind(&self) -> V3ProviderResponseBodyKind {
        match self.body {
            V3ProviderResponseBody::Json(_) => V3ProviderResponseBodyKind::Json,
            V3ProviderResponseBody::Sse(_) => V3ProviderResponseBodyKind::Sse,
        }
    }

    pub fn json_body(&self) -> Option<&[u8]> {
        match &self.body {
            V3ProviderResponseBody::Json(body) => Some(&body[..]),
            V3ProviderResponseBody::Sse(_) => None,
        }
    }

    pub fn json_body_shared(&self) -> Option<Bytes> {
        match &self.body {
            V3ProviderResponseBody::Json(body) => Some(body.clone()),
            V3ProviderResponseBody::Sse(_) => None,
        }
    }

    pub fn observe_sse_errors(&mut self, observe: impl Fn(&V3ProviderError) + Send + 'static) {
        if let V3ProviderResponseBody::Sse(stream) = &mut self.body {
            let original = std::mem::replace(stream, Box::pin(futures_util::stream::empty()));
            *stream = Box::pin(original.map(move |item| {
                if let Err(error) = &item {
                    observe(error);
                }
                item
            }));
        }
    }

    pub fn into_body(self) -> V3ProviderResponseBody {
        self.body
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        String,
        String,
        u16,
        Vec<V3ProviderResponseHeader>,
        V3ProviderResponseBody,
    ) {
        (
            self.request_id,
            self.provider_id,
            self.status,
            self.headers,
            self.body,
        )
    }

    pub async fn into_body_bytes(self) -> Result<Vec<u8>, V3ProviderError> {
        match self.body {
            V3ProviderResponseBody::Json(body) => Ok(body.to_vec()),
            V3ProviderResponseBody::Sse(mut stream) => {
                let mut body = Vec::new();
                while let Some(event) = stream.next().await {
                    body.extend(event?);
                }
                Ok(body)
            }
        }
    }

    pub async fn into_body_shared_bytes(self) -> Result<Bytes, V3ProviderError> {
        match self.body {
            V3ProviderResponseBody::Json(body) => Ok(body),
            V3ProviderResponseBody::Sse(mut stream) => {
                let mut body = Vec::new();
                while let Some(event) = stream.next().await {
                    body.extend(event?);
                }
                Ok(Bytes::from(body))
            }
        }
    }
}
