use super::{scope_command, workflow_scope};
use crate::cases::planned_cases;
use crate::support::{combined, require, Repo, SOURCE};
use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn cargo_scope_covers_workspace_members_and_shared_inputs() {
    let metadata = Command::new("cargo")
        .current_dir(SOURCE)
        .args([
            "metadata",
            "--no-deps",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
            "v3/Cargo.toml",
        ])
        .output()
        .unwrap();
    require(&metadata, true);
    let data: serde_json::Value = serde_json::from_slice(&metadata.stdout).unwrap();
    let root = Path::new(data["workspace_root"].as_str().unwrap());
    let mut paths = Vec::new();
    let mut expected = Vec::new();
    let mut shared = Vec::new();
    for package in data["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        let dir = Path::new(package["manifest_path"].as_str().unwrap())
            .parent()
            .unwrap()
            .strip_prefix(root)
            .unwrap();
        // Declared classifier rule: a member under `v3/crates/` selects that
        // package; any other `v3` path outside `v3/ci` is a shared input for the
        // whole workspace.
        if dir.starts_with("crates") && dir.components().count() == 2 {
            paths.push(format!("v3/{}/src/change.rs", dir.display()));
            if !["routecodex-v3-cli", "routecodex-v3-lifecycle"].contains(&name) {
                expected.push(format!("-p {name}"));
            }
        } else {
            shared.push(format!("v3/{}/src/change.rs", dir.display()));
        }
    }
    expected.sort();
    for name in ["appsdk-table-engine", "routecodex-v3-protocols"] {
        assert!(
            expected.contains(&format!("-p {name}")),
            "cargo-members: missing {name}"
        );
    }
    assert!(
        !shared.is_empty(),
        "cargo-members: expected a workspace member outside v3/crates"
    );

    let workspace = "--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle";
    let rows = [
        ("cargo-members", paths, expected.join(" "), true),
        (
            "cargo-shared-input-member",
            shared,
            workspace.into(),
            true,
        ),
        (
            "cargo-runtime-source",
            vec!["v3/crates/routecodex-v3-runtime/src/change.rs".into()],
            "-p routecodex-v3-admin -p routecodex-v3-runtime -p routecodex-v3-server".into(),
            false,
        ),
        (
            "cargo-runtime-table-include",
            vec!["v3/crates/routecodex-v3-runtime/tables/field_map.json".into()],
            "-p routecodex-v3-admin -p routecodex-v3-protocols -p routecodex-v3-runtime -p routecodex-v3-server".into(),
            false,
        ),
        (
            "cargo-runtime-table-schema",
            vec!["v3/crates/routecodex-v3-runtime/tables/schema/protocol_tables.schema.json".into()],
            "-p routecodex-v3-admin -p routecodex-v3-runtime -p routecodex-v3-server".into(),
            false,
        ),
        (
            "cargo-workspace-manifest",
            vec!["v3/Cargo.toml".into()],
            workspace.into(),
            true,
        ),
        (
            "cargo-workspace-lock",
            vec!["v3/Cargo.lock".into()],
            workspace.into(),
            true,
        ),
        (
            "cargo-member-edit",
            vec!["v3/crates/routecodex-v3-server/Cargo.toml".into()],
            "-p routecodex-v3-server".into(),
            false,
        ),
    ];
    for (id, inputs, args, expected_host) in planned_cases(&rows, |r| r.0) {
        let repo = Repo::new();
        cargo_workspace(&repo);
        let base = repo.commit();
        for path in inputs {
            let file = repo.path().join(path);
            let contents = if file.exists() {
                fs::read_to_string(file).unwrap() + "# change\n"
            } else if path.ends_with(".json") {
                "{\"change\":true}\n".to_owned()
            } else {
                "// change\n".to_owned()
            };
            repo.write(path, contents);
        }
        repo.git(&["add", "v3"]);
        let head = repo.commit();
        let scope = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(&scope["v3_test_args"], args, "{id}");
        assert_eq!(scope["v3_test_run_host"], expected_host.to_string(), "{id}");
    }
}

// Use the real manifests, but keep Git changes and Cargo targets inside the fixture.
// Mirror every workspace member the real manifest declares, not only `crates/*`,
// so a member outside `crates/` cannot break fixture metadata.
pub(super) fn cargo_workspace(repo: &Repo) {
    for path in ["v3/Cargo.toml", "v3/Cargo.lock"] {
        repo.write(path, fs::read(format!("{SOURCE}/{path}")).unwrap());
    }
    for member in workspace_members() {
        let path = format!("v3/{member}");
        repo.write(
            &format!("{path}/Cargo.toml"),
            fs::read(format!("{SOURCE}/{path}/Cargo.toml")).unwrap(),
        );
        repo.write(&format!("{path}/src/lib.rs"), "// fixture\n");
    }
    repo.git(&["add", "v3"]);
}

// The real workspace manifest owns the member set.
fn workspace_members() -> Vec<String> {
    let metadata = Command::new("cargo")
        .current_dir(SOURCE)
        .args([
            "metadata",
            "--no-deps",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
            "v3/Cargo.toml",
        ])
        .output()
        .unwrap();
    require(&metadata, true);
    let data: serde_json::Value = serde_json::from_slice(&metadata.stdout).unwrap();
    let root = Path::new(data["workspace_root"].as_str().unwrap());
    data["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| {
            Path::new(package["manifest_path"].as_str().unwrap())
                .parent()
                .unwrap()
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn cargo_member_changes_expand_the_workspace() {
    let rows = [
        ("cargo-member-add", "new", false),
        ("cargo-member-remove", "old", true),
    ];
    for &(id, name, remove) in planned_cases(&rows, |r| r.0) {
        let repo = Repo::new();
        repo.write(
            "v3/Cargo.toml",
            "[workspace]\nresolver='2'\nmembers=['crates/*']\n",
        );
        for member in ["stable", name] {
            let dir = format!("v3/crates/{member}");
            repo.write(
                &format!("{dir}/Cargo.toml"),
                format!("[package]\nname='{member}'\nversion='0.1.0'\n"),
            );
            repo.write(&format!("{dir}/src/lib.rs"), "// fixture\n");
        }
        repo.git(&["add", "v3/Cargo.toml", "v3/crates/stable"]);
        let dir = format!("v3/crates/{name}");
        if remove {
            repo.git(&["add", &dir]);
        }
        let base = repo.commit();
        if remove {
            repo.git(&["rm", "-r", &dir]);
        } else {
            repo.git(&["add", &dir]);
        }
        let head = repo.commit();
        let scope = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(
            scope["v3_test_args"],
            "--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle",
            "{id}"
        );
        assert_eq!(scope["v3_test_run_host"], "true", "{id}");
    }
}

#[test]
fn cargo_scope_requires_metadata_only_for_member_selection() {
    let rows = [
        ("cargo-doc-only", "docs/design/guide.md", None, None),
        (
            "cargo-bad-metadata",
            "v3/crates/a/src/lib.rs",
            None,
            Some("v3/Cargo.toml"),
        ),
        (
            "cargo-corrupt-manifest",
            "v3/crates/a/src/lib.rs",
            Some("[bad"),
            Some("v3/Cargo.toml"),
        ),
    ];
    for &(id, path, manifest, expected_error) in planned_cases(&rows, |r| r.0) {
        let repo = Repo::new();
        if let Some(content) = manifest {
            repo.write("v3/Cargo.toml", content);
            repo.git(&["add", "v3/Cargo.toml"]);
        }
        let base = repo.commit();
        repo.write(path, "change\n");
        repo.git(&["add", path]);
        let head = repo.commit();
        let output = repo.path().join("outputs");
        let result = scope_command(&repo, &base, &head, "pull_request");
        let log = combined(&result);
        assert_eq!(
            result.status.success(),
            expected_error.is_none(),
            "{id}: {log}"
        );
        if let Some(error) = expected_error {
            assert!(
                log.contains("cargo metadata") && log.contains(error),
                "{id}: expected cargo metadata {error}, got {log}"
            );
            assert!(
                !output.try_exists().unwrap(),
                "{id}: published partial scope"
            );
        } else {
            let scopes = fs::read_to_string(output).unwrap();
            assert!(scopes.contains("v3_build=false"), "{id}: {scopes}");
        }
    }
}
