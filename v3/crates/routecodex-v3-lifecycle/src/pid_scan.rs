use super::*;

const NETSTAT_TCP_PROTOCOLS: &[(&str, bool)] = &[("tcp4", true), ("tcp6", true), ("tcp46", true)];
const ZOMBIE_PROCESS_STATES: &[(&str, bool)] = &[("Z", true), ("Z+", true)];

pub(crate) fn is_zombie_process_state(state: &str) -> bool {
    routecodex_v3_config::table_fsm::contains_key(ZOMBIE_PROCESS_STATES, state)
}

pub(crate) fn explicit_listener_pids_for_ports(
    ports: &BTreeSet<u16>,
) -> Result<Vec<u32>, V3LifecycleError> {
    let mut pids = BTreeSet::new();
    for port in ports {
        for pid in listening_pids_for_port(*port)? {
            if pid != std::process::id() {
                pids.insert(pid);
            }
        }
    }
    Ok(pids.into_iter().collect())
}

/// 收集与目标 listener 端口重叠、pid.cache 记录存活、但当前不再监听目标端口的
/// 残留 managed child PID。start 抢占实例后，旧 run-managed-child 可能已释放端口
/// 但进程仍存活并保持 tty 前台进程组（导致 Ctrl+C 信号发到错误进程）；这类残留
/// 无法通过按端口 lsof 发现，必须按 instance pid.cache 补全。
pub(crate) fn instance_residual_pids_for_listener_set(
    state_root: &Path,
    listeners: &[V3ManagedListenerDeclaration],
) -> Result<Vec<u32>, V3LifecycleError> {
    let target_ports = listeners
        .iter()
        .filter(|listener| is_business_listener_declaration(listener))
        .map(|listener| listener.port)
        .collect::<BTreeSet<_>>();
    let instances_root = state_root.join("instances");
    if !instances_root.exists() {
        return Ok(Vec::new());
    }
    let mut residual = BTreeSet::new();
    for entry in fs::read_dir(&instances_root)? {
        let path = entry?.path();
        if !path.is_dir() {
            continue;
        }
        let pid_path = path.join("pid.cache");
        let Ok(pid_cache) = read_json::<V3ManagedPidCache>(&pid_path) else {
            continue;
        };
        if !pid_is_alive(pid_cache.pid) || pid_cache.pid == std::process::id() {
            continue;
        }
        let Some(expected_start_token) = pid_cache.process_start_token.as_deref() else {
            continue;
        };
        if process_start_token(pid_cache.pid)?.as_deref() != Some(expected_start_token) {
            continue;
        }
        let declaration_path = path.join("instance.json");
        let Ok(published) = read_json::<V3ManagedInstanceDeclaration>(&declaration_path) else {
            continue;
        };
        let overlaps = published
            .listeners
            .iter()
            .filter(|listener| is_business_listener_declaration(listener))
            .any(|listener| target_ports.contains(&listener.port));
        if !overlaps {
            continue;
        }
        let listening = listening_ports_for_pid(pid_cache.pid)?;
        let still_listening_target = listening.iter().any(|port| target_ports.contains(port));
        if !still_listening_target {
            residual.insert(pid_cache.pid);
        }
    }
    Ok(residual.into_iter().collect())
}

pub(crate) fn listening_pids_for_port(port: u16) -> Result<Vec<u32>, V3LifecycleError> {
    #[cfg(target_os = "macos")]
    {
        let rows = netstat_listener_rows()?;
        let pids = rows
            .iter()
            .filter(|row| row.port == port)
            .map(|row| row.pid)
            .collect::<BTreeSet<_>>();
        Ok(pids.into_iter().collect())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let output = Command::new("lsof")
            .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-t"])
            .output()
            .map_err(|error| {
                V3LifecycleError::Validation(format!(
                    "failed to discover explicit listener PID for port {port}: {error}"
                ))
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if !output.status.success() && stdout.trim().is_empty() {
            return Ok(Vec::new());
        }
        if !output.status.success() {
            return Err(V3LifecycleError::Validation(format!(
                "failed to discover explicit listener PID for port {port}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let mut pids = Vec::new();
        for line in stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let pid = line.parse::<u32>().map_err(|error| {
                V3LifecycleError::Validation(format!(
                    "lsof returned non-numeric listener PID for port {port}: {line}: {error}"
                ))
            })?;
            if pid > 0 {
                pids.push(pid);
            }
        }
        Ok(pids)
    }
}

pub(crate) fn guard_explicit_listener_pids_are_scoped_to_target_ports(
    pids: &[u32],
    target_ports: &BTreeSet<u16>,
) -> Result<(), V3LifecycleError> {
    for pid in pids {
        let listening_ports = listening_ports_for_pid(*pid)?;
        let extra_ports = listening_ports
            .difference(target_ports)
            .copied()
            .collect::<BTreeSet<_>>();
        if !extra_ports.is_empty() {
            return Err(V3LifecycleError::Validation(format!(
                "refusing to signal listener PID {pid} because it also owns non-target listener ports {}; target_ports={}",
                format_u16_set(&extra_ports),
                format_u16_set(target_ports)
            )));
        }
    }
    Ok(())
}

pub(crate) fn guard_managed_listener_pids(
    state_root: &Path,
    declaration: &V3ManagedInstanceDeclaration,
    pids: &[u32],
    target_ports: &BTreeSet<u16>,
) -> Result<(), V3LifecycleError> {
    for &pid in pids {
        let mut allowed_ports = target_ports.clone();
        let mut matching_owner = None;
        for entry in fs::read_dir(state_root.join("instances"))? {
            let path = entry?.path();
            let Ok(published) =
                read_json::<V3ManagedInstanceDeclaration>(&path.join("instance.json"))
            else {
                continue;
            };
            let Ok(cached) = read_json::<V3ManagedPidCache>(&path.join("pid.cache")) else {
                continue;
            };
            if cached.pid != pid
                || cached.process_start_token.is_none()
                || process_start_token(pid)? != cached.process_start_token
            {
                continue;
            }
            if matching_owner.is_some() {
                return Err(V3LifecycleError::IdentityMismatch(
                    "multiple managed records claim the same process generation".into(),
                ));
            }
            matching_owner = Some((path, published, cached));
        }
        if let Some((path, published, cached)) = matching_owner {
            let control = read_json::<V3ManagedControlRecord>(&path.join("control.json"));
            if let Ok(control) = control {
                let same_path = matches!(
                    (fs::canonicalize(&published.config_path), fs::canonicalize(&declaration.config_path)),
                    (Ok(left), Ok(right)) if left == right
                );
                if published.schema_version == SCHEMA_VERSION
                    && cached.schema_version == SCHEMA_VERSION
                    && control.schema_version == SCHEMA_VERSION
                    && path.file_name().and_then(|name| name.to_str())
                        == Some(&published.instance_id)
                    && cached.instance_id == published.instance_id
                    && control.instance_id == published.instance_id
                    && !cached.start_nonce.is_empty()
                    && cached.start_nonce == control.start_nonce
                    && Path::new(&control.socket_path).is_absolute()
                    && control_socket_matches_instance(
                        Path::new(&control.socket_path),
                        &published.instance_id,
                    )
                    && same_path
                    && same_managed_listener_set(&published.listeners, &declaration.listeners)
                {
                    allowed_ports.extend(
                        published
                            .listeners
                            .iter()
                            .filter(|listener| listener.server_id == "admin_webui")
                            .map(|listener| listener.port),
                    );
                }
            }
        }
        guard_explicit_listener_pids_are_scoped_to_target_ports(&[pid], &allowed_ports)?;
    }
    Ok(())
}

pub(crate) fn listening_ports_for_pid(pid: u32) -> Result<BTreeSet<u16>, V3LifecycleError> {
    #[cfg(target_os = "macos")]
    {
        Ok(netstat_listener_rows()?
            .into_iter()
            .filter(|row| row.pid == pid)
            .map(|row| row.port)
            .collect())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let pid_arg = pid.to_string();
        let output = Command::new("lsof")
            .args(["-nP", "-a", "-p", &pid_arg, "-iTCP", "-sTCP:LISTEN", "-Fn"])
            .output()
            .map_err(|error| {
                V3LifecycleError::Validation(format!(
                    "failed to discover listener ports for PID {pid}: {error}"
                ))
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.code() == Some(1) && stdout.trim().is_empty() && stderr.trim().is_empty() {
            return Ok(BTreeSet::new());
        }
        if !output.status.success() {
            return Err(V3LifecycleError::Validation(format!(
                "refusing to signal PID {pid}: lsof exited with {} ({})",
                output.status,
                stderr.trim()
            )));
        }
        let mut ports = BTreeSet::new();
        for line in stdout
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('n'))
        {
            let Some(port) = line
                .rsplit(':')
                .next()
                .and_then(|candidate| candidate.parse::<u16>().ok())
            else {
                continue;
            };
            ports.insert(port);
        }
        Ok(ports)
    }
}

#[cfg(target_os = "macos")]
fn netstat_listener_rows() -> Result<Vec<NetstatListenerRow>, V3LifecycleError> {
    let output = Command::new("netstat")
        .args(["-anv", "-p", "tcp"])
        .output()
        .map_err(|error| {
            V3LifecycleError::Validation(format!(
                "failed to read macOS listener table via netstat: {error}"
            ))
        })?;
    if !output.status.success() {
        return Err(V3LifecycleError::Validation(format!(
            "failed to read macOS listener table via netstat: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(parse_netstat_listener_rows(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy)]
struct NetstatListenerRow {
    pid: u32,
    port: u16,
}

#[cfg(target_os = "macos")]
fn parse_netstat_listener_rows(stdout: &str) -> Vec<NetstatListenerRow> {
    stdout
        .lines()
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() < 11
                || !routecodex_v3_config::table_fsm::contains_key(NETSTAT_TCP_PROTOCOLS, fields[0])
                || fields[5] != "LISTEN"
            {
                return None;
            }
            let port = fields[3].rsplit('.').next()?.parse::<u16>().ok()?;
            let pid = fields[10].rsplit(':').next()?.parse::<u32>().ok()?;
            Some(NetstatListenerRow { pid, port })
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum V3LifecycleSignal {
    Terminate,
    Kill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignalDisposition {
    Delivered,
    AlreadyGone,
    Skipped,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SignalOutcome {
    pub(crate) pid: u32,
    pub(crate) signal: V3LifecycleSignal,
    pub(crate) disposition: SignalDisposition,
}

pub(crate) fn signal_explicit_listener_pids(
    pids: &[u32],
    signal: V3LifecycleSignal,
    outcomes: &mut Vec<SignalOutcome>,
) -> Result<(), V3LifecycleError> {
    for &pid in pids {
        outcomes.push(signal_explicit_pid(pid, signal)?);
    }
    Ok(())
}

pub(crate) fn with_signal_effects(
    error: V3LifecycleError,
    outcomes: &[SignalOutcome],
) -> V3LifecycleError {
    let delivered: Vec<_> = outcomes
        .iter()
        .filter(|s| s.disposition == SignalDisposition::Delivered)
        .map(|s| format!("{:?} PID {}", s.signal, s.pid))
        .collect();
    if delivered.is_empty() {
        error
    } else {
        V3LifecycleError::PartialSignal {
            source: Box::new(error),
            delivered: delivered.join(", "),
        }
    }
}

pub(crate) fn signal_explicit_pid(
    pid: u32,
    signal: V3LifecycleSignal,
) -> Result<SignalOutcome, V3LifecycleError> {
    let outcome = |disposition| SignalOutcome {
        pid,
        signal,
        disposition,
    };
    if pid == 0 || pid == std::process::id() {
        return Ok(outcome(SignalDisposition::Skipped));
    }
    let raw_pid = libc::pid_t::try_from(pid).map_err(|_| {
        V3LifecycleError::Validation(format!(
            "PID {pid} cannot be represented for signal dispatch"
        ))
    })?;
    let raw_signal = match signal {
        V3LifecycleSignal::Terminate => libc::SIGTERM,
        V3LifecycleSignal::Kill => libc::SIGKILL,
    };
    let result = unsafe { libc::kill(raw_pid, raw_signal) };
    if result == 0 {
        return Ok(outcome(SignalDisposition::Delivered));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(outcome(SignalDisposition::AlreadyGone));
    }
    Err(V3LifecycleError::Io(error))
}

pub(crate) fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if result == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(target_os = "macos")]
pub(crate) fn process_start_token(pid: u32) -> Result<Option<String>, V3LifecycleError> {
    if pid == 0 {
        return Ok(None);
    }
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
    if size == 0 {
        return Ok(None);
    }
    if size != std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int {
        return Err(V3LifecycleError::Validation(format!(
            "macOS process start identity for PID {pid} returned unexpected size {size}"
        )));
    }
    if info.pbi_pid != pid {
        return Ok(None);
    }
    Ok(Some(format!(
        "macos:{}:{}",
        info.pbi_start_tvsec, info.pbi_start_tvusec
    )))
}

#[cfg(target_os = "linux")]
pub(crate) fn process_start_token(pid: u32) -> Result<Option<String>, V3LifecycleError> {
    if pid == 0 {
        return Ok(None);
    }
    let stat_path = format!("/proc/{pid}/stat");
    let mut stat = String::new();
    let mut file = match File::open(&stat_path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(V3LifecycleError::Io(error)),
    };
    file.read_to_string(&mut stat)
        .map_err(V3LifecycleError::Io)?;
    let Some((_, fields)) = stat.rsplit_once(") ") else {
        return Err(V3LifecycleError::Validation(format!(
            "Linux process stat for PID {pid} is malformed"
        )));
    };
    let Some(start_ticks) = fields
        .split_whitespace()
        .nth(19)
        .and_then(|value| value.parse::<u64>().ok())
    else {
        return Err(V3LifecycleError::Validation(format!(
            "Linux process stat for PID {pid} has no start time"
        )));
    };
    Ok(Some(format!("linux:{start_ticks}")))
}

/// Is `pid` a process that has terminated but has not been reaped by its parent
/// yet (a zombie)?
///
/// A zombie still occupies the process table, so `kill(pid, 0)` keeps
/// succeeding for it; the pid therefore answers "present" to every liveness
/// probe that stops at that signal. It owns no sockets, no listeners and no
/// generation state any more, so it must be classified as *exited* wherever the
/// question is "does this generation still exist".
///
/// A merely stopped (`SIGSTOP`) or running process is **not** a zombie and must
/// keep answering `false`. The macOS four-state matrix that separates these
/// (`kill(pid,0)` / `proc_pidinfo` size): live `0`/`136`, stopped `0`/`136`,
/// killed-unreaped `0`/`0`, reaped `ESRCH`/`0`.
#[cfg(target_os = "macos")]
pub(crate) fn terminated_but_unreaped(pid: u32) -> Result<bool, V3LifecycleError> {
    if pid == 0 {
        return Ok(false);
    }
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
    // `proc_pidinfo` returns no row at all for a terminated-but-unreaped
    // process, while a running or stopped one returns the full struct.
    if size == 0 {
        return Ok(true);
    }
    if size != std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int {
        return Err(V3LifecycleError::Validation(format!(
            "macOS process state for PID {pid} returned unexpected size {size}"
        )));
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
pub(crate) fn terminated_but_unreaped(pid: u32) -> Result<bool, V3LifecycleError> {
    if pid == 0 {
        return Ok(false);
    }
    let stat_path = format!("/proc/{pid}/stat");
    let mut stat = String::new();
    let mut file = match File::open(&stat_path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(V3LifecycleError::Io(error)),
    };
    file.read_to_string(&mut stat)
        .map_err(V3LifecycleError::Io)?;
    let Some((_, fields)) = stat.rsplit_once(") ") else {
        return Err(V3LifecycleError::Validation(format!(
            "Linux process stat for PID {pid} is malformed"
        )));
    };
    // The third `/proc/<pid>/stat` field is the state code; `Z` is zombie.
    let Some(state) = fields.split_whitespace().next() else {
        return Err(V3LifecycleError::Validation(format!(
            "Linux process stat for PID {pid} has no state field"
        )));
    };
    Ok(state == "Z")
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn terminated_but_unreaped(pid: u32) -> Result<bool, V3LifecycleError> {
    if pid == 0 {
        return Ok(false);
    }
    let output = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "state="])
        .output()
        .map_err(|error| {
            V3LifecycleError::Validation(format!(
                "failed to discover process state for PID {pid}: {error}"
            ))
        })?;
    if !output.status.success() {
        // No row means no process; a query restriction must not be read as
        // "terminated", so stay conservative and report a live pid.
        return Ok(false);
    }
    let state = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(is_zombie_process_state(state.as_str()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn process_start_token(pid: u32) -> Result<Option<String>, V3LifecycleError> {
    if pid == 0 {
        return Ok(None);
    }
    let pid_arg = pid.to_string();
    let output = Command::new("ps")
        .args(["-p", &pid_arg, "-o", "lstart="])
        .output()
        .map_err(|error| {
            V3LifecycleError::Validation(format!(
                "failed to discover process start token for PID {pid}: {error}"
            ))
        })?;
    if !output.status.success() {
        return Ok(None);
    }
    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if token.is_empty() {
        return Ok(None);
    }
    Ok(Some(token))
}

fn format_number_list<T: ToString>(values: impl Iterator<Item = T>, is_empty: bool) -> String {
    if is_empty {
        return "none".to_string();
    }
    values
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn format_pid_list(pids: &[u32]) -> String {
    format_number_list(pids.iter(), pids.is_empty())
}

pub(crate) fn format_u16_set(values: &BTreeSet<u16>) -> String {
    format_number_list(values.iter(), values.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn write_owned_instance_records(
        state_root: &Path,
        instance_id: &str,
        config_path: &Path,
        listeners: Vec<V3ManagedListenerDeclaration>,
        socket_path: &str,
        pid: u32,
    ) -> V3ManagedInstanceDeclaration {
        let inst_dir = state_root.join("instances").join(instance_id);
        fs::create_dir_all(&inst_dir).expect("create instance dir");
        let declaration = V3ManagedInstanceDeclaration {
            schema_version: SCHEMA_VERSION,
            instance_id: instance_id.to_string(),
            config_path: config_path.to_string_lossy().into_owned(),
            config_digest: "digest-test".to_string(),
            executable_path: "/tmp/rccv3".to_string(),
            listeners,
        };
        let pid_cache = V3ManagedPidCache {
            schema_version: SCHEMA_VERSION,
            instance_id: instance_id.to_string(),
            pid,
            start_nonce: "nonce-test".to_string(),
            started_at_epoch_ms: 1,
            process_start_token: process_start_token(pid).expect("read process start token"),
            retained_control: None,
        };
        let control = V3ManagedControlRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: instance_id.to_string(),
            socket_path: socket_path.to_string(),
            start_nonce: "nonce-test".to_string(),
        };
        write_json_atomic(&inst_dir.join("instance.json"), &declaration)
            .expect("write instance.json");
        write_json_atomic(&inst_dir.join("pid.cache"), &pid_cache).expect("write pid.cache");
        write_json_atomic(&inst_dir.join("control.json"), &control).expect("write control.json");
        declaration
    }

    #[test]
    fn guard_managed_listener_pids_allows_own_admin_webui_across_tmpdir_and_rejects_mismatches() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, b"version = 3\n").expect("write config");
        let biz_listener = TcpListener::bind("127.0.0.1:0").expect("bind biz port");
        let admin_listener = TcpListener::bind("127.0.0.1:0").expect("bind admin port");
        let biz_port = biz_listener.local_addr().expect("biz addr").port();
        let admin_port = admin_listener.local_addr().expect("admin addr").port();
        let pid = std::process::id();
        let target_ports = BTreeSet::from([biz_port]);
        let listeners = vec![
            V3ManagedListenerDeclaration {
                server_id: "routecodex_v3_4444".to_string(),
                bind: "127.0.0.1".to_string(),
                port: biz_port,
            },
            V3ManagedListenerDeclaration {
                server_id: "admin_webui".to_string(),
                bind: "127.0.0.1".to_string(),
                port: admin_port,
            },
        ];

        // Case 1: Matching owned instance whose control socket lives under a different TMPDIR.
        let matching_state = dir.path().join("state-matching");
        let other_tmpdir_sock = "/var/folders/other-tmp/routecodex-v3-own-admin.sock";
        let declaration = write_owned_instance_records(
            &matching_state,
            "v3-own-admin",
            &config_path,
            listeners.clone(),
            other_tmpdir_sock,
            pid,
        );
        guard_managed_listener_pids(&matching_state, &declaration, &[pid], &target_ports)
            .expect("owned admin_webui port must be allowed even when TMPDIR differs");

        // Case 2: Mismatched socket filename must still be rejected.
        let bad_sock_state = dir.path().join("state-bad-sock");
        let declaration_bad_sock = write_owned_instance_records(
            &bad_sock_state,
            "v3-own-admin",
            &config_path,
            listeners,
            "/var/folders/other-tmp/routecodex-v3-different.sock",
            pid,
        );
        let err = guard_managed_listener_pids(
            &bad_sock_state,
            &declaration_bad_sock,
            &[pid],
            &target_ports,
        )
        .expect_err("mismatched control socket must be rejected");
        assert!(err.to_string().contains("refusing to signal listener PID"));

        // Case 3: Extra non-admin_webui port must still be rejected.
        let extra_biz_state = dir.path().join("state-extra-biz");
        let extra_biz_listeners = vec![
            V3ManagedListenerDeclaration {
                server_id: "routecodex_v3_4444".to_string(),
                bind: "127.0.0.1".to_string(),
                port: biz_port,
            },
            V3ManagedListenerDeclaration {
                server_id: "responses_v3_7777".to_string(),
                bind: "127.0.0.1".to_string(),
                port: admin_port,
            },
        ];
        let declaration_extra_biz = write_owned_instance_records(
            &extra_biz_state,
            "v3-own-admin",
            &config_path,
            extra_biz_listeners,
            other_tmpdir_sock,
            pid,
        );
        let err = guard_managed_listener_pids(
            &extra_biz_state,
            &declaration_extra_biz,
            &[pid],
            &target_ports,
        )
        .expect_err("extra non-admin listener port must be rejected");
        assert!(err.to_string().contains("refusing to signal listener PID"));
    }
}
