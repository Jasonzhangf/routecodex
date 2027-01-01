//! V3-aligned 3-column console formatter with 24-bit RGB per-session ANSI colors.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use serde_json::Value;

const PORT_PROTO_WIDTH: usize = 24;
const PROJECT_WIDTH: usize = 20;
const CONTENT_TAG_WIDTH: usize = 24;
const REQUEST_COUNT_WIDTH: usize = 18;

const ANSI_RESET: &str = "\x1b[0m";
const ANSI_REQUEST_CYAN: &str = "\x1b[36m";
const ANSI_DEBUG_DIM: &str = "\x1b[2;90m";
const ANSI_ERROR_RED: &str = "\x1b[31m";
const ANSI_ERROR_TEXT_WHITE: &str = "\x1b[97m";

fn parse_force_color_value(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Match V3 console color policy: ON by default unless explicitly disabled.
pub fn is_console_color_enabled(no_color_flag: bool) -> bool {
    if no_color_flag {
        return false;
    }
    let routecodex_force = std::env::var("ROUTECODEX_FORCE_LOG_COLOR")
        .ok()
        .or_else(|| std::env::var("RCC_FORCE_LOG_COLOR").ok())
        .unwrap_or_default();
    if let Some(enabled) = parse_force_color_value(&routecodex_force) {
        return enabled;
    }
    if let Ok(no_color) = std::env::var("NO_COLOR") {
        let trimmed = no_color.trim();
        if !trimmed.is_empty() && trimmed != "0" {
            return false;
        }
    }
    if let Ok(force_color) = std::env::var("FORCE_COLOR") {
        if force_color.trim() == "0" {
            return false;
        }
    }
    true
}

/// Exact V3 Unicode display width for terminal alignment (emojis & CJK = width 2).
pub fn char_display_width(character: char) -> usize {
    let codepoint = character as u32;
    if character.is_control()
        || matches!(
            codepoint,
            0x0300..=0x036F
                | 0x1AB0..=0x1AFF
                | 0x1DC0..=0x1DFF
                | 0x20D0..=0x20FF
                | 0xFE00..=0xFE0F
        )
    {
        0
    } else if matches!(
        codepoint,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x2705
            | 0x274C
            | 0x1F000..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        2
    } else {
        1
    }
}

pub fn display_width(value: &str) -> usize {
    value.chars().map(char_display_width).sum()
}

pub fn align_display_width(value: &str, width: usize) -> String {
    let current = display_width(value);
    if current >= width {
        return value.to_owned();
    }
    format!("{value}{}", " ".repeat(width - current))
}

pub fn truncate_display_width_middle(value: &str, width: usize) -> String {
    if display_width(value) <= width || width < 3 {
        return value.to_owned();
    }
    let remaining = width - 3;
    let prefix_width = remaining.div_ceil(2);
    let suffix_width = remaining / 2;

    let mut prefix = String::new();
    let mut used_prefix = 0usize;
    for ch in value.chars() {
        let cw = char_display_width(ch);
        if used_prefix + cw > prefix_width {
            break;
        }
        prefix.push(ch);
        used_prefix += cw;
    }

    let mut suffix = Vec::new();
    let mut used_suffix = 0usize;
    for ch in value.chars().rev() {
        let cw = char_display_width(ch);
        if used_suffix + cw > suffix_width {
            break;
        }
        suffix.push(ch);
        used_suffix += cw;
    }
    suffix.reverse();
    format!("{prefix}...{}", suffix.into_iter().collect::<String>())
}

pub fn fit_display_width(value: &str, width: usize) -> String {
    align_display_width(&truncate_display_width_middle(value, width), width)
}

fn hash_session_color_token(value: &str) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for byte in value.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x01000193);
    }
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x7feb352d);
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x846ca68b);
    hash ^= hash >> 16;
    hash
}

fn hsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> (u8, u8, u8) {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let hue_prime = hue / 60.0;
    let x = chroma * (1.0 - ((hue_prime % 2.0) - 1.0).abs());
    let (r1, g1, b1) = if hue_prime < 1.0 {
        (chroma, x, 0.0)
    } else if hue_prime < 2.0 {
        (x, chroma, 0.0)
    } else if hue_prime < 3.0 {
        (0.0, chroma, x)
    } else if hue_prime < 4.0 {
        (0.0, x, chroma)
    } else if hue_prime < 5.0 {
        (x, 0.0, chroma)
    } else {
        (chroma, 0.0, x)
    };
    let m = lightness - chroma / 2.0;
    let to_ch = |v: f64| -> u8 { ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8 };
    (to_ch(r1), to_ch(g1), to_ch(b1))
}

/// Exact V3 24-bit RGB session color escape code, avoiding red hues reserved for errors.
pub fn resolve_session_color(session_key: &str) -> Option<String> {
    let trimmed = session_key.trim();
    if trimmed.is_empty() {
        return None;
    }
    let hash = hash_session_color_token(trimmed);
    let mut hue = (hash % 3600) as f64 / 10.0;
    if !(18.0..342.0).contains(&hue) {
        hue = (hue + 47.0) % 360.0;
    }
    let saturation = 0.62 + (((hash >> 12) & 0xff) as f64 / 255.0) * 0.24;
    let lightness = 0.50 + (((hash >> 20) & 0xff) as f64 / 255.0) * 0.16;
    let (r, g, b) = hsl_to_rgb(hue, saturation, lightness);
    Some(format!("\x1b[38;2;{r};{g};{b}m"))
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
    format!(
        "{:02}:{:02}:{:02}",
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60
    )
}

fn short_protocol(proto: &str) -> &str {
    match proto {
        "openai-responses" => "responses",
        "openai-chat" => "openai_chat",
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

fn resolve_entry_color_key(
    obj: &Value,
    project: &str,
    session_id: Option<&str>,
    req_seq: Option<u64>,
) -> Option<String> {
    obj.get("color_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| session_id.map(str::to_owned))
        .or_else(|| (project != "-").then(|| project.to_owned()))
        .or_else(|| req_seq.map(|seq| format!("req:{seq}")))
}

fn format_layered(headline: &str, tail: &str, color: &str, use_color: bool) -> String {
    if use_color {
        format!("{color}{headline}{ANSI_RESET}{ANSI_DEBUG_DIM}  {tail}{ANSI_RESET}")
    } else {
        format!("{headline}  {tail}")
    }
}

fn format_access_event(obj: &Value, use_color: bool) -> Option<String> {
    let entry_proto = obj.get("entry_protocol").and_then(Value::as_str)?;
    let port = obj.get("port").and_then(Value::as_u64).unwrap_or(0);
    let ts_ms = obj.get("ts").and_then(Value::as_u64).unwrap_or(0);
    let provider = obj.get("target_provider").and_then(Value::as_str).unwrap_or("-");
    let model = obj.get("target_model").and_then(Value::as_str).unwrap_or("-");
    let key_alias = obj.get("key_alias").and_then(Value::as_str).unwrap_or("");
    let route_pool = obj
        .get("route_pool")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    let project = obj
        .get("project")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("-");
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
    let session_id = obj
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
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
    let port_proto = fit_display_width(&format!("{port}:{}", short_protocol(entry_proto)), PORT_PROTO_WIDTH);
    let proj_col = fit_display_width(project, PROJECT_WIDTH);
    let prefix = format!("[{port_proto}][{proj_col}][{route_pool}:{target}]");
    let hms = if ts_ms > 0 { format_local_hms(ts_ms) } else { "--:--:--".to_owned() };
    let seq_str = req_seq.map_or_else(|| "[-]".to_owned(), |seq| format!("[#{seq}]"));
    let seq_col = align_display_width(&seq_str, REQUEST_COUNT_WIDTH);
    let sid = session_id.unwrap_or("-");
    let req_label = req_seq.map_or_else(|| "-".to_owned(), |seq| format!("#{seq}"));

    if event == "route_selected" {
        let tag = align_display_width(&format!("▶ [{endpoint}]"), CONTENT_TAG_WIDTH);
        let headline = format!("{prefix} {tag} {hms} {seq_col} route={route_pool} target={target} reason=pool:{route_pool}");
        let tail = format!("[sessionID:{sid}] [virtual-router-hit] {hms} req={req_label} event=route_selected transport={transport}");
        let color = resolve_entry_color_key(obj, project, session_id, req_seq)
            .and_then(|k| resolve_session_color(&k))
            .unwrap_or_else(|| ANSI_REQUEST_CYAN.to_owned());
        return Some(format_layered(&headline, &tail, &color, use_color));
    }

    if event == "completed" {
        let tag = align_display_width(&format!("✅ [{endpoint}]"), CONTENT_TAG_WIDTH);
        let mut fields = format!("{seq_col} status={status}");
        if let Some(fr) = finish_reason.filter(|s| !s.is_empty()) {
            fields.push_str(&format!(" finish_reason={fr}"));
        }
        fields.push_str(&format!(" elapsedMs={latency_ms}.0 reason=pool:{route_pool}"));
        let usage = format_usage_fields(obj);
        if !usage.is_empty() {
            fields.push(' ');
            fields.push_str(&usage);
        }
        fields.push_str(&format!(" transport={transport}"));
        let headline = format!("{prefix} {tag} {hms} {fields}");
        let tail = format!("[sessionID:{sid}] [response-complete] {hms} req={req_label} event=completed");
        let color = resolve_entry_color_key(obj, project, session_id, req_seq)
            .and_then(|k| resolve_session_color(&k))
            .unwrap_or_else(|| ANSI_REQUEST_CYAN.to_owned());
        return Some(format_layered(&headline, &tail, &color, use_color));
    }

    let tag = align_display_width("❌ [provider-error]", CONTENT_TAG_WIDTH);
    let target_tok = format!("target={target}");
    let status_tok = format!("causeStatus={status}");
    let target_disp = if use_color {
        format!("{ANSI_ERROR_TEXT_WHITE}{target_tok}{ANSI_ERROR_RED}")
    } else {
        target_tok
    };
    let status_disp = if use_color {
        format!("{ANSI_ERROR_TEXT_WHITE}{status_tok}{ANSI_ERROR_RED}")
    } else {
        status_tok
    };
    let mut fields = format!("{seq_col} {target_disp} {status_disp} elapsedMs={latency_ms}.0");
    if let Some(hint) = error_hint.filter(|s| !s.is_empty()) {
        fields.push_str(&format!(" message={hint}"));
    }
    fields.push_str(&format!(" transport={transport}"));
    let headline = format!("{prefix} {tag} {hms} {fields}");
    let tail = format!("[sessionID:{sid}]");
    Some(format_layered(&headline, &tail, ANSI_ERROR_RED, use_color))
}

fn format_supervisor_event(obj: &Value, use_color: bool) -> Option<String> {
    if obj.get("component").and_then(Value::as_str) != Some("supervisor") {
        return None;
    }
    let event = obj.get("event").and_then(Value::as_str).unwrap_or("event");
    let ts_ms = obj.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
    let hms = if ts_ms > 0 { format_local_hms(ts_ms) } else { "--:--:--".to_owned() };
    let mut fields = vec![event.to_owned()];
    if let Some(g) = obj.get("generation").and_then(Value::as_u64) {
        fields.push(format!("gen={g}"));
    }
    if let Some(pid) = obj.get("supervisor_pid").and_then(Value::as_u64) {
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
    if use_color {
        Some(format!("{ANSI_REQUEST_CYAN}[supervisor]{ANSI_RESET} {ANSI_DEBUG_DIM}{hms}{ANSI_RESET} {}", fields.join(" ")))
    } else {
        Some(format!("[supervisor] {hms} {}", fields.join(" ")))
    }
}

/// Format a single `server.log` line into a V3-aligned 3-column console line.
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
        if use_color {
            return format!("{ANSI_REQUEST_CYAN}[supervisor]{ANSI_RESET} {trimmed}");
        }
        return format!("[supervisor] {trimmed}");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_v3_three_column_layout_and_ansi_colors() {
        let start = r#"{"ts":1798789202000,"event":"route_selected","req_seq":42,"server_id":"s4444","port":4444,"entry_protocol":"openai-responses","route_pool":"default","endpoint":"/v1/responses","project":"routecodex","color_key":"sess-1","session_id":"sess-1","target_provider":"xingchiapi","target_model":"gpt-6.1-sol","key_alias":"xingchi102","stream":true,"status":0,"latency_ms":1}"#;
        let ok = r#"{"ts":1798789208714,"event":"completed","req_seq":42,"server_id":"s4444","port":4444,"entry_protocol":"openai-responses","route_pool":"default","endpoint":"/v1/responses","project":"routecodex","color_key":"sess-1","session_id":"sess-1","target_provider":"xingchiapi","target_model":"gpt-6.1-sol","key_alias":"xingchi102","stream":true,"status":200,"latency_ms":6714,"finish_reason":"tool_calls","usage_in":30129,"usage_out":54,"usage_cached":16384,"usage_total":30183}"#;
        let err = r#"{"ts":1798789210000,"event":"failed","req_seq":43,"server_id":"s7777","port":7777,"entry_protocol":"openai-chat","route_pool":"main","endpoint":"/v1/chat/completions","project":"routecodex","session_id":"sess-2","target_provider":"xingchiapi","target_model":"gpt-6.3-astra","key_alias":"xingchi28","stream":false,"status":404,"latency_ms":210,"error_hint":"type=model_not_found message=model not found"}"#;

        let start_plain = format_watch_line(start, false);
        let ok_plain = format_watch_line(ok, false);
        let err_plain = format_watch_line(err, false);

        assert!(!start_plain.contains("\x1b["), "{start_plain}");
        assert!(start_plain.starts_with("[4444:responses          ][routecodex          ][default:xingchiapi[xingchi102].gpt-6.1-sol] "), "{start_plain}");
        assert!(start_plain.contains("route=default target=xingchiapi[xingchi102].gpt-6.1-sol reason=pool:default"), "{start_plain}");
        assert!(start_plain.contains("[sessionID:sess-1] [virtual-router-hit]"), "{start_plain}");

        assert!(ok_plain.contains("status=200 finish_reason=tool_calls elapsedMs=6714.0 reason=pool:default usage_in=30129 usage_out=54 usage_cache=16384/30129(54.4%) usage_total=30183 transport=sse"), "{ok_plain}");
        assert!(ok_plain.contains("[sessionID:sess-1] [response-complete]"), "{ok_plain}");

        let start_time_col = display_width(start_plain.split("[#42]").next().expect("seq")) + 0;
        let ok_time_col = display_width(ok_plain.split("[#42]").next().expect("seq")) + 0;
        assert_eq!(start_time_col, ok_time_col, "emoji display width misaligned:\n{start_plain}\n{ok_plain}");

        assert!(err_plain.contains("[7777:openai_chat        ][routecodex          ][main:xingchiapi[xingchi28].gpt-6.3-astra]"), "{err_plain}");
        assert!(err_plain.contains("❌ [provider-error]"), "{err_plain}");
        assert!(err_plain.contains("target=xingchiapi[xingchi28].gpt-6.3-astra causeStatus=404 elapsedMs=210.0 message=type=model_not_found message=model not found"), "{err_plain}");

        let start_color = format_watch_line(start, true);
        let ok_color = format_watch_line(ok, true);
        let err_color = format_watch_line(err, true);
        assert!(start_color.contains("\x1b[38;2;") && start_color.contains("\x1b[2;90m"), "{start_color:?}");
        assert!(ok_color.contains("\x1b[38;2;") && ok_color.contains("\x1b[2;90m"), "{ok_color:?}");
        assert!(err_color.contains("\x1b[31m") && err_color.contains("\x1b[97m") && err_color.contains("\x1b[2;90m"), "{err_color:?}");
        assert_eq!(
            resolve_session_color("sess-1"),
            resolve_session_color("sess-1"),
            "session color must be deterministic"
        );
    }

    #[test]
    fn color_policy_defaults_on_and_honors_no_color_flag() {
        assert!(!is_console_color_enabled(true));
        if std::env::var("NO_COLOR").ok().unwrap_or_default().is_empty()
            && std::env::var("FORCE_COLOR").ok().unwrap_or_default() != "0"
            && std::env::var("ROUTECODEX_FORCE_LOG_COLOR").ok().unwrap_or_default().is_empty()
            && std::env::var("RCC_FORCE_LOG_COLOR").ok().unwrap_or_default().is_empty()
        {
            assert!(is_console_color_enabled(false));
        }
    }

    #[test]
    fn formats_legacy_and_supervisor_lines() {
        let legacy = r#"{"entry_protocol":"openai-responses","key_alias":"xingchi28","latency_ms":2907,"port":7777,"server_id":"responses_v3_7777","status":200,"stream":true,"target_model":"gpt-6.1-sol","target_provider":"xingchiapi","ts":1798789177920}"#;
        let out = format_watch_line(legacy, false);
        assert!(out.contains("[7777:responses          ][-                   ][default:xingchiapi[xingchi28].gpt-6.1-sol]"), "{out}");
        assert!(out.contains("status=200 elapsedMs=2907.0 reason=pool:default transport=sse"), "{out}");

        let sup = r#"{"component":"supervisor","detail":{"listeners":[{"bind":"127.0.0.1","port":4444,"server_id":"s4444"},{"bind":"127.0.0.1","port":7777,"server_id":"s7777"}]},"event":"supervisor_starting","generation":2,"supervisor_pid":5592,"ts_ms":1798789606067}"#;
        let out_sup = format_watch_line(sup, false);
        assert!(out_sup.contains("[supervisor]") && out_sup.contains("supervisor_starting gen=2 sup_pid=5592 ports=4444,7777"), "{out_sup}");
        assert!(format_watch_line(sup, true).contains("\x1b[36m[supervisor]\x1b[0m"));
    }
}
