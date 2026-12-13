use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::diff::{output, Result};
use serde_json::Value;

#[cfg(test)]
mod tests;

// Cargo kind, selection reason, propagate to the consumer's dependents.
const EDGE_KINDS: &[(Option<&str>, &str, bool)] = &[
    (None, "normal", true),
    (Some("build"), "build", true),
    (Some("dev"), "dev", false),
];

// include_str! inputs outside Cargo's dependency graph: directory, extension, consumer.
const CROSS_PACKAGE_INPUTS: &[(&str, &str, &str)] = &[(
    "crates/routecodex-v3-runtime/tables",
    "json",
    "crates/routecodex-v3-protocols",
)];

pub(super) fn metadata() -> Result<Value> {
    let bytes = output(crate::cargo().args([
        "metadata",
        "--locked",
        "--no-deps",
        "--format-version",
        "1",
        "--manifest-path",
        "v3/Cargo.toml",
    ]))
    .map_err(|e| format!("cargo metadata for V3 test scope: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid cargo metadata: {e}"))
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("cargo metadata: missing or invalid {key}"))
}

// --no-deps leaves resolve null. Cargo expands inherited and renamed path
// dependencies to absolute package directories, including build and dev edges.
pub(super) fn affected<'a>(
    metadata: &'a Value,
    changed: &[&Path],
) -> Result<BTreeMap<&'a str, String>> {
    let root = Path::new(field(metadata, "workspace_root")?);
    let members = metadata["workspace_members"]
        .as_array()
        .ok_or("cargo metadata: missing workspace_members")?
        .iter()
        .map(|id| id.as_str().ok_or("cargo metadata: invalid member ID"))
        .collect::<std::result::Result<BTreeSet<_>, _>>()?;
    let mut packages = BTreeMap::new();
    let mut dirs = BTreeMap::new();
    for package in metadata["packages"]
        .as_array()
        .ok_or("cargo metadata: missing packages")?
    {
        let id = field(package, "id")?;
        if !members.contains(id) {
            continue;
        }
        let dir = Path::new(field(package, "manifest_path")?)
            .parent()
            .ok_or_else(|| format!("cargo metadata: no manifest directory for {id}"))?;
        let name = field(package, "name")?;
        if dirs.insert(dir, id).is_some() || packages.insert(id, (name, package)).is_some() {
            return Err(format!("cargo metadata: ambiguous member {id}"));
        }
    }
    if let Some(id) = members.iter().find(|id| !packages.contains_key(**id)) {
        return Err(format!("cargo metadata: missing workspace package {id}"));
    }

    let mut reverse = BTreeMap::<_, BTreeSet<_>>::new();
    for (&consumer, &(name, package)) in &packages {
        for dep in package["dependencies"]
            .as_array()
            .ok_or_else(|| format!("cargo metadata: missing dependencies for {name}"))?
        {
            if dep["source"].is_string() {
                continue;
            }
            let path = Path::new(field(dep, "path")?);
            let Some(&dependency) = dirs.get(path) else {
                if path.starts_with(root.join("crates")) {
                    return Err(format!(
                        "cargo metadata: unresolved {name} dependency {}",
                        path.display()
                    ));
                }
                continue;
            };
            let kind = dep
                .get("kind")
                .ok_or_else(|| format!("cargo metadata: missing {name} dependency kind"))?;
            let &(_, reason, propagate) = EDGE_KINDS
                .iter()
                .find(|(key, _, _)| match key {
                    None => kind.is_null(),
                    Some(key) => kind == key,
                })
                .ok_or_else(|| format!("cargo metadata: invalid {name} dependency kind {kind}"))?;
            reverse
                .entry(dependency)
                .or_default()
                .insert((consumer, reason, propagate));
        }
    }

    let mut pending = BTreeSet::new();
    let mut selected = BTreeMap::new();
    for path in changed {
        let file = root.join(path);
        let (_, &id) = dirs
            .iter()
            .filter(|(dir, _)| file.starts_with(dir))
            .max_by_key(|(dir, _)| dir.components().count())
            .ok_or_else(|| {
                format!(
                    "cargo metadata: no workspace member owns {}",
                    path.display()
                )
            })?;
        pending.insert(id);
        selected.insert(packages[id].0, "changed".to_owned());
        for &(dir, extension, consumer) in CROSS_PACKAGE_INPUTS {
            if path.parent() == Some(Path::new(dir)) && path.extension() == Some(extension.as_ref())
            {
                let &consumer_id = dirs
                    .get(root.join(consumer).as_path())
                    .ok_or_else(|| format!("cargo metadata: missing input consumer {consumer}"))?;
                pending.insert(consumer_id);
                selected
                    .entry(packages[consumer_id].0)
                    .or_insert_with(|| format!("compile-time input {}", path.display()));
            }
        }
    }
    // A test consumer can also be reached via a build edge later. Only the
    // latter authorizes traversing its own consumers.
    let mut visited = BTreeSet::new();
    while let Some(id) = pending.pop_first() {
        if !visited.insert(id) {
            continue;
        }
        for &(consumer, kind, propagate) in reverse.get(id).into_iter().flatten() {
            selected
                .entry(packages[consumer].0)
                .or_insert_with(|| format!("{kind} dependency on {}", packages[id].0));
            if propagate {
                pending.insert(consumer);
            }
        }
    }
    Ok(selected)
}
