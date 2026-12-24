use super::*;
use routecodex_v3_fsm::select;
use std::os::unix::io::AsRawFd;
use std::time::{Duration, Instant};

const STATUS_LOCK_TIMEOUT: Duration = Duration::from_millis(250);
const STATUS_LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(5);

/// One auth entry under validation, shared by every mode check.
pub(crate) struct AuthHandleCheckCtx<'a> {
    provider_id: &'a str,
    alias: &'a str,
    entry: &'a routecodex_v3_config::V3ProviderAuthEntryManifest,
}

type AuthHandleCheck = fn(&AuthHandleCheckCtx<'_>) -> Result<(), V3LifecycleError>;

// @table:decisions object=AuthHandleRejectionText module=lifecycle
const AUTH_HANDLE_REJECTION_TEXT: &[(AuthHandleRejection, &str)] = &[
    (
        AuthHandleRejection::Empty,
        "has no auth handle (env, token_file, secret_file, or api_key)",
    ),
    (
        AuthHandleRejection::OAuthMixed,
        "mixes OAuth with legacy secret handles",
    ),
    (
        AuthHandleRejection::InvalidShape,
        "has invalid handle shape (mutually exclusive)",
    ),
];

// @table:decisions object=AuthHandleModeCheck module=lifecycle
const AUTH_HANDLE_MODE_CHECKS: &[(AuthHandleMode, AuthHandleCheck)] = &[
    (AuthHandleMode::OAuth, check_oauth_handle),
    (AuthHandleMode::Env, check_env_handle),
    (AuthHandleMode::TokenFile, check_token_file_handle),
    (AuthHandleMode::SecretFileKey, check_secret_file_key_handle),
    (AuthHandleMode::ApiKey, check_api_key_handle),
];

fn auth_handle_rejection_message(
    provider_id: &str,
    alias: &str,
    rejection: AuthHandleRejection,
) -> V3LifecycleError {
    let tail = select(AUTH_HANDLE_REJECTION_TEXT, |(row, _)| *row == rejection)
        .map(|(_, tail)| *tail)
        .unwrap_or("has invalid handle shape (mutually exclusive)");
    V3LifecycleError::Validation(format!("provider {provider_id} auth {alias} {tail}"))
}

fn invalid_shape(ctx: &AuthHandleCheckCtx<'_>) -> V3LifecycleError {
    auth_handle_rejection_message(
        ctx.provider_id,
        ctx.alias,
        AuthHandleRejection::InvalidShape,
    )
}

/// OAuth source material is validated by its owning compiler (config crate)
/// and resolved at request time; startup must not demand a legacy secret handle.
fn check_oauth_handle(_ctx: &AuthHandleCheckCtx<'_>) -> Result<(), V3LifecycleError> {
    Ok(())
}

fn check_env_handle(ctx: &AuthHandleCheckCtx<'_>) -> Result<(), V3LifecycleError> {
    let Some(name) = ctx.entry.env.as_deref() else {
        return Err(invalid_shape(ctx));
    };
    if std::env::var_os(name).is_none() {
        return Err(V3LifecycleError::Validation(format!(
            "provider {} auth {} environment handle {} is unavailable",
            ctx.provider_id, ctx.alias, name
        )));
    }
    Ok(())
}

fn check_token_file_handle(ctx: &AuthHandleCheckCtx<'_>) -> Result<(), V3LifecycleError> {
    let Some(path) = ctx.entry.token_file.as_deref() else {
        return Err(invalid_shape(ctx));
    };
    let mut file = File::open(path).map_err(|error| {
        V3LifecycleError::Validation(format!(
            "provider {} auth {} token-file handle is unreadable: {error}",
            ctx.provider_id, ctx.alias
        ))
    })?;
    let mut one = [0_u8; 1];
    if file.read(&mut one)? == 0 {
        return Err(V3LifecycleError::Validation(format!(
            "provider {} auth {} token-file handle is empty",
            ctx.provider_id, ctx.alias
        )));
    }
    Ok(())
}

fn check_secret_file_key_handle(ctx: &AuthHandleCheckCtx<'_>) -> Result<(), V3LifecycleError> {
    // 集中 secret 文件：文件读取与解析归 config crate（模块边界 gate：
    // config authoring file IO 只能在 config crate），lifecycle 只做 fail-fast 校验。
    let (Some(path), Some(key)) = (
        ctx.entry.secret_file.as_deref(),
        ctx.entry.secret_key.as_deref(),
    ) else {
        return Err(invalid_shape(ctx));
    };
    let value = routecodex_v3_config::read_v3_secret_file_key(path, key).map_err(|error| {
        V3LifecycleError::Validation(format!(
            "provider {} auth {} secret-file handle is invalid: {error}",
            ctx.provider_id, ctx.alias
        ))
    })?;
    if value.trim().is_empty() {
        return Err(V3LifecycleError::Validation(format!(
            "provider {} auth {} secret-file handle is empty",
            ctx.provider_id, ctx.alias
        )));
    }
    Ok(())
}

/// api_key: inline literal is always valid, no runtime check needed.
fn check_api_key_handle(_ctx: &AuthHandleCheckCtx<'_>) -> Result<(), V3LifecycleError> {
    Ok(())
}

pub(crate) fn validate_auth_handles(
    manifest: &V3Config05ManifestPublished,
) -> Result<(), V3LifecycleError> {
    for provider in manifest
        .providers
        .values()
        .filter(|provider| provider.enabled)
    {
        for entry in &provider.auth.entries {
            // 认证模式是离散策略：存在性向量 -> 模式 -> 校验函数，全部来自声明式表。
            let presence = AuthHandlePresence {
                oauth: entry.oauth_declaration.is_some(),
                env: entry.env.is_some(),
                token_file: entry.token_file.is_some(),
                secret_file: entry.secret_file.is_some(),
                secret_key: entry.secret_key.is_some(),
                api_key: entry.api_key.is_some(),
            };
            let mode = auth_handle_mode(presence).map_err(|rejection| {
                auth_handle_rejection_message(&provider.id, &entry.alias, rejection)
            })?;
            let check = select(AUTH_HANDLE_MODE_CHECKS, |(row_mode, _)| *row_mode == mode)
                .map(|(_, check)| *check)
                .ok_or_else(|| {
                    auth_handle_rejection_message(
                        &provider.id,
                        &entry.alias,
                        AuthHandleRejection::InvalidShape,
                    )
                })?;
            check(&AuthHandleCheckCtx {
                provider_id: &provider.id,
                alias: &entry.alias,
                entry,
            })?;
        }
    }
    Ok(())
}

pub(crate) fn verify_published_declaration(
    instance_dir: &Path,
    expected: &V3ManagedInstanceDeclaration,
) -> Result<(), V3LifecycleError> {
    let path = instance_dir.join("instance.json");
    if !path.exists() {
        return Err(V3LifecycleError::NotRunning(expected.instance_id.clone()));
    }
    let actual: V3ManagedInstanceDeclaration = read_json(&path)?;
    if actual != *expected {
        return Err(V3LifecycleError::IdentityMismatch(
            "published instance declaration differs from current config/executable".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn acquire_operation_lock(
    instance_dir: &Path,
    operation: &str,
) -> Result<OperationLock, V3LifecycleError> {
    use std::io::{Seek, SeekFrom};

    ensure_private_dir(instance_dir)?;
    let path = instance_dir.join("lifecycle.lock");
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            return Err(V3LifecycleError::OperationLocked(operation.to_string()));
        }
        return Err(V3LifecycleError::Io(err));
    }
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    writeln!(file, "operation={operation} pid={}", std::process::id())?;
    Ok(OperationLock { path, file })
}

pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), V3LifecycleError> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub(crate) fn daemon_working_dir(config_path: &Path, fallback_dir: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty() && parent.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| fallback_dir.to_path_buf())
}

pub(crate) fn private_log_file(path: &Path) -> Result<File, V3LifecycleError> {
    Ok(OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?)
}

/// Retargets inherited regular-file stdout/stderr onto `log_path` after an
/// in-place `exec()` restart adopts a new instance directory. TTYs and pipes
/// (e.g. foreground runs or test harnesses) are left untouched.
pub(crate) fn retarget_regular_stdio_to_log(log_path: &Path) -> Result<(), V3LifecycleError> {
    use std::os::unix::fs::MetadataExt;

    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(libc::STDOUT_FILENO, &mut stat) } != 0 {
        return Ok(());
    }
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Ok(());
    }
    let file = private_log_file(log_path)?;
    let meta = file.metadata()?;
    if meta.dev() == stat.st_dev as u64 && meta.ino() == stat.st_ino as u64 {
        return Ok(());
    }
    let fd = file.as_raw_fd();
    if unsafe { libc::dup2(fd, libc::STDOUT_FILENO) } < 0 {
        return Err(V3LifecycleError::Io(std::io::Error::last_os_error()));
    }
    if unsafe { libc::dup2(fd, libc::STDERR_FILENO) } < 0 {
        return Err(V3LifecycleError::Io(std::io::Error::last_os_error()));
    }
    Ok(())
}

pub(crate) fn write_status(
    instance_dir: &Path,
    instance_id: &str,
    state: V3ManagedRunState,
    detail: Option<String>,
) -> Result<(), V3LifecycleError> {
    let _lock = acquire_status_file_lock(instance_dir)?;
    write_status_unlocked(instance_dir, instance_id, state, detail)
}

fn write_status_unlocked(
    instance_dir: &Path,
    instance_id: &str,
    state: V3ManagedRunState,
    detail: Option<String>,
) -> Result<(), V3LifecycleError> {
    write_json_atomic(
        &instance_dir.join("status.json"),
        &V3ManagedStatusRecord {
            schema_version: SCHEMA_VERSION,
            instance_id: instance_id.to_string(),
            state,
            updated_at_epoch_ms: epoch_ms(),
            detail,
        },
    )
}

pub(crate) fn write_running_status_if_current(
    instance_dir: &Path,
    instance_id: &str,
    detail: Option<String>,
) -> Result<(), V3LifecycleError> {
    write_running_status_if_current_detail(instance_dir, instance_id, None, detail)
}

pub(crate) fn write_running_status_if_current_detail(
    instance_dir: &Path,
    instance_id: &str,
    expected_detail: Option<&str>,
    detail: Option<String>,
) -> Result<(), V3LifecycleError> {
    write_running_status_if_current_detail_for_generation(
        instance_dir,
        instance_id,
        None,
        expected_detail,
        detail,
    )
}

pub(crate) fn write_running_status_if_current_detail_for_generation(
    instance_dir: &Path,
    instance_id: &str,
    expected_start_nonce: Option<&str>,
    expected_detail: Option<&str>,
    detail: Option<String>,
) -> Result<(), V3LifecycleError> {
    let _lock = acquire_status_file_lock(instance_dir)?;
    if let Some(expected_start_nonce) = expected_start_nonce {
        let control_path = instance_dir.join("control.json");
        if !control_path.exists() {
            return Ok(());
        }
        let control: V3ManagedControlRecord = read_json(&control_path)?;
        if control.instance_id != instance_id || control.start_nonce != expected_start_nonce {
            return Ok(());
        }
    }
    let status_path = instance_dir.join("status.json");
    if status_path.exists() {
        let status: V3ManagedStatusRecord = read_json(&status_path)?;
        if status.instance_id != instance_id {
            return Err(V3LifecycleError::IdentityMismatch(
                "status instance id differs from hooks sidecar instance identity".to_string(),
            ));
        }
        if status.state != V3ManagedRunState::Running {
            return Ok(());
        }
        if expected_detail.is_some_and(|expected| status.detail.as_deref() != Some(expected)) {
            return Ok(());
        }
    } else if expected_detail.is_some() {
        return Ok(());
    }
    write_status_unlocked(
        instance_dir,
        instance_id,
        V3ManagedRunState::Running,
        detail,
    )
}

struct StatusFileLock {
    file: File,
}

impl Drop for StatusFileLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn acquire_status_file_lock(instance_dir: &Path) -> Result<StatusFileLock, V3LifecycleError> {
    ensure_private_dir(instance_dir)?;
    let path = instance_dir.join("status.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    let deadline = Instant::now() + STATUS_LOCK_TIMEOUT;
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(StatusFileLock { file });
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::WouldBlock {
            return Err(error.into());
        }
        if Instant::now() >= deadline {
            return Err(V3LifecycleError::Timeout("status file lock".to_string()));
        }
        std::thread::sleep(STATUS_LOCK_RETRY_INTERVAL);
    }
}

pub(crate) fn write_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), V3LifecycleError> {
    let parent = path.parent().ok_or_else(|| {
        V3LifecycleError::Validation(format!("state path has no parent: {}", path.display()))
    })?;
    ensure_private_dir(parent)?;
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::rename(temp, path)?;
    Ok(())
}

pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, V3LifecycleError> {
    Ok(serde_json::from_reader(File::open(path)?)?)
}
