//! Thin runtime facade over the protocol-ir thinking-tag text/JSON owners.
//!
//! The projection, protected-range scanning, output-item planning and JSON
//! normalization implementations live in
//! `routecodex_v3_protocol_ir::direct_thinking_compat`.

pub(crate) use routecodex_v3_protocol_ir::direct_thinking_compat::{
    normalize_v3_direct_thinking_json, project_v3_thinking_tag_text_with_tools,
};
