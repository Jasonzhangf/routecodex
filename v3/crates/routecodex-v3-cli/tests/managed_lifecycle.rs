use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const SECRET: &str = "managed-lifecycle-controlled-secret";
const PORT_STATE_TIMEOUT: Duration = Duration::from_secs(15);
static MANAGED_LIFECYCLE_TEST_LOCK: Mutex<()> = Mutex::new(());
// The stub sidecar is launched by the managed child and must reach its marker
// before the test exercises stop/restart/control. Under a parallel workspace
// test run that launch can take well over a second of scheduler time, so this
// waits for the observed state with a generous bound instead of racing a thin
// setup deadline.
const HOOKS_MARKER_TIMEOUT: Duration = Duration::from_secs(30);

#[path = "managed_lifecycle/p0_hooks_restart.rs"]
mod p0_hooks_restart;

#[path = "managed_lifecycle/p0_sample_restart.rs"]
mod p0_sample_restart;

#[path = "managed_lifecycle/previous_release_restart.rs"]
mod previous_release_restart;

#[path = "managed_lifecycle/hooks_target_restart.rs"]
mod hooks_target_restart;

#[path = "managed_lifecycle/fa22072_probe_rollback.rs"]
mod fa22072_probe_rollback;

#[path = "managed_lifecycle/active_key_control_release.rs"]
mod active_key_control_release;

struct P0ManagedProcess {
    pid: u32,
}

struct P0Provider {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    task: Option<std::thread::JoinHandle<()>>,
}

impl P0Provider {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_stop = stop.clone();
        let task = std::thread::spawn(move || {
            while !worker_stop.load(std::sync::atomic::Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("P0 provider accept: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("POST /v1/responses "), "{line}");
                let mut length = None;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = Some(value.trim().parse::<usize>().unwrap());
                    }
                }
                let mut body = vec![0; length.expect("provider request length")];
                reader.read_exact(&mut body).unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["model"], "wire-test");
                assert_eq!(request["input"], "uncached connection probe");
                let response = serde_json::json!({
                    "id": "resp_p0_live", "object": "response", "created_at": 0,
                    "status": "completed", "model": "wire-test",
                    // A completed answer that already carries its own reasoning summary is a
                    // terminal result for the Chat Process continuation policy, so the probe
                    // stays a single provider attempt.
                    "output": [{"id":"msg_p0_live", "type":"message", "role":"assistant",
                        "status":"completed", "content":[{"type":"output_text",
                        "text":"uncached connection probe", "annotations":[]}]},
                        {"id":"rs_p0_live", "type":"reasoning", "summary":[{"type":"summary_text",
                        "text":"probe complete"}]}],
                    "usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}
                })
                .to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
            }
        });
        Self {
            port,
            stop,
            task: Some(task),
        }
    }
}

impl Drop for P0Provider {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if self.task.take().unwrap().join().is_err() {
            if std::thread::panicking() {
                eprintln!("P0 provider failed during test cleanup");
            } else {
                panic!("P0 provider failed");
            }
        }
    }
}

impl Drop for P0ManagedProcess {
    fn drop(&mut self) {
        unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGTERM) };
        assert!(wait_for_explicit_pid_exit(
            self.pid.into(),
            Duration::from_secs(10)
        ));
    }
}

fn p0_start(root: &TempDir, state: &Path, config: &Path) -> P0ManagedProcess {
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let output = managed_test_command(env!("CARGO_BIN_EXE_rccv3"), state)
        .args(["server", "start", "--config"])
        .arg(config)
        .env("HOME", home)
        .env("ROUTECODEX_V3_STATE_DIR", state)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let owner = single_instance_dir(state);
    let cache: Value = serde_json::from_slice(&fs::read(owner.join("pid.cache")).unwrap()).unwrap();
    let pid = cache["pid"].as_u64().unwrap() as u32;
    eprintln!("P0 isolated managed PID={pid} state={}", state.display());
    P0ManagedProcess { pid }
}

fn p0_control_stream(control: &Value) -> UnixStream {
    let previous = std::env::current_dir().unwrap();
    std::env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let stream = UnixStream::connect(control["socket_path"].as_str().unwrap());
    std::env::set_current_dir(previous).unwrap();
    stream.unwrap()
}

fn p0_responses_on_connection(stream: &mut TcpStream, port: u16, workdir: &Path) {
    let body = r#"{"model":"test","input":"uncached connection probe","stream":false}"#;
    write!(stream, "POST /v1/responses HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nx-routecodex-workdir: {}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}", workdir.display(), body.len()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("HTTP/1.1 200"), "{line}");
    let mut content_length = None;
    let mut chunked = false;
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = Some(length.trim().parse::<usize>().unwrap());
        }
        if line
            .to_ascii_lowercase()
            .starts_with("transfer-encoding: chunked")
        {
            chunked = true;
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let size = usize::from_str_radix(line.trim().split(';').next().unwrap(), 16).unwrap();
            if size == 0 {
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                }
                break;
            }
            let mut chunk = vec![0; size];
            reader.read_exact(&mut chunk).unwrap();
            body.extend(chunk);
            let mut delimiter = [0; 2];
            reader.read_exact(&mut delimiter).unwrap();
            assert_eq!(delimiter, *b"\r\n");
        }
    } else {
        body.resize(content_length.expect("HTTP response framing"), 0);
        reader.read_exact(&mut body).unwrap();
    }
    let response: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(response["id"], "resp_p0_live");
    assert_eq!(response["status"], "completed");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "uncached connection probe"
    );
}

#[test]
fn restart_control_idle_and_partial_peers_do_not_block_authenticated_restart() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = P0Provider::start();
    let config = write_config_with_provider(&root, ports, true, true, Some(provider.port));
    let _process = p0_start(&root, &state, &config);
    let owner = single_instance_dir(&state);
    let control: Value =
        serde_json::from_slice(&fs::read(owner.join("control.json")).unwrap()).unwrap();
    let mut wrong_nonce = p0_control_stream(&control);
    writeln!(
        wrong_nonce,
        "{}",
        serde_json::json!({
            "schema_version": 1, "instance_id": control["instance_id"],
            "start_nonce": "wrong-nonce", "operation": "restart"
        })
    )
    .unwrap();
    wrong_nonce
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut response = String::new();
    BufReader::new(wrong_nonce)
        .read_line(&mut response)
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&response).unwrap()["accepted"],
        false
    );
    let mut held = Vec::new();
    for index in 0..10 {
        let mut peer = p0_control_stream(&control);
        if index % 2 == 1 {
            peer.write_all(b"{\"schema_version\":").unwrap();
        }
        held.push(peer);
    }
    let output = run_top_level(env!("CARGO_BIN_EXE_rccv3"), &state, &config, "restart");
    drop(held);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let next_control: Value =
        serde_json::from_slice(&fs::read(owner.join("control.json")).unwrap()).unwrap();
    assert_ne!(next_control["start_nonce"], control["start_nonce"]);
    for port in ports {
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
        let mut connection = TcpStream::connect(("127.0.0.1", port)).unwrap();
        p0_responses_on_connection(&mut connection, port, root.path());
    }
}

#[test]
fn p0_restart_repeated_declarations_keep_exact_owner() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = P0Provider::start();
    let config_a = write_config_with_provider(&root, ports, true, true, Some(provider.port));
    let config_b = root.path().join("config-b.toml");
    let config_c = root.path().join("config-c.toml");
    let home = root.path().join("home");
    let logs = home.join(".rcc/logs");
    fs::create_dir_all(&logs).unwrap();
    let log_file = logs.join("server.log");
    let fixture = fs::read_to_string(&config_a).unwrap().replace(
        "[debug]\n",
        &format!("[debug]\nlog_file = {:?}\n", log_file.to_str().unwrap()),
    );
    for config in [&config_a, &config_b, &config_c] {
        fs::write(config, &fixture).unwrap();
    }
    let records = routecodex_v3_config::v3_webui_observability_store_path(
        &config_a,
        log_file.to_str(),
        ports[0],
    );
    let facts_path = routecodex_v3_debug::v3_provider_usage_facts_path(&records);
    let generation_path = routecodex_v3_debug::v3_provider_usage_generation_path(&records);
    {
        let mut writer = std::io::BufWriter::new(fs::File::create(&facts_path).unwrap());
        for index in 0..2048 {
            let row = serde_json::json!({
                "schema_version": 1,
                "fact": {
                    "listener_id": ports[0],
                    "request_key": format!("{}:already-recorded-{index}", ports[0]),
                    "request_started_epoch_ms": 10,
                    "result": "success",
                    "provider_id": "test",
                    "usage": {"input_tokens": 1, "output_tokens": 1},
                    "gaps": [],
                }
            });
            writeln!(writer, "{row}").unwrap();
        }
        writer.flush().unwrap();
    }
    let process = p0_start(&root, &state, &config_a);
    let session_id = unsafe { libc::getsid(process.pid as libc::pid_t) };
    assert!(session_id >= 0);
    for (index, config) in [&config_b, &config_a, &config_c].into_iter().enumerate() {
        let output = managed_test_command(env!("CARGO_BIN_EXE_rccv3"), &state)
            .arg("restart")
            .arg("--config")
            .arg(config)
            .arg("--snapall")
            .env("HOME", &home)
            .env("ROUTECODEX_V3_STATE_DIR", &state)
            .env(
                "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
                request_counter_file(&state),
            )
            .env("V3_MANAGED_TEST_KEY", SECRET)
            .env("ROUTECODEX_V3_RESTART_TRACE", "1")
            .output()
            .unwrap();
        let trace = String::from_utf8_lossy(&output.stderr);
        eprintln!("{trace}");
        if !output.status.success() {
            assert_eq!(http_get_json(ports[0], "/health")["status"], "ok");
            assert_eq!(
                unsafe { libc::getsid(process.pid as libc::pid_t) },
                session_id
            );
        }
        assert!(
            output.status.success(),
            "switch {index}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(trace.contains("Restart phase: finding previous owner"));
        assert!(trace.contains("Restart phase: waiting for replacement"));
        assert!(
            generation_path.exists(),
            "the runtime must open the seeded ledger"
        );
        let owners = fs::read_dir(state.join("instances"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|directory| directory.join("pid.cache").exists())
            .collect::<Vec<_>>();
        assert_eq!(
            owners.len(),
            1,
            "switch {index}: stale authoritative owners {owners:?}"
        );
        let cache: Value =
            serde_json::from_slice(&fs::read(owners[0].join("pid.cache")).unwrap()).unwrap();
        assert_eq!(cache["pid"].as_u64().unwrap(), u64::from(process.pid));
        assert_eq!(
            unsafe { libc::getsid(process.pid as libc::pid_t) },
            session_id
        );
        for port in ports {
            assert_eq!(http_get_json(port, "/health")["status"], "ok");
        }
        let debug = http_get_json(ports[0], "/_routecodex/debug/status");
        assert_eq!(debug["debug"]["codex_samples_enabled"], true);
        assert_eq!(debug["debug"]["direct_snapshots_enabled"], true);
        let mut connection = TcpStream::connect(("127.0.0.1", ports[0])).unwrap();
        p0_responses_on_connection(&mut connection, ports[0], root.path());
        let samples = home
            .join(".rcc/codex-samples/openai-responses/ports")
            .join(ports[0].to_string());
        p0_sample_restart::wait_sample_responses(&samples, index + 1);
    }
    let facts = routecodex_v3_debug::v3_webui_observability_read_provider_usage(&records)
        .unwrap()
        .facts;
    assert_eq!(
        facts
            .iter()
            .filter(|fact| fact.request_key.contains(":already-recorded-"))
            .count(),
        2048
    );
}

#[test]
fn p0_restart_rejects_native_exec_and_invalid_inputs_without_shutdown() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = P0Provider::start();
    let config = write_config_with_provider(&root, ports, true, true, Some(provider.port));
    let process = p0_start(&root, &state, &config);
    let owner = single_instance_dir(&state);
    let control: Value =
        serde_json::from_slice(&fs::read(owner.join("control.json")).unwrap()).unwrap();
    let invalid_image = root.path().join("invalid-executable");
    fs::write(&invalid_image, b"#!/nonexistent/p0-restart-interpreter\n").unwrap();
    fs::set_permissions(&invalid_image, fs::Permissions::from_mode(0o700)).unwrap();
    let original_declaration = fs::read(owner.join("instance.json")).unwrap();
    let mut connection = TcpStream::connect(("127.0.0.1", ports[0])).unwrap();
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    for (case, executable, nonce) in [
        (
            "native-exec",
            invalid_image.clone(),
            control["start_nonce"].clone(),
        ),
        (
            "missing-executable",
            root.path().join("missing"),
            control["start_nonce"].clone(),
        ),
        (
            "wrong-control",
            invalid_image.clone(),
            Value::String("wrong-nonce".into()),
        ),
    ] {
        fs::write(
            owner.join("restart.plan.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "instance_id": control["instance_id"],
                "start_nonce": control["start_nonce"],
                "executable_path": executable,
                "target_declaration": null,
                "snapshots": false,
                "snapshot_direct": false,
                "snapshot_stages": null,
                "sse_dump": false
            }))
            .unwrap(),
        )
        .unwrap();
        let mut stream = p0_control_stream(&control);
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        writeln!(
            stream,
            "{}",
            serde_json::json!({
                "schema_version": 1,
                "instance_id": control["instance_id"],
                "start_nonce": nonce,
                "operation": "restart",
                "ports": null
            })
        )
        .unwrap();
        let mut response = String::new();
        BufReader::new(stream).read_line(&mut response).unwrap();
        let response: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["accepted"], false, "{case}: {response}");
        assert!(!response["message"].as_str().unwrap().is_empty());
        if case == "native-exec" {
            assert!(
                response["message"].as_str().unwrap().contains("os error"),
                "{response}"
            );
        }
        for port in ports {
            assert_eq!(http_get_json(port, "/health")["status"], "ok", "{case}");
        }
        p0_responses_on_connection(&mut connection, ports[0], root.path());
        let cache: Value =
            serde_json::from_slice(&fs::read(owner.join("pid.cache")).unwrap()).unwrap();
        assert_eq!(cache["pid"].as_u64().unwrap(), u64::from(process.pid));
        assert_eq!(cache["start_nonce"], control["start_nonce"]);
        assert_eq!(
            fs::read(owner.join("instance.json")).unwrap(),
            original_declaration
        );
        assert!(!owner.join("front-handoff.json").exists());
        assert!(!owner.join("provider-handoff.json").exists());
    }
    fs::remove_file(owner.join("restart.plan.json")).unwrap();
    let invalid_config = root.path().join("invalid.toml");
    fs::write(&invalid_config, "[invalid TOML").unwrap();
    let output = run_with_timeout(
        env!("CARGO_BIN_EXE_rccv3"),
        &state,
        &invalid_config,
        "restart",
        2000,
    );
    assert!(!output.status.success());
    for port in ports {
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
    }
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    let output = run_with_timeout(
        env!("CARGO_BIN_EXE_rccv3"),
        &state,
        &config,
        "restart",
        5000,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn p0_restart_control_disconnect_retains_original_connection_and_owner() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = P0Provider::start();
    let config = write_config_with_provider(&root, ports, true, true, Some(provider.port));
    let _process = p0_start(&root, &state, &config);
    let owner = single_instance_dir(&state);
    let control: Value =
        serde_json::from_slice(&fs::read(owner.join("control.json")).unwrap()).unwrap();
    let mut connection = TcpStream::connect(("127.0.0.1", ports[0])).unwrap();
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    let mut stream = p0_control_stream(&control);
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writeln!(stream, "{}", serde_json::json!({"schema_version":1,"instance_id":control["instance_id"],"start_nonce":control["start_nonce"],"operation":"restart"})).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut response = String::new();
    BufReader::new(stream).read_line(&mut response).unwrap();
    let response: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["accepted"], false, "{response}");
    assert!(
        response["message"]
            .as_str()
            .unwrap()
            .contains("disconnected"),
        "{response}"
    );
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    let current: Value =
        serde_json::from_slice(&fs::read(owner.join("control.json")).unwrap()).unwrap();
    assert_eq!(current, control);
    assert!(!owner.join("front-handoff.json").exists());
    assert!(!owner.join("provider-handoff.json").exists());
}

#[test]
fn p0_restart_rejects_unwritable_handoff_without_shutdown() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = P0Provider::start();
    let config = write_config_with_provider(&root, ports, true, true, Some(provider.port));
    let process = p0_start(&root, &state, &config);
    let owner = single_instance_dir(&state);
    let mut connection = TcpStream::connect(("127.0.0.1", ports[0])).unwrap();
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    fs::create_dir(owner.join("front-handoff.json")).unwrap();
    let output = run_with_timeout(
        env!("CARGO_BIN_EXE_rccv3"),
        &state,
        &config,
        "restart",
        2000,
    );
    assert!(!output.status.success(), "handoff must reject");
    for port in ports {
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
    }
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    let cache: Value = serde_json::from_slice(&fs::read(owner.join("pid.cache")).unwrap()).unwrap();
    assert_eq!(cache["pid"].as_u64().unwrap(), u64::from(process.pid));
}

#[test]
fn p0_restart_actual_second_handoff_write_failure_cleans_attempt_only() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = P0Provider::start();
    let config = write_config_with_provider(&root, ports, true, true, Some(provider.port));
    let process = p0_start(&root, &state, &config);
    let owner = single_instance_dir(&state);
    let original = fs::read(owner.join("instance.json")).unwrap();
    let mut connection = TcpStream::connect(("127.0.0.1", ports[0])).unwrap();
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    let blocker = owner.join(format!("provider-handoff.tmp-{}", process.pid));
    fs::create_dir(&blocker).unwrap();
    let output = run_with_timeout(
        env!("CARGO_BIN_EXE_rccv3"),
        &state,
        &config,
        "restart",
        5000,
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("original owner retained"));
    assert!(!owner.join("front-handoff.json").exists());
    assert!(!owner.join("provider-handoff.json").exists());
    assert!(!owner.join("exec-restart-declaration.json").exists());
    assert_eq!(fs::read(owner.join("instance.json")).unwrap(), original);
    assert!(blocker.is_dir());
    p0_responses_on_connection(&mut connection, ports[0], root.path());
    fs::remove_dir(&blocker).unwrap();
    let output = run_with_timeout(
        env!("CARGO_BIN_EXE_rccv3"),
        &state,
        &config,
        "restart",
        5000,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn lifecycle_test_guard() -> MutexGuard<'static, ()> {
    MANAGED_LIFECYCLE_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wait_for_hooksd_marker(instance_dir: &Path, marker: &Path, label: &str) {
    let deadline = Instant::now() + HOOKS_MARKER_TIMEOUT;
    while !marker.exists() {
        assert!(
            Instant::now() < deadline,
            "{label}; status={}; pid_record={}; stderr={}",
            fs::read_to_string(instance_dir.join("status.json")).unwrap_or_default(),
            instance_dir.join("hooks-sidecar.pid").exists(),
            fs::read_to_string(instance_dir.join("hooks-sidecar.stderr.log")).unwrap_or_default()
        );
        sleep(Duration::from_millis(10));
    }
}

fn managed_test_temp_dir(state_root: &Path) -> PathBuf {
    // Private per-test temp root derived from this test's state root so managed
    // control sockets never collide across tests. Keep the leaf name short so
    // `sockaddr_un.sun_path` stays within the macOS 104-byte limit.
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
entry_protocols = ["responses", "anthropic", "gemini", "openai_chat", "openai_images"]
hook_set_id = "hub_v1.default"
entry_protocol_bindings = [
  { entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" },
  { entry_protocol = "anthropic", endpoint_patterns = ["/v1/messages"], execution_mode = "relay", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Anthropic Messages endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_anthropic_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs" },
  { entry_protocol = "openai_chat", endpoint_patterns = ["/v1/chat/completions"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Chat endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_openai_chat_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" },
  { entry_protocol = "gemini", endpoint_patterns = ["/v1beta/models/:model/generateContent"], execution_mode = "relay", protocol_profile_owner = "v3.gemini_relay_runtime_integration", implemented = true, forbidden_reentry_behavior = "Gemini endpoint must not fall through to pending or direct runtime.", runtime_owner_symbol = "execute_v3_gemini_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs" },
  { entry_protocol = "openai_images", endpoint_patterns = ["/v1/images/generations", "/v1/images/edits"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Images endpoint must enter its Direct runtime owner and must not enter Chat Process, Relay, or pending runtime.", runtime_owner_symbol = "execute_v3_openai_images_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" },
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

// The pinned previous release requires `allowed_invocation_sources`, while the
// current build closes the list to client/refill/dry_run. The same value set is
// what the current compiler accepts, so the shared fixture stays one-source and
// both sides load it without a second copy.
const HUB_V1_TEST_SERVER_EXECUTION: &str = r#"
[servers.a.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "dry_run"]
allowed_transports = ["json", "sse"]

[servers.b.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "dry_run"]
allowed_transports = ["json", "sse"]
"#;

#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;
use test_ports::free_port;

fn state_root_diagnostics(state_root: &Path) -> String {
    let instances_root = state_root.join("instances");
    let Ok(entries) = fs::read_dir(&instances_root) else {
        return format!("instances_root={}", instances_root.display());
    };
    let mut diagnostics = String::new();
    for entry in entries.flatten() {
        let instance_dir = entry.path();
        if !instance_dir.is_dir() {
            continue;
        }
        for file_name in [
            "status.json",
            "server.log",
            "hooks-sidecar.stderr.log",
            "hooks-sidecar.pid",
        ] {
            let path = instance_dir.join(file_name);
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            diagnostics.push_str(&format!(
                "\n--- {} ---\n{}",
                path.display(),
                String::from_utf8_lossy(&bytes)
            ));
        }
    }
    diagnostics
}

fn write_config(root: &TempDir, ports: [u16; 2]) -> PathBuf {
    write_config_with_snapshots(root, ports, true)
}

fn write_config_with_snapshots(root: &TempDir, ports: [u16; 2], snapshots: bool) -> PathBuf {
    write_config_with_debug(root, ports, snapshots, true)
}

fn write_config_with_debug(
    root: &TempDir,
    ports: [u16; 2],
    snapshots: bool,
    log_console: bool,
) -> PathBuf {
    write_config_with_provider(root, ports, snapshots, log_console, None)
}

fn write_config_with_provider(
    root: &TempDir,
    ports: [u16; 2],
    snapshots: bool,
    log_console: bool,
    provider_port: Option<u16>,
) -> PathBuf {
    let path = root.path().join("config.v3.toml");
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let port_a = ports[0];
    let port_b = ports[1];
    let snapshots = if snapshots { "true" } else { "false" };
    let log_console = if log_console { "true" } else { "false" };
    let dry_run = provider_port.is_none();
    let provider_port = provider_port.unwrap_or(9);
    fs::write(
        &path,
        format!(
            r#"version = 3
{hub_v1_declaration}
[features]
responses_direct = true
[debug]
log_console = {log_console}
snapshots = {snapshots}
dry_run = {dry_run}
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
{hub_v1_server_execution}
[providers.test]
type = "responses"
base_url = "http://127.0.0.1:{provider_port}/v1"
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

fn write_config_with_server_b_enabled(
    root: &TempDir,
    filename: &str,
    ports: [u16; 2],
    server_b_enabled: bool,
) -> PathBuf {
    let path = root.path().join(filename);
    let hub_v1_declaration = HUB_V1_TEST_DECLARATION;
    let hub_v1_server_execution = HUB_V1_TEST_SERVER_EXECUTION;
    let port_a = ports[0];
    let port_b = ports[1];
    let server_b_enabled = if server_b_enabled { "true" } else { "false" };
    fs::write(
        &path,
        format!(
            r#"version = 3
{hub_v1_declaration}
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
enabled = {server_b_enabled}
bind = "127.0.0.1"
port = {port_b}
routing_group = "default"
endpoints = ["responses", "anthropic", "gemini", "openai_chat"]
{hub_v1_server_execution}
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

fn run(binary: &str, state_root: &Path, config: &Path, command: &str) -> Output {
    run_with_pid(binary, state_root, config, command).1
}

fn run_with_pid(binary: &str, state_root: &Path, config: &Path, command: &str) -> (u32, Output) {
    let child = managed_test_command(binary, state_root)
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
        .spawn()
        .unwrap();
    let pid = child.id();
    let output = child.wait_with_output().unwrap();
    (pid, output)
}

fn run_with_hooks_record(
    binary: &str,
    state_root: &Path,
    config: &Path,
    command: &str,
    hooks_record: &Path,
) -> Output {
    run_with_hooks_record_args(binary, state_root, config, command, hooks_record, &[])
}

fn run_with_hooks_record_args(
    binary: &str,
    state_root: &Path,
    config: &Path,
    command: &str,
    hooks_record: &Path,
    extra_args: &[&str],
) -> Output {
    managed_test_command(binary, state_root)
        .args(["server", command, "--config"])
        .arg(config)
        .args(extra_args)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_HOOKS_INSTALL_RECORD", hooks_record)
        .output()
        .unwrap()
}

fn run_with_hooks_record_tmpdir(
    binary: &str,
    state_root: &Path,
    config: &Path,
    command: &str,
    hooks_record: &Path,
    tmp_dir: &Path,
) -> Output {
    run_with_hooks_record_tmpdir_args(
        binary,
        state_root,
        config,
        command,
        hooks_record,
        tmp_dir,
        &[],
    )
}

fn run_with_hooks_record_tmpdir_args(
    binary: &str,
    state_root: &Path,
    config: &Path,
    command: &str,
    hooks_record: &Path,
    tmp_dir: &Path,
    extra_args: &[&str],
) -> Output {
    managed_test_command(binary, state_root)
        .args(["server", command, "--config"])
        .arg(config)
        .args(extra_args)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_HOOKS_INSTALL_RECORD", hooks_record)
        .env("TMPDIR", tmp_dir)
        .env("TMP", tmp_dir)
        .env("TEMP", tmp_dir)
        .output()
        .unwrap()
}

fn run_with_timeout(
    binary: &str,
    state_root: &Path,
    config: &Path,
    command: &str,
    timeout_ms: u64,
) -> Output {
    managed_test_command(binary, state_root)
        .args(["server", command, "--config"])
        .arg(config)
        .arg("--timeout-ms")
        .arg(timeout_ms.to_string())
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .output()
        .unwrap()
}

fn run_top_level(binary: &str, state_root: &Path, config: &Path, command: &str) -> Output {
    managed_test_command(binary, state_root)
        .args([command, "--config"])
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

fn run_with_soft_nofile(
    binary: &str,
    state_root: &Path,
    config: &Path,
    command: &str,
    hooks_record: &Path,
    soft: u64,
) -> Output {
    let script =
        format!("ulimit -S -n {soft} || exit 125\nexec \"$0\" server {command} --config \"$1\"");
    managed_test_command("/bin/sh", state_root)
        .arg("-c")
        .arg(script)
        .arg(binary)
        .arg(config)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_HOOKS_INSTALL_RECORD", hooks_record)
        .output()
        .unwrap()
}

fn kill_explicit_pid(pid: u64) {
    let result = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    assert_eq!(
        result,
        0,
        "explicit test PID {pid} must accept SIGKILL: {}",
        std::io::Error::last_os_error()
    );
}

fn wait_for_explicit_pid_exit(pid: u64, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return true;
        }
        sleep(Duration::from_millis(50));
    }
    false
}

fn wait_for_child_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        sleep(Duration::from_millis(50));
    }
    false
}

struct CapturedChild {
    child: Option<Child>,
    stdout: Option<JoinHandle<Vec<u8>>>,
    stderr: Option<JoinHandle<Vec<u8>>>,
    files: Option<[PathBuf; 2]>,
}

impl CapturedChild {
    fn new(mut child: Child) -> Self {
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        Self {
            child: Some(child),
            files: None,
            stdout: Some(thread::spawn(move || {
                let mut bytes = Vec::new();
                stdout.read_to_end(&mut bytes).unwrap();
                bytes
            })),
            stderr: Some(thread::spawn(move || {
                let mut bytes = Vec::new();
                stderr.read_to_end(&mut bytes).unwrap();
                bytes
            })),
        }
    }

    fn finish(mut self) -> Output {
        let status = self.child.as_mut().unwrap().wait().unwrap();
        let [stdout, stderr] = if let Some(files) = self.files.take() {
            files.map(|path| fs::read(path).unwrap())
        } else {
            [
                self.stdout.take().unwrap().join().unwrap(),
                self.stderr.take().unwrap().join().unwrap(),
            ]
        };
        self.child.take();
        Output {
            status,
            stdout,
            stderr,
        }
    }
}

impl Drop for CapturedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(stdout) = self.stdout.take() {
            let _ = stdout.join();
        }
        if let Some(stderr) = self.stderr.take() {
            let _ = stderr.join();
        }
    }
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

#[test]
fn inactive_recovery_requests_do_not_block_sigint_exit() {
    struct OwnedServer(Child);
    impl Drop for OwnedServer {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let ports = [free_port(), free_port()];
    let config = write_config_with_debug(&root, ports, false, false);
    let source = fs::read_to_string(&config).unwrap();
    let minute = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 60)
        % 1440;
    let minute_text = |minute: u64| format!("{:02}:{:02}", minute / 60, minute % 60);
    let availability = format!(
        "[providers.test.models.test.availability]\ntimezone = \"UTC\"\nperiods = [{{ start = \"{}\", end = \"{}\" }}]\n[route_groups.default.pools.default]",
        minute_text((minute + 3) % 1440), minute_text((minute + 4) % 1440)
    );
    let marker = "[route_groups.default.pools.default]";
    assert_eq!(source.matches(marker).count(), 1);
    fs::write(&config, source.replacen(marker, &availability, 1)).unwrap();
    let mut server = OwnedServer(
        managed_test_command(env!("CARGO_BIN_EXE_rccv3"), &state_root)
            .args(["start", "--foreground", "--config"])
            .arg(&config)
            .env("HOME", &home)
            .env("ROUTECODEX_V3_STATE_DIR", &state_root)
            .env(
                "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
                request_counter_file(&state_root),
            )
            .env(
                "ROUTECODEX_V3_ADMIN_BIND",
                format!("127.0.0.1:{}", free_port()),
            )
            .env("V3_MANAGED_TEST_KEY", SECRET)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for port in ports {
        wait_port(port, true);
    }
    let body = r#"{"model":"client-test","input":"wait","stream":true}"#;
    let request = format!("POST /v1/responses HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
    let mut clients = Vec::new();
    for _ in 0..16 {
        let mut client = TcpStream::connect(("127.0.0.1", ports[0])).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        clients.push(client);
    }
    sleep(Duration::from_millis(300));
    let pid = server.0.id();
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) }, 0);
    let exited = wait_for_child_exit(&mut server.0, Duration::from_secs(5));
    if !exited {
        server.0.kill().unwrap();
        let _ = server.0.wait();
    }
    assert!(
        exited,
        "test-owned foreground RCC must exit after SIGINT while requests wait"
    );
    drop(clients);
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn temporary_config_managed_child_exits_after_config_removal() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let temp_config_dir = tempfile::Builder::new()
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let ports = [free_port(), free_port()];
    let config = write_config_with_debug(&root, ports, true, false);
    let temp_config = temp_config_dir.path().join("config.v3.toml");
    fs::copy(&config, &temp_config).unwrap();
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = managed_test_command(binary, &state_root)
        .args(["server", "start", "--config"])
        .arg(&temp_config)
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(&state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("TMPDIR", temp_config_dir.path())
        .env("TMP", temp_config_dir.path())
        .env("TEMP", temp_config_dir.path())
        .output()
        .unwrap();
    assert!(
        start.status.success(),
        "{}{}",
        String::from_utf8_lossy(&start.stderr),
        state_root_diagnostics(&state_root)
    );
    for port in ports {
        wait_port(port, true);
    }
    let instance_dir = single_instance_dir(&state_root);
    let pid_cache: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    let managed_pid = pid_cache["pid"].as_u64().unwrap();

    fs::remove_file(&temp_config).unwrap();

    assert!(
        wait_for_explicit_pid_exit(managed_pid, Duration::from_secs(10)),
        "managed child PID {managed_pid} must exit after its temporary config is removed"
    );
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn temporary_config_foreground_start_exits_after_config_removal() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let temp_config_dir = tempfile::Builder::new()
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let ports = [free_port(), free_port()];
    let config = write_config_with_debug(&root, ports, true, false);
    let temp_config = temp_config_dir.path().join("config.v3.toml");
    fs::copy(&config, &temp_config).unwrap();
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let mut start = managed_test_command(binary, &state_root)
        .args(["start", "--foreground", "--config"])
        .arg(&temp_config)
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(&state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("TMPDIR", temp_config_dir.path())
        .env("TMP", temp_config_dir.path())
        .env("TEMP", temp_config_dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    for port in ports {
        wait_port(port, true);
    }

    fs::remove_file(&temp_config).unwrap();

    if !wait_for_child_exit(&mut start, Duration::from_secs(10)) {
        let pid = start.id();
        let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        let _ = start.wait_with_output();
        panic!(
            "foreground managed child PID {pid} must exit after its temporary config is removed"
        );
    }
    for port in ports {
        wait_port(port, false);
    }
    let output = start.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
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

fn top_level_status_json(binary: &str, state_root: &Path, config: &Path) -> Value {
    let status = run_status_json_top_level(binary, state_root, config);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    serde_json::from_slice(&status.stdout).unwrap_or_else(|error| {
        panic!(
            "top-level status --json must print one JSON record: {error}: {}",
            String::from_utf8_lossy(&status.stdout)
        )
    })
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

fn run_status_json_top_level(binary: &str, state_root: &Path, config: &Path) -> Output {
    managed_test_command(binary, state_root)
        .args(["status", "--json", "--config"])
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

fn spawn_top_level_start(binary: &str, state_root: &Path, config: &Path) -> Child {
    spawn_top_level_start_with_stdout(binary, state_root, config, Stdio::piped())
}

fn spawn_top_level_start_with_stdout(
    binary: &str,
    state_root: &Path,
    config: &Path,
    stdout: Stdio,
) -> Child {
    managed_test_command(binary, state_root)
        .args(["start", "--foreground", "--config"])
        .arg(config)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("ROUTECODEX_FORCE_LOG_COLOR", "1")
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn spawn_top_level_start_with_args_and_home(
    binary: &str,
    state_root: &Path,
    config: &Path,
    extra_args: &[&str],
    home: &Path,
) -> Child {
    let mut command = managed_test_command(binary, state_root);
    command
        .args(["start", "--foreground", "--config"])
        .arg(config);
    command.args(extra_args);
    command
        .env("HOME", home)
        .env("ROUTECODEX_V3_STATE_DIR", state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn request_counter_file(state_root: &Path) -> PathBuf {
    state_root.join("request-id-counter.json")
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

fn send_responses_dry_run_request(port: u16, session_id: &str, workdir: &Path) {
    let body = format!(
        r#"{{"model":"test","input":"console probe","stream":false,"client_metadata":{{"session_id":"{session_id}","thread_id":"thread-{session_id}"}}}}"#
    );
    let request = format!(
        "POST /v1/responses HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nx-routecodex-dry-run: provider-request\r\nx-routecodex-workdir: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        workdir.display(),
        body.len(),
        body
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "dry-run response must succeed, got:\n{response}"
    );
}

fn send_invalid_json_request(port: u16) {
    let body = r#"{"model":"test","input":"broken""#;
    let request = format!(
        "POST /v1/responses HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut response = String::new();
    let received = stream.read_to_string(&mut response);
    assert!(
        received.is_ok()
            || received
                .as_ref()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionReset),
        "invalid JSON must reach a terminal transport outcome: {received:?}"
    );
    assert!(
        response.is_empty(),
        "invalid JSON must not receive an error response, got:\n{response}"
    );
}

fn send_path_not_found_request(port: u16) {
    let request = format!(
        "GET /not-registered HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut response = String::new();
    let received = stream.read_to_string(&mut response);
    assert!(
        received.is_ok()
            || received
                .as_ref()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionReset),
        "unknown path must reach a terminal transport outcome: {received:?}"
    );
    assert!(
        response.is_empty(),
        "unknown path must not receive an error response, got:\n{response}"
    );
}

fn leading_ansi_color(line: &str) -> Option<String> {
    if !line.starts_with("\u{1b}[") {
        return None;
    }
    let end = line.find('m')?;
    Some(line[..=end].to_string())
}

fn strip_ansi(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
        } else {
            output.push(character);
        }
    }
    output
}

fn request_id_from_line(line: &str) -> Option<String> {
    let plain = strip_ansi(line);
    let marker = "req=";
    let start = plain.find(marker)? + marker.len();
    let rest = &plain[start..];
    let end = rest.find(' ')?;
    Some(rest[..end].to_string())
}

fn request_counter_suffix_from_line(line: &str) -> Option<(u64, u64)> {
    let request_id = request_id_from_line(line)?;
    let mut parts = request_id.rsplit('-');
    let daily = parts.next()?.parse::<u64>().ok()?;
    let total = parts.next()?.parse::<u64>().ok()?;
    Some((total, daily))
}

fn http_get_json(port: u16, path: &str) -> Value {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
            .get(format!("http://127.0.0.1:{port}{path}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    })
}

fn pid_live(pid: u32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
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

fn spawn_sigterm_resistant_multi_listener(ports: [u16; 2]) -> Child {
    let script = format!(
        r#"
const net = require('net');
process.on('SIGTERM', () => {{}});
for (const port of [{}, {}]) {{
  net.createServer((socket) => socket.end()).listen({{ host: '127.0.0.1', port }});
}}
setInterval(() => {{}}, 1000);
"#,
        ports[0], ports[1]
    );
    let child = Command::new("node")
        .args(["-e", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_port(ports[0], true);
    wait_port(ports[1], true);
    child
}

fn spawn_sigterm_resistant_listener(port: u16) -> Child {
    let script = format!(
        r#"
const net = require('net');
process.on('SIGTERM', () => {{}});
net.createServer((socket) => socket.end()).listen({{ host: '127.0.0.1', port: {} }});
setInterval(() => {{}}, 1000);
"#,
        port
    );
    let child = Command::new("node")
        .args(["-e", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_port(port, true);
    child
}

fn single_instance_dir(state_root: &Path) -> PathBuf {
    let entries = fs::read_dir(state_root.join("instances"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 1);
    entries[0].clone()
}

fn wait_status_file_state(instance_dir: &Path, expected: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(bytes) = fs::read(instance_dir.join("status.json")) {
            let status: Value = serde_json::from_slice(&bytes).unwrap();
            if status["state"] == expected {
                return status;
            }
        }
        assert!(
            Instant::now() < deadline,
            "managed status did not reach {expected}"
        );
        sleep(Duration::from_millis(50));
    }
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

fn copy_release_binary(source: &str, release_root: &Path) -> PathBuf {
    let binary = release_root.join("bin").join("rccv3");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::copy(source, &binary).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    binary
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
fn status_public_entry_reports_running_stopped_failed_and_machine_json() {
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
    for port in ports {
        wait_port(port, true);
    }

    let human_running = run_top_level(binary, &state_root, &config, "status");
    assert!(
        human_running.status.success(),
        "{}",
        String::from_utf8_lossy(&human_running.stderr)
    );
    let human_running_stdout = String::from_utf8_lossy(&human_running.stdout);
    assert_eq!(
        human_running_stdout
            .matches("[RouteCodexV3] Status state=")
            .count(),
        1,
        "{human_running_stdout}"
    );
    assert!(
        human_running_stdout.contains("[RouteCodexV3] Status state=running instance="),
        "{human_running_stdout}"
    );
    assert!(
        human_running_stdout.contains(&format!("a enabled=true address=127.0.0.1:{}", ports[0])),
        "{human_running_stdout}"
    );
    assert!(
        human_running_stdout
            .lines()
            .all(|line| !line.trim_start().starts_with('{')),
        "default status must not print a machine record:\n{human_running_stdout}"
    );

    let machine_running_output = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        machine_running_output.status.success(),
        "{}",
        String::from_utf8_lossy(&machine_running_output.stderr)
    );
    let machine_running_stdout = String::from_utf8_lossy(&machine_running_output.stdout);
    assert!(
        !machine_running_stdout.contains("enabled="),
        "{machine_running_stdout}"
    );
    let machine_running: Value = serde_json::from_slice(&machine_running_output.stdout).unwrap();
    for field in [
        "schema_version",
        "instance_id",
        "state",
        "updated_at_epoch_ms",
        "detail",
    ] {
        assert!(
            machine_running.get(field).is_some(),
            "machine status dropped {field}: {machine_running}"
        );
    }
    assert_eq!(machine_running["state"], "running");

    let stop = run(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_stop_stdout(&stop, "server stop");
    for port in ports {
        wait_port(port, false);
    }

    let human_stopped = run_top_level(binary, &state_root, &config, "status");
    assert!(
        human_stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&human_stopped.stderr)
    );
    let human_stopped_stdout = String::from_utf8_lossy(&human_stopped.stdout);
    assert_eq!(
        human_stopped_stdout
            .matches("[RouteCodexV3] Status state=")
            .count(),
        1,
        "{human_stopped_stdout}"
    );
    assert!(
        human_stopped_stdout.contains("[RouteCodexV3] Status state=stopped instance=")
            && human_stopped_stdout.contains(
                "impact=enabled listeners refuse client requests until the service is started"
            ),
        "{human_stopped_stdout}"
    );

    let machine_stopped_output = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        machine_stopped_output.status.success(),
        "{}",
        String::from_utf8_lossy(&machine_stopped_output.stderr)
    );
    let machine_stopped: Value = serde_json::from_slice(&machine_stopped_output.stdout).unwrap();
    assert_eq!(machine_stopped["state"], "stopped");

    let instance_dir = single_instance_dir(&state_root);
    let stopped_record = wait_status_file_state(&instance_dir, "stopped");
    let failed_record = serde_json::json!({
        "schema_version": stopped_record["schema_version"].clone(),
        "instance_id": stopped_record["instance_id"].clone(),
        "state": "failed",
        "updated_at_epoch_ms": stopped_record["updated_at_epoch_ms"].clone(),
        "detail": "isolated public-entry failed state",
    });
    fs::write(
        instance_dir.join("status.json"),
        serde_json::to_vec(&failed_record).unwrap(),
    )
    .unwrap();

    let human_failed = run_top_level(binary, &state_root, &config, "status");
    assert!(
        human_failed.status.success(),
        "{}",
        String::from_utf8_lossy(&human_failed.stderr)
    );
    let human_failed_stdout = String::from_utf8_lossy(&human_failed.stdout);
    assert!(
        human_failed_stdout.contains("[RouteCodexV3] Status state=failed instance=")
            && human_failed_stdout.contains(
                "impact=enabled listeners refuse client requests because the service failed"
            )
            && human_failed_stdout.contains(" detail=isolated public-entry failed state"),
        "{human_failed_stdout}"
    );

    let machine_failed_output = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        machine_failed_output.status.success(),
        "{}",
        String::from_utf8_lossy(&machine_failed_output.stderr)
    );
    let machine_failed: Value = serde_json::from_slice(&machine_failed_output.stdout).unwrap();
    assert_eq!(machine_failed["state"], "failed");
    assert_eq!(
        machine_failed["detail"],
        "isolated public-entry failed state"
    );
}

#[test]
fn managed_child_applies_configured_fd_limit_before_hooks_sidecar() {
    assert_managed_child_observes_configured_fd_limit(512, 4096);
}

#[test]
fn managed_child_lowers_inherited_fd_limit_to_configured_value() {
    assert_managed_child_observes_configured_fd_limit(8192, 4096);
}

fn assert_managed_child_observes_configured_fd_limit(inherited_soft: u64, configured: u64) {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let mut config_text = fs::read_to_string(&config).unwrap();
    config_text.push_str(&format!("\n[runtime]\nfd_limit = {configured}\n"));
    fs::write(&config, config_text).unwrap();

    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let observed_limit = hooks_root.join("fd-limit.txt");
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::create_dir_all(&bin_directory).unwrap();
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nulimit -n > '{}'\nprintf '%s\\n' '{{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            observed_limit.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "hooks_runtime": "internal_hooksd",
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_soft_nofile(
        binary,
        &state_root,
        &config,
        "start",
        &record_path,
        inherited_soft,
    );
    assert!(
        start.status.success(),
        "{}{}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    assert_eq!(
        top_level_status_json(binary, &state_root, &config)["state"],
        "running"
    );
    let deadline = Instant::now() + HOOKS_MARKER_TIMEOUT;
    while !observed_limit.exists() {
        assert!(
            Instant::now() < deadline,
            "hooks sidecar did not record the inherited fd limit"
        );
        sleep(Duration::from_millis(10));
    }
    let observed: u64 = fs::read_to_string(&observed_limit)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        observed, configured,
        "managed child must apply [runtime] fd_limit before launching the hooks sidecar"
    );

    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}{}",
        String::from_utf8_lossy(&stop.stdout),
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn failed_hooks_sidecar_does_not_block_managed_start_or_live_status() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let daemon_config = hooks_root.join("hooksd.json");
    let supervisor_wrapper = hooks_root.join("supervisor-wrapper");
    let record_path = hooks_root.join("install.json");
    fs::create_dir_all(&bin_directory).unwrap();
    fs::write(bin_directory.join("rccv3-codexapp"), "").unwrap();
    fs::write(&daemon_config, "{}").unwrap();
    fs::write(&supervisor_wrapper, "#!/bin/sh\nexit 17\n").unwrap();
    fs::set_permissions(&supervisor_wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "hooks_runtime": "legacy_supervisor",
            "supervisor_wrapper": supervisor_wrapper,
            "daemon_config": daemon_config,
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record(binary, &state_root, &config, "start", &record_path);
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    let status = run_with_hooks_record_args(
        binary,
        &state_root,
        &config,
        "status",
        &record_path,
        &["--json"],
    );
    assert!(status.status.success());
    let status_json: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_json["state"], "running");
    let instance_dir = single_instance_dir(&state_root);
    // Startup can report Running while the optional 15-second readiness
    // window and identity-scoped cleanup are still pending.
    let deadline = Instant::now() + HOOKS_MARKER_TIMEOUT;
    loop {
        let detail = wait_status_file_state(&instance_dir, "running")
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if detail.contains("hooks sidecar unavailable:")
            && detail.contains("hooks_unavailable:crashed")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "hooks failure detail was not published: {detail}"
        );
        sleep(Duration::from_millis(50));
    }
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    for port in ports {
        wait_port(port, true);
    }

    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn default_install_record_uses_internal_hooksd_from_cli_lifecycle() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let legacy_wrapper = hooks_root.join("supervisor-wrapper");
    let hooksd_started = hooks_root.join("hooksd-started");
    let legacy_started = hooks_root.join("legacy-started");
    fs::create_dir_all(&bin_directory).unwrap();
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nprintf '%s\\n' '{{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            hooksd_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &legacy_wrapper,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nprintf '%s\\n' '{{\"protocol\":\"routecodex-hooks-supervisor/v1\",\"ready\":true}}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            legacy_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&legacy_wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "supervisor_wrapper": legacy_wrapper,
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record(binary, &state_root, &config, "start", &record_path);
    assert!(
        start.status.success(),
        "{}{}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
    }
    let status = run_with_hooks_record_args(
        binary,
        &state_root,
        &config,
        "status",
        &record_path,
        &["--json"],
    );
    assert!(status.status.success());
    let status_json: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_json["state"], "running");
    let instance_dir = single_instance_dir(&state_root);
    wait_for_hooksd_marker(
        &instance_dir,
        &hooksd_started,
        "default install record did not launch rccv3-hooksd",
    );
    assert!(
        !legacy_started.exists(),
        "default install record must not launch legacy supervisor wrapper"
    );

    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn invalid_hooks_runtime_type_keeps_managed_cli_running_without_sidecar() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let hooksd_started = hooks_root.join("hooksd-started");
    let legacy_started = hooks_root.join("legacy-started");
    fs::create_dir_all(&bin_directory).unwrap();
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\n",
            hooksd_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    let legacy_wrapper = hooks_root.join("supervisor-wrapper");
    fs::write(
        &legacy_wrapper,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\n",
            legacy_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&legacy_wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "hooks_runtime": 42,
            "supervisor_wrapper": legacy_wrapper,
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record(binary, &state_root, &config, "start", &record_path);
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
    }
    let status = run_with_hooks_record_args(
        binary,
        &state_root,
        &config,
        "status",
        &record_path,
        &["--json"],
    );
    assert!(status.status.success());
    let status_json: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_json["state"], "running");
    assert!(status_json["detail"]
        .as_str()
        .unwrap_or_default()
        .contains("hooks_unavailable:"));
    assert!(
        !hooksd_started.exists(),
        "invalid mode must not launch internal hooksd"
    );
    assert!(
        !legacy_started.exists(),
        "invalid mode must not launch legacy supervisor"
    );

    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn internal_hooksd_crash_after_readiness_keeps_managed_runtime_healthy() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let hooksd_started = hooks_root.join("hooksd-started");
    fs::create_dir_all(&bin_directory).unwrap();
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nprintf '%s\\n' '{{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}}'\nsleep 0.2\nexit 17\n",
            hooksd_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record(binary, &state_root, &config, "start", &record_path);
    assert!(
        start.status.success(),
        "{}{}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
        let health = http_get_json(port, "/health");
        assert_eq!(health["status"], "ok");
    }
    let instance_dir = single_instance_dir(&state_root);
    wait_for_hooksd_marker(
        &instance_dir,
        &hooksd_started,
        "ready hooksd did not start before crash",
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let detail = wait_status_file_state(&instance_dir, "running")
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if detail.contains("hooks_unavailable:crashed")
            && (detail.contains("exited after readiness")
                || detail.contains("control socket became unavailable"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "ready hooksd crash was not published as unavailable running status: {detail}"
        );
        sleep(Duration::from_millis(50));
    }
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(!instance_dir.join("hooks-sidecar.pid").exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
    for port in ports {
        let health = http_get_json(port, "/health");
        assert_eq!(health["status"], "ok");
    }

    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn slow_hooks_sidecar_does_not_block_managed_stop() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let hooksd_started = hooks_root.join("hooksd-started");
    fs::create_dir_all(&bin_directory).unwrap();
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            hooksd_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record(binary, &state_root, &config, "start", &record_path);
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }
    let instance_dir = single_instance_dir(&state_root);
    wait_for_hooksd_marker(
        &instance_dir,
        &hooksd_started,
        "slow hooksd did not start before stop",
    );

    let stop_started = Instant::now();
    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert!(
        stop_started.elapsed() < Duration::from_secs(5),
        "stop waited for hooks readiness timeout: {:?}",
        stop_started.elapsed()
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
    assert!(!instance_dir.join("hooks-sidecar.pid").exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
}

#[test]
fn slow_hooks_sidecar_does_not_block_managed_restart() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let hooksd_started = hooks_root.join("hooksd-started");
    fs::create_dir_all(&bin_directory).unwrap();
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            hooksd_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": hooks_root,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record(binary, &state_root, &config, "start", &record_path);
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }
    let instance_dir = single_instance_dir(&state_root);
    wait_for_hooksd_marker(
        &instance_dir,
        &hooksd_started,
        "slow hooksd did not start before restart",
    );

    let restart_started = Instant::now();
    let restart = run_with_hooks_record(binary, &state_root, &config, "restart", &record_path);
    assert!(
        restart.status.success(),
        "{}",
        String::from_utf8_lossy(&restart.stderr)
    );
    assert!(
        restart_started.elapsed() < Duration::from_secs(5),
        "restart waited for hooks readiness timeout: {:?}",
        restart_started.elapsed()
    );
    assert_eq!(last_json(&restart)["state"], "running");
    for port in ports {
        wait_port(port, true);
    }

    let stop = run_with_hooks_record(binary, &state_root, &config, "stop", &record_path);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    assert!(!instance_dir.join("hooks-sidecar.pid").exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
}

#[test]
fn malformed_control_json_does_not_stop_managed_runtime_or_escape_hooks_cleanup() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let hooks_root = root.path().join("hooks");
    let bin_directory = hooks_root.join("bin");
    let record_path = hooks_root.join("install.json");
    let hooksd_started = hooks_root.join("hooksd-started");
    let managed_tmp = tempfile::Builder::new()
        .tempdir_in(std::path::Path::new("/tmp"))
        .unwrap();
    fs::create_dir_all(&bin_directory).unwrap();
    let hooksd = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd,
        format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nprintf '%s\\n' '{{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            hooksd_started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hooksd, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "install_root": hooks_root,
            "bin_directory": bin_directory,
        })
        .to_string(),
    )
    .unwrap();

    let start = run_with_hooks_record_tmpdir(
        binary,
        &state_root,
        &config,
        "start",
        &record_path,
        managed_tmp.path(),
    );
    assert!(
        start.status.success(),
        "{}{}",
        String::from_utf8_lossy(&start.stderr),
        state_root_diagnostics(&state_root)
    );
    for port in ports {
        wait_port(port, true);
    }
    let instance_dir = single_instance_dir(&state_root);
    wait_for_hooksd_marker(
        &instance_dir,
        &hooksd_started,
        "malformed-json test hooksd did not start",
    );

    let control: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("control.json")).unwrap()).unwrap();
    let socket_path = PathBuf::from(control["socket_path"].as_str().unwrap());
    let mut stream = UnixStream::connect(socket_path).unwrap();
    stream.write_all(b"{not-json}\n").unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut response = String::new();
    BufReader::new(&mut stream)
        .read_line(&mut response)
        .unwrap();
    let rejection: Value = serde_json::from_str(response.trim()).unwrap();
    assert_eq!(rejection["accepted"], false);
    assert_eq!(rejection["state"], "running");
    assert!(rejection["message"]
        .as_str()
        .unwrap()
        .contains("invalid control request JSON"));

    let status = run_with_hooks_record_tmpdir_args(
        binary,
        &state_root,
        &config,
        "status",
        &record_path,
        managed_tmp.path(),
        &["--json"],
    );
    assert!(status.status.success());
    let status_record: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_record["state"], "running");
    assert!(hooksd_started.exists());
    for port in ports {
        wait_port(port, true);
    }

    let stop = run_with_hooks_record_tmpdir(
        binary,
        &state_root,
        &config,
        "stop",
        &record_path,
        managed_tmp.path(),
    );
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
    assert!(!instance_dir.join("hooks-sidecar.pid").exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
}

#[test]
fn top_level_start_status_restart_stop_match_legacy_cli_shape() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config_with_debug(&root, ports, true, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = CapturedChild::new(spawn_top_level_start(binary, &state_root, &config));
    for port in ports {
        wait_port(port, true);
    }
    let started = top_level_status_json(binary, &state_root, &config);
    assert_eq!(started["state"], "running");
    let vr_status = http_get_json(ports[0], "/_routecodex/diagnostics/virtual-router/status");
    assert_eq!(vr_status["ok"], true);
    assert_eq!(vr_status["serverId"], "a");
    assert_eq!(vr_status["localPort"], ports[0]);
    assert_eq!(vr_status["routingPolicyGroup"], "default");
    assert_eq!(
        vr_status["virtualRouter"]["routes"]["default"]["pools"][0]["poolId"],
        "default"
    );
    send_responses_dry_run_request(ports[0], "console-alpha", root.path());
    send_responses_dry_run_request(ports[0], "console-beta", root.path());
    send_invalid_json_request(ports[0]);
    send_path_not_found_request(ports[0]);

    let status = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status_record: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_record["state"], "running");

    let restart = run_top_level(binary, &state_root, &config, "restart");
    assert!(
        restart.status.success(),
        "{}",
        String::from_utf8_lossy(&restart.stderr)
    );
    assert_eq!(last_json(&restart)["instance_id"], started["instance_id"]);
    let restart_stdout = String::from_utf8_lossy(&restart.stdout);
    assert!(
        restart_stdout.contains("[RouteCodexV3] rccv3 restart version=")
            && restart_stdout.contains(" crate=")
            && restart_stdout.contains(" binary=")
            && restart_stdout.contains(" config="),
        "top-level restart must print the initiating lifecycle command with version/binary/config evidence, got:\n{restart_stdout}"
    );
    assert!(
        restart_stdout.contains("[RouteCodexV3] Restart target resolved instance=")
            && restart_stdout.contains(" control_instance=")
            && restart_stdout.contains(" listeners=")
            && restart_stdout.contains(&format!("127.0.0.1:{}", ports[0]))
            && restart_stdout.contains(&format!("127.0.0.1:{}", ports[1])),
        "top-level restart must print the resolved managed target and listener lifecycle before requesting restart, got:\n{restart_stdout}"
    );
    assert!(
        restart_stdout.contains("[RouteCodexV3] Restart control accepted state=starting")
            && restart_stdout.contains(" message="),
        "top-level restart must print the lifecycle control acceptance state, got:\n{restart_stdout}"
    );
    assert!(
        restart_stdout.contains("[RouteCodexV3] Restart status state=starting")
            && restart_stdout.contains("[RouteCodexV3] Restart status state=running"),
        "top-level restart must print observed lifecycle status transitions, got:\n{restart_stdout}"
    );
    assert!(
        restart_stdout.contains("[RouteCodexV3] Restart completed state=running")
            && restart_stdout.contains(" instance="),
        "top-level restart must print the accepted/completed lifecycle state before the status JSON, got:\n{restart_stdout}"
    );
    assert!(
        restart_stdout.contains("[RouteCodexV3] Server started version=")
            && restart_stdout.contains(" crate=")
            && restart_stdout.contains(" binary=")
            && restart_stdout.contains(&format!("127.0.0.1:{}", ports[0]))
            && restart_stdout.contains(&format!("127.0.0.1:{}", ports[1])),
        "top-level restart must make the restarted server lifecycle visible in the invoking console, got:\n{restart_stdout}"
    );
    for port in ports {
        wait_port(port, true);
    }
    send_responses_dry_run_request(ports[0], "console-after-restart", root.path());

    let stop = run_top_level(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
    let start_output = start.finish();
    assert!(
        start_output.status.success(),
        "{}",
        String::from_utf8_lossy(&start_output.stderr)
    );
    let start_stdout = String::from_utf8_lossy(&start_output.stdout);
    let start_stderr = String::from_utf8_lossy(&start_output.stderr);
    let plain_start_stdout = strip_ansi(&start_stdout);
    let plain_start_stderr = strip_ansi(&start_stderr);
    assert!(
        start_stdout.contains("[RouteCodexV3] rccv3 start version=")
            && start_stdout.contains(" crate=")
            && start_stdout.contains(" binary=")
            && start_stdout.contains(" config=")
            && start_stdout.contains(" snap="),
        "top-level start must print the exact rccv3 binary/config/snap version line before streaming server logs, got:\n{start_stdout}"
    );
    assert!(
        start_stdout.contains("[RouteCodexV3] Server started version=")
            && start_stdout.contains(" crate=")
            && start_stdout.contains(" binary=")
            && start_stdout.contains(" on "),
        "top-level start must stream standard human startup status with version/binary evidence even when config log_console=false, got:\n{start_stdout}"
    );
    assert!(
        start_stdout
            .matches("[RouteCodexV3] Server started version=")
            .count()
            >= 2,
        "top-level restart must exec in place and keep streaming startup console output to the original foreground session, got:\n{start_stdout}"
    );
    assert!(
        plain_start_stdout.contains("▶ [/v1/responses]")
            && plain_start_stdout.contains("req=")
            && plain_start_stdout.contains("event=started")
            && plain_start_stdout.contains("rawInputItems=1")
            && plain_start_stdout.contains("preparedInputItems=1")
            && start_stdout.contains("\u{1b}["),
        "top-level start must stream colorized old production request monitor output even when config log_console=false, got:\n{start_stdout}"
    );
    let started_lines = start_stdout
        .lines()
        .filter(|line| strip_ansi(line).contains("▶ [/v1/responses]"))
        .collect::<Vec<_>>();
    assert!(
        started_lines.len() >= 3,
        "top-level start must show every request start, got:\n{start_stdout}"
    );
    let request_counters = started_lines
        .iter()
        .take(2)
        .filter_map(|line| request_counter_suffix_from_line(line))
        .collect::<Vec<_>>();
    assert_eq!(
        request_counters,
        vec![(1, 1), (2, 2)],
        "visible request ids must use production total/daily suffix counters, got:\n{start_stdout}"
    );
    for line in started_lines.iter().take(2) {
        let request_id = request_id_from_line(line).unwrap();
        assert!(
            request_id.starts_with("openai-responses-router-test-")
                && !request_id.contains("-req-"),
            "request id must use production entry-provider-model timestamp shape, got {request_id}"
        );
        assert!(
            request_id.contains('T'),
            "request id must include production timestamp, got {request_id}"
        );
    }
    let invalid_error_id = start_stderr
        .lines()
        .find(|line| strip_ansi(line).contains("❌ [/v1/responses]"))
        .and_then(request_id_from_line)
        .expect("invalid JSON error line must include a request id");
    assert!(
        invalid_error_id.starts_with("openai-responses-router-unknown-")
            && invalid_error_id.ends_with("-3-3"),
        "pre-body errors must still allocate production-shaped total/daily request id, got stderr:\n{start_stderr}"
    );
    let unknown_path_error_id = start_stderr
        .lines()
        .find(|line| strip_ansi(line).contains("❌ [/not-registered]"))
        .and_then(request_id_from_line)
        .expect("unknown path error line must include a request id");
    assert!(
        unknown_path_error_id.starts_with("openai-chat-router-unknown-")
            && unknown_path_error_id.ends_with("-4-4")
            && !plain_start_stderr.contains("❌ [unknown]")
            && !plain_start_stderr.contains("request pre-request failed"),
        "404 errors must use endpoint path and continuous production-shaped request id, got stderr:\n{start_stderr}"
    );
    let first_color = leading_ansi_color(started_lines[0]).expect("first session must be colored");
    let second_color =
        leading_ansi_color(started_lines[1]).expect("second session must be colored");
    assert_ne!(
        first_color, second_color,
        "different client sessions must resolve to different foreground colors, got:\n{start_stdout}"
    );
    assert!(
        plain_start_stdout.contains("[virtual-router-hit]")
            && plain_start_stdout.contains("req=openai-responses-router-test-")
            && plain_start_stdout.contains("sessionID:console-alpha")
            && plain_start_stdout.contains("target=test[key].wire-test")
            && plain_start_stdout.contains("reason=provider-request-dry-run")
            && !plain_start_stdout.contains("🎯 [/v1/responses]"),
        "foreground monitor must use the V2 virtual-router-hit route/provider shape, got:\n{start_stdout}"
    );
    assert!(
        plain_start_stdout.contains("✅ [/v1/responses]")
            && plain_start_stdout.contains("status=200")
            && !plain_start_stdout.contains("providerStatus=200")
            && plain_start_stdout.contains("nodes=")
            && plain_start_stdout.contains("elapsedMs=")
            && plain_start_stdout.contains("finish_reason=")
            && !plain_start_stdout.contains("finishReason="),
        "foreground monitor must show V2 snake-case finish_reason without repeating providerStatus=200, got:\n{start_stdout}"
    );
    assert!(
        plain_start_stdout.contains("[usage]")
            && (plain_start_stdout.contains("usage_in=")
                || plain_start_stdout.contains("usage=unreported"))
            && plain_start_stdout.contains(&format!("{}:responses:sessionID:", ports[0]))
            && plain_start_stdout.contains("[provider-request-dry-run]")
            && plain_start_stdout.contains("[test.wire-test")
            && plain_start_stdout.contains("finish_reason=")
            && plain_start_stdout.contains("time_i=")
            && plain_start_stdout.contains("time_e=")
            && plain_start_stdout.contains("time_t=")
            && !plain_start_stdout.contains("finishReason="),
        "foreground monitor must show the V2 usage summary shape, got:\n{start_stdout}"
    );
    assert!(
        start_stderr.contains("\u{1b}[31m")
            && plain_start_stderr.contains("❌ [/v1/responses]")
            && plain_start_stderr.contains("error=V3E")
            && plain_start_stderr.contains("subcode=")
            && !plain_start_stderr.contains("request pre-request failed")
            && !plain_start_stderr.contains("errorChain="),
        "foreground errors must be red, compact, and use the continuous request id instead of pre-request, got stderr:\n{start_stderr}"
    );
    assert!(
        !start_stdout.contains("\"schema_version\":1,\"instance_id\"")
            && !start_stdout.contains("starting a on")
            && !start_stdout.contains("\"node_id\":\"V3ServerStartup01ListenerSetPreflight\""),
        "top-level start must not print CLI status JSON, raw debug JSON, or invented starting lines, got:\n{start_stdout}"
    );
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

#[test]
fn top_level_start_snap_forces_debug_snapshots() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let ports = [free_port(), free_port()];
    let config = write_config_with_snapshots(&root, ports, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start =
        spawn_top_level_start_with_args_and_home(binary, &state_root, &config, &["--snap"], &home);
    for port in ports {
        wait_port(port, true);
    }
    let debug = http_get_json(ports[0], "/_routecodex/debug/status");
    assert_eq!(debug["debug"]["snapshots_enabled"], true);
    assert_eq!(debug["debug"]["codex_samples_enabled"], true);
    assert_eq!(
        debug["debug"]["direct_snapshots_enabled"], true,
        "--snap must persist both Relay and Direct samples"
    );
    let expected_log_file = home
        .join(".rcc")
        .join("logs")
        .join(format!("server-{}.log", ports[0]));
    assert_eq!(
        debug["debug"]["log_file"],
        expected_log_file.display().to_string(),
        "foreground start must project the production-style server log file path"
    );
    send_responses_dry_run_request(ports[0], "snap-log-file", root.path());
    let log_text = fs::read_to_string(&expected_log_file).unwrap();
    let plain_log_text = strip_ansi(&log_text);
    assert!(
        plain_log_text.contains("▶ [/v1/responses]")
            && log_text.contains("\u{1b}[")
            && plain_log_text.contains("[virtual-router-hit]")
            && plain_log_text.contains("✅ [/v1/responses]")
            && plain_log_text.contains("[usage]"),
        "foreground dry-run must persist the same colorized V2-shaped human monitor lines into server log, got:\n{log_text}"
    );

    let stop = run_top_level(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    let start_output = start.wait_with_output().unwrap();
    assert!(
        start_output.status.success(),
        "{}",
        String::from_utf8_lossy(&start_output.stderr)
    );
}

#[test]
fn top_level_start_without_snap_disables_codex_samples_but_preserves_debug_runtime() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config_with_snapshots(&root, ports, true);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = run(binary, &state_root, &config, "start");
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }
    let debug = http_get_json(ports[0], "/_routecodex/debug/status");
    assert_eq!(
        debug["debug"]["snapshots_enabled"], true,
        "managed CLI must not disable configured Debug runtime features"
    );
    assert_eq!(
        debug["debug"]["codex_samples_enabled"], false,
        "managed CLI without --snap/--snapall must not persist Codex samples"
    );
    assert_eq!(debug["debug"]["direct_snapshots_enabled"], false);

    let stop = run_top_level(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn top_level_start_snapall_enables_direct_snapshots() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let ports = [free_port(), free_port()];
    let config = write_config_with_snapshots(&root, ports, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = spawn_top_level_start_with_args_and_home(
        binary,
        &state_root,
        &config,
        &["--snapall"],
        &home,
    );
    for port in ports {
        wait_port(port, true);
    }
    let debug = http_get_json(ports[0], "/_routecodex/debug/status");
    assert_eq!(debug["debug"]["snapshots_enabled"], true);
    assert_eq!(debug["debug"]["codex_samples_enabled"], true);
    assert_eq!(debug["debug"]["direct_snapshots_enabled"], true);

    let stop = run_top_level(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    let start_output = start.wait_with_output().unwrap();
    assert!(
        start_output.status.success(),
        "{}",
        String::from_utf8_lossy(&start_output.stderr)
    );
}

#[test]
fn top_level_restart_snap_forces_debug_snapshots() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config_with_snapshots(&root, ports, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = run(binary, &state_root, &config, "start");
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }
    let before = http_get_json(ports[0], "/_routecodex/debug/status");
    assert_eq!(before["debug"]["snapshots_enabled"], false);
    assert_eq!(before["debug"]["codex_samples_enabled"], false);

    let restart = managed_test_command(binary, &state_root)
        .args(["restart", "--config"])
        .arg(&config)
        .arg("--snap")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env(
            "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
            request_counter_file(&state_root),
        )
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .output()
        .unwrap();
    assert!(
        restart.status.success(),
        "{}",
        String::from_utf8_lossy(&restart.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }
    let after = http_get_json(ports[0], "/_routecodex/debug/status");
    assert_eq!(after["debug"]["snapshots_enabled"], true);
    assert_eq!(after["debug"]["codex_samples_enabled"], true);

    let stop = run_top_level(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn top_level_start_snap_stages_enable_local_stage_selector() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let ports = [free_port(), free_port()];
    let config = write_config_with_snapshots(&root, ports, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = spawn_top_level_start_with_args_and_home(
        binary,
        &state_root,
        &config,
        &["--snap-stages", "client-request,provider-request"],
        &home,
    );
    for port in ports {
        wait_port(port, true);
    }
    let debug = http_get_json(ports[0], "/_routecodex/debug/status");
    assert_eq!(debug["debug"]["snapshots_enabled"], true);
    assert_eq!(debug["debug"]["codex_samples_enabled"], true);
    assert_eq!(
        debug["debug"]["snapshot_stages"],
        "client-request,provider-request"
    );

    let stop = run_top_level(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    let start_output = start.wait_with_output().unwrap();
    assert!(
        start_output.status.success(),
        "{}",
        String::from_utf8_lossy(&start_output.stderr)
    );
}

#[test]
fn managed_child_survives_start_cli_exit_and_is_controlled_by_new_cli_processes() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let (start_cli_pid, start) = run_with_pid(binary, &state_root, &config, "start");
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
    let managed_child_pid = first_pid["pid"].as_u64().unwrap();
    let managed_child_nonce = first_pid["start_nonce"].as_str().unwrap().to_string();
    let managed_executable_path =
        serde_json::from_slice::<Value>(&fs::read(instance_dir.join("instance.json")).unwrap())
            .unwrap()["executable_path"]
            .as_str()
            .unwrap()
            .to_string();
    assert_ne!(managed_child_pid, u64::from(start_cli_pid));

    let status_from_new_cli = run_status_json(binary, &state_root, &config);
    assert!(
        status_from_new_cli.status.success(),
        "{}",
        String::from_utf8_lossy(&status_from_new_cli.stderr)
    );
    let status_from_new_cli_record: Value =
        serde_json::from_slice(&status_from_new_cli.stdout).unwrap();
    assert_eq!(status_from_new_cli_record["state"], "running");

    let restart_from_new_cli = run_with_timeout(binary, &state_root, &config, "restart", 15_000);
    assert!(
        restart_from_new_cli.status.success(),
        "{}",
        String::from_utf8_lossy(&restart_from_new_cli.stderr)
    );
    assert_eq!(
        last_json(&restart_from_new_cli)["instance_id"],
        started["instance_id"]
    );
    let second_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    let second_declaration: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("instance.json")).unwrap()).unwrap();
    assert_eq!(
        second_declaration["executable_path"].as_str().unwrap(),
        managed_executable_path,
        "same-binary restart must preserve the originally published executable path"
    );
    assert_eq!(
        second_pid["pid"].as_u64().unwrap(),
        managed_child_pid,
        "restart must exec the running managed child in place instead of spawning a replacement PID"
    );
    assert_ne!(
        second_pid["start_nonce"].as_str().unwrap(),
        managed_child_nonce,
        "restart must republish a fresh control nonce after exec"
    );
    for port in ports {
        wait_port(port, true);
    }

    let stop_from_new_cli = run_with_timeout(binary, &state_root, &config, "stop", 15_000);
    assert!(
        stop_from_new_cli.status.success(),
        "{}",
        String::from_utf8_lossy(&stop_from_new_cli.stderr)
    );
    assert_stop_stdout(&stop_from_new_cli, "stop from new cli");
    for port in ports {
        wait_port(port, false);
    }
    scan_instance_files_for_secret(&instance_dir);
}

#[test]
fn managed_restart_recovers_owned_stale_running_child_after_unexpected_exit() {
    use active_key_control_release::{http, runtime, ActiveProvider};
    use std::os::unix::fs::MetadataExt;
    let _guard = lifecycle_test_guard();
    let root = TempDir::new_in("/tmp").unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let provider = ActiveProvider::start();
    provider
        .fail
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let config = write_config_with_provider(&root, ports, false, true, Some(provider.port));
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let command = |op: &str| {
        let mut cmd = managed_test_command(binary, &state_root);
        cmd.args(["server", op, "--config"]).arg(&config);
        if op != "start" {
            cmd.args(["--timeout-ms", "15000"]);
        }
        cmd.env("HOME", root.path().join("home"))
            .env("TMPDIR", root.path())
            .env("ROUTECODEX_V3_STATE_DIR", &state_root)
            .env(
                "ROUTECODEX_REQUEST_ID_COUNTER_FILE",
                request_counter_file(&state_root),
            )
            .env("V3_MANAGED_TEST_KEY", SECRET)
            .output()
            .unwrap()
    };
    let start = command("start");
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }

    let instance_dir = single_instance_dir(&state_root);
    let first_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    let stale_pid = first_pid["pid"].as_u64().unwrap();
    let proof = || {
        ["instance.json", "status.json", "pid.cache", "control.json"]
            .map(|name| fs::read(instance_dir.join(name)).ok())
    };
    let before = proof();
    let status: Value = serde_json::from_slice(before[1].as_ref().unwrap()).unwrap();
    assert_eq!(status["state"], "running");
    let control: Value = serde_json::from_slice(before[3].as_ref().unwrap()).unwrap();
    let socket = PathBuf::from(control["socket_path"].as_str().unwrap());
    let inode = socket.symlink_metadata().unwrap().ino();
    kill_explicit_pid(stale_pid);
    assert!(wait_for_explicit_pid_exit(
        stale_pid,
        Duration::from_secs(5)
    ));
    for port in ports {
        wait_port(port, false);
    }

    let lock = fs::File::open(instance_dir.join("status.lock")).unwrap();
    lock.lock().unwrap();
    let mut retained = true;
    for attempt in 1..=2 {
        let failed = command("restart");
        let error = String::from_utf8_lossy(&failed.stderr);
        let same = proof() == before && socket.symlink_metadata().is_ok_and(|m| m.ino() == inode);
        eprintln!("dead Running pid={stale_pid} root={} ports={ports:?} attempt={attempt} status_lock_error={error} retained={same}", root.path().display());
        retained &= !failed.status.success() && error.contains("status file lock") && same;
    }
    drop(lock);
    let recovered = command("restart");
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    assert_eq!(last_json(&recovered)["state"], "running");
    let second_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    assert_ne!(
        second_pid["pid"].as_u64().unwrap(),
        stale_pid,
        "restart recovery must publish a fresh managed child PID after the owned runtime died"
    );
    for port in ports {
        wait_port(port, true);
    }

    let business = http(
        &runtime(),
        ([127, 0, 0, 1], ports[0]).into(),
        "POST",
        "/v1/responses",
        Some(serde_json::json!({"model":"test","input":"fresh after restart","stream":false})),
    );
    let stop = command("stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    scan_instance_files_for_secret(&instance_dir);
    assert!(wait_for_explicit_pid_exit(
        second_pid["pid"].as_u64().unwrap(),
        Duration::from_secs(5)
    ));
    let visits = provider.visits.clone();
    drop(provider);
    let closed = !socket.exists()
        && ["pid.cache", "control.json", "lifecycle.lock"]
            .iter()
            .all(|name| !instance_dir.join(name).exists());
    root.close().unwrap();
    assert!(retained && closed);
    let (status, body) = business.unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["id"], "active-managed");
    assert_eq!(body["status"], "completed");
    assert_eq!(
        body["output"][0]["content"][0]["text"],
        "fresh after restart"
    );
    assert_eq!(visits.lock().unwrap().as_slice(), ["fresh after restart"]);
}

#[test]
fn stopped_instance_restarts_from_next_release_snapshot_executable() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let source_binary = env!("CARGO_BIN_EXE_rccv3");
    let first_release = copy_release_binary(source_binary, &root.path().join("release-a"));
    let second_release = copy_release_binary(source_binary, &root.path().join("release-b"));

    let first_start = run(
        first_release.to_str().unwrap(),
        &state_root,
        &config,
        "start",
    );
    assert!(
        first_start.status.success(),
        "{}",
        String::from_utf8_lossy(&first_start.stderr)
    );
    assert_start_stdout(&first_start, "first release start");
    let first_instance_id =
        status_json(first_release.to_str().unwrap(), &state_root, &config)["instance_id"].clone();
    let first_stop = run(
        first_release.to_str().unwrap(),
        &state_root,
        &config,
        "stop",
    );
    assert!(
        first_stop.status.success(),
        "{}",
        String::from_utf8_lossy(&first_stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }

    let second_start = run(
        second_release.to_str().unwrap(),
        &state_root,
        &config,
        "start",
    );
    assert!(
        second_start.status.success(),
        "{}",
        String::from_utf8_lossy(&second_start.stderr)
    );
    assert_start_stdout(&second_start, "second release start");
    assert_eq!(
        status_json(second_release.to_str().unwrap(), &state_root, &config)["instance_id"],
        first_instance_id
    );
    for port in ports {
        wait_port(port, true);
    }

    let instance_dir = single_instance_dir(&state_root);
    let declaration: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("instance.json")).unwrap()).unwrap();
    assert_eq!(
        declaration["executable_path"],
        fs::canonicalize(&second_release)
            .unwrap()
            .display()
            .to_string()
    );

    let second_stop = run(
        second_release.to_str().unwrap(),
        &state_root,
        &config,
        "stop",
    );
    assert!(
        second_stop.status.success(),
        "{}",
        String::from_utf8_lossy(&second_stop.stderr)
    );
    assert_stop_stdout(&second_stop, "second release stop");
    for port in ports {
        wait_port(port, false);
    }
    scan_instance_files_for_secret(&instance_dir);
}

#[test]
fn running_instance_restart_execs_next_release_snapshot_in_place() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let source_binary = env!("CARGO_BIN_EXE_rccv3");
    let first_release = copy_release_binary(source_binary, &root.path().join("active-release-a"));
    let second_release = copy_release_binary(source_binary, &root.path().join("active-release-b"));

    let first_start = run(
        first_release.to_str().unwrap(),
        &state_root,
        &config,
        "start",
    );
    assert!(
        first_start.status.success(),
        "{}",
        String::from_utf8_lossy(&first_start.stderr)
    );
    for port in ports {
        wait_port(port, true);
    }

    let instance_dir = single_instance_dir(&state_root);
    let first_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    let pid_before = first_pid["pid"].as_u64().unwrap();
    let nonce_before = first_pid["start_nonce"].as_str().unwrap().to_string();
    let first_instance_id =
        status_json(first_release.to_str().unwrap(), &state_root, &config)["instance_id"].clone();

    let restart_from_next_release = run_with_timeout(
        second_release.to_str().unwrap(),
        &state_root,
        &config,
        "restart",
        15_000,
    );
    assert!(
        restart_from_next_release.status.success(),
        "{}",
        String::from_utf8_lossy(&restart_from_next_release.stderr)
    );
    assert_eq!(
        last_json(&restart_from_next_release)["instance_id"],
        first_instance_id
    );
    for port in ports {
        wait_port(port, true);
    }

    let second_pid: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
    assert_eq!(
        second_pid["pid"].as_u64().unwrap(),
        pid_before,
        "restart from the next release must exec in place and preserve the managed PID"
    );
    assert_ne!(
        second_pid["start_nonce"].as_str().unwrap(),
        nonce_before,
        "restart from the next release must republish a fresh control nonce"
    );
    let declaration: Value =
        serde_json::from_slice(&fs::read(instance_dir.join("instance.json")).unwrap()).unwrap();
    assert_eq!(
        declaration["executable_path"],
        fs::canonicalize(&second_release)
            .unwrap()
            .display()
            .to_string(),
        "restart must re-enter the executable path supplied by the current restart command"
    );
    assert!(
        !instance_dir.join("restart.plan.json").exists(),
        "the restarted managed child must consume and remove the nonce-bound restart plan"
    );

    let second_stop = run(
        second_release.to_str().unwrap(),
        &state_root,
        &config,
        "stop",
    );
    assert!(
        second_stop.status.success(),
        "{}",
        String::from_utf8_lossy(&second_stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    scan_instance_files_for_secret(&instance_dir);
}

#[test]
fn start_force_kills_explicit_listener_pid_after_graceful_timeout() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let mut occupied = spawn_sigterm_resistant_multi_listener(ports);
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let mut start = managed_test_command(binary, &state_root)
        .args(["start", "--config"])
        .arg(&config)
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "200")
        .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "800")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && occupied.try_wait().unwrap().is_none() {
        sleep(Duration::from_millis(50));
    }
    if occupied.try_wait().unwrap().is_none() {
        let _ = occupied.kill();
        let _ = occupied.wait();
        let _ = start.kill();
        let output = start.wait_with_output().unwrap();
        panic!(
            "start must free explicit listener PID before binding: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let killed = occupied.wait().unwrap();
    assert!(
        !killed.success(),
        "SIGTERM-resistant listener must be force-killed"
    );
    for port in ports {
        wait_port(port, true);
    }
    let instance_dir = single_instance_dir(&state_root);
    assert_eq!(
        wait_status_file_state(&instance_dir, "running")["state"],
        "running"
    );
    let stop = run(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    for port in ports {
        wait_port(port, false);
    }
    let start_output = start.wait_with_output().unwrap();
    assert!(
        start_output.status.success(),
        "{}",
        String::from_utf8_lossy(&start_output.stderr)
    );
}

#[test]
fn f8c64a9_restart_slow_observability_retains_responsive_owner() {
    use std::os::unix::ffi::OsStrExt;
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let ports = [free_port(), free_port()];
    let admin = free_port();
    let config = write_config(&root, ports);
    let logs = home.join(".rcc").join("logs");
    fs::create_dir_all(&logs).unwrap();
    let fifo = logs.join(format!(
        "server-v3-{}.request-records.provider-usage.facts.jsonl",
        ports[0]
    ));
    let fifo_name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let admin_bind = format!("127.0.0.1:{admin}");
    let command = |operation: &str| {
        let mut command = managed_test_command(binary, &state);
        command
            .arg(operation)
            .args(["--config"])
            .arg(&config)
            .env("HOME", &home)
            .env("ROUTECODEX_V3_STATE_DIR", &state)
            .env("ROUTECODEX_V3_ADMIN_BIND", &admin_bind)
            .env("V3_MANAGED_TEST_KEY", SECRET);
        command
    };
    let mut child = command("start")
        .arg("--foreground")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for port in ports {
            wait_port(port, true);
        }
        let owner = single_instance_dir(&state);
        wait_status_file_state(&owner, "running");
        let original_pid = fs::read(owner.join("pid.cache")).unwrap();
        let restart = command("restart")
            .args(["--timeout-ms", "2500"])
            .output()
            .unwrap();
        assert!(
            !restart.status.success(),
            "a stalled persistence writer must reject restart"
        );
        assert!(
            String::from_utf8_lossy(&restart.stderr).contains("persistence"),
            "{}",
            String::from_utf8_lossy(&restart.stderr)
        );
        let status = command("status").arg("--json").output().unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        assert_eq!(fs::read(owner.join("pid.cache")).unwrap(), original_pid);
        assert_eq!(http_get_json(ports[0], "/health")["status"], "ok");
    }));
    let fifo_fd = unsafe { libc::open(fifo_name.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK) };
    let _ = fs::remove_file(&fifo);
    if fifo_fd >= 0 {
        unsafe { libc::close(fifo_fd) };
    }
    let _ = child.kill();
    let _ = child.wait();
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn f8c64a9_shutdown_slow_writer_remains_pending_until_exit() {
    use std::os::unix::ffi::OsStrExt;
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let home = root.path().join("home");
    let ports = [free_port(), free_port()];
    let config = write_config(&root, ports);
    let logs = home.join(".rcc/logs");
    fs::create_dir_all(&logs).unwrap();
    let fifo = logs.join(format!(
        "server-v3-{}.request-records.provider-usage.facts.jsonl",
        ports[0]
    ));
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    let admin_bind = format!("127.0.0.1:{}", free_port());
    let command = |operation: &str| {
        let mut command = managed_test_command(env!("CARGO_BIN_EXE_rccv3"), &state);
        command
            .arg(operation)
            .arg("--config")
            .arg(&config)
            .env("HOME", &home)
            .env("ROUTECODEX_V3_STATE_DIR", &state)
            .env("ROUTECODEX_V3_ADMIN_BIND", &admin_bind)
            .env("V3_MANAGED_TEST_KEY", SECRET);
        command
    };
    let original_config = fs::read_to_string(&config).unwrap();
    let mut previous = command("start")
        .arg("--foreground")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let previous_ready = std::panic::catch_unwind(|| {
        for port in ports {
            wait_port(port, true);
        }
        let owner = single_instance_dir(&state);
        wait_status_file_state(&owner, "running");
        owner
    });
    let _ = previous.kill();
    let _ = previous.wait();
    let previous_owner = previous_ready.unwrap_or_else(|error| std::panic::resume_unwind(error));
    assert!(previous_owner.join("pid.cache").is_file());
    let previous_control: Value =
        serde_json::from_slice(&fs::read(previous_owner.join("control.json")).unwrap()).unwrap();
    let previous_socket = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(previous_control["socket_path"].as_str().unwrap());
    wait_port(ports[0], false);
    wait_port(ports[1], false);
    if fifo.exists() {
        fs::remove_file(&fifo).unwrap();
    }
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    fs::write(&config, format!("{original_config}\n# second owner\n")).unwrap();
    let mut child = command("start")
        .arg("--foreground")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for port in ports {
            wait_port(port, true);
        }
        let owner = fs::read_dir(state.join("instances"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path != &previous_owner)
            .expect("second instance directory");
        wait_status_file_state(&owner, "running");
        let identity = fs::read(owner.join("pid.cache")).unwrap();
        let stopped = command("stop")
            .args(["--timeout-ms", "100"])
            .output()
            .unwrap();
        assert!(
            !stopped.status.success(),
            "held writer cannot report completed stop"
        );
        assert!(
            String::from_utf8_lossy(&stopped.stderr).contains("pending"),
            "{}",
            String::from_utf8_lossy(&stopped.stderr)
        );
        assert!(child.try_wait().unwrap().is_none());
        let records = logs.join(format!("server-v3-{}.request-records.jsonl", ports[0]));
        assert!(
            routecodex_v3_debug::v3_provider_usage_read_generation(&records)
                .unwrap()
                .last_normal_end_epoch_ms
                .is_none()
        );
        assert_eq!(fs::read(owner.join("pid.cache")).unwrap(), identity);
        let status = command("status").arg("--json").output().unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        assert!(String::from_utf8_lossy(&status.stdout).contains("stopping"));
        let restart = command("restart")
            .args(["--timeout-ms", "500"])
            .output()
            .unwrap();
        assert!(!restart.status.success());
        let assert_start_preserves_owner = || {
            let mut start = command("start")
                .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "100")
                .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "1000")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let start_exited = wait_for_child_exit(&mut start, Duration::from_secs(5));
            if !start_exited {
                let _ = start.kill();
            }
            let start = start.wait_with_output().unwrap();
            assert!(
                start_exited,
                "start replaced the owner while closeout was pending"
            );
            assert!(!start.status.success());
            assert!(
                String::from_utf8_lossy(&start.stderr).contains("shutdown is still pending"),
                "{}",
                String::from_utf8_lossy(&start.stderr)
            );
            assert_eq!(fs::read(owner.join("pid.cache")).unwrap(), identity);
        };
        assert_start_preserves_owner();
        let previous_pid_cache = previous_owner.join("pid.cache");
        let mut stale_identity: Value =
            serde_json::from_slice(&fs::read(&previous_pid_cache).unwrap()).unwrap();
        let live_identity: Value = serde_json::from_slice(&identity).unwrap();
        assert_ne!(
            stale_identity["process_start_token"],
            live_identity["process_start_token"]
        );
        stale_identity["pid"] = live_identity["pid"].clone();
        fs::write(
            &previous_pid_cache,
            serde_json::to_vec(&stale_identity).unwrap(),
        )
        .unwrap();
        fs::write(&config, &original_config).unwrap();
        assert_start_preserves_owner();
        let mut assert_stop_preserves_owner = || {
            let stop_after_drift = command("stop")
                .args(["--timeout-ms", "100"])
                .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "1000")
                .output()
                .unwrap();
            assert!(!stop_after_drift.status.success());
            assert!(
                String::from_utf8_lossy(&stop_after_drift.stderr)
                    .contains("shutdown is still pending"),
                "{}",
                String::from_utf8_lossy(&stop_after_drift.stderr)
            );
            assert!(child.try_wait().unwrap().is_none());
            assert_eq!(fs::read(owner.join("pid.cache")).unwrap(), identity);
        };
        assert_stop_preserves_owner();
        stale_identity
            .as_object_mut()
            .unwrap()
            .remove("process_start_token");
        fs::write(
            &previous_pid_cache,
            serde_json::to_vec(&stale_identity).unwrap(),
        )
        .unwrap();
        assert_stop_preserves_owner();
        assert_eq!(http_get_json(ports[0], "/health")["status"], "ok");
        owner
    }));
    // Release the real filesystem hold even if any assertion failed.
    let fd = unsafe { libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK) };
    let _ = fs::remove_file(&fifo);
    if fd >= 0 {
        unsafe { libc::close(fd) };
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    let exited = child.try_wait().unwrap().is_some();
    if !exited {
        let _ = child.kill();
    }
    let _ = child.wait();
    if previous_socket.exists() {
        fs::remove_file(previous_socket).unwrap();
    }
    let owner = outcome.unwrap_or_else(|error| std::panic::resume_unwind(error));
    assert!(exited, "writer release must permit actual managed shutdown");
    wait_status_file_state(&owner, "stopped");
    assert!(!owner.join("pid.cache").exists());
    assert!(!owner.join("control.json").exists());
    for port in ports {
        let records = logs.join(format!("server-v3-{port}.request-records.jsonl"));
        let generation = routecodex_v3_debug::v3_provider_usage_read_generation(&records).unwrap();
        assert!(!generation.open);
        assert!(generation.last_normal_end_epoch_ms.is_some());
    }
}

#[test]
fn issue36df127_stop_unresponsive_aggregate_with_attached_admin() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let ports = [free_port(), free_port()];
    let admin_port = free_port();
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let admin_bind = format!("127.0.0.1:{admin_port}");
    let command = || {
        let mut command = managed_test_command(binary, &state_root);
        command
            .env("HOME", &home)
            .env("ROUTECODEX_V3_STATE_DIR", &state_root)
            .env("ROUTECODEX_V3_ADMIN_BIND", &admin_bind)
            .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "200")
            .env("V3_MANAGED_TEST_KEY", SECRET);
        command
    };
    let mut child = command()
        .args(["start", "--foreground", "--config"])
        .arg(&config)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id() as libc::pid_t;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for port in ports.into_iter().chain([admin_port]) {
            wait_port(port, true);
        }
        let instance_dir = single_instance_dir(&state_root);
        wait_status_file_state(&instance_dir, "running");
        assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
        let output = command()
            .arg("stop")
            .args(["--config"])
            .arg(&config)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_stop_stdout(&output, "stop exact aggregate with attached admin");
        assert!(wait_for_child_exit(&mut child, Duration::from_secs(3)));
        for port in ports.into_iter().chain([admin_port]) {
            wait_port(port, false);
        }
    }));
    let _ = child.kill();
    let _ = child.wait();
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn issue36df127_start_replaces_unresponsive_aggregate_with_attached_admin() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let ports = [free_port(), free_port()];
    let admin_port = free_port();
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let admin_bind = format!("127.0.0.1:{admin_port}");
    // A replacement that dies during startup must leave its real reason on disk:
    // `Stdio::null()` turns any startup failure into an opaque readiness timeout.
    let original_stderr = root.path().join("original.stderr.log");
    let replacement_stderr = root.path().join("replacement.stderr.log");
    let command = |stderr: &Path| {
        let mut command = managed_test_command(binary, &state_root);
        command
            .args(["start", "--foreground", "--snapall", "--config"])
            .arg(&config)
            .env("HOME", &home)
            .env("ROUTECODEX_V3_STATE_DIR", &state_root)
            .env("ROUTECODEX_V3_ADMIN_BIND", &admin_bind)
            .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "200")
            .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "300")
            .env("V3_MANAGED_TEST_KEY", SECRET)
            .stdout(Stdio::null())
            .stderr(Stdio::from(fs::File::create(stderr).unwrap()));
        command
    };
    let mut original = command(&original_stderr).spawn().unwrap();
    let mut replacement = None;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for port in ports.into_iter().chain([admin_port]) {
            wait_port(port, true);
        }
        let instance_dir = single_instance_dir(&state_root);
        wait_status_file_state(&instance_dir, "running");
        let original_cache: Value =
            serde_json::from_slice(&fs::read(instance_dir.join("pid.cache")).unwrap()).unwrap();
        let original_pid = u64::from(original.id());
        let original_nonce = original_cache["start_nonce"].as_str().unwrap().to_string();
        // `start --foreground` replaces the CLI process in place (execve, see
        // `foreground::exec_foreground_start`), so the pid the foreground CLI
        // publishes for the running owner is the pid the test spawned. Pin that
        // here so the readiness predicate below cannot drift back to a
        // different (spawn-a-child) ownership model.
        assert_eq!(
            original_cache["pid"].as_u64(),
            Some(original_pid),
            "foreground start must publish its own pid, cache={original_cache}"
        );
        assert_eq!(
            unsafe { libc::kill(original.id() as libc::pid_t, libc::SIGSTOP) },
            0
        );
        replacement = Some(command(&replacement_stderr).spawn().unwrap());
        let parent_pid = u64::from(replacement.as_ref().unwrap().id());
        assert!(wait_for_child_exit(&mut original, Duration::from_secs(15)));
        let deadline = Instant::now() + Duration::from_secs(15);
        let managed_pid = loop {
            // Readiness is a *new generation* owning the listeners, not a
            // different pid: the stopped owner must be gone, the published
            // generation must differ from the owner the test just stopped, that
            // process must be live, the instance must report `running`, and the
            // replacement must hold all business listeners.
            let cache = fs::read(instance_dir.join("pid.cache"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let running = fs::read(instance_dir.join("status.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|status| status["state"] == "running");
            let published = cache.as_ref().and_then(|value| value["pid"].as_u64());
            if let Some(pid) = published {
                let published_generation = cache
                    .as_ref()
                    .and_then(|value| value["start_nonce"].as_str());
                if pid == parent_pid
                    && pid != original_pid
                    && published_generation != Some(original_nonce.as_str())
                    && pid_live(u32::try_from(pid).unwrap())
                    && running
                    && ports
                        .iter()
                        .all(|port| TcpStream::connect(("127.0.0.1", *port)).is_ok())
                {
                    break pid;
                }
            }
            assert!(
                Instant::now() < deadline,
                "replacement never became ready: replacement_pid={parent_pid} \
                 original_owner_pid={original_pid} original_start_nonce={original_nonce} \
                 pid_cache={} status={} original_stderr={:?} replacement_stderr={:?}\
                 instance_files={:?} instance_dir={}",
                fs::read_to_string(instance_dir.join("pid.cache")).unwrap_or_default(),
                fs::read_to_string(instance_dir.join("status.json")).unwrap_or_default(),
                fs::read_to_string(&original_stderr).unwrap_or_default(),
                fs::read_to_string(&replacement_stderr).unwrap_or_default(),
                fs::read_dir(&instance_dir)
                    .map(|entries| entries
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect::<Vec<_>>())
                    .unwrap_or_default(),
                instance_dir.display(),
            );
            sleep(Duration::from_millis(50));
        };
        assert!(
            !pid_live(u32::try_from(original_pid).unwrap()),
            "replaced owner {original_pid} must be gone"
        );
        for port in ports {
            assert_eq!(http_get_json(port, "/health")["status"], "ok");
        }
        managed_pid
    }));
    let _ = original.kill();
    let _ = original.wait();
    if let Some(mut replacement) = replacement {
        let _ = replacement.kill();
        let _ = replacement.wait();
    }
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn start_preserves_occupied_admin_webui_port_and_serves_business() {
    struct TestChild {
        child: Option<Child>,
    }

    impl TestChild {
        fn new(child: Child) -> Self {
            Self { child: Some(child) }
        }

        fn is_running(&mut self) -> bool {
            self.child.as_mut().unwrap().try_wait().unwrap().is_none()
        }

        fn into_output(mut self) -> Output {
            self.child.take().unwrap().wait_with_output().unwrap()
        }
    }

    impl Drop for TestChild {
        fn drop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let admin_port = free_port();
    let mut occupied = TestChild::new(spawn_sigterm_resistant_listener(admin_port));
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let admin_bind = format!("127.0.0.1:{admin_port}");
    let start = TestChild::new(
        managed_test_command(binary, &state_root)
            .args(["start", "--config"])
            .arg(&config)
            .env("ROUTECODEX_V3_STATE_DIR", &state_root)
            .env("ROUTECODEX_V3_ADMIN_BIND", &admin_bind)
            .env("V3_MANAGED_TEST_KEY", SECRET)
            .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "200")
            .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "800")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    for port in ports {
        wait_port(port, true);
    }
    assert!(
        occupied.is_running(),
        "start must not signal the occupied admin WebUI process"
    );
    assert!(
        TcpStream::connect(("127.0.0.1", admin_port)).is_ok(),
        "occupied admin WebUI listener must remain reachable during start"
    );
    for port in ports {
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
    }
    send_responses_dry_run_request(ports[0], "occupied-admin", root.path());

    let run_with_admin = |command: &str, extra_args: &[&str]| {
        managed_test_command(binary, &state_root)
            .args([command])
            .args(extra_args)
            .args(["--config"])
            .arg(&config)
            .env("ROUTECODEX_V3_STATE_DIR", &state_root)
            .env("ROUTECODEX_V3_ADMIN_BIND", &admin_bind)
            .env("V3_MANAGED_TEST_KEY", SECRET)
            .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "200")
            .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "800")
            .output()
            .unwrap()
    };
    let status = run_with_admin("status", &["--json"]);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status_json: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_json["state"], "running");
    for port in ports {
        assert_eq!(http_get_json(port, "/health")["status"], "ok");
    }
    assert!(
        occupied.is_running(),
        "status must not signal the occupied admin WebUI process"
    );
    assert!(
        TcpStream::connect(("127.0.0.1", admin_port)).is_ok(),
        "occupied admin WebUI listener must remain reachable during status"
    );

    let stop = run_with_admin("stop", &[]);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");
    for port in ports {
        wait_port(port, false);
    }
    assert!(
        occupied.is_running(),
        "standard stop must not signal the occupied admin WebUI process"
    );
    assert!(
        TcpStream::connect(("127.0.0.1", admin_port)).is_ok(),
        "occupied admin WebUI listener must remain reachable after stop"
    );

    let start_output = start.into_output();
    assert!(
        start_output.status.success(),
        "{}",
        String::from_utf8_lossy(&start_output.stderr)
    );
}

#[test]
fn stop_force_kills_explicit_listener_pid_after_graceful_timeout() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let mut occupied = spawn_sigterm_resistant_multi_listener(ports);
    let config = write_config(&root, ports);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let stop = managed_test_command(binary, &state_root)
        .args(["server", "stop", "--config"])
        .arg(&config)
        .arg("--timeout-ms")
        .arg("200")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "800")
        .output()
        .unwrap();
    if !stop.status.success() {
        let _ = occupied.kill();
        let _ = occupied.wait();
    }
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_stop_stdout(&stop, "forced server stop");
    assert!(!last_json(&stop)["detail"]
        .as_str()
        .unwrap()
        .contains("pending active-key control cleanup"));
    let killed = occupied.wait().unwrap();
    assert!(
        !killed.success(),
        "SIGTERM-resistant listener must be force-killed by stop"
    );
    for port in ports {
        wait_port(port, false);
    }
}

#[test]
fn start_releases_only_overlapping_port_from_foreign_managed_instance() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let shared_port = free_port();
    let sibling_port = free_port();
    let inactive_single_config_port = free_port();
    let aggregate_config = write_config_with_server_b_enabled(
        &root,
        "aggregate.v3.toml",
        [shared_port, sibling_port],
        true,
    );
    let single_port_config = write_config_with_server_b_enabled(
        &root,
        "single.v3.toml",
        [shared_port, inactive_single_config_port],
        false,
    );
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let aggregate_start = run(binary, &state_root, &aggregate_config, "start");
    assert!(
        aggregate_start.status.success(),
        "{}",
        String::from_utf8_lossy(&aggregate_start.stderr)
    );
    wait_port(shared_port, true);
    wait_port(sibling_port, true);
    let aggregate_status = status_json(binary, &state_root, &aggregate_config);
    assert_eq!(aggregate_status["state"], "running");

    let single_start = run(binary, &state_root, &single_port_config, "start");
    let single_start_success = single_start.status.success();
    let shared_port_open = TcpStream::connect(("127.0.0.1", shared_port)).is_ok();
    let sibling_still_open = TcpStream::connect(("127.0.0.1", sibling_port)).is_ok();
    let aggregate_status_after_release = run_status_json(binary, &state_root, &aggregate_config);
    let aggregate_still_running = aggregate_status_after_release.status.success()
        && serde_json::from_slice::<Value>(&aggregate_status_after_release.stdout)
            .is_ok_and(|status| status["state"] == "running");

    let _ = run(binary, &state_root, &single_port_config, "stop");
    let _ = run(binary, &state_root, &aggregate_config, "stop");
    wait_port(shared_port, false);
    wait_port(sibling_port, false);

    assert!(
        single_start_success,
        "{}",
        String::from_utf8_lossy(&single_start.stderr)
    );
    assert!(
        shared_port_open,
        "single-port V3 start must own the overlapping configured port"
    );
    assert!(
        sibling_still_open,
        "single-port V3 start must not stop a sibling listener from a foreign multi-port managed instance"
    );
    assert!(
        aggregate_still_running,
        "foreign managed instance control plane must remain live after port-scoped release"
    );
}

#[test]
fn foreign_background_start_releasing_all_ports_disconnects_foreground_owner() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let shared_port = free_port();
    let inactive_port_a = free_port();
    let inactive_port_b = free_port();
    let foreground_config = write_config_with_server_b_enabled(
        &root,
        "foreground-single.v3.toml",
        [shared_port, inactive_port_a],
        false,
    );
    let background_config = write_config_with_server_b_enabled(
        &root,
        "background-single.v3.toml",
        [shared_port, inactive_port_b],
        false,
    );
    let binary = env!("CARGO_BIN_EXE_rccv3");

    // This case asserts lifecycle status and stderr, not startup console text.
    // Give stdout a consumer so its pipe cannot hold startup in Starting.
    let mut foreground =
        spawn_top_level_start_with_stdout(binary, &state_root, &foreground_config, Stdio::null());
    wait_port(shared_port, true);
    wait_status_file_state(&single_instance_dir(&state_root), "running");
    assert_eq!(
        top_level_status_json(binary, &state_root, &foreground_config)["state"],
        "running"
    );

    let background_start = run(binary, &state_root, &background_config, "start");
    assert!(
        background_start.status.success(),
        "{}",
        String::from_utf8_lossy(&background_start.stderr)
    );
    wait_port(shared_port, true);

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if foreground.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = run(binary, &state_root, &background_config, "stop");
            let _ = run(binary, &state_root, &foreground_config, "stop");
            panic!(
                "foreground owner must exit when a foreign background start releases its final listener port"
            );
        }
        sleep(Duration::from_millis(50));
    }

    let foreground_output = foreground.wait_with_output().unwrap();
    assert!(
        foreground_output.status.success(),
        "{}",
        String::from_utf8_lossy(&foreground_output.stderr)
    );
    let foreground_status = run_status_json_top_level(binary, &state_root, &foreground_config);
    assert!(foreground_status.status.success());
    let foreground_status_record: Value =
        serde_json::from_slice(&foreground_status.stdout).unwrap();
    assert_eq!(foreground_status_record["state"], "stopped");

    let background_status = status_json(binary, &state_root, &background_config);
    assert_eq!(background_status["state"], "running");
    let stop = run(binary, &state_root, &background_config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    wait_port(shared_port, false);
}

#[test]
fn start_refuses_to_signal_unmanaged_listener_pid_that_owns_sibling_ports() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let target_port = free_port();
    let sibling_port = free_port();
    let inactive_single_config_port = free_port();
    let mut unmanaged = spawn_sigterm_resistant_multi_listener([target_port, sibling_port]);
    let single_port_config = write_config_with_server_b_enabled(
        &root,
        "single.v3.toml",
        [target_port, inactive_single_config_port],
        false,
    );
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let start = managed_test_command(binary, &state_root)
        .args(["server", "start", "--config"])
        .arg(&single_port_config)
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "200")
        .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "200")
        .output()
        .unwrap();
    let foreground_start = managed_test_command(binary, &state_root)
        .args(["start", "--snapall", "--config"])
        .arg(&single_port_config)
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .env("ROUTECODEX_V3_STOP_TIMEOUT_MS", "200")
        .env("ROUTECODEX_V3_KILL_TIMEOUT_MS", "200")
        .output()
        .unwrap();
    let target_still_open = TcpStream::connect(("127.0.0.1", target_port)).is_ok();
    let sibling_still_open = TcpStream::connect(("127.0.0.1", sibling_port)).is_ok();
    let stderr = String::from_utf8_lossy(&start.stderr).to_string();

    let _ = unmanaged.kill();
    let _ = unmanaged.wait();
    wait_port(target_port, false);
    wait_port(sibling_port, false);

    assert!(
        !start.status.success(),
        "start must fail explicitly instead of killing an unmanaged multi-port PID"
    );
    assert!(!foreground_start.status.success());
    assert!(
        !String::from_utf8_lossy(&foreground_start.stdout).contains("Server started"),
        "foreground start must report success only after binding listeners"
    );
    assert!(
        stderr.contains("refusing to signal listener PID")
            && stderr.contains("non-target listener ports"),
        "start must expose the scoped PID refusal, got:\n{stderr}"
    );
    assert!(
        target_still_open,
        "target port must remain owned by the unmanaged process after scoped refusal"
    );
    assert!(
        sibling_still_open,
        "sibling port must not be stopped when only one target port is configured"
    );
}

#[test]
fn status_public_entry_keeps_reporting_running_after_config_content_changes() {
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
    for port in ports {
        wait_port(port, true);
    }

    let running = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        running.status.success(),
        "{}",
        String::from_utf8_lossy(&running.stderr)
    );
    let running_record: Value = serde_json::from_slice(&running.stdout).unwrap();
    assert_eq!(running_record["state"], "running");
    let live_instance_id = running_record["instance_id"].as_str().unwrap().to_string();

    // Edit the managed config content on disk while the runtime keeps serving the
    // declaration it published. The instance identity derives from the config content, so
    // the derived identity now differs from the live one; status must not claim stopped.
    let original_config = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{original_config}\n# isolated config drift\n"),
    )
    .unwrap();

    let drifted = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        drifted.status.success(),
        "{}",
        String::from_utf8_lossy(&drifted.stderr)
    );
    let drifted_record: Value = serde_json::from_slice(&drifted.stdout).unwrap();
    assert_eq!(
        drifted_record["state"], "running",
        "a live runtime must not be reported as stopped: {drifted_record}"
    );
    assert_eq!(
        drifted_record["instance_id"],
        live_instance_id.as_str(),
        "status must name the instance that is actually serving: {drifted_record}"
    );
    assert!(
        drifted_record["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("config changed on disk"),
        "status must explain the drift: {drifted_record}"
    );

    let human = run_top_level(binary, &state_root, &config, "status");
    assert!(
        human.status.success(),
        "{}",
        String::from_utf8_lossy(&human.stderr)
    );
    let human_stdout = String::from_utf8_lossy(&human.stdout);
    assert!(
        human_stdout.contains("[RouteCodexV3] Status state=running instance="),
        "{human_stdout}"
    );
    assert!(
        !human_stdout.contains("listeners refuse client requests"),
        "{human_stdout}"
    );

    // Restore the exact original config so the subsequent stop targets the live identity.
    fs::write(&config, original_config).unwrap();
    let stop = run(binary, &state_root, &config, "stop");
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_stop_stdout(&stop, "server stop");
    for port in ports {
        wait_port(port, false);
    }

    let stopped = run_status_json_top_level(binary, &state_root, &config);
    assert!(
        stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    let stopped_record: Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(
        stopped_record["state"], "stopped",
        "a genuinely stopped runtime must still report stopped: {stopped_record}"
    );
}

#[test]
fn top_level_daemon_start_watch_restart_stop() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let raw_config = write_config_with_debug(&root, ports, true, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");

    let temp_dir = root.path().join("tmp");
    fs::create_dir_all(&temp_dir).unwrap();
    // 1. `rcc start` from an unrelated CWD (`/`) starts daemon in background and returns.
    let start = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .args(["start", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(
        start.status.success(),
        "daemon start failed: {}{}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    assert_eq!(last_json(&start)["state"], "running");
    for port in ports {
        wait_port(port, true);
    }

    send_responses_dry_run_request(ports[0], "daemon-watch-alpha", root.path());

    // 2. `rcc watch` connects to the daemon log and prints the request output.
    let mut watch_child = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .args(["watch", "--no-wait", "-n", "100", "--config"])
        .arg(&raw_config)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));

    // 3. `rcc restart` stops & starts the daemon while running.
    let restart = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .args(["restart", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(
        restart.status.success(),
        "daemon restart failed: {}{}",
        String::from_utf8_lossy(&restart.stdout),
        String::from_utf8_lossy(&restart.stderr)
    );
    assert_eq!(last_json(&restart)["state"], "running");

    // 4. `rcc stop` stops the daemon; `--no-wait` watch exits cleanly.
    let stop = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .args(["stop", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(
        stop.status.success(),
        "daemon stop failed: {}{}",
        String::from_utf8_lossy(&stop.stdout),
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(last_json(&stop)["state"], "stopped");

    assert!(
        wait_for_child_exit(&mut watch_child, Duration::from_secs(5)),
        "watch --no-wait must exit after daemon stops"
    );
    let watch_out = watch_child.wait_with_output().unwrap();
    let watch_stdout = strip_ansi(&String::from_utf8_lossy(&watch_out.stdout));
    assert!(
        watch_stdout.contains("[RouteCodexV3] Watching daemon state=running")
            && watch_stdout.contains("[/v1/responses]")
            && watch_stdout.contains("[RouteCodexV3] Daemon state=stopped"),
        "watch output missing expected daemon/request lines:\n{watch_stdout}"
    );

    // 5. `rcc restart` when stopped also brings the daemon back up.
    let restart_from_stopped = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .args(["restart", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(
        restart_from_stopped.status.success(),
        "restart from stopped failed: {}{}",
        String::from_utf8_lossy(&restart_from_stopped.stdout),
        String::from_utf8_lossy(&restart_from_stopped.stderr)
    );
    assert_eq!(last_json(&restart_from_stopped)["state"], "running");

    let final_stop = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .args(["stop", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(final_stop.status.success());
}

#[test]
fn top_level_watch_follows_cross_declaration_exec_restart() {
    let _guard = lifecycle_test_guard();
    let root = TempDir::new().unwrap();
    let state_root = root.path().join("state");
    let ports = [free_port(), free_port()];
    let raw_config = write_config_with_debug(&root, ports, true, false);
    let binary = env!("CARGO_BIN_EXE_rccv3");
    let temp_dir = root.path().join("tmp");
    fs::create_dir_all(&temp_dir).unwrap();

    let start = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .args(["start", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(
        start.status.success(),
        "daemon start failed: {}{}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    let old_instance = last_json(&start)["instance_id"]
        .as_str()
        .unwrap()
        .to_string();
    for port in ports {
        wait_port(port, true);
    }

    // Mutate the config file content so exec restart adopts a new declaration/instance_id.
    let updated_config = format!(
        "{}\n# cross-declaration-log-retarget\n",
        fs::read_to_string(&raw_config).unwrap()
    );
    fs::write(&raw_config, updated_config).unwrap();

    let restart = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .env("V3_MANAGED_TEST_KEY", SECRET)
        .args(["restart", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(
        restart.status.success(),
        "daemon restart failed: {}{}",
        String::from_utf8_lossy(&restart.stdout),
        String::from_utf8_lossy(&restart.stderr)
    );
    let new_instance = last_json(&restart)["instance_id"]
        .as_str()
        .unwrap()
        .to_string();

    send_responses_dry_run_request(ports[0], "retargeted-log-probe", root.path());

    let mut watch_child = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .args(["watch", "--no-wait", "-n", "100", "--config"])
        .arg(&raw_config)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));

    let stop = managed_test_command(binary, &state_root)
        .current_dir("/")
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .env("TMPDIR", &temp_dir)
        .env("TMP", &temp_dir)
        .env("TEMP", &temp_dir)
        .args(["stop", "--config"])
        .arg(&raw_config)
        .output()
        .unwrap();
    assert!(stop.status.success());

    assert!(
        wait_for_child_exit(&mut watch_child, Duration::from_secs(5)),
        "watch --no-wait must exit after daemon stops"
    );
    let watch_out = watch_child.wait_with_output().unwrap();
    let watch_stdout = strip_ansi(&String::from_utf8_lossy(&watch_out.stdout));
    assert!(
        watch_stdout.contains("[/v1/responses]") && watch_stdout.contains("retargeted-log-probe"),
        "old={old_instance} new={new_instance}; watch output missing retargeted request:\n{watch_stdout}"
    );
    let new_log = state_root
        .join("instances")
        .join(&new_instance)
        .join("server.log");
    let new_log_text = fs::read_to_string(&new_log).unwrap_or_default();
    assert!(
        new_log_text.contains("[/v1/responses]"),
        "expected retargeted request inside {} (old={old_instance})",
        new_log.display()
    );
}
