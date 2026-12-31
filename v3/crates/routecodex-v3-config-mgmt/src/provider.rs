// feature_id: v3.config_mgmt_provider_files
// Provider 文件管理：复用 routecodex-v3-config 的 v2 compat 模型，禁止重复实现 provider 语义。
use routecodex_v3_config::{
    generate_v2_provider_config_file, parse_v2_provider_config_file, V2ProviderConfigFile,
    V3ConfigStore,
};
use std::path::{Path, PathBuf};

pub const V2_PROVIDER_CONFIG_FILE_NAME: &str = "config.v2.toml";
const PROVIDER_ID_PATH_ERROR: &str =
    "provider id must be a single path segment (letters, digits, '.', '-', '_')";
const BASE_URL_WITH_INTERFACES_ERROR: &str = "baseURL cannot be combined with provider interfaces";
const INTERFACES_DISABLED_ERROR: &str = "at least one provider interface must be enabled";
const INTERFACE_BASE_URL_REQUIRED_ERROR: &str = "interface baseURL is required";
const INTERFACE_BASE_URL_INVALID_ERROR: &str = "interface baseURL must be an absolute http(s) URL";
const BASE_URL_REQUIRED_ERROR: &str = "baseURL is required";
const BASE_URL_INVALID_ERROR: &str = "baseURL must be an absolute http(s) URL";
const MODELS_REQUIRED_ERROR: &str = "at least one [provider.models.<id>] entry is required";

#[derive(Debug, Clone)]
pub struct ProviderFileEntry {
    pub provider_id: String,
    pub directory: PathBuf,
    pub config: V2ProviderConfigFile,
}

pub fn provider_directory(config_dir: &Path) -> PathBuf {
    config_dir.join("provider")
}

/// provider id 直接作为目录名：只允许单个安全路径段。
pub fn validate_provider_id(provider_id: &str) -> Result<(), String> {
    if is_path_safe_provider_id(provider_id) {
        return Ok(());
    }
    Err(format!(
        "invalid provider id {provider_id:?}: must be a single path segment without separators"
    ))
}

pub fn provider_config_file_path(config_dir: &Path, provider_id: &str) -> Result<PathBuf, String> {
    validate_provider_id(provider_id)?;
    Ok(provider_directory(config_dir)
        .join(provider_id)
        .join(V2_PROVIDER_CONFIG_FILE_NAME))
}

/// 扫描 provider 目录下全部已存在配置文件的 provider id（字典序）。
pub fn list_provider_ids(config_dir: &Path) -> Result<Vec<String>, String> {
    let root = provider_directory(config_dir);
    let mut ids = Vec::new();
    match std::fs::read_dir(&root) {
        Ok(entries) => {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                let candidate = entry.path().join(V2_PROVIDER_CONFIG_FILE_NAME);
                if candidate.is_file() {
                    ids.push(entry.file_name().to_string_lossy().to_string());
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "scan provider directory {} failed: {error}",
                root.display()
            ))
        }
    }
    ids.sort();
    Ok(ids)
}

pub fn read_provider_file(
    config_dir: &Path,
    provider_id: &str,
) -> Result<ProviderFileEntry, String> {
    let path = provider_config_file_path(config_dir, provider_id)?;
    let raw = std::fs::read_to_string(&path)
        .map_err(|error| format!("provider config {} read failed: {error}", path.display()))?;
    let config = parse_v2_provider_config_file(&raw)
        .map_err(|error| format!("provider config {} parse failed: {error}", path.display()))?;
    Ok(ProviderFileEntry {
        provider_id: provider_id.to_string(),
        directory: path.parent().unwrap_or(&path).to_path_buf(),
        config,
    })
}

/// 原子写入 provider 文件（tmp + rename），文件已存在时先备份；只接受校验通过的写凭证。
pub fn write_provider_file(
    config_dir: &Path,
    candidate: &ValidatedProviderWrite,
) -> Result<PathBuf, String> {
    write_provider_file_with_backup(config_dir, candidate).map(|(path, _)| path)
}

/// 同 `write_provider_file`，同时返回替换前的备份路径（新建时为 `None`）。
pub fn write_provider_file_with_backup(
    config_dir: &Path,
    candidate: &ValidatedProviderWrite,
) -> Result<(PathBuf, Option<PathBuf>), String> {
    validate_provider_id(candidate.provider_id())?;
    let path = provider_config_file_path(config_dir, candidate.provider_id())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create provider dir {} failed: {error}", parent.display()))?;
    }
    let backup = if path.exists() {
        Some(backup_file(&path, "provider-update")?)
    } else {
        None
    };
    let raw = generate_v2_provider_config_file(candidate.config())
        .map_err(|error| format!("generate provider config failed: {error}"))?;
    write_atomic_with_sync(&path, "toml", raw.as_bytes())
        .map_err(|error| format!("atomic replace provider {} failed: {error}", path.display()))?;
    Ok((path, backup))
}

/// 删除 provider 目录：先备份到目录外再移除；不存在时返回 `Ok(None)`。
pub fn delete_provider_directory(
    config_dir: &Path,
    provider_id: &str,
) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let path = provider_config_file_path(config_dir, provider_id)?;
    let directory = path
        .parent()
        .expect("provider config path always has a parent directory")
        .to_path_buf();
    if !path.is_file() {
        return Ok(None);
    }
    // 备份必须落在被删除的目录之外，否则 remove_dir_all 会把备份一起删掉。
    let backup = backup_provider_file_for_delete(config_dir, provider_id)?;
    std::fs::remove_dir_all(&directory).map_err(|error| {
        format!(
            "remove provider directory {} failed: {error}",
            directory.display()
        )
    })?;
    Ok(Some((directory, backup)))
}

/// 删除前备份到 `<config_dir>/state/provider-backups/`，与原地 `backup_file` 区分。
pub fn backup_provider_file_for_delete(
    config_dir: &Path,
    provider_id: &str,
) -> Result<PathBuf, String> {
    let path = provider_config_file_path(config_dir, provider_id)?;
    let raw = std::fs::read(&path)
        .map_err(|error| format!("read for backup {} failed: {error}", path.display()))?;
    let directory = config_dir.join("state").join("provider-backups");
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("create {} failed: {error}", directory.display()))?;
    let backup = directory.join(format!(
        "{provider_id}-{V2_PROVIDER_CONFIG_FILE_NAME}.bak-{}-provider-delete",
        timestamp_compact_ms_seq()
    ));
    std::fs::write(&backup, raw)
        .map_err(|error| format!("write backup {} failed: {error}", backup.display()))?;
    Ok(backup)
}

/// provider 文件内容的 sha256（十六进制）；文件不存在时返回 `"absent"`，
/// 与 `RevisionStore` 既有 `source_sha256` 语义一致（记录被替换前的真实内容）。
pub fn provider_file_source_sha256(config_dir: &Path, provider_id: &str) -> Result<String, String> {
    let path = provider_config_file_path(config_dir, provider_id)?;
    match std::fs::read(&path) {
        Ok(raw) => {
            use sha2::{Digest, Sha256};
            Ok(format!("{:x}", Sha256::digest(&raw)))
        }
        Err(_) => Ok("absent".to_string()),
    }
}

/// 候选 provider 的字段级错误。`field` 是 authoring 字段名，`source` 标明该错误
/// 由候选契约检查（`contract`）还是真实编译链（`compile`）产生。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProviderFieldError {
    pub field: String,
    pub message: String,
    pub source: String,
}

/// 候选 provider 校验结果。`ok` 为真当且仅当候选契约检查与真实编译链都通过。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProviderCandidateValidation {
    pub ok: bool,
    pub provider_id: String,
    /// 候选文件里声明的原始 type 文本。
    pub provider_type: String,
    /// 真实编译链归一后的协议名（`responses|anthropic|gemini|openai_chat`）；
    /// 编译未通过时为 None，不做本地猜测。
    pub normalized_type: Option<String>,
    pub base_url: String,
    pub default_model: String,
    pub models: Vec<String>,
    pub errors: Vec<ProviderFieldError>,
    /// 真实编译链返回的原始错误文本（含语义错误细节），未通过时为 Some。
    pub compile_error: Option<String>,
}

/// 校验通过的 provider 写入凭证。字段私有，只能由 `validate_provider_write`
/// 在契约检查与真实编译链都通过后签发；落盘 API 只接受该凭证。
#[derive(Debug, Clone)]
pub struct ValidatedProviderWrite {
    provider_id: String,
    config: V2ProviderConfigFile,
    validation: ProviderCandidateValidation,
}

impl ValidatedProviderWrite {
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn validation(&self) -> &ProviderCandidateValidation {
        &self.validation
    }

    fn config(&self) -> &V2ProviderConfigFile {
        &self.config
    }
}

/// 校验候选并签发不可伪造的写入凭证；失败时返回完整校验结果。
pub fn validate_provider_write(
    provider_id: &str,
    config: &V2ProviderConfigFile,
) -> Result<ValidatedProviderWrite, ProviderCandidateValidation> {
    let validation = validate_provider_candidate(provider_id, config);
    if !validation.ok {
        return Err(validation);
    }
    Ok(ValidatedProviderWrite {
        provider_id: provider_id.to_string(),
        config: config.clone(),
        validation,
    })
}

/// 候选 provider 校验（不落盘）：在临时目录生成最小 v3 authoring 并驱动真实编译链，
/// 协议归一、auth handle、模型表全部来自编译结果，返回前无条件删除临时目录。
pub fn validate_provider_candidate(
    provider_id: &str,
    config: &V2ProviderConfigFile,
) -> ProviderCandidateValidation {
    let mut errors = Vec::new();
    macro_rules! reject {
        ($field:expr, $message:expr) => {
            push_contract_error(&mut errors, $field, $message)
        };
    }
    let id = provider_id.trim();
    if id.is_empty() {
        reject!("id", "provider id is required");
    } else if !is_path_safe_provider_id(id) {
        reject!("id", PROVIDER_ID_PATH_ERROR);
    }
    if config.provider.id.trim() != id {
        reject!(
            "id",
            format!(
                "provider.id {:?} does not match the target provider id {id:?}",
                config.provider.id
            )
        );
    }
    if let Some(declared) = config
        .provider_id
        .as_deref()
        .filter(|declared| declared.trim() != id)
    {
        reject!(
            "providerId",
            format!("providerId {declared:?} does not match the target provider id {id:?}")
        );
    }
    let legacy_base_url_present = !config.provider.base_url.trim().is_empty();
    let interfaces_present = !config.provider.interfaces.is_empty();
    let base_url = config.provider.base_url.trim().to_string();
    if interfaces_present {
        if legacy_base_url_present {
            reject!("base_url", BASE_URL_WITH_INTERFACES_ERROR);
        }
        if config.provider.interfaces.values().all(|i| !i.enabled) {
            reject!("interfaces", INTERFACES_DISABLED_ERROR);
        }
        for (interface_id, interface) in &config.provider.interfaces {
            let field = format!("interfaces.{interface_id}.base_url");
            let value = interface.base_url.trim();
            if value.is_empty() {
                reject!(field, INTERFACE_BASE_URL_REQUIRED_ERROR);
            } else if !is_http_url(value) {
                reject!(field, INTERFACE_BASE_URL_INVALID_ERROR);
            }
        }
    } else if base_url.is_empty() {
        reject!("base_url", BASE_URL_REQUIRED_ERROR);
    } else if !is_http_url(&base_url) {
        reject!("base_url", BASE_URL_INVALID_ERROR);
    }
    let declared_models = config.provider.models.keys().cloned().collect::<Vec<_>>();
    let default_model = config.provider.default_model.trim().to_string();
    if declared_models.is_empty() {
        reject!("models", MODELS_REQUIRED_ERROR);
    }
    if default_model.is_empty() {
        reject!("default_model", "defaultModel is required");
    } else if !declared_models.iter().any(|model| model == &default_model) {
        // 运行时在 route 使用 provider 默认模型时要求 default_model 是 canonical
        // models key（config 编译链同样拒绝），候选契约在此提前给出字段级定位。
        reject!(
            "default_model",
            format!("defaultModel {default_model:?} is not a [provider.models.*] key")
        );
    }

    let mut validation = ProviderCandidateValidation {
        ok: false,
        provider_id: id.to_string(),
        provider_type: if interfaces_present {
            "interfaces".to_string()
        } else {
            config.provider.provider_type.trim().to_string()
        },
        normalized_type: None,
        base_url,
        default_model,
        models: declared_models,
        errors,
        compile_error: None,
    };
    if !validation.errors.is_empty() {
        return validation;
    }

    match compile_provider_candidate_manifest(id, config) {
        Ok(manifest) => {
            if let Some(provider) = manifest.providers.get(id) {
                validation.normalized_type = Some(provider.provider_type.clone());
                validation.models = provider.models.keys().cloned().collect();
                validation.default_model = provider.default_model.clone();
            }
            validation.ok = true;
        }
        Err(error) => {
            let field = classify_provider_compile_error(&error);
            validation.errors.push(ProviderFieldError {
                field: field.to_string(),
                message: error.clone(),
                source: "compile".to_string(),
            });
            validation.compile_error = Some(error);
        }
    }
    validation
}

/// 批量导入的单个文档：保留原文以便失败项可重试，解析结果复用
/// `parse_v2_provider_config_file`（不在本模块重新实现 provider 文件语义）。
#[derive(Debug, Clone)]
pub struct ProviderConfigDocument {
    pub text: String,
    pub parsed: Result<V2ProviderConfigFile, String>,
}

/// 批量导入用的多文档切分：TOML 没有多文档标准，这里用独占一行的 `---` 作为
/// 文档分隔符（与 UI 粘贴面一致）。空文档被跳过，解析失败按文档返回显式错误。
pub fn parse_provider_config_documents(text: &str) -> Vec<ProviderConfigDocument> {
    let mut documents: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if line.trim() == "---" {
            documents.push(std::mem::take(&mut current));
            continue;
        }
        current.push_str(line);
        current.push('\n');
    }
    documents.push(current);
    documents
        .into_iter()
        .filter(|document| !document.trim().is_empty())
        .map(|document| ProviderConfigDocument {
            parsed: parse_v2_provider_config_file(&document).map_err(|error| error.to_string()),
            text: document,
        })
        .collect()
}

/// 用真实编译链编译单个候选 provider，返回含该 provider 的完整 manifest。
/// 临时目录位于系统 temp，绝不写 config_dir。
pub fn compile_provider_candidate_manifest(
    provider_id: &str,
    config: &V2ProviderConfigFile,
) -> Result<routecodex_v3_config::V3Config05ManifestPublished, String> {
    let root = std::env::temp_dir().join(format!(
        "rccv3-provider-candidate-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0),
        CANDIDATE_VALIDATION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    ));
    let result = (|| -> Result<routecodex_v3_config::V3Config05ManifestPublished, String> {
        let provider_dir = root.join("provider").join(provider_id);
        std::fs::create_dir_all(&provider_dir)
            .map_err(|error| format!("create candidate scratch dir failed: {error}"))?;
        let raw = generate_v2_provider_config_file(config)
            .map_err(|error| format!("generate candidate provider config failed: {error}"))?;
        std::fs::write(provider_dir.join(V2_PROVIDER_CONFIG_FILE_NAME), raw)
            .map_err(|error| format!("write candidate provider config failed: {error}"))?;
        let root_config = root.join("config.v3.toml");
        std::fs::write(
            &root_config,
            synthetic_candidate_authoring(provider_id, config.provider.models.keys()),
        )
        .map_err(|error| format!("write candidate authoring failed: {error}"))?;
        V3ConfigStore::new(&root_config)
            .load_snapshot()
            .map_err(|error| error.to_string())
    })();
    let _ = std::fs::remove_dir_all(&root);
    result
}

static CANDIDATE_VALIDATION_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// 只引用候选 provider 的最小 v3 authoring。pool target 必须显式声明 model，
/// 因此每个声明的 model key 各生成一个 target：provider 目录编译、auth handle
/// 校验、模型表编译与 target 绑定全部走真实编译链。
fn synthetic_candidate_authoring<'a>(
    provider_id: &str,
    models: impl Iterator<Item = &'a String>,
) -> String {
    let targets = models
        .map(|model| {
            format!(
                "{{ kind = \"provider_model\", provider = {}, model = {}, priority = 1 }}",
                toml_basic_string(provider_id),
                toml_basic_string(model)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"version = 3

[servers.provider_candidate_validation]
bind = "127.0.0.1"
port = 45991
routing_group = "provider_candidate_validation"
endpoints = ["responses"]

[route_groups.provider_candidate_validation.pools.default]
targets = [{targets}]
"#
    )
}

/// TOML basic string 转义：候选 model key 直接进入合成 authoring，必须无损转义。
fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn push_contract_error(
    errors: &mut Vec<ProviderFieldError>,
    field: impl Into<String>,
    message: impl Into<String>,
) {
    errors.push(ProviderFieldError {
        field: field.into(),
        message: message.into(),
        source: "contract".to_string(),
    });
}

/// provider id 直接作为目录名：只允许单个安全路径段。
fn is_path_safe_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

fn is_http_url(value: &str) -> bool {
    matches!(url_scheme(value).as_deref(), Some("http") | Some("https"))
        && value.len() > "https://".len()
}

/// 极简 scheme 提取：避免为一个校验引入 URL 解析依赖。
fn url_scheme(value: &str) -> Option<String> {
    let (scheme, rest) = value.split_once("://")?;
    if scheme.is_empty()
        || rest.is_empty()
        || !scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

/// 把真实编译错误归到一个 authoring 字段上，供 UI 定位；不改变错误文本本身。
fn classify_provider_compile_error(message: &str) -> &'static str {
    let lowered = message.to_ascii_lowercase();
    if lowered.contains("auth") {
        "auth"
    } else if lowered.contains("default_model") {
        "default_model"
    } else if lowered.contains("base_url") {
        "base_url"
    } else if lowered.contains("models") || lowered.contains("model ") {
        "models"
    } else if lowered.contains("unknown type") || lowered.contains("protocol") {
        "provider_type"
    } else if lowered.contains("identity mismatch") || lowered.contains("id ") {
        "id"
    } else {
        "provider"
    }
}

/// 生成与现有手工备份一致风格的备份文件：<path>.bak-<ts>-<reason>。
pub fn backup_file(path: &Path, reason: &str) -> Result<PathBuf, String> {
    let raw = std::fs::read(path)
        .map_err(|error| format!("read for backup {} failed: {error}", path.display()))?;
    let ts = timestamp_compact_ms_seq();
    let backup = PathBuf::from(format!("{}.bak-{}-{}", path.display(), ts, reason));
    std::fs::write(&backup, raw)
        .map_err(|error| format!("write backup {} failed: {error}", backup.display()))?;
    Ok(backup)
}

static TEMP_AND_BACKUP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn unique_temp_path(target: &Path, ext: &str) -> PathBuf {
    let seq = TEMP_AND_BACKUP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or(0);
    target.with_extension(format!("{ext}.tmp-{}-{seq}-{nanos}", std::process::id()))
}

pub(crate) fn write_atomic_with_sync(
    target: &Path,
    ext: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    let temp_path = unique_temp_path(target, ext);
    let mut file = std::fs::File::create(&temp_path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temp_path, target)
}

pub(crate) fn timestamp_compact_ms_seq() -> String {
    let seq = TEMP_AND_BACKUP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = chrono::Utc::now();
    format!(
        "{}{:03}-s{seq}",
        now.format("%Y%m%dT%H%M%S"),
        now.timestamp_subsec_millis()
    )
}

/// UTC 时间戳（紧凑格式 YYYYMMDDTHHMMSS），与手工备份命名习惯一致。
pub fn timestamp_compact() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%S").to_string()
}

#[cfg(test)]
mod candidate_validation_tests {
    use super::*;

    fn candidate(provider_id: &str, provider_type: &str) -> V2ProviderConfigFile {
        parse_v2_provider_config_file(&format!(
            r#"version = "2.0.0"
providerId = "{provider_id}"

[provider]
id = "{provider_id}"
enabled = true
type = "{provider_type}"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "m1"

[provider.auth]
apiKey = "sk-candidate-test"

[provider.models."m1"]
supportsStreaming = true
"#
        ))
        .expect("candidate parses")
    }

    #[test]
    fn candidate_validation_accepts_unreferenced_provider() {
        let result = validate_provider_candidate("fresh", &candidate("fresh", "openai_chat"));
        assert!(result.ok, "errors: {:?}", result.errors);
        assert_eq!(result.normalized_type.as_deref(), Some("openai_chat"));
        assert_eq!(result.models, vec!["m1".to_string()]);
        assert_eq!(result.default_model, "m1");
        assert!(result.compile_error.is_none());
    }

    #[test]
    fn candidate_validation_rejects_unknown_type_and_bad_url() {
        let result = validate_provider_candidate("fresh", &candidate("fresh", "carrier-pigeon"));
        assert!(!result.ok);
        let compile = result.compile_error.clone().unwrap_or_default();
        assert!(
            compile.contains("unknown type") || compile.contains("unknown protocol"),
            "unexpected compile error: {compile}"
        );
        assert_eq!(result.errors[0].field, "provider_type");

        let mut bad_url = candidate("fresh", "openai_chat");
        bad_url.provider.base_url = "not-a-url".to_string();
        let result = validate_provider_candidate("fresh", &bad_url);
        assert!(!result.ok);
        assert_eq!(result.errors[0].field, "base_url");
        assert!(result.compile_error.is_none());
    }

    #[test]
    fn candidate_validation_accepts_multi_interface_provider() {
        let mut config = candidate("multi", "openai_chat");
        config.provider.provider_type.clear();
        config.provider.base_url.clear();
        config.provider.interfaces = std::collections::BTreeMap::from([
            (
                "responses".to_string(),
                routecodex_v3_config::V3ProviderInterfaceAuthoringConfig {
                    enabled: true,
                    interface_type: "responses".to_string(),
                    base_url: "https://multi.invalid/v1".to_string(),
                    responses: Some(routecodex_v3_config::V3ProviderResponsesAuthoringConfig {
                        process: "chat".to_string(),
                        streaming: routecodex_v3_config::V3StreamingPolicy::Always,
                        transport: routecodex_v3_config::V3ResponsesTransportKind::Http,
                        websocket_v2_url: None,
                    }),
                    compatibility_profile: None,
                },
            ),
            (
                "chat".to_string(),
                routecodex_v3_config::V3ProviderInterfaceAuthoringConfig {
                    enabled: true,
                    interface_type: "openai_chat".to_string(),
                    base_url: "https://multi.invalid/chat/v1".to_string(),
                    responses: None,
                    compatibility_profile: None,
                },
            ),
        ]);

        let result = validate_provider_candidate("multi", &config);
        assert!(result.ok, "errors: {:?}", result.errors);
        assert_eq!(result.provider_type, "interfaces");
        assert!(result.compile_error.is_none());
    }

    #[test]
    fn candidate_validation_rejects_ambiguous_auth() {
        let mut ambiguous = candidate("fresh", "openai_chat");
        ambiguous.provider.auth.api_key = Some("sk-a".to_string());
        ambiguous.provider.auth.env = Some("SOME_ENV".to_string());
        let result = validate_provider_candidate("fresh", &ambiguous);
        assert!(!result.ok);
        assert!(result.compile_error.is_some());
        assert_eq!(result.errors[0].field, "auth");
    }

    #[test]
    fn candidate_validation_rejects_id_mismatch_and_path_escape() {
        let result = validate_provider_candidate("other", &candidate("fresh", "openai_chat"));
        assert!(!result.ok);
        assert_eq!(result.errors[0].field, "id");
        let result =
            validate_provider_candidate("../escape", &candidate("../escape", "openai_chat"));
        assert!(!result.ok);
        assert_eq!(result.errors[0].field, "id");
    }

    #[test]
    fn candidate_validation_requires_default_model_key() {
        let mut mismatch = candidate("fresh", "openai_chat");
        mismatch.provider.default_model = "not-declared".to_string();
        let result = validate_provider_candidate("fresh", &mismatch);
        assert!(!result.ok);
        assert!(result
            .errors
            .iter()
            .any(|error| error.field == "default_model"));

        let mut empty = candidate("fresh", "openai_chat");
        empty.provider.models.clear();
        let result = validate_provider_candidate("fresh", &empty);
        assert!(!result.ok);
        assert!(result.errors.iter().any(|error| error.field == "models"));
    }
}
