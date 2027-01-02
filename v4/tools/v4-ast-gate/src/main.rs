mod common;
mod dup_operator;
mod fs_io;
mod line_limit;
mod sealed_ontology;
mod zero_branch;

use std::path::PathBuf;
use std::process::ExitCode;

use serde::Serialize;

use common::{Allowlist, Violation};

#[derive(Debug, Serialize)]
struct GateReport {
    status: &'static str,
    root: String,
    allowlist: String,
    max_file_lines: usize,
    max_file_path: String,
    checked_files: usize,
    violation_count: usize,
    violations: Vec<Violation>,
}

struct CliArgs {
    root: PathBuf,
    allowlist: Option<PathBuf>,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut root = PathBuf::from(".");
    let mut allowlist = None;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--root" {
            let val = iter
                .next()
                .ok_or_else(|| "missing value for --root".to_string())?;
            root = PathBuf::from(val);
        } else if let Some(val) = arg.strip_prefix("--root=") {
            root = PathBuf::from(val);
        } else if arg == "--allowlist" {
            let val = iter
                .next()
                .ok_or_else(|| "missing value for --allowlist".to_string())?;
            allowlist = Some(PathBuf::from(val));
        } else if let Some(val) = arg.strip_prefix("--allowlist=") {
            allowlist = Some(PathBuf::from(val));
        } else if arg == "--help" || arg == "-h" {
            return Err("usage: v4-ast-gate [--root <path>] [--allowlist <path>]".to_string());
        } else {
            return Err(format!("unknown argument: {arg}"));
        }
    }
    Ok(CliArgs { root, allowlist })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(1);
        }
    };

    let allowlist_path = args
        .allowlist
        .unwrap_or_else(|| args.root.join("tools/v4-ast-gate/shell-allowlist.json"));
    let allowlist = match Allowlist::load(&allowlist_path) {
        Ok(list) => list,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };

    let (max_file_lines, max_file_path, mut violations) = line_limit::check_line_limits(&args.root);
    let (checked_files, zero_branch_violations) =
        zero_branch::check_zero_branch(&args.root, &allowlist);
    violations.extend(zero_branch_violations);
    violations.extend(sealed_ontology::check_sealed_ontology(&args.root));
    violations.extend(dup_operator::check_dup_operators(&args.root));

    let violation_count = violations.len();
    let status = if violation_count == 0 { "pass" } else { "fail" };

    let report = GateReport {
        status,
        root: args.root.display().to_string(),
        allowlist: allowlist_path.display().to_string(),
        max_file_lines,
        max_file_path,
        checked_files,
        violation_count,
        violations,
    };

    match serde_json::to_string_pretty(&report) {
        Ok(json) => println!("{json}"),
        Err(err) => {
            eprintln!("failed to serialize gate report: {err}");
            return ExitCode::from(1);
        }
    }

    if violation_count == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
