use std::collections::BTreeSet;
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;
use table_engine::{decide, find_rule, Mode};

use crate::diff::{Diff, Entry, Result};

const ARCHITECTURE_SCRIPTS: &[&str] = &[
    "architecture-wiki-lib",
    "audit-resource-global-coverage",
    "generate-mainline-chain-manifests",
    "mainline-call-map-lib",
    "render-architecture-wiki-html",
    "render-architecture-wiki-pages",
    "render-mainline-manifests",
    "render-mainline-mermaid",
    "v3-mainline-caller-flow-lib",
    "v3-req04-tool-governance-review-lib",
    "verify-architecture-fallback-denylist",
    "verify-architecture-mainline-call-map",
    "verify-architecture-mainline-manifest-sync",
    "verify-architecture-wiki-html-sync",
    "verify-function-map-compile-gate",
    "verify-internal-policy-hardcode",
    "verify-mainline-call-map-binding-state",
    "verify-no-fallback-diff",
    "verify-repository-filesystem-governance",
    "verify-v3-resource-map",
    "wiki-html-lib",
];

const INSTALL_SCRIPTS: &[&str] = &[
    "scripts/install-v3-cli.mjs",
    "scripts/ensure-cli-command-shim.mjs",
    "scripts/ensure-cli-executable.mjs",
    "scripts/install-global.sh",
    "scripts/install-release.sh",
];

const SHARED_V3_SCRIPTS: &[&str] = &[
    "verify:fallback-hardcode",
    "verify:no-fallback-all",
    "verify:architecture-fallback-denylist",
    "verify:internal-policy-hardcode",
];

const FINE_GATES: &[(&str, &str, &str)] = &[
    (
        "v3_architecture",
        r"^docs/(?:architecture|design|goals|schemas)/|^v3/scripts/verify-ci\.mjs$",
        r#"architecture|verify:local|verify:ci|verify:v3(?:"|:)"#,
    ),
    (
        "v3_build",
        r"^v3/(?:crates/|Cargo\.(?:toml|lock)$|package(?:-lock)?\.json$|scripts/(?:run-v3-cargo-test|tests/v3-cargo-test-stack-env-regression)\.mjs$)",
        r"build|install|pack|compile",
    ),
    (
        "v3_provider",
        r"(?:^|[/_-])provider(?:[/_-]|$)",
        r"provider|action|health",
    ),
    (
        "v3_session",
        r"(?:^|[/_-])session(?:[/_-]|$)|continuation",
        r"session|continuation",
    ),
    ("v3_debug", r"(?:^|[/_-])debug(?:[/_-]|$)", r"debug"),
    (
        "v3_router",
        r"(?:^|[/_-])router(?:[/_-]|$)|route-classifier",
        r"router|route-classifier|classifier",
    ),
    ("v3_tool", r"(?:^|[/_-])tool(?:[/_-]|$)", r"tool"),
    (
        "v3_rust",
        r"^v3/(?:crates/|Cargo\.(?:toml|lock)$)",
        r"rust|cargo|clippy",
    ),
    (
        "v3_dagpipe",
        r"^docs/architecture/(?:dagpipe|dags)/|dagpipe",
        r"dagpipe",
    ),
    (
        "v3_lifecycle_install",
        r"^v3/crates/routecodex-v3-(?:lifecycle|cli)/|install",
        r"lifecycle|install|previous-release",
    ),
    (
        "v3_protocol_matrix",
        concat!(
            r"^v3/(?:crates/(?:routecodex-v3-(?:server|runtime|protocol-ir|provider-responses|sse|cli)|provider-compat-core)/",
            r"|scripts/tests/protocol-live-mock/.+\.mjs$",
            r"|fixtures/protocol-live-mock-matrix/(?:manifest|case\.schema|cases/[^/]+)\.json$)",
            r"|v3-protocol-live-mock-matrix\.mjs$",
        ),
        r"protocol-live-mock-matrix|protocol_matrix",
    ),
    (
        "v3_red_fixtures",
        r"verify-red\.mjs$|red-fixtures\.mjs$",
        r"verify:red|red-fixtures",
    ),
];

static V3_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bV3\b|(?:^|[\s"'`/:])v3(?:[-_/.:]|[\s"'`]|$)"#).unwrap());

static WORKFLOW_BUILD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"needs\.scope\.outputs\.v3_build\b|npm run (?:build:min|install:v3|fix:cli-shim|verify:empirical)\b|v3/scripts/(?:tests/v3-protocol-live-mock-matrix|run-v3-cargo-test)\.mjs|test:v3-cargo-test-stack-env-regression\b").unwrap()
});

static GATES: LazyLock<Vec<(&str, Regex, Regex)>> = LazyLock::new(|| {
    FINE_GATES
        .iter()
        .map(|&(name, path, script)| {
            (
                name,
                Regex::new(&format!("(?i){path}")).unwrap(),
                Regex::new(script).unwrap(),
            )
        })
        .collect()
});

// Paths outside v3 can enable architecture and installation gates.
fn architecture_script(path: &str) -> Result<Option<&'static [&'static str]>> {
    const VERIFY: &[&str] = &["v3_architecture"];
    const INSTALL: &[&str] = &["v3_architecture", "v3_build"];
    const EXACT: &[&str] = &[
        "scripts/tests/repository-filesystem-governance-red-fixtures.mjs",
        "tests/scripts/v3-cli-distribution.spec.mjs",
        "tests/scripts/install-v3-cli-target-cleanup.spec.mjs",
        ".agents/skills/rcc-dev-skills/references/96-v3-selected-provider-model-binding-sop.md",
    ];
    let name = path
        .strip_prefix("scripts/architecture/")
        .and_then(|s| s.strip_suffix(".mjs"));
    let rules = [
        (
            find_rule(INSTALL_SCRIPTS, |p| *p == path)?.is_some()
                || path.starts_with(".agents/skills/verify-routecodex/"),
            Some(INSTALL),
        ),
        (
            find_rule(ARCHITECTURE_SCRIPTS, |p| Some(*p) == name)?.is_some(),
            Some(VERIFY),
        ),
        (find_rule(EXACT, |p| *p == path)?.is_some(), Some(VERIFY)),
        (path.starts_with("scripts/run-v3-"), Some(VERIFY)),
        (path.starts_with("scripts/verify-v3-"), Some(VERIFY)),
        (path.starts_with("scripts/tests/v3-"), Some(VERIFY)),
        (true, None),
    ];
    Ok(decide(&rules, Mode::Ordered, |row| row.0, |row| Ok(row.1))?[0])
}

const REQUIREMENTS: &str = ".appsdk/requirements.json";

#[cfg(test)]
#[test]
fn matrix_path_boundaries() {
    let (_, matcher, _) = find_rule(&GATES, |(name, _, _)| *name == "v3_protocol_matrix")
        .unwrap()
        .unwrap();
    let rows = [
        (
            "matrix-helper",
            "v3/scripts/tests/protocol-live-mock/report-model.mjs",
            true,
        ),
        (
            "matrix-schema",
            "v3/fixtures/protocol-live-mock-matrix/case.schema.json",
            true,
        ),
        (
            "matrix-adjacent",
            "v3/scripts/tests/protocol-live-mock-extra/report.mjs",
            false,
        ),
        (
            "matrix-case-backup",
            "v3/fixtures/protocol-live-mock-matrix/cases/c.json.bak",
            false,
        ),
        (
            "matrix-other-crate",
            "v3/crates/routecodex-v3-protocol-ir-extra/src/lib.rs",
            false,
        ),
    ];
    for &(id, path, expected) in crate::cases::planned_cases(&rows, |r| r.0) {
        assert_eq!(matcher.is_match(path), expected, "{id}: {path}");
    }
}

fn effective_requirements(bytes: &[u8]) -> Result<std::collections::BTreeMap<String, String>> {
    let data: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let changes = data["changes"].as_array().ok_or("missing changes array")?;
    let mut latest = std::collections::BTreeMap::new();
    for (index, change) in changes.iter().enumerate() {
        let result = &change["result"];
        let id = result["requirement_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("changes[{index}] missing result.requirement_id"))?;
        let version = result["version"]
            .as_u64()
            .ok_or_else(|| format!("{id}: invalid version"))?;
        let text = match result["status"].as_str() {
            Some("active") => Some(
                result["text"]
                    .as_str()
                    .ok_or_else(|| format!("{id}: missing active text"))?,
            ),
            Some("revoked") => None,
            _ => return Err(format!("{id}: unknown requirement status")),
        };
        match latest.get(id) {
            Some((v, _)) if *v > version => continue,
            Some((v, other)) if *v == version && *other != text => {
                return Err(format!("{id}: conflicting results at version {version}"));
            }
            _ => {
                latest.insert(id, (version, text));
            }
        }
    }
    Ok(latest
        .into_iter()
        .filter_map(|(id, (_, text))| text.map(|s| (id.to_owned(), s.to_owned())))
        .collect())
}

#[cfg(test)]
#[test]
fn effective_requirement_versions() {
    use serde_json::json;
    let first = json!({"result":{"requirement_id":"a","version":1,"status":"active","text":"old"}});
    let second =
        json!({"result":{"requirement_id":"a","version":2,"status":"active","text":"new"}});
    let revoked = json!({"result":{"requirement_id":"a","version":3,"status":"revoked"}});
    let other =
        json!({"result":{"requirement_id":"b","version":1,"status":"active","text":"other"}});
    let mut conflict = second.clone();
    conflict["result"]["text"] = json!("conflict");
    let cases = [
        (
            "effective-highest",
            vec![&second, &first],
            Ok(vec![("a", "new")]),
        ),
        (
            "effective-revoke-one",
            vec![&revoked, &other, &second],
            Ok(vec![("b", "other")]),
        ),
        (
            "effective-conflict",
            vec![&second, &conflict],
            Err("a: conflicting results at version 2"),
        ),
    ];
    for (id, changes, expected) in crate::cases::planned_cases(&cases, |r| r.0) {
        let data = json!({"changes":changes}).to_string();
        let actual = effective_requirements(data.as_bytes());
        let rows = actual
            .as_ref()
            .map(|map| {
                map.iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect::<Vec<_>>()
            })
            .map_err(String::as_str);
        assert_eq!(&rows, expected, "{id}");
    }
}

// A dedicated step, a named script, or tests in the scoped Cargo run.
enum Execution {
    Dedicated,
    Script,
    Packages(&'static [&'static str]),
}
type Binding = (
    &'static str,
    &'static str,
    &'static [&'static str],
    Execution,
);
const MATRIX: Binding = (
    "v3.unified_operation_runner_design",
    "run:v3-protocol-live-mock-matrix",
    &["v3_protocol_matrix"],
    Execution::Dedicated,
);
const REQUIREMENT_GATES: &[(&[&str], &[Binding])] = &[
    (
        &[
            "routecodex-governance-unification",
            "routecodex-governance-scope-authorization",
        ],
        &[], // Repository governance only. All effective changes select architecture.
    ),
    (
        &[
            "routecodex-client-provider-error-decoupling",
            "routecodex-provider-health-subsystem-removed",
            "routecodex-sse-committed-terminal-frame",
            "routecodex-last-provider-failure-terminal-policy",
            "routecodex-post-filter-attempt-deliverability",
            "routecodex-explicit-blank-assistant-final-recovery",
            "routecodex-invisible-assistant-final-recovery",
            "routecodex-v3-chat-process-bounded-refill",
        ],
        &[
            (
                "v3.provider_response_error_policy_closeout",
                "test:v3-provider-action-gate",
                &["v3_provider"],
                Execution::Dedicated,
            ),
            MATRIX,
        ],
    ),
    (
        &["routecodex-protocol-compatibility-normalization"],
        &[
            (
                "v3.protocol_conversion_field_parity",
                "test:v3-protocol-conversion-field-parity",
                &["v3_rust"],
                Execution::Script,
            ),
            MATRIX,
        ],
    ),
    (
        &[
            "routecodex-standard-minimax-tool-markup-harvest",
            "routecodex-unprefixed-invoke-tool-harvest",
            "routecodex-v3-no-rcc-servertool",
        ],
        &[
            (
                "v3.hub_relay_runtime_closeout",
                "test:v3-5520-duplicate-tool-identity",
                &["v3_tool"],
                Execution::Dedicated,
            ),
            MATRIX,
        ],
    ),
    (
        &[
            "routecodex-port-local-provider-health",
            "routecodex-precool-observation-and-healthy-alternative",
            // Narrowing limitation on the clause above: a transport or empty
            // response failure charges provider health only with a usable
            // successor and real upstream interruption evidence.
            "routecodex-upstream-origin-gated-provider-health",
        ],
        &[(
            "v3.provider_key_health_model_granularity",
            "test:v3-provider-health-contract",
            &["v3_provider", "v3_build"],
            Execution::Packages(&["routecodex-v3-provider-responses"]),
        )],
    ),
    (
        &["routecodex-active-key-queue"],
        &[(
            "v3.virtual_router_target_interpreter",
            "test:v3-active-key-selection",
            &["v3_router", "v3_build"],
            Execution::Packages(&["routecodex-v3-runtime", "routecodex-v3-server"]),
        )],
    ),
    (
        &["routecodex-no-request-admission-wait"],
        &[(
            "v3.responses_session_inflight_admission",
            "test:v3-responses-session-admission",
            &["v3_session", "v3_provider"],
            Execution::Dedicated,
        )],
    ),
    (
        &["routecodex-managed-restart-live-continuity"],
        &[(
            "v3.managed_server_lifecycle",
            "test:v3-managed-server-lifecycle",
            &["v3_build", "v3_lifecycle_install"],
            Execution::Packages(&["routecodex-v3-config"]),
        )],
    ),
    (
        &["routecodex-v3-unified-protocol-ir"],
        &[(
            "v3.unified_protocol_ir",
            "verify:v3-architecture-ci",
            &["v3_architecture"],
            Execution::Dedicated,
        )],
    ),
    (
        &["routecodex-no-implicit-fallback-bypass-payload-tunneling"],
        &[(
            "v3.hub_pipeline_static_skeleton",
            "verify:v3-stage-protocol-shapes",
            &[],
            Execution::Script,
        )],
    ),
];

// Scope runs before npm ci. Match only the maps' canonical top-level feature
// and required_gates rows. Other spellings need an explicit binding update.
fn verify_binding(feature: &str, script: &str) -> Result<()> {
    let marker = format!("- feature_id: {feature}");
    let functions = include_str!("../../../docs/architecture/v3-function-map.yml");
    let verification = include_str!("../../../docs/architecture/v3-verification-map.yml");
    if !functions.lines().any(|line| line == marker) {
        return Err(format!("missing function binding {feature}"));
    }
    let command = format!("  - npm run {script}");
    let bound = verification
        .lines()
        .skip_while(|line| *line != marker)
        .skip(1)
        .take_while(|line| !line.starts_with("- feature_id:"))
        .skip_while(|line| *line != "  required_gates:")
        .skip(1)
        .take_while(|line| {
            line.is_empty() || line.starts_with("  - ") || line.trim_start().starts_with('#')
        })
        .any(|line| line == command);
    if !bound {
        return Err(format!(
            "missing verification binding {feature} -> {script}"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn requirement_binding_boundaries() {
    let rows = [
        (
            "binding-missing-owner",
            "v3.unbound",
            "test:v3-provider-action-gate",
            "missing function binding",
        ),
        (
            "binding-wrong-owner",
            "v3.protocol_tables",
            "test:v3-provider-action-gate",
            "missing verification binding",
        ),
    ];
    for &(id, feature, script, expected) in crate::cases::planned_cases(&rows, |r| r.0) {
        let error = verify_binding(feature, script).expect_err(id);
        assert!(
            error.contains(expected),
            "{id}: expected {expected}, got {error}"
        );
    }
}

fn requirement_scope(
    diff: &Diff,
    entry: &Entry,
    active: &mut BTreeSet<&'static str>,
    scripts: &mut BTreeSet<&'static str>,
    packages: &mut BTreeSet<String>,
) -> Result<()> {
    use crate::diff::output;
    use std::process::Command;

    let base = match diff {
        Diff::Range { base, .. } => Some(base.as_str()),
        Diff::Staged => Some("HEAD"),
        Diff::NewRef { .. } => None,
        Diff::Working => return Err("requirements scope needs an explicit base".into()),
    };
    let at_revision = |revision: &str| {
        if output(Command::new("git").args(["ls-tree", revision, "--", REQUIREMENTS]))?.is_empty() {
            return Ok(std::collections::BTreeMap::new());
        }
        effective_requirements(&output(
            Command::new("git").args(["show", &format!("{revision}:{REQUIREMENTS}")]),
        )?)
    };
    let before = base.map(at_revision).transpose()?.unwrap_or_default();
    let after = match diff {
        Diff::NewRef { head, .. } => at_revision(head)?,
        _ if entry.deleted => std::collections::BTreeMap::new(),
        _ => effective_requirements(&diff.content(entry)?)?,
    };
    let changed: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|id| before.get(*id) != after.get(*id))
        .collect();
    if changed.is_empty() {
        eprintln!("[verify:scope] {REQUIREMENTS}: no effective requirement changes");
    }
    let mut unresolved = Vec::new();
    for id in changed {
        let Some(&(_, bindings)) =
            find_rule(REQUIREMENT_GATES, |(ids, _)| ids.contains(&id.as_str()))
                .map_err(|error| format!("{id}: {error}"))?
        else {
            unresolved.push(format!(
                "{id}: unresolved requirement, no feature/gate binding"
            ));
            continue;
        };
        active.insert("v3_architecture");
        eprintln!("[verify:scope] {id} -> v3_architecture");
        for &(feature, script, gates, ref execution) in bindings {
            if let Err(error) = verify_binding(feature, script) {
                unresolved.push(format!("{id}: {error}"));
                continue;
            }
            eprintln!("[verify:scope] {id} -> {feature} -> {script} {gates:?}");
            active.extend(gates);
            match execution {
                Execution::Dedicated => (),
                Execution::Script => {
                    scripts.insert(script);
                }
                Execution::Packages(names) => {
                    packages.extend(names.iter().map(|name| format!("-p {name}")))
                }
            }
        }
    }
    if unresolved.is_empty() {
        Ok(())
    } else {
        Err(unresolved.join("\n"))
    }
}

pub fn write_scope(
    mut output: impl Write,
    entries: &[Entry],
    diff: &Diff,
    pull_request: bool,
) -> Result<()> {
    let mut active = BTreeSet::new();
    let mut scripts = BTreeSet::new();
    let mut packages = BTreeSet::new();
    let mut v3 = false;
    if let Some(entry) = entries
        .iter()
        .find(|e| e.path == std::path::Path::new(REQUIREMENTS))
    {
        requirement_scope(diff, entry, &mut active, &mut scripts, &mut packages)
            .map_err(|e| format!("{REQUIREMENTS}: {e}"))?;
    }
    #[derive(Clone, Copy)]
    enum Action {
        RecordPath(bool),
        Gate(&'static str),
        Workflow,
        Package,
    }
    use Action::*;
    for entry in entries {
        let path = entry.path.to_string_lossy();
        let path = path.as_ref();
        let architecture = architecture_script(path)?;
        let v3_path = path.starts_with("v3/")
            || architecture.is_some()
            || matches!(
                path,
                "scripts/ci/repo-sanity.mjs" | "scripts/ci/mempalace-scan-artifact-audit.mjs"
            );
        let release = path == ".github/workflows/release.yml";
        let mut rules = vec![
            (true, RecordPath(v3_path)),
            (release, Gate("v3_architecture")),
            (!release && path.starts_with(".github/workflows/"), Workflow),
            (
                matches!(path, "package.json" | "package-lock.json"),
                Package,
            ),
        ];
        rules.extend(GATES.iter().map(|&(gate, ref pattern, _)| {
            let global = matches!(gate, "v3_architecture" | "v3_build");
            ((global || v3_path) && pattern.is_match(path), Gate(gate))
        }));
        if let Some(gates) = architecture {
            active.extend(gates);
        }
        for action in decide(&rules, Mode::All, |r| r.0, |r| Ok(r.1))? {
            match action {
                RecordPath(value) => v3 |= value,
                Gate(gate) => {
                    if active.insert(gate) {
                        eprintln!("[verify:scope] {path} -> {gate}");
                    }
                }
                Workflow => {
                    let lines = diff.changed_lines(entry)?;
                    let test = path == ".github/workflows/test.yml";
                    let marker = lines.iter().any(|line| V3_MARKER.is_match(line));
                    let build = lines.iter().any(|line| WORKFLOW_BUILD.is_match(line));
                    let plans = [
                        (test && marker && build, vec!["v3_architecture", "v3_build"]),
                        (test && marker, vec!["v3_architecture"]),
                        (true, GATES.iter().map(|r| r.0).collect()),
                    ];
                    active.extend(
                        decide(&plans, Mode::Ordered, |r| r.0, |r| Ok(r.1.clone()))?
                            .into_iter()
                            .flatten(),
                    );
                }
                Package => {
                    for line in diff.changed_lines(entry)? {
                        let marker = V3_MARKER.is_match(&line);
                        let lower = line.to_ascii_lowercase();
                        let mut rules = vec![(true, RecordPath(marker))];
                        rules.extend(
                            SHARED_V3_SCRIPTS.iter().map(|name| {
                                (line.contains(&format!("\"{name}\"")), RecordPath(true))
                            }),
                        );
                        rules.extend(GATES.iter().map(|(gate, _, pattern)| {
                            (marker && pattern.is_match(&lower), Gate(gate))
                        }));
                        let plan = decide(&rules, Mode::All, |r| r.0, |r| Ok(r.1))?;
                        let mut has_specific_gate = false;
                        for action in plan {
                            match action {
                                RecordPath(value) => v3 |= value,
                                Gate(gate) => {
                                    has_specific_gate = true;
                                    active.insert(gate);
                                }
                                _ => return Err("unexpected package action".into()),
                            }
                        }
                        let general = [(true, false, "v3_architecture")];
                        if let Some(&(_, _, gate)) =
                            find_rule(&general, |r| (r.0, r.1) == (marker, has_specific_gate))?
                        {
                            active.insert(gate);
                        }
                    }
                }
            }
        }
    }

    let (test_args, run_host) = scoped_cargo_test_args(entries, diff, pull_request, packages)?;
    let values = [
        ("changed", !entries.is_empty()),
        ("v3", v3 || !active.is_empty()),
    ];
    for (key, value) in values.into_iter().chain(
        GATES
            .iter()
            .map(|(name, _, _)| (*name, active.contains(name))),
    ) {
        writeln!(output, "{key}={value}").map_err(|e| e.to_string())?;
    }
    writeln!(output, "v3_test_args={test_args}").map_err(|e| e.to_string())?;
    writeln!(output, "v3_test_run_host={run_host}").map_err(|e| e.to_string())?;
    let value = if scripts.is_empty() {
        "none".to_owned()
    } else {
        scripts.into_iter().collect::<Vec<_>>().join(" ")
    };
    writeln!(output, "v3_requirement_scripts={value}").map_err(|e| e.to_string())?;
    Ok(())
}

mod cargo_impact;

fn scoped_cargo_test_args(
    entries: &[Entry],
    diff: &Diff,
    pull_request: bool,
    mut args: BTreeSet<String>,
) -> Result<(String, bool)> {
    const WORKSPACE: &str =
        "--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle";
    #[derive(Clone, Copy)]
    enum Input {
        Skip,
        Workspace,
        InspectManifest,
        Member,
    }
    use Input::*;
    let event = [
        (pull_request && diff.is_pull_range(), Member),
        (true, Workspace),
    ];
    if let Workspace = decide(&event, Mode::Ordered, |r| r.0, |r| Ok(r.1))?[0] {
        return Ok((WORKSPACE.into(), true));
    }
    let mut changed = Vec::new();
    for entry in entries {
        let path = &entry.path;
        let paths = [
            (!path.starts_with("v3") || path.starts_with("v3/ci"), Skip),
            (!path.starts_with("v3/crates"), Workspace),
            (
                path.parent() == Some(std::path::Path::new("v3/crates")),
                Workspace,
            ),
            (path.ends_with("Cargo.toml"), InspectManifest),
            (true, Member),
        ];
        match decide(&paths, Mode::Ordered, |r| r.0, |r| Ok(r.1))?[0] {
            Skip => continue,
            Workspace => {
                eprintln!(
                    "[scope] Cargo workspace: shared input {}",
                    entry.path.display()
                );
                return Ok((WORKSPACE.into(), true));
            }
            InspectManifest => {
                let Diff::Range { base, .. } = diff else {
                    return Err("Cargo scope requires a pull request base".into());
                };
                let absent = entry.deleted
                    || crate::diff::output(
                        std::process::Command::new("git")
                            .args(["ls-tree", "--name-only", "-z", base, "--"])
                            .arg(&entry.path),
                    )?
                    .is_empty();
                let membership = [(true, Workspace), (false, Member)];
                if let Workspace =
                    decide(&membership, Mode::Unique, |r| r.0 == absent, |r| Ok(r.1))?[0]
                {
                    eprintln!(
                        "[scope] Cargo workspace: member added or removed {}",
                        entry.path.display()
                    );
                    return Ok((WORKSPACE.into(), true));
                }
            }
            Member => (),
        }
        changed.push(path.strip_prefix("v3").map_err(|e| e.to_string())?);
    }
    let empty = [(true, WORKSPACE, false)];
    if let Some(&(_, args, host)) = find_rule(&empty, |r| r.0 == changed.is_empty())? {
        return Ok((args.into(), host));
    }
    let metadata = cargo_impact::metadata()?;
    let affected = cargo_impact::affected(&metadata, &changed)?;
    let mut run_host = args.contains("-p routecodex-v3-config");
    for (name, reason) in affected {
        eprintln!("[scope] Cargo {name}: {reason}");
        #[derive(Clone, Copy)]
        enum Target {
            HostDirect,
            SkipTransitive,
            HostTriggerPackage,
            Package,
        }
        let direct = reason == "changed" || reason.starts_with("compile-time input");
        let host_crate = matches!(name, "routecodex-v3-cli" | "routecodex-v3-lifecycle");
        let leaf_shell = matches!(name, "routecodex-v3-server" | "routecodex-v3-admin");
        let host_dep = matches!(name, "routecodex-v3-hooks" | "routecodex-v3-config");
        let targets = [
            (host_crate && direct, Target::HostDirect),
            (
                host_crate || (!direct && leaf_shell),
                Target::SkipTransitive,
            ),
            (host_dep && direct, Target::HostTriggerPackage),
            (true, Target::Package),
        ];
        match decide(&targets, Mode::Ordered, |r| r.0, |r| Ok(r.1))?[0] {
            Target::HostDirect => run_host = true,
            Target::SkipTransitive => (),
            Target::HostTriggerPackage => {
                run_host = true;
                args.insert(format!("-p {name}"));
            }
            Target::Package => {
                args.insert(format!("-p {name}"));
            }
        }
    }
    let packages = args.into_iter().collect::<Vec<_>>().join(" ");
    let outputs = [
        (packages.is_empty() && run_host, "host-only"),
        (true, packages.as_str()),
    ];
    let plan = decide(&outputs, Mode::Ordered, |r| r.0, |r| Ok(r.1))?;
    Ok((plan[0].to_owned(), run_host))
}
