use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

pub const TARGET_SUBDIRS: &[&str] = &["config", "operators", "skeleton"];
const SKIP_DIRS: &[&str] = &["target", "build-control", ".appsdk-control", ".git"];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Violation {
    pub check: String,
    pub code: String,
    pub path: String,
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Allowlist {
    #[serde(default)]
    pub files: Vec<AllowlistEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AllowlistEntry {
    pub path: String,
    pub reason: String,
}

impl Allowlist {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|err| format!("failed to read allowlist {}: {err}", path.display()))?;
        let allowlist: Self = serde_json::from_str(&raw)
            .map_err(|err| format!("failed to parse allowlist {}: {err}", path.display()))?;
        if let Some(entry) = allowlist
            .files
            .iter()
            .find(|entry| entry.reason.trim().is_empty())
        {
            return Err(format!(
                "allowlist {} entry `{}` must declare a non-empty reason",
                path.display(),
                entry.path
            ));
        }
        Ok(allowlist)
    }

    pub fn is_allowed(&self, rel_path: &str) -> bool {
        let norm = normalize_slashes(rel_path);
        self.files
            .iter()
            .any(|entry| normalize_slashes(&entry.path) == norm)
    }
}

pub fn normalize_slashes(raw: &str) -> String {
    let trimmed = raw.replace('\\', "/");
    trimmed.strip_prefix("./").unwrap_or(&trimmed).to_string()
}

pub fn normalize_rel_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    normalize_slashes(&rel.to_string_lossy())
}

pub fn is_skipped_dir_name(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

pub fn collect_target_rs_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for subdir in TARGET_SUBDIRS {
        let base = root.join(subdir);
        if !base.is_dir() {
            continue;
        }
        let walker = WalkDir::new(&base).into_iter().filter_entry(|entry| {
            if entry.file_type().is_dir() {
                let name = entry.file_name().to_string_lossy();
                return !is_skipped_dir_name(&name);
            }
            true
        });
        for entry in walker.flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            if entry.path().extension().and_then(|s| s.to_str()) == Some("rs") {
                let rel = normalize_rel_path(root, entry.path());
                files.push((rel, entry.path().to_path_buf()));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

pub fn visit_target_rs_files<F>(root: &Path, mut on_file: F)
where
    F: FnMut(&str, &syn::File),
{
    for (rel, path) in collect_target_rs_files(root) {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(file) = syn::parse_file(&content) else {
            continue;
        };
        on_file(&rel, &file);
    }
}

fn meta_has_test(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::List(list) if list.path.is_ident("all") || list.path.is_ident("any") => {
            match list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) {
                Ok(items) => items.iter().any(meta_has_test),
                Err(_) => false,
            }
        }
        _ => false,
    }
}

pub fn has_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        match attr.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        ) {
            Ok(items) => items.iter().any(meta_has_test),
            Err(_) => false,
        }
    })
}
