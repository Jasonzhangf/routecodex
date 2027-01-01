//! V3-style aligned console formatter for `<state_dir>/server.log` lines.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use serde_json::Value;

const PORT_PROTO_WIDTH: usize = 16;
const ENDPOINT_WIDTH: usize = 22;
const SEQ_WIDTH: usize = 8;

const ANSI_RESET: &str = "\x1b[0m";
const ANSI_DIM: &str = "\x1b[2m";
const ANSI_CYAN: &str = "\x1b[36m";
const ANSI_GREEN: &str = "\x1b[32m";
const ANSI_YELLOW: &str = "\x1b[33m";
const ANSI_RED: &str = "\x1b[31m";

/// Determine whether ANSI colors should be emitted based on env overrides and TTY state.
pub fn should_use_color(is_tty: bool) -> bool {
    if let Ok(no_color) = std::env::var("NO_COLOR") {
        if !no_color.trim().is_empty() && no_color.trim() != "0" {
            return false;
        }
    }
    if let Ok(force) = std::env::var("CLICOLOR_FORCE") {
        if matches!(force.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
    }
    is_tty
}

/// Detect whether stdout is connected to an interactive terminal.
pub fn stdout_is_tty() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::isatty(libc::STDOUT_FILENO) == 1 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Format a unix timestamp in milliseconds as local `HH:MM:SS`.
pub fn format_local_hms(ts_ms: u64) -> String {
    let secs = (ts_ms / 1000) as libc::time_t;
    #[cfg(unix)]
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if !libc::localtime_r(&secs, &mut tm).is_null() {
            return format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec);
        }
    }
    let day_secs = (ts_ms / 1000) % 86_400;
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    let s = day_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn short_protocol(proto: &str) -> &str {
    match proto {
        "openai-responses" => "responses",
        "openai-chat" => "chat",
        "anthropic-messages" => "anthropic",
        "gemini-chat" => "gemini",
        "openai-images" => "images",
        other => other,
    }
}

fn default_endpoint(proto: &str) -> &str {
    match proto {
        "openai-responses" => "/v1/responses",
        "openai-chat" => "/v1/chat/completions",
        "anthropic-messages" => "/v1/messages",
        "gemini-chat" => "/v1beta/models",
        "openai-images" => "/v1/images/generations",
        _ => "/",
    }
}

fn pad_right(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        s.to_owned()
    } else {
        let mut out = String::with_capacity(s.len() + (width - len));
        out.push_str(s);
        for _ in 0..(width - len) {
            out.push(' ');
        }
        out
    }
}

fn format_target(provider: &str, key_alias: &str, model: &str) -> String {
    let prov = if provider.is_empty() { "-" } else { provider };
    let mdl = if model.is_empty() { "-" } else { model };
    if key_alias.is_empty() {
        format!("{prov}.{mdl}")
    } else {
        format!("{prov}[{key_alias}].{mdl}")
    }
}

fn format_usage_fields(obj: &Value) -> String {
    let mut parts = Vec::new();
    let usage_in = obj.get("usage_in").and_then(Value::as_u64);
    let usage_out = obj.get("usage_out").and_then(Value::as_u64);
    let usage_cached = obj.get("usage_cached").and_then(Value::as_u64);
    let usage_total = obj.get("usage_total").and_then(Value::as_u64);
    if let Some(inp) = usage_in {
        parts.push(format!("usage_in={inp}"));
    }
    if let Some(out) = usage_out {
        parts.push(format!("usage_out={out}"));
    }
    if let Some(cached) = usage_cached {
        match usage_in {
            Some(inp) if inp > 0 => {
                let pct = (cached as f64 / inp as f64) * 100.0;
                parts.push(format!("usage_cache={cached}/{inp}({pct:.1}%)"));
            }
            _ => parts.push(format!("usage_cache={cached}")),
        }
    }
    if let Some(total) = usage_total {
        parts.push(format!("usage_total={total}"));
    }
    parts.join(" ")
}

fn paint(text: &str, code: &str, use_color: bool) -> String {
    if use_color {
        format!("{code}{text}{ANSI_RESET}")
    } else {
        text.to_owned()
    }
}

fn format_access_event(obj: &Value, use_color: bool) -> Option<String> {
    let entry_proto = obj.get("entry_protocol").and_then(Value::as_str)?;
    let port = obj.get("port").and_then(Value::as_u64).unwrap_or(0);
    let ts_ms = obj.get("ts").and_then(Value::as_u64).unwrap_or(0);
    let provider = obj.get("target_provider").and_then(Value::as_str).unwrap_or("-");
    let model = obj.get("target_model").and_then(Value::as_str).unwrap_or("-");
    let key_alias = obj.get("key_alias").and_then(Value::as_str).unwrap_or("");
    let route_pool = obj.get("route_pool").and_then(Value::as_str).unwrap_or("default");
    let endpoint = obj
        .get("endpoint")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_endpoint(entry_proto));
    let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let status = obj.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
    let latency_ms = obj.get("latency_ms").and_then(Value::as_u64).unwrap_or(0);
    let finish_reason = obj.get("finish_reason").and_then(Value::as_str);
    let error_hint = obj.get("error_hint").and_then(Value::as_str);
    let session_id = obj.get("session_id").and_then(Value::as_str);
    let req_seq = obj.get("req_seq").and_then(Value::as_u64);
    let transport = if stream { "sse" } else { "json" };

    let inferred_event = if status == 0 && error_hint.is_none() {
        "route_selected"
    } else if (200..400).contains(&status) {
        "completed"
    } else {
        "failed"
    };
    let event = obj
        .get("event")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(inferred_event);

    let target = format_target(provider, key_alias, model);
    let left_proto = format!("[{}]", pad_right(&format!("{port}:{}", short_protocol(entry_proto)), PORT_PROTO_WIDTH));
    let left_target = format!("[{route_pool}:{target}]");
    let hms = if ts_ms > 0 { format_local_hms(ts_ms) } else { "--:--:--".to_owned() };
    let seq_col = match req_seq {
        Some(seq) => pad_right(&format!("[#{seq}]"), SEQ_WIDTH),
        None => pad_right("[-]", SEQ_WIDTH),
    };
    let ep_col = pad_right(&format!("[{endpoint}]"), ENDPOINT_WIDTH);

    let (icon, color, mut fields) = match event {
        "route_selected" => (
            "▶",
            ANSI_CYAN,
            format!("route={route_pool} target={target} transport={transport}"),
        ),
        "completed" => {
            let mut f = format!("status={status}");
            if let Some(fr) = finish_reason.filter(|s| !s.is_empty()) {
                f.push_str(&format!(" finish_reason={fr}"));
            }
            f.push_str(&format!(" elapsedMs={latency_ms}"));
            let usage = format_usage_fields(obj);
            if !usage.is_empty() {
                f.push(' ');
                f.push_str(&usage);
            }
            f.push_str(&format!(" transport={transport}"));
            ("✅", ANSI_GREEN, f)
        }
        _ => {
            let err_color = if (400..500).contains(&status) && status != 401 && status != 403 {
                ANSI_YELLOW
            } else {
                ANSI_RED
            };
            let mut f = format!("status={status} elapsedMs={latency_ms}");
            if let Some(hint) = error_hint.filter(|s| !s.is_empty()) {
                f.push_str(&format!(" error={hint}"));
            }
            f.push_str(&format!(" transport={transport}"));
            ("❌", err_color, f)
        }
    };

    if let Some(sid) = session_id.filter(|s| !s.is_empty()) {
        fields.push_str(&format!("  [sessionID:{sid}]"));
    }

    let prefix = format!("{left_proto}{left_target}");
    let head = format!("{} {} {}", paint(icon, color, use_color), ep_col, paint(&hms, ANSI_DIM, use_color));
    let body = format!("{seq_col}  {fields}");
    if use_color {
        Some(format!("{} {head} {body}", paint(&prefix, color, true)))
    } else {
        Some(format!("{prefix} {head} {body}"))
    }
}

fn format_supervisor_event(obj: &Value, use_color: bool) -> Option<String> {
    if obj.get("component").and_then(Value::as_str) != Some("supervisor") {
        return None;
    }
    let event = obj.get("event").and_then(Value::as_str).unwrap_or("event");
    let ts_ms = obj.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
    let hms = if ts_ms > 0 { format_local_hms(ts_ms) } else { "--:--:--".to_owned() };
    let gen = obj.get("generation").and_then(Value::as_u64);
    let sup_pid = obj.get("supervisor_pid").and_then(Value::as_u64);
    let mut fields = vec![event.to_owned()];
    if let Some(g) = gen {
        fields.push(format!("gen={g}"));
    }
    if let Some(pid) = sup_pid {
        fields.push(format!("sup_pid={pid}"));
    }
    if let Some(detail) = obj.get("detail").and_then(Value::as_object) {
        if let Some(child_pid) = detail.get("child_pid").and_then(Value::as_u64) {
            fields.push(format!("child_pid={child_pid}"));
        }
        if let Some(listeners) = detail.get("listeners").and_then(Value::as_array) {
            let ports: Vec<String> = listeners
                .iter()
                .filter_map(|l| l.get("port").and_then(Value::as_u64).map(|p| p.to_string()))
                .collect();
            if !ports.is_empty() {
                fields.push(format!("ports={}", ports.join(",")));
            }
        }
        if let Some(err) = detail.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            fields.push(format!("error={err}"));
        }
    }
    let tag = paint("[supervisor]", ANSI_CYAN, use_color);
    let ts_col = paint(&hms, ANSI_DIM, use_color);
    Some(format!("{tag} {ts_col} {}", fields.join(" ")))
}

/// Format a single `server.log` line into a V3-style aligned console line.
pub fn format_watch_line(raw: &str, use_color: bool) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        if let Ok(obj) = serde_json::from_str::<Value>(trimmed) {
            if let Some(formatted) = format_access_event(&obj, use_color) {
                return formatted;
            }
            if let Some(formatted) = format_supervisor_event(&obj, use_color) {
                return formatted;
            }
        }
    }
    if trimmed.contains("supervisor") || trimmed.contains("rccv4") {
        let tag = paint("[supervisor]", ANSI_CYAN, use_color);
        return format!("{tag} {trimmed}");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_route_selected_completed_and_failed_lines() {
        let start = r#"{"ts":1798789202000,"event":"route_selected","req_seq":42,"server_id":"s4444","port":4444,"entry_protocol":"openai-responses","route_pool":"default","endpoint":"/v1/responses","session_id":"sess-1","target_provider":"xingchiapi","target_model":"gpt-6.1-sol","key_alias":"xingchi102","stream":true,"status":0,"latency_ms":1}"#;
        let out_start = format_watch_line(start, false);
        assert!(out_start.contains("[4444:responses"), "{out_start}");
        assert!(out_start.contains("[default:xingchiapi[xingchi102].gpt-6.1-sol]"), "{out_start}");
        assert!(out_start.contains("▶ [/v1/responses]"), "{out_start}");
        assert!(out_start.contains("[#42]"), "{out_start}");
        assert!(out_start.contains("route=default target=xingchiapi[xingchi102].gpt-6.1-sol"), "{out_start}");
        assert!(out_start.contains("[sessionID:sess-1]"), "{out_start}");

        let ok = r#"{"ts":1798789208714,"event":"completed","req_seq":42,"server_id":"s4444","port":4444,"entry_protocol":"openai-responses","route_pool":"default","endpoint":"/v1/responses","session_id":"sess-1","target_provider":"xingchiapi","target_model":"gpt-6.1-sol","key_alias":"xingchi102","stream":true,"status":200,"latency_ms":6714,"finish_reason":"tool_calls","usage_in":30129,"usage_out":54,"usage_cached":16384,"usage_total":30183}"#;
        let out_ok = format_watch_line(ok, false);
        assert!(out_ok.contains("✅ [/v1/responses]"), "{out_ok}");
        assert!(out_ok.contains("status=200 finish_reason=tool_calls elapsedMs=6714"), "{out_ok}");
        assert!(out_ok.contains("usage_in=30129 usage_out=54 usage_cache=16384/30129(54.4%) usage_total=30183"), "{out_ok}");
        assert!(out_ok.contains("transport=sse"), "{out_ok}");

        let err = r#"{"ts":1798789210000,"event":"failed","req_seq":43,"server_id":"s7777","port":7777,"entry_protocol":"openai-chat","route_pool":"main","endpoint":"/v1/chat/completions","target_provider":"xingchiapi","target_model":"gpt-6.3-astra","key_alias":"xingchi28","stream":false,"status":404,"latency_ms":210,"error_hint":"model not found"}"#;
        let out_err = format_watch_line(err, false);
        assert!(out_err.contains("[7777:chat"), "{out_err}");
        assert!(out_err.contains("❌ [/v1/chat/completions]"), "{out_err}");
        assert!(out_err.contains("status=404 elapsedMs=210 error=model not found transport=json"), "{out_err}");
    }

    #[test]
    fn formats_legacy_json_and_plain_lines_gracefully() {
        let legacy = r#"{"entry_protocol":"openai-responses","key_alias":"xingchi28","latency_ms":2907,"port":7777,"server_id":"responses_v3_7777","status":200,"stream":true,"target_model":"gpt-6.1-sol","target_provider":"xingchiapi","ts":1798789177920}"#;
        let out = format_watch_line(legacy, false);
        assert!(out.contains("[7777:responses"), "{out}");
        assert!(out.contains("✅ [/v1/responses]"), "{out}");
        assert!(out.contains("status=200 elapsedMs=2907 transport=sse"), "{out}");

        let plain = "rccv4 child started generation=2";
        assert_eq!(format_watch_line(plain, false), "[supervisor] rccv4 child started generation=2");

        let sup = r#"{"component":"supervisor","detail":{"listeners":[{"bind":"127.0.0.1","port":4444,"server_id":"s4444"},{"bind":"127.0.0.1","port":7777,"server_id":"s7777"}]},"event":"supervisor_starting","generation":2,"supervisor_pid":5592,"ts_ms":1798789606067}"#;
        let out_sup = format_watch_line(sup, false);
        assert!(out_sup.contains("[supervisor]"), "{out_sup}");
        assert!(out_sup.contains("supervisor_starting gen=2 sup_pid=5592 ports=4444,7777"), "{out_sup}");

        let colored = format_watch_line(legacy, true);
        assert!(colored.contains("\x1b["), "{colored}");
    }
}
