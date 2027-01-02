// @chip:circuit-pure
//! V3-aligned 3-column console formatter with 24-bit RGB per-session ANSI colors.
//!
//! Pure formatter ready to leave `tools/v4-ast-gate/shell-allowlist.json`.

#[path = "watch_render.rs"]
mod watch_render;

use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::Value;

pub use watch_render::{
    align_display_width, char_display_width, display_width, fit_display_width, format_local_hms,
    resolve_session_color, truncate_display_width_middle,
};
use watch_render::{
    default_endpoint, format_layered, format_target, format_usage_fields,
    resolve_console_color_policy, resolve_entry_color_key, short_protocol, ANSI_DEBUG_DIM,
    ANSI_ERROR_RED, ANSI_ERROR_TEXT_WHITE, ANSI_REQUEST_CYAN, ANSI_RESET, CONTENT_TAG_WIDTH,
    PORT_PROTO_WIDTH, PROJECT_WIDTH, REQUEST_COUNT_WIDTH,
};

/// Match V3 console color policy: ON by default unless explicitly disabled.
pub fn is_console_color_enabled(no_color_flag: bool) -> bool {
    let routecodex_force = std::env::var("ROUTECODEX_FORCE_LOG_COLOR")
        .ok()
        .or_else(|| std::env::var("RCC_FORCE_LOG_COLOR").ok())
        .unwrap_or_default();
    let no_color_env = std::env::var("NO_COLOR").ok();
    let force_color_env = std::env::var("FORCE_COLOR").ok();
    resolve_console_color_policy(
        no_color_flag,
        &routecodex_force,
        no_color_env.as_deref(),
        force_color_env.as_deref(),
    )
}

struct AccessContext<'a> {
    obj: &'a Value,
    endpoint: &'a str,
    route_pool: &'a str,
    project: &'a str,
    target: String,
    prefix: String,
    hms: String,
    seq_col: String,
    sid: &'a str,
    req_label: String,
    session_id: Option<&'a str>,
    req_seq: Option<u64>,
    transport: &'static str,
    status: u16,
    latency_ms: u64,
    finish_reason: Option<&'a str>,
    error_hint: Option<&'a str>,
    use_color: bool,
}

fn non_empty_str<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn format_hms_or_dash(ts_ms: u64) -> String {
    mux::mux2_lazy(cmp::gt(ts_ms, 0), ts_ms, format_local_hms, |_| {
        "--:--:--".to_owned()
    })
}

fn session_color(ctx: &AccessContext<'_>) -> String {
    resolve_entry_color_key(ctx.obj, ctx.project, ctx.session_id, ctx.req_seq)
        .and_then(|k| resolve_session_color(&k))
        .unwrap_or_else(|| ANSI_REQUEST_CYAN.to_owned())
}

fn format_route_selected_event(ctx: &AccessContext<'_>) -> String {
    let tag = align_display_width(&format!("▶ [{}]", ctx.endpoint), CONTENT_TAG_WIDTH);
    let headline = format!(
        "{} {tag} {} {} route={} target={} reason=pool:{}",
        ctx.prefix, ctx.hms, ctx.seq_col, ctx.route_pool, ctx.target, ctx.route_pool
    );
    let tail = format!(
        "[sessionID:{}] [virtual-router-hit] {} req={} event=route_selected transport={}",
        ctx.sid, ctx.hms, ctx.req_label, ctx.transport
    );
    format_layered(&headline, &tail, &session_color(ctx), ctx.use_color)
}

fn format_completed_event(ctx: &AccessContext<'_>) -> String {
    let tag = align_display_width(&format!("✅ [{}]", ctx.endpoint), CONTENT_TAG_WIDTH);
    let usage = format_usage_fields(ctx.obj);
    let parts = [
        Some(ctx.seq_col.clone()),
        Some(format!("status={}", ctx.status)),
        ctx.finish_reason
            .filter(|s| !s.is_empty())
            .map(|fr| format!("finish_reason={fr}")),
        Some(format!(
            "elapsedMs={}.0 reason=pool:{}",
            ctx.latency_ms, ctx.route_pool
        )),
        mux::gate_opt(!usage.is_empty(), usage),
        Some(format!("transport={}", ctx.transport)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    let headline = format!("{} {tag} {} {parts}", ctx.prefix, ctx.hms);
    let tail = format!(
        "[sessionID:{}] [response-complete] {} req={} event=completed",
        ctx.sid, ctx.hms, ctx.req_label
    );
    format_layered(&headline, &tail, &session_color(ctx), ctx.use_color)
}

fn highlight_error_tok(tok: String, use_color: bool) -> String {
    mux::mux2_lazy(
        use_color,
        tok,
        |t| format!("{ANSI_ERROR_TEXT_WHITE}{t}{ANSI_ERROR_RED}"),
        |t| t,
    )
}

fn format_failed_event(ctx: &AccessContext<'_>) -> String {
    let tag = align_display_width("❌ [provider-error]", CONTENT_TAG_WIDTH);
    let target_disp = highlight_error_tok(format!("target={}", ctx.target), ctx.use_color);
    let status_disp = highlight_error_tok(format!("causeStatus={}", ctx.status), ctx.use_color);
    let parts = [
        Some(format!(
            "{} {target_disp} {status_disp} elapsedMs={}.0",
            ctx.seq_col, ctx.latency_ms
        )),
        ctx.error_hint
            .filter(|s| !s.is_empty())
            .map(|hint| format!("message={hint}")),
        Some(format!("transport={}", ctx.transport)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    let headline = format!("{} {tag} {} {parts}", ctx.prefix, ctx.hms);
    let tail = format!("[sessionID:{}]", ctx.sid);
    format_layered(&headline, &tail, ANSI_ERROR_RED, ctx.use_color)
}

fn infer_access_event(status: u16, error_hint: Option<&str>) -> &'static str {
    let is_route = logic::and(cmp::eq(status, 0), cmp::is_none(&error_hint));
    let is_ok = (200..400).contains(&status);
    mux::priority_mux([(is_route, "route_selected"), (is_ok, "completed")], "failed")
}

fn build_access_context<'a>(obj: &'a Value, use_color: bool) -> Option<AccessContext<'a>> {
    let entry_proto = obj.get("entry_protocol").and_then(Value::as_str)?;
    let port = obj.get("port").and_then(Value::as_u64).unwrap_or(0);
    let ts_ms = obj.get("ts").and_then(Value::as_u64).unwrap_or(0);
    let provider = obj.get("target_provider").and_then(Value::as_str).unwrap_or("-");
    let model = obj.get("target_model").and_then(Value::as_str).unwrap_or("-");
    let key_alias = obj.get("key_alias").and_then(Value::as_str).unwrap_or("");
    let route_pool = non_empty_str(obj, "route_pool").unwrap_or("default");
    let project = non_empty_str(obj, "project").unwrap_or("-");
    let endpoint = obj
        .get("endpoint")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_endpoint(entry_proto));
    let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let session_id = non_empty_str(obj, "session_id");
    let req_seq = obj.get("req_seq").and_then(Value::as_u64);
    let target = format_target(provider, key_alias, model);
    let port_proto = fit_display_width(&format!("{port}:{}", short_protocol(entry_proto)), PORT_PROTO_WIDTH);
    let proj_col = fit_display_width(project, PROJECT_WIDTH);
    let seq_str = req_seq.map_or_else(|| "[-]".to_owned(), |seq| format!("[#{seq}]"));
    Some(AccessContext {
        obj,
        endpoint,
        route_pool,
        project,
        prefix: format!("[{port_proto}][{proj_col}][{route_pool}:{target}]"),
        target,
        hms: format_hms_or_dash(ts_ms),
        seq_col: align_display_width(&seq_str, REQUEST_COUNT_WIDTH),
        sid: session_id.unwrap_or("-"),
        req_label: req_seq.map_or_else(|| "-".to_owned(), |seq| format!("#{seq}")),
        session_id,
        req_seq,
        transport: mux::mux2(stream, "sse", "json"),
        status: obj.get("status").and_then(Value::as_u64).unwrap_or(0) as u16,
        latency_ms: obj.get("latency_ms").and_then(Value::as_u64).unwrap_or(0),
        finish_reason: obj.get("finish_reason").and_then(Value::as_str),
        error_hint: obj.get("error_hint").and_then(Value::as_str),
        use_color,
    })
}

fn format_access_event(obj: &Value, use_color: bool) -> Option<String> {
    let ctx = build_access_context(obj, use_color)?;
    let event = obj
        .get("event")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| infer_access_event(ctx.status, ctx.error_hint));
    Some(mux::priority_mux_lazy(
        &ctx,
        [
            (cmp::eq(event, "route_selected"), format_route_selected_event),
            (cmp::eq(event, "completed"), format_completed_event),
        ],
        format_failed_event,
    ))
}

fn supervisor_detail_fields(detail: &serde_json::Map<String, Value>) -> Vec<String> {
    let ports = detail
        .get("listeners")
        .and_then(Value::as_array)
        .map(|listeners| {
            listeners
                .iter()
                .filter_map(|l| l.get("port").and_then(Value::as_u64).map(|p| p.to_string()))
                .collect::<Vec<_>>()
        })
        .filter(|p| !p.is_empty())
        .map(|p| format!("ports={}", p.join(",")));
    [
        detail
            .get("child_pid")
            .and_then(Value::as_u64)
            .map(|cp| format!("child_pid={cp}")),
        ports,
        detail
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|err| format!("error={err}")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn format_supervisor_event(obj: &Value, use_color: bool) -> Option<String> {
    let is_sup = cmp::eq(obj.get("component").and_then(Value::as_str), Some("supervisor"));
    mux::gate_opt(is_sup, obj).map(|o| {
        let event = o.get("event").and_then(Value::as_str).unwrap_or("event");
        let hms = format_hms_or_dash(o.get("ts_ms").and_then(Value::as_u64).unwrap_or(0));
        let mut fields = [
            Some(event.to_owned()),
            o.get("generation").and_then(Value::as_u64).map(|g| format!("gen={g}")),
            o.get("supervisor_pid").and_then(Value::as_u64).map(|p| format!("sup_pid={p}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        fields.extend(
            o.get("detail")
                .and_then(Value::as_object)
                .map(supervisor_detail_fields)
                .unwrap_or_default(),
        );
        let joined = fields.join(" ");
        mux::mux2_lazy(
            use_color,
            joined,
            |body| format!("{ANSI_REQUEST_CYAN}[supervisor]{ANSI_RESET} {ANSI_DEBUG_DIM}{hms}{ANSI_RESET} {body}"),
            |body| format!("[supervisor] {hms} {body}"),
        )
    })
}

fn format_plain_line(trimmed: &str, use_color: bool) -> String {
    let is_sup_text = logic::or(trimmed.contains("supervisor"), trimmed.contains("rccv4"));
    mux::mux2_lazy(
        is_sup_text,
        trimmed,
        |t| {
            mux::mux2_lazy(
                use_color,
                t,
                |s| format!("{ANSI_REQUEST_CYAN}[supervisor]{ANSI_RESET} {s}"),
                |s| format!("[supervisor] {s}"),
            )
        },
        str::to_owned,
    )
}

/// Format a single `server.log` line into a V3-aligned 3-column console line.
pub fn format_watch_line(raw: &str, use_color: bool) -> String {
    let trimmed = raw.trim();
    mux::mux2_lazy(
        trimmed.is_empty(),
        trimmed,
        |_| String::new(),
        |t| {
            let is_json = logic::and(t.starts_with('{'), t.ends_with('}'));
            mux::gate_opt(is_json, t)
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|obj| {
                    format_access_event(&obj, use_color)
                        .or_else(|| format_supervisor_event(&obj, use_color))
                })
                .unwrap_or_else(|| format_plain_line(t, use_color))
        },
    )
}

#[cfg(test)]
#[path = "watch_format_tests.rs"]
mod watch_format_tests;
