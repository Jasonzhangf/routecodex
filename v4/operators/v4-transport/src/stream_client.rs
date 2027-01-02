//! Incremental upstream SSE streaming shell with pre-commit deliverable detection.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use crate::http_client::{
    advance_attempt, buffer_response_text, build_and_prepare_attempt, fail_http_error,
    fail_transport, is_sse_response, parse_non_sse_json, release_attempt, succeed_buffered,
    ProviderAttemptOutcome, ProviderWireRequest, StreamUsageSummary,
};
use crate::sse_fold::fold_sse_to_completion_json;
use crate::stream_observe::{
    observe_sse_line_scan, SsePreCommitScan, StreamUsageAccumulator,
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

/// Optional incremental SSE line translator hook decoupling `v4-transport` from `v4-protocol`.
pub trait SseLineTranslator: Send {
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
    translator: Option<Box<dyn SseLineTranslator>>,
}

impl PreCommitBuffer {
    fn new(stream: ByteStream, translator: Option<Box<dyn SseLineTranslator>>) -> Self {
        Self {
            stream,
            raw_chunks: Vec::new(),
            translated_initial: Vec::new(),
            pending: Vec::new(),
            current_event: None,
            usage_acc: StreamUsageAccumulator::default(),
            translator,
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
    let mut out_chunks = Vec::new();
    let scan = scan_complete_sse_lines(
        &mut buf.pending,
        &mut buf.current_event,
        &mut buf.usage_acc,
        buf.translator.as_mut(),
        &mut out_chunks,
    );
    if let Some(err_msg) = scan.terminal_error {
        eprintln!("v4-transport post-commit SSE terminal error: {err_msg}");
    }
    if buf.translator.is_some() {
        return send_all_chunks(tx, out_chunks).await;
    }
    tx.send(Ok(bytes)).await.is_ok()
}

async fn report_stream_read_error(tx: &ChunkSender, err: reqwest::Error) {
    let io_err = std::io::Error::new(std::io::ErrorKind::Other, err);
    if let Err(send_err) = tx.send(Err(io_err)).await {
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
    usage_tx: oneshot::Sender<StreamUsageSummary>,
    state_ok: SealedState<ProviderAttemptState>,
    mut buf: PreCommitBuffer,
) {
    loop {
        let next_item = tokio::select! {
            biased;
            () = tx.closed() => break,
            item = buf.stream.next() => item,
        };
        let Some(chunk_res) = next_item else {
            break;
        };
        match chunk_res {
            Ok(bytes) => {
                if !forward_one_chunk(&tx, &mut buf, bytes).await {
                    break;
                }
            }
            Err(err) => {
                report_stream_read_error(&tx, err).await;
                break;
            }
        }
    }
    flush_stream_tail(&tx, &mut buf).await;
    if !usage_tx.is_closed() {
        if let Err(unsent) = usage_tx.send(buf.usage_acc.finish()) {
            eprintln!(
                "v4-transport usage summary dropped after close: finish={:?}",
                unsent.finish_reason
            );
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
    let (usage_tx, usage_rx) = oneshot::channel();
    tokio::spawn(run_stream_forwarder(tx, usage_tx, state_ok, buf));
    ProviderAttemptOutcome::StreamingSuccess {
        status,
        initial_chunks,
        rx,
        usage_rx,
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
    PreCommitStep::Continue
}

async fn run_pre_commit_loop(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    deadline: tokio::time::Instant,
    mut buf: PreCommitBuffer,
) -> ProviderAttemptOutcome {
    loop {
        let next_opt = match tokio::time::timeout_at(deadline, buf.stream.next()).await {
            Ok(opt) => opt,
            Err(_) => {
                return fail_transport(
                    state,
                    "UPSTREAM_SSE_FIRST_FRAME_TIMEOUT: no deliverable frame".to_owned(),
                );
            }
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
            PreCommitStep::TerminalError(err_msg) => return fail_http_error(state, 502, err_msg),
            PreCommitStep::Deliverable => return commit_streaming_outcome(state, status, buf),
        }
    }
}

/// Execute one upstream provider POST attempt with incremental SSE passthrough streaming.
pub async fn execute_streaming_attempt(
    auth: DispatchAuth,
    req: ProviderWireRequest,
) -> ProviderAttemptOutcome {
    execute_streaming_attempt_inner(auth, req, None).await
}

/// Execute one upstream provider POST attempt with incremental cross-protocol SSE translation.
pub async fn execute_streaming_attempt_with_translator(
    auth: DispatchAuth,
    req: ProviderWireRequest,
    translator: Box<dyn SseLineTranslator>,
) -> ProviderAttemptOutcome {
    execute_streaming_attempt_inner(auth, req, Some(translator)).await
}

async fn execute_streaming_attempt_inner(
    auth: DispatchAuth,
    req: ProviderWireRequest,
    translator: Option<Box<dyn SseLineTranslator>>,
) -> ProviderAttemptOutcome {
    let (state, request) = match build_and_prepare_attempt(auth, &req) {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let deadline =
        tokio::time::Instant::now() + Duration::from_millis(effective_first_frame_timeout_ms(&req));
    let (state, resp) = match send_headers_with_deadline(state, request, deadline).await {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let status = resp.status().as_u16();
    let is_sse = is_sse_response(&resp);
    if !(200..300).contains(&status) {
        return handle_http_error(state, status, resp).await;
    }
    if !is_sse {
        return handle_non_sse_success(state, status, resp).await;
    }
    let stream = resp.bytes_stream().map(|res| res.map(|b| b.to_vec()));
    let buf = PreCommitBuffer::new(Box::pin(stream), translator);
    run_pre_commit_loop(state, status, deadline, buf).await
}
