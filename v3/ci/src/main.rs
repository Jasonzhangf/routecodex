mod bindings;
mod cases;
mod diff;
mod scope;
mod verdict;

use std::collections::BTreeSet;
use std::env;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use diff::{output, Diff, Entry, Result};
use serde_json::Value;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("[verify:fast] FAIL {error}");
            ExitCode::FAILURE
        }
    }
}

fn case_plan(input: Value) -> Result<Value> {
    let ids = input["ids"]
        .as_array()
        .ok_or("expected case ids")?
        .iter()
        .map(|id| id.as_str().ok_or("invalid case id"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let requested = match &input["requested"] {
        Value::Null => None,
        id => Some(id.as_str().ok_or("invalid requested case id")?),
    };
    Ok(serde_json::json!(cases::indices(&ids, requested)?))
}

fn run() -> Result<()> {
    if let Some(command) = env::args().nth(1) {
        type Handler = fn(Value) -> Result<Value>;
        let handlers: &[(&str, Handler)] = &[
            ("cases", case_plan),
            ("bindings", bindings::plan),
            ("job", verdict::job),
            ("matrix-exit", verdict::matrix_exit),
            ("verdict", verdict::plan),
        ];
        let (_, consume) = table_engine::find_rule(handlers, |(name, _)| *name == command)?
            .ok_or_else(|| format!("unknown CI command: {command}"))?;
        let input = serde_json::from_reader(std::io::stdin().lock())
            .map_err(|error| format!("{command} input: {error}"))?;
        println!("{}", consume(input)?);
        return Ok(());
    }
    if let Some(root) = env::var_os("ROUTECODEX_GATE_ROOT") {
        env::set_current_dir(root).map_err(|error| format!("select repository root: {error}"))?;
    }
    let scope_output = env::var_os("ROUTECODEX_GATE_SCOPE_OUTPUT");
    let scope_only = env::var("ROUTECODEX_GATE_SCOPE_ONLY").as_deref() == Ok("1");
    let diff = Diff::from_env(scope_output.is_some())?;
    let entries = diff.entries()?;
    if let Some(path) = scope_output {
        let mut plan = Vec::new();
        scope::write_scope(
            &mut plan,
            &entries,
            &diff,
            env::var("ROUTECODEX_GATE_EVENT_NAME").as_deref() == Ok("pull_request"),
        )?;
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .and_then(|mut file| file.write_all(&plan))
            .map_err(|e| format!("scope output: {e}"))?;
    }

    if entries.is_empty() {
        println!("[verify:fast] PASS no changed files; [verify:ci] SKIPPED_FOR_REPAIR (not run)");
        return Ok(());
    }

    let deleted: BTreeSet<_> = entries
        .iter()
        .filter(|e| e.deleted)
        .map(|e| e.path.to_string_lossy())
        .collect();
    if !deleted.is_empty() {
        eprintln!(
            "[verify:fast] INFO deleted file(s): {}",
            deleted.into_iter().collect::<Vec<_>>().join(", ")
        );
    }

    let mut v3_rust_files = Vec::new();
    let mut v4_rust_files = Vec::new();
    let mut crate_rust_files = Vec::new();
    for entry in &entries {
        let path = entry.path.to_string_lossy();
        if path.ends_with(".rs") && !path.starts_with("v3/ci/") {
            if path.starts_with("v3/") {
                v3_rust_files.push(entry);
            } else if path.starts_with("v4/") {
                v4_rust_files.push(entry);
            } else if path.starts_with("crates/") {
                crate_rust_files.push(entry);
            } else if !entry.deleted {
                return Err(format!("affected Rust compile evidence unavailable; no declared fast-gate owner for: {path}"));
            }
        }
        if !entry.deleted {
            validate_file(&diff, entry)?;
        }
    }

    let evidence =
        if v3_rust_files.is_empty() && v4_rust_files.is_empty() && crate_rust_files.is_empty() {
            "no product Rust compile applicable"
        } else if scope_only {
            "affected Rust compile deferred to scoped test job"
        } else {
            let v3_checked = if v3_rust_files.is_empty() {
                false
            } else {
                check_cargo_packages("v3/Cargo.toml", "V3", &v3_rust_files)?
            };
            let crates_checked = if crate_rust_files.is_empty() {
                false
            } else {
                check_v4_shared_crates(&crate_rust_files)?
            };
            let v4_checked = if v4_rust_files.is_empty() || crates_checked {
                false
            } else {
                check_cargo_packages("v4/Cargo.toml", "V4", &v4_rust_files)?
            };
            match (v3_checked, v4_checked || crates_checked) {
                (true, true) => "affected V3 and V4 Rust compile checked",
                (true, false) => "affected V3 Rust compile checked",
                (false, true) => "affected V4 Rust compile checked",
                (false, false) => "no surviving Cargo package affected",
            }
        };
    let checked = entries.iter().filter(|e| !e.deleted).count();
    println!("[verify:fast] PASS checked {checked} file version(s); [verify:ci] SKIPPED_FOR_REPAIR (not run); {evidence}");
    Ok(())
}

fn validate_file(diff: &Diff, entry: &Entry) -> Result<()> {
    let path = entry.path.to_string_lossy();
    let extension = entry.path.extension().and_then(|ext| ext.to_str());
    let read = || {
        diff.content(entry)
            .map_err(|e| format!("{path} content could not be read from the selected diff: {e}"))
    };
    match extension {
        Some("json") => serde_json::from_slice::<Value>(&read()?)
            .map(|_| ())
            .map_err(|e| format!("{path} JSON parse failed: {e}")),
        Some("js" | "mjs" | "cjs") => {
            let mut node = Command::new("node");
            if extension != Some("cjs") {
                node.arg("--input-type=module");
            }
            syntax_check(node.args(["--check", "-"]), &read()?)
                .map_err(|e| format!("{path} syntax check failed: {e}"))
        }
        _ if extension == Some("sh")
            || matches!(path.as_ref(), ".githooks/pre-commit" | ".githooks/pre-push") =>
        {
            let script = read()?;
            syntax_check(Command::new(shell_interpreter(&script)).arg("-n"), &script)
                .map_err(|e| format!("{path} shell syntax check failed: {e}"))
        }
        _ => Ok(()),
    }
}

fn syntax_check(command: &mut Command, content: &[u8]) -> Result<()> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let write = child.stdin.take().unwrap().write_all(content);
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        write.map_err(|e| e.to_string())
    } else {
        Err(status.to_string())
    }
}

fn shell_interpreter(script: &[u8]) -> &'static str {
    let Ok(first) = std::str::from_utf8(script.split(|&b| b == b'\n').next().unwrap_or_default())
    else {
        return "sh";
    };
    let Some(shebang) = first.strip_prefix("#!") else {
        return "sh";
    };
    let interpreter = |program: &str| {
        if program.rsplit('/').next() == Some("bash") {
            "bash"
        } else {
            "sh"
        }
    };
    let mut tokens = shebang.split_whitespace();
    let program = tokens.next().unwrap_or_default();
    if program.rsplit('/').next() != Some("env") {
        return interpreter(program);
    }

    let mut options = true;
    while let Some(token) = tokens.next() {
        if options && token == "--" {
            options = false;
            continue;
        }
        if options && matches!(token, "-u" | "-C" | "--unset" | "--chdir" | "--argv0") {
            tokens.next();
            continue;
        }
        let token = if options {
            token
                .strip_prefix("--split-string=")
                .or_else(|| token.strip_prefix("-S"))
                .unwrap_or(token)
        } else {
            token
        };
        if token.is_empty() || token.contains('=') || (options && token.starts_with('-')) {
            continue;
        }
        return interpreter(token);
    }
    "sh"
}

fn cargo() -> Command {
    let mut cargo = Command::new("cargo");
    if env::var_os("CARGO_NET_OFFLINE").is_none() {
        cargo.env("CARGO_NET_OFFLINE", "true");
    }
    cargo
}

fn check_v4_shared_crates(files: &[&Entry]) -> Result<bool> {
    if !files.iter().any(|entry| !entry.deleted) {
        return Ok(false);
    }
    let status = cargo()
        .args([
            "check",
            "--locked",
            "--manifest-path",
            "v4/Cargo.toml",
            "--workspace",
        ])
        .status()
        .map_err(|e| format!("affected shared crate cargo check failed: {e}"))?;
    if status.success() {
        Ok(true)
    } else {
        Err(format!(
            "affected shared crate cargo check failed (v4 workspace): {status}"
        ))
    }
}

fn check_cargo_packages(manifest_path: &str, label: &str, files: &[&Entry]) -> Result<bool> {
    let owner_error =
        |detail: String| format!("required {label} Rust owner evidence unavailable; {detail}");
    let metadata = output(cargo().args([
        "metadata",
        "--no-deps",
        "--locked",
        "--format-version",
        "1",
        "--manifest-path",
        manifest_path,
    ]))
    .map_err(|e| {
        owner_error(format!(
            "cargo metadata is required for affected compile checks: {e}"
        ))
    })?;
    let metadata: Value =
        serde_json::from_slice(&metadata).map_err(|e| owner_error(e.to_string()))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| owner_error("cargo metadata has no packages".into()))?;
    let roots: Vec<_> = packages
        .iter()
        .filter_map(|package| {
            let manifest = Path::new(package["manifest_path"].as_str()?);
            let name = package["name"].as_str()?;
            let spec = package["id"]
                .as_str()
                .filter(|id| !id.contains(' '))
                .unwrap_or(name);
            Some((manifest.parent()?, name, spec))
        })
        .collect();

    let root = env::current_dir().map_err(|e| e.to_string())?;
    let mut affected = BTreeSet::new();
    let mut specs = BTreeSet::new();
    for file in files {
        let path: PathBuf = root.join(&file.path);
        if let Some((_, name, spec)) = roots
            .iter()
            .filter(|(dir, _, _)| path.starts_with(dir))
            .max_by_key(|(dir, _, _)| dir.components().count())
        {
            affected.insert(*name);
            specs.insert(*spec);
        } else if !file.deleted {
            return Err(owner_error(format!(
                "file(s) are not owned by a {label} Cargo package: {}",
                file.path.display()
            )));
        }
    }
    if specs.is_empty() {
        return Ok(false);
    }
    let mut command = cargo();
    command.args(["check", "--locked", "--manifest-path", manifest_path]);
    for spec in &specs {
        command.args(["-p", spec]);
    }
    let status = command
        .status()
        .map_err(|e| format!("affected cargo check failed: {e}"))?;
    if status.success() {
        Ok(true)
    } else {
        Err(format!(
            "affected cargo check failed ({}): {status}",
            affected.into_iter().collect::<Vec<_>>().join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::shell_interpreter;

    #[test]
    fn interpreter_follows_the_shebang_program_and_env_operands() {
        let rows = [
            ("#!/bin/bash", "bash"),
            ("#!/usr/bin/env bash", "bash"),
            ("#!/usr/bin/env -S bash -e", "bash"),
            ("#!/usr/bin/env -S -i bash -e", "bash"),
            ("#!/usr/bin/env -S CONFIG=test bash -e", "bash"),
            ("#!/usr/bin/env -- CONFIG=test bash", "bash"),
            ("#!/usr/bin/env --split-string=bash -e", "bash"),
            ("#!/bin/sh", "sh"),
            ("# bash helper", "sh"),
            ("#!/usr/bin/python bash", "sh"),
            ("#!/usr/bin/env -u bash python", "sh"),
            ("#!/usr/bin/env --argv0 bash python", "sh"),
        ];
        for &(line, expected) in crate::cases::planned_cases(&rows, |r| r.0) {
            assert_eq!(shell_interpreter(line.as_bytes()), expected, "{line}");
        }
    }
}
