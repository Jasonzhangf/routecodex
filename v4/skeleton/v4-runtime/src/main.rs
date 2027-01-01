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
    Start,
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
        TopCommand::Server { command } => {
            let _ = command;
            eprintln!("M0_NOT_IMPLEMENTED: server lifecycle lands in M1/M3");
            ExitCode::from(2)
        }
    }
}
