use crate::projection_drop_log::V3ProjectionDropRecord;
use serde_json::Value;

pub(super) use routecodex_v3_protocol_ir::request_outbound_metadata::{
    project_openai_chat_reasoning_context_policy,
    project_openai_chat_reasoning_effort_from_reasoning,
    project_openai_chat_reasoning_summary_policy, validate_openai_metadata,
};

pub(super) fn project_openai_client_metadata_to_metadata(
    projected: &mut Value,
    target_protocol: &str,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    let mut protocol_drops = Vec::new();
    routecodex_v3_protocol_ir::request_outbound_metadata::project_openai_client_metadata_to_metadata(
        projected,
        target_protocol,
        &mut protocol_drops,
    )?;
    drops.extend(super::request_outbound_format::map_protocol_drops(
        protocol_drops,
    ));
    Ok(())
}
