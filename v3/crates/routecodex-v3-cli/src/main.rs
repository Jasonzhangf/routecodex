use clap::{Parser, Subcommand};
use routecodex_v3_config::{
    default_v3_config_path, load_v3_config_snapshot_from_path,
    resolve_routecodex_package_version_from_executable, V3Config05ManifestPublished,
};
use routecodex_v3_lifecycle::{
    V3ManagedLifecycle, V3ManagedLifecycleObservation, V3ManagedListenerDeclaration,
    V3ManagedRunState, V3ManagedStatusRecord,
};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod init;

#[derive(Parser)]
#[command(name = "rccv3")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    Inspect {
        #[arg(long, default_value_t = false)]
        pretty: bool,
    },
    Start {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = false)]
        foreground: bool,
        #[arg(long, default_value_t = 15_000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = false, conflicts_with = "snapall")]
        snap: bool,
        #[arg(long, default_value_t = false, conflicts_with = "snap")]
        snapall: bool,
        #[arg(long, value_parser = parse_non_empty_snapshot_stages)]
        snap_stages: Option<String>,
        #[arg(long, default_value_t = false)]
        debug: bool,
        #[arg(long, default_value_t = false)]
        sse_dump: bool,
    },
    Watch {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        #[arg(long, default_value_t = false)]
        no_wait: bool,
    },
    Status {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    Restart {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = 15_000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = false, conflicts_with = "snapall")]
        snap: bool,
        #[arg(long, default_value_t = false, conflicts_with = "snap")]
        snapall: bool,
        #[arg(long, value_parser = parse_non_empty_snapshot_stages)]
        snap_stages: Option<String>,
        #[arg(long, default_value_t = false)]
        debug: bool,
        #[arg(long, default_value_t = false)]
        sse_dump: bool,
    },
    Stop {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = 15_000)]
        timeout_ms: u64,
    },
    Init {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = false)]
        force: bool,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        #[arg(long)]
        port: Option<u16>,
    },
    #[command(hide = true)]
    Server {
        #[command(subcommand)]
        command: ServerCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    Check {
        #[arg(short, long)]
        config: Option<String>,
    },
    Inspect {
        #[arg(long, default_value_t = false)]
        pretty: bool,
    },
}

#[derive(Subcommand)]
enum ServerCommand {
    Start {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = false)]
        foreground: bool,
        #[arg(long, default_value_t = false, conflicts_with = "snapall")]
        snap: bool,
        #[arg(long, default_value_t = false, conflicts_with = "snap")]
        snapall: bool,
        #[arg(long, value_parser = parse_non_empty_snapshot_stages)]
        snap_stages: Option<String>,
        #[arg(long, default_value_t = false)]
        debug: bool,
        #[arg(long, default_value_t = false)]
        sse_dump: bool,
    },
    Status {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    Restart {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = 15_000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = false, conflicts_with = "snapall")]
        snap: bool,
        #[arg(long, default_value_t = false, conflicts_with = "snap")]
        snapall: bool,
        #[arg(long, value_parser = parse_non_empty_snapshot_stages)]
        snap_stages: Option<String>,
        #[arg(long, default_value_t = false)]
        debug: bool,
        #[arg(long, default_value_t = false)]
        sse_dump: bool,
    },
    Stop {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = 15_000)]
        timeout_ms: u64,
    },
    #[command(hide = true)]
    RunManagedChild {
        #[arg(short, long)]
        config: Option<String>,
        #[arg(long, default_value_t = false, conflicts_with = "snapall")]
        snap: bool,
        #[arg(long, default_value_t = false, conflicts_with = "snap")]
        snapall: bool,
        #[arg(long, value_parser = parse_non_empty_snapshot_stages)]
        snap_stages: Option<String>,
        #[arg(long, default_value_t = false)]
        console: bool,
        #[arg(long, default_value_t = false)]
        sse_dump: bool,
    },
}

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .expect("tokio runtime");
    if let Err(error) = rt.block_on(run_cli()) {
        eprintln!("[RouteCodexV3] command failed: {error}");
        std::process::exit(1);
    }
}

async fn run_cli() -> Result<(), Box<dyn std::error::Error>> {
    if should_print_version() {
        let executable = std::env::current_exe()?;
        println!(
            "rccv3 {} (crate {})",
            resolve_routecodex_package_version_from_executable(&executable)
                .unwrap_or_else(|| "unknown".to_string()),
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    match Args::parse().command {
        Command::Config {
            command: ConfigCommand::Check { config },
        } => {
            let config = resolve_config_path(config)?;
            let manifest = load_manifest(&config)?;
            println!(
                "config ok: version={} servers={}",
                manifest.version,
                manifest.servers.len()
            );
        }
        Command::Inspect { pretty }
        | Command::Config {
            command: ConfigCommand::Inspect { pretty },
        } => {
            let report = routecodex_v3_server::v3_dagpipe_inspect_report()?;
            let encoded = if pretty {
                serde_json::to_string_pretty(&report)?
            } else {
                serde_json::to_string(&report)?
            };
            println!("{encoded}");
        }
        Command::Init {
            config,
            force,
            provider,
            model,
            bind,
            port,
        } => {
            let config_path = resolve_user_config_path(config)?;
            init::run_init(&init::InitOptions {
                config_path,
                force,
                provider,
                model,
                bind: Some(bind),
                port,
            })?;
        }
        Command::Start {
            config,
            foreground,
            timeout_ms,
            snap,
            snapall,
            snap_stages,
            debug,
            sse_dump,
        } => {
            let config = resolve_config_path(config)?;
            let executable = std::env::current_exe()?;
            let snap_flags = resolve_v3_cli_snapshot_flags(snap, snapall, snap_stages);
            let debug = resolve_v3_cli_debug_flag(debug);
            emit_v3_cli_start_console_line(
                "start",
                &config,
                &executable,
                snap_flags.snap,
                snap_flags.snapall,
                snap_flags.snap_stages.as_deref(),
                debug,
            );
            let lifecycle = configure_v3_snapshot_flags(
                V3ManagedLifecycle::new(config.clone())?,
                snap_flags.snap,
                snap_flags.snapall,
                snap_flags.snap_stages,
            )
            .with_console_enabled(true)
            .with_sse_dump_enabled(sse_dump);
            if foreground {
                lifecycle.start_foreground(&executable).await?;
            } else {
                let manifest = load_manifest(&config)?;
                let status = lifecycle
                    .start(&executable, Duration::from_millis(timeout_ms))
                    .await?;
                emit_v3_cli_start_completed_console_line(&status);
                emit_v3_cli_server_started_console_line(&manifest, &executable);
                println!("{}", serde_json::to_string(&status)?);
            }
        }
        Command::Watch {
            config,
            lines,
            no_wait,
        } => {
            let config = resolve_config_path(config)?;
            let executable = std::env::current_exe()?;
            run_watch(&config, &executable, lines, no_wait).await?;
        }
        Command::Server {
            command:
                ServerCommand::Start {
                    config,
                    foreground,
                    snap,
                    snapall,
                    snap_stages,
                    debug,
                    sse_dump,
                },
        } => {
            let config = resolve_config_path(config)?;
            let snap_flags = resolve_v3_cli_snapshot_flags(snap, snapall, snap_stages);
            let debug = resolve_v3_cli_debug_flag(debug);
            if foreground {
                let executable = std::env::current_exe()?;
                emit_v3_cli_start_console_line(
                    "server start --foreground",
                    &config,
                    &executable,
                    snap_flags.snap,
                    snap_flags.snapall,
                    snap_flags.snap_stages.as_deref(),
                    debug,
                );
                configure_v3_snapshot_flags(
                    V3ManagedLifecycle::new(config)?,
                    snap_flags.snap,
                    snap_flags.snapall,
                    snap_flags.snap_stages,
                )
                .with_console_enabled(debug)
                .with_sse_dump_enabled(sse_dump)
                .start_foreground(&executable)
                .await?;
            } else {
                let executable = std::env::current_exe()?;
                let manifest = load_manifest(&config)?;
                emit_v3_cli_start_console_line(
                    "server start",
                    &config,
                    &executable,
                    snap_flags.snap,
                    snap_flags.snapall,
                    snap_flags.snap_stages.as_deref(),
                    debug,
                );
                let status = configure_v3_snapshot_flags(
                    V3ManagedLifecycle::new(config)?,
                    snap_flags.snap,
                    snap_flags.snapall,
                    snap_flags.snap_stages,
                )
                .with_console_enabled(debug)
                .with_sse_dump_enabled(sse_dump)
                .start(&executable, Duration::from_secs(15))
                .await?;
                emit_v3_cli_start_completed_console_line(&status);
                emit_v3_cli_server_started_console_line(&manifest, &executable);
                println!("{}", serde_json::to_string(&status)?);
            }
        }
        Command::Server {
            command: ServerCommand::Status { config, json },
        }
        | Command::Status { config, json } => {
            let config = resolve_config_path(config)?;
            let manifest = load_manifest(&config)?;
            let executable = std::env::current_exe()?;
            let status = V3ManagedLifecycle::new(config)?.status(&executable).await?;
            if json {
                println!("{}", serde_json::to_string(&status)?);
            } else {
                emit_v3_cli_status_console_line(&status);
                for server in manifest.servers.values() {
                    println!(
                        "{} enabled={} address={}:{}",
                        server.id, server.enabled, server.bind, server.port
                    );
                }
            }
        }
        Command::Server {
            command:
                ServerCommand::Restart {
                    config,
                    timeout_ms,
                    snap,
                    snapall,
                    snap_stages,
                    debug,
                    sse_dump,
                },
        } => {
            let config = resolve_config_path(config)?;
            let executable = std::env::current_exe()?;
            let snap_flags = resolve_v3_cli_snapshot_flags(snap, snapall, snap_stages);
            let debug = resolve_v3_cli_debug_flag(debug);
            let status = configure_v3_snapshot_flags(
                V3ManagedLifecycle::new(config)?,
                snap_flags.snap,
                snap_flags.snapall,
                snap_flags.snap_stages,
            )
            .with_console_enabled(debug)
            .with_sse_dump_enabled(sse_dump)
            .restart(&executable, Duration::from_millis(timeout_ms))
            .await?;
            println!("{}", serde_json::to_string(&status)?);
        }
        Command::Restart {
            config,
            timeout_ms,
            snap,
            snapall,
            snap_stages,
            debug,
            sse_dump,
        } => {
            let config = resolve_config_path(config)?;
            let executable = std::env::current_exe()?;
            let snap_flags = resolve_v3_cli_snapshot_flags(snap, snapall, snap_stages);
            let debug = resolve_v3_cli_debug_flag(debug);
            emit_v3_cli_start_console_line(
                "restart",
                &config,
                &executable,
                snap_flags.snap,
                snap_flags.snapall,
                snap_flags.snap_stages.as_deref(),
                debug,
            );
            let restart_trace = std::env::var("ROUTECODEX_V3_RESTART_TRACE").as_deref() == Ok("1");
            if restart_trace {
                eprintln!("[RouteCodexV3] Restart phase: loading CLI configuration");
            }
            let manifest = load_manifest(&config)?;
            let lifecycle = configure_v3_snapshot_flags(
                V3ManagedLifecycle::new(config)?,
                snap_flags.snap,
                snap_flags.snapall,
                snap_flags.snap_stages,
            )
            .with_console_enabled(true)
            .with_sse_dump_enabled(sse_dump);
            let status = match lifecycle
                .restart_with_observer(
                    &executable,
                    Duration::from_millis(timeout_ms),
                    |observation| match observation {
                        V3ManagedLifecycleObservation::RestartPhase { phase, elapsed } => {
                            if restart_trace {
                                eprintln!(
                                    "[RouteCodexV3] Restart phase: {phase} elapsed={elapsed:?}"
                                );
                            }
                        }
                        observation => emit_v3_cli_lifecycle_observation(observation),
                    },
                )
                .await
            {
                Ok(status) => status,
                Err(routecodex_v3_lifecycle::V3LifecycleError::NotRunning(_)) => {
                    lifecycle
                        .start(&executable, Duration::from_millis(timeout_ms))
                        .await?
                }
                Err(error) => return Err(error.into()),
            };
            emit_v3_cli_restart_completed_console_line(&status);
            emit_v3_cli_server_started_console_line(&manifest, &executable);
            println!("{}", serde_json::to_string(&status)?);
        }
        Command::Server {
            command: ServerCommand::Stop { config, timeout_ms },
        }
        | Command::Stop { config, timeout_ms } => {
            let config = resolve_config_path(config)?;
            let executable = std::env::current_exe()?;
            emit_v3_cli_stop_console_line(&config, &executable, timeout_ms);
            let status = V3ManagedLifecycle::new(config)?
                .stop(&executable, Duration::from_millis(timeout_ms))
                .await?;
            emit_v3_cli_stop_completed_console_line(&status);
            println!("{}", serde_json::to_string(&status)?);
        }
        Command::Server {
            command:
                ServerCommand::RunManagedChild {
                    config,
                    snap,
                    snapall,
                    snap_stages,
                    console,
                    sse_dump,
                },
        } => {
            let config = resolve_config_path(config)?;
            let executable = std::env::current_exe()?;
            if sse_dump {
                std::env::set_var("ROUTECODEX_V3_SSE_DUMP", "1");
            }
            configure_v3_snapshot_flags(
                V3ManagedLifecycle::new(config)?,
                snap,
                snapall,
                snap_stages,
            )
            .with_console_enabled(console)
            .run_managed_child(&executable)
            .await?;
        }
    }
    Ok(())
}

fn resolve_config_path(config: Option<String>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(config) = config {
        return Ok(PathBuf::from(config));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "HOME is required to resolve config.toml",
        )
    })?;
    Ok(default_v3_config_path(home))
}

fn resolve_user_config_path(config: Option<String>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(config) = config {
        return Ok(PathBuf::from(config));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "HOME is required to resolve config.toml",
        )
    })?;
    Ok(default_v3_config_path(home))
}

fn load_manifest(
    config: impl Into<PathBuf>,
) -> Result<V3Config05ManifestPublished, Box<dyn std::error::Error>> {
    Ok(load_v3_config_snapshot_from_path(config)?.manifest)
}

struct V3CliSnapshotFlags {
    snap: bool,
    snapall: bool,
    snap_stages: Option<String>,
}

fn resolve_v3_cli_snapshot_flags(
    snap: bool,
    snapall: bool,
    snap_stages: Option<String>,
) -> V3CliSnapshotFlags {
    V3CliSnapshotFlags {
        snap: snap || v3_cli_env_flag("ROUTECODEX_V3_DEV_DEFAULT_SNAP"),
        snapall,
        snap_stages,
    }
}

fn resolve_v3_cli_debug_flag(debug: bool) -> bool {
    debug || v3_cli_env_flag("ROUTECODEX_V3_DEV_DEFAULT_DEBUG")
}

fn v3_cli_env_flag(name: &str) -> bool {
    let Ok(value) = std::env::var(name) else {
        return false;
    };
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn configure_v3_snapshot_flags(
    lifecycle: V3ManagedLifecycle,
    snap: bool,
    snapall: bool,
    snapshot_stages: Option<String>,
) -> V3ManagedLifecycle {
    let snapshot_stages = snapshot_stages
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let enabled = snap || snapall || snapshot_stages.is_some();
    lifecycle
        .with_snapshots_enabled(enabled)
        .with_direct_snapshots_enabled(snap || snapall)
        .with_snapshot_stages(snapshot_stages)
}

fn parse_non_empty_snapshot_stages(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("--snap-stages must not be blank".to_string());
    }
    Ok(value.to_string())
}

fn should_print_version() -> bool {
    let mut args = std::env::args().skip(1);
    let Some(first) = args.next() else {
        return false;
    };
    args.next().is_none() && matches!(first.as_str(), "--version" | "-V" | "version")
}

fn emit_v3_cli_start_console_line(
    command: &str,
    config: &Path,
    executable: &Path,
    snap: bool,
    snapall: bool,
    snap_stages: Option<&str>,
    debug: bool,
) {
    println!(
        "[RouteCodexV3] rccv3 {command} version={} crate={} binary={} config={} snap={} snapall={} snap_stages={} debug={}",
        resolve_routecodex_package_version_from_executable(executable)
            .unwrap_or_else(|| "unknown".to_string()),
        env!("CARGO_PKG_VERSION"),
        executable.display(),
        config.display(),
        snap,
        snapall,
        snap_stages.unwrap_or(""),
        debug
    );
    flush_stdout_best_effort();
}

fn emit_v3_cli_start_completed_console_line(status: &V3ManagedStatusRecord) {
    println!(
        "[RouteCodexV3] Start completed state={} instance={}",
        format!("{:?}", status.state).to_ascii_lowercase(),
        status.instance_id
    );
    flush_stdout_best_effort();
}

fn emit_v3_cli_stop_console_line(config: &Path, executable: &Path, timeout_ms: u64) {
    println!(
        "[RouteCodexV3] rccv3 stop version={} crate={} binary={} config={} timeout_ms={}",
        resolve_routecodex_package_version_from_executable(executable)
            .unwrap_or_else(|| "unknown".to_string()),
        env!("CARGO_PKG_VERSION"),
        executable.display(),
        config.display(),
        timeout_ms
    );
    flush_stdout_best_effort();
}

fn emit_v3_cli_restart_completed_console_line(status: &V3ManagedStatusRecord) {
    println!(
        "[RouteCodexV3] Restart completed state={} instance={}",
        format!("{:?}", status.state).to_ascii_lowercase(),
        status.instance_id
    );
    flush_stdout_best_effort();
}

fn emit_v3_cli_stop_completed_console_line(status: &V3ManagedStatusRecord) {
    println!(
        "[RouteCodexV3] Stop completed state={} instance={}",
        format!("{:?}", status.state).to_ascii_lowercase(),
        status.instance_id
    );
    flush_stdout_best_effort();
}

fn emit_v3_cli_status_console_line(status: &V3ManagedStatusRecord) {
    let mut line = format!(
        "[RouteCodexV3] Status state={} instance={}",
        format!("{:?}", status.state).to_ascii_lowercase(),
        status.instance_id
    );
    if let Some(impact) = v3_cli_status_impact(&status.state) {
        line.push_str(&format!(" impact={impact}"));
    }
    if let Some(detail) = status
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        line.push_str(&format!(" detail={detail}"));
    }
    println!("{line}");
    flush_stdout_best_effort();
}

fn v3_cli_status_impact(state: &V3ManagedRunState) -> Option<&'static str> {
    match state {
        V3ManagedRunState::Running => None,
        V3ManagedRunState::Starting => Some("enabled listeners may refuse requests until running"),
        V3ManagedRunState::Stopping => Some("enabled listeners may refuse requests during stop"),
        V3ManagedRunState::Stopped => {
            Some("enabled listeners refuse client requests until the service is started")
        }
        V3ManagedRunState::Failed => {
            Some("enabled listeners refuse client requests because the service failed")
        }
    }
}

fn emit_v3_cli_lifecycle_observation(observation: V3ManagedLifecycleObservation) {
    match observation {
        V3ManagedLifecycleObservation::RestartPhase { .. } => {}
        V3ManagedLifecycleObservation::RestartTargetResolved {
            instance_id,
            control_instance_id,
            listeners,
        } => {
            println!(
                "[RouteCodexV3] Restart target resolved instance={} control_instance={} listeners={}",
                instance_id,
                control_instance_id,
                format_v3_managed_listener_declarations(&listeners)
            );
            flush_stdout_best_effort();
        }
        V3ManagedLifecycleObservation::RestartControlAccepted {
            instance_id,
            state,
            message,
        } => {
            println!(
                "[RouteCodexV3] Restart control accepted state={} instance={} message={}",
                format!("{:?}", state).to_ascii_lowercase(),
                instance_id,
                message
            );
            flush_stdout_best_effort();
        }
        V3ManagedLifecycleObservation::RestartStatusObserved { status } => {
            let detail = status
                .detail
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(|value| format!(" detail={value}"))
                .unwrap_or_default();
            println!(
                "[RouteCodexV3] Restart status state={} instance={}{}",
                format!("{:?}", status.state).to_ascii_lowercase(),
                status.instance_id,
                detail
            );
            flush_stdout_best_effort();
        }
    }
}

fn format_v3_managed_listener_declarations(listeners: &[V3ManagedListenerDeclaration]) -> String {
    listeners
        .iter()
        .map(|listener| {
            format!(
                "{}:{}({})",
                listener.bind, listener.port, listener.server_id
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn emit_v3_cli_server_started_console_line(
    manifest: &V3Config05ManifestPublished,
    executable: &Path,
) {
    let addresses = manifest
        .servers
        .values()
        .filter(|server| server.enabled)
        .map(|server| format!("{}:{}", server.bind, server.port))
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        "[RouteCodexV3] Server started version={} crate={} binary={} on {addresses}",
        resolve_routecodex_package_version_from_executable(executable)
            .unwrap_or_else(|| "unknown".to_string()),
        env!("CARGO_PKG_VERSION"),
        executable.display()
    );
    flush_stdout_best_effort();
}

fn flush_stdout_best_effort() {
    let _ = io::stdout().flush();
}

fn resolve_watch_log_path(lifecycle: &V3ManagedLifecycle, instance_id: &str) -> PathBuf {
    let primary = lifecycle.instance_log_path(instance_id);
    if primary.exists() {
        return primary;
    }
    let Some(instances_dir) = primary.parent().and_then(Path::parent) else {
        return primary;
    };
    let Ok(entries) = std::fs::read_dir(instances_dir) else {
        return primary;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("server.log"))
        .filter(|path| path.is_file())
        .filter_map(|path| {
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
        .unwrap_or(primary)
}

async fn run_watch(
    config: &Path,
    executable: &Path,
    lines: usize,
    no_wait: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{Read, Seek, SeekFrom};

    let lifecycle = V3ManagedLifecycle::new(config.to_path_buf())?;
    let initial_status = lifecycle.status(executable).await?;
    let mut log_path = resolve_watch_log_path(&lifecycle, &initial_status.instance_id);
    let mut last_state = initial_status.state;
    let mut last_instance_id = initial_status.instance_id.clone();

    println!(
        "[RouteCodexV3] Watching daemon state={} instance={} config={} log={}",
        format!("{:?}", initial_status.state).to_ascii_lowercase(),
        initial_status.instance_id,
        config.display(),
        log_path.display()
    );
    flush_stdout_best_effort();

    if no_wait
        && !matches!(
            initial_status.state,
            V3ManagedRunState::Running | V3ManagedRunState::Starting
        )
    {
        return Ok(());
    }

    let mut offset = if log_path.exists() {
        emit_tail_lines(&log_path, lines)?
    } else {
        0
    };

    let mut tick_count: u64 = 0;
    let mut poll_interval = tokio::time::interval(Duration::from_millis(150));
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                break;
            }
            _ = poll_interval.tick() => {
                let primary_log = lifecycle.instance_log_path(&last_instance_id);
                if log_path != primary_log && primary_log.exists() {
                    log_path = primary_log;
                    offset = 0;
                }
                if let Ok(meta) = std::fs::metadata(&log_path) {
                    let len = meta.len();
                    if len < offset {
                        offset = 0;
                    }
                    if len > offset {
                        if let Ok(mut file) = std::fs::File::open(&log_path) {
                            if file.seek(SeekFrom::Start(offset)).is_ok() {
                                let mut buf = Vec::new();
                                if file.read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                                    let _ = io::stdout().write_all(&buf);
                                    flush_stdout_best_effort();
                                    offset += buf.len() as u64;
                                }
                            }
                        }
                    }
                }
                tick_count += 1;
                if tick_count.is_multiple_of(7) {
                    if let Ok(status) = lifecycle.status(executable).await {
                        if status.state != last_state || status.instance_id != last_instance_id {
                            if status.instance_id != last_instance_id {
                                log_path = resolve_watch_log_path(&lifecycle, &status.instance_id);
                                offset = 0;
                            }
                            println!(
                                "[RouteCodexV3] Daemon state={} instance={}",
                                format!("{:?}", status.state).to_ascii_lowercase(),
                                status.instance_id
                            );
                            flush_stdout_best_effort();
                            last_state = status.state;
                            last_instance_id = status.instance_id.clone();
                            if no_wait
                                && matches!(
                                    last_state,
                                    V3ManagedRunState::Stopped | V3ManagedRunState::Failed
                                )
                            {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn emit_tail_lines(path: &Path, max_lines: usize) -> Result<u64, std::io::Error> {
    let bytes = std::fs::read(path)?;
    let len = bytes.len() as u64;
    if max_lines == 0 || bytes.is_empty() {
        return Ok(len);
    }
    let mut newline_count = 0usize;
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate().rev() {
        if b == b'\n' && idx + 1 < bytes.len() {
            newline_count += 1;
            if newline_count >= max_lines {
                start = idx + 1;
                break;
            }
        }
    }
    let _ = io::stdout().write_all(&bytes[start..]);
    flush_stdout_best_effort();
    Ok(len)
}
