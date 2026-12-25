mod support;

#[path = "../src/cases.rs"]
mod cases;
use cases::planned_cases;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::process::Stdio;

use support::{combined, require, Repo, NEW_REF, SOURCE, VERIFIER};

fn scope_command(repo: &Repo, base: &str, head: &str, event: &str) -> std::process::Output {
    repo.command(VERIFIER)
        .env("ROUTECODEX_GATE_DIFF_BASE", base)
        .env("ROUTECODEX_GATE_DIFF_HEAD", head)
        .env("ROUTECODEX_GATE_SCOPE_ONLY", "1")
        .env("ROUTECODEX_GATE_EVENT_NAME", event)
        .env("ROUTECODEX_GATE_SCOPE_OUTPUT", repo.path().join("outputs"))
        .output()
        .unwrap()
}

fn workflow_scope(repo: &Repo, base: &str, head: &str, event: &str) -> BTreeMap<String, String> {
    let result = scope_command(repo, base, head, event);
    require(&result, true);
    let output = repo.path().join("outputs");
    let scopes = fs::read_to_string(&output).unwrap();
    fs::remove_file(output).unwrap();
    scopes
        .lines()
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap();
            (key.to_owned(), value.to_owned())
        })
        .collect()
}

const GATES: &[&str] = &[
    "v3_architecture",
    "v3_build",
    "v3_provider",
    "v3_session",
    "v3_debug",
    "v3_router",
    "v3_tool",
    "v3_protocol_matrix",
];

#[test]
fn v3_path_decisions_use_the_public_gate() {
    let rows: &[(&str, bool, &[&str])] = &[
        ("note.md", false, &[]),
        ("docs/design/v3-gate.md", true, &["v3_architecture"]),
        ("docs/goals/v3-gate.md", true, &["v3_architecture"]),
        ("docs/schemas/v3-gate.yml", true, &["v3_architecture"]),
        (".agents/skills/gate/SKILL.md", false, &[]),
        (
            ".agents/skills/verify-routecodex/scripts/verify-routecodex.sh",
            true,
            &["v3_architecture", "v3_build"],
        ),
        ("scripts/unrelated-tool.mjs", false, &[]),
        (
            "scripts/architecture/verify-repository-filesystem-governance.mjs",
            true,
            &["v3_architecture"],
        ),
        (
            "scripts/architecture/architecture-wiki-lib.mjs",
            true,
            &["v3_architecture"],
        ),
        (
            "scripts/architecture/verify-architecture-mainline-call-map.mjs",
            true,
            &["v3_architecture"],
        ),
        (
            "scripts/architecture/verify-v3-resource-map.mjs",
            true,
            &["v3_architecture"],
        ),
        (
            "scripts/architecture/verify-agent-collab-protocol.mjs",
            false,
            &[],
        ),
        (
            "scripts/architecture/verify-agent-p0-payload-control-guard.mjs",
            false,
            &[],
        ),
        (
            "scripts/install-global.sh",
            true,
            &["v3_architecture", "v3_build"],
        ),
        (
            "scripts/install-release.sh",
            true,
            &["v3_architecture", "v3_build"],
        ),
        ("scripts/run-v3-cargo-test.mjs", true, &["v3_architecture"]),
        ("v3/scripts/run-v3-cargo-test.mjs", true, &["v3_build"]),
        (
            "v3/scripts/tests/v3-cargo-test-stack-env-regression.mjs",
            true,
            &["v3_build"],
        ),
        ("v3/scripts/verify-ci.mjs", true, &["v3_architecture"]),
        ("v3/scripts/unrelated-test-helper.mjs", true, &[]),
        (
            "scripts/tests/v3-scope-fixture.mjs",
            true,
            &["v3_architecture"],
        ),
        ("scripts/ci/unrelated-check.mjs", false, &[]),
        ("scripts/ci/repo-sanity.mjs", true, &[]),
        ("scripts/ci/mempalace-scan-artifact-audit.mjs", true, &[]),
        (
            "scripts/tests/repository-filesystem-governance-red-fixtures.mjs",
            true,
            &["v3_architecture"],
        ),
        (
            "scripts/tests/agent-collab-protocol-red-fixtures.mjs",
            false,
            &[],
        ),
        (
            "scripts/tests/agent-p0-payload-control-guard-red-fixtures.mjs",
            false,
            &[],
        ),
        (
            "scripts/ensure-cli-command-shim.mjs",
            true,
            &["v3_architecture", "v3_build"],
        ),
        (
            "scripts/ensure-cli-executable.mjs",
            true,
            &["v3_architecture", "v3_build"],
        ),
        (
            "scripts/install-v3-cli.mjs",
            true,
            &["v3_architecture", "v3_build"],
        ),
        (
            "tests/scripts/v3-cli-distribution.spec.mjs",
            true,
            &["v3_architecture"],
        ),
        (
            "v3/crates/routecodex-v3-provider-responses/src/lib.rs",
            true,
            &["v3_build", "v3_provider", "v3_protocol_matrix"],
        ),
        (
            "v3/crates/routecodex-v3-runtime/src/session_admission.rs",
            true,
            &["v3_build", "v3_session", "v3_protocol_matrix"],
        ),
        (
            "v3/crates/routecodex-v3-debug/src/lib.rs",
            true,
            &["v3_build", "v3_debug"],
        ),
        (
            "v3/crates/routecodex-v3-virtual-router/src/lib.rs",
            true,
            &["v3_build", "v3_router"],
        ),
        ("v3/ci/src/main.rs", true, &[]),
    ];
    let repo = Repo::new();
    cargo_workspace(&repo);
    let base = repo.commit();
    for &(path, v3, gates) in planned_cases(rows, |r| r.0) {
        repo.git(&["reset", "--hard", &base]);
        let content = if path == "note.md" {
            "Large task evidence\n".repeat(100_000)
        } else {
            "\n".into()
        };
        repo.write(path, content);
        repo.git(&["add", path]);
        let head = repo.commit();
        let scopes = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(scopes["v3"], v3.to_string(), "{path}");
        for gate in planned_cases(GATES, |gate| *gate) {
            assert_eq!(
                scopes[*gate],
                gates.contains(gate).to_string(),
                "{path}: {gate}"
            );
        }
    }
}

#[test]
fn matrix_scope_uses_both_sides_of_the_pr_diff() {
    const ASSERTIONS: &str = "v3/scripts/tests/protocol-live-mock/assertions.mjs";
    const CASE: &str = "v3/fixtures/protocol-live-mock-matrix/cases/anthropic-to-chat-sse.json";
    const PROTOCOLS: &str = "v3/crates/routecodex-v3-protocols/src/protocol_tables.rs";
    const RUNTIME: &str = "v3/crates/routecodex-v3-runtime/src/lib.rs";
    // Old paths, new paths, expected (build, matrix). Identical contents model a rename.
    type MatrixCase<'a> = (&'a str, &'a [&'a str], &'a [&'a str], (bool, bool));
    let rows: &[MatrixCase<'_>] = &[
        ("scope-runtime-control", &[], &[RUNTIME], (true, true)),
        ("scope-protocols", &[], &[PROTOCOLS], (true, true)),
        (
            "scope-sse",
            &[],
            &["v3/crates/routecodex-v3-sse/src/lib.rs"],
            (true, true),
        ),
        (
            "scope-matrix-entry",
            &[],
            &["v3/scripts/tests/v3-protocol-live-mock-matrix.mjs"],
            (false, true),
        ),
        ("scope-matrix-assertion", &[], &[ASSERTIONS], (false, true)),
        ("scope-matrix-case", &[], &[CASE], (false, true)),
        (
            "scope-matrix-manifest",
            &[],
            &["v3/fixtures/protocol-live-mock-matrix/manifest.json"],
            (false, true),
        ),
        (
            "scope-protocol-data",
            &[],
            &["v3/crates/routecodex-v3-runtime/tables/field_map.json"],
            (true, true),
        ),
        (
            "scope-doc-only",
            &[],
            &["v3/fixtures/protocol-live-mock-matrix/README.md"],
            (false, false),
        ),
        (
            "scope-mixed",
            &[],
            &["v3/crates/routecodex-v3-debug/src/lib.rs", ASSERTIONS, CASE],
            (true, true),
        ),
        ("scope-matrix-delete", &[CASE], &[], (false, true)),
        (
            "scope-matrix-rename",
            &[ASSERTIONS],
            &["moved.mjs"],
            (false, true),
        ),
    ];
    let mut failures = Vec::new();
    for &(id, before, after, expected) in planned_cases(rows, |r| r.0) {
        let repo = Repo::new();
        cargo_workspace(&repo);
        for path in before {
            repo.write(path, "{}\n");
        }
        repo.git(&["add", "."]);
        let base = repo.commit();
        for path in before {
            repo.git(&["rm", "-q", path]);
        }
        for path in after {
            repo.write(path, "{}\n");
        }
        repo.git(&["add", "."]);
        let head = repo.commit();
        let result = scope_command(&repo, &base, &head, "pull_request");
        assert!(result.status.success(), "{id}: {}", combined(&result));
        let output = fs::read_to_string(repo.path().join("outputs")).unwrap();
        let gate_rows = [("v3_build", expected.0), ("v3_protocol_matrix", expected.1)];
        for &(gate, value) in planned_cases(&gate_rows, |r| r.0) {
            let actual: Vec<_> = output
                .lines()
                .filter_map(|line| line.split_once('='))
                .filter_map(|(key, value)| (key == gate).then_some(value))
                .collect();
            if actual != [value.to_string()] {
                failures.push(format!("{id}: {gate} expected {value}, got {actual:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn requirements_scope_compares_committed_effective_results() {
    use serde_json::json;
    const PATH: &str = ".appsdk/requirements.json";
    const ERROR: &str = "routecodex-client-provider-error-decoupling";
    let active = |id, version, text| {
        json!({"result": {
            "requirement_id": id, "version": version, "status": "active", "text": text
        }})
    };
    let old = active(ERROR, 1, "previous");
    let current = active(ERROR, 2, "current");
    let same = active(ERROR, 3, "current");
    let revoked = json!({"result":{"requirement_id":ERROR,"version":3,"status":"revoked"}});
    let governance = active("routecodex-governance-unification", 1, "scope");
    let unknown = active("routecodex-unbound", 1, "new");
    let project: serde_json::Value =
        serde_json::from_slice(&fs::read(format!("{SOURCE}/{PATH}")).unwrap()).unwrap();
    let project_changes = project["changes"].as_array().unwrap().iter().collect();
    let provider = &["v3_architecture", "v3_provider", "v3_protocol_matrix"][..];
    // Each row creates two commits. A first push compares the final state to an empty ref.
    let rows = [
        (
            "pull_request",
            "scope-effective-requirement",
            Some(vec![&old]),
            Some(vec![&old, &current]),
            Ok((provider, "v3.provider_response_error_policy_closeout")),
        ),
        (
            "pull_request",
            "scope-requirement-history",
            Some(vec![&old, &current]),
            Some(vec![&current, &old]),
            Ok((&[][..], "no effective")),
        ),
        (
            "pull_request",
            "scope-requirement-same-text",
            Some(vec![&current]),
            Some(vec![&current, &same]),
            Ok((&[][..], "no effective")),
        ),
        (
            "pull_request",
            "scope-requirement-revoked",
            Some(vec![&current]),
            Some(vec![&current, &revoked]),
            Ok((provider, "v3.provider_response_error_policy_closeout")),
        ),
        (
            "pull_request",
            "scope-requirement-governance",
            Some(vec![]),
            Some(vec![&governance]),
            Ok((
                &["v3_architecture"][..],
                "routecodex-governance-unification",
            )),
        ),
        (
            "pull_request",
            "scope-requirement-unknown",
            Some(vec![&old]),
            Some(vec![&current, &unknown]),
            Err("routecodex-unbound: unresolved requirement"),
        ),
        (
            "pull_request",
            "scope-requirement-project",
            Some(vec![]),
            Some(project_changes),
            Ok((
                &[
                    "v3_architecture",
                    "v3_build",
                    "v3_provider",
                    "v3_session",
                    "v3_router",
                    "v3_tool",
                    "v3_rust",
                    "v3_lifecycle_install",
                    "v3_protocol_matrix",
                ][..],
                "v3.virtual_router_target_interpreter",
            )),
        ),
        (
            "push",
            "scope-first-push-requirement",
            Some(vec![&governance]),
            Some(vec![&current]),
            Ok((provider, "v3.provider_response_error_policy_closeout")),
        ),
        (
            "push",
            "scope-first-push-requirement-removed",
            Some(vec![&current]),
            None,
            Ok((&[][..], "no effective")),
        ),
    ];
    let mut failures = Vec::new();
    for &(event, id, ref before, ref after, ref expected) in planned_cases(&rows, |r| r.1) {
        let repo = Repo::new();
        let [base, head] = [before, after].map(|state| {
            if let Some(changes) = state {
                repo.write(PATH, json!({"changes":changes}).to_string());
                repo.git(&["add", PATH]);
            } else {
                repo.git(&["rm", "-q", PATH]);
            }
            repo.commit()
        });
        let base = if event == "push" { NEW_REF } else { &base };
        repo.write(PATH, "invalid unstaged content");
        let result = scope_command(&repo, base, &head, event);
        let output_path = repo.path().join("outputs");
        let log = combined(&result);
        match expected {
            Ok((gates, reason)) => {
                let output = fs::read_to_string(&output_path).unwrap();
                let actual: Vec<_> = output
                    .lines()
                    .filter_map(|line| line.strip_suffix("=true"))
                    .filter(|key| key.starts_with("v3_") && *key != "v3_test_run_host")
                    .collect();
                if !result.status.success()
                    || &actual != gates
                    || !log.contains(reason)
                    || !output
                        .lines()
                        .any(|line| line == format!("v3={}", !gates.is_empty()))
                {
                    failures.push(format!(
                        "{id}: expected {gates:?} ({reason}), got {output}{log}"
                    ));
                }
            }
            Err(reason) => {
                if result.status.success()
                    || output_path.try_exists().unwrap()
                    || !log.contains(reason)
                {
                    failures.push(format!(
                        "{id}: expected failure ({reason}) without creating scope output, got {log}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn requirement_only_scripts_are_scoped_and_run_by_the_workflow() {
    use serde_json::json;
    const PATH: &str = ".appsdk/requirements.json";
    let active = |id: &str| {
        json!({"result": {
            "requirement_id": id, "version": 1, "status": "active", "text": "changed"
        }})
    };
    let rows: &[(&str, &[&str], &[&str])] = &[
        (
            "scope-requirement-protocol-field-parity",
            &["routecodex-protocol-compatibility-normalization"],
            &["test:v3-protocol-conversion-field-parity"],
        ),
        (
            "scope-requirement-stage-protocol-shapes",
            &["routecodex-no-implicit-fallback-bypass-payload-tunneling"],
            &["verify:v3-stage-protocol-shapes"],
        ),
        (
            "scope-requirement-combined-scripts-deduplicate",
            &[
                "routecodex-protocol-compatibility-normalization",
                "routecodex-no-implicit-fallback-bypass-payload-tunneling",
            ],
            &[
                "test:v3-protocol-conversion-field-parity",
                "verify:v3-stage-protocol-shapes",
            ],
        ),
    ];
    let mut failures = Vec::new();
    for (case_id, requirements, expected_scripts) in planned_cases(rows, |r| r.0) {
        let repo = Repo::new();
        repo.write(PATH, json!({"changes": []}).to_string());
        repo.git(&["add", PATH]);
        let base = repo.commit();
        let changes: Vec<_> = requirements.iter().map(|id| active(id)).collect();
        repo.write(PATH, json!({"changes": changes}).to_string());
        repo.git(&["add", PATH]);
        let head = repo.commit();
        let output = workflow_scope(&repo, &base, &head, "pull_request");
        let scripts = output
            .get("v3_requirement_scripts")
            .expect("scope must publish the plan");
        let actual: Vec<_> = scripts.split_whitespace().collect();
        if output.get("v3").is_none_or(|value| value != "true") || actual != *expected_scripts {
            failures.push(format!(
                "{case_id}: expected {expected_scripts:?}, got {actual:?}"
            ));
        }
    }
    let workflow = fs::read_to_string(format!("{SOURCE}/.github/workflows/test.yml")).unwrap();
    let step = step(&workflow, "Requirement scoped scripts");
    if !step.contains("v3_requirement_scripts") || !step.contains("npm run \"$script\"") {
        failures.push("workflow does not execute the v3-fast-gates closed script list".into());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn package_and_workflow_changes_select_their_own_gates() {
    let repo = Repo::new();
    let base = repo.commit();
    type Change<'a> = (&'a str, &'a str, &'a str, bool, &'a [&'a str]);
    let rows: &[Change<'_>] = &[
        ("description", "package.json", "{\"description\":\"scope fixture\"}\n", false, &[]),
        ("lockfile", "package-lock.json", "{\"lockfileVersion\":3}\n", false, &[]),
        ("verify", "package.json", "{\"scripts\":{\"verify:v3\":\"npm --prefix v3 run verify:ci\"}}\n", true, &["v3_architecture"]),
        ("shared", "package.json", "{\"scripts\":{\"verify:fallback-hardcode\":\"npm run verify:no-fallback-all\"}}\n", true, &[]),
        ("release", ".github/workflows/release.yml", "name: release\n", true, &["v3_architecture"]),
        ("gate", ".github/workflows/test.yml", "  - name: V3 gate\n    run: npm run verify:v3\n", true, &["v3_architecture"]),
        ("matrix", ".github/workflows/test.yml", "  - name: Installed V3 matrix\n    run: node v3/scripts/tests/v3-protocol-live-mock-matrix.mjs\n", true, &["v3_architecture", "v3_build"]),
        ("stack", ".github/workflows/test.yml", "  - name: V3 cargo test stack environment regression\n    run: npm --prefix v3 run --silent test:v3-cargo-test-stack-env-regression\n", true, &["v3_architecture", "v3_build"]),
        ("timeout", ".github/workflows/test.yml", "  timeout-minutes: 10\n", true, GATES),
    ];
    for &(id, path, content, v3, gates) in planned_cases(rows, |r| r.0) {
        repo.git(&["reset", "--hard", &base]);
        repo.write(path, content);
        repo.git(&["add", path]);
        let head = repo.commit();
        let scopes = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(scopes["v3"], v3.to_string(), "{id}: {content}");
        for gate in planned_cases(GATES, |gate| *gate) {
            assert_eq!(
                scopes[*gate],
                gates.contains(gate).to_string(),
                "{content}: {gate}"
            );
        }
    }
}

#[path = "scope/cargo.rs"]
mod cargo;
use cargo::cargo_workspace;

#[test]
fn cargo_scope_covers_leaf_dependents_shared_crates_and_pushes() {
    let workspace_phase =
        "--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle";
    let repo = Repo::new();
    cargo_workspace(&repo);
    let base = repo.commit();
    let rows = [
        ("cargo-cli", "routecodex-v3-cli", "host-only", true),
        ("cargo-lifecycle", "routecodex-v3-lifecycle", "host-only", true),
        (
            "cargo-hooks",
            "routecodex-v3-hooks",
            "-p routecodex-v3-admin -p routecodex-v3-hooks -p routecodex-v3-runtime -p routecodex-v3-server",
            true,
        ),
        (
            "cargo-sse",
            "routecodex-v3-sse",
            "-p routecodex-v3-admin -p routecodex-v3-protocols -p routecodex-v3-provider-responses -p routecodex-v3-runtime -p routecodex-v3-server -p routecodex-v3-sse -p routecodex-v3-target",
            false,
        ),
        (
            "cargo-compat",
            "provider-compat-core",
            "-p provider-compat-core -p routecodex-v3-admin -p routecodex-v3-protocols -p routecodex-v3-provider-responses -p routecodex-v3-runtime -p routecodex-v3-server -p routecodex-v3-target",
            false,
        ),
        (
            "cargo-protocols",
            "routecodex-v3-protocols",
            "-p routecodex-v3-admin -p routecodex-v3-protocols -p routecodex-v3-runtime -p routecodex-v3-server",
            false,
        ),
        ("cargo-server", "routecodex-v3-server", "-p routecodex-v3-server", false),
        (
            "cargo-admin",
            "routecodex-v3-admin",
            "-p routecodex-v3-admin -p routecodex-v3-server",
            false,
        ),
        (
            "cargo-runtime",
            "routecodex-v3-runtime",
            "-p routecodex-v3-admin -p routecodex-v3-runtime -p routecodex-v3-server",
            false,
        ),
    ];
    for &(id, name, expected, expected_host) in planned_cases(&rows, |r| r.0) {
        repo.git(&["reset", "--hard", &base]);
        let path = format!("v3/crates/{name}/src/lib.rs");
        repo.write(&path, "pub const FIXTURE: bool = true;\n");
        repo.git(&["add", &path]);
        let head = repo.commit();
        let push_scope = workflow_scope(&repo, &base, &head, "push");
        assert_eq!(push_scope["v3_test_args"], workspace_phase, "{id}");
        assert_eq!(push_scope["v3_test_run_host"], "true", "{id}");
        let pull_scope = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(pull_scope["v3_test_args"], expected, "{id}");
        assert_eq!(
            pull_scope["v3_test_run_host"],
            expected_host.to_string(),
            "{id}: host flag for {name}"
        );
    }
}

#[test]
fn mixed_requirement_and_cli_preserve_both_plans() {
    let repo = Repo::new();
    cargo_workspace(&repo);
    let base = repo.commit();
    let rows = [
        ("cli-only", None, "host-only"),
        (
            "cli-active-key",
            Some("routecodex-active-key-queue"),
            "-p routecodex-v3-runtime -p routecodex-v3-server",
        ),
        (
            "cli-health",
            Some("routecodex-port-local-provider-health"),
            "-p routecodex-v3-provider-responses",
        ),
        (
            "cli-restart",
            Some("routecodex-managed-restart-live-continuity"),
            "-p routecodex-v3-config",
        ),
    ];
    for &(id, requirement, expected) in planned_cases(&rows, |r| r.0) {
        let changes: Vec<_> = requirement
            .into_iter()
            .map(|key| {
                serde_json::json!({"result": {
                    "requirement_id": key, "version": 1, "status": "active", "text": "changed"
                }})
            })
            .collect();
        repo.write(
            ".appsdk/requirements.json",
            serde_json::json!({"changes": changes}).to_string(),
        );
        repo.write(
            "v3/crates/routecodex-v3-cli/src/change.rs",
            format!("// {id}\n"),
        );
        repo.git(&["add", ".appsdk", "v3"]);
        let head = repo.commit();
        let plan = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(plan["v3_test_run_host"], "true", "{id}");
        assert_eq!(plan["v3_test_args"], expected, "{id}");
        assert_eq!(plan["v3_requirement_scripts"], "none", "{id}");
    }
}

#[test]
fn deletions_select_scope_in_index_range_and_new_ref() {
    let rows = [(
        "cargo-server-delete",
        "v3/crates/routecodex-v3-server/src/old frame.rs",
        "-p routecodex-v3-server",
        "false",
    )];
    for &(id, path, expected_args, expected_host) in planned_cases(&rows, |r| r.0) {
        let repo = Repo::new();
        cargo_workspace(&repo);
        repo.write(path, "\n");
        repo.git(&["add", path]);
        let base = repo.commit();
        repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
        repo.git(&["rm", "-q", path]);
        let output = repo.path().join("staged-scope");
        let result = repo
            .command(VERIFIER)
            .env("ROUTECODEX_GATE_DIFF_MODE", "staged")
            .env("ROUTECODEX_GATE_SCOPE_ONLY", "1")
            .env("ROUTECODEX_GATE_SCOPE_OUTPUT", &output)
            .output()
            .unwrap();
        require(&result, true);
        assert!(
            combined(&result).contains(path),
            "{id}: expected {path}, got {}",
            combined(&result)
        );
        assert!(
            fs::read_to_string(output)
                .unwrap()
                .contains("v3_build=true"),
            "{id}: staged build"
        );
        let head = repo.commit();
        let scope = workflow_scope(&repo, &base, &head, "pull_request");
        assert_eq!(scope["v3_test_args"], expected_args, "{id}");
        assert_eq!(scope["v3_test_run_host"], expected_host, "{id}");
        assert_eq!(
            workflow_scope(&repo, NEW_REF, &head, "push")["v3_build"],
            "true",
            "{id}"
        );
        assert_eq!(
            workflow_scope(&repo, &base, &base, "push")["changed"],
            "false",
            "{id}"
        );
    }
}

#[test]
fn non_utf8_git_path_does_not_hide_a_scoped_change() {
    let repo = Repo::new();
    let base = repo.commit();
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    let valid_json = repo.write("source.json", b"{\"valid\":true}\n");
    let blob = repo.git(&["hash-object", "-w", "source.json"]);
    fs::remove_file(valid_json).unwrap();
    let mut index = repo
        .command("git")
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut name = format!("100644 {blob}\t").into_bytes();
    name.extend_from_slice(b"opaque-\xff.json\0");
    index.stdin.take().unwrap().write_all(&name).unwrap();
    assert!(index.wait().unwrap().success());
    repo.write("docs/design/normal.md", "valid\n");
    repo.git(&["add", "docs/design/normal.md"]);
    let staged = repo
        .command(VERIFIER)
        .env("ROUTECODEX_GATE_DIFF_MODE", "staged")
        .output()
        .unwrap();
    require(&staged, true);
    let head = repo.commit();
    let refs = [("range", base.as_str()), ("new-ref", NEW_REF)];
    for &(_, base) in planned_cases(&refs, |r| r.0) {
        assert_eq!(
            workflow_scope(&repo, base, &head, "pull_request")["v3_architecture"],
            "true"
        );
    }
}

#[test]
fn a_rename_preserves_existing_whitespace_but_rejects_new_whitespace() {
    let repo = Repo::new();
    repo.git(&["config", "diff.renames", "true"]);
    let old = "docs/design/original.md";
    let new = "renamed.md";
    let original = "Existing whitespace \n".to_owned() + &"Unchanged text\n".repeat(10);
    repo.write(old, &original);
    repo.git(&["add", old]);
    let base = repo.commit();
    repo.git(&["mv", old, new]);
    let run = || {
        repo.command(VERIFIER)
            .env("ROUTECODEX_GATE_DIFF_MODE", "staged")
            .output()
            .unwrap()
    };
    require(&run(), true);
    let head = repo.commit();
    assert_eq!(
        workflow_scope(&repo, &base, &head, "pull_request")["v3_architecture"],
        "true"
    );
    repo.write(new, original + "Added whitespace \n");
    repo.git(&["add", new]);
    let failure = run();
    require(&failure, false);
    assert!(combined(&failure).contains("trailing whitespace"));
}

#[test]
fn missing_ci_base_fails_and_keeps_scope_unpublished() {
    let repo = Repo::new();
    let output = repo.path().join("outputs");
    let result = repo
        .command(VERIFIER)
        .env("ROUTECODEX_GATE_SCOPE_OUTPUT", &output)
        .output()
        .unwrap();
    require(&result, false);
    assert!(combined(&result).contains("base/head is missing"));
    assert!(!output.exists());
}

#[test]
fn shell_and_json_syntax_are_checked_from_the_index() {
    let repo = Repo::new();
    let rows = [
        (
            "bash-array",
            "bash.sh",
            "#!/usr/bin/env bash\nitems=(alpha beta)\n",
            true,
        ),
        (
            "bash-incomplete",
            "bash.sh",
            "#!/bin/bash\nif true; then\n",
            false,
        ),
        ("shell", "shell.sh", "#!/bin/sh\necho ok\n", true),
        (
            "shell-incomplete",
            "shell.sh",
            "#!/bin/sh\nif true; then\n",
            false,
        ),
        ("json", "package.json", "{\"ok\":true}\n", true),
        ("json-invalid", "package.json", "{invalid}\n", false),
        ("module", "code.mjs", "export const test = 1;\n", true),
        ("module-invalid", "code.mjs", "export const = 1;\n", false),
    ];
    for &(id, name, content, expected) in planned_cases(&rows, |r| r.0) {
        let path = format!("check-{id}/{name}");
        repo.write(&path, content);
        repo.git(&["add", &path]);
        let result = repo
            .command(VERIFIER)
            .env("ROUTECODEX_GATE_DIFF_MODE", "staged")
            .output()
            .unwrap();
        require(&result, expected);
        repo.git(&["rm", "-f", &path]);
    }
}

#[test]
fn pr_canonical_verification_leaves_release_build_to_the_required_consumer() {
    let fixture = tempfile::tempdir().unwrap();
    fs::copy(
        format!("{SOURCE}/v3/scripts/verify-ci.mjs"),
        fixture.path().join("verify-ci.mjs"),
    )
    .unwrap();
    fs::write(
        fixture.path().join("_common.mjs"),
        "export async function run(command, arguments_) { console.log([command, ...arguments_].join(' ')); }\n",
    )
    .unwrap();
    fs::write(
        fixture.path().join("test.mjs"),
        "console.log('workspace tests');\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let result = std::process::Command::new("node")
            .current_dir(fixture.path())
            .arg("verify-ci.mjs")
            .args(args)
            .output()
            .unwrap();
        require(&result, true);
        combined(&result)
    };
    let local = run(&[]);
    let pull_request = run(&["--skip-release-build"]);
    assert!(local.contains("node scripts/build.mjs"));
    assert_eq!(
        pull_request,
        local.replace("node scripts/build.mjs\n", ""),
        "the pull request must retain every canonical stage except the duplicated build"
    );
    let workflow = fs::read_to_string(format!("{SOURCE}/.github/workflows/test.yml")).unwrap();
    assert!(step(
        &workflow,
        "V3 red-fixture regression suite (gate/release scope)"
    )
    .contains(
        "needs.scope.outputs.v3_red_fixtures == 'true' || needs.scope.outputs.full_ci == 'true'"
    ));
    let (_, required_job) = workflow.split_once("\n  test:\n").unwrap();
    let (condition, steps) = required_job.split_once("\n    steps:\n").unwrap();
    assert!(condition.contains("needs: scope"));
    assert!(condition.contains(
        "if: needs.scope.outputs.v3_build == 'true' || needs.scope.outputs.full_ci == 'true'"
    ));
    assert!(step(steps, "Build and install direct V3 CLI binary").contains("npm run install:v3"));
    let release = fs::read_to_string(format!("{SOURCE}/.github/workflows/release.yml")).unwrap();
    assert!(!step(&release, "Verify V3 canonical build domain").contains("--skip-release-build"));
}

#[test]
fn workflow_uses_one_scope_step_and_keeps_build_dependencies() {
    let workflow = fs::read_to_string(format!("{SOURCE}/.github/workflows/test.yml")).unwrap();
    assert!(workflow.contains("steps.changed.outputs.v3_test_args"));
    assert!(workflow.contains("steps.changed.outputs.v3_test_run_host"));
    assert_eq!(workflow.matches("ROUTECODEX_GATE_SCOPE_OUTPUT").count(), 1);
    assert!(
        step(&workflow, "Changed-path fast gate and scope classification")
            .contains("sh v3/ci/cargo.sh run --quiet --locked")
    );
    let canonical = fs::read_to_string(format!("{SOURCE}/v3/scripts/verify.mjs")).unwrap();
    assert_eq!(canonical.matches("label: 'architecture-ci'").count(), 1);
    assert!(!workflow
        .lines()
        .any(|line| line.trim() == "run: npm run verify:v3-architecture-ci"));
    let scoped_steps = [
        ("Fallback and internal policy hardcode gate", "v3"),
        ("V3 Responses session admission behavior", "v3_session"),
        ("V3 provider action gate", "v3_provider"),
        ("V3 5520 duplicate response tool identity", "v3_tool"),
        ("V3 debug side-channel contract", "v3_debug"),
        ("V3 route-classifier semantic gate", "v3_router"),
        ("Empirical public-entry verification", "v3_build"),
        ("V3 cargo test stack environment regression", "v3_build"),
    ];
    for (name, key) in planned_cases(&scoped_steps, |r| r.0) {
        assert!(
            step(&workflow, name).contains(&format!("needs.scope.outputs.{key} == 'true'")),
            "{name}"
        );
    }
    let required_steps = [
        "Build and install direct V3 CLI binary",
        "Run scoped tests after install",
        "Run host tests after install",
    ];
    for name in planned_cases(&required_steps, |name| *name) {
        assert!(!step(&workflow, name).contains("!cancelled()"), "{name}");
    }
    let scoped = step(&workflow, "Run scoped tests after install");
    assert!(scoped.contains("needs.scope.outputs.v3_test_args != ''"));
    assert!(scoped.contains("needs.scope.outputs.v3_test_args"));
    let host = step(&workflow, "Run host tests after install");
    assert!(host.contains(
        "needs.scope.outputs.v3_test_run_host == 'true' || needs.scope.outputs.full_ci == 'true'"
    ));
    assert!(host.contains("-p routecodex-v3-cli -p routecodex-v3-lifecycle"));
    assert!(
        step(&workflow, "V3 cargo test stack environment regression")
            .contains("test:v3-cargo-test-stack-env-regression")
    );
}

fn step<'a>(workflow: &'a str, name: &str) -> &'a str {
    workflow
        .split_once(&format!("      - name: {name}\n"))
        .unwrap()
        .1
        .split("\n      - ")
        .next()
        .unwrap()
}
