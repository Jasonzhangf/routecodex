// @chip:circuit-pure
//! Pure zero-branch console classification circuit
//! (`routecodex.v3.server.console_classify`) backed by `@table:decisions`
//! rows and AppSDK combinational operators (`cmp`, `logic`, `mux`).
//!
//! The circuit owns the discrete console policy: provider failure action /
//! health classification and terminal event classification. The label, prefix
//! and provider-key composition helpers below are the same pure selection
//! surface; console rendering, locking and WebUI projection stay in the thin
//! IO shell in `console/impl_bulk.rs`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_config::table_fsm::{decide_one, ordered, select};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ConsoleTerminalEvent {
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ConsoleBodyTag {
    Json,
    Bytes,
    Sse,
    CommittedSse,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct V3ConsoleFailureFlags {
    pub switch_selected: bool,
    pub cooldown: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct V3ConsoleClassifyFacts {
    pub action: Option<String>,
    pub next_present: bool,
    pub health_state: Option<String>,
    pub status: u16,
    pub response_status: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct V3ConsoleFailurePort {
    flags: V3ConsoleFailureFlags,
    facts: V3ConsoleClassifyFacts,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3ConsoleClassifyOutput {
    pub switch_selected: bool,
    pub cooldown: bool,
    pub terminal_event: V3ConsoleTerminalEvent,
}

/// One switch-provider row: `(switch_action, next_present, switch_selected)`.
pub(crate) type V3ConsoleSwitchRow = (bool, bool, bool);

/// One cooldown row: `(cooldown_health, cooldown)`.
pub(crate) type V3ConsoleCooldownRow = (bool, bool);

/// One rejected terminal status row: `(matched_status, rejected)`.
pub(crate) type V3ConsoleTerminalRejectedRow = (Option<&'static str>, bool);

// @table:decisions object=ConsoleFailureActionClass module=server
pub(crate) const CONSOLE_SWITCH_ROWS: &[V3ConsoleSwitchRow] = &[
    (true, true, true),
    (true, false, false),
    (false, true, false),
    (false, false, false),
];

// @table:decisions object=ConsoleCooldownHealthClass module=server
pub(crate) const CONSOLE_COOLDOWN_ROWS: &[V3ConsoleCooldownRow] = &[(true, true), (false, false)];

// @table:decisions object=ConsoleTerminalRejectedStatus module=server
pub(crate) const TERMINAL_REJECTED_STATUS_ROWS: &[V3ConsoleTerminalRejectedRow] = &[
    (Some("error"), true),
    (Some("failed"), true),
    (Some("incomplete"), true),
    (None, false),
];

// @table:decisions object=ConsoleTransportLabel module=server
pub(crate) const CONSOLE_TRANSPORT_LABEL_ROWS: &[(V3ConsoleBodyTag, &str)] = &[
    (V3ConsoleBodyTag::Json, "json"),
    (V3ConsoleBodyTag::Bytes, "bytes"),
    (V3ConsoleBodyTag::Sse, "sse"),
    (V3ConsoleBodyTag::CommittedSse, "sse"),
];

// @table:decisions object=ConsoleCompleteLineGate module=server
/// Rows that suppress a complete-line console render: `(matched_status, rejected)`.
pub(crate) const COMPLETE_LINE_REJECTED_ROWS: &[(Option<&'static str>, bool)] =
    &[(Some("error"), true), (Some("failed"), true), (None, false)];

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3ConsoleClassifyColdPolicy {
    pub switch_rows: &'static [V3ConsoleSwitchRow],
    pub cooldown_rows: &'static [V3ConsoleCooldownRow],
    pub terminal_rejected_rows: &'static [V3ConsoleTerminalRejectedRow],
}

pub(crate) const DEFAULT_CONSOLE_CLASSIFY_COLD_POLICY: V3ConsoleClassifyColdPolicy =
    V3ConsoleClassifyColdPolicy {
        switch_rows: CONSOLE_SWITCH_ROWS,
        cooldown_rows: CONSOLE_COOLDOWN_ROWS,
        terminal_rejected_rows: TERMINAL_REJECTED_STATUS_ROWS,
    };

const _: () = assert!(std::mem::size_of::<V3ConsoleClassifyFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<V3ConsoleFailurePort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3ConsoleClassifyOutput>() <= 128);

fn chip_console_extract_failure_flags(
    cold: &V3ConsoleClassifyColdPolicy,
    facts: V3ConsoleClassifyFacts,
) -> Result<V3ConsoleFailurePort, String> {
    let action = facts.action.as_deref();
    let health_state = facts.health_state.as_deref();
    let switch_action = cmp::eq(action, Some("switch_provider"));
    let cooldown_health = cmp::eq(health_state, Some("cooldown"));
    let switch_selected = decide_one(
        cold.switch_rows,
        |(row_switch, row_next, _)| {
            logic::and(
                cmp::eq(*row_switch, switch_action),
                cmp::eq(*row_next, facts.next_present),
            )
        },
        |(_, _, selected)| *selected,
    )
    .map_err(|_| "Console switch-provider table ambiguous or incomplete".to_string())?;
    let cooldown = decide_one(
        cold.cooldown_rows,
        |(row_cooldown, _)| cmp::eq(*row_cooldown, cooldown_health),
        |(_, cooldown)| *cooldown,
    )
    .map_err(|_| "Console cooldown table ambiguous or incomplete".to_string())?;
    Ok(V3ConsoleFailurePort {
        flags: V3ConsoleFailureFlags {
            switch_selected,
            cooldown,
        },
        facts,
    })
}

fn chip_console_project_terminal_event(
    cold: &V3ConsoleClassifyColdPolicy,
    port: V3ConsoleFailurePort,
) -> Result<V3ConsoleClassifyOutput, String> {
    let status_error = cmp::ge(port.facts.status, 400);
    let response_status = port.facts.response_status.as_deref();
    let response_error = ordered(cold.terminal_rejected_rows, |(row_status, _)| {
        row_status
            .map(|expected| cmp::eq(Some(expected), response_status))
            .unwrap_or(true)
    })
    .map(|(_, rejected)| *rejected)
    .unwrap_or(false);
    let failed = logic::or(status_error, response_error);
    let terminal_event = mux::mux2(
        failed,
        V3ConsoleTerminalEvent::Failed,
        V3ConsoleTerminalEvent::Completed,
    );
    Ok(V3ConsoleClassifyOutput {
        switch_selected: port.flags.switch_selected,
        cooldown: port.flags.cooldown,
        terminal_event,
    })
}

#[compile_chips(typed)]
pub(crate) fn v3_server_console_classify_circuit(
) -> impl CompositeChip<V3ConsoleClassifyColdPolicy, V3ConsoleClassifyFacts, V3ConsoleClassifyOutput>
{
    StaticChain::bind_chips(
        "routecodex.v3.server.console_classify",
        "console-classify-facts",
        "console-classify-output",
        [
            Chip::new(
                "extract_failure_flags",
                "console-classify-facts",
                "console-failure-port",
                Effect::Pure,
                chip_console_extract_failure_flags,
            ),
            Chip::new(
                "project_terminal_event",
                "console-failure-port",
                "console-classify-output",
                Effect::Pure,
                chip_console_project_terminal_event,
            ),
        ],
    )
}

/// Whether the sampled health state reports a cooled-down provider.
pub(crate) fn is_cooldown(health_state: Option<&str>) -> bool {
    cmp::eq(health_state, Some("cooldown"))
}

/// Project the provider failure action / health flags from the sampled facts.
pub(crate) fn failure_flags(
    action: Option<&str>,
    next_present: bool,
    health_state: Option<&str>,
) -> V3ConsoleFailureFlags {
    let output = v3_server_console_classify_circuit()
        .run(
            &DEFAULT_CONSOLE_CLASSIFY_COLD_POLICY,
            V3ConsoleClassifyFacts {
                action: action.map(str::to_string),
                next_present,
                health_state: health_state.map(str::to_string),
                status: 0,
                response_status: None,
            },
        )
        .expect("Console failure action decision table must resolve");
    V3ConsoleFailureFlags {
        switch_selected: output.switch_selected,
        cooldown: output.cooldown,
    }
}

/// Combine a route scope and model scope into the console prefix label.
pub(crate) fn combine_route_model(a: &str, b: &str) -> String {
    let a_dash = cmp::eq(a, "-");
    let b_dash = cmp::eq(b, "-");
    mux::mux2_lazy(
        logic::and(a_dash, b_dash),
        (a, b),
        |(_, _)| "-".to_string(),
        |(a, b)| {
            mux::mux2_lazy(
                b_dash,
                (a, b),
                |(a, _)| a.to_string(),
                |(a, b)| mux::mux2_lazy(a_dash, b, |b| b.to_string(), |b| format!("{a}:{b}")),
            )
        },
    )
}

/// Split a `provider:alias:model` key into its three optional parts.
pub(crate) fn parse_provider_key(
    provider_key: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>) {
    let trimmed = provider_key.unwrap_or("");
    let empty = trimmed.trim().is_empty();
    let parts: Vec<&str> = trimmed.trim().split(':').collect();
    let len = parts.len();
    let provider = mux::mux2_lazy(empty, (), |_| None, |_| Some(parts[0].to_string()));
    let alias = mux::mux2_lazy(
        cmp::eq(len, 3),
        parts.as_slice(),
        |parts| Some(parts[1].to_string()),
        |_| None,
    );
    let model = mux::mux2_lazy(
        cmp::eq(len, 2),
        parts.as_slice(),
        |parts| Some(parts[1].to_string()),
        |parts| {
            mux::mux2_lazy(
                cmp::ge(len, 3),
                parts,
                |parts| Some(parts[2].to_string()),
                |_| None,
            )
        },
    );
    (provider, alias, model)
}

/// Project the upstream status suffix when the provider status differs from the
/// response status; otherwise return an empty suffix.
pub(crate) fn upstream_status_suffix(response_status: u16, provider_status: Option<u16>) -> String {
    let differs = provider_status.is_some_and(|up| cmp::ne(up, response_status));
    let suffix = provider_status
        .map(|up| format!(" upstreamStatus={up}"))
        .unwrap_or_default();
    mux::mux2_lazy(differs, suffix, |s| s, |_| String::new())
}

/// A legal business `incomplete` terminal (for example `content_filter` or a
/// length stop) is a provider terminal, not a provider failure.
pub(crate) fn is_legal_incomplete(response_status: Option<&str>) -> bool {
    response_status.is_some_and(|status| status.trim().eq_ignore_ascii_case("incomplete"))
}

/// Transport label projected from a direct frame body tag.
pub(crate) fn transport_label_for_body(tag: V3ConsoleBodyTag) -> &'static str {
    select(CONSOLE_TRANSPORT_LABEL_ROWS, |(row_tag, _)| {
        cmp::eq(*row_tag, tag)
    })
    .map(|(_, label)| *label)
    .unwrap_or("json")
}

/// Whether a complete-line console render may be emitted for this response.
pub(crate) fn should_emit_complete_line(status: u16, response_status: Option<&str>) -> bool {
    let status_error = cmp::ge(status, 400);
    let rejected = ordered(COMPLETE_LINE_REJECTED_ROWS, |(row_status, _)| {
        row_status
            .map(|expected| cmp::eq(Some(expected), response_status))
            .unwrap_or(true)
    })
    .map(|(_, rejected)| *rejected)
    .unwrap_or(false);
    logic::and(logic::not(status_error), logic::not(rejected))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(facts: V3ConsoleClassifyFacts) -> V3ConsoleClassifyOutput {
        v3_server_console_classify_circuit()
            .run(&DEFAULT_CONSOLE_CLASSIFY_COLD_POLICY, facts)
            .expect("console classify circuit must resolve")
    }

    #[test]
    fn classifies_switch_provider_with_next_provider() {
        let output = run(V3ConsoleClassifyFacts {
            action: Some("switch_provider".to_string()),
            next_present: true,
            health_state: Some("ok".to_string()),
            status: 200,
            response_status: Some("completed".to_string()),
        });
        assert!(output.switch_selected);
        assert!(!output.cooldown);
        assert_eq!(output.terminal_event, V3ConsoleTerminalEvent::Completed);
    }

    #[test]
    fn classifies_cooldown_health_state() {
        let output = run(V3ConsoleClassifyFacts {
            action: Some("retry".to_string()),
            next_present: false,
            health_state: Some("cooldown".to_string()),
            status: 429,
            response_status: Some("error".to_string()),
        });
        assert!(!output.switch_selected);
        assert!(output.cooldown);
        assert_eq!(output.terminal_event, V3ConsoleTerminalEvent::Failed);
    }

    #[test]
    fn terminal_fails_on_status_or_error_response_status() {
        let server_error = run(V3ConsoleClassifyFacts {
            action: None,
            next_present: false,
            health_state: None,
            status: 503,
            response_status: None,
        });
        assert_eq!(server_error.terminal_event, V3ConsoleTerminalEvent::Failed);

        let incomplete = run(V3ConsoleClassifyFacts {
            action: None,
            next_present: false,
            health_state: None,
            status: 200,
            response_status: Some("incomplete".to_string()),
        });
        assert_eq!(incomplete.terminal_event, V3ConsoleTerminalEvent::Failed);
    }

    #[test]
    fn combines_route_model_and_provider_label() {
        assert_eq!(combine_route_model("-", "-"), "-");
        assert_eq!(combine_route_model("-", "gpt-4o"), "gpt-4o");
        assert_eq!(combine_route_model("pool-a", "-"), "pool-a");
        assert_eq!(combine_route_model("pool-a", "gpt-4o"), "pool-a:gpt-4o");

        let (p, a, m) = parse_provider_key(Some("openai:key-1:gpt-4o"));
        assert_eq!(p, Some("openai".to_string()));
        assert_eq!(a, Some("key-1".to_string()));
        assert_eq!(m, Some("gpt-4o".to_string()));
        let (p, a, m) = parse_provider_key(Some("openai:gpt-4o"));
        assert_eq!(p, Some("openai".to_string()));
        assert_eq!(a, None);
        assert_eq!(m, Some("gpt-4o".to_string()));

        assert_eq!(
            upstream_status_suffix(200, Some(503)),
            " upstreamStatus=503"
        );
        assert_eq!(upstream_status_suffix(200, Some(200)), "");
        assert!(is_legal_incomplete(Some("Incomplete")));
        assert!(!is_legal_incomplete(Some("failed")));
        assert!(transport_label_for_body(V3ConsoleBodyTag::CommittedSse) == "sse");
        assert!(should_emit_complete_line(200, Some("completed")));
        assert!(!should_emit_complete_line(400, None));
        assert!(!should_emit_complete_line(200, Some("error")));
    }
}
