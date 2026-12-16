//! Read-only `appsdk-chip-wasm/v1` linear-memory host runner (`wasmi 2.0.6`).
//!
//! Enforces:
//! - 0 host imports (`module.imports().len() == 0`)
//! - `chip_abi_version() == 1`
//! - Resident cold policy table allocated once in WASM linear memory
//! - Reusable input & output buffers in WASM linear memory with zero steady-state
//!   `chip_alloc`/`chip_dealloc` calls and zero steady-state page growth
//! - Bounded compiled `(Engine, Module)` artifact cache and bounded concurrent
//!   per-cold-table instance pool (`eval_bytes` runs outside the pool mutex)
//! - Strict Fail-Closed propagation of negative ABI codes (`-1..-5`).

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};
use thiserror::Error;
use wasmi::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

pub const APPSDK_CHIP_WASM_ABI_V1: u32 = 1;
pub const APPSDK_SEALED_CHIPS_DIR_ENV: &str = "APPSDK_SEALED_CHIPS_DIR";
pub const DEFAULT_WASM_POOL_MAX_TABLES: usize = 16;
pub const DEFAULT_WASM_POOL_MAX_INSTANCES_PER_TABLE: usize = 8;
const MAX_CACHED_COMPILED_MODULES: usize = 16;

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
    pub initial_input_cap: u32,
    pub max_input_cap: u32,
    pub initial_output_cap: u32,
    pub max_output_cap: u32,
    pub allow_output_growth: bool,
}

impl Default for V3SealedWasmBufferPolicy {
    fn default() -> Self {
        Self {
            initial_input_cap: 16 * 1024,
            max_input_cap: 4 * 1024 * 1024,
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

#[derive(Clone)]
struct CompiledSealedModule {
    engine: Engine,
    module: Module,
    file_len: u64,
    modified: Option<SystemTime>,
}

struct BoundedCompiledModuleCache {
    entries: HashMap<PathBuf, CompiledSealedModule>,
    lru_order: VecDeque<PathBuf>,
}

impl BoundedCompiledModuleCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            lru_order: VecDeque::new(),
        }
    }

    fn touch(&mut self, key: &Path) {
        if let Some(pos) = self.lru_order.iter().position(|item| item == key) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(key.to_path_buf());
    }

    fn insert(&mut self, key: PathBuf, compiled: CompiledSealedModule) {
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_CACHED_COMPILED_MODULES {
            if let Some(evicted) = self.lru_order.pop_front() {
                self.entries.remove(&evicted);
            }
        }
        self.touch(&key);
        self.entries.insert(key, compiled);
    }
}

fn compiled_module_cache() -> &'static Mutex<BoundedCompiledModuleCache> {
    static CACHE: OnceLock<Mutex<BoundedCompiledModuleCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BoundedCompiledModuleCache::new()))
}

fn compile_verified_module(
    chip_id: &str,
    version: &str,
    wasm_bytes: &[u8],
) -> Result<(Engine, Module), V3SealedWasmError> {
    let engine = Engine::default();
    let module = Module::new(&engine, wasm_bytes).map_err(|error| V3SealedWasmError::Runtime {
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
    Ok((engine, module))
}

fn load_or_compile_catalog_module(
    chip_id: &str,
    version: &str,
) -> Result<(Engine, Module), V3SealedWasmError> {
    let artifact = resolve_sealed_wasm_artifact_path(chip_id, version)?;
    let meta = std::fs::metadata(&artifact).map_err(|error| V3SealedWasmError::ArtifactRead {
        chip_id: chip_id.to_string(),
        version: version.to_string(),
        message: error.to_string(),
    })?;
    let file_len = meta.len();
    let modified = meta.modified().ok();

    {
        let mut guard = compiled_module_cache()
            .lock()
            .expect("compiled sealed WASM module cache lock");
        if let Some(hit) = guard.entries.get(&artifact) {
            if hit.file_len == file_len && hit.modified == modified {
                let pair = (hit.engine.clone(), hit.module.clone());
                guard.touch(&artifact);
                return Ok(pair);
            }
        }
    }

    let wasm_bytes = std::fs::read(&artifact).map_err(|error| V3SealedWasmError::ArtifactRead {
        chip_id: chip_id.to_string(),
        version: version.to_string(),
        message: error.to_string(),
    })?;
    let (engine, module) = compile_verified_module(chip_id, version, &wasm_bytes)?;

    {
        let mut guard = compiled_module_cache()
            .lock()
            .expect("compiled sealed WASM module cache lock");
        guard.insert(
            artifact,
            CompiledSealedModule {
                engine: engine.clone(),
                module: module.clone(),
                file_len,
                modified,
            },
        );
    }

    Ok((engine, module))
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
    in_cap_ptr: u32,
    in_cap_len: u32,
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
        let (engine, module) = load_or_compile_catalog_module(chip_id, version)?;
        Self::from_compiled_module(
            chip_id,
            version,
            &engine,
            &module,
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
        let (engine, module) = compile_verified_module(chip_id, version, wasm_bytes)?;
        Self::from_compiled_module(
            chip_id,
            version,
            &engine,
            &module,
            cold_table_json,
            buffer_policy,
        )
    }

    fn from_compiled_module(
        chip_id: &str,
        version: &str,
        engine: &Engine,
        module: &Module,
        cold_table_json: &[u8],
        buffer_policy: V3SealedWasmBufferPolicy,
    ) -> Result<Self, V3SealedWasmError> {
        let mut store = Store::new(engine, ());
        let linker = Linker::<()>::new(engine);
        let instance = linker
            .instantiate_and_start(&mut store, module)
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

        let in_cap_len = buffer_policy
            .initial_input_cap
            .max(16)
            .min(buffer_policy.max_input_cap.max(16));
        let in_cap_ptr = fn_alloc.call(&mut store, in_cap_len).map_err(|error| {
            if table_ptr != 0 {
                let _ = fn_dealloc.call(&mut store, (table_ptr, table_len));
            }
            V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            }
        })?;
        if in_cap_ptr == 0 {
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

        let out_cap_len = buffer_policy
            .initial_output_cap
            .max(16)
            .min(buffer_policy.max_output_cap.max(16));
        let out_cap_ptr = fn_alloc.call(&mut store, out_cap_len).map_err(|error| {
            let _ = fn_dealloc.call(&mut store, (in_cap_ptr, in_cap_len));
            if table_ptr != 0 {
                let _ = fn_dealloc.call(&mut store, (table_ptr, table_len));
            }
            V3SealedWasmError::Runtime {
                chip_id: chip_id.to_string(),
                version: version.to_string(),
                message: error.to_string(),
            }
        })?;
        if out_cap_ptr == 0 {
            let _ = fn_dealloc.call(&mut store, (in_cap_ptr, in_cap_len));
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
            in_cap_ptr,
            in_cap_len,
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

    pub fn input_buffer_capacity(&self) -> u32 {
        self.in_cap_len
    }

    fn ensure_input_capacity(&mut self, required_len: u32) -> Result<u32, V3SealedWasmError> {
        if required_len == 0 {
            return Ok(0);
        }
        let max_cap = self.buffer_policy.max_input_cap.max(self.in_cap_len);
        if required_len > max_cap {
            return Err(V3SealedWasmError::AbiNegativeCode {
                chip_id: self.chip_id.clone(),
                version: self.version.clone(),
                code: -3,
                kind: V3WasmAbiErrorCode::InvalidInput,
            });
        }
        if required_len <= self.in_cap_len {
            return Ok(self.in_cap_ptr);
        }
        let mut next_cap = self.in_cap_len.max(16);
        while next_cap < required_len {
            let doubled = next_cap.saturating_mul(2);
            if doubled <= next_cap {
                next_cap = required_len;
                break;
            }
            next_cap = doubled;
        }
        next_cap = next_cap.min(max_cap).max(required_len);
        let next_ptr = self
            .fn_alloc
            .call(&mut self.store, next_cap)
            .map_err(|error| V3SealedWasmError::Runtime {
                chip_id: self.chip_id.clone(),
                version: self.version.clone(),
                message: error.to_string(),
            })?;
        if next_ptr == 0 {
            return Err(V3SealedWasmError::AbiNegativeCode {
                chip_id: self.chip_id.clone(),
                version: self.version.clone(),
                code: -1,
                kind: V3WasmAbiErrorCode::InvalidPointer,
            });
        }
        if self.in_cap_ptr != 0 && self.in_cap_len != 0 {
            let _ = self
                .fn_dealloc
                .call(&mut self.store, (self.in_cap_ptr, self.in_cap_len));
        }
        self.in_cap_ptr = next_ptr;
        self.in_cap_len = next_cap;
        Ok(self.in_cap_ptr)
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
        let input_ptr = self.ensure_input_capacity(input_len)?;
        if input_len != 0 {
            self.memory
                .write(&mut self.store, input_ptr as usize, hot_input_json)
                .map_err(|error| V3SealedWasmError::Runtime {
                    chip_id: self.chip_id.clone(),
                    version: self.version.clone(),
                    message: error.to_string(),
                })?;
        }

        let pages_before = self.memory.size(&self.store);
        let written = self.invoke_eval_with_bounded_buffer(input_ptr, input_len)?;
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
        if self.in_cap_ptr != 0 && self.in_cap_len != 0 {
            let _ = self
                .fn_dealloc
                .call(&mut self.store, (self.in_cap_ptr, self.in_cap_len));
        }
        if self.out_cap_ptr != 0 && self.out_cap_len != 0 {
            let _ = self
                .fn_dealloc
                .call(&mut self.store, (self.out_cap_ptr, self.out_cap_len));
        }
    }
}

struct TableInstanceSlot {
    cold_table_json: Arc<[u8]>,
    idle_instances: Vec<V3SealedWasmChipInstance>,
}

struct PoolInner<K> {
    tables: HashMap<K, TableInstanceSlot>,
    lru_order: VecDeque<K>,
}

enum PoolCheckout {
    Ready(V3SealedWasmChipInstance),
    ColdTableBytes(Arc<[u8]>),
}

/// Bounded, concurrent per-cold-table WASM chip instance pool.
///
/// - Cold table JSON is serialized once per distinct `K` on cache miss (`Arc<[u8]>`).
/// - The mutex is held strictly for O(1) checkout/checkin and LRU bookkeeping.
/// - WASM instantiation and `eval_bytes` run completely outside the pool mutex.
/// - Bounds both `max_tables` (LRU eviction) and `max_instances_per_table`.
pub struct V3SealedWasmChipPool<K> {
    chip_id: &'static str,
    version: &'static str,
    buffer_policy: V3SealedWasmBufferPolicy,
    max_tables: usize,
    max_instances_per_table: usize,
    inner: Mutex<PoolInner<K>>,
}

struct PooledInstanceLease<'a, K: Eq + Hash + Clone> {
    pool: &'a V3SealedWasmChipPool<K>,
    key: K,
    instance: Option<V3SealedWasmChipInstance>,
    tainted: bool,
}

impl<K: Eq + Hash + Clone> Drop for PooledInstanceLease<'_, K> {
    fn drop(&mut self) {
        if let Some(instance) = self.instance.take() {
            if !self.tainted {
                self.pool.checkin(&self.key, instance);
            }
        }
    }
}

impl<K: Eq + Hash + Clone> V3SealedWasmChipPool<K> {
    pub fn new(
        chip_id: &'static str,
        version: &'static str,
        buffer_policy: V3SealedWasmBufferPolicy,
        max_tables: usize,
        max_instances_per_table: usize,
    ) -> Self {
        Self {
            chip_id,
            version,
            buffer_policy,
            max_tables: max_tables.max(1),
            max_instances_per_table: max_instances_per_table.max(1),
            inner: Mutex::new(PoolInner {
                tables: HashMap::new(),
                lru_order: VecDeque::new(),
            }),
        }
    }

    pub fn with_default_bounds(chip_id: &'static str, version: &'static str) -> Self {
        Self::new(
            chip_id,
            version,
            V3SealedWasmBufferPolicy::default(),
            DEFAULT_WASM_POOL_MAX_TABLES,
            DEFAULT_WASM_POOL_MAX_INSTANCES_PER_TABLE,
        )
    }

    pub fn cached_table_count(&self) -> usize {
        self.inner
            .lock()
            .expect("sealed WASM chip pool lock")
            .tables
            .len()
    }

    pub fn idle_instance_count(&self, key: &K) -> usize {
        self.inner
            .lock()
            .expect("sealed WASM chip pool lock")
            .tables
            .get(key)
            .map_or(0, |slot| slot.idle_instances.len())
    }

    fn touch_lru(lru_order: &mut VecDeque<K>, key: &K) {
        if let Some(pos) = lru_order.iter().position(|item| item == key) {
            lru_order.remove(pos);
        }
        lru_order.push_back(key.clone());
    }

    fn checkout_or_serialize<F>(
        &self,
        key: &K,
        serialize_cold_once: F,
    ) -> Result<PoolCheckout, V3SealedWasmError>
    where
        F: FnOnce(&K) -> Result<Vec<u8>, String>,
    {
        let mut evicted_instances: Option<Vec<V3SealedWasmChipInstance>> = None;
        let result = {
            let mut guard = self.inner.lock().expect("sealed WASM chip pool lock");
            if guard.tables.contains_key(key) {
                Self::touch_lru(&mut guard.lru_order, key);
                let slot = guard.tables.get_mut(key).expect("checked contains_key");
                if let Some(instance) = slot.idle_instances.pop() {
                    Ok(PoolCheckout::Ready(instance))
                } else {
                    Ok(PoolCheckout::ColdTableBytes(Arc::clone(
                        &slot.cold_table_json,
                    )))
                }
            } else {
                let bytes =
                    serialize_cold_once(key).map_err(|message| V3SealedWasmError::Runtime {
                        chip_id: self.chip_id.to_string(),
                        version: self.version.to_string(),
                        message,
                    })?;
                let arc_bytes: Arc<[u8]> = Arc::from(bytes);
                if guard.tables.len() >= self.max_tables {
                    if let Some(oldest_key) = guard.lru_order.pop_front() {
                        if let Some(removed) = guard.tables.remove(&oldest_key) {
                            evicted_instances = Some(removed.idle_instances);
                        }
                    }
                }
                guard.lru_order.push_back(key.clone());
                guard.tables.insert(
                    key.clone(),
                    TableInstanceSlot {
                        cold_table_json: Arc::clone(&arc_bytes),
                        idle_instances: Vec::new(),
                    },
                );
                Ok(PoolCheckout::ColdTableBytes(arc_bytes))
            }
        };
        drop(evicted_instances);
        result
    }

    fn checkin(&self, key: &K, instance: V3SealedWasmChipInstance) {
        let mut overflow_drop: Option<V3SealedWasmChipInstance> = None;
        {
            let mut guard = self.inner.lock().expect("sealed WASM chip pool lock");
            if let Some(slot) = guard.tables.get_mut(key) {
                if slot.idle_instances.len() < self.max_instances_per_table {
                    slot.idle_instances.push(instance);
                } else {
                    overflow_drop = Some(instance);
                }
            } else {
                overflow_drop = Some(instance);
            }
        }
        drop(overflow_drop);
    }

    pub fn eval_with_cold<F>(
        &self,
        cold_key: &K,
        hot_input_json: &[u8],
        serialize_cold_once: F,
    ) -> Result<V3SealedWasmEvalReceipt, V3SealedWasmError>
    where
        F: FnOnce(&K) -> Result<Vec<u8>, String>,
    {
        let instance = match self.checkout_or_serialize(cold_key, serialize_cold_once)? {
            PoolCheckout::Ready(ready) => ready,
            PoolCheckout::ColdTableBytes(table_bytes) => {
                V3SealedWasmChipInstance::load_from_sealed_catalog(
                    self.chip_id,
                    self.version,
                    &table_bytes,
                    self.buffer_policy,
                )?
            }
        };

        let mut lease = PooledInstanceLease {
            pool: self,
            key: cold_key.clone(),
            instance: Some(instance),
            tainted: false,
        };
        let eval_res = lease
            .instance
            .as_mut()
            .expect("pooled instance lease holds instance")
            .eval_bytes(hot_input_json);
        if matches!(eval_res, Err(V3SealedWasmError::Runtime { .. })) {
            lease.tainted = true;
        }
        eval_res
    }
}
