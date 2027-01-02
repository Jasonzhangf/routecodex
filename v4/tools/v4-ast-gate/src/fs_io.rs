//! Single filesystem read boundary for the `v4-ast-gate` CLI checker.

use std::path::Path;

pub fn read_text(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

pub fn read_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    std::fs::read(path)
}
