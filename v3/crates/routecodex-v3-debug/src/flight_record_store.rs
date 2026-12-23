//! One request directory is one retention unit. Only sanitized bytes reach disk.
use crate::flight_record::*;
use crate::flight_record_sanitize::FlightRecordSanitizer;
use crate::sample_retention::*;
use crate::sample_store::{
    lock_v3_codex_sample_filesystem, v3_codex_sample_request_dir_in, V3CodexSampleStore,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

#[derive(Clone)]
pub struct FlightRecordStore {
    pub samples: Arc<V3CodexSampleStore>,
    pub root: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightRecordManifest {
    pub schema_version: u32,
    pub record: Value,
    pub replay_complete: bool,
    /// Non-secret explanations for omitted artifacts.
    pub incomplete_artifacts: BTreeMap<String, String>,
    pub artifacts: Vec<String>,
}

#[derive(Debug)]
pub struct FlightRecordRead {
    pub manifest: FlightRecordManifest,
    pub artifacts: BTreeMap<String, Vec<u8>>,
}

impl FlightRecordStore {
    pub fn new(samples: Arc<V3CodexSampleStore>, root: PathBuf) -> Self {
        Self { samples, root }
    }

    pub fn enqueue(
        &self,
        bundle: FlightRecordBundle,
    ) -> tokio::sync::oneshot::Receiver<FlightRecordWriteReceipt> {
        self.samples
            .enqueue_flight_record(self.root.clone(), bundle)
    }

    pub fn read(directory: &Path) -> Result<FlightRecordRead, String> {
        if fs::symlink_metadata(directory)
            .map_err(|_| "cannot inspect flight record directory")?
            .file_type()
            .is_symlink()
        {
            return Err("flight record directory symlink refused".into());
        }
        let manifest: FlightRecordManifest = serde_json::from_slice(
            &fs::read(directory.join("manifest.json")).map_err(|_| "cannot read manifest")?,
        )
        .map_err(|_| "invalid flight record manifest")?;
        if manifest.schema_version != 1 {
            return Err("unsupported flight record schema".into());
        }
        let mut artifacts = BTreeMap::new();
        for name in &manifest.artifacts {
            if !valid_artifact_path(name) {
                return Err("invalid artifact path".into());
            }
            let path = directory.join(name);
            let mut component_path = directory.to_path_buf();
            for component in Path::new(name).components() {
                component_path.push(component);
                if fs::symlink_metadata(&component_path)
                    .map_err(|_| "missing artifact")?
                    .file_type()
                    .is_symlink()
                {
                    return Err("symlink artifact refused".into());
                }
            }
            artifacts.insert(
                name.clone(),
                fs::read(path).map_err(|_| "cannot read artifact")?,
            );
        }
        Ok(FlightRecordRead {
            manifest,
            artifacts,
        })
    }
}

// @table:decisions object=FlightRecordTopLevelArtifacts module=flight-record
const FLIGHT_RECORD_TOP_LEVEL_ARTIFACTS: &[(&str, bool)] =
    &[("client-request.json", true), ("replay.sh", true)];
// @table:decisions object=FlightRecordAttemptArtifacts module=flight-record
const FLIGHT_RECORD_ATTEMPT_ARTIFACTS: &[(&str, bool)] = &[
    ("provider-request.json", true),
    ("provider-response.json", true),
    ("provider-response.sse", true),
    ("provider-response.txt", true),
];

fn flight_record_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_fsm::select(table, |&(row, _)| row == value).is_some()
}

fn valid_artifact_path(name: &str) -> bool {
    flight_record_table_contains(FLIGHT_RECORD_TOP_LEVEL_ARTIFACTS, name) || {
        let parts: Vec<_> = name.split('/').collect();
        parts.len() == 3
            && parts[0] == "attempts"
            && parts[1].parse::<u32>().is_ok()
            && flight_record_table_contains(FLIGHT_RECORD_ATTEMPT_ARTIFACTS, parts[2])
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

/// The caller supplies the origin and the *name* of a credential environment
/// variable at execution time. Neither is interpolated into shell source.
pub fn generate_flight_record_replay(method: &str, endpoint: &str, complete: bool) -> String {
    if !complete {
        return "#!/bin/sh\necho 'Flight record is incomplete; replay refused' >&2\nexit 1\n"
            .into();
    }
    format!(
        r#"#!/bin/sh
set -eu
[ "$#" -eq 2 ] || {{ echo 'usage: replay.sh BASE_URL CREDENTIAL_ENV_VAR' >&2; exit 2; }}
base_url=$1
credential_env=$2
case "$credential_env" in ''|[0-9]*|*[!a-zA-Z0-9_]*) echo 'invalid credential env var name' >&2; exit 2;; esac
credential=$(printenv "$credential_env") || {{ echo 'credential env var is unset' >&2; exit 2; }}
record_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
endpoint={endpoint}
exec curl --fail-with-body --request {method} --header 'Content-Type: application/json' --header "Authorization: Bearer $credential" --data-binary "@$record_dir/client-request.json" --url "${{base_url%/}}$endpoint"
"#,
        endpoint = shell_quote(endpoint),
        method = shell_quote(method)
    )
}

pub(crate) fn write_bundle(
    root: &Path,
    retention: usize,
    bundle: FlightRecordBundle,
) -> FlightRecordWriteReceipt {
    match prepare_and_write(root, retention, bundle) {
        Ok((directory, complete)) => FlightRecordWriteReceipt {
            directory: Some(directory),
            replay_complete: complete,
            failure: (!complete).then_some(FlightRecordFailure::SanitizationFailed),
        },
        Err(failure) => FlightRecordWriteReceipt {
            directory: None,
            replay_complete: false,
            failure: Some(failure),
        },
    }
}

fn prepare_and_write(
    root: &Path,
    retention: usize,
    bundle: FlightRecordBundle,
) -> Result<(PathBuf, bool), FlightRecordFailure> {
    let mut sanitizer = FlightRecordSanitizer::default();
    let mut metadata =
        serde_json::to_value(&bundle).map_err(|_| FlightRecordFailure::SanitizationFailed)?;
    sanitizer.discover(&metadata);
    let capture = &bundle.capture;
    let mut raw = vec![(
        "client-request.json".to_string(),
        capture.client_request.to_vec(),
        FlightRecordResponseFormat::Json,
    )];
    let mut ordinals = std::collections::BTreeSet::new();
    for attempt in &capture.attempts {
        if !ordinals.insert(attempt.ordinal) {
            return Err(FlightRecordFailure::WriteFailed);
        }
        let prefix = format!("attempts/{}", attempt.ordinal);
        if let Some(request) = &attempt.provider_request {
            raw.push((
                format!("{prefix}/provider-request.json"),
                request.to_vec(),
                FlightRecordResponseFormat::Json,
            ));
        }
        if !attempt.provider_response.is_empty() {
            let extension = match attempt.response_format {
                FlightRecordResponseFormat::Json => "json",
                FlightRecordResponseFormat::Sse => "sse",
                FlightRecordResponseFormat::Text => "txt",
            };
            raw.push((
                format!("{prefix}/provider-response.{extension}"),
                attempt
                    .provider_response
                    .iter()
                    .flat_map(|b| b.iter().copied())
                    .collect(),
                attempt.response_format,
            ));
        }
    }
    // Discover credentials across all artifacts before cleaning echoed errors.
    for (_, bytes, format) in &raw {
        if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
            sanitizer.discover(&value);
        } else if let Ok(text) = std::str::from_utf8(bytes) {
            sanitizer.discover_text(text);
            if matches!(format, FlightRecordResponseFormat::Sse) {
                for line in text.lines().filter_map(|line| line.strip_prefix("data:")) {
                    if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
                        sanitizer.discover(&value);
                    }
                }
            }
        }
    }
    sanitizer.sanitize_value(&mut metadata);
    let mut files = BTreeMap::new();
    let mut incomplete = BTreeMap::new();
    for (name, bytes, format) in raw {
        let sanitized = match format {
            FlightRecordResponseFormat::Json => sanitizer.json(&bytes),
            FlightRecordResponseFormat::Sse => sanitizer.sse(&bytes),
            FlightRecordResponseFormat::Text => std::str::from_utf8(&bytes)
                .map(|s| sanitizer.clean_text(s).into_bytes())
                .map_err(|_| "artifact is not UTF-8"),
        };
        match sanitized {
            Ok(bytes) => {
                files.insert(name, bytes);
            }
            Err(reason) => {
                incomplete.insert(name, reason.to_string());
            }
        }
    }
    let complete = incomplete.is_empty();
    // Endpoint credentials have already been removed in the manifest.
    let endpoint = metadata["capture"]["endpoint"]
        .as_str()
        .ok_or(FlightRecordFailure::SanitizationFailed)?;
    let method = metadata["capture"]["method"]
        .as_str()
        .ok_or(FlightRecordFailure::SanitizationFailed)?;
    let replay = generate_flight_record_replay(method, endpoint, complete);
    files.insert("replay.sh".into(), replay.into_bytes());
    let manifest = FlightRecordManifest {
        schema_version: 1,
        record: metadata,
        replay_complete: complete,
        incomplete_artifacts: incomplete,
        artifacts: files.keys().cloned().collect(),
    };
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec_pretty(&manifest)
            .map_err(|_| FlightRecordFailure::SanitizationFailed)?,
    );
    let dir = v3_codex_sample_request_dir_in(
        root,
        capture.port,
        manifest.record["capture"]["entry_protocol"]
            .as_str()
            .ok_or(FlightRecordFailure::SanitizationFailed)?,
        manifest.record["capture"]["endpoint"]
            .as_str()
            .ok_or(FlightRecordFailure::SanitizationFailed)?,
        manifest.record["capture"]["request_id"]
            .as_str()
            .ok_or(FlightRecordFailure::SanitizationFailed)?,
    );
    let _guard =
        lock_v3_codex_sample_filesystem(root).map_err(|_| FlightRecordFailure::WriteFailed)?;
    if matches!(
        admit_v3_codex_sample_failure(root, Some(&dir), SystemTime::now())
            .map_err(|_| FlightRecordFailure::WriteFailed)?,
        V3CodexSampleRetentionAdmission::FailureReserveFull
    ) {
        return Err(FlightRecordFailure::DiskQuotaRejected);
    }
    let parent = dir.parent().ok_or(FlightRecordFailure::WriteFailed)?;
    private_dirs(root, parent).map_err(|_| FlightRecordFailure::WriteFailed)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let staging = root.join(format!(
        ".flight-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .map_err(|_| FlightRecordFailure::WriteFailed)?;
    let result = (|| -> Result<(), String> {
        let keys: Vec<String> = files.keys().cloned().collect();
        for (name, bytes) in files {
            let path = staging.join(&name);
            private_dirs(&staging, path.parent().ok_or("missing parent")?)?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| e.to_string())?;
            file.write_all(&bytes)
                .and_then(|()| file.sync_all())
                .map_err(|e| e.to_string())?;
            if name == "replay.sh" {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                    .map_err(|e| e.to_string())?;
            }
        }
        write_v3_codex_sample_retention_marker(&staging, true, SystemTime::now())?;
        fs::set_permissions(
            staging.join(".retention.json"),
            fs::Permissions::from_mode(0o600),
        )
        .map_err(|e| e.to_string())?;
        if dir.exists() {
            for name in keys {
                let src = staging.join(&name);
                let dst = dir.join(&name);
                private_dirs(&dir, dst.parent().ok_or("missing parent")?)?;
                fs::rename(&src, &dst).map_err(|e| e.to_string())?;
            }
            if !dir.join(".retention.json").exists() {
                let _ = fs::rename(staging.join(".retention.json"), dir.join(".retention.json"));
            }
            let _ = fs::remove_dir_all(&staging);
        } else {
            fs::rename(&staging, &dir).map_err(|e| e.to_string())?;
        }
        enforce_v3_codex_sample_global_retention(root, Some(&dir), retention)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
        return Err(FlightRecordFailure::WriteFailed);
    }
    Ok((dir, complete))
}

fn private_dirs(root: &Path, target: &Path) -> Result<(), String> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| "directory outside root")?;
    let mut path = root.to_path_buf();
    for component in std::iter::once(None).chain(relative.components().map(Some)) {
        if let Some(component) = component {
            path.push(component);
        }
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                if !meta.is_dir() || meta.file_type().is_symlink() {
                    return Err("unsafe directory".into());
                }
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}
