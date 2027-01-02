//! Thin `server.log` tail/follow and CLI path-resolution shell.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use crate::watch_format::{format_watch_line, resolve_console_color_policy};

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

/// Expand a leading `~/` prefix using `$HOME`.
pub fn expand_home_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            let h = home.trim();
            if !h.is_empty() {
                return PathBuf::from(h).join(rest);
            }
        }
    } else if trimmed == "~" {
        if let Ok(home) = std::env::var("HOME") {
            let h = home.trim();
            if !h.is_empty() {
                return PathBuf::from(h);
            }
        }
    }
    PathBuf::from(trimmed)
}

/// Resolve the config path, defaulting to `~/.rcc/config.toml` when omitted.
pub fn resolve_config_path(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        if !path.as_os_str().is_empty() {
            let as_str = path.to_string_lossy();
            return Ok(expand_home_path(&as_str));
        }
    }
    let home = std::env::var("HOME")
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "CONFIG_PATH_UNRESOLVED: pass -c <config> or set HOME".to_owned())?;
    Ok(PathBuf::from(home).join(".rcc").join("config.toml"))
}

/// Return the last `max_lines` lines from `path` (empty vector if file is missing or empty).
pub fn read_last_lines(path: &Path, max_lines: usize) -> Result<Vec<String>, String> {
    if max_lines == 0 {
        return Ok(Vec::new());
    }
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("WATCH_OPEN_FAILED `{}`: {err}", path.display())),
    };
    let reader = BufReader::new(file);
    let mut ring = std::collections::VecDeque::with_capacity(max_lines);
    for line_res in reader.lines() {
        let line = line_res.map_err(|err| format!("WATCH_READ_FAILED: {err}"))?;
        if ring.len() == max_lines {
            ring.pop_front();
        }
        ring.push_back(line);
    }
    Ok(ring.into_iter().collect())
}

fn emit_line(line: &str, raw_json: bool, use_color: bool) {
    if raw_json {
        println!("{line}");
        return;
    }
    let formatted = format_watch_line(line, use_color);
    if !formatted.is_empty() {
        println!("{formatted}");
    }
}

fn print_initial_lines(
    log_path: &Path,
    lines: usize,
    raw_json: bool,
    use_color: bool,
) -> Result<(), String> {
    let initial = read_last_lines(log_path, lines)?;
    for line in initial {
        emit_line(&line, raw_json, use_color);
    }
    Ok(())
}

struct FollowState {
    offset: u64,
    pending: String,
}

impl FollowState {
    fn reset(&mut self) {
        self.offset = 0;
        self.pending.clear();
    }
}

fn drain_pending_lines(pending: &mut String, use_color: bool) {
    while let Some(pos) = pending.find('\n') {
        let line = pending.drain(..=pos).collect::<String>();
        emit_line(line.trim_end_matches(&['\r', '\n'][..]), false, use_color);
    }
}

fn read_appended_chunk(log_path: &Path, offset: u64) -> Option<String> {
    let mut file = File::open(log_path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = String::new();
    file.read_to_string(&mut buf).ok().map(|_| buf)
}

fn poll_log_update(
    state: &mut FollowState,
    log_path: &Path,
    raw_json: bool,
    use_color: bool,
) -> Result<(), String> {
    let len = match std::fs::metadata(log_path) {
        Ok(m) => m.len(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            state.reset();
            return Ok(());
        }
        Err(err) => return Err(format!("WATCH_STAT_FAILED: {err}")),
    };
    if len < state.offset {
        state.reset();
    }
    if len == state.offset {
        return Ok(());
    }
    if let Some(buf) = read_appended_chunk(log_path, state.offset) {
        state.offset += buf.len() as u64;
        if raw_json {
            print!("{buf}");
        } else {
            state.pending.push_str(&buf);
            drain_pending_lines(&mut state.pending, use_color);
        }
    }
    Ok(())
}

async fn follow_log_loop(
    log_path: PathBuf,
    raw_json: bool,
    use_color: bool,
) -> Result<(), String> {
    let initial_offset = match std::fs::metadata(&log_path) {
        Ok(m) => m.len(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => 0,
        Err(err) => return Err(format!("WATCH_STAT_FAILED: {err}")),
    };
    let mut state = FollowState {
        offset: initial_offset,
        pending: String::new(),
    };
    let mut ticker = tokio::time::interval(Duration::from_millis(200));
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = ticker.tick() => {
                poll_log_update(&mut state, &log_path, raw_json, use_color)?;
            }
        }
    }
}

/// Print the last `lines` lines of `<state_dir>/server.log`, and follow until Ctrl-C unless `no_wait`.
pub fn run_watch(
    state_dir: &Path,
    lines: usize,
    no_wait: bool,
    raw_json: bool,
    no_color: bool,
) -> ExitCode {
    let log_path = state_dir.join("server.log");
    let use_color = !raw_json && is_console_color_enabled(no_color);
    if !raw_json {
        println!("[RouteCodexV4] Watching daemon log={}", log_path.display());
    }
    if let Err(err) = print_initial_lines(&log_path, lines, raw_json, use_color) {
        eprintln!("{err}");
        return ExitCode::from(1);
    }
    if no_wait {
        return ExitCode::SUCCESS;
    }
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("WATCH_RUNTIME_FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    match rt.block_on(follow_log_loop(log_path, raw_json, use_color)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}
