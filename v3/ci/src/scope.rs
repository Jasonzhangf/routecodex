use std::collections::BTreeSet;
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;

use crate::diff::{Diff, Entry, Result};

const ARCHITECTURE_SCRIPTS: &[&str] = &[
    "architecture-wiki-lib",
    "audit-custom-payload-carrier-owner-queryability",
    "audit-function-map-canonical-builder-spread",
    "audit-resource-global-coverage",
    "custom-payload-carrier-owner-queryability-lib",
    "generate-mainline-chain-manifests",
    "mainline-call-map-lib",
    "render-architecture-wiki-html",
    "render-architecture-wiki-pages",
    "render-mainline-manifests",
    "render-mainline-mermaid",
    "v3-mainline-caller-flow-lib",
    "v3-provider-compat-module-boundary-lib",
    "v3-req04-tool-governance-review-lib",
    "verify-architecture-fallback-denylist",
    "verify-architecture-mainline-call-map",
    "verify-architecture-mainline-manifest-sync",
    "verify-architecture-wiki-html-sync",
    "verify-direct-semantic-classification-design",
    "verify-error-pipeline-contract",
    "verify-function-map-compile-gate",
    "verify-internal-error-numbering",
    "verify-internal-policy-hardcode",
    "verify-mainline-call-map-binding-state",
    "verify-no-fallback-diff",
    "verify-repository-filesystem-governance",
    "verify-runtime-lifecycle-pid-rebase",
    "verify-runtime-responses-provider-compat",
    "verify-server-function-map-boundary",
    "verify-sse-architecture-boundary",
    "verify-v3-provider-compat-module-boundary",
    "verify-v3-resource-map",
    "verify-v3-simplified-user-config",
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
        r"^docs/architecture/dagpipe/|^v3/crates/|dagpipe",
        r"dagpipe",
    ),
    (
        "v3_lifecycle_install",
        r"^v3/crates/routecodex-v3-(?:lifecycle|cli)/|prepare-v3-previous-release-fixture\.mjs$|install",
        r"lifecycle|install|previous-release",
    ),
    (
        "v3_protocol_matrix",
        concat!(
            r"^v3/(?:crates/(?:routecodex-v3-(?:server|runtime|protocols|provider-responses|sse|cli)|provider-compat-core)/",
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
    Regex::new(r"needs\.scope\.outputs\.v3_build\b|npm run (?:build:min|install:v3|fix:cli-shim)\b|v3/scripts/(?:tests/v3-protocol-live-mock-matrix|run-v3-cargo-test)\.mjs|test:v3-cargo-test-stack-env-regression\b").unwrap()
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

fn architecture_script(path: &str) -> bool {
    path.strip_prefix("scripts/architecture/")
        .and_then(|s| s.strip_suffix(".mjs"))
        .is_some_and(|s| ARCHITECTURE_SCRIPTS.contains(&s))
        || INSTALL_SCRIPTS.contains(&path)
        || matches!(path,
            "scripts/tests/repository-filesystem-governance-red-fixtures.mjs"
            | "tests/scripts/v3-cli-distribution.spec.mjs"
            | "tests/scripts/install-v3-cli-target-cleanup.spec.mjs"
            | ".agents/skills/rcc-dev-skills/references/96-v3-selected-provider-model-binding-sop.md"
            | "v3/scripts/architecture/run-declarative-gates.mjs"
            | "v3/scripts/architecture/declarative-gates.json")
        || ["scripts/run-v3-", "scripts/verify-v3-", "scripts/tests/v3-"]
            .iter().any(|prefix| path.starts_with(prefix))
}

const REQUIREMENTS: &str = ".appsdk/requirements.json";

#[cfg(test)]
#[test]
fn matrix_path_boundaries() {
    let (_, matcher, _) = GATES
        .iter()
        .find(|(name, _, _)| *name == "v3_protocol_matrix")
        .unwrap();
    for (id, path, expected) in [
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
            "v3/crates/routecodex-v3-protocols-extra/src/lib.rs",
            false,
        ),
    ] {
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
    for (id, changes, expected) in [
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
    ] {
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
        assert_eq!(rows, expected, "{id}");
    }
}

// A change may require both a feature-specific gate and the installed matrix.
type Binding = (&'static str, &'static str, &'static [&'static str]);
const MATRIX: Binding = (
    "v3.unified_operation_runner_design",
    "run:v3-protocol-live-mock-matrix",
    &["v3_protocol_matrix"],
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
            ),
            MATRIX,
        ],
    ),
    (
        &[
            "routecodex-port-local-provider-health",
            "routecodex-precool-observation-and-healthy-alternative",
        ],
        &[(
            "v3.provider_key_health_model_granularity",
            "test:v3-provider-health-contract",
            &["v3_provider", "v3_build"],
        )],
    ),
    (
        &["routecodex-active-key-queue"],
        &[(
            "v3.virtual_router_target_interpreter",
            "test:v3-active-key-selection",
            &["v3_router", "v3_build"],
        )],
    ),
    (
        &["routecodex-no-request-admission-wait"],
        &[(
            "v3.responses_session_inflight_admission",
            "test:v3-responses-session-admission",
            &["v3_session", "v3_provider"],
        )],
    ),
    (
        &["routecodex-managed-restart-live-continuity"],
        &[(
            "v3.managed_server_lifecycle",
            "test:v3-managed-server-lifecycle",
            &["v3_build", "v3_lifecycle_install"],
        )],
    ),
    (
        &["routecodex-no-implicit-fallback-bypass-payload-tunneling"],
        &[(
            "v3.hub_pipeline_static_skeleton",
            "verify:v3-stage-protocol-shapes",
            &[],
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
    for (id, feature, script, expected) in [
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
    ] {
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
        let Some(&(_, bindings)) = REQUIREMENT_GATES
            .iter()
            .find(|(ids, _)| ids.contains(&id.as_str()))
        else {
            unresolved.push(format!(
                "{id}: unresolved requirement, no feature/gate binding"
            ));
            continue;
        };
        active.insert("v3_architecture");
        eprintln!("[verify:scope] {id} -> v3_architecture");
        for &(feature, script, gates) in bindings {
            if let Err(error) = verify_binding(feature, script) {
                unresolved.push(format!("{id}: {error}"));
                continue;
            }
            eprintln!("[verify:scope] {id} -> {feature} -> {script} {gates:?}");
            active.extend(gates);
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
    let mut v3 = false;
    if let Some(entry) = entries
        .iter()
        .find(|e| e.path == std::path::Path::new(REQUIREMENTS))
    {
        requirement_scope(diff, entry, &mut active).map_err(|e| format!("{REQUIREMENTS}: {e}"))?;
    }
    for entry in entries {
        let path = entry.path.to_string_lossy();
        let path = path.as_ref();
        let architecture = architecture_script(path);
        let v3_path = path.starts_with("v3/")
            || architecture
            || matches!(
                path,
                "scripts/ci/repo-sanity.mjs" | "scripts/ci/mempalace-scan-artifact-audit.mjs"
            );
        v3 |= v3_path;
        for (index, (gate, pattern, _)) in GATES.iter().enumerate() {
            if (index < 2 || v3_path) && pattern.is_match(path) && active.insert(*gate) {
                eprintln!("[verify:scope] {path} -> {gate}");
            }
        }
        if architecture {
            active.insert("v3_architecture");
        }
        if INSTALL_SCRIPTS.contains(&path) {
            active.insert("v3_build");
        }

        if path == ".github/workflows/release.yml" {
            active.insert("v3_architecture");
        } else if path.starts_with(".github/workflows/") {
            let lines = diff.changed_lines(entry)?;
            if path != ".github/workflows/test.yml"
                || !lines.iter().any(|line| V3_MARKER.is_match(line))
            {
                active.extend(GATES.iter().map(|(name, _, _)| *name));
            } else {
                active.insert("v3_architecture");
                if lines.iter().any(|line| WORKFLOW_BUILD.is_match(line)) {
                    active.insert("v3_build");
                }
            }
        } else if matches!(path, "package.json" | "package-lock.json") {
            for line in diff.changed_lines(entry)? {
                if SHARED_V3_SCRIPTS
                    .iter()
                    .any(|name| line.contains(&format!("\"{name}\"")))
                {
                    v3 = true;
                }
                if V3_MARKER.is_match(&line) {
                    v3 = true;
                    let line = line.to_ascii_lowercase();
                    let mut matched = false;
                    for (gate, _, pattern) in GATES.iter() {
                        if pattern.is_match(&line) {
                            active.insert(*gate);
                            matched = true;
                        }
                    }
                    if !matched {
                        active.insert("v3_architecture");
                    }
                }
            }
        }
    }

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
    let (scoped_test_args, run_host) =
        scoped_cargo_test_args(entries, pull_request && diff.is_pull_range());
    let test_args = scoped_test_args
        .as_deref()
        .unwrap_or("--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle");
    writeln!(output, "v3_test_args={test_args}").map_err(|e| e.to_string())?;
    writeln!(output, "v3_test_run_host={run_host}").map_err(|e| e.to_string())
}

const CRATE_DEPS: &[(&str, &[&str])] = &[
    ("provider-compat-core", &[]),
    ("routecodex-v3-agent-memory", &[]),
    ("routecodex-v3-hooks", &[]),
    ("routecodex-v3-oauth", &[]),
    ("routecodex-v3-route-classifier", &[]),
    ("routecodex-v3-sse", &[]),
    ("routecodex-v3-config", &["routecodex-v3-oauth"]),
    ("routecodex-v3-config-mgmt", &["routecodex-v3-config"]),
    ("routecodex-v3-debug", &["routecodex-v3-config"]),
    ("routecodex-v3-error", &["routecodex-v3-debug"]),
    (
        "routecodex-v3-virtual-router",
        &["routecodex-v3-route-classifier", "routecodex-v3-config"],
    ),
    (
        "routecodex-v3-provider-responses",
        &[
            "routecodex-v3-config",
            "routecodex-v3-error",
            "routecodex-v3-oauth",
            "routecodex-v3-sse",
        ],
    ),
    (
        "routecodex-v3-target",
        &[
            "routecodex-v3-config",
            "routecodex-v3-provider-responses",
            "routecodex-v3-virtual-router",
        ],
    ),
    (
        "routecodex-v3-runtime",
        &[
            "routecodex-v3-route-classifier",
            "routecodex-v3-config",
            "routecodex-v3-debug",
            "routecodex-v3-agent-memory",
            "routecodex-v3-error",
            "routecodex-v3-hooks",
            "routecodex-v3-provider-responses",
            "routecodex-v3-target",
            "routecodex-v3-virtual-router",
            "routecodex-v3-sse",
            "routecodex-v3-oauth",
        ],
    ),
    (
        "routecodex-v3-admin",
        &[
            "routecodex-v3-config",
            "routecodex-v3-config-mgmt",
            "routecodex-v3-debug",
            "routecodex-v3-provider-responses",
            "routecodex-v3-runtime",
        ],
    ),
    (
        "routecodex-v3-server",
        &[
            "routecodex-v3-config",
            "routecodex-v3-admin",
            "routecodex-v3-debug",
            "routecodex-v3-error",
            "routecodex-v3-runtime",
            "routecodex-v3-target",
            "routecodex-v3-sse",
            "routecodex-v3-provider-responses",
        ],
    ),
    (
        "routecodex-v3-lifecycle",
        &[
            "routecodex-v3-config",
            "routecodex-v3-server",
            "routecodex-v3-runtime",
            "routecodex-v3-provider-responses",
            "routecodex-v3-hooks",
        ],
    ),
    (
        "routecodex-v3-cli",
        &[
            "routecodex-v3-config",
            "routecodex-v3-config-mgmt",
            "routecodex-v3-lifecycle",
            "routecodex-v3-server",
            "provider-compat-core",
            "routecodex-v3-debug",
            "routecodex-v3-runtime",
        ],
    ),
];

fn expand_reverse_deps(seed: &BTreeSet<String>) -> BTreeSet<String> {
    let mut affected = seed.clone();
    loop {
        let mut added = false;
        for (crate_name, deps) in CRATE_DEPS {
            if !affected.contains(*crate_name) && deps.iter().any(|dep| affected.contains(*dep)) {
                affected.insert((*crate_name).to_string());
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    affected
}

fn scoped_cargo_test_args(entries: &[Entry], pull_request: bool) -> (Option<String>, bool) {
    if !pull_request {
        return (None, true);
    }
    let mut seed_crates = BTreeSet::new();
    for entry in entries {
        let path = entry.path.to_string_lossy();
        let Some(path) = path.strip_prefix("v3/") else {
            continue;
        };
        if path.starts_with("ci/") {
            continue;
        }
        match path
            .strip_prefix("crates/")
            .and_then(|path| path.split_once('/'))
            .map(|(name, _)| name)
        {
            Some(name) if CRATE_DEPS.iter().any(|(known, _)| *known == name) => {
                seed_crates.insert(name.to_string());
            }
            _ => return (None, true),
        }
    }
    if seed_crates.is_empty() {
        return (None, false);
    }
    let affected = expand_reverse_deps(&seed_crates);
    let run_host =
        affected.contains("routecodex-v3-cli") || affected.contains("routecodex-v3-lifecycle");
    let lib_crates: Vec<String> = affected
        .iter()
        .filter(|name| *name != "routecodex-v3-cli" && *name != "routecodex-v3-lifecycle")
        .map(|name| format!("-p {name}"))
        .collect();
    (Some(lib_crates.join(" ")), run_host)
}
