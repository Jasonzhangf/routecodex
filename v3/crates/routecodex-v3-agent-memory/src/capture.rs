use super::parse::{extract_entries, parse_terminal_memory_unit};
use super::{
    diagnostic, CapturedMemoryEntry, MemoryCaptureDiagnostic, MemoryCaptureReport,
    MemoryTerminalKind, MAX_BYTES_PER_RESPONSE, MAX_ENTRIES_PER_RESPONSE,
};
use crate::MAX_BYTES_PER_ENTRY;
use serde_json::Value;
use std::collections::BTreeMap;

pub fn capture_responses_json(
    response: &Value,
    host_id: &str,
    source_ref: &str,
) -> Result<MemoryCaptureReport, super::MemoryCaptureError> {
    if !responses_json_is_end_turn(response) {
        return Ok(MemoryCaptureReport::empty_for_bytes(0));
    }
    let mut report = MemoryCaptureReport::empty_for_bytes(0);
    let mut entry_count = 0usize;
    let mut entry_bytes = 0usize;
    for ((output_index, content_index), text) in response_output_text_parts(response) {
        report.merge(capture_text_with_budget(
            text,
            host_id,
            source_ref,
            &format!("o{output_index}-c{content_index}"),
            text.len(),
            &mut entry_count,
            &mut entry_bytes,
        ));
    }
    Ok(report)
}

pub fn capture_responses_chat(
    response: &Value,
    host_id: &str,
    source_ref: &str,
) -> Result<MemoryCaptureReport, super::MemoryCaptureError> {
    if !chat_json_is_end_turn(response) {
        return Ok(MemoryCaptureReport::empty_for_bytes(0));
    }
    let text = response
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Ok(capture_text(text, host_id, source_ref, 0, text.len()))
}

pub(crate) fn capture_text(
    text: &str,
    host_id: &str,
    source_ref: &str,
    output_unit_index: usize,
    bytes_seen: usize,
) -> MemoryCaptureReport {
    let mut entry_count = 0usize;
    let mut entry_bytes = 0usize;
    capture_text_with_budget(
        text,
        host_id,
        source_ref,
        &format!("u{output_unit_index}"),
        bytes_seen,
        &mut entry_count,
        &mut entry_bytes,
    )
}

fn capture_text_with_budget(
    text: &str,
    host_id: &str,
    source_ref: &str,
    output_unit_identity: &str,
    bytes_seen: usize,
    entry_count: &mut usize,
    total_bytes: &mut usize,
) -> MemoryCaptureReport {
    let parsed = parse_terminal_memory_unit(text);
    let mut diagnostics = parsed.diagnostics.clone();
    let mut captured = Vec::new();

    if parsed.found {
        if let Some(object) = parsed.object.as_ref() {
            let entries = extract_entries(object, &mut diagnostics);
            for (original_index, entry) in entries {
                if *entry_count >= MAX_ENTRIES_PER_RESPONSE {
                    diagnostics.push(diagnostic(
                        "memory_entry_overflow",
                        "memory entry count exceeds MAX_ENTRIES_PER_RESPONSE",
                        Some(original_index),
                    ));
                    continue;
                }
                let entry_bytes = serde_json::to_vec(&entry).unwrap_or_default().len();
                if entry_bytes > MAX_BYTES_PER_ENTRY {
                    diagnostics.push(diagnostic(
                        "memory_entry_overflow",
                        "memory entry exceeds MAX_BYTES_PER_ENTRY",
                        Some(original_index),
                    ));
                    continue;
                }
                if total_bytes.saturating_add(entry_bytes) > MAX_BYTES_PER_RESPONSE {
                    diagnostics.push(diagnostic(
                        "memory_entry_overflow",
                        "memory capture exceeds MAX_BYTES_PER_RESPONSE",
                        Some(original_index),
                    ));
                    continue;
                }
                *entry_count = (*entry_count).saturating_add(1);
                *total_bytes = (*total_bytes).saturating_add(entry_bytes);
                captured.push(CapturedMemoryEntry {
                    host_id: crate::stable_host_id(&format!(
                        "{host_id}-{source_ref}-{output_unit_identity}-e{original_index}"
                    )),
                    entry,
                    source_ref: source_ref.to_owned(),
                });
            }
        }
    }

    let bytes_after_strip = parsed.strip_range.map_or(bytes_seen, |(start, end)| {
        text[..start]
            .trim_end()
            .len()
            .saturating_add(text[end..].trim_start().len())
    });
    MemoryCaptureReport {
        captured,
        diagnostics,
        bytes_after_strip,
        memory_unit_found: parsed.found,
    }
}

pub fn strip_memory_envelope_from_text(text: &str, report: &MemoryCaptureReport) -> String {
    if !report.memory_unit_found {
        return text.to_owned();
    }
    let parsed = parse_terminal_memory_unit(text);
    if let Some((start, end)) = parsed.strip_range {
        let mut stripped =
            String::with_capacity(text.len().saturating_sub(end.saturating_sub(start)));
        stripped.push_str(&text[..start]);
        stripped.push_str(&text[end..]);
        stripped.trim_end().to_owned()
    } else {
        text.to_owned()
    }
}

/// Strip the declared memory envelope from one Responses output part's text
/// carrier. Only `output_text` parts carry captured memory text.
pub fn strip_memory_envelope_from_responses_output_part(
    part: &mut Value,
    report: &MemoryCaptureReport,
) {
    if !report.memory_unit_found {
        return;
    }
    if part.get("type").and_then(Value::as_str) == Some("output_text") {
        if let Some(Value::String(text)) = part.get_mut("text") {
            *text = strip_memory_envelope_from_text(text, report);
        }
    }
}

/// Strip the declared memory envelope from one Responses output item snapshot,
/// covering both content parts and a compact message-level `text` carrier.
pub fn strip_memory_envelope_from_responses_output_item(
    item: &mut Value,
    report: &MemoryCaptureReport,
) {
    if !report.memory_unit_found {
        return;
    }
    if let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) {
        for part in parts {
            strip_memory_envelope_from_responses_output_part(part, report);
        }
    }
    if item.get("type").and_then(Value::as_str) == Some("message") {
        if let Some(Value::String(text)) = item.get_mut("text") {
            *text = strip_memory_envelope_from_text(text, report);
        }
    }
}

pub fn strip_memory_envelope_from_responses_payload(
    payload: &mut Value,
    report: &MemoryCaptureReport,
) {
    if !report.memory_unit_found {
        return;
    }
    if let Some(items) = payload.get_mut("output").and_then(Value::as_array_mut) {
        for item in items {
            strip_memory_envelope_from_responses_output_item(item, report);
        }
    }
}

/// Terminal evidence diagram:
///
/// ```text
/// unobserved -- valid response.completed/response.done without an active tool --> accepted
/// unobserved -- invalid response.completed/response.done --------------------> rejected
/// unobserved -- response.incomplete|failed|cancelled|canceled ---------------> revoked
/// accepted/rejected -- response.incomplete|failed|cancelled|canceled ----------> revoked
/// accepted/rejected -- duplicate response.completed/response.done ------------> unchanged
/// revoked -- duplicate revoke ------------------------------------------------> revoked
/// any state -- ambiguous terminal declaration -------------------------------> revoked + diagnostic
/// any state -- unrelated/delta/output_text.done -------------------------------> unchanged
/// ```
///
/// This table is the sole event-name mapping. The accumulator's existing
/// `completed_event_seen` guard supplies the first-terminal transition and
/// prevents a later completion from restoring authorization after rejection,
/// revocation, or a revoked completion. Revocation from the accepted state keeps
/// the already-observed first completion text but closes authorization, so
/// `finalize` captures nothing and strips nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalEventAction {
    Complete,
    Revoke,
}

type TerminalEventRule = (&'static str, TerminalEventAction);

// @table:decisions object=MemoryTerminalEvent module=agent-memory
const TERMINAL_EVENT_RULES: &[TerminalEventRule] = &[
    ("response.completed", TerminalEventAction::Complete),
    ("response.done", TerminalEventAction::Complete),
    ("response.incomplete", TerminalEventAction::Revoke),
    ("response.failed", TerminalEventAction::Revoke),
    ("response.cancelled", TerminalEventAction::Revoke),
    ("response.canceled", TerminalEventAction::Revoke),
];

#[derive(Debug, Default)]
pub struct ResponsesSseAccumulator {
    delta_text: BTreeMap<(usize, usize), String>,
    done_text: BTreeMap<(usize, usize), String>,
    completed_texts: Vec<((usize, usize), String)>,
    terminal: Option<MemoryTerminalKind>,
    bytes_seen: usize,
    completed_event_seen: bool,
    diagnostics: Vec<MemoryCaptureDiagnostic>,
}

impl ResponsesSseAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed_event(&mut self, event: &Value) -> Result<(), super::MemoryCaptureError> {
        self.bytes_seen = self.bytes_seen.saturating_add(event.to_string().len());
        let event_type = event.get("type").and_then(Value::as_str);
        match event_type {
            Some("response.output_text.delta") => {
                if self.completed_event_seen {
                    return Ok(());
                }
                match event.get("delta").and_then(Value::as_str) {
                    Some(delta) => self
                        .delta_text
                        .entry(output_text_key(event))
                        .or_default()
                        .push_str(delta),
                    None => self.diagnostics.push(diagnostic(
                        "memory_sse_delta_invalid",
                        "response.output_text.delta must contain delta text",
                        None,
                    )),
                }
            }
            Some("response.output_text.done") => {
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    self.done_text
                        .insert(output_text_key(event), text.to_owned());
                }
            }
            Some(name) => self.observe_terminal(name, event, TERMINAL_EVENT_RULES),
            _ => {}
        }
        Ok(())
    }

    fn observe_terminal(&mut self, name: &str, event: &Value, rules: &[TerminalEventRule]) {
        match routecodex_v3_fsm::find_rule(rules, |(kind, _)| *kind == name) {
            Ok(None) => {}
            Ok(Some((_, TerminalEventAction::Complete))) => {
                if self.completed_event_seen {
                    return;
                }
                self.completed_event_seen = true;
                if terminal_completed_event(event) && !event_has_active_tool_output(event) {
                    self.completed_texts = completed_event_text_parts(event);
                    self.terminal = Some(MemoryTerminalKind::ResponsesCompletedEvent);
                }
            }
            Ok(Some((_, TerminalEventAction::Revoke))) => self.revoke_capture(),
            Err(code) => {
                // A caller may keep forwarding frames after a capture diagnostic.
                // Close authorization here so finalize cannot publish or strip.
                self.revoke_capture();
                self.diagnostics
                    .push(diagnostic(code, "ambiguous memory terminal event", None));
            }
        }
    }

    fn revoke_capture(&mut self) {
        self.completed_event_seen = true;
        self.terminal = None;
    }

    pub fn canonical_output_texts(&self) -> Vec<(usize, usize, String)> {
        let texts: Vec<((usize, usize), String)> = if !self.completed_texts.is_empty() {
            self.completed_texts.clone()
        } else if !self.done_text.is_empty() {
            self.done_text
                .iter()
                .map(|(key, text)| (*key, text.clone()))
                .collect()
        } else {
            self.delta_text
                .iter()
                .map(|(key, text)| (*key, text.clone()))
                .collect()
        };
        texts
            .into_iter()
            .map(|((output_index, content_index), text)| (output_index, content_index, text))
            .collect()
    }

    pub fn terminal_kind(&self) -> Option<MemoryTerminalKind> {
        self.terminal
    }

    pub fn finalize(self, host_id: &str, source_ref: &str) -> MemoryCaptureReport {
        match self.terminal {
            Some(_) => {
                let texts = self.canonical_output_texts();
                let mut report = MemoryCaptureReport::empty_for_bytes(0);
                let mut entry_count = 0usize;
                let mut entry_bytes = 0usize;
                for (output_index, content_index, text) in texts {
                    report.merge(capture_text_with_budget(
                        &text,
                        host_id,
                        source_ref,
                        &format!("o{output_index}-c{content_index}"),
                        text.len(),
                        &mut entry_count,
                        &mut entry_bytes,
                    ));
                }
                report.diagnostics.extend(self.diagnostics);
                report
            }
            None => MemoryCaptureReport {
                captured: Vec::new(),
                diagnostics: self.diagnostics,
                bytes_after_strip: self.bytes_seen,
                memory_unit_found: false,
            },
        }
    }
}

fn responses_json_is_end_turn(response: &Value) -> bool {
    if response.get("status").and_then(Value::as_str) != Some("completed") {
        return false;
    }
    if response_output_text_parts(response).is_empty() {
        return false;
    }
    !response_has_active_tool_output(response)
}

fn chat_json_is_end_turn(response: &Value) -> bool {
    response
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("stop")
}

fn response_output_text_parts(response: &Value) -> Vec<((usize, usize), &str)> {
    let mut parts = Vec::new();
    if let Some(items) = response.get("output").and_then(Value::as_array) {
        for (output_index, item) in items.iter().enumerate() {
            if let Some(content) = item.get("content").and_then(Value::as_array) {
                for (content_index, part) in content.iter().enumerate() {
                    if part.get("type").and_then(Value::as_str) == Some("output_text") {
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            parts.push(((output_index, content_index), text));
                        }
                    }
                }
            }
        }
    }
    parts
}

fn terminal_completed_event(event: &Value) -> bool {
    status_from_event(event) == Some("completed")
}

fn status_from_event(event: &Value) -> Option<&str> {
    event
        .get("status")
        .and_then(Value::as_str)
        .or_else(|| event.get("response").and_then(Value::as_str))
        .or_else(|| {
            event
                .get("response")
                .and_then(Value::as_object)
                .and_then(|object| object.get("status"))
                .and_then(Value::as_str)
        })
}

fn completed_event_text_parts(event: &Value) -> Vec<((usize, usize), String)> {
    let Some(response) = event.get("response") else {
        return Vec::new();
    };
    let Some(output) = response.get("output").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (output_index, item) in output.iter().enumerate() {
        let Some(content) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        for (content_index, part) in content.iter().enumerate() {
            if part.get("type").and_then(Value::as_str) == Some("output_text") {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push(((output_index, content_index), text.to_owned()));
                }
            }
        }
    }
    out
}

fn output_text_key(event: &Value) -> (usize, usize) {
    (
        event
            .get("output_index")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        event
            .get("content_index")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
    )
}

fn response_has_active_tool_output(response: &Value) -> bool {
    let Some(items) = response.get("output").and_then(Value::as_array) else {
        return false;
    };
    items.iter().any(|item| {
        matches!(
            item.get("type").and_then(Value::as_str),
            Some("function_call" | "web_search_call")
        )
    })
}

fn event_has_active_tool_output(event: &Value) -> bool {
    response_has_active_tool_output(event.get("response").unwrap_or(&Value::Null))
}

#[cfg(test)]
mod terminal_table_tests {
    use super::*;

    const ENVELOPE: &str = "{\"memory\":{\"entries\":[{\"schema\":\"routecodex.memory.raw-entry.v1\",\"category\":\"knowledge\",\"title\":\"Terminal table\",\"content\":\"Body\",\"tags\":[]}]}}";

    // Distinct bodies so coordinate/content assertions cannot pass by accident.
    const DELTA_BODY: &str = "Delta answer";
    const FIRST_BODY: &str = "First answer";
    const DUPLICATE_BODY: &str = "Duplicate answer";
    const LATER_BODY: &str = "Later completed answer";
    const LATER_DONE_BODY: &str = "Later done answer";

    fn with_envelope(prefix: &str) -> String {
        format!("{prefix}. {ENVELOPE}")
    }

    /// Single completion-event constructor: takes the wire event type and the
    /// output_text body, so each alias is a distinct literal case.
    fn completion_event(event_type: &str, body: &str) -> Value {
        serde_json::json!({
            "type": event_type,
            "response": {
                "status": "completed",
                "output": [{"type": "message", "content": [{"type": "output_text", "text": body}]}]
            }
        })
    }

    fn revoke_event(event_type: &str) -> Value {
        serde_json::json!({"type": event_type, "status": event_type.trim_start_matches("response.")})
    }

    fn feed_delta(accumulator: &mut ResponsesSseAccumulator, body: &str) {
        accumulator
            .feed_event(&serde_json::json!({
                "type": "response.output_text.delta",
                "output_index": 0,
                "content_index": 0,
                "delta": body
            }))
            .unwrap();
    }

    fn captured_body(report: &MemoryCaptureReport) -> String {
        report.captured[0].entry.content.clone()
    }

    #[test]
    fn conflicting_terminal_rules_close_capture_and_preserve_the_first_text() {
        let mut rules = TERMINAL_EVENT_RULES.to_vec();
        rules.push(("response.failed", TerminalEventAction::Complete));
        let mut stream = ResponsesSseAccumulator::new();
        let first = with_envelope(FIRST_BODY);
        stream
            .feed_event(&completion_event("response.completed", &first))
            .unwrap();
        stream.observe_terminal("response.failed", &revoke_event("response.failed"), &rules);
        stream
            .feed_event(&completion_event(
                "response.done",
                &with_envelope(LATER_BODY),
            ))
            .unwrap();
        assert_eq!(stream.terminal_kind(), None);
        assert_eq!(stream.canonical_output_texts(), [(0, 0, first)]);
        let report = stream.finalize("host", "sample/conflict");
        assert_eq!(report.diagnostics[0].code, "TABLE_RULE_AMBIGUOUS");
        assert!(!report.memory_unit_found);
        assert!(report.captured.is_empty());
    }

    #[test]
    fn each_completion_alias_and_each_late_revoke_close_authorization() {
        let first_payload = with_envelope(FIRST_BODY);
        let expected = vec![(0usize, 0usize, first_payload.clone())];

        // Each completion alias is a first valid completion in its own
        // independent accumulator: accepted, canonical coordinates and body
        // intact, exactly one memory entry captured from the completion text.
        for event_type in ["response.completed", "response.done"] {
            let mut accepted = ResponsesSseAccumulator::new();
            feed_delta(&mut accepted, DELTA_BODY);
            accepted
                .feed_event(&completion_event(event_type, &first_payload))
                .unwrap();
            assert_eq!(
                accepted.terminal_kind(),
                Some(MemoryTerminalKind::ResponsesCompletedEvent),
                "{event_type} as first valid completion must authorize capture"
            );
            assert_eq!(accepted.canonical_output_texts(), expected);
            let report = accepted.finalize("host", "sample/accepted");
            assert_eq!(report.captured.len(), 1);
            assert_eq!(captured_body(&report), "Body");

            // Each late-revoke event closes authorization on the accepted state
            // while keeping the first completion text, and a later valid
            // completion (different body) cannot restore it.
            for revoke_type in [
                "response.incomplete",
                "response.failed",
                "response.cancelled",
                "response.canceled",
            ] {
                let mut revoked = ResponsesSseAccumulator::new();
                feed_delta(&mut revoked, DELTA_BODY);
                revoked
                    .feed_event(&completion_event(event_type, &first_payload))
                    .unwrap();
                // A duplicate completion before the revoke cannot replace the
                // first completion text.
                revoked
                    .feed_event(&completion_event(
                        event_type,
                        &with_envelope(DUPLICATE_BODY),
                    ))
                    .unwrap();
                assert_eq!(
                    revoked.canonical_output_texts(),
                    expected,
                    "duplicate completion must not rewrite first text"
                );
                revoked.feed_event(&revoke_event(revoke_type)).unwrap();
                assert_eq!(revoked.terminal_kind(), None, "{revoke_type} must revoke");
                assert_eq!(
                    revoked.canonical_output_texts(),
                    expected,
                    "first completion body must survive revocation"
                );
                revoked
                    .feed_event(&completion_event(
                        "response.completed",
                        &with_envelope(LATER_BODY),
                    ))
                    .unwrap();
                assert_eq!(
                    revoked.terminal_kind(),
                    None,
                    "response.completed must not restore authorization after {revoke_type}"
                );
                revoked
                    .feed_event(&completion_event(
                        "response.done",
                        &with_envelope(LATER_DONE_BODY),
                    ))
                    .unwrap();
                assert_eq!(
                    revoked.terminal_kind(),
                    None,
                    "response.done must not restore authorization after {revoke_type}"
                );
                assert_eq!(
                    revoked.canonical_output_texts(),
                    expected,
                    "later completion must not rewrite canonical text"
                );
                let revoked_report = revoked.finalize("host", "sample/late-revoke");
                assert!(revoked_report.captured.is_empty());
                assert_eq!(revoked_report.memory_unit_found, false);
                assert_eq!(
                    strip_memory_envelope_from_text(&first_payload, &revoked_report),
                    first_payload
                );
            }
        }
    }

    #[test]
    fn non_accepted_first_terminal_cannot_be_restored_by_later_completion() {
        // Delta carries an envelope on purpose: if an unauthorized terminal
        // leaked through and canonical fell back to delta, capture would be
        // non-empty and `captured.is_empty()` would fail.
        let delta_payload = with_envelope(DELTA_BODY);
        let valid_payload = with_envelope(FIRST_BODY);
        let delta_trace = vec![(0usize, 0usize, delta_payload.clone())];

        let first_negative_cases: [(&str, Value); 3] = [
            (
                "invalid status completion",
                serde_json::json!({
                    "type": "response.completed",
                    "status": "failed",
                    "response": {"status": "failed"}
                }),
            ),
            (
                "active tool completion",
                serde_json::json!({
                    "type": "response.completed",
                    "response": {
                        "status": "completed",
                        "output": [{"type": "function_call", "name": "shell", "arguments": "{}"}]
                    }
                }),
            ),
            ("first negative revoke", revoke_event("response.cancelled")),
        ];

        for (case, first_terminal) in first_negative_cases {
            let mut accumulator = ResponsesSseAccumulator::new();
            feed_delta(&mut accumulator, &delta_payload);
            accumulator.feed_event(&first_terminal).unwrap();
            assert_eq!(
                accumulator.terminal_kind(),
                None,
                "{case} must not authorize capture"
            );

            // Later valid completions on both aliases must not restore it.
            accumulator
                .feed_event(&completion_event("response.completed", &valid_payload))
                .unwrap();
            assert_eq!(
                accumulator.terminal_kind(),
                None,
                "response.completed must not restore after {case}"
            );
            accumulator
                .feed_event(&completion_event("response.done", &valid_payload))
                .unwrap();
            assert_eq!(
                accumulator.terminal_kind(),
                None,
                "response.done must not restore after {case}"
            );
            assert_eq!(
                accumulator.canonical_output_texts(),
                delta_trace,
                "later completion must not rewrite canonical text after {case}"
            );

            let report = accumulator.finalize("host", "sample/not-accepted");
            assert!(report.captured.is_empty(), "{case} must capture nothing");
            assert_eq!(report.memory_unit_found, false);
            assert_eq!(
                strip_memory_envelope_from_text(&valid_payload, &report),
                valid_payload
            );
        }
    }
}
