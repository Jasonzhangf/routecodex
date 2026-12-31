use serde_json::Value;

/// Protocol-independent envelope of a relay provider-failure output.
///
/// All four relay codecs project a provider failure the same way: a typed
/// Error06 operator fault wins over the client projection and yields an
/// internal 599 with no client body, otherwise the terminal Error06 projection
/// supplies the client status and body. Only the protocol output type and its
/// wire field names differ, so the decision lives here once and each codec maps
/// these values into its own output struct.
pub(crate) struct RelayFailureOutput {
    pub(crate) status: u16,
    pub(crate) terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub(crate) body: Value,
    pub(crate) node_trace: Vec<&'static str>,
    pub(crate) error_chain: Option<Vec<&'static str>>,
    pub(crate) diagnostic_source: routecodex_v3_error::V3Error01SourceRaised,
    pub(crate) diagnostic_cause: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub(crate) error_class: Option<&'static str>,
    pub(crate) error_detail: Option<String>,
}

/// Assemble the shared part of a terminal relay provider-failure output.
///
/// `missing_projection` stays per-codec so each protocol keeps its own
/// `expect` wording. `error_class` / `error_detail` are only consumed by the
/// OpenAI Chat projection; the other codecs ignore them.
pub(crate) fn assemble_relay_failure_output(
    error_operator_fault: Option<crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault>,
    terminal_projection: Option<routecodex_v3_error::V3Error06ClientProjected>,
    terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    mut node_trace: Vec<&'static str>,
    missing_projection: &'static str,
) -> RelayFailureOutput {
    if let Some(fault) = error_operator_fault {
        return RelayFailureOutput {
            status: 599,
            terminal_disposition: Some(
                crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                    terminal_disposition,
                    None,
                ),
            ),
            body: Value::Null,
            node_trace,
            error_chain: None,
            diagnostic_source: *fault.policy_failure,
            diagnostic_cause: fault.original_source.map(|s| *s),
            error_class: None,
            error_detail: None,
        };
    }
    let projected = terminal_projection.expect(missing_projection).into_view();
    node_trace.push("V3Error06ClientProjected");
    RelayFailureOutput {
        status: projected.status,
        terminal_disposition,
        body: projected.body,
        node_trace,
        error_chain: Some(projected.chain.to_vec()),
        diagnostic_source: projected.diagnostic_source,
        diagnostic_cause: None,
        error_class: Some(projected.error_class),
        error_detail: Some(projected.error_detail),
    }
}

/// Assemble the shared part of a local (non-provider-attempt) error projection.
pub(crate) fn assemble_local_error_output(
    projected: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
    mut node_trace: Vec<&'static str>,
    extend_error_chain: bool,
    terminal_disposition_on_ok: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
) -> RelayFailureOutput {
    match projected {
        Ok(projected) => {
            if extend_error_chain {
                node_trace.extend(routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS);
            }
            let projected = projected.into_view();
            RelayFailureOutput {
                status: projected.status,
                terminal_disposition: terminal_disposition_on_ok,
                body: projected.body,
                node_trace,
                error_chain: Some(projected.chain.to_vec()),
                diagnostic_source: projected.diagnostic_source,
                diagnostic_cause: None,
                error_class: Some(projected.error_class),
                error_detail: Some(projected.error_detail),
            }
        }
        Err(fault) => RelayFailureOutput {
            status: 599,
            terminal_disposition: Some(
                routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
            ),
            body: Value::Null,
            node_trace,
            error_chain: None,
            diagnostic_source: *fault.policy_failure,
            diagnostic_cause: fault.original_source.map(|s| *s),
            error_class: None,
            error_detail: None,
        },
    }
}
