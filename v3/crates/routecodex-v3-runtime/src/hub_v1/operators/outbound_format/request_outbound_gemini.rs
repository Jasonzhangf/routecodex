// Runtime adapter for the unified protocol IR Gemini request outbound projection.
//
// All conversion and drop decisions live in
// `routecodex_v3_protocol_ir::gemini_request_outbound`; runtime only maps the
// protocol-neutral drop records into the request-scoped projection log type.

fn append_protocol_ir_gemini_drops(
    drops: &mut Vec<V3ProjectionDropRecord>,
    protocol_drops: Vec<routecodex_v3_protocol_ir::outbound_projection::OutboundProjectionDrop>,
) {
    drops.extend(protocol_drops.into_iter().map(|drop| {
        V3ProjectionDropRecord::new(
            drop.target_protocol,
            drop.json_path,
            drop.reason,
            drop.canonical_value,
            drop.drop_site,
        )
    }));
}

fn project_gemini_compatible_fields(
    source: &mut Value,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    let mut protocol_drops = Vec::new();
    routecodex_v3_protocol_ir::gemini_request_outbound::project_gemini_compatible_fields(
        source,
        &mut protocol_drops,
    )?;
    append_protocol_ir_gemini_drops(drops, protocol_drops);
    Ok(())
}

fn project_gemini_compatible_fields_for_selected_target(
    source: &mut Value,
    model_capabilities: &[String],
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), String> {
    let mut protocol_drops = Vec::new();
    routecodex_v3_protocol_ir::gemini_request_outbound::project_gemini_compatible_fields_for_selected_target(
        source,
        model_capabilities,
        &mut protocol_drops,
    )?;
    append_protocol_ir_gemini_drops(drops, protocol_drops);
    Ok(())
}