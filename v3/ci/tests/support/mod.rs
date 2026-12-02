use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
pub const VERIFIER: &str = env!("CARGO_BIN_EXE_routecodex-ci");
pub const NEW_REF: &str = "0000000000000000000000000000000000000000";

pub struct Repo {
    directory: tempfile::TempDir,
}

impl Repo {
    pub fn new() -> Self {
        let repo = Self {
            directory: tempfile::tempdir().unwrap(),
        };
        repo.git(&["init", "-q", "-b", "feature"]);
        repo.git(&["config", "user.name", "CI Fixture"]);
        repo.git(&["config", "user.email", "ci@example.invalid"]);
        repo.git(&["config", "core.hooksPath", "/dev/null"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        repo
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    pub fn git(&self, args: &[&str]) -> String {
        let result = self.command("git").args(args).output().unwrap();
        require(&result, true);
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    }

    pub fn commit(&self) -> String {
        self.git(&["commit", "-qm", "fixture", "--allow-empty"]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_PREFIX",
            "ROUTECODEX_GATE_DIFF_MODE",
            "ROUTECODEX_GATE_DIFF_BASE",
            "ROUTECODEX_GATE_DIFF_HEAD",
            "ROUTECODEX_GATE_SCOPE_OUTPUT",
            "ROUTECODEX_GATE_SCOPE_ONLY",
            "ROUTECODEX_GATE_EVENT_NAME",
            "ROUTECODEX_GATE_REMOTE_NAME",
            "ROUTECODEX_GATE_ROOT",
        ] {
            command.env_remove(key);
        }
        command
    }
}

pub fn combined(result: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    )
}

pub fn require(result: &Output, success: bool) {
    assert_eq!(result.status.success(), success, "{}", combined(result));
}
