// Shared JSONL envelope owner for the per-listener WebUI request-records store.
// Server writes lifecycle rows and Admin reads them through this module; the
// row is a typed serde_json::Value so each crate can decode its own typed row
// without owning a second file format. Reads fold lifecycle rows by
// request_key so each request is projected once at its latest lifecycle state.
//
// Store mutation contract: normal writes append one complete newline-terminated
// row; retention compaction writes a replacement file and atomically renames it
// over the store path. The path is never rewritten in place.

use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const V3_WEBUI_OBSERVABILITY_SCHEMA_VERSION: u64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum V3WebuiObservabilityStoreError {
    #[error("observability store record exceeds configured {limit} byte limit")]
    RecordTooLarge { limit: u64 },
    #[error("observability store io failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("observability store encode failed: {0}")]
    Encode(String),
    #[error("observability store decode failed: {0}")]
    Decode(String),
    #[error("observability store record {path}:{line} has unsupported schema {schema}")]
    UnsupportedSchema {
        path: String,
        line: u64,
        schema: u64,
    },
}

pub fn v3_webui_observability_append_row(
    path: &Path,
    row: &Value,
) -> Result<(), V3WebuiObservabilityStoreError> {
    let line_bytes = encode_observability_line(row)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    append_encoded_line(path, &line_bytes)
}

pub fn v3_webui_observability_append_row_with_retention(
    path: &Path,
    row: &Value,
    max_history_bytes: u64,
) -> Result<(), V3WebuiObservabilityStoreError> {
    let line_bytes = encode_observability_line(row)?;
    if line_bytes.len() as u64 > max_history_bytes {
        return Err(V3WebuiObservabilityStoreError::RecordTooLarge {
            limit: max_history_bytes,
        });
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let current_bytes = fs::metadata(path)
        .map(|metadata| metadata.len())
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Ok(0)
            } else {
                Err(error)
            }
        })?;
    if current_bytes.saturating_add(line_bytes.len() as u64) <= max_history_bytes {
        return append_encoded_line(path, &line_bytes);
    }

    let existing_rows = v3_webui_observability_read_raw_rows(path)?;
    let retention_target = max_history_bytes
        .saturating_div(2)
        .max(line_bytes.len() as u64);
    let mut retained = Vec::new();
    let mut retained_bytes = line_bytes.len() as u64;
    for existing_row in existing_rows.into_iter().rev() {
        let existing_line = encode_observability_line(&existing_row)?;
        let next_bytes = retained_bytes.saturating_add(existing_line.len() as u64);
        if next_bytes > retention_target {
            break;
        }
        retained.push(existing_line);
        retained_bytes = next_bytes;
    }
    retained.reverse();
    retained.push(line_bytes);

    let temp_path = path.with_extension(format!(
        "jsonl.tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| V3WebuiObservabilityStoreError::Io(std::io::Error::other(error)))?
            .as_nanos()
    ));
    let result = (|| {
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        let mut writer = BufWriter::new(file);
        for line in &retained {
            writer.write_all(line)?;
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

pub fn v3_webui_observability_append_row_without_retention_hard_cap(
    path: &Path,
    row: &Value,
    max_history_bytes: u64,
) -> Result<(), V3WebuiObservabilityStoreError> {
    let line_bytes = encode_observability_line(row)?;
    let required_bytes = (line_bytes.len() as u64).saturating_add(1);
    if required_bytes > max_history_bytes {
        return Err(V3WebuiObservabilityStoreError::RecordTooLarge {
            limit: max_history_bytes,
        });
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let current_bytes = fs::metadata(path)
        .map(|metadata| metadata.len())
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Ok(0)
            } else {
                Err(error)
            }
        })?;
    if current_bytes.saturating_add(required_bytes) > max_history_bytes {
        return Err(V3WebuiObservabilityStoreError::RecordTooLarge {
            limit: max_history_bytes,
        });
    }
    append_encoded_line(path, &line_bytes)
}

fn encode_observability_line(row: &Value) -> Result<Vec<u8>, V3WebuiObservabilityStoreError> {
    let row_bytes = serde_json::to_vec(row)
        .map_err(|error| V3WebuiObservabilityStoreError::Encode(error.to_string()))?;
    let limit = routecodex_v3_config::internal::v3_observability_max_record_bytes();
    if row_bytes.len() as u64 > limit {
        return Err(V3WebuiObservabilityStoreError::RecordTooLarge { limit });
    }
    let envelope = serde_json::json!({
        "schema_version": V3_WEBUI_OBSERVABILITY_SCHEMA_VERSION,
        "row": row,
    });
    serde_json::to_vec(&envelope)
        .map_err(|error| V3WebuiObservabilityStoreError::Encode(error.to_string()))
}

fn append_encoded_line(
    path: &Path,
    line_bytes: &[u8],
) -> Result<(), V3WebuiObservabilityStoreError> {
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(line_bytes)
        .map_err(V3WebuiObservabilityStoreError::Io)?;
    writer
        .write_all(b"\n")
        .map_err(V3WebuiObservabilityStoreError::Io)?;
    writer.flush()?;
    Ok(())
}

pub fn v3_webui_observability_read_rows(
    path: &Path,
) -> Result<Vec<Value>, V3WebuiObservabilityStoreError> {
    v3_webui_observability_read_rows_bounded(path, usize::MAX)
}

pub fn v3_webui_observability_read_rows_bounded(
    path: &Path,
    max_rows: usize,
) -> Result<Vec<Value>, V3WebuiObservabilityStoreError> {
    if max_rows == 0 {
        return Ok(Vec::new());
    }
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path)?;
    let mut latest_by_key = BTreeMap::<String, Value>::new();
    let mut order = VecDeque::<String>::new();
    for (line_number, line) in BufReader::new(file).lines().enumerate() {
        let row = decode_observability_row(path, line_number, line?)?;
        let key = row
            .get("request_key")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                V3WebuiObservabilityStoreError::Decode(format!(
                    "observability record {}:{} has no request_key",
                    path.display(),
                    line_number + 1
                ))
            })?;
        if latest_by_key.contains_key(key) {
            order.retain(|existing| existing != key);
        } else if latest_by_key.len() >= max_rows {
            if let Some(oldest) = order.pop_front() {
                latest_by_key.remove(&oldest);
            }
        }
        order.push_back(key.to_string());
        latest_by_key.insert(key.to_string(), row);
    }
    Ok(order
        .into_iter()
        .filter_map(|key| latest_by_key.remove(&key))
        .collect())
}

/// Rows plus per-line records that a strict read would have rejected. The
/// store is Debug surface, never business truth, so a torn append or a legacy
/// row must degrade into `skipped` evidence instead of failing the reader.
#[derive(Debug, Default, Clone)]
pub struct V3WebuiObservabilityLenientRead {
    pub rows: Vec<Value>,
    pub raw_rows: Vec<Value>,
    pub skipped: Vec<String>,
}

/// Lenient sibling of `v3_webui_observability_read_rows_bounded`: identical
/// request_key folding and bounding, but undecodable lines and rows without a
/// request_key are skipped and reported instead of aborting the whole read.
/// This read never fails; even an unreadable file yields an empty report with
/// a skipped note so observability loading cannot block listener startup.
pub fn v3_webui_observability_read_rows_bounded_lenient(
    path: &Path,
    max_rows: usize,
) -> V3WebuiObservabilityLenientRead {
    let mut report = V3WebuiObservabilityLenientRead::default();
    if max_rows == 0 {
        return report;
    }
    let mut latest_by_key = BTreeMap::<String, Value>::new();
    let mut order = VecDeque::<String>::new();
    visit_observability_rows_lenient(
        path,
        |key, row| {
            report.raw_rows.push(row.clone());
            if latest_by_key.contains_key(&key) {
                order.retain(|existing| existing != &key);
            } else if latest_by_key.len() >= max_rows {
                if let Some(oldest) = order.pop_front() {
                    latest_by_key.remove(&oldest);
                }
            }
            order.push_back(key.clone());
            latest_by_key.insert(key, row);
        },
        |note| report.skipped.push(note),
    );
    report.rows = order
        .into_iter()
        .filter_map(|key| latest_by_key.remove(&key))
        .collect();
    report
}

fn visit_observability_rows_lenient(
    path: &Path,
    mut visit: impl FnMut(String, Value),
    mut skip: impl FnMut(String),
) {
    if !path.exists() {
        return;
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            skip(format!(
                "open observability store {}: {error}",
                path.display()
            ));
            return;
        }
    };
    for (line_number, line) in BufReader::new(file).lines().enumerate() {
        let skipped_note = |reason: String| {
            format!(
                "observability record {}:{} skipped: {reason}",
                path.display(),
                line_number + 1
            )
        };
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                skip(skipped_note(error.to_string()));
                continue;
            }
        };
        let row = match decode_observability_row(path, line_number, line) {
            Ok(row) => row,
            Err(error) => {
                skip(skipped_note(error.to_string()));
                continue;
            }
        };
        let Some(key) = row.get("request_key").and_then(Value::as_str) else {
            skip(skipped_note("has no request_key".to_string()));
            continue;
        };
        visit(key.to_owned(), row);
    }
}

/// Reads the store in file order without folding lifecycle rows by request_key.
/// Admin uses this raw view so every failed provider attempt remains visible
/// even when a later retry or completion succeeds.
pub fn v3_webui_observability_read_raw_rows(
    path: &Path,
) -> Result<Vec<Value>, V3WebuiObservabilityStoreError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path)?;
    let mut rows = Vec::new();
    for (line_number, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        rows.push(decode_observability_row(path, line_number, line)?);
    }
    Ok(rows)
}

/// Incremental result of a raw read starting at a byte offset.
///
/// `next_offset` is the byte position after the last newline-terminated record,
/// so a caller can resume from it without re-decoding what it already read. A
/// writer's in-progress trailing fragment (no terminating newline yet) is left
/// unconsumed and decoded on the next call once it is complete.
#[derive(Debug, Default, Clone)]
pub struct V3WebuiObservabilityRawRead {
    pub rows: Vec<Value>,
    pub next_offset: u64,
    pub next_line_number: usize,
}

/// Incremental sibling of `v3_webui_observability_read_raw_rows`: decodes only
/// the complete lines appended since `offset`, returning the new rows and the
/// resume offset. Admin's polling cache uses this to stop re-reading and
/// re-decoding the whole append-only store on every request.
pub fn v3_webui_observability_read_raw_rows_from(
    path: &Path,
    offset: u64,
    line_number: usize,
) -> Result<V3WebuiObservabilityRawRead, V3WebuiObservabilityStoreError> {
    if !path.exists() {
        return Ok(V3WebuiObservabilityRawRead {
            rows: Vec::new(),
            next_offset: offset,
            next_line_number: line_number,
        });
    }
    let mut file = fs::File::open(path)?;
    let length = file.metadata()?.len();
    let start = offset.min(length);
    file.seek(SeekFrom::Start(start))?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer)?;

    let mut rows = Vec::new();
    let mut cursor = 0usize;
    let mut consumed = 0usize;
    let mut next_line_number = line_number;
    while let Some(position) = buffer[cursor..].iter().position(|byte| *byte == b'\n') {
        let end = cursor + position;
        let line = &buffer[cursor..end];
        cursor = end + 1;
        consumed = cursor;
        if line.iter().all(u8::is_ascii_whitespace) {
            next_line_number += 1;
            continue;
        }
        let text = std::str::from_utf8(line)
            .map_err(|error| {
                V3WebuiObservabilityStoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    error,
                ))
            })?
            .to_string();
        rows.push(decode_observability_row(path, next_line_number, text)?);
        next_line_number += 1;
    }
    Ok(V3WebuiObservabilityRawRead {
        rows,
        next_offset: start + consumed as u64,
        next_line_number,
    })
}

fn decode_observability_row(
    path: &Path,
    line_number: usize,
    line: String,
) -> Result<Value, V3WebuiObservabilityStoreError> {
    if line.trim().is_empty() {
        return Err(V3WebuiObservabilityStoreError::Decode(format!(
            "observability record {}:{} is empty",
            path.display(),
            line_number + 1
        )));
    }
    let envelope: Value = serde_json::from_str(&line).map_err(|error| {
        V3WebuiObservabilityStoreError::Decode(format!(
            "invalid observability record {}:{}: {error}",
            path.display(),
            line_number + 1
        ))
    })?;
    let schema = envelope
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            V3WebuiObservabilityStoreError::Decode(format!(
                "observability record {}:{} has no schema_version",
                path.display(),
                line_number + 1
            ))
        })?;
    if schema != V3_WEBUI_OBSERVABILITY_SCHEMA_VERSION {
        return Err(V3WebuiObservabilityStoreError::UnsupportedSchema {
            path: path.display().to_string(),
            line: line_number as u64 + 1,
            schema,
        });
    }
    envelope.get("row").cloned().ok_or_else(|| {
        V3WebuiObservabilityStoreError::Decode(format!(
            "observability record {}:{} has no row",
            path.display(),
            line_number + 1
        ))
    })
}
