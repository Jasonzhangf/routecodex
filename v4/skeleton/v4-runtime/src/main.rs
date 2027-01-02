//! Thin CLI shell for `rccv4`. Registered in `tools/v4-ast-gate/shell-allowlist.json`.

#[path = "cli_args.rs"]
mod cli_args;

use std::path::PathBuf;
use std::process::ExitCode;

use v4_lifecycle::ListenerEndpoint;
use v4_runtime::watch::{expand_home_path, resolve_config_path, run_watch};

use cli_args::{
    parse_cli, parse_only_port_from, parse_supervisor_pid, resolve_state_dir_from,
    servers_to_listeners, ConfigCommand, OntologyCommand, ServerCommand, TopCommand,
    LIFECYCLE_TIMEOUT_MS, ONLY_PORT_ENV,
};

fn print_json(value: &serde_json::Value) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => fail_msg(&format!("failed to serialize output: {err}")),
    }
}

fn print_record(record: &v4_lifecycle::SupervisorStateRecord) -> ExitCode {
    match serde_json::to_value(record) {
        Ok(val) => print_json(&val),
        Err(err) => fail_msg(&format!("failed to serialize output: {err}")),
    }
}

fn fail_msg(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::from(1)
}

fn run_result<T>(res: Result<T, String>, on_ok: impl FnOnce(T) -> ExitCode) -> ExitCode {
    match res {
        Ok(val) => on_ok(val),
        Err(err) => fail_msg(&err),
    }
}

fn build_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("failed to initialize tokio runtime: {err}"))
}

fn resolve_state_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    let env_dir = std::env::var("ROUTECODEX_V4_STATE_DIR").ok();
    let home = std::env::var("HOME").ok();
    resolve_state_dir_from(explicit, env_dir.as_deref(), home.as_deref(), expand_home_path)
}

fn read_supervisor_pid_env() -> u32 {
    let raw = std::env::var("ROUTECODEX_V4_SUPERVISOR_PID").ok();
    parse_supervisor_pid(raw.as_deref(), std::process::id())
}

fn resolve_only_port(explicit: Option<u16>) -> Result<Option<u16>, String> {
    let raw = std::env::var(ONLY_PORT_ENV).ok();
    parse_only_port_from(explicit, raw.as_deref())
}

fn load_listeners(
    config: &PathBuf,
    only_port: Option<u16>,
) -> Result<(PathBuf, Vec<ListenerEndpoint>), String> {
    let manifest = v4_config::load_config_manifest(config).map_err(|err| err.to_string())?;
    let selected = v4_runtime::candidate_plan::select_server_for_port(&manifest, only_port)?;
    let listeners = servers_to_listeners(selected);
    let config_path = config.canonicalize().unwrap_or_else(|_| config.clone());
    Ok((config_path, listeners))
}

struct StartContext {
    config_path: PathBuf,
    state_dir: PathBuf,
    listeners: Vec<ListenerEndpoint>,
    exe_path: PathBuf,
    runtime: tokio::runtime::Runtime,
    only_port: Option<u16>,
}

fn prepare_start_context(
    config: PathBuf,
    state_dir: Option<PathBuf>,
    port: Option<u16>,
) -> Result<StartContext, String> {
    let only_port = resolve_only_port(port)?;
    let resolved_state_dir = resolve_state_dir(state_dir)?;
    let (config_path, listeners) = load_listeners(&config, only_port)?;
    let exe_path = std::env::current_exe()
        .map_err(|err| format!("failed to resolve current executable: {err}"))?;
    let runtime = build_runtime()?;
    Ok(StartContext {
        config_path,
        state_dir: resolved_state_dir,
        listeners,
        exe_path,
        runtime,
        only_port,
    })
}

fn run_start_foreground(config: PathBuf, state_dir: Option<PathBuf>, port: Option<u16>) -> ExitCode {
    run_result(prepare_start_context(config, state_dir, port), |ctx| {
        run_result(
            ctx.runtime
                .block_on(v4_lifecycle::supervisor::run_supervisor_loop_multi_for_port(
                    ctx.config_path,
                    ctx.state_dir,
                    ctx.listeners,
                    ctx.exe_path,
                    ctx.only_port,
                )),
            |()| ExitCode::SUCCESS,
        )
    })
}

fn run_start_detached(
    config: PathBuf,
    state_dir: Option<PathBuf>,
    timeout_ms: u64,
    port: Option<u16>,
) -> ExitCode {
    run_result(prepare_start_context(config, state_dir, port), |ctx| {
        run_result(
            ctx.runtime
                .block_on(v4_lifecycle::supervisor::spawn_detached_supervisor_for_port(
                    &ctx.exe_path,
                    &ctx.config_path,
                    &ctx.state_dir,
                    timeout_ms,
                    ctx.only_port,
                )),
            |record| print_record(&record),
        )
    })
}

fn run_server_serve(config: PathBuf, generation: u64, port: Option<u16>) -> ExitCode {
    let setup = (|| -> Result<_, String> {
        let only_port = resolve_only_port(port)?;
        let manifest = v4_config::load_config_manifest(&config).map_err(|err| err.to_string())?;
        let runtime = build_runtime()?;
        let resolved_config_path = config.canonicalize().unwrap_or_else(|_| config.clone());
        Ok((only_port, manifest, runtime, resolved_config_path))
    })();
    run_result(setup, |(only_port, manifest, runtime, resolved_config_path)| {
        let supervisor_pid = read_supervisor_pid_env();
        run_result(
            runtime.block_on(v4_runtime::server::run_server(
                manifest,
                generation,
                supervisor_pid,
                only_port,
                Some(resolved_config_path),
            )),
            |()| ExitCode::SUCCESS,
        )
    })
}

fn run_server_status(state_dir: Option<PathBuf>) -> ExitCode {
    run_result(resolve_state_dir(state_dir), |resolved| {
        run_result(v4_lifecycle::query_status(&resolved), |val| print_json(&val))
    })
}

fn run_server_restart(state_dir: Option<PathBuf>, timeout_ms: u64) -> ExitCode {
    let setup = resolve_state_dir(state_dir).and_then(|d| build_runtime().map(|rt| (d, rt)));
    run_result(setup, |(resolved, runtime)| {
        run_result(
            runtime.block_on(v4_lifecycle::request_restart(&resolved, timeout_ms)),
            |record| print_record(&record),
        )
    })
}

fn run_server_stop(state_dir: Option<PathBuf>, timeout_ms: u64) -> ExitCode {
    let setup = resolve_state_dir(state_dir).and_then(|d| build_runtime().map(|rt| (d, rt)));
    run_result(setup, |(resolved, runtime)| {
        run_result(
            runtime.block_on(v4_lifecycle::request_stop(&resolved, timeout_ms)),
            |()| print_json(&serde_json::json!({ "status": "stopped" })),
        )
    })
}

fn run_webui_cmd(
    bind: String,
    config: Option<PathBuf>,
    upstream: Option<String>,
    state_dir: Option<PathBuf>,
) -> ExitCode {
    let setup = resolve_config_path(config).and_then(|cfg| build_runtime().map(|rt| (cfg, rt)));
    run_result(setup, |(cfg, runtime)| {
        let resolved_state_dir = resolve_state_dir(state_dir).ok();
        run_result(
            runtime.block_on(v4_runtime::webui::run_standalone_webui(
                &bind,
                &cfg,
                upstream,
                resolved_state_dir,
            )),
            |()| ExitCode::SUCCESS,
        )
    })
}

fn dispatch_server_command(command: ServerCommand) -> ExitCode {
    match command {
        ServerCommand::Start { config, state_dir, port } => {
            run_start_foreground(config, state_dir, port)
        }
        ServerCommand::Serve { config, generation, port } => {
            run_server_serve(config, generation, port)
        }
        ServerCommand::Status { state_dir } => run_server_status(state_dir),
        ServerCommand::Restart { state_dir } => run_server_restart(state_dir, LIFECYCLE_TIMEOUT_MS),
        ServerCommand::Stop { state_dir } => run_server_stop(state_dir, LIFECYCLE_TIMEOUT_MS),
    }
}

fn dispatch_lifecycle_command(command: &TopCommand) -> Option<ExitCode> {
    match command {
        TopCommand::Start { config, foreground, timeout_ms, state_dir, port } => {
            Some(run_result(resolve_config_path(config.clone()), |cfg| {
                if *foreground {
                    run_start_foreground(cfg, state_dir.clone(), *port)
                } else {
                    run_start_detached(cfg, state_dir.clone(), *timeout_ms, *port)
                }
            }))
        }
        TopCommand::Restart { timeout_ms, state_dir, .. } => {
            Some(run_server_restart(state_dir.clone(), *timeout_ms))
        }
        TopCommand::Stop { timeout_ms, state_dir, .. } => {
            Some(run_server_stop(state_dir.clone(), *timeout_ms))
        }
        TopCommand::Status { state_dir, .. } => Some(run_server_status(state_dir.clone())),
        _ => None,
    }
}

fn dispatch_service_command(command: TopCommand) -> ExitCode {
    match command {
        TopCommand::Watch { lines, no_wait, json, no_color, state_dir, .. } => {
            run_result(resolve_state_dir(state_dir), |dir| {
                run_watch(&dir, lines, no_wait, json, no_color)
            })
        }
        TopCommand::Webui { bind, config, upstream, state_dir } => {
            run_webui_cmd(bind, config, upstream, state_dir)
        }
        TopCommand::Config { command: ConfigCommand::Check { config } } => {
            run_result(v4_runtime::run_config_check(&config), |val| print_json(&val))
        }
        TopCommand::Ontology { command: OntologyCommand::Inspect } => {
            print_json(&v4_runtime::run_ontology_inspect())
        }
        TopCommand::Server { command } => dispatch_server_command(command),
        _ => fail_msg("UNHANDLED_COMMAND"),
    }
}

fn main() -> ExitCode {
    let cli = parse_cli();
    if let Some(code) = dispatch_lifecycle_command(&cli.command) {
        return code;
    }
    dispatch_service_command(cli.command)
}
