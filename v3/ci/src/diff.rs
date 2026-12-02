use std::env;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;

pub type Result<T> = std::result::Result<T, String>;

pub struct Entry {
    pub path: PathBuf,
    pub deleted: bool,
    commit: Option<String>,
}

pub enum Diff {
    Working,
    Staged,
    Range {
        base: String,
        head: String,
    },
    NewRef {
        head: String,
        remote: Option<String>,
    },
}

impl Diff {
    pub fn from_env(needs_scope: bool) -> Result<Self> {
        if env::var("ROUTECODEX_GATE_DIFF_MODE").as_deref() == Ok("staged") {
            return Ok(Self::Staged);
        }
        let base = env::var("ROUTECODEX_GATE_DIFF_BASE")
            .ok()
            .filter(|s| !s.is_empty());
        let head = env::var("ROUTECODEX_GATE_DIFF_HEAD")
            .ok()
            .filter(|s| !s.is_empty());
        match (base, head) {
            (Some(base), Some(head)) if base == "0".repeat(40) => Ok(Self::NewRef {
                head,
                remote: env::var("ROUTECODEX_GATE_REMOTE_NAME")
                    .ok()
                    .filter(|s| !s.is_empty()),
            }),
            (Some(base), Some(head)) => Ok(Self::Range { base, head }),
            _ if needs_scope => {
                Err("changed-scope base/head is missing; refusing empty CI scope".into())
            }
            _ => Ok(Self::Working),
        }
    }

    pub fn is_pull_range(&self) -> bool {
        matches!(self, Self::Range { .. })
    }

    pub fn entries(&self) -> Result<Vec<Entry>> {
        if let Self::NewRef { head, remote } = self {
            let mut args = vec!["rev-list".into(), "--reverse".into(), head.clone()];
            if let Some(remote) = remote {
                args.extend(["--not".into(), format!("--remotes={remote}")]);
            }
            let mut entries = Vec::new();
            let commits = String::from_utf8(git(&args)?).map_err(|e| e.to_string())?;
            for commit in commits.lines() {
                self.check(Some(commit))?;
                let output = git(&Self::tree_args(commit, &["--name-status", "-z"]))?;
                entries.extend(parse_entries(&output, Some(commit))?);
            }
            Ok(entries)
        } else {
            self.check(None)?;
            parse_entries(
                &git(&self.args(&["--no-renames", "--name-status", "-z"]))?,
                None,
            )
        }
    }

    pub fn changed_lines(&self, entry: &Entry) -> Result<Vec<String>> {
        let args = match entry.commit.as_deref() {
            Some(commit) => Self::tree_args(commit, &["--unified=0", "-p"]),
            None => self.args(&["--no-renames", "--unified=0"]),
        };
        let patch = output(Command::new("git").args(args).arg("--").arg(&entry.path))?;
        Ok(String::from_utf8_lossy(&patch)
            .lines()
            .filter(|line| !line.starts_with("+++ ") && !line.starts_with("--- "))
            .filter_map(|line| line.strip_prefix('+').or_else(|| line.strip_prefix('-')))
            .map(str::to_owned)
            .collect())
    }

    pub fn content(&self, entry: &Entry) -> Result<Vec<u8>> {
        let path = &entry.path;
        let prefix = match (self, entry.commit.as_deref()) {
            (_, Some(commit)) => format!("{commit}:"),
            (Self::Staged, _) => ":".into(),
            (Self::Range { head, .. }, _) => format!("{head}:"),
            _ => return fs::read(path).map_err(|e| e.to_string()),
        };
        let mut object = OsString::from(prefix);
        object.push(path);
        output(Command::new("git").arg("show").arg(object))
    }

    fn args(&self, options: &[&str]) -> Vec<String> {
        let mut args = vec!["diff".into(), "--diff-filter=ACDMRT".into()];
        args.extend(options.iter().map(ToString::to_string));
        match self {
            Self::Staged => args.push("--cached".into()),
            Self::Range { base, head } => args.extend([base.clone(), head.clone()]),
            _ => {}
        }
        args
    }

    fn tree_args(commit: &str, options: &[&str]) -> Vec<String> {
        let mut args = vec![
            "diff-tree",
            "--root",
            "--no-commit-id",
            "-r",
            "-m",
            "--no-renames",
        ];
        args.extend(options);
        args.push(commit);
        args.into_iter().map(ToString::to_string).collect()
    }

    fn check(&self, commit: Option<&str>) -> Result<()> {
        let args = match commit {
            Some(commit) => Self::tree_args(commit, &["--check"]),
            None => self.args(&["--check"]),
        };
        git(&args)
            .map(|_| ())
            .map_err(|e| format!("diff check failed: {e}"))
    }
}

fn parse_entries(raw: &[u8], commit: Option<&str>) -> Result<Vec<Entry>> {
    let mut fields: Vec<_> = raw.split(|byte| *byte == 0).collect();
    if fields.last() == Some(&b"".as_slice()) {
        fields.pop();
    }
    let (pairs, remaining) = fields.as_chunks::<2>();
    if !remaining.is_empty() {
        return Err("incomplete Git name-status output".into());
    }
    Ok(pairs
        .iter()
        .map(|pair| Entry {
            path: PathBuf::from(std::ffi::OsStr::from_bytes(pair[1])),
            deleted: pair[0] == b"D",
            commit: commit.map(str::to_owned),
        })
        .collect())
}

fn git(args: &[String]) -> Result<Vec<u8>> {
    output(Command::new("git").args(args))
}

pub fn output(command: &mut Command) -> Result<Vec<u8>> {
    let result = command.output().map_err(|e| format!("{command:?}: {e}"))?;
    if result.status.success() {
        return Ok(result.stdout);
    }
    let detail = [result.stdout, result.stderr].concat();
    Err(format!(
        "{command:?} exited {}: {}",
        result.status,
        String::from_utf8_lossy(&detail).trim()
    ))
}
