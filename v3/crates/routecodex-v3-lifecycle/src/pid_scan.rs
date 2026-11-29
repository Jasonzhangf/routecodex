use super::*;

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
                    && Path::new(&control.socket_path)
                        == managed_control_socket_path(&published.instance_id)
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
        if !output.status.success() && stdout.trim().is_empty() {
            return Ok(BTreeSet::new());
        }
        if !output.status.success() {
            return Err(V3LifecycleError::Validation(format!(
                "failed to discover listener ports for PID {pid}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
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
                || !matches!(fields[0], "tcp4" | "tcp6" | "tcp46")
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

#[cfg(not(target_os = "windows"))]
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

#[cfg(target_os = "windows")]
pub(crate) fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = win32_proc::OpenProcess(
            win32_proc::PROCESS_QUERY_LIMITED_INFORMATION | win32_proc::SYNCHRONIZE,
            0,
            pid,
        );
        if handle.is_null() {
            return win32_proc::GetLastError() == win32_proc::ERROR_ACCESS_DENIED;
        }
        let wait_status = win32_proc::WaitForSingleObject(handle, 0);
        win32_proc::CloseHandle(handle);
        wait_status == win32_proc::WAIT_TIMEOUT
    }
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

#[cfg(target_os = "windows")]
mod win32_proc {
    #[repr(C)]
    pub(super) struct FileTime {
        pub(super) dw_low_date_time: u32,
        pub(super) dw_high_date_time: u32,
    }

    pub(super) const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub(super) const SYNCHRONIZE: u32 = 0x0010_0000;
    pub(super) const WAIT_TIMEOUT: u32 = 0x0000_0102;
    pub(super) const ERROR_ACCESS_DENIED: u32 = 5;

    #[link(name = "kernel32")]
    extern "system" {
        pub(super) fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut core::ffi::c_void;
        pub(super) fn WaitForSingleObject(handle: *mut core::ffi::c_void, milliseconds: u32)
            -> u32;
        pub(super) fn GetProcessTimes(
            process: *mut core::ffi::c_void,
            creation_time: *mut FileTime,
            exit_time: *mut FileTime,
            kernel_time: *mut FileTime,
            user_time: *mut FileTime,
        ) -> i32;
        pub(super) fn CloseHandle(object: *mut core::ffi::c_void) -> i32;
        pub(super) fn GetLastError() -> u32;
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn process_start_token(pid: u32) -> Result<Option<String>, V3LifecycleError> {
    if pid == 0 {
        return Ok(None);
    }
    unsafe {
        let handle = win32_proc::OpenProcess(
            win32_proc::PROCESS_QUERY_LIMITED_INFORMATION | win32_proc::SYNCHRONIZE,
            0,
            pid,
        );
        if handle.is_null() {
            return Ok(None);
        }
        let still_running = win32_proc::WaitForSingleObject(handle, 0) == win32_proc::WAIT_TIMEOUT;
        let mut creation = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let mut exit = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let mut kernel = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let mut user = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let got_times = still_running
            && win32_proc::GetProcessTimes(
                handle,
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            ) != 0;
        win32_proc::CloseHandle(handle);
        if !got_times {
            return Ok(None);
        }
        let ticks =
            (u64::from(creation.dw_high_date_time) << 32) | u64::from(creation.dw_low_date_time);
        Ok(Some(format!("windows:{ticks}")))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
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

pub(crate) fn format_pid_list(pids: &[u32]) -> String {
    if pids.is_empty() {
        return "none".to_string();
    }
    pids.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn format_u16_set(values: &BTreeSet<u16>) -> String {
    if values.is_empty() {
        return "none".to_string();
    }
    values
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",")
}
