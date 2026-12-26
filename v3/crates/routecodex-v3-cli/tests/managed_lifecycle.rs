use serde_json::Value;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const SECRET: &str = "managed-lifecycle-controlled-secret";
const PORT_STATE_TIMEOUT: Duration = Duration::from_secs(15);
static MANAGED_LIFECYCLE_TEST_LOCK: Mutex<()> = Mutex::new(());

fn lifecycle_test_guard() -> MutexGuard<'static, ()> {
    MANAGED_LIFECYCLE_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn managed_test_temp_dir(state_root: &Path) -> PathBuf {
    state_root
        .parent()
        .map(|parent| parent.join("t"))
        .unwrap_or_else(|| state_root.join("t"))
}

fn managed_test_command(binary: &str, state_root: &Path) -> Command {
    let mut command = Command::new(binary);
    let temp_dir = managed_test_temp_dir(state_root);
    fs::create_dir_all(&temp_dir).unwrap();
    command
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .env(
            "ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE",
            state_root.join("provider-cooldowns.json"),
        );
    command
}

const HUB_V1_TEST_DECLARATION: &str = r#"
[pipelines.hub_v1]
skeleton = "hub_v1"
entry_protocols = ["responses", "anthropic", "gemini", "openai_chat"]
hook_set_id = "hub_v1.default"
entry_protocol_bindings = [
  { entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" },
  { entry_protocol = "anthropic", endpoint_patterns = ["/v1/messages"], execution_mode = "relay", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Anthropic Messages endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_anthropic_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs" },
  { entry_protocol = "openai_chat", endpoint_patterns = ["/v1/chat/completions"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Chat endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_openai_chat_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" },
  { entry_protocol = "gemini", endpoint_patterns = ["/v1beta/models/:model/generateContent"], execution_mode = "relay", protocol_profile_owner = "v3.gemini_relay_runtime_integration", implemented = true, forbidden_reentry_behavior = "Gemini endpoint must not fall through to pending or direct runtime.", runtime_owner_symbol = "execute_v3_gemini_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs" },
]
resources = { metadata_center = { kind = "control", scope = "request" }, error_chain = { kind = "error", scope = "request" }, debug_artifact = { kind = "debug", scope = "debug" }, snapshot_buffer = { kind = "snapshot", scope = "debug" }, provider_health = { kind = "provider_health", scope = "provider" } }
hooks = [
  { hook_id = "hub_v1.V3HubReqInbound01ClientRaw.entry.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "entry", requirement = "required", priority = 0, order = 0, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound01ClientRaw.exit.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "exit", requirement = "required", priority = 0, order = 1, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound02Normalized.entry.not_implemented", node = "V3HubReqInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 2, allowed_resources = ["metadata_center"], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound02Normalized.exit.not_implemented", node = "V3HubReqInbound02Normalized", phase = "exit", requirement = "optional", enabled = false, priority = 0, order = 3, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqChatProcess04Governed.entry.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "entry", requirement = "required", priority = 0, order = 4, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqChatProcess04Governed.exit.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "exit", requirement = "required", priority = 0, order = 5, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqExecution05Planned.entry.not_implemented", node = "V3HubReqExecution05Planned", phase = "entry", requirement = "required", priority = 0, order = 6, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqExecution05Planned.exit.not_implemented", node = "V3HubReqExecution05Planned", phase = "exit", requirement = "required", priority = 0, order = 7, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqTarget06Resolved.entry.not_implemented", node = "V3HubReqTarget06Resolved", phase = "entry", requirement = "required", priority = 0, order = 8, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqTarget06Resolved.exit.not_implemented", node = "V3HubReqTarget06Resolved", phase = "exit", requirement = "required", priority = 0, order = 9, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.entry.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "entry", requirement = "required", priority = 0, order = 10, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.exit.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "exit", requirement = "required", priority = 0, order = 11, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.entry.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 12, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.exit.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 13, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.entry.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "entry", requirement = "required", priority = 0, order = 14, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.exit.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "exit", requirement = "required", priority = 0, order = 15, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.entry.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "entry", requirement = "required", priority = 0, order = 16, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.exit.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "exit", requirement = "required", priority = 0, order = 17, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderRespInbound01Raw.entry.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "entry", requirement = "required", priority = 0, order = 18, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderRespInbound01Raw.exit.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "exit", requirement = "required", priority = 0, order = 19, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.entry.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 20, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.exit.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 21, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespInbound02Normalized.entry.not_implemented", node = "V3HubRespInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 22, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespInbound02Normalized.exit.not_implemented", node = "V3HubRespInbound02Normalized", phase = "exit", requirement = "required", priority = 0, order = 23, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespChatProcess03Governed.entry.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "entry", requirement = "required", priority = 0, order = 24, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespChatProcess03Governed.exit.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "exit", requirement = "required", priority = 0, order = 25, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.entry.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "entry", requirement = "required", priority = 0, order = 26, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.exit.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "exit", requirement = "required", priority = 0, order = 27, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.entry.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "entry", requirement = "required", priority = 0, order = 28, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "exit", requirement = "required", priority = 0, order = 29, allowed_resources = [], forbidden_resources = [] },
]
"#;

const HUB_V1_TEST_SERVER_EXECUTION: &str = r#"
[servers.a.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[servers.b.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
"#;

fn write_config(root: &TempDir, ports: [u16; 2]) -> PathBuf {
    let path = root.path().join("config.v3.toml");
    let port_a = ports[0];
    let port_b = ports[1];
    fs::write(
        &path,
        format!(
            r#"version = 3
{HUB_V1_TEST_DECLARATION}
[features]
responses_direct = true
[debug]
log_console = true
snapshots = true
dry_run = true
retention = {{ raw_requests = 4, raw_responses = 4, events = 32 }}
[servers.a]
bind = "127.0.0.1"
port = {port_a}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
[servers.b]
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
{HUB_V1_TEST_SERVER_EXECUTION}
[providers.test]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_MANAGED_TEST_KEY" }}] }}
[providers.test.models.test]
wire_name = "wire-test"
capabilities = ["text"]
supports_streaming = true
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#
        ),
    )
    .unwrap();
    path
}

fn request_counter_file(state_root: &Path) -> PathBuf {
    state_root.join("request-id-counter.json")
}

fn run(binary: &str, state_root: &Path, config: &Path, command: &str) -> Output {
    managed_test_command(binary, state_root)
        .args(["server", command, "--config"])
        .arg(config)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn run_status_json(binary: &str, state_root: &Path, config: &Path) -> Output {
    managed_test_command(binary, state_root)
        .args(["server", "status", "--json", "--config"])
        .arg(config)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .output()
        .unwrap()
}

fn run_top_level_without_config(
    binary: &str,
    state_root: &Path,
    home: &Path,
    command: &str,
) -> Output {
    managed_test_command(binary, state_root)
        .arg(command)
        .env("HOME", home)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .output()
        .unwrap()
}

fn last_json(output: &Output) -> Value {
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    serde_json::from_str(stdout.lines().last().unwrap()).unwrap()
}

fn status_json(binary: &str, state_root: &Path, config: &Path) -> Value {
    let status = run_status_json(binary, state_root, config);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    serde_json::from_slice(&status.stdout).unwrap_or_else(|error| {
        panic!(
            "status --json must print one JSON record: {error}: {}",
            String::from_utf8_lossy(&status.stdout)
        )
    })
}

fn assert_start_stdout(output: &Output, label: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("[RouteCodexV3] rccv3 server start version=")
            && stdout.contains(" crate=")
            && stdout.contains(" binary=")
            && stdout.contains(" config=")
            && stdout.contains(" snap=")
            && stdout.contains("[RouteCodexV3] Start completed state=running")
            && stdout.contains("[RouteCodexV3] Server started version=")
            && last_json(output)["state"] == "running",
        "{label} must print visible start success and final status JSON, got:\n{stdout}"
    );
}

fn assert_stop_stdout(output: &Output, label: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("[RouteCodexV3] rccv3 stop version=")
            && stdout.contains(" timeout_ms=")
            && stdout.contains("[RouteCodexV3] Stop completed state=stopped")
            && last_json(output)["state"] == "stopped",
        "{label} must print visible stop success and final status JSON, got:\n{stdout}"
    );
}

fn wait_port(port: u16, open: bool) {
    let deadline = Instant::now() + PORT_STATE_TIMEOUT;
    loop {
        let is_open = TcpStream::connect(("127.0.0.1", port)).is_ok();
        if is_open == open {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "port {port} open={is_open}, wanted {open}"
        );
        sleep(Duration::from_millis(50));
    }
}

fn single_instance_dir(state_root: &Path) -> PathBuf {
    let entries = fs::read_dir(state_root.join("instances"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 1);
    entries[0].clone()
}

fn scan_instance_files_for_secret(instance_dir: &Path) {
    let mut projected = String::new();
    for entry in fs::read_dir(instance_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            projected.push_str(&String::from_utf8_lossy(&fs::read(path).unwrap()));
        }
    }
    assert!(!projected.contains(SECRET));
}

#[test]
fn managed_cli_start_status_restart_stop_is_one_aggregate_identity() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = run(binary, &state_root, &config, "start");
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    assert_start_stdout(&start, "server start");
    let started = status_json(binary, &state_root, &config);
    assert_eq!(started["state"], "running");
    for port in ports {
        wait_port(port, true);
    }

    let instance_dir = single_instance_dir(&state_root);
    let first_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    let first_nonce = first_pid["start_nonce"].as_str().unwrap().to_string();

    let status = run_status_json(binary, &state_root, &config);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status_record: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_record["state"], "running");

    let control_path = instance_dir.join("control.json");
    let original_control = fs::read(&control_path).unwrap();
    let mut wrong_control: Value = serde_json::from_slice(&original_control).unwrap();
    wrong_control["start_nonce"] = Value::String("wrong-nonce".to_string());
    fs::write(&control_path, serde_json::to_vec(&wrong_control).unwrap()).unwrap();
    let wrong_identity = run(binary, &state_root, &config, "status");
    assert!(!wrong_identity.status.success());
    assert!(String::from_utf8_lossy(&wrong_identity.stderr).contains("IdentityMismatch"));
    fs::write(&control_path, original_control).unwrap();

    let duplicate = run(binary, &state_root, &config, "start");
    if !duplicate.status.success() {
        let _ = run(binary, &state_root, &config, "stop");
        panic!(
            "duplicate start must take over like old rcc start: {}",
            String::from_utf8_lossy(&duplicate.stderr)
        );
    }
    assert_start_stdout(&duplicate, "duplicate server start");
    assert_eq!(
        status_json(binary, &state_root, &config)["instance_id"],
        started["instance_id"]
    );
    let takeover_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    assert!(
        takeover_pid["start_nonce"].as_str().unwrap() != first_nonce,
        "duplicate start must stop and restart the managed child"
    );

    let restart = run(binary, &state_root, &config, "restart");
    assert!(
        restart.status.success(),
        "{}",
        String::from_utf8_lossy(&restart.stderr)
    );
    assert_eq!(last_json(&restart)["instance_id"], started["instance_id"]);
    let second_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    assert_eq!(
        second_pid["pid"].as_u64().unwrap(),
        takeover_pid["pid"].as_u64().unwrap(),
        "managed restart must exec in place and preserve the server PID"
    );
    assert_ne!(
        second_pid["start_nonce"].as_str().unwrap(),
        takeover_pid["start_nonce"].as_str().unwrap()
    );
    for port in ports {
        wait_port(port, true);
    }

    let stop = run(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_stop_stdout(&stop, "server stop");
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
    let stopped = run_status_json(binary, &state_root, &config);
    assert!(
        stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    let stopped_record: Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(stopped_record["state"], "stopped");
    let already_stopped = run(binary, &state_root, &config, "stop");
    assert!(!already_stopped.status.success());
    assert!(String::from_utf8_lossy(&already_stopped.stderr).contains("NotRunning"));

    scan_instance_files_for_secret(&instance_dir);
}

#[test]
fn top_level_lifecycle_without_config_uses_home_config_toml() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    let config_root = home.join(".rcc");
    let provider_root = config_root.join("provider").join("test");
    fs::create_dir_all(&provider_root).unwrap();
    fs::write(
        provider_root.join("config.v2.toml"),
        r#"version = "2.0.0"
providerId = "test"
[provider]
id = "test"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:9/v1"
defaultModel = "test"
[provider.auth]
type = "apikey"
apiKey = "test"
[provider.models."test"]
supportsStreaming = true
"#,
    )
    .unwrap();
    fs::write(
        config_root.join("config.toml"),
        r#"version = 3

[servers.routecodex_v3_4444]
bind = "127.0.0.1"
port = 4444
[servers.routecodex_v3_4444.routes.default]
tiers = [[{ use = "test/test" }]]

[servers.responses_v3_7777]
bind = "127.0.0.1"
port = 7777
[servers.responses_v3_7777.routes.default]
tiers = [[{ use = "test/test" }]]
"#,
    )
    .unwrap();
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let status = run_top_level_without_config(binary, &state_root, &home, "status");
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(
        stdout.contains("routecodex_v3_4444 enabled=true"),
        "{stdout}"
    );
    assert!(
        stdout.contains("responses_v3_7777 enabled=true"),
        "{stdout}"
    );
}
