//! Thin CLI shell for `rccv4`. Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use v4_lifecycle::ListenerEndpoint;
use v4_runtime::watch::{expand_home_path, resolve_config_path, run_watch};

const LIFECYCLE_TIMEOUT_MS: u64 = 15_000;
const ONLY_PORT_ENV: &str = "ROUTECODEX_V4_ONLY_PORT";

#[derive(Debug, Parser)]
#[command(name = "rccv4", about = "RouteCodex V4 runtime CLI")]
struct Cli {
    #[command(subcommand)]
    command: TopCommand,
}

#[derive(Debug, Subcommand)]
enum TopCommand {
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
enum ConfigCommand {
    Check {
        #[arg(short = 'c', long = "config")]
        config: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum OntologyCommand {
    Inspect,
}

#[derive(Debug, Subcommand)]
enum ServerCommand {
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

fn print_json(value: &serde_json::Value) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("failed to serialize output: {err}");
            ExitCode::from(1)
        }
    }
}

fn print_record(record: &v4_lifecycle::SupervisorStateRecord) -> ExitCode {
    match serde_json::to_value(record) {
        Ok(val) => print_json(&val),
        Err(err) => {
            eprintln!("failed to serialize output: {err}");
            ExitCode::from(1)
        }
    }
}

fn build_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("failed to initialize tokio runtime: {err}"))
}

fn resolve_state_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        if !dir.as_os_str().is_empty() {
            return Ok(expand_home_path(&dir.to_string_lossy()));
        }
    }
    if let Ok(raw) = std::env::var("ROUTECODEX_V4_STATE_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(expand_home_path(trimmed));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed).join(".rccv4"));
        }
    }
    Err("STATE_DIR_UNRESOLVED: pass --state-dir or set ROUTECODEX_V4_STATE_DIR / HOME".to_owned())
}

fn read_supervisor_pid_env() -> u32 {
    std::env::var("ROUTECODEX_V4_SUPERVISOR_PID")
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .filter(|pid| *pid > 0)
        .unwrap_or_else(std::process::id)
}

fn resolve_only_port(explicit: Option<u16>) -> Result<Option<u16>, String> {
    if let Some(port) = explicit {
        if port == 0 {
            return Err("ONLY_PORT_INVALID: --port must be > 0".to_owned());
        }
        return Ok(Some(port));
    }
    match std::env::var(ONLY_PORT_ENV) {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let port = trimmed
                .parse::<u16>()
                .map_err(|err| format!("ONLY_PORT_INVALID: {ONLY_PORT_ENV}=`{trimmed}`: {err}"))?;
            if port == 0 {
                return Err(format!("ONLY_PORT_INVALID: {ONLY_PORT_ENV} must be > 0"));
            }
            Ok(Some(port))
        }
        Err(_) => Ok(None),
    }
}

fn load_listeners(
    config: &PathBuf,
    only_port: Option<u16>,
) -> Result<(PathBuf, Vec<ListenerEndpoint>), String> {
    let manifest = v4_config::load_config_manifest(config).map_err(|err| err.to_string())?;
    let selected = v4_runtime::candidate_plan::select_server_for_port(&manifest, only_port)?;
    let listeners = selected
        .into_iter()
        .map(|srv| ListenerEndpoint {
            server_id: srv.id().as_str().to_owned(),
            bind: srv.bind().to_owned(),
            port: srv.port(),
        })
        .collect();
    let config_path = config.canonicalize().unwrap_or_else(|_| config.clone());
    Ok((config_path, listeners))
}

fn run_start_foreground(
    config: PathBuf,
    state_dir: Option<PathBuf>,
    port: Option<u16>,
) -> ExitCode {
    let only_port = match resolve_only_port(port) {
        Ok(val) => val,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let resolved_state_dir = match resolve_state_dir(state_dir) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let (config_path, listeners) = match load_listeners(&config, only_port) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let exe_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("failed to resolve current executable: {err}");
            return ExitCode::from(1);
        }
    };
    let runtime = match build_runtime() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(v4_lifecycle::supervisor::run_supervisor_loop_multi_for_port(
        config_path,
        resolved_state_dir,
        listeners,
        exe_path,
        only_port,
    )) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_start_detached(
    config: PathBuf,
    state_dir: Option<PathBuf>,
    timeout_ms: u64,
    port: Option<u16>,
) -> ExitCode {
    let only_port = match resolve_only_port(port) {
        Ok(val) => val,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let resolved_state_dir = match resolve_state_dir(state_dir) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let (config_path, _) = match load_listeners(&config, only_port) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let exe_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("failed to resolve current executable: {err}");
            return ExitCode::from(1);
        }
    };
    let runtime = match build_runtime() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(v4_lifecycle::supervisor::spawn_detached_supervisor_for_port(
        &exe_path,
        &config_path,
        &resolved_state_dir,
        timeout_ms,
        only_port,
    )) {
        Ok(record) => print_record(&record),
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_server_serve(config: PathBuf, generation: u64, port: Option<u16>) -> ExitCode {
    let only_port = match resolve_only_port(port) {
        Ok(val) => val,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let manifest = match v4_config::load_config_manifest(&config) {
        Ok(manifest) => manifest,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let supervisor_pid = read_supervisor_pid_env();
    let runtime = match build_runtime() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let resolved_config_path = config.canonicalize().unwrap_or_else(|_| config.clone());
    match runtime.block_on(v4_runtime::server::run_server(
        manifest,
        generation,
        supervisor_pid,
        only_port,
        Some(resolved_config_path),
    )) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_server_status(state_dir: Option<PathBuf>) -> ExitCode {
    let resolved = match resolve_state_dir(state_dir) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    match v4_lifecycle::query_status(&resolved) {
        Ok(value) => print_json(&value),
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_server_restart(state_dir: Option<PathBuf>, timeout_ms: u64) -> ExitCode {
    let resolved = match resolve_state_dir(state_dir) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let runtime = match build_runtime() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(v4_lifecycle::request_restart(&resolved, timeout_ms)) {
        Ok(record) => print_record(&record),
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_server_stop(state_dir: Option<PathBuf>, timeout_ms: u64) -> ExitCode {
    let resolved = match resolve_state_dir(state_dir) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let runtime = match build_runtime() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(v4_lifecycle::request_stop(&resolved, timeout_ms)) {
        Ok(()) => print_json(&serde_json::json!({ "status": "stopped" })),
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        TopCommand::Start {
            config,
            foreground,
            timeout_ms,
            state_dir,
            port,
        } => {
            let cfg = match resolve_config_path(config) {
                Ok(path) => path,
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(1);
                }
            };
            if foreground {
                run_start_foreground(cfg, state_dir, port)
            } else {
                run_start_detached(cfg, state_dir, timeout_ms, port)
            }
        }
        TopCommand::Restart {
            timeout_ms,
            state_dir,
            ..
        } => run_server_restart(state_dir, timeout_ms),
        TopCommand::Stop {
            timeout_ms,
            state_dir,
            ..
        } => run_server_stop(state_dir, timeout_ms),
        TopCommand::Status { state_dir, .. } => run_server_status(state_dir),
        TopCommand::Watch {
            lines,
            no_wait,
            json,
            no_color,
            state_dir,
            ..
        } => match resolve_state_dir(state_dir) {
            Ok(dir) => run_watch(&dir, lines, no_wait, json, no_color),
            Err(err) => {
                eprintln!("{err}");
                ExitCode::from(1)
            }
        },
        TopCommand::Webui {
            bind,
            config,
            upstream,
            state_dir,
        } => {
            let cfg = match resolve_config_path(config) {
                Ok(path) => path,
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(1);
                }
            };
            let resolved_state_dir = resolve_state_dir(state_dir).ok();
            let runtime = match build_runtime() {
                Ok(rt) => rt,
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(1);
                }
            };
            match runtime.block_on(v4_runtime::webui::run_standalone_webui(
                &bind,
                &cfg,
                upstream,
                resolved_state_dir,
            )) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("{err}");
                    ExitCode::from(1)
                }
            }
        }
        TopCommand::Config {
            command: ConfigCommand::Check { config },
        } => match v4_runtime::run_config_check(&config) {
            Ok(value) => print_json(&value),
            Err(err) => {
                eprintln!("{err}");
                ExitCode::from(1)
            }
        },
        TopCommand::Ontology {
            command: OntologyCommand::Inspect,
        } => print_json(&v4_runtime::run_ontology_inspect()),
        TopCommand::Server {
            command:
                ServerCommand::Start {
                    config,
                    state_dir,
                    port,
                },
        } => run_start_foreground(config, state_dir, port),
        TopCommand::Server {
            command:
                ServerCommand::Serve {
                    config,
                    generation,
                    port,
                },
        } => run_server_serve(config, generation, port),
        TopCommand::Server {
            command: ServerCommand::Status { state_dir },
        } => run_server_status(state_dir),
        TopCommand::Server {
            command: ServerCommand::Restart { state_dir },
        } => run_server_restart(state_dir, LIFECYCLE_TIMEOUT_MS),
        TopCommand::Server {
            command: ServerCommand::Stop { state_dir },
        } => run_server_stop(state_dir, LIFECYCLE_TIMEOUT_MS),
    }
}
