//! Thin CLI shell for `rccv4`. Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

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
    },
    Status,
    Restart,
    Stop,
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

fn write_optional_pidfile() -> Result<(), String> {
    let Ok(state_dir) = std::env::var("ROUTECODEX_V4_STATE_DIR") else {
        return Ok(());
    };
    let trimmed = state_dir.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let dir = PathBuf::from(trimmed);
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create state dir `{}`: {err}", dir.display()))?;
    let pid_path = dir.join("server.pid");
    std::fs::write(&pid_path, format!("{}\n", std::process::id()))
        .map_err(|err| format!("failed to write pidfile `{}`: {err}", pid_path.display()))
}

fn run_server_start(config: PathBuf) -> ExitCode {
    let manifest = match v4_config::load_config_manifest(&config) {
        Ok(manifest) => manifest,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    if let Err(err) = write_optional_pidfile() {
        eprintln!("{err}");
        return ExitCode::from(1);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("failed to initialize tokio runtime: {err}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(v4_runtime::server::run_server(manifest)) {
        Ok(()) => ExitCode::SUCCESS,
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
            command: ServerCommand::Start { config },
        } => run_server_start(config),
        TopCommand::Server {
            command: ServerCommand::Status | ServerCommand::Restart | ServerCommand::Stop,
        } => {
            eprintln!("M3_NOT_IMPLEMENTED: server status/restart/stop lands in M3");
            ExitCode::from(2)
        }
    }
}
