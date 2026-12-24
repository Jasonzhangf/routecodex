use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;
use tokio::sync::{Mutex, MutexGuard};

#[cfg(unix)]
#[path = "../../routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

/// Tests mutate process environment variables under one async-aware lock.
pub(crate) struct TestEnvLock(Mutex<()>);

impl TestEnvLock {
    const fn new() -> Self {
        Self(Mutex::const_new(()))
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, ()>, std::convert::Infallible> {
        Ok(self.0.blocking_lock())
    }

    pub(crate) async fn lock_async(&self) -> MutexGuard<'_, ()> {
        self.0.lock().await
    }
}

pub(crate) static TEST_ENV_LOCK: TestEnvLock = TestEnvLock::new();
pub(crate) const TEST_HOOKS_INSTALL_RECORD_ENV: &str = "ROUTECODEX_HOOKS_INSTALL_RECORD";

#[cfg(unix)]
mod codex_sample_persistence;
mod control_plane_accept;
mod hooks_lifecycle;
mod restart_plan;
mod runtime_fd_limit;

#[test]
fn managed_config_ephemeral_detection_covers_system_temp_roots() {
    // Codex-managed orphans were observed under both the caller TMPDIR
    // (`/private/var/folders/.../T/...`) and the fixed `/private/tmp/...` root,
    // so both must select the managed-child watchdog.
    #[cfg(target_os = "macos")]
    assert!(managed_config_is_ephemeral(Path::new(
        "/private/tmp/rc-ab/config.toml"
    )));
    #[cfg(target_os = "macos")]
    assert!(managed_config_is_ephemeral(Path::new(
        "/private/var/folders/rc/T/rc-ab/config.toml"
    )));
    assert!(managed_config_is_ephemeral(
        &std::env::temp_dir().join("rc-mmx/config.toml")
    ));
    let real_temp = TempDir::new().unwrap();
    assert!(managed_config_is_ephemeral(
        &real_temp.path().join("config.toml")
    ));
    assert!(!managed_config_is_ephemeral(Path::new(
        "/etc/routecodex/config.toml"
    )));
    assert!(!managed_config_is_ephemeral(Path::new(
        "/Volumes/extension/.rcc/config.toml"
    )));
}

#[test]
fn control_client_disconnect_is_not_a_managed_runtime_failure() {
    assert!(is_control_client_disconnect(&std::io::Error::new(
        std::io::ErrorKind::BrokenPipe,
        "control client closed",
    )));
    assert!(is_control_client_disconnect(&std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "control client closed",
    )));
    assert!(is_control_client_disconnect(&std::io::Error::new(
        std::io::ErrorKind::ConnectionReset,
        "control client closed",
    )));
    assert!(!is_control_client_disconnect(&std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "control socket denied",
    )));
}

#[tokio::test]
async fn control_response_broken_pipe_is_nonfatal() {
    let (mut server, client) = UnixStream::pair().unwrap();
    drop(client);
    let response = ControlResponse {
        schema_version: SCHEMA_VERSION,
        instance_id: "v3-test".to_string(),
        accepted: true,
        state: V3ManagedRunState::Running,
        message: "identity verified".to_string(),
    };
    assert!(!write_control_response(&mut server, &response)
        .await
        .unwrap());
}

#[tokio::test]
#[cfg(unix)]
async fn failed_hooks_stop_completes_main_lifecycle_and_reports_degraded_cleanup() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (config, executable, state) = fixture_with_port(&root, port);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, manifest) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    let socket_path = instance_dir.join("managed-control.sock");
    fs::write(instance_dir.join("pid.cache"), "managed-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "managed-control").unwrap();
    fs::write(&socket_path, "managed-socket").unwrap();
    let process_record_path = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE);
    fs::write(&process_record_path, "sidecar-process").unwrap();
    let sidecar_child = tokio::process::Command::new("true").spawn().unwrap();
    let sidecar = V3HooksSidecarProcess::for_test(sidecar_child, 0, process_record_path.clone());
    let handle = routecodex_v3_server::spawn_v3_server_aggregate(manifest)
        .await
        .unwrap();

    shutdown_managed_runtime(
        &instance_dir,
        &declaration,
        "fixture-nonce",
        &socket_path,
        handle,
        V3HooksSidecarSupervisor::from_startup(
            instance_dir.clone(),
            tokio::spawn(async move { Ok(Some(sidecar)) }),
        ),
    )
    .await
    .unwrap();

    let status: V3ManagedStatusRecord = read_json(&instance_dir.join("status.json")).unwrap();
    assert_eq!(status.state, V3ManagedRunState::Stopped);
    assert!(status
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("process group id is invalid")));
    assert!(!instance_dir.join("pid.cache").exists());
    assert!(!instance_dir.join("control.json").exists());
    assert!(!socket_path.exists());
    assert!(process_record_path.exists());
}

#[tokio::test]
#[cfg(unix)]
async fn native_exec_failure_retains_aggregate_and_hooks_owner() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    struct HomeReset(Option<std::ffi::OsString>);
    impl Drop for HomeReset {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
        }
    }
    let _home = HomeReset(std::env::var_os("HOME"));
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    std::env::set_var("HOME", home);
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (config, executable, state) = fixture_with_port_selection(&root, port, true);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, manifest) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    let socket_path = instance_dir.join("managed-control.sock");
    let pid = V3ManagedPidCache {
        retained_control: None,
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        pid: std::process::id(),
        start_nonce: "test-nonce".into(),
        started_at_epoch_ms: epoch_ms(),
        process_start_token: process_start_token(std::process::id()).unwrap(),
    };
    write_json_atomic(&instance_dir.join("pid.cache"), &pid).unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: declaration.instance_id.clone(),
            start_nonce: pid.start_nonce.clone(),
            socket_path: socket_path.display().to_string(),
        },
    )
    .unwrap();
    fs::write(&socket_path, "managed-socket").unwrap();
    let process_record_path = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE);
    fs::write(&process_record_path, "sidecar-process").unwrap();
    let restart_plan_path = instance_dir.join(RESTART_PLAN_FILE);
    fs::write(&restart_plan_path, "restart-plan").unwrap();
    let sidecar_child = tokio::process::Command::new("true").spawn().unwrap();
    let sidecar = V3HooksSidecarProcess::for_test(sidecar_child, 0, process_record_path.clone());
    let handle = routecodex_v3_server::spawn_v3_server_aggregate_with_admin(
        manifest,
        None,
        Some(config.clone()),
    )
    .await
    .unwrap();
    let control_paths = routecodex_v3_config::v3_active_key_control_paths(&config, "test").unwrap();
    let control_before = control_paths.read().unwrap();
    let restart_plan = ControlRestartPlan {
        control_instance_id: declaration.instance_id.clone(),
        control_start_nonce: "test-nonce".into(),
        declaration: declaration.clone(),
        executable_path: root.path().join("missing-replacement"),
        snapshots: false,
        snapshot_direct: false,
        snapshot_stages: None,
        sse_dump: false,
    };

    let supervisor = V3HooksSidecarSupervisor::from_startup(
        instance_dir.clone(),
        tokio::spawn(async move { Ok(Some(sidecar)) }),
    );
    let (stream, peer) = UnixStream::pair().unwrap();
    let error =
        restart_managed_runtime_in_place(&instance_dir, &handle, restart_plan, false, &stream)
            .await
            .unwrap_err();

    let listener_preserved = !listener_set_is_available(&declaration.listeners);
    let managed_files_preserved = [
        instance_dir.join("pid.cache"),
        instance_dir.join("control.json"),
        socket_path,
        process_record_path,
        restart_plan_path,
    ]
    .iter()
    .all(|path| path.exists());
    let staged_artifacts_absent = [
        FRONT_HANDOFF_FILE,
        PROVIDER_HANDOFF_FILE,
        EXEC_RESTART_DECLARATION_FILE,
    ]
    .iter()
    .all(|name| !instance_dir.join(name).exists());
    let control_after = control_paths.read().unwrap();
    let status = active_control_roundtrip(
        handle.listeners[0].addr,
        "GET",
        "/_routecodex/selection/active-keys",
        None,
    )
    .await;
    let release = active_control_roundtrip(handle.listeners[0].addr, "POST", "/_routecodex/selection/active-keys/release",
        Some(serde_json::json!({"routing_group_id":"default","pool_id":"default","provider_id":"test","interface_id":"default","model_id":"test","auth_alias":"key"}))).await;
    let close = handle.shutdown().await;
    let sidecar_closed = supervisor.stop().await.is_err();
    let control_record_absent =
        matches!(control_paths.read(),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
    drop(stream);
    drop(peer);
    root.close().unwrap();
    assert!(
        error.to_string().contains("No such file"),
        "restart must report native exec failure, got {error}"
    );
    assert!(listener_preserved && managed_files_preserved && staged_artifacts_absent);
    assert!(close.is_empty() && sidecar_closed && control_record_absent);
    assert_eq!(
        control_before, control_after,
        "native exec failure must preserve exact original control ownership"
    );
    assert_eq!(status.unwrap().0, 200);
    assert_eq!(release.unwrap().0, 200);
}

#[cfg(unix)]
async fn active_control_roundtrip(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<(u16, serde_json::Value), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let operation = async {
        let mut stream = tokio::net::TcpStream::connect(address)
            .await
            .map_err(|e| e.to_string())?;
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        stream.write_all(format!("{method} {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.map_err(|e|e.to_string())?;
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .map_err(|e| e.to_string())?;
        let split = response
            .windows(4)
            .position(|b| b == b"\r\n\r\n")
            .ok_or("missing HTTP headers")?;
        let head = String::from_utf8_lossy(&response[..split]);
        let status = head
            .split_whitespace()
            .nth(1)
            .ok_or("missing HTTP status")?
            .parse::<u16>()
            .map_err(|e| e.to_string())?;
        let body = serde_json::from_slice(&response[split + 4..]).map_err(|e| e.to_string())?;
        Ok((status, body))
    };
    tokio::time::timeout(Duration::from_secs(5), operation)
        .await
        .map_err(|_| "active control HTTP timeout".to_string())?
}

fn exited_test_cache(declaration: &V3ManagedInstanceDeclaration, nonce: &str) -> V3ManagedPidCache {
    let mut child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let token = process_start_token(child.id()).unwrap().unwrap();
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    V3ManagedPidCache {
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        pid: child.id(),
        start_nonce: nonce.into(),
        retained_control: None,
        started_at_epoch_ms: epoch_ms(),
        process_start_token: Some(token),
    }
}

fn publish_exited_test_owner(dir: &Path, declaration: &V3ManagedInstanceDeclaration) {
    let cache = exited_test_cache(declaration, "exited");
    let control = V3ManagedControlRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: cache.instance_id.clone(),
        start_nonce: cache.start_nonce.clone(),
        socket_path: managed_control_socket_path(&cache.instance_id)
            .display()
            .to_string(),
    };
    write_json_atomic(&dir.join("pid.cache"), &cache).unwrap();
    write_json_atomic(&dir.join("control.json"), &control).unwrap();
}

#[tokio::test]
#[cfg(unix)]
async fn live_persisted_hooks_group_does_not_block_reaping_running_runtime_control() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    ensure_private_dir(&instance_dir).unwrap();
    fs::write(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE),
        r#"{"schema_version":1,"process_group_id":0}"#,
    )
    .unwrap();
    let mut child = tokio::process::Command::new("sh")
        .arg("-c")
        .arg("while :; do sleep 1; done")
        .process_group(0)
        .spawn()
        .unwrap();
    let process_group_id = child.id().unwrap() as libc::pid_t;
    fs::write(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE),
        format!(
            r#"{{"schema_version":1,"process_group_id":{process_group_id},"leader_pid":{process_group_id},"leader_start_token":"{}"}}"#,
            process_start_token(process_group_id as u32).unwrap().unwrap()
        ),
    )
    .unwrap();
    let expected = managed_test_declaration(
        "live-hooks-group",
        &root.path().join("config.v3.toml"),
        "digest",
        "/tmp/rccv3",
        45_557,
    );
    write_json_atomic(&instance_dir.join("instance.json"), &expected).unwrap();
    write_status(
        &instance_dir,
        &expected.instance_id,
        V3ManagedRunState::Running,
        Some("stale running state".to_string()),
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &exited_test_cache(&expected, "stale"),
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: expected.instance_id.clone(),
            socket_path: managed_control_socket_path(&expected.instance_id)
                .display()
                .to_string(),
            start_nonce: "stale".to_string(),
        },
    )
    .unwrap();

    reap_inactive_runtime_files(&instance_dir, &expected).unwrap();

    assert!(!instance_dir.join("pid.cache").exists());
    assert!(!instance_dir.join("control.json").exists());
    assert!(instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert_eq!(unsafe { libc::kill(-process_group_id, libc::SIGKILL) }, 0);
    let _ = child.wait().await;
}

#[tokio::test]
#[cfg(unix)]
async fn live_hooks_group_does_not_block_forced_stop() {
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    ensure_private_dir(&instance_dir).unwrap();
    let mut child = tokio::process::Command::new("/bin/sleep")
        .arg("60")
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .unwrap();
    let process_group_id = child.id().unwrap() as libc::pid_t;
    fs::write(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE),
        format!(
            r#"{{"schema_version":1,"process_group_id":{process_group_id},"leader_pid":{process_group_id},"leader_start_token":"{}"}}"#,
            process_start_token(process_group_id as u32).unwrap().unwrap()
        ),
    )
    .unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let declaration = managed_test_declaration(
        "forced-stop-live-hooks",
        &root.path().join("config.v3.toml"),
        "digest",
        "/tmp/rccv3",
        listener.local_addr().unwrap().port(),
    );

    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Stopped,
        Some("original shutdown detail".into()),
    )
    .unwrap();
    let baseline = fs::read(instance_dir.join("status.json")).unwrap();
    let hooks = fs::read(instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE)).unwrap();
    drop(listener);
    let status = V3ManagedLifecycle::with_state_root(
        root.path().join("config.v3.toml"),
        root.path().join("state"),
    )
    .force_stop_after_graceful_timeout(&instance_dir, &declaration)
    .await;
    let retained = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists();
    assert!(pid_is_alive(process_group_id as u32));
    assert!(hooks_sidecar_process_group_is_alive(&instance_dir).unwrap());
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    let status = status.unwrap();

    assert_eq!(
        fs::read(instance_dir.join("status.json")).unwrap(),
        baseline
    );
    assert_eq!(
        status.updated_at_epoch_ms,
        serde_json::from_slice::<V3ManagedStatusRecord>(&baseline)
            .unwrap()
            .updated_at_epoch_ms
    );
    assert_eq!(
        fs::read(instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE)).unwrap(),
        hooks
    );
    assert_eq!(status.state, V3ManagedRunState::Stopped);
    assert!(status
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("hooks sidecar cleanup incomplete")));
    assert!(retained);
    assert!(status
        .detail
        .as_deref()
        .unwrap()
        .contains("without signal delivery"));
}

#[tokio::test]
async fn bare_no_delivery_requires_verified_stopped_baseline() {
    let root = TempDir::new().unwrap();
    let config = root.path().join("config.v3.toml");
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let declaration =
        managed_test_declaration("bare-no-delivery", &config, "digest", "/tmp/rccv3", port);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, root.path());
    let dir = lifecycle.instance_dir(&declaration.instance_id);
    ensure_private_dir(&dir).unwrap();
    write_json_atomic(&dir.join("instance.json"), &declaration).unwrap();
    for state in [
        None,
        Some(V3ManagedRunState::Failed),
        Some(V3ManagedRunState::Stopped),
    ] {
        if let Some(state) = state {
            write_status(
                &dir,
                &declaration.instance_id,
                state,
                Some("original outcome".into()),
            )
            .unwrap();
        }
        let path = dir.join("status.json");
        let before = fs::read(&path).ok();
        if state == Some(V3ManagedRunState::Stopped) {
            let mut foreign = declaration.clone();
            foreign.config_digest.push_str("-changed");
            write_json_atomic(&dir.join("instance.json"), &foreign).unwrap();
        }
        let result = lifecycle
            .force_stop_after_graceful_timeout(&dir, &declaration)
            .await;
        assert!(result.is_err(), "unexpected bare publication {result:?}");
        assert_eq!(fs::read(path).ok(), before);
    }
}

#[tokio::test]
#[cfg(unix)]
async fn stale_identity_mismatch_hooks_group_does_not_block_runtime_reap() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    ensure_private_dir(&instance_dir).unwrap();
    let mut child = tokio::process::Command::new("sh")
        .arg("-c")
        .arg("while :; do sleep 1; done")
        .process_group(0)
        .spawn()
        .unwrap();
    let process_group_id = child.id().unwrap() as libc::pid_t;
    // Persist a record whose leader token does not match the live group, so
    // the strict probe cannot attribute the group to this instance. The
    // lifecycle must not be blocked by the foreign group.
    fs::write(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE),
        format!(
            r#"{{"schema_version":1,"process_group_id":{process_group_id},"leader_pid":{process_group_id},"leader_start_token":"not-the-anchor-token"}}"#,
        ),
    )
    .unwrap();
    let expected = managed_test_declaration(
        "stale-hooks-group",
        &root.path().join("config.v3.toml"),
        "digest",
        "/tmp/rccv3",
        45_558,
    );
    write_json_atomic(&instance_dir.join("instance.json"), &expected).unwrap();
    write_status(
        &instance_dir,
        &expected.instance_id,
        V3ManagedRunState::Failed,
        Some("prior run failed".to_string()),
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &exited_test_cache(&expected, "stale"),
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: expected.instance_id.clone(),
            socket_path: managed_control_socket_path(&expected.instance_id)
                .display()
                .to_string(),
            start_nonce: "stale".to_string(),
        },
    )
    .unwrap();

    reap_inactive_runtime_files(&instance_dir, &expected).unwrap();

    // The foreign group must be untouched. The main runtime caches are reaped
    // so startup can proceed, but the uncertain hooks record is preserved for
    // an explicit next-start/operator cleanup decision.
    assert_eq!(unsafe { libc::kill(-process_group_id, 0) }, 0);
    assert!(instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert!(!instance_dir.join("pid.cache").exists());
    assert!(!instance_dir.join("control.json").exists());
    assert_eq!(unsafe { libc::kill(-process_group_id, libc::SIGKILL) }, 0);
    let _ = child.wait().await;
}

#[test]
fn unavailable_hook_detail_survives_a_running_status_update() {
    assert_eq!(
        append_status_detail(
            Some("hooks_unavailable:crashed: hooks sidecar exited before readiness"),
            "released listener ports 45499".to_string(),
        ),
        "hooks_unavailable:crashed: hooks sidecar exited before readiness; released listener ports 45499"
    );
    assert_eq!(
        append_status_detail(None, "released listener ports 45499".to_string()),
        "released listener ports 45499"
    );
}

#[test]
fn pending_exec_restart_diagnostic_survives_starting_status_read() {
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    ensure_private_dir(&instance_dir).unwrap();
    let instance_id = "v3-pending-restart-diagnostic";
    let detail = "codex sample persistence shutdown failed during exec restart: request=req-7 file=request.json reason=permission denied";
    write_status(
        &instance_dir,
        instance_id,
        V3ManagedRunState::Starting,
        Some(format!("exec restart accepted; {detail}")),
    )
    .unwrap();

    assert_eq!(
        read_pending_startup_detail(&instance_dir, instance_id).unwrap(),
        Some(detail.to_string())
    );

    write_status(
        &instance_dir,
        instance_id,
        V3ManagedRunState::Starting,
        Some("exec restart accepted".to_string()),
    )
    .unwrap();
    assert_eq!(
        read_pending_startup_detail(&instance_dir, instance_id).unwrap(),
        None,
        "the generic legacy restart marker must not become a persistent running detail"
    );

    write_status(
        &instance_dir,
        instance_id,
        V3ManagedRunState::Running,
        Some(detail.to_string()),
    )
    .unwrap();
    assert_eq!(
        read_pending_startup_detail(&instance_dir, instance_id).unwrap(),
        None,
        "the next normal child start must not replay a consumed startup diagnostic"
    );
}

fn fixture(root: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    fixture_with_port(root, 45499)
}

fn fixture_with_port(root: &TempDir, port: u16) -> (PathBuf, PathBuf, PathBuf) {
    fixture_with_port_selection(root, port, false)
}

fn fixture_with_port_selection(
    root: &TempDir,
    port: u16,
    active: bool,
) -> (PathBuf, PathBuf, PathBuf) {
    let config = root.path().join("config.v3.toml");
    let executable = std::env::current_exe().unwrap();
    let state = root.path().join("state");
    let strategy = if active { "active_queue" } else { "priority" };
    let active = if active {
        "active_keys = {members=[{provider=\"test\",alias=\"key\"}],retries=3,on_failure=\"hold\"}"
    } else {
        ""
    };
    fs::write(
        &config,
        format!(
            r#"version = 3
[servers.test]
bind = "127.0.0.1"
port = {}
routing_group = "default"
endpoints = ["responses"]
[providers.test]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_LIFECYCLE_TEST_KEY" }}] }}
[providers.test.models.test]
wire_name = "test"
capabilities = ["text"]
[route_groups.default.pools.default]
selection = {{ strategy = "{strategy}" }}
{active}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#,
            port
        ),
    )
    .unwrap();
    (config, executable, state)
}

#[test]
fn declaration_includes_enabled_admin_webui_listener() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    std::env::remove_var("ROUTECODEX_V3_ADMIN_BIND");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture_with_port(&root, 45499);
    let mut raw = fs::read_to_string(&config).unwrap();
    raw.push_str(
        r#"
[admin_webui]
enabled = true
bind = "127.0.0.1"
port = 45498
"#,
    );
    fs::write(&config, raw).unwrap();
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    assert!(
        declaration.listeners.iter().any(|listener| {
            listener.server_id == "admin_webui"
                && listener.bind == "127.0.0.1"
                && listener.port == 45498
        }),
        "declaration must include enabled admin_webui listener: {:?}",
        declaration.listeners
    );
}

fn free_business_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn admin_isolated_listeners(
    business_port: u16,
    admin_port: u16,
) -> Vec<V3ManagedListenerDeclaration> {
    vec![
        V3ManagedListenerDeclaration {
            server_id: "responses_v3".to_string(),
            bind: "127.0.0.1".to_string(),
            port: business_port,
        },
        V3ManagedListenerDeclaration {
            server_id: "admin_webui".to_string(),
            bind: "127.0.0.1".to_string(),
            port: admin_port,
        },
    ]
}

/// An admin_webui listener that cannot bind is optional. Its occupied port
/// must not be classified as business unavailability, otherwise a managed
/// start refuses to run even though every business listener is free.
#[test]
fn issue850e916_admin_only_occupancy_is_not_business_unavailability() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let business_port = free_business_port();
    let admin_placeholder = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let admin_port = admin_placeholder.local_addr().unwrap().port();
    let mut declaration = managed_test_declaration(
        "admin-only-availability",
        Path::new("/tmp/rccv3-850e916/config.v3.toml"),
        "digest",
        "/tmp/rccv3",
        business_port,
    );
    declaration.listeners = admin_isolated_listeners(business_port, admin_port);

    assert!(
        listener_set_is_available(&declaration.listeners),
        "an occupied admin_webui port must not make the business listener set unavailable: {:?}",
        declaration.listeners
    );
    assert!(
        occupied_listener_ports(&declaration.listeners).is_empty(),
        "an occupied admin_webui port must not appear as an occupied business port: {:?}",
        occupied_listener_ports(&declaration.listeners)
    );
}

/// Residual discovery feeds the scoped signaling path. A previous instance
/// that only overlaps on the optional admin listener must never be harvested
/// as a business residual process. The second group covers the symmetric
/// case: the target business port equals the port that the other instance
/// declares only as its optional admin_webui listener.
#[test]
fn issue850e916_admin_only_occupancy_is_excluded_from_residual_pids() {
    struct ChildGuard(std::process::Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let business_port = free_business_port();
    let admin_placeholder = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let admin_port = admin_placeholder.local_addr().unwrap().port();
    let mut target = managed_test_declaration(
        "admin-only-residual-target",
        Path::new("/tmp/rccv3-850e916/config.v3.toml"),
        "digest",
        "/tmp/rccv3",
        business_port,
    );
    target.listeners = admin_isolated_listeners(business_port, admin_port);

    let published = V3ManagedInstanceDeclaration {
        listeners: vec![V3ManagedListenerDeclaration {
            server_id: "admin_webui".to_string(),
            bind: "127.0.0.1".to_string(),
            port: admin_port,
        }],
        ..managed_test_declaration(
            "admin-only-residual-previous",
            Path::new("/tmp/rccv3-850e916/config.v3.toml"),
            "digest",
            "/tmp/rccv3",
            admin_port,
        )
    };
    let instance_dir = state.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();

    let residual = std::process::Command::new("sleep")
        .arg("300")
        .spawn()
        .expect("spawn residual process");
    let residual_pid = residual.id();
    let _residual = ChildGuard(residual);
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            pid: residual_pid,
            start_nonce: "admin-only-residual".to_string(),
            retained_control: None,
            started_at_epoch_ms: epoch_ms(),
            process_start_token: Some(process_start_token(residual_pid).unwrap().unwrap()),
        },
    )
    .unwrap();

    let discovered = instance_residual_pids_for_listener_set(&state, &target.listeners)
        .expect("residual discovery must succeed");
    assert!(
        discovered.is_empty(),
        "an admin-only overlap must not be reported as a business residual: {discovered:?}"
    );

    // Second group: the target's business port is exactly the port that the
    // other instance declares only as its optional admin_webui listener, and
    // that instance declares no business listener at all. Both sides must be
    // judged by declaration semantics (server_id), never by port-number
    // guessing.
    {
        let root = TempDir::new().unwrap();
        let state = root.path().join("state");
        // Bind the admin placeholder first so the free business port cannot
        // collide with the already-bound admin port.
        let admin_placeholder = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let target_admin_port = admin_placeholder.local_addr().unwrap().port();
        let target_business_port = free_business_port();
        assert_ne!(
            target_admin_port, target_business_port,
            "business and admin listeners must own distinct ports"
        );
        let mut target = managed_test_declaration(
            "admin-port-overlaps-business-target",
            Path::new("/tmp/rccv3-850e916/config.v3.toml"),
            "digest",
            "/tmp/rccv3",
            target_business_port,
        );
        target.listeners = admin_isolated_listeners(target_business_port, target_admin_port);

        let published = V3ManagedInstanceDeclaration {
            listeners: vec![V3ManagedListenerDeclaration {
                server_id: "admin_webui".to_string(),
                bind: "127.0.0.1".to_string(),
                port: target_business_port,
            }],
            ..managed_test_declaration(
                "admin-port-overlaps-business-previous",
                Path::new("/tmp/rccv3-850e916/config.v3.toml"),
                "digest",
                "/tmp/rccv3",
                target_business_port,
            )
        };
        let instance_dir = state.join("instances").join(&published.instance_id);
        ensure_private_dir(&instance_dir).unwrap();
        write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();

        let residual = std::process::Command::new("sleep")
            .arg("300")
            .spawn()
            .expect("spawn residual process");
        let residual_pid = residual.id();
        let _residual = ChildGuard(residual);
        write_json_atomic(
            &instance_dir.join("pid.cache"),
            &V3ManagedPidCache {
                schema_version: SCHEMA_VERSION,
                instance_id: published.instance_id.clone(),
                pid: residual_pid,
                start_nonce: "admin-port-overlaps-business".to_string(),
                retained_control: None,
                started_at_epoch_ms: epoch_ms(),
                process_start_token: Some(process_start_token(residual_pid).unwrap().unwrap()),
            },
        )
        .unwrap();

        let discovered = instance_residual_pids_for_listener_set(&state, &target.listeners)
            .expect("residual discovery must succeed");
        assert!(
            discovered.is_empty(),
            "a published admin-only listener on the target business port must not be a business residual: {discovered:?}"
        );
    }

    // ChildGuard terminates only the processes this test spawned.
}

/// An independently verified dead generation needs only its business ports free.
#[test]
fn issue850e916_admin_only_occupancy_does_not_block_orphan_reap() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let business_port = free_business_port();
    let admin_placeholder = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let admin_port = admin_placeholder.local_addr().unwrap().port();
    let mut declaration = managed_test_declaration(
        "admin-only-orphan-reap",
        Path::new("/tmp/rccv3-850e916/config.v3.toml"),
        "digest",
        "/tmp/rccv3",
        business_port,
    );
    declaration.listeners = admin_isolated_listeners(business_port, admin_port);
    let instance_dir = root.path().join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Starting,
        Some("child exited after control publication".to_string()),
    )
    .unwrap();
    let socket_path = managed_control_socket_path(&declaration.instance_id);
    publish_exited_test_owner(&instance_dir, &declaration);
    drop(std::os::unix::net::UnixListener::bind(&socket_path).unwrap());

    reap_inactive_runtime_files(&instance_dir, &declaration)
        .expect("an occupied admin_webui port must not block reaping an orphan control socket");

    assert!(
        !socket_path.exists(),
        "the orphan control socket must be reaped despite admin-only occupancy"
    );
    assert!(!instance_dir.join("control.json").exists());
    let _ = fs::remove_file(socket_path);
}

/// FM-4: the explicit-PID port guard must keep refusing a PID that owns
/// listener ports outside the declared target set. The test drives the guard
/// directly with the test process's own listeners, so it never signals,
/// starts, stops, or touches a foreign PID.
#[test]
fn guard_explicit_listener_pids_rejects_pid_listening_outside_target_ports() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let first = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let second = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let first_port = first.local_addr().unwrap().port();
    let second_port = second.local_addr().unwrap().port();
    assert_ne!(
        first_port, second_port,
        "ephemeral listeners must own distinct ports"
    );
    let target_ports = std::collections::BTreeSet::from([first_port]);

    let error = guard_explicit_listener_pids_are_scoped_to_target_ports(
        &[std::process::id()],
        &target_ports,
    )
    .expect_err("a PID that also listens on a non-target port must be refused");
    assert!(matches!(error, V3LifecycleError::Validation(_)));
    let message = error.to_string();
    assert!(
        message.contains("refusing to signal listener PID")
            && message.contains("non-target listener ports"),
        "the refusal must expose the scoped validation error, got: {message}"
    );
    assert!(
        message.contains(&second_port.to_string()),
        "the refusal must name non-target port {second_port}, got: {message}"
    );

    // The guard only reads the listener table, so both test-owned listeners
    // must keep accepting connections after the refusal.
    for listener in [&first, &second] {
        let address = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(address)
            .expect("guard refusal must not stop the test-owned listener");
        let (accepted, _) = listener
            .accept()
            .expect("guard refusal must not close the test-owned listener");
        drop(accepted);
        drop(client);
    }
}

/// Complement to the admin-only safety cases: a genuinely occupied business
/// port must stay in `occupied_listener_ports`, while an occupied optional
/// admin_webui port must be excluded from that same set.
#[test]
fn issue850e916_occupied_business_port_is_preserved_while_admin_is_excluded() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let business_occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let admin_occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let business_port = business_occupied.local_addr().unwrap().port();
    let admin_port = admin_occupied.local_addr().unwrap().port();
    assert_ne!(
        business_port, admin_port,
        "business and admin listeners must own distinct ports"
    );
    let listeners = admin_isolated_listeners(business_port, admin_port);

    assert_eq!(
        occupied_listener_ports(&listeners),
        std::collections::BTreeSet::from([business_port]),
        "a real business occupation must be preserved while the occupied admin_webui port is excluded"
    );
}

fn managed_test_declaration(
    instance_id: &str,
    config_path: &Path,
    config_digest: &str,
    executable_path: &str,
    port: u16,
) -> V3ManagedInstanceDeclaration {
    V3ManagedInstanceDeclaration {
        schema_version: SCHEMA_VERSION,
        instance_id: instance_id.to_string(),
        config_path: config_path.display().to_string(),
        config_digest: config_digest.to_string(),
        executable_path: executable_path.to_string(),
        listeners: vec![V3ManagedListenerDeclaration {
            server_id: "responses_v3_5555".to_string(),
            bind: "0.0.0.0".to_string(),
            port,
        }],
    }
}

#[test]
fn issue36df127_admin_exception_requires_matching_control_and_process_identity() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let config = root.path().join("config.toml");
    fs::write(&config, "version = 3").unwrap();
    let business = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let admin = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let business_port = business.local_addr().unwrap().port();
    let admin_port = admin.local_addr().unwrap().port();
    let mut declaration =
        managed_test_declaration("v3-guard-test", &config, "digest", "binary", business_port);
    declaration.listeners.push(V3ManagedListenerDeclaration {
        server_id: "admin_webui".to_string(),
        bind: "127.0.0.1".to_string(),
        port: admin_port,
    });
    let instance_dir = root.path().join("instances").join(&declaration.instance_id);
    fs::create_dir_all(&instance_dir).unwrap();
    let pid = std::process::id();
    let cached = V3ManagedPidCache {
        retained_control: None,
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        pid,
        start_nonce: "nonce".into(),
        started_at_epoch_ms: 0,
        process_start_token: process_start_token(pid).unwrap(),
    };
    let mut control = V3ManagedControlRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        socket_path: managed_control_socket_path(&declaration.instance_id)
            .display()
            .to_string(),
        start_nonce: "nonce".into(),
    };
    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_json_atomic(&instance_dir.join("pid.cache"), &cached).unwrap();
    write_json_atomic(&instance_dir.join("control.json"), &control).unwrap();
    let ports = BTreeSet::from([business_port]);
    guard_managed_listener_pids(root.path(), &declaration, &[pid], &ports).unwrap();
    let mut changed_config = declaration.clone();
    changed_config.instance_id = "v3-new-config".into();
    changed_config.config_digest = "new-digest".into();
    guard_managed_listener_pids(root.path(), &changed_config, &[pid], &ports).unwrap();
    changed_config.listeners[1].port = admin_port.wrapping_add(1);
    assert!(guard_managed_listener_pids(root.path(), &changed_config, &[pid], &ports).is_err());
    control.start_nonce = "different".into();
    write_json_atomic(&instance_dir.join("control.json"), &control).unwrap();
    assert!(guard_managed_listener_pids(root.path(), &declaration, &[pid], &ports).is_err());
}

#[test]
fn deterministic_identity_and_unknown_state_fields_fail() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (first, _) = lifecycle.declaration(&executable).unwrap();
    let (second, _) = lifecycle.declaration(&executable).unwrap();
    assert_eq!(first, second);
    let instance_dir = state.join("instances").join(&first.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    fs::write(
        instance_dir.join("status.json"),
        format!(
            r#"{{"schema_version":1,"instance_id":"{}","state":"running","updated_at_epoch_ms":1,"detail":null,"secret":"forbidden"}}"#,
            first.instance_id
        ),
    )
    .unwrap();
    let error = read_json::<V3ManagedStatusRecord>(&instance_dir.join("status.json"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("unknown field"));
}

#[test]
fn operation_lock_is_exclusive_and_auth_handle_is_required() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    std::env::remove_var("V3_LIFECYCLE_TEST_KEY");
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (_, manifest) = lifecycle.declaration(&executable).unwrap();
    assert!(validate_auth_handles(&manifest).is_err());
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(declaration.instance_id);
    let first = acquire_operation_lock(&instance_dir, "first").unwrap();
    assert!(matches!(
        acquire_operation_lock(&instance_dir, "second"),
        Err(V3LifecycleError::OperationLocked(_))
    ));
    drop(first);
    fs::write(
        instance_dir.join("lifecycle.lock"),
        b"operation=start pid=999999\n",
    )
    .unwrap();
    acquire_operation_lock(&instance_dir, "third").unwrap();
}

#[test]
fn lifecycle_accepts_oauth_only_and_keeps_five_field_validation() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (_, mut manifest) = lifecycle.declaration(&executable).unwrap();
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.env = None;
    entry.token_file = None;
    entry.secret_file = None;
    entry.secret_key = None;
    entry.api_key = None;
    entry.oauth_declaration = Some(routecodex_v3_config::V3OAuthDeclaration {
        oauth_source: routecodex_v3_config::V3OAuthSource::CodexAuthJson {
            path: "/tmp/codex-auth.json".to_string(),
        },
        refresh_endpoint: "https://auth.openai.com/oauth/token".to_string(),
        client_id: "app_test_client".to_string(),
        refresh_before_seconds: 300,
        oauth_store: routecodex_v3_config::V3OAuthStore::Memory,
    });
    validate_auth_handles(&manifest).unwrap();

    // Legacy path still requires exactly one of the five-field handle shapes.
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.oauth_declaration = None;
    assert!(matches!(
        validate_auth_handles(&manifest),
        Err(V3LifecycleError::Validation(message))
            if message.contains("has no auth handle")
    ));

    // OAuth mixed with a legacy handle stays rejected.
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.oauth_declaration = Some(routecodex_v3_config::V3OAuthDeclaration {
        oauth_source: routecodex_v3_config::V3OAuthSource::CodexAuthJson {
            path: "/tmp/codex-auth.json".to_string(),
        },
        refresh_endpoint: "https://auth.openai.com/oauth/token".to_string(),
        client_id: "app_test_client".to_string(),
        refresh_before_seconds: 300,
        oauth_store: routecodex_v3_config::V3OAuthStore::Memory,
    });
    entry.api_key = Some("inline-secret".to_string());
    assert!(matches!(
        validate_auth_handles(&manifest),
        Err(V3LifecycleError::Validation(message))
            if message.contains("mixes OAuth with legacy secret handles")
    ));
}

#[test]
fn lifecycle_accepts_api_key_only_and_rejects_mixed_auth_handles() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (_, mut manifest) = lifecycle.declaration(&executable).unwrap();
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.env = None;
    entry.token_file = None;
    entry.api_key = Some("inline-secret".to_string());
    validate_auth_handles(&manifest).unwrap();

    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.env = Some("V3_LIFECYCLE_TEST_KEY".to_string());
    assert!(matches!(
        validate_auth_handles(&manifest),
        Err(V3LifecycleError::Validation(message))
            if message.contains("invalid handle shape")
    ));
}

#[test]
fn auth_handle_modes_keep_each_declared_check() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (_, mut manifest) = lifecycle.declaration(&executable).unwrap();

    // env: declared name must resolve in the process environment.
    std::env::remove_var("V3_LIFECYCLE_ABSENT_KEY");
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.env = Some("V3_LIFECYCLE_ABSENT_KEY".to_string());
    assert!(matches!(
        validate_auth_handles(&manifest),
        Err(V3LifecycleError::Validation(message))
            if message.contains("environment handle V3_LIFECYCLE_ABSENT_KEY is unavailable")
    ));

    // token_file: file must exist and be non-empty.
    let empty_token = root.path().join("empty-token");
    fs::write(&empty_token, b"").unwrap();
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.env = None;
    entry.token_file = Some(empty_token.display().to_string());
    assert!(matches!(
        validate_auth_handles(&manifest),
        Err(V3LifecycleError::Validation(message))
            if message.contains("token-file handle is empty")
    ));

    let filled_token = root.path().join("filled-token");
    fs::write(&filled_token, b"token-value").unwrap();
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.token_file = Some(filled_token.display().to_string());
    validate_auth_handles(&manifest).unwrap();

    // secret_file + secret_key: key must resolve non-empty in the secret file.
    let secret_file = root.path().join("secret-file.toml");
    fs::write(&secret_file, "test.key = \"sk-lifecycle\"\n").unwrap();
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.token_file = None;
    entry.secret_file = Some(secret_file.display().to_string());
    entry.secret_key = Some("test.key".to_string());
    validate_auth_handles(&manifest).unwrap();

    // secret_key alone (no secret_file) is not a declared shape.
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.secret_file = None;
    assert!(matches!(
        validate_auth_handles(&manifest),
        Err(V3LifecycleError::Validation(message))
            if message.contains("invalid handle shape")
    ));

    // api_key alone is always valid.
    let entry = &mut manifest.providers.get_mut("test").unwrap().auth.entries[0];
    entry.secret_key = None;
    entry.api_key = Some("inline-secret".to_string());
    validate_auth_handles(&manifest).unwrap();
}

#[test]
fn state_projection_never_contains_resolved_secret() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret-value");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let rendered = serde_json::to_string(&declaration).unwrap();
    assert!(!rendered.contains("controlled-secret-value"));
    assert!(!rendered.contains("V3_LIFECYCLE_TEST_KEY"));
}

#[test]
fn restart_control_operation_is_explicit_protocol() {
    let request = ControlRequest {
        schema_version: SCHEMA_VERSION,
        instance_id: "v3-test".to_string(),
        start_nonce: "nonce".to_string(),
        operation: ControlOperation::Restart,
        ports: None,
    };
    let plan = V3ManagedRestartPlanRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: "v3-test".to_string(),
        start_nonce: "nonce".to_string(),
        executable_path: "/tmp/rccv3-next".to_string(),
        target_declaration: None,
        snapshots: true,
        snapshot_direct: false,
        snapshot_stages: Some("provider-request".to_string()),
        sse_dump: false,
    };

    let rendered = serde_json::to_string(&request).unwrap();
    let rendered_plan = serde_json::to_string(&plan).unwrap();

    assert!(rendered.contains("\"operation\":\"restart\""));
    assert!(!rendered.contains("/tmp/rccv3-next"));
    assert!(rendered_plan.contains("\"executable_path\":\"/tmp/rccv3-next\""));
    assert!(rendered_plan.contains("\"snapshots\":true"));
    assert!(!rendered_plan.contains("\"snapshot_direct\""));
    assert!(rendered_plan.contains("\"snapshot_stages\":\"provider-request\""));
}

#[test]
fn managed_child_reentry_removes_restart_plan_from_previous_control_identity() {
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(
        &instance_dir.join(RESTART_PLAN_FILE),
        &V3ManagedRestartPlanRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: "v3-test".to_string(),
            start_nonce: "previous-nonce".to_string(),
            executable_path: "/tmp/rccv3-next".to_string(),
            target_declaration: None,
            snapshots: true,
            snapshot_direct: false,
            snapshot_stages: None,
            sse_dump: false,
        },
    )
    .unwrap();

    remove_restart_plan_for_previous_control_identity(&instance_dir, "fresh-nonce").unwrap();

    assert!(
        !instance_dir.join(RESTART_PLAN_FILE).exists(),
        "a successfully re-entered managed child must not retain the consumed restart plan"
    );
}

#[test]
fn restart_without_current_instance_state_fails_without_bootstrap() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let port_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = port_listener.local_addr().unwrap().port();
    drop(port_listener);
    let (config, executable, state) = fixture_with_port(&root, port);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let error = runtime
        .block_on(lifecycle.restart(&executable, Duration::ZERO))
        .unwrap_err();

    assert!(
        matches!(&error, V3LifecycleError::NotRunning(instance_id) if instance_id == &declaration.instance_id),
        "restart without managed truth must report NotRunning before budget expiry, got {error}"
    );
    assert!(
        !instance_dir.join("instance.json").exists(),
        "restart without live managed truth must not publish instance state"
    );
    assert!(
        !instance_dir.join("status.json").exists(),
        "restart without live managed truth must not publish startup status"
    );
}

#[cfg(unix)]
fn write_finite_restart_child_fixture(root: &Path) -> PathBuf {
    let executable = root.join("restart-child.sh");
    fs::write(
        &executable,
        "#!/bin/sh\nprintf 'started\\n' > \"$(dirname \"$0\")/restart-child-started\"\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    executable
}

#[cfg(unix)]
#[test]
fn foreground_exec_failure_preserves_terminal_retry() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (config, _, state) = fixture_with_port(&root, port);
    let executable = write_finite_restart_child_fixture(root.path());
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o600)).unwrap();
    let lifecycle = V3ManagedLifecycle::with_state_root(config, state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let dir = lifecycle.instance_dir(&declaration.instance_id);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let error = rt
        .block_on(lifecycle.start_foreground(&executable))
        .unwrap_err();
    let before: V3ManagedStatusRecord = read_json(&dir.join("status.json")).unwrap();
    let lock = fs::File::open(dir.join("status.lock")).unwrap();
    lock.lock().unwrap();
    let locked = exec_foreground_start(&executable, &declaration, &lifecycle).unwrap_err();
    // Socket, cache and control are all published before the Starting write.
    let child_error = rt
        .block_on(lifecycle.run_managed_child(&executable))
        .unwrap_err();
    let publications_closed = !managed_control_socket_path(&declaration.instance_id).exists()
        && !dir.join("pid.cache").exists()
        && !dir.join("control.json").exists();
    let after: V3ManagedStatusRecord = read_json(&dir.join("status.json")).unwrap();
    drop(lock);
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    root.close().unwrap();
    for failure in [error, locked] {
        assert!(
            matches!(failure, V3LifecycleError::Io(ref e) if e.kind() == std::io::ErrorKind::PermissionDenied),
            "{failure}"
        );
    }
    assert!(matches!(
        before.state,
        V3ManagedRunState::Stopped | V3ManagedRunState::Failed
    ));
    assert_eq!(after, before);
    assert!(
        publications_closed && child_error.to_string().contains("status file lock"),
        "{child_error}"
    );
}

#[test]
fn forced_stop_validates_plan_before_retiring_generation() {
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(config, state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let dir = lifecycle.instance_dir(&declaration.instance_id);
    ensure_private_dir(&dir).unwrap();
    write_json_atomic(&dir.join("instance.json"), &declaration).unwrap();
    publish_exited_test_owner(&dir, &declaration);
    write_status(
        &dir,
        &declaration.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    let cache = fs::read(dir.join("pid.cache")).unwrap();
    let control = fs::read(dir.join("control.json")).unwrap();
    let plan_path = dir.join(RESTART_PLAN_FILE);
    let mut plan = V3ManagedRestartPlanRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        executable_path: declaration.executable_path.clone(),
        start_nonce: "foreign".into(),
        target_declaration: None,
        snapshots: true,
        snapshot_direct: false,
        snapshot_stages: None,
        sse_dump: false,
    };
    write_json_atomic(&plan_path, &plan).unwrap();
    let owner: V3ManagedPidCache = read_json(&dir.join("pid.cache")).unwrap();
    assert!(remove_verified_generation_plan(&dir, &owner, &declaration).is_err());
    let mut release = ForcedRelease::default();
    assert!(forced_stop_custody(&dir, &declaration, &release).is_err());
    assert_eq!(
        read_json::<V3ManagedRestartPlanRecord>(&plan_path).unwrap(),
        plan
    );
    assert_eq!(fs::read(dir.join("pid.cache")).unwrap(), cache);
    assert_eq!(fs::read(dir.join("control.json")).unwrap(), control);
    plan.start_nonce = read_json::<V3ManagedPidCache>(&dir.join("pid.cache"))
        .unwrap()
        .start_nonce;
    write_json_atomic(&plan_path, &plan).unwrap();
    let mut unrelated = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    release
        .dispatch(&dir, &declaration, unrelated.id(), V3LifecycleSignal::Kill)
        .unwrap();
    assert!(!unrelated.wait().unwrap().success());
    assert!(release.generation.is_none());
    assert_eq!(release.signals[0].disposition, SignalDisposition::Delivered);
    assert!(forced_stop_custody(&dir, &declaration, &release).is_err());
    assert_eq!(
        read_json::<V3ManagedRestartPlanRecord>(&plan_path).unwrap(),
        plan
    );
    remove_verified_generation_plan(&dir, &owner, &declaration).unwrap();
    assert!(!plan_path.exists());
    assert_eq!(fs::read(dir.join("pid.cache")).unwrap(), cache);
    assert_eq!(fs::read(dir.join("control.json")).unwrap(), control);
}

#[test]
fn forced_signal_dispatch_reports_actual_outcomes() {
    let signal = V3LifecycleSignal::Kill;
    for pid in [0, std::process::id()] {
        assert_eq!(
            signal_explicit_pid(pid, signal).unwrap().disposition,
            SignalDisposition::Skipped
        );
    }
    assert!(signal_explicit_pid(u32::MAX, signal).is_err());
    let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = child.id();
    let outcome = signal_explicit_pid(pid, signal).unwrap();
    assert!(!child.wait().unwrap().success());
    assert_eq!(outcome.pid, pid);
    assert_eq!(outcome.disposition, SignalDisposition::Delivered);
    assert_eq!(
        signal_explicit_pid(pid, signal).unwrap().disposition,
        SignalDisposition::AlreadyGone
    );
}

#[test]
fn forced_exit_requires_positive_zombie_row() {
    assert!(positive_zombie_row(42, b" 42 Z  \n"));
    assert!(positive_zombie_row(42, b" 42 Z+  \n"));
    for row in [
        b"".as_slice(),
        b"41 Z",
        b"42 S",
        b"42 ZZZ",
        b"42 Z extra",
        b"42 Z\n42 Z",
        b"42 \xff",
    ] {
        assert!(!positive_zombie_row(42, row));
    }
}

#[cfg(unix)]
struct ExitObservationChild(std::process::Child);

#[cfg(unix)]
impl ExitObservationChild {
    fn new() -> Self {
        Self(Command::new("/bin/sleep").arg("30").spawn().unwrap())
    }

    fn cache(&self) -> V3ManagedPidCache {
        let token = process_start_token(self.0.id()).unwrap();
        assert!(token.is_some(), "owned child must have a live generation");
        V3ManagedPidCache {
            retained_control: None,
            schema_version: SCHEMA_VERSION,
            instance_id: "v3-exit-observation".into(),
            pid: self.0.id(),
            start_nonce: "owned-child".into(),
            started_at_epoch_ms: epoch_ms(),
            process_start_token: token,
        }
    }

    fn collect(&mut self) -> std::io::Result<()> {
        if self.0.try_wait()?.is_some() {
            return Ok(());
        }
        self.0.kill()?;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while self.0.try_wait()?.is_none() {
            if std::time::Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("owned child {} was not collected", self.0.id()),
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for ExitObservationChild {
    fn drop(&mut self) {
        if let Err(error) = self.collect() {
            eprintln!("owned exit-observation child cleanup failed: {error}");
        }
    }
}

/// Kernel-level zombie observation, deliberately read straight from the OS so
/// the *premise* of the test below does not depend on the product predicate it
/// is asserting.
///
/// Linux keeps `/proc/<pid>/stat` for a zombie (state `Z`) until the parent
/// reaps it, so a "native row disappeared" premise never holds there. macOS
/// drops the `PROC_PIDTBSDINFO` row for the same state (size `0`); a macOS that
/// instead keeps the row reports `SZOMB`.
#[cfg(unix)]
fn kernel_reports_unreaped_zombie(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some((_, fields)) = stat.rsplit_once(") ") else {
            return false;
        };
        fields.split_whitespace().next() == Some("Z")
    }
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int,
            )
        };
        size == 0
            || (size == std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int
                && info.pbi_status == libc::SZOMB)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        false
    }
}

/// A managed generation that has been terminated but whose parent has not
/// reaped it yet must read as *exited*.
///
/// `kill(pid, 0)` still succeeds for such a zombie because the pid stays in the
/// process table, so the liveness decision has to look one level deeper. The
/// zombie window is detected from the kernel process state itself (`Z` in
/// `/proc/<pid>/stat` on Linux, a vanished `PROC_PIDTBSDINFO` row on macOS),
/// not from a native-row probe: a Linux zombie keeps its `/proc` row, so the
/// start-token probe keeps succeeding through the whole window.
#[cfg(unix)]
#[test]
fn terminated_but_unreaped_generation_reads_as_exited() {
    let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = child.id();
    let cache = V3ManagedPidCache {
        retained_control: None,
        schema_version: SCHEMA_VERSION,
        instance_id: "v3-unreaped-liveness".into(),
        pid,
        start_nonce: "unreaped-window".into(),
        started_at_epoch_ms: epoch_ms(),
        process_start_token: process_start_token(pid).unwrap(),
    };
    assert!(
        cache.process_start_token.is_some(),
        "a running generation must carry a start token"
    );
    assert!(
        !managed_generation_has_exited(&cache).unwrap(),
        "a running generation is not exited"
    );

    // A stopped generation still owns a native row, so it is live, not exited.
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGSTOP) }, 0);
    assert!(
        !managed_generation_has_exited(&cache).unwrap(),
        "a stopped generation is not exited"
    );

    // SIGKILL without reaping: the pid survives in the table so `kill(0)`
    // keeps succeeding, while the kernel reports the process as terminated.
    // That is the zombie window the takeover liveness check must classify as
    // exited.
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let signalled = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
        let zombie = kernel_reports_unreaped_zombie(pid);
        if signalled && zombie {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "child {pid} never reached the unreaped-zombie window: \
             signalled={signalled} zombie={zombie}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        managed_generation_has_exited(&cache).unwrap(),
        "a terminated but not yet reaped generation is exited, not live"
    );

    // Once the parent reaps it the pid is gone; the answer must stay "exited".
    child.wait().unwrap();
    assert!(
        managed_generation_has_exited(&cache).unwrap(),
        "a reaped generation is exited"
    );
}

#[cfg(unix)]
#[test]
fn forced_exit_observes_collection_between_native_queries() {
    let mut child = ExitObservationChild::new();
    let cache = child.cache();
    let mut observed = None;
    let result = original_generation_exited_with_query(&cache, || {
        child.collect()?;
        let output = Command::new("/bin/ps")
            .args(["-p", &cache.pid.to_string(), "-o", "pid=", "-o", "state="])
            .output()?;
        observed = Some((
            output.status.success(),
            output.stdout.clone(),
            output.stderr.clone(),
        ));
        Ok(output)
    });
    let cleanup = child.collect();
    assert!(cleanup.is_ok(), "{cleanup:?}");
    assert_eq!(observed, Some((false, Vec::new(), Vec::new())));
    assert!(managed_generation_has_exited(&cache).unwrap());
    eprintln!(
        "owned child {} collected after initial live observation; actual ps returned no row",
        cache.pid
    );
    assert!(
        result.unwrap(),
        "the witnessed generation exited between observations"
    );
}

#[cfg(unix)]
#[test]
fn forced_exit_live_generation_and_query_error_stay_unproved() {
    let mut child = ExitObservationChild::new();
    let cache = child.cache();
    let live = original_generation_exited_with_query(&cache, || {
        Ok(Command::new("/bin/ps")
            .args(["-p", &cache.pid.to_string(), "-o", "pid=", "-o", "state="])
            .output()?)
    });
    let error = original_generation_exited_with_query(&cache, || {
        Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "native query denied").into())
    });
    let remained_live = child.0.try_wait().unwrap().is_none();
    let cleanup = child.collect();
    assert!(cleanup.is_ok(), "{cleanup:?}");
    assert!(remained_live && !live.unwrap());
    assert!(
        matches!(error, Err(V3LifecycleError::Io(ref error)) if error.kind() == std::io::ErrorKind::PermissionDenied)
    );
}

#[test]
fn forced_stop_rejects_changed_witness() {
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(config, state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let dir = lifecycle.instance_dir(&declaration.instance_id);
    ensure_private_dir(&dir).unwrap();
    write_json_atomic(&dir.join("instance.json"), &declaration).unwrap();
    publish_exited_test_owner(&dir, &declaration);
    let mut cache: V3ManagedPidCache = read_json(&dir.join("pid.cache")).unwrap();
    let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    cache.pid = child.id();
    cache.process_start_token = process_start_token(cache.pid).unwrap();
    write_json_atomic(&dir.join("pid.cache"), &cache).unwrap();
    write_status(
        &dir,
        &declaration.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    let mut release = ForcedRelease::default();
    release
        .dispatch(&dir, &declaration, cache.pid, V3LifecycleSignal::Kill)
        .unwrap();
    assert!(!child.wait().unwrap().success());
    let before = fs::read(dir.join("status.json")).unwrap();
    for (leaf, field) in [
        ("control.json", "start_nonce"),
        ("pid.cache", "start_nonce"),
        ("instance.json", "config_path"),
    ] {
        let path = dir.join(leaf);
        let original = fs::read(&path).unwrap();
        let mut changed: serde_json::Value = serde_json::from_slice(&original).unwrap();
        changed[field] = "changed".into();
        write_json_atomic(&path, &changed).unwrap();
        assert!(forced_stop_custody(&dir, &declaration, &release).is_err());
        assert_eq!(read_json::<serde_json::Value>(&path).unwrap(), changed);
        assert_eq!(fs::read(dir.join("status.json")).unwrap(), before);
        fs::write(path, original).unwrap();
    }
    assert!(matches!(
        forced_stop_custody(&dir, &declaration, &release).unwrap(),
        ForcedStopCustody::Ordinary(_)
    ));
}

#[test]
fn failed_outcome_preserves_primary_and_unverified_plan() {
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(config, state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance = lifecycle.instance_dir(&declaration.instance_id);
    ensure_private_dir(&instance).unwrap();
    let socket = managed_control_socket_path(&declaration.instance_id);
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let pid = std::process::id();
    let cache = V3ManagedPidCache {
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        pid,
        start_nonce: "current".into(),
        started_at_epoch_ms: epoch_ms(),
        process_start_token: process_start_token(pid).unwrap(),
        retained_control: None,
    };
    let control = V3ManagedControlRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        start_nonce: cache.start_nonce.clone(),
        socket_path: socket.display().to_string(),
    };
    write_json_atomic(&instance.join("pid.cache"), &cache).unwrap();
    write_json_atomic(&instance.join("control.json"), &control).unwrap();
    let mut plan = V3ManagedRestartPlanRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        start_nonce: "foreign".into(),
        executable_path: declaration.executable_path.clone(),
        target_declaration: None,
        snapshots: true,
        snapshot_direct: false,
        snapshot_stages: None,
        sse_dump: false,
    };
    let path = instance.join(RESTART_PLAN_FILE);
    write_json_atomic(&path, &plan).unwrap();
    let publish = || {
        control_plane::publish_failed_outcome(
            &instance,
            &declaration.instance_id,
            "primary startup failure",
            None,
            Some((&socket, &declaration, &cache.start_nonce)),
            "startup",
        )
    };
    publish();
    let status: V3ManagedStatusRecord = read_json(&instance.join("status.json")).unwrap();
    let detail = status.detail.unwrap();
    assert_eq!(status.state, V3ManagedRunState::Failed);
    assert!(
        detail.starts_with("primary startup failure") && detail.contains("restart plan differs")
    );
    assert_eq!(
        read_json::<V3ManagedRestartPlanRecord>(&path).unwrap(),
        plan
    );
    assert_eq!(
        read_json::<V3ManagedPidCache>(&instance.join("pid.cache")).unwrap(),
        cache
    );
    assert_eq!(
        read_json::<V3ManagedControlRecord>(&instance.join("control.json")).unwrap(),
        control
    );
    assert!(socket.exists());
    plan.start_nonce.clone_from(&cache.start_nonce);
    write_json_atomic(&path, &plan).unwrap();
    drop(listener);
    publish();
    assert!(
        !path.exists()
            && !socket.exists()
            && !instance.join("control.json").exists()
            && !instance.join("pid.cache").exists()
    );
}

#[cfg(unix)]
fn assert_expired_restart_budget_preserves_terminal_state(state: V3ManagedRunState) {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let port_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = port_listener.local_addr().unwrap().port();
    drop(port_listener);
    let (config, executable, state_root) = fixture_with_port(&root, port);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state_root);
    let (published, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state_root.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();
    write_status(
        &instance_dir,
        &published.instance_id,
        state,
        Some("terminal state before expired restart".to_string()),
    )
    .unwrap();
    assert_eq!(
        read_json::<V3ManagedStatusRecord>(&instance_dir.join("status.json"))
            .unwrap()
            .state,
        state,
        "test setup must expose the intended terminal branch"
    );

    let instance_before = fs::read(instance_dir.join("instance.json")).unwrap();
    let status_before = fs::read(instance_dir.join("status.json")).unwrap();
    let started_marker = root.path().join("restart-child-started");
    let replacement = write_finite_restart_child_fixture(root.path());

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let result = runtime.block_on(lifecycle.restart(&replacement, Duration::ZERO));
    let instance_after = fs::read(instance_dir.join("instance.json")).unwrap();
    let status_after = fs::read(instance_dir.join("status.json")).unwrap();

    assert!(
        matches!(&result, Err(V3LifecycleError::Timeout(_))),
        "expired restart budget must return Timeout for {state:?}, got {result:?}"
    );
    assert_eq!(
        instance_after, instance_before,
        "expired restart budget must not rewrite instance.json for {state:?}"
    );
    assert_eq!(
        status_after, status_before,
        "expired restart budget must not rewrite status.json for {state:?}"
    );
    // The old bootstrap branch rewrites instance.json/status.json synchronously
    // before spawn, so the byte assertions above catch a pre-spawn mutation
    // even when the finite child has not been scheduled yet. A GREEN run never
    // spawns it at all, so the marker can never appear for correct behavior.
    assert!(
        !started_marker.exists(),
        "expired restart budget must not start a managed child for {state:?}"
    );
}

#[cfg(unix)]
#[test]
fn expired_restart_budget_keeps_stopped_owner_state_without_spawning() {
    assert_expired_restart_budget_preserves_terminal_state(V3ManagedRunState::Stopped);
}

#[cfg(unix)]
#[test]
fn expired_restart_budget_keeps_failed_owner_state_without_spawning() {
    assert_expired_restart_budget_preserves_terminal_state(V3ManagedRunState::Failed);
}

#[test]
fn restart_discovers_live_previous_owner_when_config_digest_changed() {
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let config_path = root.path().join("config.v3.toml");
    let old = managed_test_declaration(
        "v3-previous-digest-owner",
        &config_path,
        "old-digest",
        "/tmp/old-rccv3",
        45551,
    );
    let expected = managed_test_declaration(
        "v3-current-digest-owner",
        &config_path,
        "new-digest",
        "/tmp/new-rccv3",
        45551,
    );
    let old_dir = state.join("instances").join(&old.instance_id);
    ensure_private_dir(&old_dir).unwrap();
    write_json_atomic(&old_dir.join("instance.json"), &old).unwrap();
    write_status(&old_dir, &old.instance_id, V3ManagedRunState::Running, None).unwrap();
    let socket_path = managed_control_socket_path(&old.instance_id);
    fs::write(&socket_path, b"live previous owner socket marker").unwrap();
    write_json_atomic(
        &old_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: old.instance_id.clone(),
            pid: std::process::id(),
            start_nonce: "previous-owner".to_string(),
            retained_control: None,
            started_at_epoch_ms: 1,
            process_start_token: None,
        },
    )
    .unwrap();
    write_json_atomic(
        &old_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: old.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "previous-owner".to_string(),
        },
    )
    .unwrap();

    let owner = find_live_previous_owner_for_restart(&state, &expected)
        .unwrap()
        .expect("changed-digest restart must find the previous live owner");

    assert_eq!(owner.1.instance_id, old.instance_id);
    let _ = fs::remove_file(socket_path);
}

#[test]
fn restart_selects_newest_live_previous_owner_when_multiple_match() {
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let config = root.path().join("config.toml");
    let older =
        managed_test_declaration("v3-older-owner", &config, "old-digest", "/tmp/rccv3", 45554);
    let newer =
        managed_test_declaration("v3-newer-owner", &config, "mid-digest", "/tmp/rccv3", 45554);
    let expected =
        managed_test_declaration("v3-new-owner", &config, "new-digest", "/tmp/rccv3", 45554);

    let mut socket_paths = Vec::new();
    for (decl, started_at, updated_at) in [(&older, 100_u64, 100_u64), (&newer, 200_u64, 200_u64)] {
        let dir = state.join("instances").join(&decl.instance_id);
        ensure_private_dir(&dir).unwrap();
        let socket_path = managed_control_socket_path(&decl.instance_id);
        fs::write(&socket_path, b"live previous owner socket marker").unwrap();
        socket_paths.push(socket_path.clone());
        write_json_atomic(&dir.join("instance.json"), decl).unwrap();
        write_json_atomic(
            &dir.join("status.json"),
            &V3ManagedStatusRecord {
                schema_version: SCHEMA_VERSION,
                instance_id: decl.instance_id.clone(),
                state: V3ManagedRunState::Running,
                updated_at_epoch_ms: updated_at,
                detail: None,
            },
        )
        .unwrap();
        write_json_atomic(
            &dir.join("pid.cache"),
            &V3ManagedPidCache {
                schema_version: SCHEMA_VERSION,
                instance_id: decl.instance_id.clone(),
                pid: std::process::id(),
                start_nonce: format!("nonce-{}", decl.instance_id),
                retained_control: None,
                started_at_epoch_ms: started_at,
                process_start_token: None,
            },
        )
        .unwrap();
        write_json_atomic(
            &dir.join("control.json"),
            &V3ManagedControlRecord {
                schema_version: SCHEMA_VERSION,
                instance_id: decl.instance_id.clone(),
                socket_path: socket_path.display().to_string(),
                start_nonce: format!("nonce-{}", decl.instance_id),
            },
        )
        .unwrap();
    }

    let owner = find_live_previous_owner_for_restart(&state, &expected)
        .expect("multiple live owners must not fail with IdentityMismatch")
        .expect("must select newest live owner");
    assert_eq!(owner.1.instance_id, newer.instance_id);
    for socket_path in socket_paths {
        let _ = fs::remove_file(socket_path);
    }
}

#[tokio::test]
async fn recover_unreachable_live_control_owner_terminates_live_pid_and_cleans_socket() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("instance");
    ensure_private_dir(&dir).unwrap();
    let config = root.path().join("config.toml");
    let decl = managed_test_declaration("v3-unreachable-live", &config, "d1", "/tmp/rccv3", 45555);
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $!"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let child_pid: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    let token = process_start_token(child_pid).unwrap();
    let socket_path = root.path().join("unreachable.sock");
    fs::write(&socket_path, b"stale").unwrap();
    write_json_atomic(
        &dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: decl.instance_id.clone(),
            pid: child_pid,
            start_nonce: "n1".into(),
            retained_control: None,
            started_at_epoch_ms: 100,
            process_start_token: token,
        },
    )
    .unwrap();
    write_json_atomic(
        &dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: decl.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "n1".into(),
        },
    )
    .unwrap();

    let recovered = recover_unreachable_live_control_owner(
        &dir,
        &decl,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert!(recovered);
    assert!(!socket_path.exists());
}

#[test]
fn restart_recovery_table_covers_unreachable_and_rejected_control_outcomes() {
    assert_eq!(
        resolve_restart_recovery_action(RestartControlExchangeKind::Accepted, false, false),
        RestartRecoveryAction::WaitReplacement
    );
    assert_eq!(
        resolve_restart_recovery_action(RestartControlExchangeKind::Accepted, true, true),
        RestartRecoveryAction::WaitReplacement
    );
    assert_eq!(
        resolve_restart_recovery_action(RestartControlExchangeKind::Unreachable, true, false),
        RestartRecoveryAction::RelaunchRecoveredOwner
    );
    assert_eq!(
        resolve_restart_recovery_action(RestartControlExchangeKind::Unreachable, true, true),
        RestartRecoveryAction::RelaunchRecoveredOwner
    );
    assert_eq!(
        resolve_restart_recovery_action(RestartControlExchangeKind::Unreachable, false, true),
        RestartRecoveryAction::RelaunchRecoveredOwner
    );
    assert_eq!(
        resolve_restart_recovery_action(RestartControlExchangeKind::Unreachable, false, false),
        RestartRecoveryAction::FailControlError
    );
    // `RejectedRetainOwner` is the only rejection kind the production path can
    // produce: an owner that answered `accepted: false` keeps custody.
    assert_eq!(
        resolve_restart_recovery_action(
            RestartControlExchangeKind::RejectedRetainOwner,
            false,
            false
        ),
        RestartRecoveryAction::FailControlError
    );
    // `RejectedRecoverable` stays reachable from the unreachable-owner branch,
    // which is entered only when the owner did not answer at all. Recovery
    // there is authorized by the pid/start-token proof, never by the message.
    assert_eq!(
        resolve_restart_recovery_action(
            RestartControlExchangeKind::RejectedRecoverable,
            true,
            false
        ),
        RestartRecoveryAction::RelaunchRecoveredOwner
    );
    assert_eq!(
        resolve_restart_recovery_action(
            RestartControlExchangeKind::RejectedRecoverable,
            false,
            false
        ),
        RestartRecoveryAction::FailControlError
    );
}

/// End-to-end guard for the recovery branch that genuinely relaunches: the
/// owner did **not** answer the restart control at all. Its recorded control
/// socket is dead (`connect` fails, so the exchange is `NotRunning`) while the
/// recorded pid is still a live, start-token-verified managed generation. Only
/// that proof — never a rejection message — may authorize killing the owner,
/// dropping the dead socket and launching a replacement.
///
/// This test shares its input generation and its rejection text with
/// `rejected_restart_control_keeps_live_owner_and_reports_identity_mismatch`;
/// the two are the mutually exclusive outcomes of one scenario (answered vs.
/// unreachable) and must never assert opposite behaviour for the same input.
#[tokio::test]
#[cfg(unix)]
async fn rejected_restart_control_recovers_unreachable_live_owner_instead_of_identity_mismatch() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");

    let root = TempDir::new().unwrap();
    let port_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = port_listener.local_addr().unwrap().port();
    drop(port_listener);
    let (config, _harness, state) = fixture_with_port(&root, port);
    let executable = write_finite_restart_child_fixture(root.path());
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (decl, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&decl.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    // A live managed generation whose control endpoint never answers.
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $!"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let owner_pid: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    let token = process_start_token(owner_pid).unwrap();
    let socket_path = managed_control_socket_path(&decl.instance_id);
    // Bind and drop: the socket file survives, but every later `connect` is
    // refused, which is exactly the `NotRunning` classification under test.
    drop(std::os::unix::net::UnixListener::bind(&socket_path).unwrap());

    write_json_atomic(&instance_dir.join("instance.json"), &decl).unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: decl.instance_id.clone(),
            pid: owner_pid,
            start_nonce: "n1".into(),
            retained_control: None,
            started_at_epoch_ms: 100,
            process_start_token: token,
        },
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: decl.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "n1".into(),
        },
    )
    .unwrap();
    write_status(
        &instance_dir,
        &decl.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    assert!(
        pid_is_alive(owner_pid),
        "the fixture owner must be live before the restart"
    );

    let started_marker = root.path().join("restart-child-started");
    let mut phases: Vec<&'static str> = Vec::new();
    let result = lifecycle
        .restart_with_observer(&executable, Duration::from_secs(10), |observation| {
            if let V3ManagedLifecycleObservation::RestartPhase { phase, .. } = observation {
                phases.push(phase);
            }
        })
        .await;

    // The relaunch is what the replacement actually did: it started and then
    // exited before readiness, so the observable outcome is the launch failure
    // rather than the rejection error the answered-owner case reports.
    match &result {
        Err(V3LifecycleError::Validation(message)) => assert!(
            message.contains("exited before readiness"),
            "the unreachable owner must be replaced, got {message}"
        ),
        other => {
            panic!("an unreachable live owner must be recovered and relaunched, got {other:?}")
        }
    }
    assert!(
        phases.contains(&"launching recovered owner"),
        "the recovery branch must reach the relaunch phase, observed {phases:?}"
    );
    assert!(
        started_marker.exists(),
        "the replacement process must actually be spawned"
    );
    assert!(
        !pid_is_alive(owner_pid),
        "recovery must terminate the unreachable owner generation"
    );
    assert!(
        !socket_path.exists(),
        "recovery must clear the dead control socket"
    );
}

/// Regression guard (introduced by the reverted `5b4f0ffd0` restart table): a
/// reachable, live owner that explicitly answers `accepted: false` keeps custody
/// of its process. The restart must reject the prepared transfer, report the
/// control error as `IdentityMismatch`, and leave the live owner untouched —
/// no SIGTERM/SIGKILL, no control-socket removal, no relaunched replacement.
#[tokio::test]
#[cfg(unix)]
async fn rejected_restart_control_keeps_live_owner_and_reports_identity_mismatch() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");

    let root = TempDir::new().unwrap();
    let port_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = port_listener.local_addr().unwrap().port();
    drop(port_listener);
    let (config, executable, state) = fixture_with_port(&root, port);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (decl, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&decl.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    // A real, live managed owner process with an authenticated start token.
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $!"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let owner_pid: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    let token = process_start_token(owner_pid).unwrap();

    // Per-case private control socket, derived from this case's instance id so
    // the assertion that it survives cannot be confused with the shared
    // process-wide control socket. The leaf must stay short: `sockaddr_un`'s
    // `sun_path` is 104 bytes on macOS and the temp root alone already exceeds
    // it.
    let socket_path = Path::new("/tmp").join(format!("rccv3-rejected-{}.sock", decl.instance_id));
    let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
    let instance_id = decl.instance_id.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        let received = reader.read_line(&mut line).await.unwrap();
        assert!(received > 0, "restart control request must reach the owner");
        let response = ControlResponse {
            schema_version: SCHEMA_VERSION,
            instance_id,
            accepted: false,
            state: V3ManagedRunState::Running,
            message: "simulated owner reject".to_string(),
        };
        let mut bytes = serde_json::to_vec(&response).unwrap();
        bytes.push(b'\n');
        write_half.write_all(&bytes).await.unwrap();
    });

    write_json_atomic(&instance_dir.join("instance.json"), &decl).unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: decl.instance_id.clone(),
            pid: owner_pid,
            start_nonce: "n1".into(),
            retained_control: None,
            started_at_epoch_ms: 100,
            process_start_token: token,
        },
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: decl.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "n1".into(),
        },
    )
    .unwrap();
    write_status(
        &instance_dir,
        &decl.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    let pid_before = fs::read(instance_dir.join("pid.cache")).unwrap();
    let status_before = fs::read(instance_dir.join("status.json")).unwrap();

    let result = lifecycle
        .restart(&executable, Duration::from_secs(10))
        .await;
    server.await.unwrap();

    match result {
        Err(V3LifecycleError::IdentityMismatch(message)) => assert_eq!(
            message, "simulated owner reject",
            "the control error must carry the owner's own rejection message"
        ),
        other => panic!(
            "a live owner that rejects the restart must surface IdentityMismatch, got {other:?}"
        ),
    }
    assert!(
        pid_is_alive(owner_pid),
        "an explicit rejection must not signal the live owner"
    );
    assert!(
        socket_path.exists(),
        "an explicit rejection must not remove the live owner's control socket"
    );
    assert_eq!(
        fs::read(instance_dir.join("pid.cache")).unwrap(),
        pid_before,
        "an explicit rejection must not adopt or replace the live owner's pid cache"
    );
    assert_eq!(
        fs::read(instance_dir.join("status.json")).unwrap(),
        status_before,
        "an explicit rejection must not publish replacement startup status"
    );
    assert!(
        !instance_dir.join(RESTART_PLAN_FILE).exists(),
        "the rejected exchange must not retain a restart plan for a replacement"
    );

    let _ = signal_explicit_pid(owner_pid, V3LifecycleSignal::Kill);
    let _ = fs::remove_file(&socket_path);
}

#[test]
fn restart_matches_live_previous_owner_when_config_path_changes_for_the_same_listener_set() {
    let root = TempDir::new().unwrap();
    let old = managed_test_declaration(
        "v3-legacy-config-owner",
        &root.path().join("config.v3.toml"),
        "legacy-digest",
        "/tmp/old-rccv3",
        45553,
    );
    let expected = managed_test_declaration(
        "v3-user-config-owner",
        &root.path().join("config.toml"),
        "user-digest",
        "/tmp/new-rccv3",
        45553,
    );

    assert!(previous_owner_matches_restart_declaration(&old, &expected));

    let mut different_listener_set = expected.clone();
    different_listener_set
        .listeners
        .push(V3ManagedListenerDeclaration {
            server_id: "additional".to_string(),
            bind: "127.0.0.1".to_string(),
            port: 45554,
        });
    assert!(!previous_owner_matches_restart_declaration(
        &old,
        &different_listener_set
    ));
}

#[test]
fn exec_restart_reentry_adopts_changed_declaration_from_previous_owner() {
    let root = TempDir::new().unwrap();
    let state = root.path().join("state");
    let config_path = root.path().join("config.v3.toml");
    let old = managed_test_declaration(
        "v3-previous-exec-owner",
        &config_path,
        "old-digest",
        "/tmp/old-rccv3",
        45552,
    );
    let expected = managed_test_declaration(
        "v3-current-exec-owner",
        &config_path,
        "new-digest",
        "/tmp/new-rccv3",
        45552,
    );
    let old_dir = state.join("instances").join(&old.instance_id);
    let expected_dir = state.join("instances").join(&expected.instance_id);
    ensure_private_dir(&old_dir).unwrap();
    write_json_atomic(&old_dir.join("instance.json"), &old).unwrap();
    write_status(
        &old_dir,
        &old.instance_id,
        V3ManagedRunState::Starting,
        Some("exec restart accepted".to_string()),
    )
    .unwrap();
    write_json_atomic(
        &old_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: old.instance_id.clone(),
            pid: std::process::id(),
            start_nonce: "previous-exec-owner".to_string(),
            retained_control: None,
            started_at_epoch_ms: 1,
            process_start_token: process_start_token(std::process::id()).unwrap(),
        },
    )
    .unwrap();

    write_json_atomic(
        &old_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: old.instance_id.clone(),
            start_nonce: "previous-exec-owner".into(),
            socket_path: managed_control_socket_path(&old.instance_id)
                .display()
                .to_string(),
        },
    )
    .unwrap();
    write_json_atomic(
        &old_dir.join(FRONT_HANDOFF_FILE),
        &Vec::<serde_json::Value>::new(),
    )
    .unwrap();
    write_json_atomic(
        &old_dir.join(PROVIDER_HANDOFF_FILE),
        &Vec::<serde_json::Value>::new(),
    )
    .unwrap();
    ensure_private_dir(&expected_dir).unwrap();
    write_json_atomic(&expected_dir.join(EXEC_RESTART_DECLARATION_FILE), &expected).unwrap();
    let mut owner = ExecRestartOwner {
        instance_id: old.instance_id.clone(),
        start_nonce: "previous-exec-owner".into(),
        active_key_controls: None,
    };
    let handoff =
        verify_exec_front_control_handoff(&old_dir, &expected_dir, &expected, &mut owner).unwrap();
    let successor = V3ManagedPidCache {
        instance_id: expected.instance_id.clone(),
        start_nonce: "successor".into(),
        retained_control: Some(handoff.link()),
        ..handoff.origin
    };
    let adopted_owner =
        adopt_exec_restart_declaration_change(&state, &expected_dir, &expected, &owner, &successor)
            .unwrap();
    assert_eq!(adopted_owner, old_dir);

    let adopted: V3ManagedInstanceDeclaration =
        read_json(&expected_dir.join("instance.json")).unwrap();
    let adopted_status: V3ManagedStatusRecord =
        read_json(&expected_dir.join("status.json")).unwrap();
    let old_status: V3ManagedStatusRecord = read_json(&old_dir.join("status.json")).unwrap();
    assert_eq!(adopted, expected);
    assert_eq!(adopted_status.state, V3ManagedRunState::Starting);
    assert_eq!(old_status.state, V3ManagedRunState::Stopped);
    assert!(!old_dir.join("pid.cache").exists());
}

#[test]
fn published_declaration_mismatch_is_rejected_without_reaping() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    let mut wrong = declaration.clone();
    wrong.config_digest = "wrong-digest".to_string();
    write_json_atomic(&instance_dir.join("instance.json"), &wrong).unwrap();
    assert!(matches!(
        verify_published_declaration(&instance_dir, &declaration),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));
    assert!(matches!(
        reap_inactive_runtime_files(&instance_dir, &declaration),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));
    assert!(instance_dir.join("instance.json").exists());
}

#[test]
fn terminal_state_allows_reaping_stale_release_executable_path_for_same_config_identity() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    let mut old_release = declaration.clone();
    old_release.executable_path = root
        .path()
        .join("old-release")
        .join("routecodex-v3")
        .display()
        .to_string();
    write_json_atomic(&instance_dir.join("instance.json"), &old_release).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Stopped,
        Some("old release path removed after install".to_string()),
    )
    .unwrap();

    reap_inactive_runtime_files(&instance_dir, &declaration).unwrap();
    assert!(instance_dir.join("instance.json").exists());
    assert!(instance_dir.join("status.json").exists());
}

#[test]
fn non_terminal_runtime_state_is_never_reaped_after_control_probe_failure() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Running,
        Some("control probe temporarily unavailable".to_string()),
    )
    .unwrap();
    let occupied = std::net::TcpListener::bind(("127.0.0.1", 45499)).unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: declaration.instance_id.clone(),
            pid: 42,
            start_nonce: "active-release".to_string(),
            retained_control: None,
            started_at_epoch_ms: 1,
            process_start_token: None,
        },
    )
    .unwrap();

    assert!(matches!(
        reap_inactive_runtime_files(&instance_dir, &declaration),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("status.json").exists());
    drop(occupied);
}

#[tokio::test]
async fn stale_stopping_state_can_reach_owned_reap_after_child_exit() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Stopping,
        Some("child exited before terminal status".to_string()),
    )
    .unwrap();

    publish_exited_test_owner(&instance_dir, &declaration);
    wait_for_stopping_instance(&instance_dir, &declaration, Duration::from_millis(50))
        .await
        .expect("stale owned stop must reach the existing reap safety check");
    reap_inactive_runtime_files(&instance_dir, &declaration).unwrap();
}

#[tokio::test]
async fn active_stopping_child_is_not_reaped_when_listeners_have_closed() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Stopping,
        None,
    )
    .unwrap();
    let socket_path = managed_control_socket_path(&declaration.instance_id);
    fs::write(&socket_path, b"active control socket").unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: declaration.instance_id.clone(),
            pid: std::process::id(),
            start_nonce: "active-stop".to_string(),
            retained_control: None,
            started_at_epoch_ms: 1,
            process_start_token: None,
        },
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: declaration.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "active-stop".to_string(),
        },
    )
    .unwrap();

    assert!(matches!(
        wait_for_stopping_instance(&instance_dir, &declaration, Duration::from_millis(50)).await,
        Err(V3LifecycleError::Timeout(_))
    ));
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(socket_path.exists());
    fs::remove_file(socket_path).unwrap();
}

#[test]
fn stale_running_state_allows_release_snapshot_executable_rollover_when_control_is_gone() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (published, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    let next_release = root.path().join("next-release-rccv3");
    fs::write(&next_release, b"next release executable identity").unwrap();
    let mut expected = published.clone();
    expected.executable_path = fs::canonicalize(&next_release)
        .unwrap()
        .display()
        .to_string();

    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();
    write_status(
        &instance_dir,
        &published.instance_id,
        V3ManagedRunState::Running,
        Some("previous release lost pid and control socket after install rollover".to_string()),
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &exited_test_cache(&published, "previous-release"),
    )
    .unwrap();
    let socket_path = managed_control_socket_path(&published.instance_id);
    assert!(!socket_path.exists());
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "previous-release".to_string(),
        },
    )
    .unwrap();

    reap_inactive_runtime_files(&instance_dir, &expected).unwrap();

    assert!(!instance_dir.join("pid.cache").exists());
    assert!(!instance_dir.join("control.json").exists());
    assert!(!socket_path.exists());
}

#[test]
fn foreign_control_record_is_never_reaped_from_terminal_state() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Stopped,
        Some("terminal cleanup permitted only for owned control truth".to_string()),
    )
    .unwrap();
    let foreign_instance_id = format!("{}-foreign", declaration.instance_id);
    let foreign_socket = managed_control_socket_path(&foreign_instance_id);
    fs::write(&foreign_socket, b"foreign-control-socket-marker").unwrap();
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: foreign_instance_id,
            socket_path: foreign_socket.display().to_string(),
            start_nonce: "foreign".to_string(),
        },
    )
    .unwrap();

    assert!(matches!(
        reap_inactive_runtime_files(&instance_dir, &declaration),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));
    assert!(foreign_socket.exists());
    let _ = fs::remove_file(foreign_socket);
}

#[tokio::test]
async fn status_finds_live_instance_after_config_content_changes() {
    use std::time::Duration;

    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);

    // The identity the running runtime publishes from the current config content.
    let (published, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();
    write_status(
        &instance_dir,
        &published.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();

    let start_nonce = "config-drift-live-test".to_string();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            pid: std::process::id(),
            start_nonce: start_nonce.clone(),
            started_at_epoch_ms: 0,
            retained_control: None,
            process_start_token: None,
        },
    )
    .unwrap();
    let socket_path =
        std::env::temp_dir().join(format!("routecodex-{}.sock", published.instance_id));
    if socket_path.exists() {
        fs::remove_file(&socket_path).unwrap();
    }
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: start_nonce.clone(),
        },
    )
    .unwrap();
    let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
    let control_loop = tokio::spawn({
        let instance_dir = instance_dir.clone();
        let published = published.clone();
        let socket_path = socket_path.clone();
        let nonce = start_nonce.clone();
        async move {
            let supervisor = V3HooksSidecarSupervisor::from_startup(
                instance_dir.clone(),
                tokio::spawn(async { Ok(None) }),
            );
            run_managed_control_loop(
                &instance_dir,
                &published,
                &socket_path,
                nonce,
                listener,
                ManagedStopSignals::register().unwrap(),
                None,
                supervisor,
                false,
            )
            .await
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let probe = send_control(&instance_dir, &published, ControlOperation::Status).await;
    match &probe {
        Ok(response) => assert!(
            response.accepted,
            "control channel must accept the published identity: accepted={} state={:?} message={}",
            response.accepted, response.state, response.message
        ),
        Err(error) => panic!("control channel must answer for the published identity: {error}"),
    }

    // Change the config content on disk while the runtime keeps serving the declaration it
    // published: the identity derived from the config must move away from the live one.
    let original_config = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{original_config}\n# config drift\n")).unwrap();
    let (current, _) = lifecycle.declaration(&executable).unwrap();
    assert_ne!(
        current.instance_id, published.instance_id,
        "a config content change must move the derived instance identity"
    );

    let status = lifecycle
        .status(&executable)
        .await
        .expect("a live managed runtime must not be reported as stopped");
    assert_eq!(status.state, V3ManagedRunState::Running);
    assert_eq!(status.instance_id, published.instance_id);
    let detail = status.detail.unwrap_or_default();
    assert!(
        detail.contains(&published.config_digest),
        "detail: {detail}"
    );
    assert!(detail.contains(&current.config_digest), "detail: {detail}");

    control_loop.abort();
    let _ = fs::remove_file(socket_path);
}

/// Regression: a derived identity whose persisted `status.json` holds a terminal
/// Stopped/Failed state must not mask an older live identity under the same config
/// path and listener set after the config content changed on disk. Status keeps the
/// `query_live`-first order, so a persisted terminal for the current identity is
/// resolved only after the config-drift discovery finds the real live runtime.
#[tokio::test]
async fn status_prefers_live_drifted_instance_over_persisted_terminal_state() {
    use std::time::Duration;

    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);

    // The live old identity under the config content that is about to drift.
    let (published, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();

    let start_nonce = "drift-live-old-identity".to_string();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            pid: std::process::id(),
            start_nonce: start_nonce.clone(),
            started_at_epoch_ms: 0,
            retained_control: None,
            process_start_token: None,
        },
    )
    .unwrap();
    let socket_path =
        std::env::temp_dir().join(format!("routecodex-{}.sock", published.instance_id));
    if socket_path.exists() {
        fs::remove_file(&socket_path).unwrap();
    }
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: start_nonce.clone(),
        },
    )
    .unwrap();
    let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
    let control_loop = tokio::spawn({
        let instance_dir = instance_dir.clone();
        let published = published.clone();
        let socket_path = socket_path.clone();
        let nonce = start_nonce.clone();
        async move {
            let supervisor = V3HooksSidecarSupervisor::from_startup(
                instance_dir.clone(),
                tokio::spawn(async { Ok(None) }),
            );
            run_managed_control_loop(
                &instance_dir,
                &published,
                &socket_path,
                nonce,
                listener,
                ManagedStopSignals::register().unwrap(),
                None,
                supervisor,
                false,
            )
            .await
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Now drift the config on disk. The derived identity moves away from the live one.
    let original_config = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{original_config}\n# stale terminal drift\n"),
    )
    .unwrap();
    let (current, _) = lifecycle.declaration(&executable).unwrap();
    assert_ne!(
        current.instance_id, published.instance_id,
        "a config content change must move the derived instance identity"
    );

    // Persisted terminal Stopped residue for the derived identity: historical state
    // only. It must never mask the live runtime under config drift.
    let stale_instance_dir = state.join("instances").join(&current.instance_id);
    ensure_private_dir(&stale_instance_dir).unwrap();
    write_json_atomic(&stale_instance_dir.join("instance.json"), &current).unwrap();
    write_status(
        &stale_instance_dir,
        &current.instance_id,
        V3ManagedRunState::Stopped,
        Some("stale terminal residue under config drift".to_string()),
    )
    .unwrap();

    let status = lifecycle
        .status(&executable)
        .await
        .expect("a live drifted managed instance must not be masked by stale terminal state");
    assert_eq!(status.state, V3ManagedRunState::Running);
    assert_eq!(
        status.instance_id, published.instance_id,
        "status must report the live old identity under config drift"
    );
    let detail = status.detail.unwrap_or_default();
    assert!(
        detail.contains("config changed on disk"),
        "detail: {detail}"
    );

    control_loop.abort();
    let _ = fs::remove_file(socket_path);
}

#[tokio::test]
async fn status_reports_stopped_when_no_managed_instance_is_live() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (current, _) = lifecycle.declaration(&executable).unwrap();
    // Historical residue: a persisted Running state with no control record is not liveness.
    let instance_dir = state
        .join("instances")
        .join(format!("{}-residue", current.instance_id));
    ensure_private_dir(&instance_dir).unwrap();
    write_json_atomic(&instance_dir.join("instance.json"), &current).unwrap();
    write_status(
        &instance_dir,
        &current.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    let status = lifecycle.status(&executable).await.unwrap();
    assert_eq!(status.state, V3ManagedRunState::Stopped);
}

#[test]
fn stopped_instance_state_allows_release_snapshot_executable_rollover() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (published, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    let next_release = root.path().join("next-release-routecodex-v3");
    fs::write(&next_release, b"next release executable identity").unwrap();
    let mut expected = published.clone();
    expected.executable_path = fs::canonicalize(&next_release)
        .unwrap()
        .display()
        .to_string();

    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();
    write_status(
        &instance_dir,
        &published.instance_id,
        V3ManagedRunState::Stopped,
        Some("previous release stopped cleanly".to_string()),
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &exited_test_cache(&published, "previous-release"),
    )
    .unwrap();
    let socket_path = managed_control_socket_path(&published.instance_id);
    drop(std::os::unix::net::UnixListener::bind(&socket_path).unwrap());
    write_json_atomic(
        &instance_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            socket_path: socket_path.display().to_string(),
            start_nonce: "previous-release".to_string(),
        },
    )
    .unwrap();

    reap_inactive_runtime_files(&instance_dir, &expected).unwrap();

    assert!(!instance_dir.join("pid.cache").exists());
    assert!(!instance_dir.join("control.json").exists());
    assert!(!socket_path.exists());
}

/// A canonical socket alone carries no generation identity.
#[test]
fn orphan_control_socket_without_independent_proof_is_preserved() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Starting,
        None,
    )
    .unwrap();
    // The crash window: socket bound, `control.json` never written.
    let socket_path = managed_control_socket_path(&declaration.instance_id);
    let socket = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
    assert!(!instance_dir.join("control.json").exists());

    assert!(matches!(
        reap_inactive_runtime_files(&instance_dir, &declaration),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));
    assert!(socket_path.exists());
    fs::remove_file(socket_path).unwrap();
    drop(socket);
    assert!(!instance_dir.join("control.json").exists());
}

/// The orphan-socket reap must not remove a socket a live owner still holds.
#[test]
fn orphan_control_socket_with_live_cached_pid_is_preserved() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&declaration.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    write_json_atomic(&instance_dir.join("instance.json"), &declaration).unwrap();
    write_status(
        &instance_dir,
        &declaration.instance_id,
        V3ManagedRunState::Starting,
        None,
    )
    .unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: declaration.instance_id.clone(),
            pid: std::process::id(),
            start_nonce: "live-owner".to_string(),
            retained_control: None,
            started_at_epoch_ms: 1,
            process_start_token: None,
        },
    )
    .unwrap();
    let socket_path = managed_control_socket_path(&declaration.instance_id);
    fs::write(&socket_path, b"live owner control socket").unwrap();

    reap_unowned_managed_control_socket(&instance_dir, &declaration).unwrap();

    assert!(
        socket_path.exists(),
        "a socket with a live cached pid must not be removed"
    );
    let _ = fs::remove_file(&socket_path);
}

#[test]
fn running_instance_state_rejects_release_snapshot_executable_rollover() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (published, _) = lifecycle.declaration(&executable).unwrap();
    let instance_dir = state.join("instances").join(&published.instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    let mut expected = published.clone();
    expected.executable_path = root
        .path()
        .join("active-release-must-not-be-taken-over")
        .display()
        .to_string();
    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();
    write_status(
        &instance_dir,
        &published.instance_id,
        V3ManagedRunState::Running,
        Some("active previous release".to_string()),
    )
    .unwrap();
    let occupied = std::net::TcpListener::bind(("127.0.0.1", published.listeners[0].port)).unwrap();
    write_json_atomic(
        &instance_dir.join("pid.cache"),
        &V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: published.instance_id.clone(),
            pid: 42,
            start_nonce: "active-release".to_string(),
            retained_control: None,
            started_at_epoch_ms: 1,
            process_start_token: None,
        },
    )
    .unwrap();

    assert!(matches!(
        reap_inactive_runtime_files(&instance_dir, &expected),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("instance.json").exists());
    drop(occupied);
}

#[test]
fn restart_plan_omits_false_snapshot_direct_for_previous_release_child_compat() {
    let plan = V3ManagedRestartPlanRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: "instance".to_string(),
        start_nonce: "nonce".to_string(),
        executable_path: "/tmp/rccv3".to_string(),
        target_declaration: None,
        snapshots: false,
        snapshot_direct: false,
        snapshot_stages: None,
        sse_dump: false,
    };

    let encoded = serde_json::to_value(&plan).unwrap();
    assert!(
        encoded.get("snapshot_direct").is_none(),
        "false snapshot_direct must not be written to restart.plan.json because previous-release managed children with deny_unknown_fields reject the newly-added field"
    );
    assert!(encoded.get("console").is_none());
    assert!(
        encoded.get("target_declaration").is_none(),
        "same-identity release upgrade must remain readable by the previous managed child"
    );

    let decoded: V3ManagedRestartPlanRecord = serde_json::from_value(encoded).unwrap();
    assert!(!decoded.snapshot_direct);
}

#[test]
fn restart_plan_keeps_true_snapshot_direct_for_snapall_restart() {
    let plan = V3ManagedRestartPlanRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: "instance".to_string(),
        start_nonce: "nonce".to_string(),
        executable_path: "/tmp/rccv3".to_string(),
        target_declaration: None,
        snapshots: true,
        snapshot_direct: true,
        snapshot_stages: None,
        sse_dump: false,
    };

    let encoded = serde_json::to_value(&plan).unwrap();
    assert_eq!(
        encoded.get("snapshot_direct"),
        Some(&serde_json::json!(true))
    );
}

#[test]
fn default_snapshot_authorization_does_not_enable_sample_persistence() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (_, manifest) = lifecycle.declaration(&executable).unwrap();
    assert!(!manifest.debug.codex_samples);
    assert!(
        manifest.debug.snapshot_direct,
        "config default snapshot_direct must survive lifecycle without explicit flags"
    );

    let forced = V3ManagedLifecycle::with_state_root(&config, &state)
        .with_snapshots_enabled(true)
        .with_direct_snapshots_enabled(true);
    let (_, forced_manifest) = forced.declaration(&executable).unwrap();
    assert!(forced_manifest.debug.codex_samples);
    assert!(forced_manifest.debug.snapshot_direct);
}

#[test]
fn configured_codex_samples_authorization_survives_managed_declaration() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture(&root);
    let mut raw = fs::read_to_string(&config).unwrap();
    raw.push_str("\n[debug]\ncodex_samples = true\n");
    fs::write(&config, raw).unwrap();

    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (_, manifest) = lifecycle.declaration(&executable).unwrap();
    assert!(manifest.debug.codex_samples);
}

mod residual_pids;

#[tokio::test]
async fn exited_legacy_transfer_resolves_each_pre_normalization_location() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = child.id();
    let token = process_start_token(pid).unwrap().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    for (front_moved, provider_moved) in [(false, false), (true, false), (true, true)] {
        let root = TempDir::new().unwrap();
        let (config, executable, state) = fixture(&root);
        let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
        let (target, _) = lifecycle.declaration(&executable).unwrap();
        let previous = V3ManagedInstanceDeclaration {
            instance_id: "previous-generation".into(),
            ..target.clone()
        };
        let cache = V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: previous.instance_id.clone(),
            pid,
            start_nonce: "old-handler".into(),
            started_at_epoch_ms: 100,
            process_start_token: Some(token.clone()),
            retained_control: None,
        };
        let source = lifecycle.instance_dir(&previous.instance_id);
        let destination = lifecycle.instance_dir(&target.instance_id);
        ensure_private_dir(&source).unwrap();
        ensure_private_dir(&destination).unwrap();
        write_json_atomic(&source.join("instance.json"), &previous).unwrap();
        write_json_atomic(&source.join("pid.cache"), &cache).unwrap();
        write_status(
            &source,
            &previous.instance_id,
            V3ManagedRunState::Starting,
            None,
        )
        .unwrap();
        let transfer = destination.join(exec_restart::PREVIOUS_RELEASE_RESTART_FILE);
        write_json_atomic(&transfer, &serde_json::json!({"schema_version":SCHEMA_VERSION,"previous":previous,"pid":cache,"target":target})).unwrap();
        let front = if front_moved { &destination } else { &source }.join(FRONT_HANDOFF_FILE);
        let provider = if provider_moved {
            &destination
        } else {
            &source
        }
        .join(PROVIDER_HANDOFF_FILE);
        fs::write(&front, "[]").unwrap();
        fs::write(&provider, "[]").unwrap();
        let hooks_owner = br#"{"instance_id":"earlier-hooks-owner"}"#;
        fs::write(source.join("hooks-sidecar-cleanup.json"), hooks_owner).unwrap();
        if front_moved {
            let parked = root.path().join("saved-transfer");
            fs::rename(&transfer, &parked).unwrap();
            assert!(recover_exited_front_control_handoff(&destination, &target)
                .await
                .is_err());
            assert!(front.is_file() && provider.is_file());
            fs::rename(parked, &transfer).unwrap();
        }
        let duplicate = if provider_moved {
            &source
        } else {
            &destination
        }
        .join(PROVIDER_HANDOFF_FILE);
        fs::write(&duplicate, "[]").unwrap();
        assert!(recover_exited_front_control_handoff(&destination, &target)
            .await
            .is_err());
        assert_eq!(fs::read(&front).unwrap(), b"[]");
        assert!(transfer.is_file() && provider.is_file() && duplicate.is_file());
        fs::remove_file(&duplicate).unwrap();
        if provider_moved {
            let fault = destination.join("status.lock");
            fs::create_dir(&fault).unwrap();
            assert!(recover_exited_front_control_handoff(&destination, &target)
                .await
                .is_err());
            assert!(!source.join("pid.cache").exists() && !transfer.exists());
            assert!(destination.join(FRONT_HANDOFF_FILE).is_file());
            fs::remove_dir(&fault).unwrap();
            let prior_path = source.join("instance.json");
            let saved = fs::read(&prior_path).unwrap();
            write_json_atomic(&prior_path, &target).unwrap();
            assert!(recover_exited_front_control_handoff(&destination, &target)
                .await
                .is_err());
            assert!(destination.join(FRONT_HANDOFF_FILE).is_file());
            assert_eq!(
                read_json::<V3ManagedInstanceDeclaration>(&prior_path).unwrap(),
                target
            );
            fs::write(prior_path, saved).unwrap();
        }
        assert!(matches!(
            recover_exited_front_control_handoff(&destination, &target)
                .await
                .unwrap(),
            ExitedHandoffRecovery::Recovered
        ));
        assert!(!source.join("pid.cache").exists() && !transfer.exists());
        assert_eq!(
            fs::read(destination.join("hooks-sidecar-cleanup.json")).unwrap(),
            hooks_owner
        );
        for dir in [&source, &destination] {
            assert!(
                !dir.join(FRONT_HANDOFF_FILE).exists() && !dir.join(PROVIDER_HANDOFF_FILE).exists()
            );
        }
        assert_eq!(
            read_json::<V3ManagedStatusRecord>(&source.join("status.json"))
                .unwrap()
                .state,
            V3ManagedRunState::Stopped
        );
        assert_eq!(
            read_json::<V3ManagedStatusRecord>(&destination.join("status.json"))
                .unwrap()
                .state,
            V3ManagedRunState::Failed
        );
        root.close().unwrap();
    }
}

#[tokio::test]
async fn exact_custody_recovery_requires_independent_generation_evidence() {
    let root = TempDir::new().unwrap();
    let (config, executable, state) = fixture_with_port(&root, 3291);
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let instance = lifecycle.instance_dir(&declaration.instance_id);
    ensure_private_dir(&instance).unwrap();
    write_json_atomic(&instance.join("instance.json"), &declaration).unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let origin = V3ManagedPidCache {
        retained_control: None,
        schema_version: SCHEMA_VERSION,
        instance_id: declaration.instance_id.clone(),
        pid: child.id(),
        process_start_token: process_start_token(child.id()).unwrap(),
        start_nonce: "original".into(),
        started_at_epoch_ms: epoch_ms(),
    };
    child.kill().unwrap();
    child.wait().unwrap();
    let path = instance.join(FRONT_HANDOFF_FILE);
    let cache = instance.join("pid.cache");
    let mut outcomes = Vec::new();
    for (present, nonce) in [
        (true, "another-generation"),
        (false, "original"),
        (true, "original"),
    ] {
        let mut evidence = origin.clone();
        evidence.start_nonce = nonce.into();
        if present {
            write_json_atomic(&cache, &evidence).unwrap();
        } else {
            fs::remove_file(&cache).unwrap();
        }
        write_json_atomic(
            &path,
            &ManagedFrontControlHandoff {
                declaration: declaration.clone(),
                origin: origin.clone(),
                checkpoints: vec![],
                controls: Default::default(),
            },
        )
        .unwrap();
        let result = recover_exited_front_control_handoff(&instance, &declaration).await;
        outcomes.push((result.is_ok(), path.exists()));
    }
    root.close().unwrap();
    assert_eq!(
        outcomes,
        [(false, true), (false, true), (true, false)],
        "only independent complete generation evidence authorizes disposition"
    );
}

#[cfg(unix)]
#[test]
fn start_foreground_prunes_aged_stopped_generations_for_same_config() {
    let _guard = TEST_ENV_LOCK.lock().unwrap();
    std::env::set_var("V3_LIFECYCLE_TEST_KEY", "controlled-secret");
    let root = TempDir::new().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (config, _, state) = fixture_with_port(&root, port);
    let executable = write_finite_restart_child_fixture(root.path());
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o600)).unwrap();
    let lifecycle = V3ManagedLifecycle::with_state_root(&config, &state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();

    let instances = state.join("instances");
    fs::create_dir_all(&instances).unwrap();
    let mut old_dirs = Vec::new();
    for idx in 0..3 {
        let old_id = format!("v3-fg-old-{idx}");
        let old_dir = instances.join(&old_id);
        fs::create_dir_all(&old_dir).unwrap();
        let mut old_decl = declaration.clone();
        old_decl.instance_id = old_id.clone();
        old_decl.config_digest = format!("old-digest-{idx}");
        write_json_atomic(&old_dir.join("instance.json"), &old_decl).unwrap();
        write_status(&old_dir, &old_id, V3ManagedRunState::Stopped, None).unwrap();
        let modified = std::time::SystemTime::now() - Duration::from_secs((48 - idx as u64) * 3600);
        fs::File::open(&old_dir)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        old_dirs.push(old_dir);
    }

    let other_dir = instances.join("v3-fg-other-config");
    fs::create_dir_all(&other_dir).unwrap();
    let mut other_decl = declaration.clone();
    other_decl.instance_id = "v3-fg-other-config".to_string();
    other_decl.config_path = "/tmp/unrelated-config.toml".to_string();
    write_json_atomic(&other_dir.join("instance.json"), &other_decl).unwrap();
    write_status(
        &other_dir,
        "v3-fg-other-config",
        V3ManagedRunState::Stopped,
        None,
    )
    .unwrap();
    let other_modified = std::time::SystemTime::now() - Duration::from_secs(72 * 3600);
    fs::File::open(&other_dir)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(other_modified))
        .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _ = rt.block_on(lifecycle.start_foreground(&executable));

    assert!(
        !old_dirs[0].exists(),
        "oldest >24h stopped dir for same config must be pruned by start_foreground"
    );
    assert!(old_dirs[1].exists(), "second newest stopped dir must stay");
    assert!(old_dirs[2].exists(), "newest stopped dir must stay");
    assert!(
        other_dir.exists(),
        "stopped dir for unrelated config must stay"
    );
}

#[cfg(unix)]
const EARLY_TERM_CHILD: &str = "RCC_TEST_TERM_AFTER_AGGREGATE_START";

#[cfg(unix)]
pub(super) fn signal_after_aggregate_start() {
    if std::env::var_os(EARLY_TERM_CHILD).is_some() {
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
    }
}

#[cfg(unix)]
#[test]
fn term_after_aggregate_start_drains_managed_child() {
    if std::env::var_os(EARLY_TERM_CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::term_after_aggregate_start_drains_managed_child",
                "--nocapture",
            ])
            .env(EARLY_TERM_CHILD, "1")
            .env("V3_LIFECYCLE_TEST_KEY", "controlled-secret")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let root = TempDir::new().unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (config, executable, state) = fixture_with_port(&root, port);
    let lifecycle = V3ManagedLifecycle::with_state_root(config, state);
    let (declaration, _) = lifecycle.declaration(&executable).unwrap();
    let dir = lifecycle.instance_dir(&declaration.instance_id);
    ensure_private_dir(&dir).unwrap();
    V3ManagedLifecycle::prepare_fresh_launch(&dir, &declaration).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(15),
            lifecycle.run_managed_child(&executable),
        )
        .await
        .unwrap()
        .unwrap();
    });
    let status: V3ManagedStatusRecord = read_json(&dir.join("status.json")).unwrap();
    assert_eq!(status.state, V3ManagedRunState::Stopped);
    assert!(!dir.join("pid.cache").exists());
    assert!(!managed_control_socket_path(&declaration.instance_id).exists());
}

#[test]
fn reap_accepts_symlinked_config_path_executable_alias_and_foreign_tmpdir_socket() {
    let root = TempDir::new().unwrap();
    let real_dir = root.path().join("real");
    let link_dir = root.path().join("link");
    fs::create_dir_all(&real_dir).unwrap();
    std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
    let real_config = real_dir.join("config.toml");
    let link_config = link_dir.join("config.toml");
    fs::write(&real_config, "version = 3\n").unwrap();

    let instance_id = "v3-symlink-reap-test";
    let instance_dir = root.path().join("instances").join(instance_id);
    ensure_private_dir(&instance_dir).unwrap();

    let published = V3ManagedInstanceDeclaration {
        schema_version: SCHEMA_VERSION,
        instance_id: instance_id.to_string(),
        config_path: real_config.to_string_lossy().into_owned(),
        config_digest: "digest-1".to_string(),
        executable_path: "/tmp/rccv3".to_string(),
        listeners: vec![],
    };
    let expected = V3ManagedInstanceDeclaration {
        schema_version: SCHEMA_VERSION,
        instance_id: instance_id.to_string(),
        config_path: link_config.to_string_lossy().into_owned(),
        config_digest: "digest-1".to_string(),
        executable_path: "/tmp/rcc".to_string(),
        listeners: vec![],
    };
    write_json_atomic(&instance_dir.join("instance.json"), &published).unwrap();
    write_status(&instance_dir, instance_id, V3ManagedRunState::Running, None).unwrap();

    let cache = V3ManagedPidCache {
        schema_version: SCHEMA_VERSION,
        instance_id: instance_id.to_string(),
        pid: 999_999_999,
        start_nonce: "nonce-1".to_string(),
        started_at_epoch_ms: 1,
        process_start_token: Some("macos:1:1".to_string()),
        retained_control: Some(V3RetainedControlGeneration {
            target: published.clone(),
            instance_id: "v3-prev".to_string(),
            start_nonce: "nonce-0".to_string(),
            started_at_epoch_ms: 0,
        }),
    };
    write_json_atomic(&instance_dir.join("pid.cache"), &cache).unwrap();

    let foreign_sock = root
        .path()
        .join(format!("foreign-tmp/routecodex-{instance_id}.sock"));
    let control = V3ManagedControlRecord {
        schema_version: SCHEMA_VERSION,
        instance_id: instance_id.to_string(),
        socket_path: foreign_sock.to_string_lossy().into_owned(),
        start_nonce: "nonce-1".to_string(),
    };
    write_json_atomic(&instance_dir.join("control.json"), &control).unwrap();

    reap_inactive_runtime_files(&instance_dir, &expected)
        .expect("symlinked config_path and foreign TMPDIR socket must reap cleanly");
    assert!(!instance_dir.join("pid.cache").exists());
    assert!(!instance_dir.join("control.json").exists());
    let status: V3ManagedStatusRecord = read_json(&instance_dir.join("status.json")).unwrap();
    assert_eq!(status.state, V3ManagedRunState::Stopped);
}

#[test]
fn interrupted_cross_declaration_restart_plan_is_discovered_and_reaped_cleanly() {
    let root = TempDir::new().unwrap();
    let config = root.path().join("config.toml");
    let prev = managed_test_declaration("v3-prev-owner", &config, "d-old", "/tmp/rccv3", 45559);
    let next = managed_test_declaration("v3-next-target", &config, "d-new", "/tmp/rccv3", 45559);
    let other =
        managed_test_declaration("v3-other-target", &config, "d-other", "/tmp/rccv3", 45559);

    let prev_dir = root.path().join("instances").join(&prev.instance_id);
    ensure_private_dir(&prev_dir).unwrap();
    write_json_atomic(&prev_dir.join("instance.json"), &prev).unwrap();
    write_status(
        &prev_dir,
        &prev.instance_id,
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    let cache = exited_test_cache(&prev, "nonce-prev");
    write_json_atomic(&prev_dir.join("pid.cache"), &cache).unwrap();
    write_json_atomic(
        &prev_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: prev.instance_id.clone(),
            start_nonce: cache.start_nonce.clone(),
            socket_path: managed_control_socket_path(&prev.instance_id)
                .display()
                .to_string(),
        },
    )
    .unwrap();
    write_json_atomic(
        &prev_dir.join(RESTART_PLAN_FILE),
        &V3ManagedRestartPlanRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: prev.instance_id.clone(),
            start_nonce: cache.start_nonce.clone(),
            executable_path: next.executable_path.clone(),
            target_declaration: Some(next.clone()),
            snapshots: false,
            snapshot_direct: false,
            snapshot_stages: None,
            sse_dump: false,
        },
    )
    .unwrap();

    assert!(
        find_interrupted_previous_owner_restart_for_target(root.path(), &other)
            .unwrap()
            .is_none()
    );
    let found = find_interrupted_previous_owner_restart_for_target(root.path(), &next)
        .unwrap()
        .expect("interrupted restart plan matching target must be found");
    assert_eq!(found.0, prev_dir);
    assert_eq!(found.1, prev);

    let _ = fs::remove_file(prev_dir.join(RESTART_PLAN_FILE));
    reap_inactive_runtime_files(&prev_dir, &prev)
        .expect("reaping after removing cross-declaration restart plan must succeed");
    assert!(!prev_dir.join("pid.cache").exists());
    assert!(!prev_dir.join("control.json").exists());
}

#[test]
fn terminal_cleanup_and_reap_accept_cross_digest_restart_plan_and_reject_unrelated_target() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    let other_config = root.path().join("other.toml");
    let old_owner = managed_test_declaration("v3-old-owner", &config, "d-old", "/tmp/rccv3", 45561);
    let new_target =
        managed_test_declaration("v3-new-target", &config, "d-new", "/tmp/rccv3", 45561);
    let unrelated = managed_test_declaration(
        "v3-unrelated",
        &other_config,
        "d-unrelated",
        "/tmp/rccv3",
        45562,
    );

    let owner_dir = root.path().join("instances").join(&old_owner.instance_id);
    ensure_private_dir(&owner_dir).unwrap();
    write_json_atomic(&owner_dir.join("instance.json"), &old_owner).unwrap();
    write_status(
        &owner_dir,
        &old_owner.instance_id,
        V3ManagedRunState::Stopped,
        None,
    )
    .unwrap();
    let cache = exited_test_cache(&old_owner, "nonce-cross");
    write_json_atomic(&owner_dir.join("pid.cache"), &cache).unwrap();
    write_json_atomic(
        &owner_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: old_owner.instance_id.clone(),
            start_nonce: cache.start_nonce.clone(),
            socket_path: managed_control_socket_path(&old_owner.instance_id)
                .display()
                .to_string(),
        },
    )
    .unwrap();

    // Unrelated target declaration must still be rejected.
    write_json_atomic(
        &owner_dir.join(RESTART_PLAN_FILE),
        &V3ManagedRestartPlanRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: old_owner.instance_id.clone(),
            start_nonce: cache.start_nonce.clone(),
            executable_path: unrelated.executable_path.clone(),
            target_declaration: Some(unrelated),
            snapshots: false,
            snapshot_direct: false,
            snapshot_stages: None,
            sse_dump: false,
        },
    )
    .unwrap();
    assert!(matches!(
        verify_generation_restart_plan_for_owner(&owner_dir, &cache, &old_owner),
        Err(V3LifecycleError::IdentityMismatch(_))
    ));

    // Valid cross-digest target declaration must be accepted and reaped.
    write_json_atomic(
        &owner_dir.join(RESTART_PLAN_FILE),
        &V3ManagedRestartPlanRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: old_owner.instance_id.clone(),
            start_nonce: cache.start_nonce.clone(),
            executable_path: new_target.executable_path.clone(),
            target_declaration: Some(new_target),
            snapshots: false,
            snapshot_direct: false,
            snapshot_stages: None,
            sse_dump: false,
        },
    )
    .unwrap();
    assert!(verify_generation_restart_plan_for_owner(&owner_dir, &cache, &old_owner).unwrap());
    reap_inactive_runtime_files(&owner_dir, &old_owner)
        .expect("reaping cross-digest restart plan for exited owner must succeed");
    assert!(!owner_dir.join(RESTART_PLAN_FILE).exists());
    assert!(!owner_dir.join("pid.cache").exists());
    assert!(!owner_dir.join("control.json").exists());
}

#[test]
fn rejected_previous_release_transfer_cleans_target_dir_before_reap() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    let prev = managed_test_declaration("v3-prev-live", &config, "d-old", "/tmp/rccv3", 45563);
    let target = managed_test_declaration("v3-next-live", &config, "d-new", "/tmp/rccv3", 45563);

    let prev_dir = root.path().join("instances").join(&prev.instance_id);
    let target_dir = root.path().join("instances").join(&target.instance_id);
    ensure_private_dir(&prev_dir).unwrap();
    ensure_private_dir(&target_dir).unwrap();
    write_json_atomic(&prev_dir.join("instance.json"), &prev).unwrap();

    let sock_path = root
        .path()
        .join(format!("routecodex-{}.sock", prev.instance_id));
    fs::write(&sock_path, b"").unwrap();
    let my_pid = std::process::id();
    let cache = V3ManagedPidCache {
        schema_version: SCHEMA_VERSION,
        instance_id: prev.instance_id.clone(),
        pid: my_pid,
        start_nonce: "nonce-live".into(),
        process_start_token: process_start_token(my_pid).unwrap(),
        started_at_epoch_ms: epoch_ms(),
        retained_control: None,
    };
    write_json_atomic(&prev_dir.join("pid.cache"), &cache).unwrap();
    write_json_atomic(
        &prev_dir.join("control.json"),
        &V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: prev.instance_id.clone(),
            start_nonce: cache.start_nonce.clone(),
            socket_path: sock_path.display().to_string(),
        },
    )
    .unwrap();

    let guard = prepare_previous_release_restart_transfer(&prev_dir, &prev, &target_dir, &target)
        .unwrap()
        .expect("cross-instance transfer must create guard");
    let transfer_path = target_dir.join(exec_restart::PREVIOUS_RELEASE_RESTART_FILE);
    assert!(transfer_path.exists());

    guard.reject();
    assert!(
        !transfer_path.exists(),
        "reject() must remove transfer file immediately before relaunch/reap"
    );
    reap_inactive_runtime_files(&target_dir, &target)
        .expect("reaping target dir immediately after reject() must succeed");
}
