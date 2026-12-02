//! Protocol-neutral framing. Complete frames share their input Bytes storage.
use bytes::{Bytes, BytesMut};

use crate::{sse_frame_json_is_closed, SseTransportError, SseTransportLimits};

#[derive(Debug, Default)]
struct FrameScanner {
    index: usize,
    line_start: usize,
    frame_start: usize,
}

impl FrameScanner {
    fn next_end(&mut self, bytes: &[u8]) -> Option<usize> {
        while self.index < bytes.len() {
            let width = match bytes[self.index] {
                b'\n' => 1,
                b'\r' if bytes.get(self.index + 1) == Some(&b'\n') => 2,
                b'\r' if self.index + 1 == bytes.len() => return None,
                b'\r' => 1,
                _ => {
                    self.index += 1;
                    continue;
                }
            };
            if self.index == self.line_start
                && sse_frame_json_is_closed(&bytes[self.frame_start..self.index])
            {
                return Some(self.index + width);
            }
            self.index += width;
            self.line_start = self.index;
        }
        None
    }
}

/// Allocation-free iteration over complete frames in a shared input buffer.
/// An incomplete tail is available through `remaining_bytes`.
pub struct SseBytesFrames {
    remaining: Bytes,
    scanner: FrameScanner,
}

impl SseBytesFrames {
    pub fn new(bytes: Bytes) -> Self {
        Self {
            remaining: bytes,
            scanner: FrameScanner::default(),
        }
    }

    pub fn remaining_bytes(&self) -> &Bytes {
        &self.remaining
    }
}

impl Iterator for SseBytesFrames {
    type Item = Bytes;

    fn next(&mut self) -> Option<Self::Item> {
        let end = self.scanner.next_end(&self.remaining)?;
        self.scanner = FrameScanner::default();
        Some(self.remaining.split_to(end))
    }
}

/// Borrowed compatibility view, including any incomplete final segment.
pub fn split_sse_text_segments(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = FrameScanner::default()
            .next_end(rest.as_bytes())
            .unwrap_or(rest.len());
        let (frame, tail) = rest.split_at(end);
        rest = tail;
        Some(frame)
    })
}

#[derive(Debug)]
pub struct SseFrameSplitter {
    limits: SseTransportLimits,
    pending: BytesMut,
    scanner: FrameScanner,
}

impl SseFrameSplitter {
    pub fn new(limits: SseTransportLimits) -> Self {
        Self {
            limits,
            pending: BytesMut::new(),
            scanner: FrameScanner::default(),
        }
    }

    pub fn limits(&self) -> SseTransportLimits {
        self.limits
    }

    /// Only cross-chunk assembly copies payload bytes into an appendable buffer.
    /// Complete single-chunk frames are returned as shared slices without a
    /// temporary String or Vec<u8>, and without re-copying prior pending bytes.
    pub fn push(&mut self, mut chunk: Bytes) -> Result<Vec<Bytes>, SseTransportError> {
        let mut frames = Vec::new();
        if self.pending.is_empty() {
            while let Some(end) = self.scanner.next_end(&chunk) {
                self.check_size(end)?;
                frames.push(chunk.split_to(end));
                self.scanner = FrameScanner::default();
            }
            if !chunk.is_empty() {
                self.check_size(chunk.len())?;
                self.pending.extend_from_slice(&chunk);
            }
            return Ok(frames);
        }

        let new_len = self.pending.len().saturating_add(chunk.len());
        self.check_size(new_len)?;
        self.pending.extend_from_slice(&chunk);
        while let Some(end) = self.scanner.next_end(&self.pending) {
            self.check_size(end)?;
            frames.push(self.pending.split_to(end).freeze());
            self.scanner = FrameScanner::default();
        }
        self.check_size(self.pending.len())?;
        Ok(frames)
    }

    fn check_size(&self, len: usize) -> Result<(), SseTransportError> {
        if len > self.limits.max_buffer_bytes {
            return Err(SseTransportError::BufferLimitExceeded {
                limit: self.limits.max_buffer_bytes,
            });
        }
        if len > self.limits.max_frame_bytes {
            return Err(SseTransportError::FrameLimitExceeded {
                limit: self.limits.max_frame_bytes,
            });
        }
        Ok(())
    }

    pub fn remaining_bytes(&self) -> &[u8] {
        &self.pending
    }

    pub fn finish(self) -> Result<(), SseTransportError> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(SseTransportError::UnterminatedFrame)
        }
    }

    pub fn into_trailing_frame(self) -> Option<Bytes> {
        (!self.pending.is_empty()).then(|| self.pending.freeze())
    }
}

#[cfg(test)]
#[path = "frame_splitter_tests.rs"]
mod tests;
