//! Incremental upstream SSE streaming shell with pre-commit deliverable detection.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use crate::http_client::{
    advance_attempt, buffer_response_text, build_and_prepare_attempt, fail_http_error,
    fail_transport, is_sse_response, parse_non_sse_json, release_attempt, succeed_buffered,
    ProviderAttemptOutcome, ProviderWireRequest, StreamSettlement,
};
use crate::sse_fold::fold_sse_to_completion_json;
use crate::stream_observe::{
    format_post_commit_sse_error_frame, observe_sse_line_scan, post_commit_terminal_frame, pre_commit_cap_ms,
    SsePreCommitScan, StreamUsageAccumulator,
};
use futures_util::StreamExt;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use v4_ontology::sealed::{DispatchAuth, SealedState};
use v4_ontology::states::{ProviderAttemptEvent, ProviderAttemptState};

pub use crate::stream_observe::{
    detect_deliverable_sse_line, extract_terminal_sse_error, extract_usage_from_value,
    is_deliverable_responses_added_item, is_deliverable_responses_item, is_deliverable_sse_chunk,
};

const STREAM_CHANNEL_CAPACITY: usize = 32;

fn next_frame_end(pending: &[u8]) -> Option<usize> {
    let end = |pat: &[u8]| pending.windows(pat.len()).position(|w| w == pat).map(|p| p + pat.len());
    end(b"\n\n").into_iter().chain(end(b"\r\n\r\n")).min()
}

/// Optional incremental SSE line translator hook decoupling `v4-transport` from `v4-protocol`.
pub trait SseLineTranslator: Send {
    fn is_responses_output(&self) -> bool {
        false
    }
    fn translate_line(&mut self, line: &str) -> Vec<Vec<u8>>;
    fn finish(&mut self) -> Vec<Vec<u8>>;
}

type ByteStream = futures_util::stream::BoxStream<'static, reqwest::Result<Vec<u8>>>;
type ChunkSender = mpsc::Sender<Result<Vec<u8>, std::io::Error>>;

struct PreCommitBuffer {
    stream: ByteStream,
    raw_chunks: Vec<Vec<u8>>,
    translated_initial: Vec<Vec<u8>>,
    pending: Vec<u8>,
    current_event: Option<String>,
    usage_acc: StreamUsageAccumulator,
    terminal_error: Option<String>,
    translator: Option<Box<dyn SseLineTranslator>>,
    is_responses_output: bool,
}

impl PreCommitBuffer {
    fn new(stream: ByteStream, translator: Option<Box<dyn SseLineTranslator>>, is_responses_output: bool) -> Self {
        Self {
            stream, raw_chunks: Vec::new(), translated_initial: Vec::new(), pending: Vec::new(),
            current_event: None, usage_acc: StreamUsageAccumulator::default(), terminal_error: None,
            translator, is_responses_output,
        }
    }
}

fn effective_first_frame_timeout_ms(req: &ProviderWireRequest) -> u64 {
    let total = req.timeout_ms.max(100);
    if req.sse_first_frame_timeout_ms > 0 {
        req.sse_first_frame_timeout_ms.min(total)
    } else {
        total
    }
}

fn scan_complete_sse_lines(
    pending: &mut Vec<u8>,
    current_event: &mut Option<String>,
    usage_acc: &mut StreamUsageAccumulator,
    mut translator: Option<&mut Box<dyn SseLineTranslator>>,
    translated_out: &mut Vec<Vec<u8>>,
) -> SsePreCommitScan {
    let mut out = SsePreCommitScan::default();
    while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
        let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
        let Ok(text) = std::str::from_utf8(&line_bytes) else {
            continue;
        };
        let line_scan = observe_sse_line_scan(current_event, Some(usage_acc), text);
        if let Some(tr) = translator.as_mut() {
            translated_out.extend(tr.translate_line(text));
        }
        out.deliverable |= line_scan.deliverable;
        out.active_progress |= line_scan.active_progress;
        if out.terminal_error.is_none() {
            out.terminal_error = line_scan.terminal_error;
        }
    }
    out
}

async fn send_headers_with_deadline(
    state: SealedState<ProviderAttemptState>,
    request: reqwest::RequestBuilder,
    deadline: tokio::time::Instant,
) -> Result<(SealedState<ProviderAttemptState>, reqwest::Response), ProviderAttemptOutcome> {
    match tokio::time::timeout_at(deadline, request.send()).await {
        Ok(Ok(resp)) => Ok((state, resp)),
        Ok(Err(err)) => Err(fail_transport(state, format!("UPSTREAM_SEND_ERROR: {err}"))),
        Err(_) => Err(fail_transport(
            state,
            "UPSTREAM_SSE_FIRST_FRAME_TIMEOUT: headers timed out".to_owned(),
        )),
    }
}

async fn handle_http_error(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    resp: reqwest::Response,
) -> ProviderAttemptOutcome {
    match buffer_response_text(resp).await {
        Ok(body) => fail_http_error(state, status, body),
        Err(msg) => fail_transport(state, msg),
    }
}

async fn handle_non_sse_success(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    resp: reqwest::Response,
) -> ProviderAttemptOutcome {
    let raw_text = match buffer_response_text(resp).await {
        Ok(text) => text,
        Err(msg) => return fail_transport(state, msg),
    };
    match parse_non_sse_json(&raw_text) {
        Ok(body) => succeed_buffered(state, status, body, raw_text, false),
        Err(msg) => fail_transport(state, msg),
    }
}

async fn send_all_chunks(tx: &ChunkSender, chunks: Vec<Vec<u8>>) -> bool {
    for out in chunks {
        if tx.send(Ok(out)).await.is_err() {
            return false;
        }
    }
    true
}

async fn forward_one_chunk(
    tx: &ChunkSender,
    buf: &mut PreCommitBuffer,
    bytes: Vec<u8>,
) -> bool {
    buf.pending.extend_from_slice(&bytes);
    while let Some(end) = next_frame_end(&buf.pending) {
        let frame: Vec<u8> = buf.pending.drain(..end).collect();
        let mut lines = frame.clone();
        let mut out_chunks = Vec::new();
        let scan = scan_complete_sse_lines(&mut lines, &mut buf.current_event, &mut buf.usage_acc, buf.translator.as_mut(), &mut out_chunks);
        if buf.terminal_error.is_none() {
            buf.terminal_error = scan.terminal_error.clone();
        }
        if scan.terminal_error.is_some() && buf.is_responses_output {
            eprintln!("v4-transport post-commit SSE terminal error: {:?}", scan.terminal_error);
            send_all_chunks(tx, vec![post_commit_terminal_frame(&frame, &scan.terminal_error.unwrap_or_default())]).await;
            return false;
        }
        let chunks = if buf.translator.is_some() { out_chunks } else { vec![frame] };
        if !send_all_chunks(tx, chunks).await {
            return false;
        }
    }
    true
}

async fn report_stream_read_error(tx: &ChunkSender, is_responses: bool, err: reqwest::Error) {
    eprintln!("v4-transport post-commit stream read error: {err}");
    let frame = format_post_commit_sse_error_frame(is_responses, &err.to_string());
    if let Err(send_err) = tx.send(Ok(frame)).await {
        eprintln!("v4-transport stream error delivery dropped: {send_err}");
    }
}

async fn flush_tail_text(tx: &ChunkSender, buf: &mut PreCommitBuffer) -> bool {
    let Ok(tail) = std::str::from_utf8(&buf.pending) else {
        return true;
    };
    let scan = observe_sse_line_scan(&mut buf.current_event, Some(&mut buf.usage_acc), tail);
    if let Some(err_msg) = scan.terminal_error {
        eprintln!("v4-transport tail SSE terminal error: {err_msg}");
        buf.terminal_error = Some(err_msg);
    }
    let Some(tr) = buf.translator.as_deref_mut() else {
        return true;
    };
    send_all_chunks(tx, tr.translate_line(tail)).await
}

async fn flush_stream_tail(tx: &ChunkSender, buf: &mut PreCommitBuffer) {
    if tx.is_closed() || !flush_tail_text(tx, buf).await {
        return;
    }
    if let Some(tr) = buf.translator.as_deref_mut() {
        if !send_all_chunks(tx, tr.finish()).await {
            eprintln!("v4-transport translator finish chunk dropped on client close");
        }
    }
}

async fn run_stream_forwarder(
    tx: ChunkSender,
    settlement_tx: oneshot::Sender<StreamSettlement>,
    state_ok: SealedState<ProviderAttemptState>,
    mut buf: PreCommitBuffer,
) {
    let mut flush_tail = true;
    loop {
        let next_item = tokio::select! {
            biased;
            () = tx.closed() => break,
            item = buf.stream.next() => item,
        };
        let Some(chunk_res) = next_item else { break };
        match chunk_res {
            Ok(bytes) => {
                if !forward_one_chunk(&tx, &mut buf, bytes).await {
                    flush_tail = false;
                    break;
                }
            }
            Err(err) => {
                flush_tail = false;
                report_stream_read_error(&tx, buf.is_responses_output, err).await;
                break;
            }
        }
    }
    if flush_tail {
        flush_stream_tail(&tx, &mut buf).await;
    }
    if !settlement_tx.is_closed() {
        let settlement = StreamSettlement { usage: buf.usage_acc.finish(), terminal_error: buf.terminal_error.clone() };
        if let Err(unsent) = settlement_tx.send(settlement) {
            eprintln!("v4-transport stream settlement dropped after close: finish={:?}", unsent.usage.finish_reason);
        }
    }
    release_attempt(state_ok);
}

fn commit_streaming_outcome(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    mut buf: PreCommitBuffer,
) -> ProviderAttemptOutcome {
    let state_ok = match advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
        Ok(next) => next,
        Err(message) => return ProviderAttemptOutcome::TransportError { message },
    };
    let initial_chunks = if buf.translator.is_some() {
        std::mem::take(&mut buf.translated_initial)
    } else {
        std::mem::take(&mut buf.raw_chunks)
    };
    let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let (settlement_tx, settlement_rx) = oneshot::channel();
    tokio::spawn(run_stream_forwarder(tx, settlement_tx, state_ok, buf));
    ProviderAttemptOutcome::StreamingSuccess {
        status,
        initial_chunks,
        rx,
        settlement_rx,
    }
}

fn finalize_eof_buffered(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    mut buf: PreCommitBuffer,
) -> ProviderAttemptOutcome {
    if let Ok(tail) = std::str::from_utf8(&buf.pending) {
        let tail_scan =
            observe_sse_line_scan(&mut buf.current_event, Some(&mut buf.usage_acc), tail);
        if let Some(err_msg) = tail_scan.terminal_error {
            return fail_http_error(state, 502, err_msg);
        }
    }
    let all_bytes: Vec<u8> = buf.raw_chunks.into_iter().flatten().collect();
    let raw_text = match String::from_utf8(all_bytes) {
        Ok(text) => text,
        Err(err) => return fail_transport(state, format!("UPSTREAM_UTF8_ERROR: {err}")),
    };
    match fold_sse_to_completion_json(&raw_text) {
        Ok(body) => succeed_buffered(state, status, body, raw_text, true),
        Err(msg) => fail_transport(state, msg),
    }
}

enum PreCommitStep {
    Continue,
    ActiveProgress,
    TerminalError(String),
    Deliverable,
}

fn ingest_pre_commit_piece(buf: &mut PreCommitBuffer, piece: Vec<u8>) -> PreCommitStep {
    buf.pending.extend_from_slice(&piece);
    buf.raw_chunks.push(piece);
    let scan = scan_complete_sse_lines(
        &mut buf.pending,
        &mut buf.current_event,
        &mut buf.usage_acc,
        buf.translator.as_mut(),
        &mut buf.translated_initial,
    );
    if let Some(err_msg) = scan.terminal_error {
        return PreCommitStep::TerminalError(err_msg);
    }
    if scan.deliverable {
        return PreCommitStep::Deliverable;
    }
    if scan.active_progress {
        return PreCommitStep::ActiveProgress;
    }
    PreCommitStep::Continue
}

async fn run_pre_commit_loop(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    first_frame_ms: u64,
    max_deadline: tokio::time::Instant,
    mut buf: PreCommitBuffer,
) -> ProviderAttemptOutcome {
    let mut idle_deadline = (tokio::time::Instant::now() + Duration::from_millis(first_frame_ms)).min(max_deadline);
    loop {
        let Ok(next_opt) = tokio::time::timeout_at(idle_deadline, buf.stream.next()).await else {
            return fail_transport(state, "UPSTREAM_SSE_FIRST_FRAME_TIMEOUT: no deliverable frame".to_owned());
        };
        let Some(next_item) = next_opt else {
            return finalize_eof_buffered(state, status, buf);
        };
        let piece = match next_item {
            Ok(bytes) => bytes,
            Err(err) => return fail_transport(state, format!("UPSTREAM_STREAM_READ_ERROR: {err}")),
        };
        match ingest_pre_commit_piece(&mut buf, piece) {
            PreCommitStep::Continue => {}
            PreCommitStep::ActiveProgress => {
                idle_deadline = (tokio::time::Instant::now() + Duration::from_millis(first_frame_ms)).min(max_deadline);
            }
            PreCommitStep::TerminalError(err_msg) => return fail_http_error(state, 502, err_msg),
            PreCommitStep::Deliverable => return commit_streaming_outcome(state, status, buf),
        }
    }
}

/// Execute one upstream provider POST attempt with incremental SSE passthrough streaming.
pub async fn execute_streaming_attempt(auth: DispatchAuth, req: ProviderWireRequest) -> ProviderAttemptOutcome {
    execute_streaming_attempt_with_options(auth, req, None, false).await
}

/// Execute one upstream provider POST attempt with incremental cross-protocol SSE translation.
pub async fn execute_streaming_attempt_with_translator(
    auth: DispatchAuth, req: ProviderWireRequest, translator: Box<dyn SseLineTranslator>,
) -> ProviderAttemptOutcome {
    execute_streaming_attempt_with_options(auth, req, Some(translator), false).await
}

/// Execute one upstream streaming attempt with optional immediate commit on HTTP 200 SSE headers.
pub async fn execute_streaming_attempt_with_options(
    auth: DispatchAuth, req: ProviderWireRequest,
    translator: Option<Box<dyn SseLineTranslator>>, commit_on_sse_headers: bool,
) -> ProviderAttemptOutcome {
    let (state, request) = match build_and_prepare_attempt(auth, &req) {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let first_frame_ms = effective_first_frame_timeout_ms(&req);
    let now = tokio::time::Instant::now();
    let header_deadline = now + Duration::from_millis(first_frame_ms);
    let (state, resp) = match send_headers_with_deadline(state, request, header_deadline).await {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let status = resp.status().as_u16();
    let is_sse = is_sse_response(&resp);
    if !(200..300).contains(&status) { return handle_http_error(state, status, resp).await; }
    if !is_sse { return handle_non_sse_success(state, status, resp).await; }
    let is_resp = translator.as_ref().map_or_else(|| req.path.contains("/responses"), |t| t.is_responses_output());
    let stream = resp.bytes_stream().map(|res| res.map(|b| b.to_vec()));
    let buf = PreCommitBuffer::new(Box::pin(stream), translator, is_resp);
    if commit_on_sse_headers { return commit_streaming_outcome(state, status, buf); }
    let max_deadline = now + Duration::from_millis(pre_commit_cap_ms(first_frame_ms, req.timeout_ms.max(100)));
    run_pre_commit_loop(state, status, first_frame_ms, max_deadline, buf).await
}
