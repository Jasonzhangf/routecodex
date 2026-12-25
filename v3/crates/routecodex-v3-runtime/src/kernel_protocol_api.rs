//! Facade for kernel-owned direct execution helpers consumed by request execution tests.

#[cfg(test)]
pub(crate) use crate::kernel::{direct_runtime_helpers_stream, finalize_direct_runtime_output};
