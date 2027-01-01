//! Thin CLI shell for `rccv4`. Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

const LIFECYCLE_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Parser)]
#[command(name = "rccv4", about = "RouteCodex V4 runtime CLI")]
struct Cli {
    #[command(subcommand)]
    command: TopCommand,
}

#[derive(Debug, Subcommand)]
enum TopCommand {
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
    },
    Serve {
        #[arg(short = 'c', long = "config")]
        config: PathBuf,
        #[arg(long = "generation", default_value_t = 1)]
        generation: u64,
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

fn build_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("failed to initialize tokio runtime: {err}"))
}

fn resolve_state_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        if !dir.as_os_str().is_empty() {
            return Ok(dir);
        }
    }
    if let Ok(raw) = std::env::var("ROUTECODEX_V4_STATE_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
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

fn run_server_start(config: PathBuf, state_dir: Option<PathBuf>) -> ExitCode {
    let resolved_state_dir = match resolve_state_dir(state_dir) {
        Ok(dir) => dir,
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
    let primary = match manifest.primary_server() {
        Some(server) => server,
        None => {
            eprintln!("CFG_NO_ENABLED_SERVER: no enabled server in manifest");
            return ExitCode::from(1);
        }
    };
    let bind = primary.bind().to_owned();
    let port = primary.port();
    let config_path = config.canonicalize().unwrap_or(config);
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
    match runtime.block_on(v4_lifecycle::run_supervisor_loop(
        config_path,
        resolved_state_dir,
        bind,
        port,
        exe_path,
    )) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_server_serve(config: PathBuf, generation: u64) -> ExitCode {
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
    match runtime.block_on(v4_runtime::server::run_server(
        manifest,
        generation,
        supervisor_pid,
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

fn run_server_restart(state_dir: Option<PathBuf>) -> ExitCode {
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
    match runtime.block_on(v4_lifecycle::request_restart(&resolved, LIFECYCLE_TIMEOUT_MS)) {
        Ok(record) => match serde_json::to_value(record) {
            Ok(value) => print_json(&value),
            Err(err) => {
                eprintln!("failed to serialize restart record: {err}");
                ExitCode::from(1)
            }
        },
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn run_server_stop(state_dir: Option<PathBuf>) -> ExitCode {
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
    match runtime.block_on(v4_lifecycle::request_stop(&resolved, LIFECYCLE_TIMEOUT_MS)) {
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
            command: ServerCommand::Start { config, state_dir },
        } => run_server_start(config, state_dir),
        TopCommand::Server {
            command: ServerCommand::Serve { config, generation },
        } => run_server_serve(config, generation),
        TopCommand::Server {
            command: ServerCommand::Status { state_dir },
        } => run_server_status(state_dir),
        TopCommand::Server {
            command: ServerCommand::Restart { state_dir },
        } => run_server_restart(state_dir),
        TopCommand::Server {
            command: ServerCommand::Stop { state_dir },
        } => run_server_stop(state_dir),
    }
}
