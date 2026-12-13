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
        r"^v3/crates/(?:routecodex-v3-(?:server|runtime|provider-responses|sse|cli)|provider-compat-core)/|v3-protocol-live-mock-matrix\.mjs$",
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

pub fn write_scope(
    mut output: impl Write,
    entries: &[Entry],
    diff: &Diff,
    pull_request: bool,
) -> Result<()> {
    let mut active = BTreeSet::new();
    let mut v3 = false;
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
            if (index < 2 || v3_path) && pattern.is_match(path) {
                active.insert(*gate);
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

    let (scoped_test_args, run_host) =
        scoped_cargo_test_args(entries, diff, pull_request && diff.is_pull_range())?;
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
    let test_args = scoped_test_args
        .as_deref()
        .unwrap_or("--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle");
    writeln!(output, "v3_test_args={test_args}").map_err(|e| e.to_string())?;
    writeln!(output, "v3_test_run_host={run_host}").map_err(|e| e.to_string())
}

mod cargo_impact;

fn scoped_cargo_test_args(
    entries: &[Entry],
    diff: &Diff,
    pull_request: bool,
) -> Result<(Option<String>, bool)> {
    if !pull_request {
        return Ok((None, true));
    }
    let mut changed = Vec::new();
    for entry in entries {
        let Ok(path) = entry.path.strip_prefix("v3") else {
            continue;
        };
        if path.starts_with("ci") {
            continue;
        }
        if !path.starts_with("crates") || path.parent() == Some(std::path::Path::new("crates")) {
            eprintln!(
                "[scope] Cargo workspace: shared input {}",
                entry.path.display()
            );
            return Ok((None, true));
        }
        if path.ends_with("Cargo.toml") {
            let Diff::Range { base, .. } = diff else {
                return Err("Cargo scope requires a pull request base".into());
            };
            if entry.deleted
                || crate::diff::output(
                    std::process::Command::new("git")
                        .args(["ls-tree", "--name-only", "-z", base, "--"])
                        .arg(&entry.path),
                )?
                .is_empty()
            {
                eprintln!(
                    "[scope] Cargo workspace: member added or removed {}",
                    entry.path.display()
                );
                return Ok((None, true));
            }
        }
        changed.push(path);
    }
    if changed.is_empty() {
        return Ok((None, false));
    }
    let metadata = cargo_impact::metadata()?;
    let affected = cargo_impact::affected(&metadata, &changed)?;
    let mut args = Vec::new();
    let mut run_host = false;
    for (name, reason) in affected {
        eprintln!("[scope] Cargo {name}: {reason}");
        if matches!(name, "routecodex-v3-cli" | "routecodex-v3-lifecycle") {
            run_host = true;
        } else {
            args.push(format!("-p {name}"));
        }
    }
    Ok((Some(args.join(" ")), run_host))
}
