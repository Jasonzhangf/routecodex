use crate::webui_observability::{
    v3_obs_error_projection_for_direct_frame, v3_obs_lane_holds_typed_error06,
    V3ObsErrorProjection, V3ObsEventType,
};
use crate::*;
use pipeline_runtime::ontology::CompositeChip;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct V3ConsoleEmissionContext {
    pub(crate) state: Arc<V3ListenerState>,
    pub(crate) entry_protocol: String,
    pub(crate) endpoint: String,
    pub(crate) request_identity: V3AllocatedRequestIdentity,
    pub(crate) identity: V3ConsoleLogIdentity,
    pub(crate) realtime_provider_failure_event_keys: Arc<Mutex<BTreeSet<String>>>,
    pub(crate) realtime_route_selection_keys: Arc<Mutex<BTreeSet<String>>>,
}

pub(crate) struct V3PendingRequestCancelGuard {
    context: V3ConsoleEmissionContext,
    armed: bool,
}

impl V3PendingRequestCancelGuard {
    pub(crate) fn arm(context: V3ConsoleEmissionContext) -> Self {
        Self {
            context,
            armed: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for V3PendingRequestCancelGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let request_key = crate::webui_observability::build_v3_obs_request_key(
            self.context.state.server.port,
            &self.context.request_identity.request_id,
        );
        if self
            .context
            .state
            .webui_observability
            .is_request_terminal(&request_key)
        {
            return;
        }
        if let Err(error) = record_v3_webui_event_for_context(
            &self.context,
            V3ObsEventType::Cancelled,
            &V3RuntimeObservability::default(),
        ) {
            emit_v3_webui_projection_failure(&self.context, &error);
        }
    }
}

pub(crate) async fn run_with_v3_pending_cancel_guard<T, Fut>(
    context: V3ConsoleEmissionContext,
    fut: Fut,
) -> T
where
    Fut: std::future::Future<Output = T>,
{
    let mut guard = V3PendingRequestCancelGuard::arm(context);
    let output = fut.await;
    guard.disarm();
    output
}

pub(crate) fn build_v3_console_emission_context(
    state: &Arc<V3ListenerState>,
    entry_protocol: &str,
    endpoint: &str,
    request_identity: &V3AllocatedRequestIdentity,
    headers: &HeaderMap,
    payload: &Value,
) -> V3ConsoleEmissionContext {
    let identity =
        resolve_v3_console_log_identity_from_parts(headers, payload, &request_identity.request_id);
    let context = V3ConsoleEmissionContext {
        state: Arc::clone(state),
        entry_protocol: entry_protocol.to_string(),
        endpoint: endpoint.to_string(),
        request_identity: request_identity.clone(),
        identity,
        realtime_provider_failure_event_keys: Arc::new(Mutex::new(BTreeSet::new())),
        realtime_route_selection_keys: Arc::new(Mutex::new(BTreeSet::new())),
    };
    // Typed WebUI projection: request started (typed side-channel; route/model/
    // provider unknown until routing, so only scope + identity are recorded).
    if let Err(error) = record_v3_webui_started_for_context(&context) {
        emit_v3_webui_projection_failure(&context, &error);
    }
    context
}

// WebUI projection helpers (build_v3_webui_meta_for_context,
// emit_v3_webui_projection_failure, record_v3_webui_event_for_context,
// record_v3_webui_error_for_context, record_v3_webui_started_for_context,
// record_v3_webui_provider_failure) now live in console/impl_webui_projection.rs.
// They are the single ingress path used by every V3 listener; calling them
// elsewhere is a module-boundary violation.

pub(crate) fn emit_v3_provider_observability_console_lines(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
) {
    if !context.state.console_enabled {
        return;
    }
    let identity = context.identity.clone();
    let route = resolve_v3_console_route_projection(observability);
    for event in &observability.provider_failure_events {
        let already_projected = context
            .realtime_provider_failure_event_keys
            .lock()
            .expect("V3 console provider-failure dedupe mutex poisoned")
            .contains(&format_v3_provider_failure_console_event_key(event));
        emit_v3_provider_failure_console_event(context, observability, event);
        if !already_projected {
            record_v3_webui_provider_failure(context, observability, event);
        }
        let flags = crate::console_chip::failure_flags(
            Some(event.action.as_str()),
            event.next_provider_key.is_some(),
            Some(event.health_state.as_str()),
        );
        if flags.cooldown {
            context
                .state
                .realtime_cooled_provider_keys
                .lock()
                .expect("V3 console cooled-provider mutex poisoned")
                .insert(
                    event.provider_key.clone(),
                    event
                        .cooldown_until_ms
                        .expect("V3 cooldown observation missing cooldown deadline"),
                );
        }
    }
    if let Some(provider_key) = observability.provider_key.as_deref() {
        let same_observation_is_still_cooldown =
            observability.provider_failure_events.iter().any(|event| {
                event.provider_key == provider_key
                    && crate::console_chip::is_cooldown(Some(event.health_state.as_str()))
            });
        let recovered_next_probe_at_ms = if same_observation_is_still_cooldown {
            None
        } else {
            context
                .state
                .realtime_cooled_provider_keys
                .lock()
                .expect("V3 console cooled-provider mutex poisoned")
                .remove(provider_key)
        };
        if let Some(next_probe_at_ms) = recovered_next_probe_at_ms {
            let content = format_v3_console_timed_content(
                "[provider-recovered]",
                &format!(
                    "{} next probe at {}",
                    format_v3_console_provider_target(observability),
                    format_v3_console_probe_time(next_probe_at_ms)
                ),
            );
            let human_prefix = format_v3_console_human_prefix_for_observability(
                &context.state.server.port.to_string(),
                &context.entry_protocol,
                identity.project_path.as_deref(),
                observability,
                &route.label,
            );
            let line = if human_prefix.is_empty() {
                content
            } else {
                format!("{human_prefix} {content}")
            };
            append_v3_human_console_line(&context.state, &line);
            eprintln!("{line}");
        }
    }
}

fn format_v3_console_probe_time(epoch_ms: u64) -> String {
    let seconds = (epoch_ms / 1000) as libc::time_t;
    let millis = epoch_ms % 1000;
    let timestamp = format_v3_tm(seconds, false)
        .expect("V3 cooldown observation probe deadline must be formatable");
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        timestamp.year,
        timestamp.month,
        timestamp.day,
        timestamp.hour,
        timestamp.minute,
        timestamp.second,
        millis
    )
}

pub(crate) fn build_v3_route_selection_event_sink(
    context: &V3ConsoleEmissionContext,
) -> V3RuntimeRouteSelectionEventSink {
    let context = context.clone();
    Arc::new(move |observability| {
        emit_v3_request_route_hit_console_line_for_observability(&context, observability);
        // Typed WebUI projection: route selected (typed side-channel only).
        if let Err(error) = record_v3_webui_event_for_context(
            &context,
            V3ObsEventType::RouteSelected,
            observability,
        ) {
            emit_v3_webui_projection_failure(&context, &error);
        }
    })
}

pub(crate) fn has_v3_realtime_route_selection_console_event(
    context: &V3ConsoleEmissionContext,
) -> bool {
    !context
        .realtime_route_selection_keys
        .lock()
        .expect("V3 console route-selection dedupe mutex poisoned")
        .is_empty()
}

pub(crate) fn mark_v3_route_selection_console_event_once(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
) -> bool {
    let key = format_v3_route_selection_console_event_key(observability);
    context
        .realtime_route_selection_keys
        .lock()
        .expect("V3 console route-selection dedupe mutex poisoned")
        .insert(key)
}

pub(crate) fn format_v3_route_selection_console_event_key(
    observability: &V3RuntimeObservability,
) -> String {
    format!(
        "{}|{}|{}|{}",
        observability.routing_group_id.as_deref().unwrap_or("-"),
        observability.pool_id.as_deref().unwrap_or("-"),
        observability.provider_key.as_deref().unwrap_or("-"),
        observability.model_id.as_deref().unwrap_or("-")
    )
}

pub(crate) fn build_v3_provider_failure_event_sink(
    context: &V3ConsoleEmissionContext,
) -> V3RuntimeProviderFailureEventSink {
    let context = context.clone();
    Arc::new(move |observability, event| {
        emit_v3_provider_failure_console_event(&context, observability, event);
        // Typed WebUI projection: persist the raw HTTP status (e.g. 502/503)
        // into the non-terminal attempt event so error facets and the requests
        // table show it without closing the request lifecycle.
        record_v3_webui_provider_failure(&context, observability, event);
        // Typed WebUI projection: provider switched (mirrors the console
        // switch_provider discriminator; only when a next provider was chosen).
        let flags = crate::console_chip::failure_flags(
            Some(event.action.as_str()),
            event.next_provider_key.is_some(),
            Some(event.health_state.as_str()),
        );
        if flags.switch_selected {
            if let Err(error) = record_v3_webui_event_for_context(
                &context,
                V3ObsEventType::ProviderSwitched,
                observability,
            ) {
                emit_v3_webui_projection_failure(&context, &error);
            }
        }
    })
}

pub(crate) fn emit_v3_provider_failure_console_event(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
    event: &V3RuntimeProviderFailureObservation,
) {
    if !context.state.console_enabled {
        return;
    }
    if !mark_v3_provider_failure_console_event_once(context, event) {
        return;
    }
    let identity = context.identity.clone();
    let route = resolve_v3_console_route_projection(observability);
    let event_observability =
        build_v3_console_provider_failure_event_observability(observability, event);
    let error_content =
        format_v3_provider_failure_console_content(&context.request_identity.request_id, event);
    let error_content_str = error_content.as_str();
    let error_human_prefix = format_v3_console_human_prefix_for_observability(
        &context.state.server.port.to_string(),
        &context.entry_protocol,
        identity.project_path.as_deref(),
        &event_observability,
        &route.label,
    );
    let colorized_error = colorize_v3_single_error_console_line(
        &error_human_prefix,
        &colorize_v3_provider_failure_console_content(error_content_str, event),
    );
    append_v3_human_console_line(&context.state, &colorized_error);
    eprintln!("{colorized_error}");
}

pub(crate) fn mark_v3_provider_failure_console_event_once(
    context: &V3ConsoleEmissionContext,
    event: &V3RuntimeProviderFailureObservation,
) -> bool {
    let key = format_v3_provider_failure_console_event_key(event);
    context
        .realtime_provider_failure_event_keys
        .lock()
        .expect("V3 console provider-failure dedupe mutex poisoned")
        .insert(key)
}

pub(crate) fn format_v3_provider_failure_console_event_key(
    event: &V3RuntimeProviderFailureObservation,
) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}",
        event.provider_key,
        event.status,
        event.failure_count,
        event.health_state,
        event.action,
        event.next_provider_key.as_deref().unwrap_or("-"),
        event.message
    )
}

pub(crate) fn build_v3_console_provider_failure_event_observability(
    observability: &V3RuntimeObservability,
    event: &V3RuntimeProviderFailureObservation,
) -> V3RuntimeObservability {
    let mut event_observability = observability.clone();
    event_observability.provider_id = Some(event.provider_id.clone());
    event_observability.auth_alias = event.auth_alias.clone();
    event_observability.provider_key = Some(event.provider_key.clone());
    event_observability.model_id = Some(event.model_id.clone());
    event_observability.wire_model = Some(event.model_id.clone());
    event_observability.provider_status = Some(event.status);
    event_observability
}

pub(crate) fn format_v3_provider_failure_console_content(
    request_id: &str,
    event: &V3RuntimeProviderFailureObservation,
) -> String {
    let provider = format_v3_console_provider_key_label(&event.provider_key);
    let next = event
        .next_provider_key
        .as_deref()
        .map(format_v3_console_provider_key_label)
        .unwrap_or_else(|| "-".to_string());
    let mut fields = format!(
        "req={} target={} model={} result={} next={} causeStatus={} failures={} health={}",
        request_id,
        provider,
        event.model_id,
        event.action,
        next,
        event.status,
        event.failure_count,
        event.health_state
    );
    if let Some(cooldown_until_ms) = event.cooldown_until_ms {
        fields.push_str(&format!(" cooldownUntilMs={cooldown_until_ms}"));
    }
    if let Some(wait_ms) = event.wait_ms {
        fields.push_str(&format!(" waitMs={wait_ms}"));
    }
    if let Some(error_type) = event.error_type.as_deref() {
        fields.push_str(&format!(" type={error_type}"));
    }
    if let Some(external_error_kind) = event.external_error_kind.as_deref() {
        fields.push_str(&format!(" external={external_error_kind}"));
    }
    if let Some(external_error_code) = event.external_error_code.as_deref() {
        fields.push_str(&format!(" externalCode={external_error_code}"));
    }
    if let Some(external_error_status) = event.external_error_status {
        fields.push_str(&format!(" externalStatus={external_error_status}"));
    }
    if let Some(internal_code) = event.internal_code.as_deref() {
        fields.push_str(&format!(" internalCode={internal_code}"));
    }
    fields.push_str(&format!(
        " message={}",
        format_v3_console_single_line_message(&event.message)
    ));
    format_v3_console_timed_content("❌ [provider-error]", &fields)
}

pub(crate) fn colorize_v3_provider_failure_console_content(
    content: &str,
    event: &V3RuntimeProviderFailureObservation,
) -> String {
    if !is_v3_console_color_enabled() {
        return content.to_string();
    }

    let provider = format_v3_console_provider_key_label(&event.provider_key);
    let target = event
        .next_provider_key
        .as_deref()
        .map(format_v3_console_provider_key_label)
        .unwrap_or_else(|| "-".to_string());
    let mut colorized = content.to_string();
    for token in [format!("target={provider}")] {
        colorized = colorized.replace(
            &token,
            &format!("{ANSI_ERROR_TEXT_WHITE}{token}{ANSI_ERROR_RED}"),
        );
    }
    if target != "-" {
        let token = format!("next={target}");
        colorized = colorized.replace(&token, &format!("{ANSI_RESET}{token}{ANSI_ERROR_RED}"));
    }
    let error_code_tokens = [
        Some(format!("causeStatus={}", event.status)),
        event
            .external_error_code
            .as_deref()
            .map(|code| format!("externalCode={code}")),
        event
            .external_error_status
            .map(|status| format!("externalStatus={status}")),
        event
            .internal_code
            .as_deref()
            .map(|code| format!("internalCode={code}")),
    ];
    for token in error_code_tokens.into_iter().flatten() {
        colorized = colorized.replace(
            &token,
            &format!("{ANSI_ERROR_TEXT_WHITE}{token}{ANSI_ERROR_RED}"),
        );
    }
    colorized
}

pub(crate) struct V3ConsoleRequestHeadline<'a> {
    pub(crate) endpoint: &'a str,
    pub(crate) route: &'a str,
    pub(crate) target: &'a str,
    pub(crate) reason: &'a str,
    pub(crate) request_identity: &'a V3AllocatedRequestIdentity,
}

pub(crate) fn render_v3_request_console_block(headline: &V3ConsoleRequestHeadline<'_>) -> String {
    format_v3_console_timed_content(
        &format!("▶ [{}]", headline.endpoint),
        &format!(
            "{} route={} target={} reason={}",
            format_v3_console_request_count(headline.request_identity),
            headline.route,
            headline.target,
            headline.reason
        ),
    )
}

pub(crate) struct V3ConsoleResponseHeadline<'a> {
    pub(crate) endpoint: &'a str,
    pub(crate) status: u16,
    pub(crate) response_status: &'a str,
    pub(crate) finish_reason: &'a str,
    pub(crate) elapsed_ms: f64,
    pub(crate) reason: &'a str,
    pub(crate) usage: Option<&'a str>,
    pub(crate) internal_timing: &'a str,
    pub(crate) external_timing: &'a str,
    pub(crate) transport: &'a str,
    pub(crate) request_identity: &'a V3AllocatedRequestIdentity,
}

pub(crate) fn render_v3_response_console_block(headline: &V3ConsoleResponseHeadline<'_>) -> String {
    let mut fields = format!(
        "{} status={} responseStatus={} finish_reason={} elapsedMs={:.1} reason={}",
        format_v3_console_request_count(headline.request_identity),
        headline.status,
        headline.response_status,
        headline.finish_reason,
        headline.elapsed_ms,
        headline.reason,
    );
    if let Some(usage) = headline.usage.filter(|value| !value.is_empty()) {
        fields.push(' ');
        fields.push_str(usage);
    }
    fields.push_str(&format!(
        " time_i={} time_e={} time_t={:.1}ms transport={}",
        headline.internal_timing, headline.external_timing, headline.elapsed_ms, headline.transport
    ));
    format_v3_console_timed_content(&format!("✅ [{}]", headline.endpoint), &fields)
}

pub(crate) fn format_v3_console_request_count(identity: &V3AllocatedRequestIdentity) -> String {
    align_v3_console_display_width(
        &format!("[#{}/{}]", identity.total_count, identity.daily_count),
        V3_CONSOLE_REQUEST_COUNT_COLUMN_WIDTH,
    )
}

pub(crate) fn emit_v3_request_route_hit_console_line_for_observability(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
) {
    if !context.state.console_enabled {
        return;
    }
    if !mark_v3_route_selection_console_event_once(context, observability) {
        return;
    }
    let identity = context.identity.clone();
    let route = resolve_v3_console_route_projection(observability);
    let provider_target = format_v3_console_provider_target(observability);
    let headline = render_v3_request_console_block(&V3ConsoleRequestHeadline {
        endpoint: &context.endpoint,
        route: &route.label,
        target: &provider_target,
        reason: &route.reason,
        request_identity: &context.request_identity,
    });
    let debug = format_v3_console_timed_content(
        "[virtual-router-hit]",
        &format!(
            "req={} event=route_selected route={} target={} reason={}",
            context.request_identity.request_id, route.label, provider_target, route.reason
        ),
    );
    emit_v3_colorized_request_console_line(
        &context.state,
        headline.as_str(),
        debug.as_str(),
        identity.color_key.as_deref(),
        &format_v3_console_human_prefix_for_observability(
            &context.state.server.port.to_string(),
            &context.entry_protocol,
            identity.project_path.as_deref(),
            observability,
            &route.label,
        ),
        &identity.session_id,
    );
}

pub(crate) fn emit_v3_dry_run_console_lines(
    context: &V3ConsoleEmissionContext,
    target: &str,
    reason: &str,
    raw_input_items: usize,
    prepared_input_items: usize,
    status: u16,
    node_count: usize,
) {
    if !context.state.console_enabled {
        return;
    }
    let route = "default";
    let request_headline = format_v3_console_timed_content(
        &format!("▶ [{}]", context.endpoint),
        &format!(
            "{} req={} route={} target={} reason={}",
            format_v3_console_request_count(&context.request_identity),
            context.request_identity.request_id,
            route,
            target,
            reason,
        ),
    );
    let request_debug = format_v3_console_timed_content(
        "[virtual-router-hit]",
        &format!(
            "req={} event=started route={} target={} reason={} rawInputItems={} preparedInputItems={}",
            context.request_identity.request_id,
            route,
            target,
            reason,
            raw_input_items,
            prepared_input_items,
        ),
    );
    let prefix = format_v3_console_human_prefix(
        &context.state.server.port.to_string(),
        &context.entry_protocol,
        context.identity.project_path.as_deref(),
        target,
        route,
    );
    emit_v3_colorized_request_console_line(
        &context.state,
        &request_headline,
        &request_debug,
        context.identity.color_key.as_deref(),
        &prefix,
        &context.identity.session_id,
    );

    let response_headline = format_v3_console_timed_content(
        &format!("✅ [{}]", context.endpoint),
        &format!(
            "{} status={} responseStatus=completed finish_reason=stop elapsedMs=0.0 reason={} time_i=0ms time_e=0ms time_t=0.0ms transport=dry_run",
            format_v3_console_request_count(&context.request_identity),
            status,
            reason,
        ),
    );
    let response_debug = format_v3_console_timed_content(
        &format!("✅ [{}]", context.endpoint),
        &format!(
            "req={} event=completed detail=[usage] usage=unreported status={} responseStatus=completed finish_reason=stop elapsedMs=0.0 reason={} [provider-request-dry-run] nodes={} transport=dry_run {}:responses:sessionID:{} [test.wire-test] [{}]",
            context.request_identity.request_id,
            status,
            reason,
            node_count,
            context.state.server.port,
            context.identity.session_id,
            target,
        ),
    );
    emit_v3_colorized_request_console_line(
        &context.state,
        &response_headline,
        &response_debug,
        context.identity.color_key.as_deref(),
        &prefix,
        &context.identity.session_id,
    );
}

pub(crate) fn emit_v3_request_complete_console_line(
    context: &V3ConsoleEmissionContext,
    status: u16,
    node_trace: &[&'static str],
    observability: &V3RuntimeObservability,
    elapsed: std::time::Duration,
) -> Result<(), String> {
    if !context.state.console_enabled {
        return Ok(());
    }
    let response_status = observability
        .response_status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            "successful V3 Runtime observability is missing response_status".to_string()
        })?;
    let is_direct =
        observability.execution_mode == "direct" && context.entry_protocol == "responses";
    let finish_reason = observability
        .finish_reason
        .as_deref()
        .map(|value| {
            if is_direct {
                value.to_string()
            } else {
                value.trim().to_string()
            }
        })
        .filter(|value| !value.is_empty())
        .or_else(|| {
            (!is_direct)
                .then(|| infer_v3_console_finish_reason_from_response_status(Some(response_status)))
                .flatten()
        })
        .unwrap_or_else(|| "unreported".to_string());
    let human_usage = format_v3_console_human_usage_summary(observability.usage.as_ref());
    let debug_usage = format_v3_console_usage_summary(observability.usage.as_ref());
    let route = resolve_v3_console_route_projection(observability);
    let (internal_timing, external_timing) =
        format_v3_console_runtime_timing(observability.timing.as_ref())?;
    let elapsed_ms = elapsed.as_secs_f64() * 1000.0;
    let identity = context.identity.clone();
    let headline = render_v3_response_console_block(&V3ConsoleResponseHeadline {
        endpoint: &context.endpoint,
        status,
        response_status,
        finish_reason: finish_reason.as_str(),
        elapsed_ms,
        reason: &route.reason,
        usage: human_usage.as_deref(),
        internal_timing: &internal_timing,
        external_timing: &external_timing,
        transport: &observability.transport,
        request_identity: &context.request_identity,
    });
    let debug = format_v3_console_timed_content(
        &format!("✅ [{}]", context.endpoint),
        &format!(
            "req={} event=completed detail=[usage] status={}{} responseStatus={} finish_reason={} elapsedMs={:.1} reason={} {} time_i={} time_e={} time_t={:.1}ms nodes={} transport={}",
            context.request_identity.request_id,
            status,
            format_v3_console_upstream_status_suffix(status, observability.provider_status),
            response_status,
            finish_reason,
            elapsed_ms,
            route.reason,
            debug_usage,
            internal_timing,
            external_timing,
            elapsed_ms,
            node_trace.len(),
            observability.transport
        ),
    );
    emit_v3_colorized_request_console_line(
        &context.state,
        headline.as_str(),
        debug.as_str(),
        identity.color_key.as_deref(),
        &format_v3_console_human_prefix_for_observability(
            &context.state.server.port.to_string(),
            &context.entry_protocol,
            identity.project_path.as_deref(),
            observability,
            &route.label,
        ),
        &identity.session_id,
    );
    Ok(())
}

pub(crate) fn format_v3_console_runtime_timing(
    timing: Option<&V3RuntimeTimingSummary>,
) -> Result<(String, String), String> {
    let timing = timing
        .ok_or_else(|| "successful V3 Runtime observability is missing timing".to_string())?;
    if timing.internal.checked_add(timing.external) != Some(timing.runtime_total) {
        return Err("V3 Runtime timing identity is invalid".to_string());
    }
    Ok((
        format!("{:.1}ms", timing.internal.as_secs_f64() * 1000.0),
        format!("{:.1}ms", timing.external.as_secs_f64() * 1000.0),
    ))
}

pub(crate) fn emit_v3_runtime_observability_contract_failure(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
    error: impl Into<String>,
) {
    let result = routecodex_v3_runtime::foundation::project_v3_runtime_observability_contract_failure_via_sdk(
        error,
    );
    emit_v3_post_commit_sse_error_sdk_result_console_line_for_context(
        context,
        observability,
        500,
        result,
    );
}

fn emit_v3_runtime_observability_contract_or_warning(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
    error: impl Into<String>,
) {
    let error = error.into();
    if error == "successful V3 Runtime observability is missing timing" {
        let route = resolve_v3_console_route_projection(observability);
        let content = format_v3_console_timed_content(
            "⚠️ [v3-observability]",
            &format!(
                "req={} event=completed_observation_warning status={} error={}",
                context.request_identity.request_id,
                observability.provider_status.unwrap_or(200),
                error
            ),
        );
        let prefix = format_v3_console_human_prefix_for_observability(
            &context.state.server.port.to_string(),
            &context.entry_protocol,
            context.identity.project_path.as_deref(),
            observability,
            &route.label,
        );
        emit_v3_colorized_request_console_line(
            &context.state,
            &content,
            &content,
            context.identity.color_key.as_deref(),
            &prefix,
            &context.identity.session_id,
        );
    } else {
        emit_v3_runtime_observability_contract_failure(context, observability, error);
    }
}

pub(crate) fn append_v3_human_console_line(state: &V3ListenerState, line: &str) {
    if let Err(error) = state.debug.append_human_console_line(line) {
        emit_v3_debug_sink_console_failure(state, &error);
    }
}

pub(crate) fn emit_v3_debug_sink_console_failure(state: &V3ListenerState, error: &V3DebugError) {
    let debug_msg = format!(
        "{} ❌ {} request debug-log failed (status=500 error=V3E00 subcode=debug_sink node=V3DebugEventLedgerRecorded) {}",
        format_v3_console_human_prefix(
            &state.server.port.to_string(),
            "debug",
            None,
            "-",
            "-",
        ),
        console_timestamp_hhmmss(),
        error
    );
    eprintln!(
        "{}",
        colorize_v3_error_console_line("", &debug_msg, &debug_msg, "-")
    );
}

pub(crate) fn emit_v3_colorized_request_console_line(
    state: &V3ListenerState,
    headline: &str,
    debug: &str,
    color_key: Option<&str>,
    human_prefix: &str,
    session_id: &str,
) {
    let colorized =
        colorize_v3_request_console_line(human_prefix, headline, debug, color_key, session_id);
    append_v3_human_console_line(state, &colorized);
    println!("{colorized}");
}

fn v3_webui_terminal_event_for_response(
    status: u16,
    observability: &V3RuntimeObservability,
) -> V3ObsEventType {
    use crate::console_chip::{
        v3_server_console_classify_circuit, V3ConsoleClassifyFacts, V3ConsoleTerminalEvent,
        DEFAULT_CONSOLE_CLASSIFY_COLD_POLICY,
    };

    let terminal = v3_server_console_classify_circuit()
        .run(
            &DEFAULT_CONSOLE_CLASSIFY_COLD_POLICY,
            V3ConsoleClassifyFacts {
                action: None,
                next_present: false,
                health_state: None,
                status,
                response_status: observability.response_status.clone(),
            },
        )
        .expect("Console terminal event decision table must resolve")
        .terminal_event;
    match terminal {
        V3ConsoleTerminalEvent::Failed => V3ObsEventType::Failed,
        V3ConsoleTerminalEvent::Completed => V3ObsEventType::Completed,
    }
}

pub(crate) fn emit_v3_observability_console_lines(
    context: &V3ConsoleEmissionContext,
    status: u16,
    node_trace: &[&'static str],
    observability: &V3RuntimeObservability,
    started_at: Instant,
    include_usage: bool,
) {
    if !has_v3_realtime_route_selection_console_event(context) {
        emit_v3_request_route_hit_console_line_for_observability(context, observability);
    }
    emit_v3_provider_observability_console_lines(context, observability);
    if include_usage {
        let elapsed = started_at.elapsed();
        let terminal_event = v3_webui_terminal_event_for_response(status, observability);
        if terminal_event == V3ObsEventType::Completed {
            if let Err(error) =
                record_v3_webui_event_for_context(context, V3ObsEventType::Completed, observability)
            {
                emit_v3_webui_projection_failure(context, &error);
            }
        }
        // Terminal carrier projection. The explicit "Error06 typed truth not
        // exposed here" marker is honest only on a lane that genuinely cannot
        // carry the typed `V3Error06ClientProjected` — the relay lane (plan §9.4
        // boundary A). The direct lane owns its typed truth and records the real
        // chain in `emit_v3_direct_frame_console_lines`, so writing the marker
        // here would replace a real chain and source with an absence. Even if a
        // marker did land, `merge_v3_obs_error_truth` ranks it below real typed
        // truth, so a later marker can never clear a recorded chain.
        if terminal_event == V3ObsEventType::Failed
            && !v3_obs_lane_holds_typed_error06(observability)
        {
            if let Err(error) = record_v3_webui_error_for_context(
                context,
                status,
                None,
                V3ObsErrorProjection {
                    execution_mode: Some(observability.execution_mode.as_str()),
                    ..Default::default()
                },
            ) {
                emit_v3_webui_projection_failure(context, &error);
            }
        }
        if should_emit_v3_request_complete_console_line(status, observability) {
            if let Err(error) = emit_v3_request_complete_console_line(
                context,
                status,
                node_trace,
                observability,
                elapsed,
            ) {
                emit_v3_runtime_observability_contract_or_warning(context, observability, error);
            }
        }
    }
}

pub(crate) fn emit_v3_direct_frame_console_lines(
    context: &V3ConsoleEmissionContext,
    frame: &V3Server16HttpFrame,
    started_at: Instant,
) -> Option<V3DirectSseConsoleFinalizer> {
    let mut observability = frame.observability.clone();
    if let Some(observability) = observability.as_mut() {
        enrich_v3_direct_observability_from_frame(observability, frame, &context.entry_protocol);
        emit_v3_frame_error_console_line_for_context(context, frame, observability);
    } else {
        let identity = context.identity.clone();
        emit_v3_frame_error_console_line_for_state(
            &context.state,
            &context.endpoint,
            &context.request_identity.request_id,
            frame,
            identity.project_path.as_deref(),
        );
    }
    let is_sse = matches!(
        frame.body,
        V3Server16Body::Sse(_) | V3Server16Body::CommittedSse(_)
    );
    let default_observability = crate::V3RuntimeObservability::default();
    // Typed WebUI projection: terminal for non-SSE frames (Completed/Failed).
    // SSE streams defer terminal ownership to their console finalizer so the
    // final outcome (Completed/Failed/Cancelled) reflects stream closeout.
    let observability = if is_sse {
        observability.unwrap_or(default_observability)
    } else {
        observability?
    };
    // The direct lane ran the typed Error path in-process, so a non-SSE error
    // frame already holds real typed truth in `frame.error_chain`: record it here
    // as the terminal Error06 observation, before the shared emitter runs, which
    // in turn skips its absence marker for this lane. A frame with no chain
    // records the honest absence marker instead. A relay-stamped observability is
    // left alone: the relay lane owns its own honest marker (plan §9.4 boundary A).
    if !is_sse
        && v3_obs_lane_holds_typed_error06(&observability)
        && v3_webui_terminal_event_for_response(frame.status, &observability)
            == V3ObsEventType::Failed
    {
        if let Err(error) = record_v3_webui_error_for_context(
            context,
            frame.status,
            None,
            v3_obs_error_projection_for_direct_frame(&frame.error_chain),
        ) {
            emit_v3_webui_projection_failure(context, &error);
        }
    }
    emit_v3_observability_console_lines(
        context,
        frame.status,
        &frame.node_trace,
        &observability,
        started_at,
        !is_sse,
    );
    is_sse.then(|| V3DirectSseConsoleFinalizer {
        context: context.clone(),
        status: frame.status,
        node_trace: frame.node_trace.clone(),
        observability,
        stream_observation: frame.stream_observation.clone(),
        started_at,
    })
}

pub(crate) fn enrich_v3_direct_observability_from_frame(
    observability: &mut V3RuntimeObservability,
    frame: &V3Server16HttpFrame,
    entry_protocol: &str,
) {
    let body_tag = match &frame.body {
        V3Server16Body::Json(_) => crate::console_chip::V3ConsoleBodyTag::Json,
        V3Server16Body::Bytes(_) => crate::console_chip::V3ConsoleBodyTag::Bytes,
        V3Server16Body::Sse(_) => crate::console_chip::V3ConsoleBodyTag::Sse,
        V3Server16Body::CommittedSse(_) => crate::console_chip::V3ConsoleBodyTag::CommittedSse,
    };
    observability.transport = crate::console_chip::transport_label_for_body(body_tag).to_string();
    observability.provider_status = observability.provider_status.or(Some(frame.status));
    let V3Server16Body::Json(body) = &frame.body else {
        return;
    };
    if let Some(status) = read_v3_console_response_status(body) {
        observability.response_status = Some(status);
    }
    // Direct Responses carries completion in the response status and the actual
    // output list, not always in a `finish_reason` wire field. The Direct owner
    // supplies the same classification used for SSE observation so text and
    // tool completions cannot both collapse to a status guess.
    let finish_reason = if entry_protocol == "responses" {
        routecodex_v3_runtime::hub_v1::v3_direct_responses_finish_reason(body)
    } else {
        read_v3_console_finish_reason(body).or_else(|| {
            observability.finish_reason.clone().or_else(|| {
                infer_v3_console_finish_reason_from_response_status(
                    observability.response_status.as_deref(),
                )
            })
        })
    };
    if let Some(finish_reason) = finish_reason {
        observability.finish_reason = Some(finish_reason);
    }
    if let Some(usage) = extract_v3_console_usage_summary(body) {
        observability.usage = Some(usage);
    }
}

pub(crate) fn should_emit_v3_request_complete_console_line(
    status: u16,
    observability: &V3RuntimeObservability,
) -> bool {
    crate::console_chip::should_emit_complete_line(status, observability.response_status.as_deref())
}

pub(crate) fn format_v3_console_upstream_status_suffix(
    response_status: u16,
    provider_status: Option<u16>,
) -> String {
    crate::console_chip::upstream_status_suffix(response_status, provider_status)
}

fn record_v3_client_disconnect_console_closeout(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
) {
    // Typed WebUI projection: client disconnect => Cancelled.
    if let Err(error) =
        record_v3_webui_event_for_context(context, V3ObsEventType::Cancelled, observability)
    {
        emit_v3_webui_projection_failure(context, &error);
    }
    let result = routecodex_v3_runtime::foundation::project_v3_server_boundary_error_via_sdk(
        routecodex_v3_error::V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected before provider SSE stream completed",
        Some(499),
        None,
    );
    emit_v3_post_commit_sse_error_sdk_result_console_line_for_context(
        context,
        observability,
        499,
        result,
    );
}

pub(crate) struct V3SseConsoleFinalizer {
    pub(crate) context: V3ConsoleEmissionContext,
    pub(crate) status: u16,
    pub(crate) node_trace: Vec<&'static str>,
    pub(crate) observability: V3RuntimeObservability,
    pub(crate) stream_observation: V3RuntimeStreamObservation,
    pub(crate) started_at: Instant,
}

pub(crate) struct V3DirectSseConsoleFinalizer {
    pub(crate) context: V3ConsoleEmissionContext,
    pub(crate) status: u16,
    pub(crate) node_trace: Vec<&'static str>,
    pub(crate) observability: V3RuntimeObservability,
    pub(crate) stream_observation: Option<V3RuntimeStreamObservation>,
    pub(crate) started_at: Instant,
}

impl V3SseConsoleFinalizer {
    pub(crate) fn complete_relay_sse(mut self) {
        if let Err(error) = merge_v3_runtime_stream_observation(
            &mut self.observability,
            Some(&self.stream_observation),
        ) {
            emit_v3_runtime_observability_contract_or_warning(
                &self.context,
                &self.observability,
                error,
            );
            return;
        }
        self.emit_relay_sse_complete_console_lines();
    }

    pub(crate) fn emit_relay_sse_complete_console_lines(self) {
        let elapsed = self.started_at.elapsed();
        // Typed WebUI projection: SSE stream completed.
        if let Err(error) = record_v3_webui_event_for_context(
            &self.context,
            V3ObsEventType::Completed,
            &self.observability,
        ) {
            emit_v3_webui_projection_failure(&self.context, &error);
        }
        if let Err(error) = emit_v3_request_complete_console_line(
            &self.context,
            self.status,
            &self.node_trace,
            &self.observability,
            elapsed,
        ) {
            emit_v3_runtime_observability_contract_failure(
                &self.context,
                &self.observability,
                error,
            );
        }
    }

    pub(crate) fn client_disconnected(mut self) {
        if let Err(error) = merge_v3_runtime_stream_observation(
            &mut self.observability,
            Some(&self.stream_observation),
        ) {
            emit_v3_runtime_observability_contract_failure(
                &self.context,
                &self.observability,
                error,
            );
        }
        record_v3_client_disconnect_console_closeout(&self.context, &self.observability);
    }
}

impl V3DirectSseConsoleFinalizer {
    fn semantic_terminal(
        &self,
    ) -> Result<Option<routecodex_v3_runtime::hub_v1::V3RuntimeSemanticTerminal>, String> {
        Ok(self
            .stream_observation
            .as_ref()
            .map(routecodex_v3_runtime::hub_v1::V3RuntimeStreamObservation::semantic_terminal)
            .transpose()?
            .flatten())
    }

    pub(crate) fn complete(mut self) {
        if let Err(error) = self.merge_stream_observation() {
            emit_v3_runtime_observability_contract_failure(
                &self.context,
                &self.observability,
                error,
            );
            return;
        }
        let terminal = match self.semantic_terminal() {
            Ok(terminal) => terminal,
            Err(error) => {
                emit_v3_runtime_observability_contract_failure(
                    &self.context,
                    &self.observability,
                    error,
                );
                return;
            }
        };
        match terminal {
            Some(routecodex_v3_runtime::hub_v1::V3RuntimeSemanticTerminal::Success) => {
                self.emit_direct_sse_complete_console_lines();
            }
            Some(routecodex_v3_runtime::hub_v1::V3RuntimeSemanticTerminal::Failure) => {
                // A Responses `incomplete` terminal (for example the protocol
                // `content_filter` reason, or a length stop) is the provider's
                // own legal terminal, not a provider failure. It is forwarded
                // to the client as business content and must not be replaced
                // with a locally generated failure; only a real failed or
                // cancelled terminal owns the failure path.
                if is_v3_legal_business_incomplete_terminal(
                    self.observability.response_status.as_deref(),
                ) {
                    self.emit_direct_sse_complete_console_lines();
                } else {
                    self.emit_direct_sse_semantic_failure_console_line();
                }
            }
            None => {
                // A transport EOF and [DONE] are not a semantic terminal. The
                // collector rejects this before commit; a late no-observability
                // closeout must retain the same truthful failure instead of
                // fabricating request.completed/success.
                let result = routecodex_v3_runtime::foundation::project_v3_server_boundary_error_via_sdk(
                    routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_sse_stream",
                    "provider response SSE stream ended without a terminal semantic event",
                    (),
                    Some(routecodex_v3_error::V3ExternalErrorLink {
                        kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
                        status: None,
                        code: Some("PROVIDER_RESPONSE_SSE_MISSING_TERMINAL".to_string()),
                        provider_id: None,
                        upstream_request_id: None,
                        message: Some(
                            "provider response SSE stream ended without a terminal semantic event"
                                .to_string(),
                        ),
                    }),
                );
                self.emit_direct_sse_failure_source_console_line(result);
            }
        }
    }

    pub(crate) fn emit_direct_sse_complete_console_lines(self) {
        let elapsed = self.started_at.elapsed();
        // Typed WebUI projection: SSE stream completed.
        if let Err(error) = record_v3_webui_event_for_context(
            &self.context,
            V3ObsEventType::Completed,
            &self.observability,
        ) {
            emit_v3_webui_projection_failure(&self.context, &error);
        }
        if should_emit_v3_request_complete_console_line(self.status, &self.observability) {
            if let Err(error) = emit_v3_request_complete_console_line(
                &self.context,
                self.status,
                &self.node_trace,
                &self.observability,
                elapsed,
            ) {
                emit_v3_runtime_observability_contract_or_warning(
                    &self.context,
                    &self.observability,
                    error,
                );
            }
        }
    }

    pub(crate) fn client_disconnected(mut self) {
        if let Err(error) = self.merge_stream_observation() {
            emit_v3_runtime_observability_contract_failure(
                &self.context,
                &self.observability,
                error,
            );
            return;
        }
        let semantic_terminal = match self.semantic_terminal() {
            Ok(terminal) => terminal,
            Err(error) => {
                emit_v3_runtime_observability_contract_failure(
                    &self.context,
                    &self.observability,
                    error,
                );
                return;
            }
        };
        match semantic_terminal {
            Some(routecodex_v3_runtime::hub_v1::V3RuntimeSemanticTerminal::Success) => {
                self.emit_direct_sse_complete_console_lines();
                return;
            }
            Some(routecodex_v3_runtime::hub_v1::V3RuntimeSemanticTerminal::Failure) => {
                return;
            }
            None => {}
        }
        record_v3_client_disconnect_console_closeout(&self.context, &self.observability);
    }

    pub(crate) fn merge_stream_observation(&mut self) -> Result<(), String> {
        merge_v3_runtime_stream_observation(
            &mut self.observability,
            self.stream_observation.as_ref(),
        )
    }

    pub(crate) fn emit_direct_sse_failure_console_line(
        self,
        result: Result<
            routecodex_v3_error::V3Error06ClientProjected,
            routecodex_v3_runtime::V3RelayErrorOperatorFault,
        >,
    ) {
        emit_v3_post_commit_sse_error_sdk_result_console_line_for_context(
            &self.context,
            &self.observability,
            599,
            result,
        );
    }

    fn emit_direct_sse_semantic_failure_console_line(self) {
        // A genuine failure is a typed stream error at the provider/runtime
        // boundary; the post-commit stream wrapper owns its original cause.
        // A clean EOF without that typed source is an observability gap.
        let response_status = self
            .observability
            .response_status
            .as_deref()
            .unwrap_or("unreported");
        emit_v3_runtime_observability_contract_failure(
            &self.context,
            &self.observability,
            format!(
                "semantic failure terminal lacks typed Error01 source response_status={response_status}"
            ),
        );
    }

    fn emit_direct_sse_failure_source_console_line(
        self,
        result: Result<
            routecodex_v3_error::V3Error01SourceRaised,
            routecodex_v3_runtime::V3RelayErrorOperatorFault,
        >,
    ) {
        let source = match result {
            Ok(source) => source,
            Err(fault) => {
                self.emit_direct_sse_failure_console_line(Err(fault));
                return;
            }
        };
        let result = routecodex_v3_runtime::foundation::project_v3_post_commit_sse_source_via_sdk(
            source.clone(),
            599,
        );
        match result {
            Ok(projected) => {
                emit_v3_error_console_line_for_context(
                    &self.context,
                    &self.observability,
                    projected.status,
                    &projected.chain,
                    Some(&projected.body),
                );
                if let Err(error) = record_v3_webui_error_for_context(
                    &self.context,
                    projected.status,
                    None,
                    V3ObsErrorProjection {
                        execution_mode: Some(self.observability.execution_mode.as_str()),
                        exposed: true,
                        error_class: Some(projected.error_class),
                        observed_source: Some("error01_provider_terminal"),
                        error_chain: &projected.chain,
                        health_action: projected.health_action.as_ref(),
                        diagnostic_source: Some(&source),
                        terminal_typed_status_cleared: true,
                        ..Default::default()
                    },
                ) {
                    emit_v3_webui_projection_failure(&self.context, &error);
                }
            }
            Err(fault) => {
                self.emit_direct_sse_failure_console_line(Err(fault));
            }
        }
    }
}

fn is_v3_legal_business_incomplete_terminal(response_status: Option<&str>) -> bool {
    crate::console_chip::is_legal_incomplete(response_status)
}

#[allow(dead_code)] // Anchored by verify-v3-provider-action-gate
pub(crate) fn emit_v3_post_commit_sse_source_console_line_for_context(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
    status: u16,
    source: &V3Error01SourceRaised,
) {
    let result = routecodex_v3_runtime::foundation::project_v3_post_commit_sse_source_via_sdk(
        source.clone(),
        status,
    );
    emit_v3_post_commit_sse_error_sdk_result_console_line_for_context(
        context,
        observability,
        status,
        result,
    );
}

pub(crate) fn emit_v3_post_commit_sse_error_sdk_result_console_line_for_context(
    context: &V3ConsoleEmissionContext,
    observability: &V3RuntimeObservability,
    status: u16,
    result: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        routecodex_v3_runtime::V3RelayErrorOperatorFault,
    >,
) {
    match result {
        Ok(projected) => {
            emit_v3_error_console_line_for_context(
                context,
                observability,
                projected.status,
                &projected.chain,
                Some(&projected.body),
            );
            if let Err(error) = record_v3_webui_error_for_context(
                context,
                projected.status,
                Some(&projected.body),
                // Forward the typed Error06 truth this lane already holds verbatim.
                V3ObsErrorProjection {
                    execution_mode: Some(observability.execution_mode.as_str()),
                    exposed: true,
                    error_class: Some(projected.error_class),
                    error_chain: &projected.chain,
                    health_action: projected.health_action.as_ref(),
                    upstream_request_id: None,
                    ..Default::default()
                },
            ) {
                emit_v3_webui_projection_failure(context, &error);
            }
        }
        Err(fault) => {
            let policy = &fault.policy_failure;
            let cause = fault
                .original_source
                .as_ref()
                .map(|source| {
                    format!(
                        " cause_kind={:?} cause_stage={} cause_code={} cause_message={}",
                        source.source_kind, source.source_stage, source.code, source.message
                    )
                })
                .unwrap_or_default();
            let line = format!(
                "[{}] v3 post-commit sse error sdk fault req={} status={} source_kind={:?} source_stage={} code={} message={}{} policy_source={:?} original_source={:?}",
                context.state.server.port,
                context.request_identity.request_id,
                status,
                policy.source_kind,
                policy.source_stage,
                policy.code,
                policy.message,
                cause,
                policy,
                fault.original_source
            );
            append_v3_human_console_line(&context.state, &line);
            eprintln!("{line}");
            if let Err(error) = record_v3_webui_error_for_context(
                context,
                status,
                None,
                V3ObsErrorProjection {
                    terminal_disposition: Some(
                        &routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                    ),
                    ..Default::default()
                },
            ) {
                emit_v3_webui_projection_failure(context, &error);
            }
        }
    }
}

pub(crate) fn merge_v3_runtime_stream_observation(
    observability: &mut V3RuntimeObservability,
    observation: Option<&V3RuntimeStreamObservation>,
) -> Result<(), String> {
    if let Some(observation) = observation {
        let snapshot = observation.snapshot()?;
        if snapshot.response_status.is_some() {
            observability.response_status = snapshot.response_status;
        }
        if snapshot.finish_reason.is_some() {
            observability.finish_reason = snapshot.finish_reason;
        }
        if snapshot.usage.is_some() {
            observability.usage = snapshot.usage;
        }
        if snapshot.timing.is_some() {
            observability.timing = snapshot.timing;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct V3ConsoleLogIdentity {
    pub(crate) color_key: Option<String>,
    pub(crate) session_id: String,
    pub(crate) project_path: Option<String>,
}

pub(crate) fn resolve_v3_console_log_identity_from_parts(
    headers: &HeaderMap,
    payload: &Value,
    request_id: &str,
) -> V3ConsoleLogIdentity {
    let turn_metadata = parse_codex_turn_metadata(headers).ok().flatten();
    let session_id = first_header_text(
        headers,
        &[
            "session-id",
            "session_id",
            "x-session-id",
            "x-routecodex-session-id",
            "x-rcc-session-id",
        ],
    )
    .ok()
    .flatten()
    .or_else(|| read_first_scope_value(turn_metadata.as_ref(), TURN_METADATA_SESSION_PATHS))
    .or_else(|| read_first_scope_value(Some(payload), BODY_SESSION_PATHS));
    let conversation_id = first_header_text(
        headers,
        &[
            "thread-id",
            "thread_id",
            "conversation-id",
            "conversation_id",
            "x-conversation-id",
            "x-routecodex-conversation-id",
        ],
    )
    .ok()
    .flatten()
    .or_else(|| read_first_scope_value(turn_metadata.as_ref(), TURN_METADATA_CONVERSATION_PATHS))
    .or_else(|| read_first_scope_value(Some(payload), BODY_CONVERSATION_PATHS));
    let project_path =
        resolve_v3_console_project_path_with_metadata(headers, payload, turn_metadata.as_ref());
    let color_key = resolve_v3_log_session_color_key(headers, payload, request_id);
    let session_display = session_id
        .or(conversation_id)
        .or_else(|| color_key.clone())
        .unwrap_or_else(|| format!("request:{}", format_v3_usage_request_id(request_id)));
    V3ConsoleLogIdentity {
        color_key,
        session_id: format_v3_console_safe_label(&session_display),
        project_path,
    }
}

pub(crate) fn resolve_v3_console_project_path(
    headers: &HeaderMap,
    payload: &Value,
) -> Option<String> {
    let turn_metadata = parse_codex_turn_metadata(headers).ok().flatten();
    resolve_v3_console_project_path_with_metadata(headers, payload, turn_metadata.as_ref())
}

pub(crate) fn resolve_v3_console_project_path_with_metadata(
    headers: &HeaderMap,
    payload: &Value,
    turn_metadata: Option<&Value>,
) -> Option<String> {
    let header_turn_metadata_text = read_v3_header_codex_turn_metadata_text(headers);
    let body_turn_metadata_text = read_v3_body_codex_turn_metadata_text(payload);
    first_header_text(
        headers,
        &["x-routecodex-workdir", "x-rcc-workdir", "x-workdir"],
    )
    .ok()
    .flatten()
    .or_else(|| read_first_scope_value(turn_metadata, TURN_METADATA_WORKDIR_PATHS))
    .or_else(|| read_first_scope_value(Some(payload), BODY_WORKDIR_PATHS))
    .or_else(|| read_v3_environment_context_cwd_from_payload(payload))
    .or_else(|| read_v3_turn_metadata_workspaces_root_text(header_turn_metadata_text.as_deref()?))
    .or_else(|| read_v3_turn_metadata_workspaces_root_text(body_turn_metadata_text.as_deref()?))
    .or_else(|| console::read_injected_workspace_cwd_from_payload(payload))
}

pub(crate) fn read_v3_environment_context_cwd_from_payload(payload: &Value) -> Option<String> {
    for item in payload.get("input").and_then(Value::as_array)? {
        let Some(parts) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        for text in parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
        {
            if let Some(cwd) = read_v3_environment_context_cwd_from_text(text) {
                return Some(cwd);
            }
        }
    }
    None
}

pub(crate) fn read_v3_environment_context_cwd_from_text(text: &str) -> Option<String> {
    let start = text.find("<environment_context>")?;
    let tail = &text[start..];
    let cwd_start = tail.find("<cwd>")? + "<cwd>".len();
    let cwd_tail = &tail[cwd_start..];
    let cwd_end = cwd_tail.find("</cwd>")?;
    let cwd = cwd_tail[..cwd_end].trim();
    if cwd.is_empty() {
        None
    } else {
        Some(cwd.to_string())
    }
}

pub(crate) fn format_v3_console_human_prefix(
    port_label: &str,
    entry_protocol: &str,
    project_path: Option<&str>,
    model_scope: &str,
    route_scope: &str,
) -> String {
    let model = format_v3_console_safe_label(model_scope);
    let route = format_v3_console_safe_label(route_scope);
    let route_model = crate::console_chip::combine_route_model(route.as_str(), model.as_str());
    let port_protocol = format!(
        "{}:{}",
        format_v3_console_safe_label(port_label),
        format_v3_console_entry_protocol_label(entry_protocol)
    );
    let project = format_v3_console_project_name(project_path);
    format!(
        "[{}][{}][{}]",
        fit_v3_console_display_width(&port_protocol, V3_CONSOLE_PREFIX_PORT_PROTOCOL_COLUMN_WIDTH),
        fit_v3_console_display_width(&project, V3_CONSOLE_PREFIX_PROJECT_COLUMN_WIDTH),
        fit_v3_console_display_width(&route_model, V3_CONSOLE_PREFIX_ROUTE_MODEL_COLUMN_WIDTH)
    )
}

pub(crate) fn format_v3_console_human_prefix_for_observability(
    port_label: &str,
    entry_protocol: &str,
    project_path: Option<&str>,
    observability: &V3RuntimeObservability,
    route_label: &str,
) -> String {
    let route = format_v3_console_safe_label(route_label);
    let target = format_v3_console_provider_target(observability);
    let port_protocol = format!(
        "{}:{}",
        format_v3_console_safe_label(port_label),
        format_v3_console_entry_protocol_label(entry_protocol)
    );
    let project = format_v3_console_project_name(project_path);
    let route_target = crate::console_chip::combine_route_model(route.as_str(), target.as_str());
    format!(
        "[{}][{}][{}]",
        fit_v3_console_display_width(&port_protocol, V3_CONSOLE_PREFIX_PORT_PROTOCOL_COLUMN_WIDTH),
        fit_v3_console_display_width(&project, V3_CONSOLE_PREFIX_PROJECT_COLUMN_WIDTH),
        route_target,
    )
}

pub(crate) fn format_v3_console_human_prefix_for_port(
    port_label: &str,
    endpoint: &str,
    project_path: Option<&str>,
) -> String {
    format_v3_console_human_prefix(port_label, endpoint, project_path, "-", "-")
}

pub(crate) const V3_CONSOLE_CONTENT_TAG_WIDTH: usize = 24;
pub(crate) const V3_CONSOLE_PREFIX_PORT_PROTOCOL_COLUMN_WIDTH: usize = 24;
pub(crate) const V3_CONSOLE_PREFIX_PROJECT_COLUMN_WIDTH: usize = 20;
pub(crate) const V3_CONSOLE_PREFIX_ROUTE_MODEL_COLUMN_WIDTH: usize = 36;
pub(crate) const V3_CONSOLE_DEBUG_SCOPE_COLUMN_WIDTH: usize = 96;
pub(crate) const V3_CONSOLE_REQUEST_COUNT_COLUMN_WIDTH: usize = 18;

pub(crate) fn format_v3_console_timed_content(tag: &str, fields: &str) -> String {
    let tag = align_v3_console_display_width(tag, V3_CONSOLE_CONTENT_TAG_WIDTH);
    let timestamp = console_timestamp_hhmmss();
    format!("{tag} {timestamp} {fields}")
}

pub(crate) fn align_v3_console_display_width(value: &str, width: usize) -> String {
    console::align_display_width(value, width)
}

pub(crate) fn fit_v3_console_display_width(value: &str, width: usize) -> String {
    console::fit_display_width(value, width)
}

#[cfg(test)]
pub(crate) fn v3_console_display_width(value: &str) -> usize {
    console::display_width(value)
}

#[cfg(test)]
pub(crate) fn v3_console_char_display_width(character: char) -> usize {
    console::char_display_width(character)
}

// @table:decisions object=ConsoleEntryProtocolLabel module=console
const CONSOLE_ENTRY_PROTOCOL_LABELS: &[(&str, &str)] = &[
    ("/v1/responses", "responses"),
    ("/v1/messages", "anthropic"),
    ("/v1/chat/completions", "openai_chat"),
    ("/v1beta/models", "gemini"),
    ("/v1beta/models:generateContent", "gemini"),
    ("/v1beta/models:streamGenerateContent", "gemini"),
];

pub(crate) fn format_v3_console_entry_protocol_label(entry_protocol_or_endpoint: &str) -> String {
    let endpoint = entry_protocol_or_endpoint.trim();
    let entry = routecodex_v3_config::table_fsm::select(CONSOLE_ENTRY_PROTOCOL_LABELS, |row| {
        row.0 == endpoint
    })
    .map(|row| row.1)
    .unwrap_or(endpoint);
    format_v3_console_safe_label(entry)
}

pub(crate) fn format_v3_console_safe_label(value: &str) -> String {
    let normalized = value
        .trim()
        .chars()
        .map(|character| {
            if character.is_control() || character.is_whitespace() {
                '_'
            } else {
                character
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string();
    if normalized.is_empty() {
        "-".to_string()
    } else {
        normalized
    }
}

pub(crate) struct V3ConsoleRouteProjection {
    pub(crate) label: String,
    pub(crate) reason: String,
}

pub(crate) fn resolve_v3_console_route_projection(
    observability: &V3RuntimeObservability,
) -> V3ConsoleRouteProjection {
    if observability.pool_id.as_deref() == Some("dry_run")
        || observability
            .target_path
            .iter()
            .any(|part| part.contains("dry_run"))
    {
        panic!("provider-request dry-run must terminate before V3 console observability emission");
    }
    if let Some(pool) = observability
        .pool_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return V3ConsoleRouteProjection {
            label: pool.to_string(),
            reason: format!("pool:{pool}"),
        };
    }
    if let Some(route) = observability
        .routing_group_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return V3ConsoleRouteProjection {
            label: route.to_string(),
            reason: format!("route:{route}"),
        };
    }
    eprintln!(
        "[RouteCodexV3] console observability missing pool_id/routing_group_id; projecting route:missing"
    );
    V3ConsoleRouteProjection {
        label: "-".to_string(),
        reason: "route:missing".to_string(),
    }
}

pub(crate) fn format_v3_console_provider_target(observability: &V3RuntimeObservability) -> String {
    let (provider_from_key, alias_from_key, model_from_key) =
        parse_v3_console_provider_key(observability.provider_key.as_deref());
    let provider = observability
        .provider_id
        .as_deref()
        .or(provider_from_key.as_deref())
        .unwrap_or("-");
    let alias = observability
        .auth_alias
        .as_deref()
        .or(alias_from_key.as_deref())
        .filter(|value| !value.trim().is_empty());
    let model = observability
        .wire_model
        .as_deref()
        .or(model_from_key.as_deref())
        .or(observability.model_id.as_deref());
    let provider_label = match alias {
        Some(alias) => format!("{provider}[{alias}]"),
        None => provider.to_string(),
    };
    match model {
        Some(model) if !model.trim().is_empty() && model != "-" => {
            format!("{provider_label}.{model}")
        }
        _ => provider_label,
    }
}

pub(crate) fn format_v3_console_provider_key_label(provider_key: &str) -> String {
    let (provider_from_key, alias_from_key, model_from_key) =
        parse_v3_console_provider_key(Some(provider_key));
    let provider = provider_from_key.unwrap_or_else(|| provider_key.to_string());
    let provider_label = match alias_from_key
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        Some(alias) => format!("{provider}[{alias}]"),
        None => provider,
    };
    match model_from_key
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        Some(model) => format!("{provider_label}.{model}"),
        None => provider_label,
    }
}

pub(crate) fn format_v3_console_single_line_message(message: &str) -> String {
    let normalized = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        "-".to_string()
    } else {
        normalized
    }
}

pub(crate) fn parse_v3_console_provider_key(
    provider_key: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>) {
    crate::console_chip::parse_provider_key(provider_key)
}

#[cfg(test)]
mod direct_sse_observability_none_tests {
    use super::*;
    use crate::request_id::V3RequestCounterState;
    use crate::webui_observability::build_v3_obs_request_key;
    use futures_util::StreamExt;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    fn test_listener_state(port: u16) -> Arc<V3ListenerState> {
        let mut servers = BTreeMap::new();
        let server = V3ServerManifest {
            id: format!("server-{port}"),
            enabled: true,
            bind: "127.0.0.1".to_string(),
            port,
            routing_group: "controlled".to_string(),
            endpoints: vec!["responses".to_string()],
            features: BTreeMap::new(),
            execution: None,
            http_sse_keepalive_ms: 3_000,
            expose_models: Vec::new(),
            direct_model_backup_to_default: true,
            provider_priority_schedule: Default::default(),
            routing_policy: Default::default(),
        };
        servers.insert(server.id.clone(), server.clone());
        let manifest = Arc::new(V3Config05ManifestPublished {
            version: 3,
            scope_fingerprint: Default::default(),
            provider_scope_fingerprint: Default::default(),
            listener_scope_fingerprints: Default::default(),
            hub_v1: None,
            servers,
            providers: BTreeMap::new(),
            forwarders: BTreeMap::new(),
            route_groups: BTreeMap::new(),
            features: BTreeMap::new(),
            debug: V3DebugManifest {
                log_console: false,
                log_file: None,
                projection_drop_log_file: None,
                snapshots: false,
                codex_samples: false,
                snapshot_stages: None,
                snapshot_direct: true,
                dry_run: false,
                retention: BTreeMap::new(),
                full_codex_sampling: false,
            },
            error: routecodex_v3_config::V3ErrorManifest {
                policies: BTreeMap::new(),
                provider_error_action_policy: Vec::new(),
                provider_error_default_path: Vec::new(),
            },
            memory_raw_capture: Default::default(),
        });
        let debug = build_v3_debug_runtime_from_manifest(&manifest.debug).unwrap();
        Arc::new(V3ListenerState {
            active_keys: None,
            active_key_control_revoked: Default::default(),
            responses_handoff_observer: Default::default(),
            server,
            manifest_version: manifest.version,
            manifest: Arc::clone(&manifest),
            debug,
            console_enabled: false,
            sse_dump_enabled: false,
            request_counter: Arc::new(Mutex::new(V3RequestIdCounter {
                state_file: crate::test_instance_path(
                    &format!("routecodex-v3-direct-sse-no-observability-{port}"),
                    ".json",
                ),
                state: V3RequestCounterState::default(),
                loaded: false,
                persistence_degraded: false,
            })),
            codex_sample_store: Arc::new(routecodex_v3_debug::V3CodexSampleStore::new(
                false,
                routecodex_v3_debug::V3_CODEX_SAMPLE_REQUEST_RETENTION,
                false,
            )),
            provider_health: Arc::new(
                V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest),
            ),
            realtime_cooled_provider_keys: Arc::new(Mutex::new(BTreeMap::new())),
            image_history: Default::default(),
            request_activity_gate: Arc::new(V3ServerRequestActivityGate::default()),
            front_transport_broker: V3FrontTransportBroker::new(1),
            webui_observability: V3WebuiObservability::new(),
        })
    }

    fn test_context(state: &Arc<V3ListenerState>, request_id: &str) -> V3ConsoleEmissionContext {
        V3ConsoleEmissionContext {
            state: Arc::clone(state),
            entry_protocol: "responses".to_string(),
            endpoint: "/v1/responses".to_string(),
            request_identity: V3AllocatedRequestIdentity {
                request_id: request_id.to_string(),
                pipeline_id: format!("pipeline-{request_id}"),
                total_count: 1,
                daily_count: 1,
            },
            identity: V3ConsoleLogIdentity {
                color_key: None,
                session_id: "direct-sse-no-observability".to_string(),
                project_path: Some("/tmp/rules".to_string()),
            },
            realtime_provider_failure_event_keys: Arc::new(Mutex::new(BTreeSet::new())),
            realtime_route_selection_keys: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    fn live_sse_frame_with_observation(
        body: V3Server16Body,
        stream_observation: V3RuntimeStreamObservation,
    ) -> V3Server16HttpFrame {
        V3Server16HttpFrame {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body,
            debug_node: "V3Debug01NodeEventRegistered",
            error_node: "none",
            error_chain: Vec::new(),
            error_body: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            node_trace: vec!["V3DirectResp15ClientPayloadReady"],
            observability: None,
            stream_observation: Some(stream_observation),
        }
    }

    fn live_sse_frame(body: V3Server16Body) -> V3Server16HttpFrame {
        live_sse_frame_with_observation(body, V3RuntimeStreamObservation::default())
    }

    fn observation_with_terminal(
        response_status: &str,
        finish_reason: Option<&str>,
    ) -> V3RuntimeStreamObservation {
        let observation = V3RuntimeStreamObservation::default();
        observation
            .merge_snapshot(
                &routecodex_v3_runtime::hub_v1::V3RuntimeStreamObservationSnapshot {
                    response_status: Some(response_status.to_string()),
                    finish_reason: finish_reason.map(str::to_string),
                    ..Default::default()
                },
            )
            .expect("test observation must accept a terminal response status");
        observation
    }

    fn success_observation() -> V3RuntimeStreamObservation {
        observation_with_terminal("completed", None)
    }

    fn delta_stream() -> V3ClientSseStream {
        Box::pin(futures_util::stream::iter(vec![Ok::<
            Vec<u8>,
            routecodex_v3_error::V3Error01SourceRaised,
        >(
            b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec(),
        )]))
    }

    #[test]
    fn direct_sse_sdk_fault_console_preserves_full_external_original_source() {
        let log_file = crate::tests::test_v3_console_log_file("direct-sse-external-sdk-fault");
        let _ = std::fs::remove_file(&log_file);
        let state = crate::tests::test_v3_listener_state(&log_file, 7777);
        let original = routecodex_v3_error::build_v3_error_01_source_raised_external(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_sse_stream",
            "provider response SSE stream ended without a terminal semantic event",
            routecodex_v3_error::V3ExternalErrorLink {
                kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
                status: None,
                code: Some("PROVIDER_RESPONSE_SSE_MISSING_TERMINAL".to_string()),
                provider_id: Some("controlled-provider".to_string()),
                upstream_request_id: Some("controlled-upstream-request".to_string()),
                message: Some("full original external SSE cause".to_string()),
            },
        );
        let policy = routecodex_v3_error::build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Error01SourceRaised",
            "err01_source_operator_sdk_failure",
            "synthetic Err01 SDK fault consumer fixture",
        );
        let finalizer = V3DirectSseConsoleFinalizer {
            context: test_context(&state, "req-direct-sse-external-sdk-fault"),
            status: 200,
            node_trace: vec!["V3DirectResp15ClientPayloadReady"],
            observability: crate::tests::test_direct_observability(Vec::new()),
            stream_observation: None,
            started_at: Instant::now(),
        };
        finalizer.emit_direct_sse_failure_console_line(Err(
            routecodex_v3_runtime::V3RelayErrorOperatorFault {
                policy_failure: Box::new(policy.clone()),
                original_source: Some(Box::new(original.clone())),
            },
        ));
        let log = std::fs::read_to_string(&log_file).unwrap();
        assert!(log.contains(&format!("policy_source={policy:?}")), "{log}");
        assert!(
            log.contains(&format!("original_source={:?}", Some(Box::new(original)))),
            "{log}"
        );
        assert!(
            log.contains("PROVIDER_RESPONSE_SSE_MISSING_TERMINAL"),
            "the external missing-terminal identity must survive: {log}"
        );
        assert_eq!(
            state.webui_observability.rows().unwrap().len(),
            1,
            "the existing SDK fault WebUI row must still be recorded"
        );
        let rows = state.webui_observability.rows().unwrap();
        let row = rows
            .get(&build_v3_obs_request_key(
                7777,
                "req-direct-sse-external-sdk-fault",
            ))
            .expect("the SDK fault lane must record its terminal row");
        assert_eq!(
            row.meta.provider_status, None,
            "an SDK fault has no provider witness; the local 599 must not become provider_status: {row:?}"
        );
        std::fs::remove_file(&log_file).unwrap();
    }

    #[tokio::test]
    async fn direct_sse_clean_eof_without_semantic_terminal_records_failed_terminal() {
        let state = test_listener_state(7777);
        let request_id = "req-direct-sse-no-observability-missing-terminal";
        let context = test_context(&state, request_id);
        let frame = live_sse_frame(V3Server16Body::Sse(delta_stream()));

        let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
        assert!(
            finalizer.is_some(),
            "Direct SSE must keep a terminal owner when observability is absent"
        );
        let client_stream = match frame.body {
            V3Server16Body::Sse(stream) => stream,
            _ => unreachable!("test frame owns Direct live SSE body"),
        };
        let mut stream: V3IoSseStream =
            wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
        assert!(stream.next().await.unwrap().unwrap().starts_with(b"event:"));
        assert!(stream.next().await.is_none(), "stream must reach EOF");

        let rows = state.webui_observability.rows().unwrap();
        assert_eq!(rows.len(), 1, "one request must fold to one terminal row");
        let row = rows
            .get(&build_v3_obs_request_key(7777, request_id))
            .expect("clean EOF must record a terminal ledger row");
        assert_eq!(
            row.event_type, "request.failed",
            "a clean EOF without a semantic terminal must not record success: {}",
            row.event_type
        );
        assert_eq!(row.result.as_deref(), Some("error"));
        assert_eq!(
            row.meta
                .observed_error
                .as_ref()
                .and_then(|truth| truth.external_error_code.as_deref()),
            Some("PROVIDER_RESPONSE_SSE_MISSING_TERMINAL")
        );
        assert_eq!(
            row.meta.error_category.as_deref(),
            Some("provider_response_sse_stream"),
            "a genuinely absent terminal keeps its own typed cause: {row:?}"
        );
        assert_ne!(
            row.meta.provider_status,
            Some(502),
            "a missing semantic terminal must not fabricate a provider HTTP 502"
        );
    }

    #[tokio::test]
    async fn direct_sse_clean_eof_with_semantic_terminal_records_completed_terminal() {
        let state = test_listener_state(7777);
        let request_id = "req-direct-sse-no-observability-eof";
        let context = test_context(&state, request_id);
        let frame = live_sse_frame_with_observation(
            V3Server16Body::Sse(delta_stream()),
            success_observation(),
        );

        let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
        assert!(
            finalizer.is_some(),
            "Direct SSE must keep a terminal owner when observability is absent"
        );
        let client_stream = match frame.body {
            V3Server16Body::Sse(stream) => stream,
            _ => unreachable!("test frame owns Direct live SSE body"),
        };
        let mut stream: V3IoSseStream =
            wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
        assert!(stream.next().await.unwrap().unwrap().starts_with(b"event:"));
        assert!(stream.next().await.is_none(), "stream must reach EOF");

        let rows = state.webui_observability.rows().unwrap();
        assert_eq!(rows.len(), 1, "one request must fold to one terminal row");
        let row = rows
            .get(&build_v3_obs_request_key(7777, request_id))
            .expect("clean EOF after a semantic terminal must record a terminal ledger row");
        assert_eq!(row.event_type, "request.completed", "{}", row.event_type);
        assert_eq!(row.result.as_deref(), Some("success"));
    }

    #[tokio::test]
    async fn direct_sse_legal_incomplete_terminal_is_not_recorded_as_provider_failure() {
        let state = test_listener_state(7777);
        let request_id = "req-direct-sse-no-observability-content-filter";
        let context = test_context(&state, request_id);
        let frame = live_sse_frame_with_observation(
            V3Server16Body::Sse(delta_stream()),
            observation_with_terminal("incomplete", Some("content_filter")),
        );

        let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
        let client_stream = match frame.body {
            V3Server16Body::Sse(stream) => stream,
            _ => unreachable!("test frame owns Direct live SSE body"),
        };
        let mut stream: V3IoSseStream =
            wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
        while stream.next().await.is_some() {}

        let rows = state.webui_observability.rows().unwrap();
        let row = rows
            .get(&build_v3_obs_request_key(7777, request_id))
            .expect("legal incomplete terminal must record a terminal ledger row");
        assert_eq!(
            row.event_type, "request.completed",
            "a provider-legal incomplete/content_filter terminal is not a proxy failure: {}",
            row.event_type
        );
        assert_ne!(
            row.meta.error_category.as_deref(),
            Some("provider_response_sse_stream"),
            "the legal terminal must not be rewritten as a missing-terminal failure"
        );
        assert_eq!(row.meta.response_status.as_deref(), Some("incomplete"));
        assert_eq!(row.meta.finish_reason.as_deref(), Some("content_filter"));
    }

    #[tokio::test]
    async fn direct_sse_failed_terminal_without_typed_source_reports_absence() {
        let state = test_listener_state(7777);
        let request_id = "req-direct-sse-no-observability-missing-failure-source";
        let context = test_context(&state, request_id);
        let frame = live_sse_frame_with_observation(
            V3Server16Body::Sse(delta_stream()),
            observation_with_terminal("failed", Some("error")),
        );

        let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
        let client_stream = match frame.body {
            V3Server16Body::Sse(stream) => stream,
            _ => unreachable!("test frame owns Direct live SSE body"),
        };
        let mut stream: V3IoSseStream =
            wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
        while stream.next().await.is_some() {}

        let rows = state.webui_observability.rows().unwrap();
        let row = rows
            .get(&build_v3_obs_request_key(7777, request_id))
            .expect("a failed terminal must still close with a terminal ledger row");
        assert_eq!(row.event_type, "request.failed", "{}", row.event_type);
        assert_eq!(
            row.meta.error_category.as_deref(),
            Some("runtime_observability_contract"),
            "a missing typed cause is exposed as an observability gap, not a provider cause: {row:?}"
        );
        assert_eq!(
            row.meta.error_detail.as_deref(),
            Some("semantic failure terminal lacks typed Error01 source response_status=failed")
        );
        assert_ne!(
            row.meta.error_category.as_deref(),
            Some("PROVIDER_RESPONSE_SSE_MISSING_TERMINAL"),
            "the existing semantic terminal must not be reclassified as absent: {row:?}"
        );
    }

    #[tokio::test]
    async fn direct_sse_client_drop_without_observability_records_cancelled_terminal() {
        let state = test_listener_state(7777);
        let request_id = "req-direct-sse-no-observability-drop";
        let context = test_context(&state, request_id);
        let frame = live_sse_frame(V3Server16Body::Sse(delta_stream()));

        let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
        assert!(
            finalizer.is_some(),
            "Direct SSE must keep a terminal owner when observability is absent"
        );
        let client_stream = match frame.body {
            V3Server16Body::Sse(stream) => stream,
            _ => unreachable!("test frame owns Direct live SSE body"),
        };
        let mut stream: V3IoSseStream =
            wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
        assert!(stream.next().await.unwrap().unwrap().starts_with(b"event:"));
        drop(stream);

        let rows = state.webui_observability.rows().unwrap();
        assert_eq!(rows.len(), 1, "one request must fold to one terminal row");
        let row = rows
            .get(&build_v3_obs_request_key(7777, request_id))
            .expect("client drop must record a terminal ledger row");
        assert_eq!(row.event_type, "request.cancelled", "{}", row.event_type);
        assert_eq!(row.result.as_deref(), Some("cancelled"));
        assert_ne!(
            row.meta.provider_status,
            Some(502),
            "a no-response client drop must not fabricate provider HTTP 502"
        );
    }

    #[tokio::test]
    async fn direct_sse_stream_error_without_observability_records_failed_terminal_without_client_provider_payload(
    ) {
        let state = test_listener_state(7777);
        let request_id = "req-direct-sse-no-observability-stream-error";
        let context = test_context(&state, request_id);
        let source = routecodex_v3_error::build_v3_error_01_source_raised(
            routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "upstream_midstream_reset",
            "controlled provider stream reset after commit",
        );
        let frame = live_sse_frame(V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![
            Ok::<Vec<u8>, routecodex_v3_error::V3Error01SourceRaised>(
                b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec(),
            ),
            Err(source),
        ]))));

        let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
        assert!(
            finalizer.is_some(),
            "Direct SSE must keep a terminal owner when observability is absent"
        );
        let client_stream = match frame.body {
            V3Server16Body::Sse(stream) => stream,
            _ => unreachable!("test frame owns Direct live SSE body"),
        };
        let mut stream: V3IoSseStream =
            wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
        assert!(stream.next().await.unwrap().unwrap().starts_with(b"event:"));
        let failure = stream
            .next()
            .await
            .expect("stream must surface its terminal transport error")
            .expect_err("stream error must stay an error, not provider payload");
        assert!(
            !failure
                .to_string()
                .contains("controlled provider stream reset"),
            "client transport error must not carry the provider error body: {failure}"
        );
        assert!(
            stream.next().await.is_none(),
            "stream must close after its terminal error"
        );

        let rows = state.webui_observability.rows().unwrap();
        assert_eq!(rows.len(), 1, "one request must fold to one terminal row");
        let row = rows
            .get(&build_v3_obs_request_key(7777, request_id))
            .expect("stream error must record a terminal ledger row");
        assert_eq!(row.event_type, "request.failed", "{}", row.event_type);
        assert_eq!(row.result.as_deref(), Some("error"));
    }

    #[tokio::test]
    async fn pending_request_cancel_guard_records_cancelled_on_drop_only() {
        let state = test_listener_state(7777);
        let dropped_req = "req-cancel-guard-dropped";
        let dropped_ctx = test_context(&state, dropped_req);
        record_v3_webui_started_for_context(&dropped_ctx).expect("record dropped started");
        {
            let fut = run_with_v3_pending_cancel_guard(dropped_ctx, std::future::pending::<()>());
            tokio::pin!(fut);
            let _ = futures_util::poll!(fut.as_mut());
        }
        let completed_req = "req-cancel-guard-completed";
        let completed_ctx = test_context(&state, completed_req);
        record_v3_webui_started_for_context(&completed_ctx).expect("record completed started");
        let value = run_with_v3_pending_cancel_guard(completed_ctx, async { 42 }).await;
        assert_eq!(value, 42);

        let rows = state.webui_observability.rows().unwrap();
        let dropped_row = rows
            .get(&build_v3_obs_request_key(7777, dropped_req))
            .expect("dropped request must be recorded");
        assert_eq!(dropped_row.event_type, "request.cancelled");
        let completed_row = rows
            .get(&build_v3_obs_request_key(7777, completed_req))
            .expect("completed request must stay started");
        assert_eq!(completed_row.event_type, "request.started");
    }
}
