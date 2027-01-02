use std::path::Path;

use walkdir::WalkDir;

use crate::common::{is_skipped_dir_name, normalize_rel_path, Violation};

pub const MAX_FILE_LINES: usize = 1000;

pub fn check_line_limits(root: &Path) -> (usize, String, Vec<Violation>) {
    let mut max_lines: usize = 0;
    let mut max_path = String::new();
    let mut violations = Vec::new();

    let walker = WalkDir::new(root).into_iter().filter_entry(|entry| {
        if entry.depth() == 0 {
            return true;
        }
        if entry.file_type().is_dir() {
            let name = entry.file_name().to_string_lossy();
            return !is_skipped_dir_name(&name);
        }
        true
    });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if name == "Cargo.lock" {
            continue;
        }
        let path = entry.path();
        let Ok(bytes) = crate::fs_io::read_bytes(path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let line_count = text.lines().count();
        let rel = normalize_rel_path(root, path);
        if line_count > max_lines {
            max_lines = line_count;
            max_path = rel.clone();
        }
        if line_count > MAX_FILE_LINES {
            violations.push(Violation {
                check: "line_limit".to_string(),
                code: "FILE_TOO_LONG".to_string(),
                path: rel,
                line: line_count,
                message: format!(
                    "file has {line_count} lines (hard limit {MAX_FILE_LINES}, zero waivers)"
                ),
            });
        }
    }

    (max_lines, max_path, violations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build-control/temp")
            .join(format!("v4_ast_gate_{label}_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn flags_file_over_1000_lines_and_skips_cargo_lock_and_target() {
        let root = make_temp_dir("line_limit");
        let long_content = "fn x() {}\n".repeat(1001);
        std::fs::write(root.join("too_long.rs"), &long_content).unwrap();
        std::fs::write(root.join("Cargo.lock"), &long_content).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/generated.rs"), &long_content).unwrap();

        let (max_lines, max_path, violations) = check_line_limits(&root);
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(max_lines, 1001);
        assert_eq!(max_path, "too_long.rs");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "FILE_TOO_LONG");
    }
}
