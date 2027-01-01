//! Thin `server.log` tail/follow and CLI path-resolution shell.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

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

/// Print the last `lines` lines of `<state_dir>/server.log`, and follow until Ctrl-C unless `no_wait`.
pub fn run_watch(state_dir: &Path, lines: usize, no_wait: bool) -> ExitCode {
    let log_path = state_dir.join("server.log");
    match read_last_lines(&log_path, lines) {
        Ok(initial) => {
            for line in initial {
                println!("{line}");
            }
        }
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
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

    let follow_res = rt.block_on(async move {
        let mut offset = std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        let mut ticker = tokio::time::interval(Duration::from_millis(200));
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    return Ok::<(), String>(());
                }
                _ = ticker.tick() => {
                    let len = match std::fs::metadata(&log_path) {
                        Ok(m) => m.len(),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            offset = 0;
                            continue;
                        }
                        Err(err) => return Err(format!("WATCH_STAT_FAILED: {err}")),
                    };
                    if len < offset {
                        offset = 0;
                    }
                    if len == offset {
                        continue;
                    }
                    let mut file = match File::open(&log_path) {
                        Ok(f) => f,
                        Err(_) => continue,
                    };
                    if file.seek(SeekFrom::Start(offset)).is_err() {
                        continue;
                    }
                    let mut buf = String::new();
                    if let Ok(n) = file.read_to_string(&mut buf) {
                        offset += n as u64;
                        print!("{buf}");
                    }
                }
            }
        }
    });

    match follow_res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}
