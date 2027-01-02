// @chip:circuit-pure
//! Pure `rccv4` CLI argument schema and option-resolution helpers.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use pipeline_runtime::operators::{cmp, mux};
use v4_config::CompiledServer;
use v4_lifecycle::ListenerEndpoint;

pub const LIFECYCLE_TIMEOUT_MS: u64 = 15_000;
pub const ONLY_PORT_ENV: &str = "ROUTECODEX_V4_ONLY_PORT";

#[derive(Debug, Parser)]
#[command(name = "rccv4", about = "RouteCodex V4 runtime CLI")]
pub struct Cli {
    #[command(subcommand)]
    pub command: TopCommand,
}

#[derive(Debug, Subcommand)]
pub enum TopCommand {
    /// Start `rccv4` (detached by default; `--foreground` runs the supervisor loop inline).
    Start {
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,
        #[arg(long = "foreground", default_value_t = false)]
        foreground: bool,
        #[arg(long = "timeout-ms", default_value_t = LIFECYCLE_TIMEOUT_MS)]
        timeout_ms: u64,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
        #[arg(long = "port")]
        port: Option<u16>,
    },
    /// Hot-restart the running supervisor generation via SIGUSR1.
    Restart {
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,
        #[arg(long = "timeout-ms", default_value_t = LIFECYCLE_TIMEOUT_MS)]
        timeout_ms: u64,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    /// Gracefully stop the running supervisor and children.
    Stop {
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,
        #[arg(long = "timeout-ms", default_value_t = LIFECYCLE_TIMEOUT_MS)]
        timeout_ms: u64,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    /// Print supervisor status JSON.
    Status {
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    /// Print last lines of `<state_dir>/server.log` and optionally follow.
    Watch {
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,
        #[arg(short = 'n', long = "lines", default_value_t = 50)]
        lines: usize,
        #[arg(long = "no-wait", default_value_t = false)]
        no_wait: bool,
        #[arg(long = "json", default_value_t = false)]
        json: bool,
        #[arg(long = "no-color", default_value_t = false)]
        no_color: bool,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    /// Serve the read-only V4 WebUI workbench on a dedicated local port.
    Webui {
        #[arg(long = "bind", default_value = "127.0.0.1:8777")]
        bind: String,
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,
        #[arg(long = "upstream")]
        upstream: Option<String>,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    Ontology {
        #[command(subcommand)]
        command: OntologyCommand,
    },
    Server {
        #[command(subcommand)]
        command: ServerCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    Check {
        #[arg(short = 'c', long = "config")]
        config: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum OntologyCommand {
    Inspect,
}

#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    Start {
        #[arg(short = 'c', long = "config")]
        config: PathBuf,
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
        #[arg(long = "port")]
        port: Option<u16>,
    },
    Serve {
        #[arg(short = 'c', long = "config")]
        config: PathBuf,
        #[arg(long = "generation", default_value_t = 1)]
        generation: u64,
        #[arg(long = "port")]
        port: Option<u16>,
    },
    Status {
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    Restart {
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
    Stop {
        #[arg(long = "state-dir")]
        state_dir: Option<PathBuf>,
    },
}

pub fn parse_cli() -> Cli {
    Cli::parse()
}

pub fn resolve_state_dir_from(
    explicit: Option<PathBuf>,
    env_dir: Option<&str>,
    home: Option<&str>,
    expand: fn(&str) -> PathBuf,
) -> Result<PathBuf, String> {
    let from_explicit = explicit
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| expand(&dir.to_string_lossy()));
    let from_env = env_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand);
    let from_home = home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".rccv4"));
    from_explicit
        .or(from_env)
        .or(from_home)
        .ok_or_else(|| {
            "STATE_DIR_UNRESOLVED: pass --state-dir or set ROUTECODEX_V4_STATE_DIR / HOME"
                .to_owned()
        })
}

pub fn parse_supervisor_pid(raw: Option<&str>, fallback_pid: u32) -> u32 {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|pid| cmp::gt(*pid, 0))
        .unwrap_or(fallback_pid)
}

pub fn parse_only_port_from(
    explicit: Option<u16>,
    env_raw: Option<&str>,
) -> Result<Option<u16>, String> {
    mux::mux_opt_lazy(
        explicit,
        |port| {
            mux::select_result(
                cmp::gt(port, 0),
                Some(port),
                "ONLY_PORT_INVALID: --port must be > 0".to_owned(),
            )
        },
        || {
            let trimmed = env_raw.map(str::trim).filter(|s| !s.is_empty());
            mux::mux_opt_lazy(
                trimmed,
                |s| {
                    let port = s.parse::<u16>().map_err(|err| {
                        format!("ONLY_PORT_INVALID: {ONLY_PORT_ENV}=`{s}`: {err}")
                    })?;
                    mux::select_result(
                        cmp::gt(port, 0),
                        Some(port),
                        format!("ONLY_PORT_INVALID: {ONLY_PORT_ENV} must be > 0"),
                    )
                },
                || Ok(None),
            )
        },
    )
}

pub fn servers_to_listeners(selected: Vec<&CompiledServer>) -> Vec<ListenerEndpoint> {
    selected
        .into_iter()
        .map(|srv| ListenerEndpoint {
            server_id: srv.id().as_str().to_owned(),
            bind: srv.bind().to_owned(),
            port: srv.port(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_state_dir_and_only_port_and_pid() {
        let expand = |s: &str| PathBuf::from(s);
        let dir = resolve_state_dir_from(
            Some(PathBuf::from("/custom")),
            Some("/env"),
            Some("/home/u"),
            expand,
        )
        .expect("explicit wins");
        assert_eq!(dir, PathBuf::from("/custom"));

        let dir_home = resolve_state_dir_from(None, Some("  "), Some("/home/u"), expand)
            .expect("home fallback");
        assert_eq!(dir_home, PathBuf::from("/home/u/.rccv4"));
        assert!(resolve_state_dir_from(None, None, None, expand).is_err());

        assert_eq!(parse_only_port_from(Some(4444), Some("7777")).unwrap(), Some(4444));
        assert!(parse_only_port_from(Some(0), None).is_err());
        assert_eq!(parse_only_port_from(None, Some(" 7777 ")).unwrap(), Some(7777));
        assert_eq!(parse_only_port_from(None, Some("")).unwrap(), None);
        assert!(parse_only_port_from(None, Some("0")).is_err());
        assert!(parse_only_port_from(None, Some("abc")).is_err());

        assert_eq!(parse_supervisor_pid(Some("42"), 99), 42);
        assert_eq!(parse_supervisor_pid(Some("0"), 99), 99);
        assert_eq!(parse_supervisor_pid(None, 99), 99);
    }
}
