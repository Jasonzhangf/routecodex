//! Read-only `appsdk-chip-wasm/v1` linear-memory host runner (`wasmi 2.0.6`).
//!
//! Enforces:
//! - 0 host imports (`module.imports().len() == 0`)
//! - `chip_abi_version() == 1`
//! - Resident cold policy table allocated once in WASM linear memory
//! - Reusable output buffer in WASM linear memory with zero steady-state page growth
//! - Strict Fail-Closed propagation of negative ABI codes (`-1..-5`).

use std::path::{Path, PathBuf};
use std::time::Instant;
use thiserror::Error;
use wasmi::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

pub const APPSDK_CHIP_WASM_ABI_V1: u32 = 1;
pub const APPSDK_SEALED_CHIPS_DIR_ENV: &str = "APPSDK_SEALED_CHIPS_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3WasmAbiErrorCode {
    InvalidPointer,
    InvalidTable,
    InvalidInput,
    OutputTooSmall,
    RuleRefused,
    UnknownNegative(i64),
}

impl V3WasmAbiErrorCode {
    pub const fn from_raw(code: i64) -> Self {
        match code {
            -1 => Self::InvalidPointer,
            -2 => Self::InvalidTable,
            -3 => Self::InvalidInput,
            -4 => Self::OutputTooSmall,
            -5 => Self::RuleRefused,
            other => Self::UnknownNegative(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum V3SealedWasmError {
    #[error("sealed WASM chip artifact not found at {path}")]
    ArtifactNotFound { path: String },
    #[error("failed reading sealed WASM chip {chip_id}@{version}: {message}")]
    ArtifactRead {
        chip_id: String,
        version: String,
        message: String,
    },
    #[error("sealed WASM chip {chip_id}@{version} declares {count} forbidden host imports")]
    ForbiddenHostImports {
        chip_id: String,
        version: String,
        count: usize,
    },
    #[error("sealed WASM chip {chip_id}@{version} ABI mismatch: expected 1, got {actual}")]
    AbiVersionMismatch {
        chip_id: String,
        version: String,
        actual: u32,
    },
    #[error("sealed WASM runtime trap or export failure in {chip_id}@{version}: {message}")]
    Runtime {
        chip_id: String,
        version: String,
        message: String,
    },
    #[error("sealed WASM chip {chip_id}@{version} failed closed with ABI code {code} ({kind:?})")]
    AbiNegativeCode {
        chip_id: String,
        version: String,
        code: i64,
        kind: V3WasmAbiErrorCode,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3SealedWasmBufferPolicy {
    pub initial_output_cap: u32,
    pub max_output_cap: u32,
    pub allow_output_growth: bool,
}

impl Default for V3SealedWasmBufferPolicy {
    fn default() -> Self {
        Self {
            initial_output_cap: 64 * 1024,
            max_output_cap: 4 * 1024 * 1024,
            allow_output_growth: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3SealedWasmEvalReceipt {
    pub payload: Vec<u8>,
    pub memory_pages_before: u64,
    pub memory_pages_after: u64,
    pub elapsed_ns: u64,
}

impl V3SealedWasmEvalReceipt {
    pub const fn zero_page_growth(&self) -> bool {
        self.memory_pages_after == self.memory_pages_before
    }
}

pub fn resolve_sealed_wasm_root() -> Result<PathBuf, V3SealedWasmError> {
    if let Some(override_dir) = std::env::var_os(APPSDK_SEALED_CHIPS_DIR_ENV) {
        let candidate = PathBuf::from(override_dir);
        if !candidate.as_os_str().is_empty() {
            return Ok(candidate);
        }
    }
    let home = std::env::var_os("HOME").ok_or_else(|| V3SealedWasmError::ArtifactNotFound {
        path: "~/.local/share/appsdk/chips/sealed".to_string(),
    })?;
    Ok(Path::new(&home).join(".local/share/appsdk/chips/sealed"))
}

pub fn resolve_sealed_wasm_artifact_path(
    chip_id: &str,
    version: &str,
) -> Result<PathBuf, V3SealedWasmError> {
    let root = resolve_sealed_wasm_root()?;
    let artifact = root
        .join(chip_id)
        .join(version)
        .join(format!("{chip_id}.wasm"));
    if !artifact.is_file() {
        return Err(V3SealedWasmError::ArtifactNotFound {
            path: artifact.display().to_string(),
        });
    }
    Ok(artifact)
}

pub struct V3SealedWasmChipInstance {
    chip_id: String,
    version: String,
    store: Store<()>,
    _instance: Instance,
    memory: Memory,
    fn_alloc: TypedFunc<u32, u32>,
    fn_dealloc: TypedFunc<(u32, u32), ()>,
    fn_eval: TypedFunc<(u32, u32, u32, u32, u32, u32), i64>,
    table_ptr: u32,
    table_len: u32,
    out_cap_ptr: u32,
    out_cap_len: u32,
    buffer_policy: V3SealedWasmBufferPolicy,
    baseline_pages: u64,
}

impl V3SealedWasmChipInstance {
    pub fn load_from_sealed_catalog(
        chip_id: &str,
        version: &str,
        cold_table_json: &[u8],
        buffer_policy: V3SealedWasmBufferPolicy,
    ) -> Result<Self, V3SealedWasmError> {
        let artifact = resolve_sealed_wasm_artifact_path(chip_id, version)?;
        let wasm_bytes =
            std::fs::read(&artifact).map_err(|error| V3SealedWasmError::ArtifactRead {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;
        Self::from_wasm_bytes(
            chip_id,
            version,
            &wasm_bytes,
            cold_table_json,
            buffer_policy,
        )
    }

    pub fn from_wasm_bytes(
        chip_id: &str,
        version: &str,
        wasm_bytes: &[u8],
        cold_table_json: &[u8],
        buffer_policy: V3SealedWasmBufferPolicy,
    ) -> Result<Self, V3SealedWasmError> {
        let engine = Engine::default();
        let module =
            Module::new(&engine, wasm_bytes).map_err(|error| V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;
        let import_count = module.imports().len();
        if import_count != 0 {
            return Err(V3SealedWasmError::ForbiddenHostImports {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                count: import_count,
            });
        }
        let mut store = Store::new(&engine, ());
        let linker = Linker::<()>::new(&engine);
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;
        let memory =
            instance
                .get_memory(&store, "memory")
                .ok_or_else(|| V3SealedWasmError::Runtime {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    message: "missing exported linear memory `memory`".to_string(),
                })?;
        let fn_abi = instance
            .get_typed_func::<(), u32>(&store, "chip_abi_version")
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;
        let abi_actual =
            fn_abi
                .call(&mut store, ())
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    message: error.to_string(),
                })?;
        if abi_actual != APPSDK_CHIP_WASM_ABI_V1 {
            return Err(V3SealedWasmError::AbiVersionMismatch {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                actual: abi_actual,
            });
        }
        let fn_alloc = instance
            .get_typed_func::<u32, u32>(&store, "chip_alloc")
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;
        let fn_dealloc = instance
            .get_typed_func::<(u32, u32), ()>(&store, "chip_dealloc")
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;
        let fn_eval = instance
            .get_typed_func::<(u32, u32, u32, u32, u32, u32), i64>(&store, "chip_eval")
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            })?;

        let table_len = u32::try_from(cold_table_json.len()).map_err(|_| {
            V3SealedWasmError::AbiNegativeCode {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                code: -2,
                kind: V3WasmAbiErrorCode::InvalidTable,
            }
        })?;
        let table_ptr = if table_len == 0 {
            0
        } else {
            let ptr = fn_alloc.call(&mut store, table_len).map_err(|error| {
                V3SealedWasmError::Runtime {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    message: error.to_string(),
                }
            })?;
            if ptr == 0 {
                return Err(V3SealedWasmError::AbiNegativeCode {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    code: -1,
                    kind: V3WasmAbiErrorCode::InvalidPointer,
                });
            }
            memory
                .write(&mut store, ptr as usize, cold_table_json)
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    message: error.to_string(),
                })?;
            ptr
        };

        let out_cap_len = buffer_policy.initial_output_cap.max(16);
        let out_cap_ptr =
            fn_alloc
                .call(&mut store, out_cap_len)
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    message: error.to_string(),
                })?;
        if out_cap_ptr == 0 {
            if table_ptr != 0 {
                let _ = fn_dealloc.call(&mut store, (table_ptr, table_len));
            }
            return Err(V3SealedWasmError::AbiNegativeCode {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                code: -1,
                kind: V3WasmAbiErrorCode::InvalidPointer,
            });
        }

        // Prime a 16 KiB transient scratch slab once so the allocator free-list settles.
        let prime_ptr =
            fn_alloc
                .call(&mut store, 16 * 1024)
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: chip_id.to_string(),
                    version: version.to_string(),
                    message: error.to_string(),
                })?;
        if prime_ptr != 0 {
            let _ = fn_dealloc.call(&mut store, (prime_ptr, 16 * 1024));
        }
        let baseline_pages = memory.size(&store);

        Ok(Self {
            chip_id: chip_id.to_string(),
            version: version.to_string(),
            store,
            _instance: instance,
            memory,
            fn_alloc,
            fn_dealloc,
            fn_eval,
            table_ptr,
            table_len,
            out_cap_ptr,
            out_cap_len,
            buffer_policy,
            baseline_pages,
        })
    }

    pub fn baseline_memory_pages(&self) -> u64 {
        self.baseline_pages
    }

    pub fn current_memory_pages(&self) -> u64 {
        self.memory.size(&self.store)
    }

    pub fn eval_bytes(
        &mut self,
        hot_input_json: &[u8],
    ) -> Result<V3SealedWasmEvalReceipt, V3SealedWasmError> {
        let started = Instant::now();
        let input_len = u32::try_from(hot_input_json.len()).map_err(|_| {
            V3SealedWasmError::AbiNegativeCode {
                chip_id: self.chip_id.clone(),
                version: self.version.clone(),
                code: -3,
                kind: V3WasmAbiErrorCode::InvalidInput,
            }
        })?;
        let input_ptr = if input_len == 0 {
            0
        } else {
            let ptr = self
                .fn_alloc
                .call(&mut self.store, input_len)
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: self.chip_id.clone(),
                    version: self.version.clone(),
                    message: error.to_string(),
                })?;
            if ptr == 0 {
                return Err(V3SealedWasmError::AbiNegativeCode {
                    chip_id: self.chip_id.clone(),
                    version: self.version.clone(),
                    code: -1,
                    kind: V3WasmAbiErrorCode::InvalidPointer,
                });
            }
            if let Err(error) = self
                .memory
                .write(&mut self.store, ptr as usize, hot_input_json)
            {
                let _ = self.fn_dealloc.call(&mut self.store, (ptr, input_len));
                return Err(V3SealedWasmError::Runtime {
                    chip_id: self.chip_id.clone(),
                    version: self.version.clone(),
                    message: error.to_string(),
                });
            }
            ptr
        };

        let pages_before = self.memory.size(&self.store);
        let eval_result = self.invoke_eval_with_bounded_buffer(input_ptr, input_len);
        if input_ptr != 0 {
            let _ = self
                .fn_dealloc
                .call(&mut self.store, (input_ptr, input_len));
        }
        let written = eval_result?;
        let mut payload = vec![0u8; written];
        self.memory
            .read(&self.store, self.out_cap_ptr as usize, &mut payload)
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: self.chip_id.clone(),
                version: self.version.clone(),
                message: error.to_string(),
            })?;
        let pages_after = self.memory.size(&self.store);
        let elapsed_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        Ok(V3SealedWasmEvalReceipt {
            payload,
            memory_pages_before: pages_before,
            memory_pages_after: pages_after,
            elapsed_ns,
        })
    }

    fn invoke_eval_with_bounded_buffer(
        &mut self,
        input_ptr: u32,
        input_len: u32,
    ) -> Result<usize, V3SealedWasmError> {
        loop {
            let rc = self
                .fn_eval
                .call(
                    &mut self.store,
                    (
                        self.table_ptr,
                        self.table_len,
                        input_ptr,
                        input_len,
                        self.out_cap_ptr,
                        self.out_cap_len,
                    ),
                )
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: self.chip_id.clone(),
                    version: self.version.clone(),
                    message: error.to_string(),
                })?;
            if rc >= 0 {
                let written = usize::try_from(rc).unwrap_or(usize::MAX);
                if written > self.out_cap_len as usize {
                    return Err(V3SealedWasmError::AbiNegativeCode {
                        chip_id: self.chip_id.clone(),
                        version: self.version.clone(),
                        code: -4,
                        kind: V3WasmAbiErrorCode::OutputTooSmall,
                    });
                }
                return Ok(written);
            }
            if rc == -4
                && self.buffer_policy.allow_output_growth
                && self.out_cap_len < self.buffer_policy.max_output_cap
            {
                let next_cap = self
                    .out_cap_len
                    .saturating_mul(2)
                    .min(self.buffer_policy.max_output_cap);
                let next_ptr = self
                    .fn_alloc
                    .call(&mut self.store, next_cap)
                    .map_err(|error| V3SealedWasmError::Runtime {
                        chip_id: self.chip_id.clone(),
                        version: self.version.clone(),
                        message: error.to_string(),
                    })?;
                if next_ptr != 0 {
                    let _ = self
                        .fn_dealloc
                        .call(&mut self.store, (self.out_cap_ptr, self.out_cap_len));
                    self.out_cap_ptr = next_ptr;
                    self.out_cap_len = next_cap;
                    continue;
                }
            }
            return Err(V3SealedWasmError::AbiNegativeCode {
                chip_id: self.chip_id.clone(),
                version: self.version.clone(),
                code: rc,
                kind: V3WasmAbiErrorCode::from_raw(rc),
            });
        }
    }
}

impl Drop for V3SealedWasmChipInstance {
    fn drop(&mut self) {
        if self.table_ptr != 0 && self.table_len != 0 {
            let _ = self
                .fn_dealloc
                .call(&mut self.store, (self.table_ptr, self.table_len));
        }
        if self.out_cap_ptr != 0 && self.out_cap_len != 0 {
            let _ = self
                .fn_dealloc
                .call(&mut self.store, (self.out_cap_ptr, self.out_cap_len));
        }
    }
}
