use crate::{
    build_v3_config_04_resource_registry_from_v3_config_03, parse_v3_config_02_authoring,
    provider_directory::V3Config02AuthoringResolved,
    publish_v3_config_05_manifest_from_v3_config_04, read_v3_config_01_file_source,
    validate_v3_config_03_schema_from_v3_config_02, V3AdminWebuiManifest,
    V3Config02AuthoringParsed, V3Config05ManifestPublished, V3ConfigError, V3RuntimeManifest,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct V3ConfigStore {
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ConfigWritePlan {
    pub path: PathBuf,
    pub serialized_toml: String,
}

#[derive(Debug, Clone)]
pub struct V3ConfigLoadedSnapshot {
    pub canonical_path: PathBuf,
    pub source_sha256: String,
    pub manifest: V3Config05ManifestPublished,
    pub admin_webui: Option<V3AdminWebuiManifest>,
    pub runtime: V3RuntimeManifest,
}

impl V3ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read_authoring(&self) -> Result<V3Config02AuthoringParsed, V3ConfigError> {
        let source = read_v3_config_01_file_source(&self.path)?;
        Ok(parse_authoring_for_store(&source.path, &source.raw_toml)?.authoring)
    }

    pub fn load_snapshot(&self) -> Result<V3Config05ManifestPublished, V3ConfigError> {
        Ok(self.load_snapshot_with_source_identity()?.manifest)
    }

    pub fn load_snapshot_with_source_identity(
        &self,
    ) -> Result<V3ConfigLoadedSnapshot, V3ConfigError> {
        let source = read_v3_config_01_file_source(&self.path)?;
        let canonical_path = fs::canonicalize(&source.path)?;
        let parsed = parse_authoring_for_store(&source.path, &source.raw_toml)?;
        let source_sha256 =
            source_closure_sha256(&canonical_path, &source.raw_toml, &parsed.provider_sources);
        build_v3_config_loaded_snapshot(canonical_path, source_sha256, parsed.authoring)
    }

    pub fn plan_write(
        &self,
        authoring: &V3Config02AuthoringParsed,
    ) -> Result<V3ConfigWritePlan, V3ConfigError> {
        let serialized_toml = toml::to_string_pretty(authoring)?;
        Ok(V3ConfigWritePlan {
            path: self.path.clone(),
            serialized_toml,
        })
    }

    pub fn commit_write_atomic(&self, plan: V3ConfigWritePlan) -> Result<(), V3ConfigError> {
        if plan.path != self.path {
            return Err(crate::validation(
                "write plan path does not match config store",
            ));
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp_path = self
            .path
            .with_extension(format!("toml.tmp-{}", std::process::id()));
        fs::write(&temp_path, plan.serialized_toml)?;
        fs::rename(temp_path, &self.path)?;
        Ok(())
    }
}

pub fn load_v3_config_snapshot_from_path(
    path: impl Into<PathBuf>,
) -> Result<V3ConfigLoadedSnapshot, V3ConfigError> {
    let path = path.into();
    if path.file_name().and_then(|name| name.to_str()) == Some("config.toml") {
        return crate::V3UserConfigStore::new(path).load_snapshot_with_source_identity();
    }
    V3ConfigStore::new(path).load_snapshot_with_source_identity()
}

pub(crate) fn build_v3_config_loaded_snapshot(
    canonical_path: PathBuf,
    source_sha256: String,
    authoring: V3Config02AuthoringParsed,
) -> Result<V3ConfigLoadedSnapshot, V3ConfigError> {
    let validated = validate_v3_config_03_schema_from_v3_config_02(authoring)?;
    let mut registry = build_v3_config_04_resource_registry_from_v3_config_03(validated)?;
    let mut admin_webui = registry.view.admin_webui.take();
    let runtime = registry.view.runtime.clone();
    let mut manifest = publish_v3_config_05_manifest_from_v3_config_04(registry)?;
    crate::apply_v3_config_environment_overrides(&mut manifest, &mut admin_webui)?;
    Ok(V3ConfigLoadedSnapshot {
        canonical_path,
        source_sha256,
        manifest,
        admin_webui,
        runtime,
    })
}

fn parse_authoring_for_store(
    path: &Path,
    raw_toml: &str,
) -> Result<V3Config02AuthoringResolved, V3ConfigError> {
    let authoring = parse_v3_config_02_authoring(raw_toml)?;
    crate::provider_directory::resolve_v3_provider_directory_from_authoring(path, authoring)
}

pub(crate) fn source_closure_sha256(
    root_path: &Path,
    root_toml: &str,
    provider_sources: &[crate::provider_directory::V3ProviderDirectorySource],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"root:");
    hasher.update(root_path.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    hasher.update(root_toml.as_bytes());
    hasher.update(b"\n");
    for source in provider_sources {
        hasher.update(b"provider:");
        hasher.update(source.provider_id.as_bytes());
        hasher.update(b":");
        hasher.update(source.canonical_path.to_string_lossy().as_bytes());
        hasher.update(b"\n");
        hasher.update(source.raw_toml.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

pub fn default_v3_config_path(home: impl AsRef<Path>) -> PathBuf {
    home.as_ref().join(".rcc").join("config.toml")
}

pub fn v3_active_key_control_paths(
    config_path: impl AsRef<Path>,
    server_id: &str,
) -> std::io::Result<crate::V3ActiveKeyControlPaths> {
    crate::V3ActiveKeyControlPaths::new(config_path.as_ref(), server_id)
}

/// Canonical per-listener request-records store. The configured debug log
/// determines its parent directory.
pub fn v3_webui_observability_store_path(
    config_path: impl AsRef<Path>,
    debug_log_path: Option<&str>,
    port: u16,
) -> PathBuf {
    let default_log_path = config_path
        .as_ref()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("logs")
        .join(format!("server-v3-{port}.log"));
    let log_path = debug_log_path
        .map(PathBuf::from)
        .unwrap_or(default_log_path);
    let store_name = format!("server-v3-{port}.request-records.jsonl");
    match log_path.parent() {
        Some(parent) => parent.join(store_name),
        None => PathBuf::from(store_name),
    }
}

#[cfg(test)]
mod active_key_control_path_tests {
    use super::*;

    #[test]
    fn canonical_basename_and_chunked_listener_are_lossless_and_bounded() {
        let directory = std::env::temp_dir().join(format!(
            "active-control-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let basename = format!("a{}.toml", "-".repeat(80));
        let config = directory.join(&basename);
        std::fs::write(&config, b"").unwrap();
        let listener = format!("{}a%2Db雪", "-".repeat(80));
        let paths = v3_active_key_control_paths(&config, &listener).unwrap();
        assert!(!paths.root.exists(), "path discovery must create nothing");
        assert_eq!(
            paths.read().unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        let lock = directory.join(".active-key-control.lock");
        assert!(!lock.exists(), "read discovery must create nothing");
        let tail = paths
            .record
            .strip_prefix(&paths.root)
            .unwrap()
            .components()
            .map(|part| part.as_os_str().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(tail[0], std::ffi::OsStr::new(&basename));
        assert_eq!(tail[1], "listener");
        assert_eq!(tail.last().unwrap(), "endpoint.json");
        assert!(tail[2..tail.len() - 1]
            .iter()
            .all(|part| part.as_encoded_bytes().len() <= 122));
        let encoded = tail[2..tail.len() - 1]
            .iter()
            .map(|part| part.to_str().unwrap().strip_prefix("s-").unwrap())
            .collect::<String>();
        assert_eq!(encoded, format!("{}6125324462e99baa", "2d".repeat(80)));
        let prefix = v3_active_key_control_paths(&config, &"x".repeat(60)).unwrap();
        let continuation = v3_active_key_control_paths(&config, &"x".repeat(61)).unwrap();
        assert_ne!(prefix.record, continuation.record);
        #[cfg(unix)]
        {
            let alias = directory.join("config.toml");
            std::os::unix::fs::symlink(&config, &alias).unwrap();
            assert_eq!(
                v3_active_key_control_paths(&alias, &listener)
                    .unwrap()
                    .record,
                paths.record
            );
        }
        prefix
            .with_write(|transaction| transaction.publish(b"prefix", || {}))
            .unwrap();
        continuation
            .with_write(|transaction| transaction.publish(b"continuation", || {}))
            .unwrap();
        continuation
            .with_write(|transaction| {
                transaction.remove()?;
                transaction.prune_empty()
            })
            .unwrap();
        assert_eq!(prefix.read().unwrap(), b"prefix");
        prefix
            .with_write(|transaction| {
                transaction.remove()?;
                transaction.prune_empty()
            })
            .unwrap();
        assert!(!paths.root.exists());
        assert!(lock.is_file());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
