// @chip:circuit-pure
//! Pure terminal width alignment, ANSI 24-bit session color, and field-rendering helpers.

use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::Value;

pub(crate) const PORT_PROTO_WIDTH: usize = 24;
pub(crate) const PROJECT_WIDTH: usize = 20;
pub(crate) const CONTENT_TAG_WIDTH: usize = 24;
pub(crate) const REQUEST_COUNT_WIDTH: usize = 18;

pub(crate) const ANSI_RESET: &str = "\x1b[0m";
pub(crate) const ANSI_REQUEST_CYAN: &str = "\x1b[36m";
pub(crate) const ANSI_DEBUG_DIM: &str = "\x1b[2;90m";
pub(crate) const ANSI_ERROR_RED: &str = "\x1b[31m";
pub(crate) const ANSI_ERROR_TEXT_WHITE: &str = "\x1b[97m";

// @table:protocols id=v4.protocols.watch_force_color_tokens object=ServerSupervisor
const FORCE_COLOR_TOKENS: &[(&str, bool)] = &[
    ("1", true),
    ("true", true),
    ("yes", true),
    ("on", true),
    ("0", false),
    ("false", false),
    ("no", false),
    ("off", false),
];

// @table:protocols id=v4.protocols.watch_short_protocols object=ServerSupervisor
const SHORT_PROTOCOL_MAP: &[(&str, &str)] = &[
    ("openai-responses", "responses"),
    ("openai-chat", "openai_chat"),
    ("anthropic-messages", "anthropic"),
    ("gemini-chat", "gemini"),
    ("openai-images", "images"),
];

// @table:protocols id=v4.protocols.watch_default_endpoints object=ServerSupervisor
const DEFAULT_ENDPOINT_MAP: &[(&str, &str)] = &[
    ("openai-responses", "/v1/responses"),
    ("openai-chat", "/v1/chat/completions"),
    ("anthropic-messages", "/v1/messages"),
    ("gemini-chat", "/v1beta/models"),
    ("openai-images", "/v1/images/generations"),
];

const ZERO_WIDTH_RANGES: &[(u32, u32)] = &[
    (0x0300, 0x036F),
    (0x1AB0, 0x1AFF),
    (0x1DC0, 0x1DFF),
    (0x20D0, 0x20FF),
    (0xFE00, 0xFE0F),
];

const WIDE_CHAR_RANGES: &[(u32, u32)] = &[
    (0x1100, 0x115F),
    (0x2329, 0x232A),
    (0x2E80, 0xA4CF),
    (0xAC00, 0xD7A3),
    (0xF900, 0xFAFF),
    (0xFE10, 0xFE19),
    (0xFE30, 0xFE6F),
    (0xFF00, 0xFF60),
    (0xFFE0, 0xFFE6),
    (0x2705, 0x2705),
    (0x274C, 0x274C),
    (0x1F000, 0x1FAFF),
    (0x20000, 0x3FFFD),
];

pub(crate) fn parse_force_color_value(raw: &str) -> Option<bool> {
    let key = raw.trim().to_ascii_lowercase();
    lut::lookup_unique(FORCE_COLOR_TOKENS, |&(k, _)| cmp::eq(k, key.as_str()))
        .ok()
        .map(|&(_, v)| v)
}

pub(crate) fn resolve_console_color_policy(
    no_color_flag: bool,
    routecodex_force: &str,
    no_color_env: Option<&str>,
    force_color_env: Option<&str>,
) -> bool {
    let no_color_disables = no_color_env
        .map(str::trim)
        .map(|s| logic::and(!s.is_empty(), cmp::ne(s, "0")))
        .unwrap_or(false);
    let force_zero_disables = force_color_env
        .map(|s| cmp::eq(s.trim(), "0"))
        .unwrap_or(false);
    let default_enabled = logic::not(logic::or(no_color_disables, force_zero_disables));
    let resolved = parse_force_color_value(routecodex_force).unwrap_or(default_enabled);
    mux::mux2(no_color_flag, false, resolved)
}

fn in_any_range(codepoint: u32, ranges: &[(u32, u32)]) -> bool {
    ranges
        .iter()
        .fold(false, |acc, &(lo, hi)| logic::or(acc, cmp::in_range_incl(codepoint, lo, hi)))
}

/// Exact V3 Unicode display width for terminal alignment (emojis & CJK = width 2).
pub fn char_display_width(character: char) -> usize {
    let codepoint = character as u32;
    let is_zero = logic::or(
        character.is_control(),
        in_any_range(codepoint, ZERO_WIDTH_RANGES),
    );
    let is_wide = in_any_range(codepoint, WIDE_CHAR_RANGES);
    mux::priority_mux([(is_zero, 0), (is_wide, 2)], 1)
}

pub fn display_width(value: &str) -> usize {
    value.chars().map(char_display_width).sum()
}

pub fn align_display_width(value: &str, width: usize) -> String {
    let current = display_width(value);
    mux::mux2_lazy(
        cmp::ge(current, width),
        value,
        str::to_owned,
        |v| format!("{v}{}", " ".repeat(width - current)),
    )
}

fn take_within_width(chars: impl Iterator<Item = char>, limit: usize) -> Vec<char> {
    chars
        .scan((0usize, false), |(used, stopped), ch| {
            let next = used.saturating_add(char_display_width(ch));
            let take = logic::and(!*stopped, cmp::le(next, limit));
            *used = mux::mux2(take, next, *used);
            *stopped = logic::or(*stopped, !take);
            mux::gate_opt(!*stopped, ch)
        })
        .collect()
}

pub fn truncate_display_width_middle(value: &str, width: usize) -> String {
    let passthrough = logic::or(cmp::le(display_width(value), width), cmp::lt(width, 3));
    mux::mux2_lazy(passthrough, value, str::to_owned, |v| {
        let remaining = width - 3;
        let prefix_width = remaining.div_ceil(2);
        let suffix_width = remaining / 2;
        let prefix: String = take_within_width(v.chars(), prefix_width)
            .into_iter()
            .collect();
        let mut suffix_chars = take_within_width(v.chars().rev(), suffix_width);
        suffix_chars.reverse();
        let suffix: String = suffix_chars.into_iter().collect();
        format!("{prefix}...{suffix}")
    })
}

pub fn fit_display_width(value: &str, width: usize) -> String {
    align_display_width(&truncate_display_width_middle(value, width), width)
}

fn hash_session_color_token(value: &str) -> u32 {
    let h0 = value.bytes().fold(0x811c9dc5u32, |hash, byte| {
        (hash ^ byte as u32).wrapping_mul(0x01000193)
    });
    let h1 = (h0 ^ (h0 >> 16)).wrapping_mul(0x7feb352d);
    let h2 = (h1 ^ (h1 >> 15)).wrapping_mul(0x846ca68b);
    h2 ^ (h2 >> 16)
}

fn hsl_sector_rgb(sector: usize, chroma: f64, x: f64) -> (f64, f64, f64) {
    let sectors = [
        (chroma, x, 0.0),
        (x, chroma, 0.0),
        (0.0, chroma, x),
        (0.0, x, chroma),
        (x, 0.0, chroma),
        (chroma, 0.0, x),
    ];
    sectors
        .get(sector)
        .copied()
        .unwrap_or((chroma, 0.0, x))
}

fn hsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> (u8, u8, u8) {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let hue_prime = hue / 60.0;
    let x = chroma * (1.0 - ((hue_prime % 2.0) - 1.0).abs());
    let (r1, g1, b1) = hsl_sector_rgb(hue_prime.floor().max(0.0) as usize, chroma, x);
    let m = lightness - chroma / 2.0;
    let to_ch = |v: f64| -> u8 { ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8 };
    (to_ch(r1), to_ch(g1), to_ch(b1))
}

/// Exact V3 24-bit RGB session color escape code, avoiding red hues reserved for errors.
pub fn resolve_session_color(session_key: &str) -> Option<String> {
    let trimmed = session_key.trim();
    mux::gate_opt(!trimmed.is_empty(), trimmed).map(|key| {
        let hash = hash_session_color_token(key);
        let raw_hue = (hash % 3600) as f64 / 10.0;
        let hue = mux::mux2(
            (18.0..342.0).contains(&raw_hue),
            raw_hue,
            (raw_hue + 47.0) % 360.0,
        );
        let saturation = 0.62 + (((hash >> 12) & 0xff) as f64 / 255.0) * 0.24;
        let lightness = 0.50 + (((hash >> 20) & 0xff) as f64 / 255.0) * 0.16;
        let (r, g, b) = hsl_to_rgb(hue, saturation, lightness);
        format!("\x1b[38;2;{r};{g};{b}m")
    })
}

fn format_utc_hms(ts_ms: u64) -> String {
    let day_secs = (ts_ms / 1000) % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60
    )
}

/// Format a unix timestamp in milliseconds as local `HH:MM:SS`.
pub fn format_local_hms(ts_ms: u64) -> String {
    #[cfg(unix)]
    {
        let secs = (ts_ms / 1000) as libc::time_t;
        let (ok, tm) = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            let ptr = libc::localtime_r(&secs, &mut tm);
            (!ptr.is_null(), tm)
        };
        mux::mux2_lazy(
            ok,
            tm,
            |t| format!("{:02}:{:02}:{:02}", t.tm_hour, t.tm_min, t.tm_sec),
            |_| format_utc_hms(ts_ms),
        )
    }
    #[cfg(not(unix))]
    {
        format_utc_hms(ts_ms)
    }
}

pub(crate) fn short_protocol(proto: &str) -> &str {
    lut::map_key_or(SHORT_PROTOCOL_MAP, &proto, proto).unwrap_or(proto)
}

pub(crate) fn default_endpoint(proto: &str) -> &str {
    lut::map_key_or(DEFAULT_ENDPOINT_MAP, &proto, "/").unwrap_or("/")
}

pub(crate) fn format_target(provider: &str, key_alias: &str, model: &str) -> String {
    let prov = mux::mux2(provider.is_empty(), "-", provider);
    let mdl = mux::mux2(model.is_empty(), "-", model);
    mux::mux2_lazy(
        key_alias.is_empty(),
        (prov, mdl),
        |(p, m)| format!("{p}.{m}"),
        |(p, m)| format!("{p}[{key_alias}].{m}"),
    )
}

pub(crate) fn format_usage_fields(obj: &Value) -> String {
    let usage_in = obj.get("usage_in").and_then(Value::as_u64);
    let usage_out = obj.get("usage_out").and_then(Value::as_u64);
    let usage_cached = obj.get("usage_cached").and_then(Value::as_u64);
    let usage_total = obj.get("usage_total").and_then(Value::as_u64);
    let cache_part = usage_cached.map(|cached| {
        mux::mux_opt_lazy(
            usage_in.filter(|inp| cmp::gt(*inp, 0)),
            |inp| {
                let pct = (cached as f64 / inp as f64) * 100.0;
                format!("usage_cache={cached}/{inp}({pct:.1}%)")
            },
            || format!("usage_cache={cached}"),
        )
    });
    [
        usage_in.map(|inp| format!("usage_in={inp}")),
        usage_out.map(|out| format!("usage_out={out}")),
        cache_part,
        usage_total.map(|total| format!("usage_total={total}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

pub(crate) fn resolve_entry_color_key(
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
        .or_else(|| mux::gate_opt(cmp::ne(project, "-"), project.to_owned()))
        .or_else(|| req_seq.map(|seq| format!("req:{seq}")))
}

pub(crate) fn format_layered(headline: &str, tail: &str, color: &str, use_color: bool) -> String {
    mux::mux2_lazy(
        use_color,
        (headline, tail),
        |(h, t)| format!("{color}{h}{ANSI_RESET}{ANSI_DEBUG_DIM}  {t}{ANSI_RESET}"),
        |(h, t)| format!("{h}  {t}"),
    )
}
