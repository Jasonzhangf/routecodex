use crate::diagnostics::{ConversionDiagnostic, DiagnosticKind, ProtocolIrError};
use crate::hooks::HookRegistry;
use crate::model::{
    CanonicalRequest, CanonicalResponse, FinishReason, ReasoningConfig, ResponseStatus, Sampling,
    Usage,
};
use crate::registry::ProtocolRegistry;
use crate::schema::schema_for;
use crate::tables::{FieldRule, NodeRuleSet, Predicate, RuleOp};
use crate::types::{Direction, NodeKind, ProtocolId};
use crate::wire::{Extensions, WireObject};
use serde_json::value::RawValue;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineStats {
    pub wire_fields_consumed: usize,
    pub wire_fields_preserved: usize,
    pub nested_objects_decoded: usize,
    pub nested_objects_encoded: usize,
    pub wire_fields_emitted: usize,
    pub hooks_called: usize,
    /// The engine never clones an already-owned wire raw value.
    pub raw_value_clones: usize,
    /// The engine never materializes a `serde_json::Value` tree on the conversion path.
    pub deep_value_copies: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodeOutcome<T> {
    pub value: T,
    pub diagnostics: Vec<ConversionDiagnostic>,
    pub stats: EngineStats,
}

#[derive(Debug, Clone)]
pub struct EncodeOutcome {
    pub wire: WireObject,
    pub diagnostics: Vec<ConversionDiagnostic>,
    pub stats: EngineStats,
}

impl EncodeOutcome {
    pub fn to_bytes(&self) -> Result<Vec<u8>, ProtocolIrError> {
        self.wire.to_bytes()
    }
}

pub struct ProtocolIrEngine<'a> {
    registry: &'a ProtocolRegistry,
    hooks: &'a HookRegistry,
}

impl<'a> ProtocolIrEngine<'a> {
    pub fn new(registry: &'a ProtocolRegistry, hooks: &'a HookRegistry) -> Self {
        Self { registry, hooks }
    }

    pub fn decode_request(
        &self,
        protocol: ProtocolId,
        bytes: &[u8],
    ) -> Result<DecodeOutcome<CanonicalRequest>, ProtocolIrError> {
        let wire = WireObject::parse(bytes)?;
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::Request)?;
        let mut value = CanonicalRequest::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut remaining = wire;
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &remaining)? {
                continue;
            }
            self.decode_request_rule(
                protocol,
                rule,
                &mut value,
                &mut remaining,
                &mut diagnostics,
                &mut stats,
            )?;
        }
        merge_remaining_extensions(&mut value.extensions, remaining, &mut stats);
        Ok(DecodeOutcome {
            value,
            diagnostics,
            stats,
        })
    }

    pub fn encode_request(
        &self,
        protocol: ProtocolId,
        request: CanonicalRequest,
    ) -> Result<EncodeOutcome, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Request)?;
        let mut wire = WireObject::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut request = request;
        for rule in &rules.rules {
            if !self.predicate_matches_encode(protocol, rule)? {
                continue;
            }
            self.encode_request_rule(
                protocol,
                rule,
                &mut request,
                &mut wire,
                &mut diagnostics,
                &mut stats,
            )?;
        }
        self.collect_unsupported_request_diagnostics(protocol, rules, &request, &mut diagnostics)?;
        self.collect_extension_diagnostics(
            protocol,
            Direction::Encode,
            NodeKind::Request,
            &request.extensions,
            &mut diagnostics,
        );
        for (key, raw) in request.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(EncodeOutcome {
            wire,
            diagnostics,
            stats,
        })
    }

    pub fn decode_response(
        &self,
        protocol: ProtocolId,
        bytes: &[u8],
    ) -> Result<DecodeOutcome<CanonicalResponse>, ProtocolIrError> {
        let wire = WireObject::parse(bytes)?;
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::Response)?;
        let mut value = CanonicalResponse::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut remaining = wire;
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &remaining)? {
                continue;
            }
            self.decode_response_rule(
                protocol,
                rule,
                &mut value,
                &mut remaining,
                &mut diagnostics,
                &mut stats,
            )?;
        }
        merge_remaining_extensions(&mut value.extensions, remaining, &mut stats);
        Ok(DecodeOutcome {
            value,
            diagnostics,
            stats,
        })
    }

    pub fn encode_response(
        &self,
        protocol: ProtocolId,
        response: CanonicalResponse,
    ) -> Result<EncodeOutcome, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Response)?;
        let mut wire = WireObject::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut response = response;
        for rule in &rules.rules {
            if !self.predicate_matches_encode(protocol, rule)? {
                continue;
            }
            self.encode_response_rule(
                protocol,
                rule,
                &mut response,
                &mut wire,
                &mut diagnostics,
                &mut stats,
            )?;
        }
        self.collect_unsupported_response_diagnostics(
            protocol,
            rules,
            &response,
            &mut diagnostics,
        )?;
        self.collect_extension_diagnostics(
            protocol,
            Direction::Encode,
            NodeKind::Response,
            &response.extensions,
            &mut diagnostics,
        );
        for (key, raw) in response.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(EncodeOutcome {
            wire,
            diagnostics,
            stats,
        })
    }

    fn decode_request_rule(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
        value: &mut CanonicalRequest,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let direction = Direction::Decode;
        match &rule.op {
            RuleOp::Direct { wire: wire_key } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Request,
                    stats,
                )? {
                    self.apply_request_value(
                        protocol,
                        &rule.field,
                        raw,
                        value,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Enum {
                wire: wire_key,
                values,
            } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Request,
                    stats,
                )? {
                    let mapped = map_enum_decode(
                        protocol,
                        direction,
                        NodeKind::Request,
                        &rule.field,
                        &raw,
                        values,
                    )?;
                    self.apply_request_value(
                        protocol,
                        &rule.field,
                        raw_string(&mapped)?,
                        value,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Const { value: constant } => {
                let raw = serde_json::value::to_raw_value(constant)?;
                self.apply_request_value(protocol, &rule.field, raw, value, diagnostics, stats)?;
            }
            RuleOp::Nested {
                wire: wire_key,
                node,
            } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Request,
                    stats,
                )? {
                    self.decode_request_nested(
                        protocol,
                        &rule.field,
                        *node,
                        &raw,
                        value,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Hook {
                hook_id,
                wire: wire_keys,
            } => {
                let mut inputs = Vec::new();
                for wire_key in wire_keys {
                    if let Some(raw) = wire.take(wire_key) {
                        stats.wire_fields_consumed += 1;
                        inputs.push((wire_key.clone(), raw));
                    }
                }
                if inputs.is_empty() && rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
                let hook = self
                    .hooks
                    .get(hook_id)
                    .ok_or_else(|| ProtocolIrError::UnknownHook {
                        table_id: format!("{}:runtime", protocol.as_str()),
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        hook_id: hook_id.clone(),
                    })?;
                let output =
                    hook.decode(inputs)
                        .map_err(|message| ProtocolIrError::HookFailed {
                            hook_id: hook_id.clone(),
                            direction,
                            node: NodeKind::Request,
                            field: rule.field.clone(),
                            message,
                        })?;
                stats.hooks_called += 1;
                self.apply_request_value(protocol, &rule.field, output, value, diagnostics, stats)?;
            }
            RuleOp::Unsupported {
                reason,
                wire: maybe_wire,
            } => {
                if let Some(wire_key) = maybe_wire {
                    if let Some(raw) = wire.take(wire_key) {
                        stats.wire_fields_consumed += 1;
                        value.extensions.insert_raw(wire_key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            direction,
                            NodeKind::Request,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn decode_response_rule(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
        value: &mut CanonicalResponse,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let direction = Direction::Decode;
        match &rule.op {
            RuleOp::Direct { wire: wire_key } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Response,
                    stats,
                )? {
                    self.apply_response_value(
                        protocol,
                        &rule.field,
                        raw,
                        value,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Enum {
                wire: wire_key,
                values,
            } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Response,
                    stats,
                )? {
                    let mapped = map_enum_decode(
                        protocol,
                        direction,
                        NodeKind::Response,
                        &rule.field,
                        &raw,
                        values,
                    )?;
                    self.apply_response_value(
                        protocol,
                        &rule.field,
                        raw_string(&mapped)?,
                        value,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Const { value: constant } => {
                let raw = serde_json::value::to_raw_value(constant)?;
                self.apply_response_value(protocol, &rule.field, raw, value, diagnostics, stats)?;
            }
            RuleOp::Nested {
                wire: wire_key,
                node,
            } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Response,
                    stats,
                )? {
                    self.decode_response_nested(
                        protocol,
                        &rule.field,
                        *node,
                        &raw,
                        value,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Hook {
                hook_id,
                wire: wire_keys,
            } => {
                let mut inputs = Vec::new();
                for wire_key in wire_keys {
                    if let Some(raw) = wire.take(wire_key) {
                        stats.wire_fields_consumed += 1;
                        inputs.push((wire_key.clone(), raw));
                    }
                }
                if inputs.is_empty() && rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
                let hook = self
                    .hooks
                    .get(hook_id)
                    .ok_or_else(|| ProtocolIrError::UnknownHook {
                        table_id: format!("{}:runtime", protocol.as_str()),
                        direction,
                        node: NodeKind::Response,
                        field: rule.field.clone(),
                        hook_id: hook_id.clone(),
                    })?;
                let output =
                    hook.decode(inputs)
                        .map_err(|message| ProtocolIrError::HookFailed {
                            hook_id: hook_id.clone(),
                            direction,
                            node: NodeKind::Response,
                            field: rule.field.clone(),
                            message,
                        })?;
                stats.hooks_called += 1;
                self.apply_response_value(
                    protocol,
                    &rule.field,
                    output,
                    value,
                    diagnostics,
                    stats,
                )?;
            }
            RuleOp::Unsupported {
                reason,
                wire: maybe_wire,
            } => {
                if let Some(wire_key) = maybe_wire {
                    if let Some(raw) = wire.take(wire_key) {
                        stats.wire_fields_consumed += 1;
                        value.extensions.insert_raw(wire_key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            direction,
                            NodeKind::Response,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_request_nested(
        &self,
        protocol: ProtocolId,
        field: &str,
        node: NodeKind,
        raw: &RawValue,
        value: &mut CanonicalRequest,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        stats.nested_objects_decoded += 1;
        let wire: WireObject = serde_json::from_str(raw.get())?;
        match (field, node) {
            ("sampling", NodeKind::Sampling) => {
                value.sampling = self.decode_sampling_node(protocol, wire, diagnostics, stats)?;
            }
            ("reasoning", NodeKind::ReasoningConfig) => {
                value.reasoning =
                    Some(self.decode_reasoning_config_node(protocol, wire, diagnostics, stats)?);
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::Request,
                    field: field.to_owned(),
                    message: format!("nested node {} decoder is not implemented", node.as_str()),
                });
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_response_nested(
        &self,
        protocol: ProtocolId,
        field: &str,
        node: NodeKind,
        raw: &RawValue,
        value: &mut CanonicalResponse,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        stats.nested_objects_decoded += 1;
        let wire: WireObject = serde_json::from_str(raw.get())?;
        match (field, node) {
            ("usage", NodeKind::Usage) => {
                value.usage = Some(self.decode_usage_node(protocol, wire, diagnostics, stats)?);
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::Response,
                    field: field.to_owned(),
                    message: format!("nested node {} decoder is not implemented", node.as_str()),
                });
            }
        }
        Ok(())
    }

    fn decode_sampling_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Sampling, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::Sampling)?;
        let mut value = Sampling::default();
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &wire)? {
                continue;
            }
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = take_required(
                        &mut wire,
                        key,
                        rule,
                        protocol,
                        Direction::Decode,
                        NodeKind::Sampling,
                        stats,
                    )? {
                        apply_sampling_value(protocol, &rule.field, raw, &mut value)?;
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        value.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::Sampling,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Enum { .. }
                | RuleOp::Const { .. }
                | RuleOp::Nested { .. }
                | RuleOp::Hook { .. }
                | RuleOp::Unsupported { wire: None, .. } => {}
            }
        }
        merge_remaining_extensions(&mut value.extensions, wire, stats);
        Ok(value)
    }

    fn decode_reasoning_config_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ReasoningConfig, ProtocolIrError> {
        let rules =
            self.registry
                .node_rules(protocol, Direction::Decode, NodeKind::ReasoningConfig)?;
        let mut value = ReasoningConfig::default();
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &wire)? {
                continue;
            }
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = take_required(
                        &mut wire,
                        key,
                        rule,
                        protocol,
                        Direction::Decode,
                        NodeKind::ReasoningConfig,
                        stats,
                    )? {
                        apply_reasoning_config_value(protocol, &rule.field, raw, &mut value)?;
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        value.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::ReasoningConfig,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Enum { .. }
                | RuleOp::Const { .. }
                | RuleOp::Nested { .. }
                | RuleOp::Hook { .. }
                | RuleOp::Unsupported { wire: None, .. } => {}
            }
        }
        merge_remaining_extensions(&mut value.extensions, wire, stats);
        Ok(value)
    }

    fn decode_usage_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Usage, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::Usage)?;
        let mut value = Usage::default();
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &wire)? {
                continue;
            }
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = take_required(
                        &mut wire,
                        key,
                        rule,
                        protocol,
                        Direction::Decode,
                        NodeKind::Usage,
                        stats,
                    )? {
                        apply_usage_value(protocol, &rule.field, raw, &mut value)?;
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        value.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::Usage,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Enum { .. }
                | RuleOp::Const { .. }
                | RuleOp::Nested { .. }
                | RuleOp::Hook { .. }
                | RuleOp::Unsupported { wire: None, .. } => {}
            }
        }
        merge_remaining_extensions(&mut value.extensions, wire, stats);
        Ok(value)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_request_value(
        &self,
        protocol: ProtocolId,
        field: &str,
        raw: Box<RawValue>,
        value: &mut CanonicalRequest,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        match field {
            "model" => {
                value.model = Some(parse_string(
                    protocol,
                    Direction::Decode,
                    NodeKind::Request,
                    field,
                    &raw,
                )?)
            }
            "stream" => {
                value.stream =
                    parse_bool(protocol, Direction::Decode, NodeKind::Request, field, &raw)?
            }
            "sampling" => {
                let nested: WireObject = serde_json::from_str(raw.get())?;
                stats.nested_objects_decoded += 1;
                value.sampling = self.decode_sampling_node(protocol, nested, diagnostics, stats)?;
            }
            "reasoning" => {
                let nested: WireObject = serde_json::from_str(raw.get())?;
                stats.nested_objects_decoded += 1;
                value.reasoning = Some(self.decode_reasoning_config_node(
                    protocol,
                    nested,
                    diagnostics,
                    stats,
                )?);
            }
            "response_format" => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::Request,
                    field: field.to_owned(),
                    message: "response_format typed decoder is not implemented in phase 1"
                        .to_owned(),
                });
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::Request,
                    field: field.to_owned(),
                    message: "typed request field decoder is not implemented".to_owned(),
                });
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_response_value(
        &self,
        protocol: ProtocolId,
        field: &str,
        raw: Box<RawValue>,
        value: &mut CanonicalResponse,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        match field {
            "id" => {
                value.id = Some(parse_string(
                    protocol,
                    Direction::Decode,
                    NodeKind::Response,
                    field,
                    &raw,
                )?)
            }
            "model" => {
                value.model = Some(parse_string(
                    protocol,
                    Direction::Decode,
                    NodeKind::Response,
                    field,
                    &raw,
                )?)
            }
            "status" => {
                let name =
                    parse_string(protocol, Direction::Decode, NodeKind::Response, field, &raw)?;
                value.status = ResponseStatus::from_ir_name(&name);
            }
            "finish" => {
                let name =
                    parse_string(protocol, Direction::Decode, NodeKind::Response, field, &raw)?;
                value.finish = Some(FinishReason::from_ir_name(&name));
            }
            "usage" => {
                let nested: WireObject = serde_json::from_str(raw.get())?;
                stats.nested_objects_decoded += 1;
                value.usage = Some(self.decode_usage_node(protocol, nested, diagnostics, stats)?);
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::Response,
                    field: field.to_owned(),
                    message: "typed response field decoder is not implemented".to_owned(),
                });
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_request_rule(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
        request: &mut CanonicalRequest,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let direction = Direction::Encode;
        match &rule.op {
            RuleOp::Direct { wire: wire_key } => {
                if let Some(raw) = encode_request_value(protocol, &rule.field, request)? {
                    wire.insert_raw(wire_key.clone(), raw);
                    stats.wire_fields_emitted += 1;
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
            }
            RuleOp::Enum {
                wire: wire_key,
                values,
            } => {
                if let Some(raw) = encode_request_value(protocol, &rule.field, request)? {
                    let wire_value = map_enum_encode(
                        protocol,
                        direction,
                        NodeKind::Request,
                        &rule.field,
                        &raw,
                        values,
                    )?;
                    wire.insert_raw(wire_key.clone(), raw_string(&wire_value)?);
                    stats.wire_fields_emitted += 1;
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
            }
            RuleOp::Const { .. } => {}
            RuleOp::Nested {
                wire: wire_key,
                node,
            } => {
                if let Some(nested) = self.encode_request_nested(
                    protocol,
                    &rule.field,
                    *node,
                    request,
                    diagnostics,
                    stats,
                )? {
                    wire.insert_raw(wire_key.clone(), nested);
                    stats.wire_fields_emitted += 1;
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
            }
            RuleOp::Hook {
                hook_id,
                wire: wire_keys,
            } => {
                if let Some(raw) = encode_request_value(protocol, &rule.field, request)? {
                    let hook =
                        self.hooks
                            .get(hook_id)
                            .ok_or_else(|| ProtocolIrError::UnknownHook {
                                table_id: format!("{}:runtime", protocol.as_str()),
                                direction,
                                node: NodeKind::Request,
                                field: rule.field.clone(),
                                hook_id: hook_id.clone(),
                            })?;
                    let outputs =
                        hook.encode(raw)
                            .map_err(|message| ProtocolIrError::HookFailed {
                                hook_id: hook_id.clone(),
                                direction,
                                node: NodeKind::Request,
                                field: rule.field.clone(),
                                message,
                            })?;
                    stats.hooks_called += 1;
                    for (key, value) in outputs {
                        if wire_keys.iter().any(|allowed| allowed == &key) {
                            wire.insert_raw(key, value);
                            stats.wire_fields_emitted += 1;
                        }
                    }
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
            }
            RuleOp::Unsupported {
                reason,
                wire: maybe_wire,
            } => {
                if request_field_present(request, &rule.field) {
                    diagnostics.push(ConversionDiagnostic::new(
                        protocol,
                        direction,
                        NodeKind::Request,
                        &rule.field,
                        DiagnosticKind::DroppedOnEncode,
                        reason,
                    ));
                }
                let _ = maybe_wire;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_response_rule(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
        response: &mut CanonicalResponse,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let direction = Direction::Encode;
        match &rule.op {
            RuleOp::Direct { wire: wire_key } => {
                if let Some(raw) = encode_response_value(protocol, &rule.field, response)? {
                    wire.insert_raw(wire_key.clone(), raw);
                    stats.wire_fields_emitted += 1;
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
            }
            RuleOp::Enum {
                wire: wire_key,
                values,
            } => {
                if let Some(raw) = encode_response_value(protocol, &rule.field, response)? {
                    let wire_value = map_enum_encode(
                        protocol,
                        direction,
                        NodeKind::Response,
                        &rule.field,
                        &raw,
                        values,
                    )?;
                    wire.insert_raw(wire_key.clone(), raw_string(&wire_value)?);
                    stats.wire_fields_emitted += 1;
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
            }
            RuleOp::Const { .. } => {}
            RuleOp::Nested {
                wire: wire_key,
                node,
            } => {
                if let Some(nested) = self.encode_response_nested(
                    protocol,
                    &rule.field,
                    *node,
                    response,
                    diagnostics,
                    stats,
                )? {
                    wire.insert_raw(wire_key.clone(), nested);
                    stats.wire_fields_emitted += 1;
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
            }
            RuleOp::Hook {
                hook_id,
                wire: wire_keys,
            } => {
                if let Some(raw) = encode_response_value(protocol, &rule.field, response)? {
                    let hook =
                        self.hooks
                            .get(hook_id)
                            .ok_or_else(|| ProtocolIrError::UnknownHook {
                                table_id: format!("{}:runtime", protocol.as_str()),
                                direction,
                                node: NodeKind::Response,
                                field: rule.field.clone(),
                                hook_id: hook_id.clone(),
                            })?;
                    let outputs =
                        hook.encode(raw)
                            .map_err(|message| ProtocolIrError::HookFailed {
                                hook_id: hook_id.clone(),
                                direction,
                                node: NodeKind::Response,
                                field: rule.field.clone(),
                                message,
                            })?;
                    stats.hooks_called += 1;
                    for (key, value) in outputs {
                        if wire_keys.iter().any(|allowed| allowed == &key) {
                            wire.insert_raw(key, value);
                            stats.wire_fields_emitted += 1;
                        }
                    }
                } else if rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
            }
            RuleOp::Unsupported {
                reason,
                wire: maybe_wire,
            } => {
                if response_field_present(response, &rule.field) {
                    diagnostics.push(ConversionDiagnostic::new(
                        protocol,
                        direction,
                        NodeKind::Response,
                        &rule.field,
                        DiagnosticKind::DroppedOnEncode,
                        reason,
                    ));
                }
                let _ = maybe_wire;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_request_nested(
        &self,
        protocol: ProtocolId,
        field: &str,
        node: NodeKind,
        request: &mut CanonicalRequest,
        _diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        match (field, node) {
            ("sampling", NodeKind::Sampling) => {
                if request.sampling == Sampling::default() {
                    return Ok(None);
                }
                stats.nested_objects_encoded += 1;
                let sampling = std::mem::take(&mut request.sampling);
                let wire = self.encode_sampling_node(protocol, sampling, stats)?;
                if wire.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(serde_json::value::to_raw_value(&wire)?))
                }
            }
            ("reasoning", NodeKind::ReasoningConfig) => {
                let Some(config) = request.reasoning.take() else {
                    return Ok(None);
                };
                stats.nested_objects_encoded += 1;
                let wire = self.encode_reasoning_config_node(protocol, config, stats)?;
                if wire.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(serde_json::value::to_raw_value(&wire)?))
                }
            }
            _ => Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction: Direction::Encode,
                node: NodeKind::Request,
                field: field.to_owned(),
                message: format!("nested node {} encoder is not implemented", node.as_str()),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_response_nested(
        &self,
        protocol: ProtocolId,
        field: &str,
        node: NodeKind,
        response: &mut CanonicalResponse,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        match (field, node) {
            ("usage", NodeKind::Usage) => {
                let Some(usage) = response.usage.take() else {
                    return Ok(None);
                };
                stats.nested_objects_encoded += 1;
                let wire = self.encode_usage_node(protocol, usage, stats)?;
                if wire.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(serde_json::value::to_raw_value(&wire)?))
                }
            }
            _ => {
                let _ = diagnostics;
                Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Encode,
                    node: NodeKind::Response,
                    field: field.to_owned(),
                    message: format!("nested node {} encoder is not implemented", node.as_str()),
                })
            }
        }
    }

    fn encode_sampling_node(
        &self,
        protocol: ProtocolId,
        sampling: Sampling,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Sampling)?;
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            if let RuleOp::Direct { wire: key } = &rule.op {
                if let Some(raw) = encode_sampling_value(protocol, &rule.field, &sampling)? {
                    wire.insert_raw(key.clone(), raw);
                    stats.wire_fields_emitted += 1;
                }
            }
        }
        for (key, raw) in sampling.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_reasoning_config_node(
        &self,
        protocol: ProtocolId,
        reasoning: ReasoningConfig,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules =
            self.registry
                .node_rules(protocol, Direction::Encode, NodeKind::ReasoningConfig)?;
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            if let RuleOp::Direct { wire: key } = &rule.op {
                if let Some(raw) = encode_reasoning_config_value(protocol, &rule.field, &reasoning)?
                {
                    wire.insert_raw(key.clone(), raw);
                    stats.wire_fields_emitted += 1;
                }
            }
        }
        for (key, raw) in reasoning.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_usage_node(
        &self,
        protocol: ProtocolId,
        usage: Usage,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Usage)?;
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            if let RuleOp::Direct { wire: key } = &rule.op {
                if let Some(raw) = encode_usage_value(protocol, &rule.field, &usage)? {
                    wire.insert_raw(key.clone(), raw);
                    stats.wire_fields_emitted += 1;
                }
            }
        }
        for (key, raw) in usage.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn predicate_matches(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
        wire: &WireObject,
    ) -> Result<bool, ProtocolIrError> {
        let Some(predicate) = &rule.predicate else {
            return Ok(true);
        };
        let result = match predicate {
            Predicate::WireFieldPresent { wire: key } => wire.contains_key(key),
            Predicate::WireFieldEquals { wire: key, value } => match wire.get(key) {
                Some(raw) => parse_optional_string(raw).as_deref() == Some(value.as_str()),
                None => false,
            },
            Predicate::NodeKind { .. } => true,
            Predicate::TargetCapability {
                protocol: target,
                capability,
            } => self.registry.supports_capability(*target, capability),
        };
        let _ = protocol;
        Ok(result)
    }

    fn predicate_matches_encode(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
    ) -> Result<bool, ProtocolIrError> {
        let _ = protocol;
        let Some(predicate) = &rule.predicate else {
            return Ok(true);
        };
        let result = match predicate {
            Predicate::WireFieldPresent { .. } | Predicate::WireFieldEquals { .. } => true,
            Predicate::NodeKind { .. } => true,
            Predicate::TargetCapability {
                protocol: target,
                capability,
            } => self.registry.supports_capability(*target, capability),
        };
        Ok(result)
    }

    fn collect_unsupported_request_diagnostics(
        &self,
        protocol: ProtocolId,
        rules: &NodeRuleSet,
        request: &CanonicalRequest,
        diagnostics: &mut Vec<ConversionDiagnostic>,
    ) -> Result<(), ProtocolIrError> {
        for unsupported in &rules.unsupported {
            if request_field_present(request, &unsupported.field) {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Encode,
                    NodeKind::Request,
                    &unsupported.field,
                    DiagnosticKind::DroppedOnEncode,
                    &unsupported.reason,
                ));
            }
        }
        if let Some(reason) = &rules.unsupported_all {
            if let Some(schema) = schema_for(NodeKind::Request) {
                for field in schema.fields {
                    if !rules.explicit_rule(field).is_some()
                        && !rules.has_explicit_unsupported(field)
                        && request_field_present(request, field)
                    {
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Encode,
                            NodeKind::Request,
                            *field,
                            DiagnosticKind::DroppedOnEncode,
                            reason,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn collect_unsupported_response_diagnostics(
        &self,
        protocol: ProtocolId,
        rules: &NodeRuleSet,
        response: &CanonicalResponse,
        diagnostics: &mut Vec<ConversionDiagnostic>,
    ) -> Result<(), ProtocolIrError> {
        for unsupported in &rules.unsupported {
            if response_field_present(response, &unsupported.field) {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Encode,
                    NodeKind::Response,
                    &unsupported.field,
                    DiagnosticKind::DroppedOnEncode,
                    &unsupported.reason,
                ));
            }
        }
        if let Some(reason) = &rules.unsupported_all {
            if let Some(schema) = schema_for(NodeKind::Response) {
                for field in schema.fields {
                    if rules.explicit_rule(field).is_none()
                        && !rules.has_explicit_unsupported(field)
                        && response_field_present(response, field)
                    {
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Encode,
                            NodeKind::Response,
                            *field,
                            DiagnosticKind::DroppedOnEncode,
                            reason,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn collect_extension_diagnostics(
        &self,
        protocol: ProtocolId,
        direction: Direction,
        node: NodeKind,
        extensions: &Extensions,
        diagnostics: &mut Vec<ConversionDiagnostic>,
    ) {
        for (key, _) in extensions.iter() {
            diagnostics.push(ConversionDiagnostic::new(
                protocol,
                direction,
                node,
                key,
                DiagnosticKind::UnmappedExtension,
                "extension field has no adapter mapping for target protocol",
            ));
        }
    }
}

fn take_required(
    wire: &mut WireObject,
    wire_key: &str,
    rule: &FieldRule,
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let value = wire.take(wire_key);
    if value.is_some() {
        stats.wire_fields_consumed += 1;
    } else if rule.required {
        return Err(missing_required(protocol, direction, node, rule));
    }
    Ok(value)
}

fn missing_required(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    rule: &FieldRule,
) -> ProtocolIrError {
    let _ = rule;
    ProtocolIrError::MissingRequiredField {
        protocol,
        direction,
        node,
        field: rule.field.clone(),
    }
}

fn merge_remaining_extensions(
    extensions: &mut Extensions,
    remaining: WireObject,
    stats: &mut EngineStats,
) {
    let count = remaining.len();
    stats.wire_fields_preserved += count;
    for (key, value) in remaining.into_extensions().into_entries() {
        extensions.insert_raw(key, value);
    }
}

fn raw_string(value: &str) -> Result<Box<RawValue>, ProtocolIrError> {
    Ok(serde_json::value::to_raw_value(&value)?)
}

fn raw_from_serialize<T: serde::Serialize>(value: &T) -> Result<Box<RawValue>, ProtocolIrError> {
    Ok(serde_json::value::to_raw_value(value)?)
}

fn parse_optional_string(raw: &RawValue) -> Option<String> {
    serde_json::from_str::<String>(raw.get()).ok()
}

fn parse_string(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<String, ProtocolIrError> {
    serde_json::from_str::<String>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected string: {error}"),
    })
}

fn parse_bool(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<bool, ProtocolIrError> {
    serde_json::from_str::<bool>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected bool: {error}"),
    })
}

fn parse_u32(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<u32, ProtocolIrError> {
    serde_json::from_str::<u32>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected u32: {error}"),
    })
}

fn parse_u64(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<u64, ProtocolIrError> {
    serde_json::from_str::<u64>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected u64: {error}"),
    })
}

fn parse_i64(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<i64, ProtocolIrError> {
    serde_json::from_str::<i64>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected i64: {error}"),
    })
}

fn parse_f64(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<f64, ProtocolIrError> {
    serde_json::from_str::<f64>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected number: {error}"),
    })
}

fn parse_string_vec(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<Vec<String>, ProtocolIrError> {
    serde_json::from_str::<Vec<String>>(raw.get()).map_err(|error| {
        ProtocolIrError::InvalidFieldValue {
            protocol,
            direction,
            node,
            field: field.to_owned(),
            message: format!("expected string array: {error}"),
        }
    })
}

fn apply_sampling_value(
    protocol: ProtocolId,
    field: &str,
    raw: Box<RawValue>,
    value: &mut Sampling,
) -> Result<(), ProtocolIrError> {
    let direction = Direction::Decode;
    let node = NodeKind::Sampling;
    match field {
        "temperature" => {
            value.temperature = Some(parse_f64(protocol, direction, node, field, &raw)?)
        }
        "top_p" => value.top_p = Some(parse_f64(protocol, direction, node, field, &raw)?),
        "top_k" => value.top_k = Some(parse_u32(protocol, direction, node, field, &raw)?),
        "max_output_tokens" => {
            value.max_output_tokens = Some(parse_u32(protocol, direction, node, field, &raw)?);
        }
        "stop" => value.stop = parse_string_vec(protocol, direction, node, field, &raw)?,
        "seed" => value.seed = Some(parse_i64(protocol, direction, node, field, &raw)?),
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed sampling field decoder is not implemented".to_owned(),
            });
        }
    }
    Ok(())
}

fn encode_sampling_value(
    protocol: ProtocolId,
    field: &str,
    value: &Sampling,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let direction = Direction::Encode;
    let node = NodeKind::Sampling;
    let raw = match field {
        "temperature" => value
            .temperature
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "top_p" => value
            .top_p
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "top_k" => value
            .top_k
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "max_output_tokens" => value
            .max_output_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "stop" => {
            if value.stop.is_empty() {
                None
            } else {
                Some(raw_from_serialize(&value.stop)?)
            }
        }
        "seed" => value
            .seed
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed sampling field encoder is not implemented".to_owned(),
            });
        }
    };
    Ok(raw)
}

fn apply_reasoning_config_value(
    protocol: ProtocolId,
    field: &str,
    raw: Box<RawValue>,
    value: &mut ReasoningConfig,
) -> Result<(), ProtocolIrError> {
    let direction = Direction::Decode;
    let node = NodeKind::ReasoningConfig;
    match field {
        "effort" => value.effort = Some(parse_string(protocol, direction, node, field, &raw)?),
        "max_tokens" => value.max_tokens = Some(parse_u32(protocol, direction, node, field, &raw)?),
        "summary" => value.summary = Some(parse_string(protocol, direction, node, field, &raw)?),
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed reasoning field decoder is not implemented".to_owned(),
            });
        }
    }
    Ok(())
}

fn encode_reasoning_config_value(
    protocol: ProtocolId,
    field: &str,
    value: &ReasoningConfig,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let direction = Direction::Encode;
    let node = NodeKind::ReasoningConfig;
    let raw = match field {
        "effort" => value
            .effort
            .as_ref()
            .map(|item| raw_string(item))
            .transpose()?,
        "max_tokens" => value
            .max_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "summary" => value
            .summary
            .as_ref()
            .map(|item| raw_string(item))
            .transpose()?,
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed reasoning field encoder is not implemented".to_owned(),
            });
        }
    };
    Ok(raw)
}

fn apply_usage_value(
    protocol: ProtocolId,
    field: &str,
    raw: Box<RawValue>,
    value: &mut Usage,
) -> Result<(), ProtocolIrError> {
    let direction = Direction::Decode;
    let node = NodeKind::Usage;
    match field {
        "input_tokens" => {
            value.input_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?)
        }
        "output_tokens" => {
            value.output_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?)
        }
        "total_tokens" => {
            value.total_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?)
        }
        "reasoning_tokens" => {
            value.reasoning_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?);
        }
        "cached_input_tokens" => {
            value.cached_input_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?);
        }
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed usage field decoder is not implemented".to_owned(),
            });
        }
    }
    Ok(())
}

fn encode_usage_value(
    protocol: ProtocolId,
    field: &str,
    value: &Usage,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let direction = Direction::Encode;
    let node = NodeKind::Usage;
    let raw = match field {
        "input_tokens" => value
            .input_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "output_tokens" => value
            .output_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "total_tokens" => value
            .total_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "reasoning_tokens" => value
            .reasoning_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        "cached_input_tokens" => value
            .cached_input_tokens
            .map(|item| raw_from_serialize(&item))
            .transpose()?,
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed usage field encoder is not implemented".to_owned(),
            });
        }
    };
    Ok(raw)
}

fn encode_request_value(
    protocol: ProtocolId,
    field: &str,
    request: &CanonicalRequest,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let direction = Direction::Encode;
    let node = NodeKind::Request;
    let raw = match field {
        "model" => request
            .model
            .as_ref()
            .map(|value| raw_string(value))
            .transpose()?,
        "stream" => {
            if request.stream {
                Some(raw_from_serialize(&true)?)
            } else {
                None
            }
        }
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed request field encoder is not implemented for direct/hook rule"
                    .to_owned(),
            });
        }
    };
    Ok(raw)
}

fn encode_response_value(
    protocol: ProtocolId,
    field: &str,
    response: &CanonicalResponse,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let direction = Direction::Encode;
    let node = NodeKind::Response;
    let raw = match field {
        "id" => response
            .id
            .as_ref()
            .map(|value| raw_string(value))
            .transpose()?,
        "model" => response
            .model
            .as_ref()
            .map(|value| raw_string(value))
            .transpose()?,
        "status" => Some(raw_string(response.status.as_ir_name())?),
        "finish" => response
            .finish
            .as_ref()
            .map(|value| raw_string(value.as_ir_name()))
            .transpose()?,
        _ => {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction,
                node,
                field: field.to_owned(),
                message: "typed response field encoder is not implemented for direct/hook rule"
                    .to_owned(),
            });
        }
    };
    Ok(raw)
}

fn map_enum_decode(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
    values: &std::collections::BTreeMap<String, String>,
) -> Result<String, ProtocolIrError> {
    let wire_value = parse_string(protocol, direction, node, field, raw)?;
    values
        .get(&wire_value)
        .cloned()
        .ok_or_else(|| ProtocolIrError::InvalidFieldValue {
            protocol,
            direction,
            node,
            field: field.to_owned(),
            message: format!("enum value {wire_value} is not mapped"),
        })
}

fn map_enum_encode(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
    values: &std::collections::BTreeMap<String, String>,
) -> Result<String, ProtocolIrError> {
    let ir_value = parse_string(protocol, direction, node, field, raw)?;
    values
        .iter()
        .find_map(|(wire_value, target)| (target == &ir_value).then(|| wire_value.clone()))
        .ok_or_else(|| ProtocolIrError::InvalidFieldValue {
            protocol,
            direction,
            node,
            field: field.to_owned(),
            message: format!("IR value {ir_value} has no wire enum mapping"),
        })
}

fn request_field_present(request: &CanonicalRequest, field: &str) -> bool {
    match field {
        "model" => request.model.is_some(),
        "items" => !request.items.is_empty(),
        "tools" => !request.tools.is_empty(),
        "tool_choice" => request.tool_choice.is_some(),
        "sampling" => request.sampling != Sampling::default(),
        "reasoning" => request.reasoning.is_some(),
        "response_format" => request.response_format.is_some(),
        "stream" => request.stream,
        "metadata" => !request.metadata.is_empty(),
        _ => false,
    }
}

fn response_field_present(response: &CanonicalResponse, field: &str) -> bool {
    match field {
        "id" => response.id.is_some(),
        "model" => response.model.is_some(),
        "status" => true,
        "items" => !response.items.is_empty(),
        "finish" => response.finish.is_some(),
        "usage" => response.usage.is_some(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_default_is_zero_copies() {
        let stats = EngineStats::default();
        assert_eq!(stats.raw_value_clones, 0);
        assert_eq!(stats.deep_value_copies, 0);
    }
}
