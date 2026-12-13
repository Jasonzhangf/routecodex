#[path = "../src/cases.rs"]
mod cases;
mod support;

use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;

use support::{combined, require, Repo, NEW_REF, SOURCE, VERIFIER};

const GOOD: &str = "{\"ok\":true}\n";
const BAD: &str = "{unparseable}\n";

fn executable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn install_hooks(repo: &Repo) {
    for hook in ["pre-commit", "pre-push"] {
        let path = format!(".githooks/{hook}");
        repo.write(&path, fs::read(format!("{SOURCE}/{path}")).unwrap());
    }
    repo.write(
        "v3/ci/cargo.sh",
        fs::read(format!("{SOURCE}/v3/ci/cargo.sh")).unwrap(),
    );
    repo.write("v3/ci/Cargo.toml", "[workspace]\n");
    let cargo = repo.write(
        "test-bin/cargo",
        r#"#!/bin/sh
set -eu
test "$*" = "run --manifest-path ci/Cargo.toml --quiet --locked"
exec "$ROUTECODEX_TEST_VERIFIER"
"#,
    );
    executable(&cargo);
}

fn run_hook(repo: &Repo, hook: &str, args: &[&str], stdin: &str) -> std::process::Output {
    let path = env::join_paths(
        std::iter::once(repo.path().join("test-bin"))
            .chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut process = repo
        .command("sh")
        .arg(format!(".githooks/{hook}"))
        .args(args)
        .env("PATH", path)
        .env("ROUTECODEX_TEST_VERIFIER", VERIFIER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    process.wait_with_output().unwrap()
}

fn push_line(local: &str, head: &str, remote: &str, base: &str) -> String {
    format!("{local} {head} {remote} {base}\n")
}

#[test]
fn commit_checks_staged_content_and_rejects_protected_branches() {
    let repo = Repo::new();
    install_hooks(&repo);
    repo.commit();
    repo.write("config.json", GOOD);
    repo.git(&["add", "config.json"]);
    repo.write("config.json", BAD);
    let checked = run_hook(&repo, "pre-commit", &[], "");
    require(&checked, true);
    assert!(combined(&checked).contains("PASS checked 1 file version(s)"));

    repo.git(&["add", "config.json"]);
    let failure = run_hook(&repo, "pre-commit", &[], "");
    require(&failure, false);
    assert!(combined(&failure).contains("config.json JSON parse failed"));

    for &branch in cases::planned_cases(&["main", "master"], |name| name) {
        repo.git(&["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")]);
        let result = run_hook(&repo, "pre-commit", &[], "");
        require(&result, false);
        assert!(combined(&result).contains(&format!("commits on {branch} are disabled")));
        assert!(!combined(&result).contains("[verify:fast]"));
    }
}

#[test]
fn push_checks_ranges_and_new_refs_from_git_not_the_worktree() {
    let repo = Repo::new();
    install_hooks(&repo);
    let base = repo.commit();
    repo.git(&["update-ref", "refs/remotes/origin/main", &base]);
    repo.write("config.json", GOOD);
    repo.git(&["add", "config.json"]);
    let good = repo.commit();
    repo.write("config.json", BAD);
    let valid = [("updated-ref", base.as_str()), ("new-ref", NEW_REF)];
    for &(_, remote_base) in cases::planned_cases(&valid, |r| r.0) {
        let refs = push_line(
            "refs/heads/feature",
            &good,
            "refs/heads/feature",
            remote_base,
        );
        let result = run_hook(&repo, "pre-push", &["origin"], &refs);
        require(&result, true);
        assert!(combined(&result).contains("PASS checked 1 file version(s)"));
    }
    repo.git(&["add", "config.json"]);
    let bad = repo.commit();
    repo.write("config.json", GOOD);
    let invalid = [("updated-ref", good.as_str()), ("new-ref", NEW_REF)];
    for &(_, remote_base) in cases::planned_cases(&invalid, |r| r.0) {
        let refs = push_line(
            "refs/heads/feature",
            &bad,
            "refs/heads/feature",
            remote_base,
        );
        let result = run_hook(&repo, "pre-push", &["origin"], &refs);
        require(&result, false);
        assert!(combined(&result).contains("config.json JSON parse failed"));
    }
}

#[test]
fn push_processes_all_refs_and_protects_main_and_master_deletions() {
    let repo = Repo::new();
    install_hooks(&repo);
    let base = repo.commit();
    repo.write("config.json", GOOD);
    repo.git(&["add", "config.json"]);
    let head = repo.commit();
    let feature = push_line("refs/heads/feature", &head, "refs/heads/feature", &base);
    let delete = push_line("(delete)", NEW_REF, "refs/heads/retired", &base);
    let result = run_hook(&repo, "pre-push", &["origin"], &delete);
    require(&result, true);
    assert!(!combined(&result).contains("[verify:fast]"));
    let result = run_hook(
        &repo,
        "pre-push",
        &["origin"],
        &format!("{delete}{feature}"),
    );
    require(&result, true);
    assert!(combined(&result).contains("PASS checked 1 file version(s)"));

    for &branch in cases::planned_cases(&["main", "master"], |name| name) {
        let remote = format!("refs/heads/{branch}");
        let changes = [
            (
                "update",
                push_line("refs/heads/feature", &head, &remote, &base),
            ),
            ("delete", push_line("(delete)", NEW_REF, &remote, &base)),
        ];
        for (_, protected) in cases::planned_cases(&changes, |r| r.0) {
            let result = run_hook(&repo, "pre-push", &["origin"], protected);
            require(&result, false);
            assert!(combined(&result).contains(&format!("updates to {remote} are disabled")));
            assert!(!combined(&result).contains("[verify:fast]"));
            let result = run_hook(
                &repo,
                "pre-push",
                &["origin"],
                &format!("{feature}{protected}"),
            );
            require(&result, false);
            assert!(combined(&result).contains("PASS checked 1 file version(s)"));
        }
    }
}

#[test]
fn hooks_fail_when_rust_gate_is_unavailable() {
    let repo = Repo::new();
    install_hooks(&repo);
    let base = repo.commit();
    repo.write("config.json", GOOD);
    repo.git(&["add", "config.json"]);
    let head = repo.commit();
    fs::remove_file(repo.path().join("v3/ci/Cargo.toml")).unwrap();
    let hooks = [
        ("pre-commit", String::new()),
        (
            "pre-push",
            push_line("refs/heads/feature", &head, "refs/heads/feature", &base),
        ),
    ];
    for (hook, value) in cases::planned_cases(&hooks, |r| r.0) {
        let result = run_hook(&repo, hook, &["origin"], value);
        require(&result, false);
        assert!(combined(&result).contains("cannot run Git main protection verification"));
    }
}

#[test]
fn changed_and_deleted_rust_use_real_cargo_workspace_ownership() {
    let repo = Repo::new();
    repo.write(
        "v3/Cargo.toml",
        "[workspace]\nresolver='2'\nmembers=['crates/owned','crates/other']\n",
    );
    for name in ["owned", "other"] {
        repo.write(
            &format!("v3/crates/{name}/Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n"),
        );
    }
    repo.write("v3/crates/owned/src/lib.rs", "mod old;\n");
    repo.write("v3/crates/owned/src/old.rs", "\n");
    repo.write(
        "v3/crates/other/src/lib.rs",
        "compile_error!(\"unrelated crate compiled\");\n",
    );
    let lock = repo
        .command("cargo")
        .args([
            "generate-lockfile",
            "--offline",
            "--manifest-path",
            "v3/Cargo.toml",
        ])
        .output()
        .unwrap();
    require(&lock, true);
    repo.write("v3/unowned.rs", "\n");
    repo.git(&["add", "."]);
    repo.commit();

    let run = || {
        repo.command(VERIFIER)
            .env("ROUTECODEX_GATE_DIFF_MODE", "staged")
            .env("CARGO_TARGET_DIR", repo.path().join("v3/target"))
            .output()
            .unwrap()
    };

    repo.git(&["rm", "-q", "v3/unowned.rs"]);
    require(&run(), true);
    repo.git(&["rm", "-q", "v3/crates/owned/src/old.rs"]);
    let failure = run();
    require(&failure, false);
    assert!(combined(&failure).contains("affected cargo check failed (owned)"));
    assert!(combined(&failure).contains("file not found for module `old`"));
    repo.write("v3/crates/owned/src/lib.rs", "pub fn present() {}\n");
    repo.git(&["add", "v3/crates/owned/src/lib.rs"]);
    require(&run(), true);
    repo.commit();

    let unowned = "v3/unowned.rs";
    repo.write(unowned, "\n");
    repo.git(&["add", unowned]);
    let result = run();
    require(&result, false);
    assert!(combined(&result).contains("not owned by a V3 Cargo package"));
    repo.commit();
    repo.git(&["rm", "-q", unowned]);
    repo.commit();

    repo.write("unowned.rs", "\n");
    repo.git(&["add", "unowned.rs"]);
    let result = run();
    require(&result, false);
    assert!(combined(&result).contains("no declared fast-gate owner"));
}
