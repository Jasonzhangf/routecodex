use super::*;
use crate::tests::{TEST_ENV_LOCK, TEST_HOOKS_INSTALL_RECORD_ENV};
use routecodex_v3_hooks::{CONTROL_BIND_ATTEMPT_ENV, CONTROL_BIND_RECEIPT_ENV};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use tempfile::TempDir;
use tokio::process::Command as TokioCommand;

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn write_record(root: &Path, bin_directory: &Path, record_path: &Path) {
    fs::write(
        record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": root,
        })
        .to_string(),
    )
    .unwrap();
}

const FAKE_BIND_RECEIPT_RUBY: &str = r##"def write_bind_receipt(path)
  stat = File.lstat(path)
  receipt_path = ENV.fetch("ROUTECODEX_HOOKSD_BIND_RECEIPT")
  receipt = {
    protocol: "rcc-hooks-control-bind-receipt/v1",
    attempt_id: ENV.fetch("ROUTECODEX_HOOKSD_BIND_ATTEMPT"),
    process_group_id: Process.getpgrp,
    socket_path: path,
    device: stat.dev,
    inode: stat.ino,
    is_socket: stat.socket?
  }
  temporary_path = "#{receipt_path}.tmp-#{Process.pid}"
  File.write(temporary_path, JSON.generate(receipt))
  File.rename(temporary_path, receipt_path)
end
"##;

struct TestHealthHolder {
    running: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    socket_path: PathBuf,
}

impl TestHealthHolder {
    fn bind(socket_path: &Path) -> Self {
        let listener = UnixListener::bind(socket_path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let thread_running = Arc::clone(&running);
        let thread = thread::spawn(move || {
            while thread_running.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = String::new();
                        if BufReader::new(stream.try_clone().unwrap())
                            .read_line(&mut request)
                            .is_ok()
                        {
                            let _ = writeln!(
                                stream,
                                r#"{{"protocol":"rcc-hooks-sidecar/v1","ok":true,"result":{{"status":"ok"}}}}"#
                            );
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            running,
            thread: Some(thread),
            socket_path: socket_path.to_path_buf(),
        }
    }

    fn health(&self) -> serde_json::Value {
        let mut stream = UnixStream::connect(&self.socket_path).unwrap();
        writeln!(stream, r#"{{"method":"health"}}"#).unwrap();
        let mut response = String::new();
        BufReader::new(stream).read_line(&mut response).unwrap();
        serde_json::from_str(&response).unwrap()
    }
}

impl Drop for TestHealthHolder {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        let _ = UnixStream::connect(&self.socket_path);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.socket_path);
    }
}

fn bind_receipt_files(instance_dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(instance_dir)
        .unwrap()
        .map(|entry| PathBuf::from(entry.unwrap().file_name()))
        .filter(|name| name.to_string_lossy().starts_with("hooks-sidecar-bind-"))
        .collect()
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_anchor_leader_stays_alive_through_readiness_and_stop() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    // A ready internal hooksd that stays alive like the real daemon.
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        "#!/bin/sh\nprintf '%s\\n' '{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
    );
    write_record(root.path(), &bin_directory, &record_path);
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let sidecar = start_configured_hooks_sidecar(&instance_dir)
        .await
        .unwrap()
        .expect("internal hooksd test sidecar must start");

    // Give the anchor a moment; if its piped stdin were dropped it would see
    // EOF and exit immediately, so this window is enough to catch that bug.
    tokio::time::sleep(Duration::from_millis(500)).await;

    // The lifecycle-owned anchor leader must still be alive after readiness.
    // The production start path keeps the piped `ChildStdin` owned by the
    // retained `Child`, so the `read -r line` anchor does not see EOF.
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE)).unwrap())
            .unwrap();
    let process_group_id = record["process_group_id"].as_i64().unwrap() as libc::pid_t;
    let leader_pid = record["leader_pid"].as_u64().unwrap() as libc::pid_t;
    assert_eq!(
        unsafe { libc::kill(leader_pid, 0) },
        0,
        "anchor leader {leader_pid} must not have exited after readiness"
    );
    assert!(
        hooks_sidecar_process_group_is_alive(&instance_dir).unwrap(),
        "owned process group must be alive after readiness"
    );

    sidecar.stop().await.unwrap();
    assert_eq!(
        unsafe { libc::kill(-process_group_id, 0) },
        -1,
        "stop must remove the complete owned process group"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_binary_starts_when_present_in_install_bin_directory() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    let hooksd_binary = bin_directory.join("rccv3-hooksd");
    fs::write(
        &hooksd_binary,
        "#!/bin/sh\nprintf '%s\\n' '{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&hooksd_binary).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hooksd_binary, permissions).unwrap();
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": root.path(),
        })
        .to_string(),
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);
    let sidecar = start_configured_hooks_sidecar(&instance_dir)
        .await
        .unwrap()
        .expect("internal hooksd test sidecar must start");
    sidecar.stop().await.unwrap();
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_receives_namespace_sockets_and_handlers_config() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let args_path = root.path().join("args.txt");
    let tui_socket = root.path().join("tui.sock");
    let desktop_socket = root.path().join("desktop.sock");
    let handlers_config = root.path().join("handlers.json");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(&tui_socket, "").unwrap();
    fs::write(&desktop_socket, "").unwrap();
    fs::write(&handlers_config, r#"{"schema_version":1,"handlers":[]}"#).unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n' '{{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            args_path.display()
        ),
    );
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": root.path(),
            "tui_appserver_socket": tui_socket,
            "desktop_appserver_socket": desktop_socket,
            "hooks_handlers_config": handlers_config,
        })
        .to_string(),
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let sidecar = start_configured_hooks_sidecar(&instance_dir)
        .await
        .unwrap()
        .expect("internal hooksd test sidecar must start");
    let args = fs::read_to_string(&args_path).unwrap();
    assert!(args.contains("--tui-appserver-socket"));
    assert!(args.contains("--desktop-appserver-socket"));
    assert!(args.contains("--handlers-config"));
    assert!(args.contains("--state-file"));
    assert!(args.contains("hooks-sidecar-state.json"));
    sidecar.stop().await.unwrap();
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_missing_binary_reports_hooks_unavailable_missing() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (sidecar, detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();

    assert!(sidecar.is_none());
    assert!(
        detail.unwrap().contains("hooks_unavailable:missing"),
        "missing internal hooksd must report hooks_unavailable:missing"
    );
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn missing_internal_hooksd_does_not_fall_back_to_legacy_supervisor() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let legacy_started = root.path().join("legacy-started");
    let supervisor_wrapper = root.path().join("supervisor-wrapper");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_executable(
        &supervisor_wrapper,
        &format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nprintf '%s\\n' '{{\"protocol\":\"routecodex-hooks-supervisor/v1\",\"ready\":true}}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
            legacy_started.display()
        ),
    );
    fs::write(
        &record_path,
        serde_json::json!({
            "supervisor_enabled": true,
            "bin_directory": bin_directory,
            "install_root": root.path(),
            "supervisor_wrapper": supervisor_wrapper,
        })
        .to_string(),
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (sidecar, detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();

    assert!(sidecar.is_none());
    assert!(
        detail.unwrap().contains("hooks_unavailable:missing"),
        "missing internal hooksd must fail closed, not select legacy supervisor"
    );
    assert!(!legacy_started.exists());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_crash_before_readiness_reports_hooks_unavailable_crashed() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_executable(&bin_directory.join("rccv3-hooksd"), "#!/bin/sh\nexit 17\n");
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (sidecar, detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();

    assert!(sidecar.is_none());
    assert!(
        detail.unwrap().contains("hooks_unavailable:crashed"),
        "internal hooksd crash must report hooks_unavailable:crashed"
    );
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_crash_after_readiness_degrades_running_instance() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_started = root.path().join("hooksd-started");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nprintf '%s\\n' '{{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}}'\nsleep 0.2\nexit 17\n",
            hooksd_started.display()
        ),
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-crash-after-readiness",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let supervisor = V3HooksSidecarSupervisor::spawn(
        instance_dir.clone(),
        "hooks-crash-after-readiness".to_string(),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = read_live_status_detail(&instance_dir, "hooks-crash-after-readiness")
            .unwrap()
            .unwrap_or_default();
        if detail.contains("hooks_unavailable:crashed") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "ready sidecar crash must publish unavailable running status: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(hooksd_started.exists());
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());

    let stop = supervisor.stop().await;
    assert!(
        stop.is_ok(),
        "cleanup after unavailable sidecar must be bounded"
    );
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_control_loss_degrades_running_instance_while_anchor_is_alive() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_pid_path = root.path().join("hooksd.pid");
    let hooksd_script = root.path().join("fake-hooksd.rb");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(
        &hooksd_script,
        [
            FAKE_BIND_RECEIPT_RUBY,
            r#"require "socket"
require "json"

socket = UNIXServer.new(ARGV[0])
write_bind_receipt(ARGV[0])
puts JSON.generate({ protocol: "rcc-hooks-sidecar/v1", ready: true })
$stdout.flush
loop do
  client = socket.accept
  line = client.gets
  next unless line
  request = JSON.parse(line)
  if request["method"] == "health"
    client.puts JSON.generate({
      protocol: "rcc-hooks-sidecar/v1",
      ok: true,
      result: { status: "ok" }
    })
  end
  client.close
end
"#,
        ]
        .concat(),
    )
    .unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\n/usr/bin/ruby '{}' \"$2\" &\nhooksd_pid=$!\nprintf '%s\\n' \"$hooksd_pid\" > '{}'\nwait \"$hooksd_pid\" || true\nwhile :; do sleep 1; done\n",
            hooksd_script.display(),
            hooksd_pid_path.display()
        ),
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-control-loss",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let supervisor =
        V3HooksSidecarSupervisor::spawn(instance_dir.clone(), "hooks-control-loss".to_string());
    let process_record_path = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let record = loop {
        if hooksd_pid_path.exists() {
            if let Ok(record) = read_json::<serde_json::Value>(&process_record_path) {
                if record["control_socket_identity"].is_object() {
                    break record;
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "internal hooksd was not adopted with a control socket identity"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(
        bind_receipt_files(&instance_dir).is_empty(),
        "successful adoption must consume the per-attempt bind receipt"
    );
    let hooksd_pid: libc::pid_t = fs::read_to_string(&hooksd_pid_path)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let leader_pid = record["leader_pid"].as_u64().unwrap() as libc::pid_t;
    assert_ne!(hooksd_pid, leader_pid);
    assert_eq!(
        unsafe { libc::kill(leader_pid, 0) },
        0,
        "the lifecycle anchor must remain alive before the failure injection"
    );
    assert_eq!(unsafe { libc::kill(hooksd_pid, libc::SIGKILL) }, 0);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = read_live_status_detail(&instance_dir, "hooks-control-loss")
            .unwrap()
            .unwrap_or_default();
        if detail.contains("hooks_unavailable:crashed")
            && detail.contains("control socket became unavailable")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "control loss must publish unavailable running status: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(!process_record_path.exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
    assert!(supervisor.stop().await.is_ok());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_invalid_health_response_degrades_running_instance() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_pid_path = root.path().join("hooksd.pid");
    let hooksd_script = root.path().join("fake-hooksd.rb");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(
        &hooksd_script,
        [
            FAKE_BIND_RECEIPT_RUBY,
            r#"require "socket"
require "json"

socket = UNIXServer.new(ARGV[0])
write_bind_receipt(ARGV[0])
puts JSON.generate({ protocol: "rcc-hooks-sidecar/v1", ready: true })
$stdout.flush
loop do
  client = socket.accept
  begin
    client.gets
    client.puts JSON.generate({
      protocol: "rcc-hooks-sidecar/v1",
      ok: false,
      error: "deliberately invalid"
    })
  rescue
  end
  client.close
end
"#,
        ]
        .concat(),
    )
    .unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\n/usr/bin/ruby '{}' \"$2\" &\nhooksd_pid=$!\nprintf '%s\\n' \"$hooksd_pid\" > '{}'\nwait \"$hooksd_pid\" || true\nwhile :; do sleep 1; done\n",
            hooksd_script.display(),
            hooksd_pid_path.display()
        ),
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-control-loss-invalid",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let supervisor = V3HooksSidecarSupervisor::spawn(
        instance_dir.clone(),
        "hooks-control-loss-invalid".to_string(),
    );
    let process_record_path = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if hooksd_pid_path.exists() {
            if let Ok(record) = read_json::<serde_json::Value>(&process_record_path) {
                if record["control_socket_identity"].is_object() {
                    break;
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "internal hooksd was not adopted with a control socket identity"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = read_live_status_detail(&instance_dir, "hooks-control-loss-invalid")
            .unwrap()
            .unwrap_or_default();
        if detail.contains("hooks_unavailable:crashed")
            && detail.contains("control socket became unavailable")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "an invalid health response must publish unavailable running status: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(!process_record_path.exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
    assert!(supervisor.stop().await.is_ok());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_socket_loss_before_identity_capture_degrades_running_instance() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_script = root.path().join("fake-hooksd.rb");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(
        &hooksd_script,
        [
            FAKE_BIND_RECEIPT_RUBY,
            r#"require "socket"
require "json"

socket = UNIXServer.new(ARGV[0])
write_bind_receipt(ARGV[0])
puts JSON.generate({ protocol: "rcc-hooks-sidecar/v1", ready: true })
$stdout.flush
socket.close
File.unlink(ARGV[0])
sleep
"#,
        ]
        .concat(),
    )
    .unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\n/usr/bin/ruby '{}' \"$2\" &\nwait $!\n",
            hooksd_script.display()
        ),
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-identity-race",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let supervisor =
        V3HooksSidecarSupervisor::spawn(instance_dir.clone(), "hooks-identity-race".to_string());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = read_live_status_detail(&instance_dir, "hooks-identity-race")
            .unwrap()
            .unwrap_or_default();
        if detail.contains("hooks_unavailable:crashed")
            && detail.contains("control socket became unavailable")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "socket loss before identity capture must publish unavailable running status: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
    assert!(supervisor.stop().await.is_ok());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_replacement_socket_degrades_running_instance() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_script = root.path().join("fake-hooksd.rb");
    let replacement_script = root.path().join("replacement-hooksd.rb");
    let replacement_ready = root.path().join("replacement.ready");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(
        &hooksd_script,
        [
            FAKE_BIND_RECEIPT_RUBY,
            r#"require "socket"
require "json"

socket = UNIXServer.new(ARGV[0])
write_bind_receipt(ARGV[0])
puts JSON.generate({ protocol: "rcc-hooks-sidecar/v1", ready: true })
$stdout.flush
loop do
  client = socket.accept
  client.gets
  client.puts JSON.generate({
    protocol: "rcc-hooks-sidecar/v1",
    ok: true,
    result: { status: "ok" }
  })
  client.close
end
"#,
        ]
        .concat(),
    )
    .unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\n/usr/bin/ruby '{}' \"$2\" &\nwait $!\n",
            hooksd_script.display()
        ),
    );
    fs::write(
        &replacement_script,
        r#"require "socket"
require "json"

path = ARGV[0]
ready = ARGV[1]
File.unlink(path) if File.exist?(path)
socket = UNIXServer.new(path)
File.write(ready, "ready")
loop do
  client = socket.accept
  client.gets
  client.puts JSON.generate({
    protocol: "rcc-hooks-sidecar/v1",
    ok: true,
    result: { status: "ok" }
  })
  client.close
end
"#,
    )
    .unwrap();
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-replacement-socket",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let supervisor = V3HooksSidecarSupervisor::spawn(
        instance_dir.clone(),
        "hooks-replacement-socket".to_string(),
    );
    let process_record_path = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !read_json::<serde_json::Value>(&process_record_path)
        .map(|record| record["control_socket_identity"].is_object())
        .unwrap_or(false)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "internal hooksd was not adopted with a control socket identity"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let control_socket = instance_dir.join("hooks-sidecar.sock");
    fs::remove_file(&control_socket).unwrap();
    let mut replacement = Command::new("/usr/bin/ruby")
        .arg(&replacement_script)
        .arg(&control_socket)
        .arg(&replacement_ready)
        .process_group(0)
        .spawn()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !replacement_ready.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "replacement socket did not become ready"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = read_live_status_detail(&instance_dir, "hooks-replacement-socket")
            .unwrap()
            .unwrap_or_default();
        if detail.contains("hooks_unavailable:crashed")
            && detail.contains("control socket became unavailable")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a replacement control socket must publish unavailable running status: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(control_socket.exists());
    assert!(supervisor.stop().await.is_ok());
    assert_eq!(
        unsafe { libc::kill(replacement.id() as libc::pid_t, libc::SIGKILL) },
        0
    );
    let _ = replacement.wait();
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_wrong_protocol_health_degrades_running_instance() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_script = root.path().join("wrong-protocol-hooksd.rb");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(
        &hooksd_script,
        [
            FAKE_BIND_RECEIPT_RUBY,
            r#"require "socket"
require "json"

socket = UNIXServer.new(ARGV[0])
write_bind_receipt(ARGV[0])
puts JSON.generate({ protocol: "rcc-hooks-sidecar/v1", ready: true })
$stdout.flush
loop do
  client = socket.accept
  client.gets
  client.puts JSON.generate({
    protocol: "wrong-hooks-sidecar/v1",
    ok: true,
    result: { status: "ok" }
  })
  client.close
end
"#,
        ]
        .concat(),
    )
    .unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        &format!(
            "#!/bin/sh\n/usr/bin/ruby '{}' \"$2\" &\nwait $!\n",
            hooksd_script.display()
        ),
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-wrong-protocol",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let supervisor =
        V3HooksSidecarSupervisor::spawn(instance_dir.clone(), "hooks-wrong-protocol".to_string());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = read_live_status_detail(&instance_dir, "hooks-wrong-protocol")
            .unwrap()
            .unwrap_or_default();
        if detail.contains("hooks_unavailable:crashed")
            && detail.contains("control socket became unavailable")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a wrong-protocol health response must publish unavailable running status: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert!(!instance_dir.join("hooks-sidecar.sock").exists());
    assert!(supervisor.stop().await.is_ok());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_start_failure_removes_control_socket_after_owned_group_stops() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    let hooksd_binary = bin_directory.join("rccv3-hooksd");
    let bind_failure_script = root.path().join("bind-then-fail.rb");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    fs::write(
        &bind_failure_script,
        format!(
            "{FAKE_BIND_RECEIPT_RUBY}
require \"socket\"
require \"json\"
socket = UNIXServer.new(ARGV[0])
write_bind_receipt(ARGV[0])
sleep 0.1
exit 17
"
        ),
    )
    .unwrap();
    write_executable(
        &hooksd_binary,
        &format!(
            "#!/bin/sh\n/usr/bin/ruby '{}' \"$2\"\n",
            bind_failure_script.display()
        ),
    );
    write_record(root.path(), &bin_directory, &record_path);
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let error = match start_configured_hooks_sidecar(&instance_dir).await {
        Ok(_) => panic!("the first start must fail after binding and crashing"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("hooks_unavailable:crashed"),
        "the startup failure must preserve the crashed reason: {error}"
    );
    let control_socket = instance_dir.join("hooks-sidecar.sock");
    assert!(
        !control_socket.exists(),
        "a failed startup must remove the control socket it owned"
    );
    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert!(
        bind_receipt_files(&instance_dir).is_empty(),
        "failed-start cleanup must remove the consumed bind receipt"
    );

    write_executable(
        &hooksd_binary,
        "#!/bin/sh\nprintf '%s\\n' '{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
    );
    let sidecar = start_configured_hooks_sidecar(&instance_dir)
        .await
        .expect("the second start must not fail with AddrInUse")
        .expect("the ready sidecar must start");
    sidecar.stop().await.unwrap();
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_failure_reads_bind_receipt_after_owned_group_stops() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let bind_on_termination_script = root.path().join("bind-on-termination.rb");
    fs::create_dir(&instance_dir).unwrap();
    fs::write(
        &bind_on_termination_script,
        format!(
            "{FAKE_BIND_RECEIPT_RUBY}
require \"socket\"
require \"json\"
socket = nil
trap(\"TERM\") do
  if socket
    write_bind_receipt(ARGV[0])
    socket.close
  end
  exit 0
end
socket = UNIXServer.new(ARGV[0])
sleep
"
        ),
    )
    .unwrap();
    let control_socket = instance_dir.join("hooks-sidecar.sock");
    let group_leader = TokioCommand::new("/bin/sh")
        .arg("-c")
        .arg("trap '' TERM INT; trap 'exit 0' USR1; read -r line")
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let process_group_id = group_leader.id().unwrap() as libc::pid_t;
    let leader_start_token = process_start_token(process_group_id as u32)
        .unwrap()
        .unwrap();
    let attempt =
        HooksSidecarBindAttempt::new(&instance_dir, process_group_id, &leader_start_token);
    let stderr_path = root.path().join("bind-on-termination.stderr");
    let mut child = TokioCommand::new("/usr/bin/ruby")
        .arg(&bind_on_termination_script)
        .arg(&control_socket)
        .env(CONTROL_BIND_RECEIPT_ENV, &attempt.receipt_path)
        .env(CONTROL_BIND_ATTEMPT_ENV, &attempt.attempt_id)
        .stdout(Stdio::null())
        .stderr(File::create(&stderr_path).unwrap())
        .process_group(process_group_id)
        .spawn()
        .unwrap();
    let started = tokio::time::Instant::now();
    let deadline = started + Duration::from_secs(2);
    let socket_bytes = control_socket.as_os_str().len();
    while !control_socket.exists() {
        let status = child.try_wait().unwrap();
        assert!(
            status.is_none() && tokio::time::Instant::now() < deadline,
            "fixture did not bind at {control_socket:?} ({socket_bytes} bytes), ruby status={status:?}, stderr={:?}",
            fs::read_to_string(&stderr_path).unwrap()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    eprintln!(
        "fixture bound {control_socket:?} ({socket_bytes} bytes) in {:?}, ruby status={:?}, stderr={:?}",
        started.elapsed(),
        child.try_wait().unwrap(),
        fs::read_to_string(&stderr_path).unwrap()
    );
    assert!(
        !attempt.receipt_path.exists(),
        "fixture must publish only from its termination trap"
    );

    let error = match finish_sidecar_start_failure(
        V3LifecycleError::HooksSidecarStartCancelled,
        Some(child),
        group_leader,
        process_group_id,
        process_group_id as u32,
        &leader_start_token,
        &instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE),
        Some(&control_socket),
        None,
    )
    .await
    {
        Ok(_) => panic!("cancelled start failure must propagate error"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        V3LifecycleError::HooksSidecarStartCancelled
    ));

    assert!(
        !control_socket.exists(),
        "cleanup must consume the bind receipt published immediately before the owned group exits"
    );
    assert!(
        bind_receipt_files(&instance_dir).is_empty(),
        "the consumed receipt must be removed"
    );
    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_failed_bind_preserves_preexisting_live_socket_and_health() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    let control_socket = instance_dir.join("hooks-sidecar.sock");
    let holder = TestHealthHolder::bind(&control_socket);
    let holder_identity = fs::symlink_metadata(&control_socket).unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        "#!/bin/sh\n/usr/bin/ruby -rsocket -e 'UNIXServer.new(ARGV[0])' \"$2\"\n",
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "hooks-preexisting-holder",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (sidecar, detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();
    assert!(sidecar.is_none());
    let detail = detail.unwrap();
    assert!(detail.contains("hooks_unavailable:crashed"));
    assert!(detail.contains("exited before readiness"));
    assert!(
        control_socket.exists(),
        "failed bind must preserve the holder path"
    );
    let after = fs::symlink_metadata(&control_socket).unwrap();
    assert_eq!(after.dev(), holder_identity.dev());
    assert_eq!(after.ino(), holder_identity.ino());
    assert!(after.file_type().is_socket());
    let health = holder.health();
    assert_eq!(health["ok"], true);
    assert_eq!(health["result"]["status"], "ok");

    let stderr = fs::read_to_string(instance_dir.join("hooks-sidecar.stderr.log")).unwrap();
    assert!(
        stderr.contains("Address already in use"),
        "OS error must remain durable: {stderr}"
    );
    let status: V3ManagedStatusRecord = read_json(&instance_dir.join("status.json")).unwrap();
    assert_eq!(status.state, V3ManagedRunState::Running);
    assert_eq!(status.detail.as_deref(), None);
    assert_eq!(
        fs::read_to_string(instance_dir.join("pid.cache")).unwrap(),
        "runtime-pid"
    );
    assert_eq!(
        fs::read_to_string(instance_dir.join("control.json")).unwrap(),
        "runtime-control"
    );
    assert!(
        bind_receipt_files(&instance_dir).is_empty(),
        "a failed bind must leave no receipt claiming the holder socket"
    );
    assert!(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists(),
        "the unresolved process record must be retained while the socket identity is unknown"
    );

    drop(holder);
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_failure_without_bind_receipt_preserves_socket_and_process_record() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        "#!/bin/sh\n/usr/bin/ruby -rsocket -e 'UNIXServer.new(ARGV[0]); exit 17' \"$2\"\n",
    );
    write_record(root.path(), &bin_directory, &record_path);
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (first_sidecar, first_detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();
    assert!(first_sidecar.is_none());
    let first_detail = first_detail.unwrap();
    assert!(first_detail.contains("hooks_unavailable:crashed"));
    assert!(first_detail.contains("control socket identity is unavailable"));

    let control_socket = instance_dir.join("hooks-sidecar.sock");
    let process_record = instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE);
    assert!(control_socket.exists());
    assert!(process_record.exists());
    let first_identity = fs::symlink_metadata(&control_socket).unwrap();

    let (second_sidecar, second_detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();
    assert!(second_sidecar.is_none());
    let second_detail = second_detail.unwrap();
    assert!(second_detail.contains("control socket identity is unavailable"));
    assert!(control_socket.exists());
    assert!(process_record.exists());
    let second_identity = fs::symlink_metadata(&control_socket).unwrap();
    assert_eq!(second_identity.dev(), first_identity.dev());
    assert_eq!(second_identity.ino(), first_identity.ino());

    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn stale_record_without_control_socket_identity_preserves_current_leaf_and_runtime() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        "#!/bin/sh\nprintf '%s\\n' '{\"protocol\":\"rcc-hooks-sidecar/v1\",\"ready\":true}'\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
    );
    write_record(root.path(), &bin_directory, &record_path);

    // A previous run was killed before it could persist the control-socket
    // identity. The current leaf belongs to a different live holder.
    let control_socket = instance_dir.join("hooks-sidecar.sock");
    let holder = TestHealthHolder::bind(&control_socket);
    let holder_identity = fs::symlink_metadata(&control_socket).unwrap();
    let mut dead_child = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let process_group_id = dead_child.id() as libc::pid_t;
    let leader_start_token = process_start_token(process_group_id as u32)
        .unwrap()
        .unwrap();
    assert_eq!(unsafe { libc::kill(-process_group_id, libc::SIGKILL) }, 0);
    dead_child.wait().unwrap();
    fs::write(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE),
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "process_group_id": process_group_id,
            "leader_pid": process_group_id,
            "leader_start_token": leader_start_token,
        })
        .to_string(),
    )
    .unwrap();
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    write_status(
        &instance_dir,
        "stale-identity-runtime",
        V3ManagedRunState::Running,
        None,
    )
    .unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (sidecar, detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();
    let sidecar_started = sidecar.is_some();
    if let Some(sidecar) = sidecar {
        sidecar.stop().await.unwrap();
    }

    assert!(
        !sidecar_started,
        "optional hooks must not start over an unowned socket"
    );
    let detail = detail.expect("the unresolved ownership must be reported");
    assert!(
        detail.contains("control socket identity is unavailable"),
        "unexpected optional-hooks detail: {detail}"
    );
    assert!(
        control_socket.exists(),
        "the current leaf must remain protected"
    );
    let after = fs::symlink_metadata(&control_socket).unwrap();
    assert_eq!(after.dev(), holder_identity.dev());
    assert_eq!(after.ino(), holder_identity.ino());
    assert!(after.file_type().is_socket());
    let health = holder.health();
    assert_eq!(health["result"]["status"], "ok");
    assert!(
        instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists(),
        "the unresolved process record must remain for recovery"
    );
    assert_eq!(
        fs::read_to_string(instance_dir.join("pid.cache")).unwrap(),
        "runtime-pid"
    );
    assert_eq!(
        fs::read_to_string(instance_dir.join("control.json")).unwrap(),
        "runtime-control"
    );
    let status: V3ManagedStatusRecord = read_json(&instance_dir.join("status.json")).unwrap();
    assert_eq!(status.state, V3ManagedRunState::Running);
    assert_eq!(status.detail.as_deref(), None);

    drop(holder);
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn stale_live_hooks_group_is_unavailable_instead_of_aborting_start() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_record(root.path(), &bin_directory, &record_path);
    // A foreign process group is alive and a matching process record is
    // persisted from a previous run. Startup must not adopt or signal it, and
    // must not abort the main service.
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
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let (sidecar, detail) = start_managed_hooks_sidecar(&instance_dir).await.unwrap();

    assert!(sidecar.is_none(), "stale foreign group must not be adopted");
    let detail = detail.expect("unavailable startup must carry a detail");
    assert!(
        detail.contains("hooks_unavailable:"),
        "stale live group must report hooks_unavailable: {detail}"
    );
    assert!(
        detail.contains("still alive"),
        "unavailable detail must keep the exact reason: {detail}"
    );
    // The foreign group must be untouched and the main-service caches intact.
    assert!(instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert_eq!(unsafe { libc::kill(-process_group_id, libc::SIGKILL) }, 0);
    let _ = child.wait().await;
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}

#[tokio::test]
#[cfg(unix)]
async fn internal_hooksd_readiness_timeout_reports_hooks_unavailable_timeout() {
    let _guard = TEST_ENV_LOCK.lock_async().await;
    let root = TempDir::new().unwrap();
    let instance_dir = root.path().join("instance");
    let record_path = root.path().join("install.json");
    let bin_directory = root.path().join("bin");
    fs::create_dir(&instance_dir).unwrap();
    fs::create_dir(&bin_directory).unwrap();
    write_executable(
        &bin_directory.join("rccv3-hooksd"),
        "#!/bin/sh\ntrap 'exit 0' TERM INT\nwhile :; do sleep 1; done\n",
    );
    write_record(root.path(), &bin_directory, &record_path);
    fs::write(instance_dir.join("pid.cache"), "runtime-pid").unwrap();
    fs::write(instance_dir.join("control.json"), "runtime-control").unwrap();
    std::env::set_var(TEST_HOOKS_INSTALL_RECORD_ENV, &record_path);

    let error = match start_configured_hooks_sidecar_with_timeout(
        &instance_dir,
        Duration::from_millis(250),
    )
    .await
    {
        Ok(_) => panic!("readiness timeout must fail closed"),
        Err(error) => error,
    };

    assert!(
        error.to_string().contains("hooks_unavailable:timeout"),
        "internal hooksd readiness timeout must report hooks_unavailable:timeout"
    );
    assert!(instance_dir.join("pid.cache").exists());
    assert!(instance_dir.join("control.json").exists());
    assert!(!instance_dir.join(HOOKS_SIDECAR_PROCESS_FILE).exists());
    std::env::remove_var(TEST_HOOKS_INSTALL_RECORD_ENV);
}
